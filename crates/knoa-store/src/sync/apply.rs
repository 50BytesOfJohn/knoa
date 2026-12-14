//! Applying pulled changes to the local library.
//!
//! Pulled changes never go to the outbox. A local change still waiting to be pushed wins
//! over the pulled value of the same column: the server hasn't seen it yet, and will take
//! it when it arrives. Pulls don't promise parents before children, so every change waits
//! in `sync_inbox` until its parent is here, across pulls if need be.

mod bookmark;
mod columns;
mod folder;
mod links;
mod workspace;

use knoa_core::protocol::{Change, Changed, Entity, RowState};
use rusqlite::{Connection, params};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{linked, outbox::Pending};
use crate::{Error, Result, Store};

impl Store {
    /// Applies one page of pulled changes and moves the cursor to `cursor`, together.
    pub fn apply_remote(&mut self, changes: &[Change], cursor: i64) -> Result<()> {
        let tx = self.write()?;
        if !linked(&tx)? {
            return Err(Error::NotLinked);
        }
        apply(&tx, changes)?;
        set_cursor(&tx, cursor)?;
        tx.commit()?;
        Ok(())
    }
}

/// Whether a change could be applied, or waits in the inbox: for its parent, or, for the
/// last workspace's deletion, for another workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Done,
    WaitsForParent,
}

pub(super) fn apply(conn: &Connection, changes: &[Change]) -> Result<()> {
    for change in changes {
        hold(conn, change)?;
    }
    // Parents before children, so a whole page applies in one pass per entity.
    for entity in Entity::ALL {
        while apply_held_of(conn, entity)? {}
    }
    Ok(())
}

/// One pass over what the inbox holds for `entity`. True when something applied while
/// something else still waits: a folder can wait for a parent folder in the same page.
fn apply_held_of(conn: &Connection, entity: Entity) -> Result<bool> {
    let (mut applied, mut waiting) = (false, false);
    for change in held(conn, entity)? {
        if apply_one(conn, change.clone())? == Outcome::Done {
            release(conn, entity, &change.key)?;
            applied = true;
        } else {
            waiting = true;
        }
    }
    Ok(applied && waiting)
}

/// Applies what still waits in the inbox, for a local change that lets it through: a new
/// workspace lets the last one's deletion apply.
pub(crate) fn apply_held(conn: &Connection) -> Result<()> {
    apply(conn, &[])
}

pub(super) fn set_cursor(conn: &Connection, cursor: i64) -> Result<()> {
    conn.execute("UPDATE sync_state SET cursor = ?1", [cursor])?;
    Ok(())
}

fn apply_one(conn: &Connection, change: Change) -> Result<Outcome> {
    let key = change.key.as_str();
    match change.row {
        Changed::Workspace(RowState::Live(row)) => workspace::put(conn, key, row),
        Changed::Workspace(RowState::Deleted) => workspace::delete(conn, key),
        Changed::Folder(RowState::Live(row)) => folder::put(conn, key, row),
        Changed::Folder(RowState::Deleted) => folder::delete(conn, key),
        Changed::Bookmark(RowState::Live(row)) => bookmark::put(conn, key, row),
        Changed::Bookmark(RowState::Deleted) => bookmark::delete(conn, key),
        Changed::BookmarkTag(RowState::Live(row)) => links::put_tag(conn, key, &row),
        Changed::BookmarkTag(RowState::Deleted) => links::delete_tag(conn, key),
        Changed::BookmarkFolder(RowState::Live(row)) => links::put_folder_link(conn, key, &row),
        Changed::BookmarkFolder(RowState::Deleted) => links::delete_folder_link(conn, key),
        Changed::ProductMatch(RowState::Live(row)) => {
            links::product_match(conn, key, Some(row.linked))
        }
        Changed::ProductMatch(RowState::Deleted) => links::product_match(conn, key, None),
        Changed::BookmarkText(RowState::Live(row)) => links::put_text(conn, key, &row.text),
        Changed::BookmarkText(RowState::Deleted) => links::delete_text(conn, key),
    }
}

/// Keeps the change until it is applied, replacing an older one for the same row.
fn hold(conn: &Connection, change: &Change) -> Result<()> {
    conn.execute(
        "INSERT INTO sync_inbox (entity, key, version, change) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (entity, key) DO UPDATE SET version = excluded.version, change = excluded.change
         WHERE excluded.version >= sync_inbox.version",
        params![
            change.entity().slug(),
            change.key,
            change.version,
            serde_json::to_string(change)?
        ],
    )?;
    Ok(())
}

fn held(conn: &Connection, entity: Entity) -> Result<Vec<Change>> {
    // Deletions last: the last workspace's deletion waits for another workspace, and a
    // folder's for the moves of its subfolders, which may come in the same page.
    let mut stmt = conn.prepare_cached(
        "SELECT change FROM sync_inbox WHERE entity = ?1
         ORDER BY json_extract(change, '$.deleted'), version",
    )?;
    let rows = stmt.query_map([entity.slug()], |row| row.get::<_, String>(0))?;
    rows.map(|change| Ok(serde_json::from_str(&change?)?))
        .collect()
}

fn release(conn: &Connection, entity: Entity, key: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM sync_inbox WHERE entity = ?1 AND key = ?2",
        params![entity.slug(), key],
    )?;
    Ok(())
}

/// Drops held changes that can never apply because their parent was deleted. `condition`
/// is SQL over `sync_inbox` with `?1` as the parent's key.
fn release_orphans(conn: &Connection, condition: &str, parent: &str) -> Result<()> {
    conn.execute(
        &format!("DELETE FROM sync_inbox WHERE {condition}"),
        [parent],
    )?;
    Ok(())
}

/// The row as a patch without the columns a pending local change sets.
fn rebased<P: Serialize + DeserializeOwned>(patch: P, pending: &Pending) -> Result<P> {
    let Value::Object(mut columns) = serde_json::to_value(patch)? else {
        unreachable!("patches serialize as objects");
    };
    columns.retain(|column, _| !pending.columns.contains(column));
    Ok(serde_json::from_value(Value::Object(columns))?)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use knoa_core::{
        Enrichment, Kind, NewBookmark, Origin, Place, Query, Status,
        protocol::{PullResponse, bookmark_id},
    };
    use serde_json::Value;
    use serde_json::json;

    use super::*;
    use crate::{
        NewBookmarks,
        test_support::{
            WORKSPACE, WORKSPACE_KEY, applied, bookmark, bookmark_row, change, link, linked, pushed,
        },
    };

    const URL: &str = "https://a.dev/";

    fn key() -> String {
        bookmark_id(WORKSPACE_KEY, URL).unwrap()
    }

    fn pulled_bookmark(version: i64, title: &str) -> Change {
        change(
            json!({ "entity": "bookmark", "key": key(), "version": version, "deleted": false,
                       "data": bookmark_row(&key(), WORKSPACE_KEY, URL, title) }),
        )
    }

    fn pulled_tag(version: i64, tag: &str, excluded: bool) -> Change {
        change(
            json!({ "entity": "bookmark_tag", "key": format!("{}/{tag}", key()),
                       "version": version, "deleted": false,
                       "data": { "bookmark_id": key(), "tag": tag, "origin": "user", "excluded": excluded } }),
        )
    }

    fn tombstone(entity: &str, key: &str, version: i64) -> Change {
        change(json!({ "entity": entity, "key": key, "version": version, "deleted": true }))
    }

    fn only_bookmark(store: &Store) -> Option<knoa_core::Bookmark> {
        store
            .search(&Query::default(), 2)
            .unwrap()
            .into_iter()
            .next()
    }

    /// As if the server took everything waiting.
    fn push_all(store: &mut Store) {
        store.settle(&applied(store)).unwrap();
    }

    fn organized(tags: &[&str]) -> Enrichment {
        Enrichment {
            kind: Kind::Article,
            title: None,
            summary: None,
            fields: knoa_core::Fields::new(),
            extras: Vec::new(),
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
            folders: Vec::new(),
            set_aside: None,
            model: "test".into(),
        }
    }

    fn import(store: &mut Store, title: &str) {
        let links = [bookmark(URL, title, 1)];
        store
            .import(WORKSPACE, "helium:Default", &links, NewBookmarks::Organize)
            .unwrap();
    }

    #[test]
    fn a_pulled_bookmark_appears_and_is_not_pushed_back() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        let folder = "0d2b6c1e-3f4a-4b5c-8d6e-7f8091a2b3c4";
        let changes = [
            change(
                json!({ "entity": "bookmark_folder", "key": format!("{}/{folder}", key()),
                "version": 2, "deleted": false, "data": { "bookmark_id": key(), "folder_id": folder,
                "origin": "ai", "probability": 0.9, "excluded": false } }),
            ),
            pulled_tag(3, "rust", false),
            pulled_bookmark(4, "Rust things"),
            change(
                json!({ "entity": "folder", "key": folder, "version": 5, "deleted": false,
                "data": { "id": folder, "workspace_id": WORKSPACE_KEY, "name": "Reading",
                "description": "", "auto_assign": true, "color": 2, "hue": null, "icon": null,
                "position": 1 } }),
            ),
        ];

        store.apply_remote(&changes, 5).unwrap();

        let found = store
            .search(&Query::parse("rust things", None, Place::Everything), 2)
            .unwrap();
        let [saved] = <[knoa_core::Bookmark; 1]>::try_from(found).unwrap();
        assert_eq!(saved.tags, [("rust".to_owned(), Origin::User)]);
        assert_eq!(saved.folders.len(), 1);
        assert_eq!(pushed(&store), Vec::<Value>::new());
        assert_eq!(store.cursor().unwrap(), Some(5));
    }

    #[test]
    fn a_change_pulled_before_its_parent_waits_for_it() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        let work = "a1b2c3d4-0000-4000-8000-000000000001";
        let id = bookmark_id(work, URL).unwrap();
        let orphan = change(
            json!({ "entity": "bookmark", "key": id, "version": 2, "deleted": false,
                                    "data": bookmark_row(&id, work, URL, "A") }),
        );
        store.apply_remote(&[orphan], 2).unwrap();
        assert_eq!(store.count(&Query::default()).unwrap(), 0);

        let parent = change(
            json!({ "entity": "workspace", "key": work, "version": 3, "deleted": false,
            "data": crate::test_support::workspace_row(work, "Work") }),
        );
        store.apply_remote(&[parent], 3).unwrap();

        assert_eq!(store.count(&Query::default()).unwrap(), 1);
    }

    #[test]
    fn a_pending_local_edit_wins_over_the_pull() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        import(&mut store, "A");
        push_all(&mut store);
        let id = only_bookmark(&store).unwrap().id;
        store.set_up_next(id, true).unwrap();

        store
            .apply_remote(&[pulled_bookmark(2, "Renamed")], 2)
            .unwrap();

        let saved = only_bookmark(&store).unwrap();
        assert_eq!(saved.title, "Renamed");
        assert!(saved.up_next, "not pushed yet, so still the user's");
        assert_eq!(
            saved.status,
            Status::Queued,
            "this Mac's queue keeps its own"
        );
    }

    #[test]
    fn a_pulled_tombstone_deletes_the_bookmark_and_keeps_the_browser_from_restoring_it() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        import(&mut store, "A");
        let id = only_bookmark(&store).unwrap().id;
        store.add_tag(id, "rust", Origin::User).unwrap();
        push_all(&mut store);

        store
            .apply_remote(&[tombstone("bookmark", &key(), 2)], 2)
            .unwrap();
        import(&mut store, "A");

        assert!(only_bookmark(&store).is_none());
        assert_eq!(store.tags(WORKSPACE).unwrap(), []);
    }

    fn pull_pages(fixture: &Value) -> Vec<PullResponse> {
        fixture["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|step| step.get("pull").is_some())
            .map(|step| serde_json::from_value(step["expect"].clone()).unwrap())
            .collect()
    }

    fn inbox(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT count(*) FROM sync_inbox", [], |row| row.get(0))
            .unwrap()
    }

    /// Links with the fixture's first pull and applies the others page by page.
    fn pulled_fixture(fixture: &Value) -> Store {
        let pages = pull_pages(fixture);
        let [first, rest @ ..] = pages.as_slice() else {
            panic!("the fixture pulls");
        };
        let mut store = Store::open_in_memory().unwrap();
        link(&mut store, "user-1", &[&first.changes]);
        for page in rest {
            store.apply_remote(&page.changes, page.cursor).unwrap();
        }
        let expected: BTreeMap<String, Vec<String>> =
            serde_json::from_value(fixture["replica"].clone()).unwrap();
        let held: BTreeMap<String, Vec<String>> = expected
            .keys()
            .map(|entity| (entity.clone(), synced_keys(&store, entity)))
            .collect();
        assert_eq!(held, expected);
        store
    }

    #[test]
    fn a_bookmarks_old_children_go_when_its_url_came_back_before_this_pull() {
        let fixture: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../sdk/fixtures/tombstone-revive.json"
        )))
        .unwrap();
        pulled_fixture(&fixture);
    }

    #[test]
    fn folders_settle_under_their_parents_in_any_order_and_outlive_a_deleted_parent() {
        let fixture: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../sdk/fixtures/nested-folders.json"
        )))
        .unwrap();

        let mut first = Store::open_in_memory().unwrap();
        link(&mut first, "user-1", &[&pull_pages(&fixture)[0].changes]);
        assert_eq!(
            inbox(&first),
            0,
            "a child that comes before its parent still applies in the same pull"
        );

        let store = pulled_fixture(&fixture);

        let expected: BTreeMap<String, Option<String>> =
            serde_json::from_value(fixture["parents"].clone()).unwrap();
        let mut stmt = store
            .conn
            .prepare(
                "SELECT f.sync_id, p.sync_id FROM folders f
                 LEFT JOIN folders p ON p.id = f.parent_id WHERE f.sync_id IS NOT NULL",
            )
            .unwrap();
        let parents: BTreeMap<String, Option<String>> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(parents, expected);
    }

    /// The protocol keys of the rows this Mac holds for `entity`.
    fn synced_keys(store: &Store, entity: &str) -> Vec<String> {
        let query = match entity {
            "workspace" => "SELECT sync_id FROM workspaces WHERE sync_id IS NOT NULL",
            "folder" => "SELECT sync_id FROM folders WHERE sync_id IS NOT NULL",
            "bookmark" => "SELECT sync_id FROM bookmarks WHERE sync_id IS NOT NULL",
            "bookmark_tag" => {
                "SELECT b.sync_id || '/' || t.tag FROM bookmarks b
                 JOIN (SELECT bookmark_id, tag FROM bookmark_tags
                       UNION ALL SELECT bookmark_id, tag FROM tag_exclusions) t
                 ON t.bookmark_id = b.id"
            }
            "bookmark_folder" => {
                "SELECT b.sync_id || '/' || f.sync_id FROM bookmarks b
                 JOIN (SELECT bookmark_id, folder_id FROM bookmark_folders
                       UNION ALL SELECT bookmark_id, folder_id FROM folder_exclusions) l
                 ON l.bookmark_id = b.id JOIN folders f ON f.id = l.folder_id"
            }
            "bookmark_text" => "SELECT sync_id FROM bookmarks WHERE page_text IS NOT NULL",
            other => panic!("no entity {other}"),
        };
        let mut stmt = store.conn.prepare(query).unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_pulled_exclusion_keeps_the_ai_from_adding_the_tag() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        import(&mut store, "A");
        let id = only_bookmark(&store).unwrap().id;

        store
            .apply_remote(&[pulled_tag(2, "rust", true)], 2)
            .unwrap();
        store.take_jobs(0, 1).unwrap();
        store
            .finish_organized(id, &organized(&["rust"]), 10)
            .unwrap();

        assert_eq!(only_bookmark(&store).unwrap().tags, []);
    }

    #[test]
    fn a_pulled_exclusion_beats_a_pending_ai_tag_and_drops_it() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        import(&mut store, "A");
        push_all(&mut store);
        let id = only_bookmark(&store).unwrap().id;
        store.take_jobs(0, 1).unwrap();
        store
            .finish_organized(id, &organized(&["rust"]), 10)
            .unwrap();

        store
            .apply_remote(&[pulled_tag(2, "rust", true)], 2)
            .unwrap();

        assert_eq!(only_bookmark(&store).unwrap().tags, []);
        let tags: Vec<Value> = pushed(&store)
            .into_iter()
            .filter(|m| m["entity"] == "bookmark_tag")
            .collect();
        assert_eq!(tags, Vec::<Value>::new());
    }

    #[test]
    fn the_last_workspaces_deletion_waits_for_another_workspace() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        store
            .apply_remote(&[tombstone("workspace", WORKSPACE_KEY, 2)], 2)
            .unwrap();
        assert_eq!(store.workspaces().unwrap().len(), 1, "the app needs one");

        let work = "a1b2c3d4-0000-4000-8000-000000000001";
        let arrived = change(
            json!({ "entity": "workspace", "key": work, "version": 3, "deleted": false,
                    "data": crate::test_support::workspace_row(work, "Work") }),
        );
        store.apply_remote(&[arrived], 3).unwrap();

        let names: Vec<String> = store
            .workspaces()
            .unwrap()
            .into_iter()
            .map(|w| w.name)
            .collect();
        assert_eq!(names, ["Work"]);
    }

    #[test]
    fn a_workspace_made_here_lets_the_last_ones_deletion_through() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        store
            .apply_remote(&[tombstone("workspace", WORKSPACE_KEY, 2)], 2)
            .unwrap();

        let work = store
            .create_workspace("Work", knoa_core::Ink::Moss)
            .unwrap();

        let ids: Vec<_> = store
            .workspaces()
            .unwrap()
            .into_iter()
            .map(|w| w.id)
            .collect();
        assert_eq!(ids, [work]);
    }

    #[test]
    fn a_title_from_another_mac_survives_this_macs_next_import() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        import(&mut store, "From this Mac");
        push_all(&mut store);

        store
            .apply_remote(&[pulled_bookmark(2, "From the other Mac")], 2)
            .unwrap();
        import(&mut store, "From this Mac");
        assert_eq!(only_bookmark(&store).unwrap().title, "From the other Mac");
        assert_eq!(pushed(&store), Vec::<Value>::new());

        let renamed: NewBookmark = bookmark(URL, "Renamed here", 1);
        store
            .import(
                WORKSPACE,
                "helium:Default",
                &[renamed],
                NewBookmarks::Organize,
            )
            .unwrap();
        assert_eq!(only_bookmark(&store).unwrap().title, "Renamed here");
    }
}

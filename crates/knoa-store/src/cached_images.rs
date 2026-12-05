//! Rows against the thumbnail cache on disk. The cache lives in `~/Library/Caches`, which
//! macOS and cleanup tools may empty at any time, so a row's file can vanish under it.

use std::{collections::HashSet, path::PathBuf};

use knoa_core::BookmarkId;

use crate::{Result, Store};

impl Store {
    /// Every thumbnail a bookmark points to, in Trash or not. Several bookmarks can share one.
    pub fn image_paths(&self) -> Result<HashSet<PathBuf>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT image_path FROM bookmarks WHERE image_path IS NOT NULL")?;
        let paths = stmt.query_map([], |row| row.get::<_, String>(0))?;
        Ok(paths
            .map(|path| path.map(PathBuf::from))
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Forgets cached thumbnails whose files are gone. A bookmark the server keeps an image
    /// for goes back to that one, which the next sync round downloads; a replacement that
    /// never reached the server is lost with its file. Returns the bookmarks outside Trash
    /// that nobody keeps a copy for, whose pages have to be fetched again.
    pub fn forget_images(&mut self, gone: &[PathBuf]) -> Result<Vec<BookmarkId>> {
        let tx = self.write()?;
        let mut refetch = Vec::new();
        for path in gone {
            let path = path.to_string_lossy();
            tx.execute(
                "UPDATE bookmarks SET image_path = NULL, pending_image = NULL
                 WHERE image_path = ?1 AND image_key IS NOT NULL",
                [&path],
            )?;
            let mut stmt = tx.prepare_cached(
                "UPDATE bookmarks SET image_path = NULL, image_width = NULL, image_height = NULL,
                    pending_image = NULL
                 WHERE image_path = ?1 AND image_key IS NULL
                 RETURNING id, deleted_at IS NULL",
            )?;
            let rows = stmt.query_map([&path], |row| Ok((row.get(0)?, row.get(1)?)))?;
            for row in rows {
                let (id, live): (i64, bool) = row?;
                if live {
                    refetch.push(BookmarkId(id));
                }
            }
        }
        tx.commit()?;
        Ok(refetch)
    }
}

#[cfg(test)]
mod tests {
    use knoa_core::Image;

    use crate::{NewLink, Store, test_support::*};

    #[test]
    fn a_missing_thumbnail_comes_back_from_the_server_or_from_its_page() {
        let mut store = Store::open_in_memory().unwrap();
        linked(&mut store);
        let image = |path: &str| Image {
            path: path.into(),
            width: 10,
            height: 10,
        };
        let add = |store: &mut Store, url: &str, path: &str| {
            let added = store.add_link(WORKSPACE, &NewLink::new(url), 10).unwrap();
            store.settle(&applied(store)).unwrap();
            let bookmark = store.bookmark(added.id).unwrap().unwrap();
            let identity = store.bookmark_identity(&bookmark).unwrap().unwrap();
            store.set_image_if_current(&identity, &image(path)).unwrap();
            added.id
        };
        let on_server = add(&mut store, "https://a.dev/", "/cache/a.png");
        let upload = store.thumbnail_uploads(10).unwrap().remove(0);
        store
            .set_image_key(on_server, &upload.pending_image, "server-key")
            .unwrap();
        let only_here = add(&mut store, "https://b.dev/", "/cache/b.png");

        let refetch = store
            .forget_images(&["/cache/a.png".into(), "/cache/b.png".into()])
            .unwrap();

        assert_eq!(refetch, [only_here]);
        let downloads = store.thumbnail_downloads(10).unwrap();
        assert_eq!(downloads.len(), 1);
        assert_eq!(
            (downloads[0].id, downloads[0].image_key.as_str()),
            (on_server, "server-key")
        );
        assert_eq!(store.thumbnail_uploads(10).unwrap(), []);
        assert!(store.image_paths().unwrap().is_empty());
        // Local bookkeeping only: nothing goes to the server.
        assert_eq!(store.next_push().unwrap().len(), 0);
    }
}

//! User corrections sync independently of enrichment.

use crate::{Result, Store, sync::Recorder};
use knoa_core::{BookmarkId, WorkspaceId};
use rusqlite::params;

pub(super) struct Decision {
    pub first: BookmarkId,
    pub second: BookmarkId,
    pub linked: bool,
}

impl Store {
    pub(super) fn product_decisions(&self, workspace: WorkspaceId) -> Result<Vec<Decision>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT first_id, second_id, linked FROM product_matches
             JOIN bookmarks a ON a.id=first_id JOIN bookmarks b ON b.id=second_id
             WHERE a.workspace_id=?1 AND b.workspace_id=?1
             ORDER BY min(a.sync_id,b.sync_id),max(a.sync_id,b.sync_id),first_id,second_id",
        )?;
        let rows = stmt.query_map([workspace.0], |row| {
            Ok(Decision {
                first: BookmarkId(row.get(0)?),
                second: BookmarkId(row.get(1)?),
                linked: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn link_products(
        &mut self,
        workspace: WorkspaceId,
        a: BookmarkId,
        b: BookmarkId,
    ) -> Result<()> {
        self.record_matches(workspace, a, &[b], true)
    }

    /// Reject the whole visible relationship so another shop cannot reconnect the offer.
    pub fn separate_product(
        &mut self,
        workspace: WorkspaceId,
        id: BookmarkId,
        group: &[BookmarkId],
    ) -> Result<()> {
        self.record_matches(workspace, id, group, false)
    }

    fn record_matches(
        &mut self,
        workspace: WorkspaceId,
        id: BookmarkId,
        others: &[BookmarkId],
        linked: bool,
    ) -> Result<()> {
        let tx = self.write()?;
        let recorder = Recorder::user(&tx)?;
        for &other in others {
            if id == other {
                continue;
            }
            let changed = tx.execute(
                "INSERT OR REPLACE INTO product_matches(first_id,second_id,linked)
                SELECT ?1,?2,?3 WHERE (SELECT count(*) FROM bookmarks
                    WHERE id IN (?1,?2) AND workspace_id=?4 AND kind='product'
                    AND deleted_at IS NULL AND set_aside IS NULL)=2",
                params![id.min(other).0, id.max(other).0, linked, workspace.0],
            )?;
            if changed > 0 {
                recorder.product_match(id.0, other.0, linked)?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

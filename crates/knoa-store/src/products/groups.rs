//! A partition of active offers. Manual decisions precede barcode and title evidence.

use super::{Listing, decisions::Decision};
use knoa_core::BookmarkId;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Groups {
    owner: HashMap<BookmarkId, BookmarkId>,
    members: HashMap<BookmarkId, Vec<BookmarkId>>,
    manual: HashMap<BookmarkId, BookmarkId>,
    rejected: HashSet<(BookmarkId, BookmarkId)>,
}

impl Groups {
    pub fn build(
        items: &HashMap<BookmarkId, Listing>,
        order: &[BookmarkId],
        decisions: Vec<Decision>,
    ) -> Groups {
        let mut groups = Groups::default();
        for &id in order {
            groups.owner.insert(id, id);
            groups.members.insert(id, vec![id]);
        }
        for d in &decisions {
            if !d.linked {
                groups.rejected.insert((d.first, d.second));
                groups.rejected.insert((d.second, d.first));
            }
        }
        for d in decisions {
            if d.linked && items.contains_key(&d.first) && items.contains_key(&d.second) {
                groups.join(d.first, d.second, items, true);
            }
        }
        groups.manual.clone_from(&groups.owner);
        let mut codes = HashMap::new();
        let mut names = HashMap::new();
        for &id in order {
            if let Some(code) = &items[&id].barcode {
                groups.place(id, codes.entry(code).or_default(), items);
            }
        }
        for &id in order {
            if let Some(name) = &items[&id].name {
                groups.place(id, names.entry(name).or_default(), items);
            }
        }
        groups
    }

    pub fn count(&self) -> usize {
        self.members.len()
    }

    pub fn members(&self, id: BookmarkId) -> &[BookmarkId] {
        self.owner
            .get(&id)
            .and_then(|key| self.members.get(key))
            .map_or(&[], Vec::as_slice)
    }

    pub fn manual(&self, a: BookmarkId, b: BookmarkId) -> bool {
        self.manual[&a] == self.manual[&b]
    }

    // A rejected first offer must not prevent the remaining shops from matching.
    fn place(
        &mut self,
        id: BookmarkId,
        candidates: &mut Vec<BookmarkId>,
        items: &HashMap<BookmarkId, Listing>,
    ) {
        for &candidate in candidates.iter() {
            self.join(candidate, id, items, false);
            if self.owner[&candidate] == self.owner[&id] {
                return;
            }
        }
        candidates.push(id);
    }

    fn join(
        &mut self,
        a: BookmarkId,
        b: BookmarkId,
        items: &HashMap<BookmarkId, Listing>,
        manual: bool,
    ) {
        let (left, right) = (self.owner[&a], self.owner[&b]);
        if left == right {
            return;
        }
        // A third listing without a barcode must never bridge incompatible variants.
        for &x in &self.members[&left] {
            for &y in &self.members[&right] {
                if self.rejected.contains(&(x, y)) || (!manual && conflict(&items[&x], &items[&y]))
                {
                    return;
                }
            }
        }
        if let Some(moved) = self.members.remove(&right) {
            for &id in &moved {
                self.owner.insert(id, left);
            }
            self.members.entry(left).or_default().extend(moved);
        }
    }
}

fn conflict(a: &Listing, b: &Listing) -> bool {
    a.site == b.site || matches!((&a.barcode,&b.barcode),(Some(x),Some(y)) if x!=y)
}

//! Keep row-id order, but let snapshots share untouched pages during writes.
use super::{Arc, BTreeMap, Data, HashMap, Result};
use std::sync::OnceLock;
use uuid::Uuid;

#[derive(Default)]
pub(super) struct Page {
    pub data: BTreeMap<i64, Data>,
    pub repos: OnceLock<Result<HashMap<Uuid, Vec<i64>>>>,
    pub downloads: OnceLock<Result<super::overview::Downloads>>,
}

impl Clone for Page {
    fn clone(&self) -> Self {
        Self {
            data: self.data.clone(),
            ..Self::default()
        }
    }
}

impl Page {
    fn edit(page: &mut Arc<Self>) -> &mut BTreeMap<i64, Data> {
        let page = Arc::make_mut(page);
        page.repos.take();
        page.downloads.take();
        &mut page.data
    }
}

const PAGE_SIZE: i64 = 512;

#[derive(Clone, Default)]
pub(crate) struct Rows {
    pub(super) pages: BTreeMap<i64, Arc<Page>>,
    len: usize,
}

impl Rows {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn get(&self, id: &i64) -> Option<&Data> {
        self.pages.get(&id.div_euclid(PAGE_SIZE))?.data.get(id)
    }

    pub fn insert(&mut self, id: i64, data: Data) {
        let page = self.pages.entry(id.div_euclid(PAGE_SIZE)).or_default();
        if Page::edit(page).insert(id, data).is_none() {
            self.len += 1;
        }
    }

    pub fn remove(&mut self, id: &i64) {
        let key = id.div_euclid(PAGE_SIZE);
        if let Some(page) = self.pages.get_mut(&key) {
            if Page::edit(page).remove(id).is_some() {
                self.len -= 1;
            }
            if page.data.is_empty() {
                self.pages.remove(&key);
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&i64, &Data)> {
        self.pages.values().flat_map(|page| page.data.iter())
    }

    pub fn keys(&self) -> impl Iterator<Item = &i64> {
        self.pages.values().flat_map(|page| page.data.keys())
    }

    pub fn values(&self) -> impl Iterator<Item = &Data> {
        self.pages.values().flat_map(|page| page.data.values())
    }
}

impl std::ops::Index<&i64> for Rows {
    type Output = Data;
    fn index(&self, id: &i64) -> &Data {
        self.get(id).expect("missing registry row")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_share_untouched_pages_and_preserve_order() {
        let mut rows = Rows::default();
        for id in [PAGE_SIZE, -1, 0, i64::MAX, PAGE_SIZE - 1, i64::MIN] {
            rows.insert(id, Arc::default());
        }
        let old = rows.clone();
        rows.insert(0, Arc::default());
        rows.remove(&PAGE_SIZE);
        rows.remove(&PAGE_SIZE);
        assert!(Arc::ptr_eq(&old.pages[&-1], &rows.pages[&-1]));
        assert!(!Arc::ptr_eq(&old.pages[&0], &rows.pages[&0]));
        assert!(old.get(&PAGE_SIZE).is_some());
        assert!(!rows.pages.contains_key(&1));
        assert_eq!(rows.len(), 5);
        assert_eq!(
            rows.keys().copied().collect::<Vec<_>>(),
            [i64::MIN, -1, 0, PAGE_SIZE - 1, i64::MAX]
        );
    }
}

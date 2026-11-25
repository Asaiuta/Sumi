//! Search-specific normalization over the shared bounded disk writer.
use crate::json_store::JsonStore;
use anyhow::Result;
use gpui_kit::Global;
use std::path::PathBuf;

pub const LIMIT: usize = 20;
pub struct HistoryStore {
    values: Vec<String>,
    pub errors: async_channel::Receiver<crate::i18n::Message>,
    store: JsonStore<Vec<String>>,
}
impl Global for HistoryStore {}
impl HistoryStore {
    pub fn open(path: PathBuf) -> Result<Self> {
        let mut store = JsonStore::<Vec<String>>::open(path, crate::tr!("search.recent_searches"))?;
        Ok(Self {
            values: normalize(std::mem::take(&mut store.initial)),
            errors: store.errors.clone(),
            store,
        })
    }
    pub fn values(&self) -> &[String] {
        &self.values
    }
    pub fn record(&mut self, value: &str) {
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        self.values.retain(|stored| stored != value);
        self.values.insert(0, value.to_owned());
        self.values.truncate(LIMIT);
        self.persist();
    }
    pub fn remove(&mut self, value: &str) {
        let length = self.values.len();
        self.values.retain(|stored| stored != value);
        if self.values.len() != length {
            self.persist();
        }
    }
    pub fn clear(&mut self) {
        if !self.values.is_empty() {
            self.values.clear();
            self.persist();
        }
    }
    fn persist(&self) {
        self.store.save(self.values.clone());
    }
}
pub(crate) fn normalize(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    values
        .into_iter()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty() && seen.insert(value.clone()))
        .take(LIMIT)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_has_one_normalized_owner_and_persists_mutations() {
        let directory = std::env::temp_dir().join(format!(
            "search-history-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let path = directory.join("history.json");
        std::fs::create_dir_all(&directory).unwrap();
        crate::json_store::write(&path, &[" first ", "first", "", "second"]).unwrap();

        {
            let mut history = HistoryStore::open(path.clone()).unwrap();
            assert_eq!(history.values(), ["first", "second"]);

            history.record(" second ");
            assert_eq!(history.values(), ["second", "first"]);

            history.remove("first");
            assert_eq!(history.values(), ["second"]);

            history.clear();
            assert!(history.values().is_empty());
        }

        let history = HistoryStore::open(path).unwrap();
        assert!(history.values().is_empty());
        drop(history);
        std::fs::remove_dir_all(directory).unwrap();
    }
}

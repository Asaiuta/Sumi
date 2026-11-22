//! Search-specific normalization over the shared bounded disk writer.
use crate::json_store::JsonStore;
use anyhow::Result;
use gpui_kit::Global;
use std::path::PathBuf;

pub const LIMIT: usize = 20;
pub struct HistoryStore {
    pub values: Vec<String>,
    pub errors: async_channel::Receiver<crate::i18n::Message>,
    store: JsonStore<Vec<String>>,
}
impl Global for HistoryStore {}
impl HistoryStore {
    pub fn open(path: PathBuf) -> Result<Self> {
        let store = JsonStore::<Vec<String>>::open(path, crate::tr!("search.recent_searches"))?;
        Ok(Self {
            values: normalize(store.initial.iter().cloned()),
            errors: store.errors.clone(),
            store,
        })
    }
    pub fn save(&mut self, values: &[String]) {
        self.values = normalize(values.iter().cloned());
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

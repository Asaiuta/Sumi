//! Shared, bounded background projection. Pages retain metadata; this owns only search text.
use crate::latest_request::LatestRequest;
use gpui_kit::{Context, EventEmitter, Task};
use std::sync::Arc;

#[derive(Default, Clone)]
pub struct SearchIndex {
    // Appending a provider page shares earlier normalized text with an in-flight filter.
    pages: Vec<Arc<Vec<(usize, String)>>>,
    all_words: bool,
    order: Option<Arc<Vec<usize>>>,
}
impl SearchIndex {
    pub fn build<'a>(rows: impl Iterator<Item = (usize, [&'a str; 3])>) -> Self {
        Self {
            all_words: false,
            order: None,
            pages: vec![Arc::new(
                rows.map(|(index, fields)| (index, fields.join("\0").to_lowercase()))
                    .collect(),
            )],
        }
    }
    /// Reindex one bounded provider page after deduplication, without normalizing again.
    pub fn remap(self, mut index: impl FnMut(usize) -> Option<usize>) -> Self {
        Self {
            all_words: self.all_words,
            order: None,
            pages: self
                .pages
                .into_iter()
                .map(|page| {
                    Arc::new(
                        Arc::unwrap_or_clone(page)
                            .into_iter()
                            .filter_map(|(old, text)| index(old).map(|new| (new, text)))
                            .collect(),
                    )
                })
                .collect(),
        }
    }
    pub fn append(&mut self, other: Self) {
        self.pages.extend(other.pages);
    }
    pub fn all_words(mut self) -> Self {
        self.all_words = true;
        self
    }
    /// Share normalized text while preserving an explicit playlist order.
    pub fn in_order(&self, order: Vec<usize>) -> Self {
        Self {
            order: Some(Arc::new(order)),
            ..self.clone()
        }
    }
    pub fn matching(&self, query: &str) -> Vec<usize> {
        if let Some(order) = &self.order {
            if query.is_empty() {
                return order.as_ref().clone();
            }
            let matching: std::collections::HashSet<_> = self.matches(query).collect();
            return order
                .iter()
                .copied()
                .filter(|i| matching.contains(i))
                .collect();
        }
        self.matches(query).collect()
    }
    fn matches<'a>(&'a self, query: &'a str) -> impl Iterator<Item = usize> + 'a {
        self.pages
            .iter()
            .flat_map(|p| p.iter())
            .filter(move |(_, text)| {
                if self.all_words {
                    query.split_whitespace().all(|word| text.contains(word))
                } else {
                    query.is_empty() || text.contains(query)
                }
            })
            .map(|(index, _)| *index)
    }
}

pub struct Changed;
#[derive(Default)]
pub struct TrackFilter {
    source: Arc<SearchIndex>,
    query: String,
    pub visible: Arc<Vec<usize>>,
    requests: LatestRequest<(Arc<SearchIndex>, String)>,
    task: Option<Task<()>>,
}
impl EventEmitter<Changed> for TrackFilter {}
impl TrackFilter {
    pub fn configure(&mut self, source: Arc<SearchIndex>, query: &str, cx: &mut Context<Self>) {
        let replaced = !Arc::ptr_eq(&self.source, &source);
        if !replaced && self.query == query {
            return;
        }
        self.source = source;
        self.query.clear();
        self.query.push_str(query);
        if replaced {
            // Old indices must never be interpreted against a replacement catalog.
            self.visible = Arc::default();
            cx.emit(Changed);
        }
        self.request(cx);
    }
    fn request(&mut self, cx: &mut Context<Self>) {
        self.requests
            .replace((self.source.clone(), self.query.clone()));
        self.pump(cx);
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, (index, query))) = self.requests.start() else {
            return;
        };
        let work = cx
            .background_executor()
            .spawn(async move { index.matching(&query) });
        self.task = Some(cx.spawn(async move |this, cx| {
            let visible = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if this.requests.finish(generation) {
                    this.visible = Arc::new(visible);
                    cx.emit(Changed);
                }
                this.pump(cx);
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_large_queries_reuse_normalized_storage() {
        let rows: Vec<_> = (0..10_000).map(|i| format!("Song {i:05} 中文")).collect();
        let index = SearchIndex::build(
            rows.iter()
                .enumerate()
                .map(|(i, title)| (i, [title.as_str(), "ARTIST", "ALBUM"])),
        );
        let storage = index.pages[0].as_ptr();
        for _ in 0..50 {
            assert_eq!(index.matching("song 09999"), [9999]);
            assert_eq!(index.matching("artist").len(), 10_000);
            assert_eq!(index.pages[0].as_ptr(), storage);
        }
    }
    #[test]
    fn normalized_page_append_shares_old_storage_and_preserves_indices() {
        let first = SearchIndex::build([(17, ["夜曲", "ARTIST", "Album"])].into_iter());
        let mut combined = first.clone();
        combined.append(SearchIndex::build(
            [(29, ["Second", "歌手", "Other"])].into_iter(),
        ));
        assert!(Arc::ptr_eq(&first.pages[0], &combined.pages[0]));
        assert_eq!(first.matching(""), vec![17]);
        assert_eq!(combined.matching(""), vec![17, 29]);
        assert_eq!(combined.matching("artist"), vec![17]);
        assert_eq!(combined.matching("歌手"), vec![29]);
        assert!(combined.matching("曲artist").is_empty());
    }
    #[test]
    fn deduplicated_page_uses_destination_indices() {
        let page = SearchIndex::build(
            [
                (0, ["Already present", "", ""]),
                (1, ["New", "Singer", ""]),
                (2, ["Next", "", ""]),
            ]
            .into_iter(),
        );
        let destinations = [None, Some(200), Some(201)];
        let page = page.remap(|i| destinations[i]);
        assert_eq!(page.matching(""), vec![200, 201]);
        assert_eq!(page.matching("singer"), vec![200]);
        assert!(page.matching("already").is_empty());
    }
    #[test]
    fn pending_filter_replaces_query_and_source_together() {
        let old = Arc::new(SearchIndex::build([(8, ["old", "", ""])].into_iter()));
        let new = Arc::new(SearchIndex::build([(3, ["latest", "", ""])].into_iter()));
        let mut lane = LatestRequest::default();
        lane.replace((old, String::new()));
        let (first, (old, query)) = lane.start().unwrap();
        for query in ["l", "late", "latest"] {
            lane.replace((new.clone(), query.into()));
        }
        assert!(lane.start().is_none());
        assert_eq!(old.matching(&query), vec![8]);
        assert!(!lane.finish(first));
        let (last, (source, query)) = lane.start().unwrap();
        assert!(Arc::ptr_eq(&source, &new));
        assert_eq!(source.matching(&query), vec![3]);
        assert!(lane.finish(last));
        assert!(lane.start().is_none());
    }
}

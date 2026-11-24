//! Shared, bounded background projection. Pages retain metadata; this owns only search text.
pub mod album;
use crate::{
    latest_request::LatestRequest,
    track_sort::{Field, Key, Sort, Values},
};
use gpui_kit::{Context, EventEmitter, Task};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering as AtomicOrdering},
};

#[derive(Default, Clone)]
pub struct SearchIndex {
    // Appending a provider page shares earlier normalized text with an in-flight filter.
    pages: Vec<Arc<Vec<(usize, String, Values)>>>,
    all_words: bool,
    local: Option<(
        Arc<crate::model::Library>,
        crate::local_catalog::TrackFilter,
    )>,
    order: Option<Arc<Vec<usize>>>,
    album_discs: Option<Arc<std::collections::HashMap<usize, u32>>>,
}
impl SearchIndex {
    pub fn build<'a>(rows: impl Iterator<Item = (usize, [&'a str; 3])>) -> Self {
        Self {
            all_words: false,
            local: None,
            order: None,
            album_discs: None,
            pages: vec![Arc::new(
                rows.map(|(index, fields)| {
                    (index, fields.join("\0").to_lowercase(), Values::default())
                })
                .collect(),
            )],
        }
    }
    pub fn with_values(mut self, mut values: impl FnMut(usize) -> Values) -> Self {
        for page in &mut self.pages {
            for (index, _, value) in Arc::make_mut(page) {
                *value = values(*index);
            }
        }
        self
    }
    #[cfg(test)]
    pub fn sorted_order(&self, sort: Sort) -> Vec<usize> {
        self.sorted_order_inner(sort, None).unwrap_or_default()
    }
    fn sorted_order_cancellable(&self, sort: Sort, cancelled: &AtomicBool) -> Option<Vec<usize>> {
        self.sorted_order_inner(sort, Some(cancelled))
    }
    fn sorted_order_inner(&self, sort: Sort, cancelled: Option<&AtomicBool>) -> Option<Vec<usize>> {
        let base = self.matching_inner("", cancelled)?;
        if sort.field == Field::Default {
            let mut result = base;
            if let Some(discs) = &self.album_discs {
                result.sort_by_key(|i| discs.get(i).copied().unwrap_or(1));
            }
            if is_cancelled(cancelled) {
                return None;
            }
            if sort.descending {
                result.reverse();
            }
            return Some(result);
        }
        let mut by_index = std::collections::HashMap::new();
        for page in &self.pages {
            for (index, text, values) in page.iter() {
                if is_cancelled(cancelled) {
                    return None;
                }
                by_index.insert(*index, (text, values));
            }
        }
        let mut keyed = Vec::with_capacity(base.len());
        for index in base {
            if is_cancelled(cancelled) {
                return None;
            }
            if let Some((text, values)) = by_index.get(&index) {
                keyed.push((index, Key::new(text, values, sort.field), &values.identity));
            }
        }
        keyed.sort_by(|a, b| {
            let result =
                a.1.compare(&b.1)
                    .then_with(|| a.2.cmp(b.2))
                    .then_with(|| a.0.cmp(&b.0));
            if sort.descending {
                result.reverse()
            } else {
                result
            }
        });
        if is_cancelled(cancelled) {
            return None;
        }
        Some(keyed.into_iter().map(|(i, _, _)| i).collect())
    }
    #[cfg(test)]
    pub fn matching_order(&self, query: &str, order: &[usize]) -> Vec<usize> {
        self.matching_order_inner(query, order, None)
            .unwrap_or_default()
    }
    fn matching_order_cancellable(
        &self,
        query: &str,
        order: &[usize],
        cancelled: &AtomicBool,
    ) -> Option<Vec<usize>> {
        self.matching_order_inner(query, order, Some(cancelled))
    }
    fn matching_order_inner(
        &self,
        query: &str,
        order: &[usize],
        cancelled: Option<&AtomicBool>,
    ) -> Option<Vec<usize>> {
        if query.is_empty() {
            return (!is_cancelled(cancelled)).then(|| order.to_vec());
        }
        let matching: std::collections::HashSet<_> = self
            .collect_matches(query, cancelled)?
            .into_iter()
            .collect();
        let mut visible = Vec::with_capacity(order.len().min(matching.len()));
        for index in order.iter().copied() {
            if is_cancelled(cancelled) {
                return None;
            }
            if matching.contains(&index) {
                visible.push(index);
            }
        }
        Some(visible)
    }
    /// Reindex one bounded provider page after deduplication, without normalizing again.
    pub fn remap(self, mut index: impl FnMut(usize) -> Option<usize>) -> Self {
        Self {
            all_words: self.all_words,
            local: self.local,
            order: None,
            album_discs: self.album_discs,
            pages: self
                .pages
                .into_iter()
                .map(|page| {
                    Arc::new(
                        Arc::unwrap_or_clone(page)
                            .into_iter()
                            .filter_map(|(old, text, values)| {
                                index(old).map(|new| (new, text, values))
                            })
                            .collect(),
                    )
                })
                .collect(),
        }
    }
    pub fn append(&mut self, other: Self) {
        self.pages.extend(other.pages);
    }
    pub fn with_album_discs(mut self, discs: std::collections::HashMap<usize, u32>) -> Self {
        self.album_discs = Some(Arc::new(discs));
        self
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
    pub fn scoped(
        &self,
        library: Arc<crate::model::Library>,
        scope: crate::local_catalog::TrackFilter,
    ) -> Self {
        Self {
            local: Some((library, scope)),
            ..self.clone()
        }
    }
    #[cfg(test)]
    pub fn matching(&self, query: &str) -> Vec<usize> {
        self.matching_inner(query, None).unwrap_or_default()
    }
    fn matching_inner(&self, query: &str, cancelled: Option<&AtomicBool>) -> Option<Vec<usize>> {
        if let Some(order) = &self.order {
            if query.is_empty() {
                return (!is_cancelled(cancelled)).then(|| order.as_ref().clone());
            }
            let matching: std::collections::HashSet<_> = self
                .collect_matches(query, cancelled)?
                .into_iter()
                .collect();
            let mut rows = Vec::with_capacity(order.len().min(matching.len()));
            for index in order.iter().copied() {
                if is_cancelled(cancelled) {
                    return None;
                }
                if matching.contains(&index) {
                    rows.push(index);
                }
            }
            return Some(rows);
        }
        let rows = self.collect_matches(query, cancelled)?;
        let rows = match &self.local {
            Some((library, scope)) => scope.restrict(library, rows),
            None => rows,
        };
        (!is_cancelled(cancelled)).then_some(rows)
    }
    fn collect_matches(&self, query: &str, cancelled: Option<&AtomicBool>) -> Option<Vec<usize>> {
        let mut rows = Vec::new();
        for page in &self.pages {
            for (index, text, _) in page.iter() {
                if is_cancelled(cancelled) {
                    return None;
                }
                let matches = if self.all_words {
                    query.split_whitespace().all(|word| text.contains(word))
                } else {
                    query.is_empty() || text.contains(query)
                };
                if matches {
                    rows.push(*index);
                }
            }
        }
        Some(rows)
    }
}

fn is_cancelled(cancelled: Option<&AtomicBool>) -> bool {
    cancelled.is_some_and(|flag| flag.load(AtomicOrdering::Acquire))
}

pub struct Changed;
#[derive(Default)]
pub struct TrackFilter {
    source: Arc<SearchIndex>,
    query: String,
    sort: Sort,
    ordered: Option<Arc<Vec<usize>>>,
    pub visible: Arc<Vec<usize>>,
    pub album: Arc<album::Layout>,
    requests: LatestRequest<(Arc<SearchIndex>, String, Sort)>,
    task: Option<Task<()>>,
    task_generation: Option<u64>,
    cancel: Option<Arc<AtomicBool>>,
}
impl EventEmitter<Changed> for TrackFilter {}
impl TrackFilter {
    pub fn configure(&mut self, source: Arc<SearchIndex>, query: &str, cx: &mut Context<Self>) {
        self.configure_sorted(source, query, Sort::default(), cx);
    }
    pub fn configure_sorted(
        &mut self,
        source: Arc<SearchIndex>,
        query: &str,
        sort: Sort,
        cx: &mut Context<Self>,
    ) {
        let replaced = !Arc::ptr_eq(&self.source, &source);
        if !replaced && self.query == query && self.sort == sort {
            return;
        }
        if replaced || self.sort != sort {
            self.ordered = None;
        }
        if replaced {
            if let Some(cancel) = self.cancel.take() {
                cancel.store(true, AtomicOrdering::Release);
            }
            self.task.take();
            self.task_generation = None;
            self.requests.abandon_running();
        }
        self.sort = sort;
        self.source = source;
        self.query.clear();
        self.query.push_str(query);
        if replaced {
            // Old indices must never be interpreted against a replacement catalog.
            self.visible = Arc::default();
            self.album = Arc::default();
            cx.emit(Changed);
        }
        self.request(cx);
    }
    fn request(&mut self, cx: &mut Context<Self>) {
        self.requests
            .replace((self.source.clone(), self.query.clone(), self.sort));
        self.pump(cx);
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, (index, query, sort))) = self.requests.start() else {
            return;
        };
        let cached = self.ordered.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let ordered = match cached {
                Some(ordered) => ordered,
                None => Arc::new(index.sorted_order_cancellable(sort, &worker_cancel)?),
            };
            let visible = index.matching_order_cancellable(&query, &ordered, &worker_cancel)?;
            if worker_cancel.load(AtomicOrdering::Acquire) {
                return None;
            }
            let album =
                album::Layout::build_cancellable(&index, sort, &ordered, &visible, &worker_cancel)?;
            Some((index, sort, ordered, visible, album))
        });
        self.cancel = Some(cancel);
        self.task_generation = Some(generation);
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.task_generation == Some(generation) {
                    this.task = None;
                    this.task_generation = None;
                    this.cancel = None;
                }
                let current = this.requests.finish(generation);
                if let Some((index, sort, ordered, visible, album)) = result {
                    // Even an obsolete query may warm the order for the next keystroke.
                    if Arc::ptr_eq(&this.source, &index) && this.sort == sort {
                        this.ordered = Some(ordered);
                    }
                    if current {
                        this.visible = Arc::new(visible);
                        this.album = Arc::new(album);
                        cx.emit(Changed);
                    }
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
    fn pinyin_numeric_sort_all_fields_preserves_default_and_filter_order() {
        let titles = ["中国10", "阿尔法", "中国2", "北京"];
        let index = SearchIndex::build(titles.iter().enumerate().map(|(i, t)| (i, [*t, *t, *t])))
            .with_values(|i| Values {
                identity: i.to_string(),
                path: titles[i].into(),
                duration: Some([40., 10., 30., 20.][i]),
                size: Some([40, 10, 30, 20][i]),
                modified: Some([40., 10., 30., 20.][i]),
                created: Some([40., 10., 30., 20.][i]),
                track: Some([40, 10, 30, 20][i]),
            });
        for field in Field::ALL.into_iter().filter(|f| *f != Field::Default) {
            let ascending = index.sorted_order(Sort {
                field,
                descending: false,
            });
            assert_eq!(ascending, [1, 3, 2, 0], "{field:?}");
            assert_eq!(
                index.sorted_order(Sort {
                    field,
                    descending: true
                }),
                [0, 2, 3, 1],
                "{field:?}"
            );
            assert_eq!(index.matching_order("中国", &ascending), [2, 0]);
        }
        let ordered = index.in_order(vec![2, 0, 3, 1]);
        assert_eq!(ordered.sorted_order(Sort::default()), [2, 0, 3, 1]);
        assert_eq!(
            ordered.sorted_order(Sort {
                field: Field::Default,
                descending: true
            }),
            [1, 3, 0, 2]
        );
        let mixed = ["zebra10", "北京", "Álpha", "阿尔法", "Zebra2"];
        let mut order: Vec<_> = mixed
            .iter()
            .map(|text| (crate::track_sort::text_key(text), *text))
            .collect();
        order.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            order.iter().map(|(_, s)| *s).collect::<Vec<_>>(),
            ["阿尔法", "北京", "Álpha", "Zebra2", "zebra10"]
        );
    }
    #[test]
    fn missing_numeric_values_and_large_integers_have_total_stable_order() {
        let index = SearchIndex::build(
            [(0, ["A", "", ""]), (1, ["A", "", ""]), (2, ["A", "", ""])].into_iter(),
        )
        .with_values(|i| Values {
            identity: i.to_string(),
            size: [Some(u64::MAX), None, Some(u64::MAX - 1)][i],
            duration: [Some(f64::NAN), Some(2.), Some(1.)][i],
            ..Default::default()
        });
        assert_eq!(
            index.sorted_order(Sort {
                field: Field::Size,
                descending: false
            }),
            [1, 2, 0]
        );
        assert_eq!(
            index.sorted_order(Sort {
                field: Field::Duration,
                descending: false
            }),
            [0, 2, 1]
        );
    }
    #[test]
    #[ignore = "explicit 50k projection benchmark"]
    fn fifty_thousand_sort_filter_benchmark() {
        use std::time::Instant;
        let rows: Vec<_> = (0..50_000).rev().map(|i| format!("中国音乐 {i}")).collect();
        let start = Instant::now();
        let index = SearchIndex::build(
            rows.iter()
                .enumerate()
                .map(|(i, t)| (i, [t.as_str(), "艺术家", "专辑"])),
        );
        let built = start.elapsed();
        let start = Instant::now();
        let order = index.sorted_order(Sort {
            field: Field::Title,
            descending: false,
        });
        let sorted = start.elapsed();
        let start = Instant::now();
        for _ in 0..50 {
            assert_eq!(index.matching_order("49999", &order), [0]);
        }
        let filtered = start.elapsed();
        assert_eq!(order.len(), 50_000);
        assert_eq!(order[0], 49_999);
        let key_bytes: usize = rows
            .iter()
            .map(|s| crate::track_sort::text_key(s).len())
            .sum();
        eprintln!(
            "rows=50000 index_ms={} sort_ms={} 50_filters_ms={} order_bytes={} title_key_bytes={}",
            built.as_millis(),
            sorted.as_millis(),
            filtered.as_millis(),
            order.len() * size_of::<usize>(),
            key_bytes
        );
    }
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
    fn pending_filter_replaces_query_source_and_order_together() {
        let old = Arc::new(SearchIndex::build([(8, ["old", "", ""])].into_iter()));
        let new = Arc::new(SearchIndex::build(
            [(3, ["latest 2", "", ""]), (4, ["latest 10", "", ""])].into_iter(),
        ));
        let mut lane = LatestRequest::default();
        lane.replace((old, String::new(), Sort::default()));
        let (first, (old, query, sort)) = lane.start().unwrap();
        for query in ["l", "late", "latest"] {
            lane.replace((
                new.clone(),
                query.into(),
                Sort {
                    field: Field::Title,
                    descending: false,
                },
            ));
        }
        let descending = Sort {
            field: Field::Title,
            descending: true,
        };
        lane.replace((new.clone(), "latest".into(), descending));
        assert!(lane.start().is_none());
        assert_eq!(old.matching_order(&query, &old.sorted_order(sort)), [8]);
        assert!(!lane.finish(first));
        let (last, (source, query, sort)) = lane.start().unwrap();
        assert!(Arc::ptr_eq(&source, &new));
        assert_eq!(sort, descending);
        let order = source.sorted_order(sort);
        assert_eq!(source.matching_order(&query, &order), [4, 3]);
        assert_eq!(source.matching_order("2", &order), [3]);
        assert!(lane.finish(last));
        assert!(lane.start().is_none());
    }
}

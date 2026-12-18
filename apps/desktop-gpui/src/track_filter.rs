//! Shared, bounded background projection. Pages retain metadata; this owns only search text.
pub mod album;
use crate::{
    latest_request::LatestRequest,
    track_sort::{Field, Key, Sort, Values},
};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering as AtomicOrdering},
};

pub(crate) type IndexRestriction = Arc<dyn Fn(&AtomicBool) -> Option<Vec<usize>> + Send + Sync>;

#[derive(Clone, Default)]
struct SearchPage {
    text: String,
    rows: Vec<SearchRow>,
}

#[derive(Clone)]
struct SearchRow {
    index: usize,
    start: usize,
    end: usize,
    values: Values,
}

impl SearchPage {
    fn text_of(&self, row: &SearchRow) -> &str {
        &self.text[row.start..row.end]
    }
}

#[derive(Default, Clone)]
pub struct SearchIndex {
    // Appending a provider page shares earlier normalized text with an in-flight filter.
    pages: Vec<Arc<SearchPage>>,
    all_words: bool,
    order: Option<Arc<Vec<usize>>>,
    album_discs: Option<Arc<std::collections::HashMap<usize, u32>>>,
}
impl SearchIndex {
    /// The first three fields drive sorting; every field participates in search.
    pub fn build<S: AsRef<str>, const FIELD_COUNT: usize>(
        rows: impl Iterator<Item = (usize, [S; FIELD_COUNT])>,
    ) -> Self {
        let mut text = String::new();
        let mut entries = Vec::new();
        for (index, fields) in rows {
            let start = text.len();
            let refs = fields.each_ref().map(AsRef::as_ref);
            for (field_idx, value) in refs.iter().enumerate() {
                // Keep fields 0..3 at fixed `\0` slots for Key::new sorting; skip
                // duplicate trailing search-only fields (e.g. file_name == label).
                if field_idx >= 3 && (value.is_empty() || refs[..field_idx].contains(value)) {
                    continue;
                }
                if field_idx > 0 {
                    text.push('\0');
                }
                for ch in value.chars() {
                    for lower in ch.to_lowercase() {
                        text.push(lower);
                    }
                }
            }
            let end = text.len();
            entries.push(SearchRow {
                index,
                start,
                end,
                values: Values::default(),
            });
        }
        text.shrink_to_fit();
        entries.shrink_to_fit();
        Self {
            all_words: false,
            order: None,
            album_discs: None,
            pages: vec![Arc::new(SearchPage {
                text,
                rows: entries,
            })],
        }
    }
    pub fn with_values(mut self, mut values: impl FnMut(usize) -> Values) -> Self {
        for page in &mut self.pages {
            for row in &mut Arc::make_mut(page).rows {
                row.values = values(row.index);
            }
        }
        self
    }
    #[cfg(test)]
    pub fn sorted_order(&self, sort: Sort) -> Vec<usize> {
        self.sorted_order_cancellable(sort, &AtomicBool::new(false), None)
            .unwrap_or_default()
    }
    fn sorted_order_cancellable(
        &self,
        sort: Sort,
        cancelled: &AtomicBool,
        restriction: Option<&IndexRestriction>,
    ) -> Option<Vec<usize>> {
        let base = match restriction {
            Some(restrict) => restrict(cancelled)?,
            None => self.matching_inner("", cancelled)?,
        };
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
            for row in &page.rows {
                if is_cancelled(cancelled) {
                    return None;
                }
                by_index.insert(row.index, (page.text_of(row), &row.values));
            }
        }
        let mut keyed = Vec::with_capacity(base.len());
        for index in base {
            if is_cancelled(cancelled) {
                return None;
            }
            if let Some(&(text, values)) = by_index.get(&index) {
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
        self.matching_order_cancellable(query, order, &AtomicBool::new(false))
            .unwrap_or_default()
    }
    fn matching_order_cancellable(
        &self,
        query: &str,
        order: &[usize],
        cancelled: &AtomicBool,
    ) -> Option<Vec<usize>> {
        if query.is_empty() {
            let mut visible = Vec::with_capacity(order.len());
            for index in order.iter().copied() {
                if is_cancelled(cancelled) {
                    return None;
                }
                visible.push(index);
            }
            return Some(visible);
        }
        let mut matching = std::collections::HashSet::new();
        self.for_each_match(query, cancelled, |index| {
            matching.insert(index);
        })?;
        if is_cancelled(cancelled) {
            return None;
        }
        let mut visible = Vec::with_capacity(order.len().min(matching.len()));
        for index in order.iter().copied() {
            if is_cancelled(cancelled) {
                return None;
            }
            if matching.contains(&index) {
                visible.push(index);
            }
        }
        (!is_cancelled(cancelled)).then_some(visible)
    }
    /// Reindex one bounded provider page after deduplication, without normalizing again.
    pub fn remap(self, mut index: impl FnMut(usize) -> Option<usize>) -> Self {
        Self {
            all_words: self.all_words,
            order: None,
            album_discs: self.album_discs,
            pages: self
                .pages
                .into_iter()
                .map(|page| {
                    let mut owned = Arc::unwrap_or_clone(page);
                    owned.rows = owned
                        .rows
                        .into_iter()
                        .filter_map(|mut row| {
                            index(row.index).map(|new| {
                                row.index = new;
                                row
                            })
                        })
                        .collect();
                    Arc::new(owned)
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
    fn disc_numbers_cancellable(
        &self,
        indices: &[usize],
        cancelled: &AtomicBool,
    ) -> Option<std::collections::HashMap<usize, u32>> {
        let wanted: std::collections::HashSet<_> = indices.iter().copied().collect();
        let mut discs = std::collections::HashMap::with_capacity(indices.len());
        for page in &self.pages {
            for row in &page.rows {
                if is_cancelled(cancelled) {
                    return None;
                }
                if wanted.contains(&row.index) {
                    discs.insert(row.index, row.values.disc.unwrap_or(1).max(1));
                }
            }
        }
        Some(discs)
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
    #[cfg(test)]
    pub fn matching(&self, query: &str) -> Vec<usize> {
        self.matching_inner(query, &AtomicBool::new(false))
            .unwrap_or_default()
    }
    fn matching_inner(&self, query: &str, cancelled: &AtomicBool) -> Option<Vec<usize>> {
        if let Some(order) = &self.order {
            return self.matching_order_cancellable(query, order, cancelled);
        }
        let rows = self.collect_matches(query, cancelled)?;
        (!is_cancelled(cancelled)).then_some(rows)
    }
    fn collect_matches(&self, query: &str, cancelled: &AtomicBool) -> Option<Vec<usize>> {
        let mut rows = Vec::new();
        self.for_each_match(query, cancelled, |index| rows.push(index))?;
        Some(rows)
    }

    fn for_each_match(
        &self,
        query: &str,
        cancelled: &AtomicBool,
        mut visit: impl FnMut(usize),
    ) -> Option<()> {
        if is_cancelled(cancelled) {
            return None;
        }
        for page in &self.pages {
            for row in &page.rows {
                if is_cancelled(cancelled) {
                    return None;
                }
                let text = page.text_of(row);
                let matches = if self.all_words {
                    query.split_whitespace().all(|word| text.contains(word))
                } else {
                    query.is_empty() || text.contains(query)
                };
                if matches {
                    visit(row.index);
                }
            }
        }
        Some(())
    }
}

fn is_cancelled(cancelled: &AtomicBool) -> bool {
    cancelled.load(AtomicOrdering::Acquire)
}

pub struct Changed;
pub struct QueryChanged;
pub struct TrackFilter {
    pub input: Entity<InputState>,
    _input: Subscription,
    source: Arc<SearchIndex>,
    query: String,
    sort: Sort,
    restriction: Option<IndexRestriction>,
    scope_revision: Option<u64>,
    local_album: bool,
    ordered: Option<Arc<Vec<usize>>>,
    pub visible: Arc<Vec<usize>>,
    pub album: Arc<album::Layout>,
    requests: LatestRequest<(Arc<SearchIndex>, String, Sort)>,
    task: Option<Task<()>>,
    cancel: Option<Arc<AtomicBool>>,
}
impl EventEmitter<Changed> for TrackFilter {}
impl EventEmitter<QueryChanged> for TrackFilter {}
impl TrackFilter {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| crate::text_input::localized_state("assets.search", window, cx));
        let subscription = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                let query = this.input.read(cx).value().trim().to_lowercase();
                if query != this.query {
                    this.query = query;
                    this.request(cx);
                }
                cx.emit(QueryChanged);
            }
        });
        Self {
            input,
            _input: subscription,
            source: Arc::default(),
            query: String::new(),
            sort: Sort::default(),
            restriction: None,
            scope_revision: None,
            local_album: false,
            ordered: None,
            visible: Arc::default(),
            album: Arc::default(),
            requests: LatestRequest::default(),
            task: None,
            cancel: None,
        }
    }

    pub fn configure(&mut self, source: Arc<SearchIndex>, cx: &mut Context<Self>) {
        self.configure_sorted(source, Sort::default(), cx);
    }
    pub fn configure_sorted(
        &mut self,
        source: Arc<SearchIndex>,
        sort: Sort,
        cx: &mut Context<Self>,
    ) {
        self.configure_with_restriction(source, sort, None, None, false, cx);
    }

    pub(crate) fn configure_sorted_with_restriction(
        &mut self,
        source: Arc<SearchIndex>,
        sort: Sort,
        restriction: IndexRestriction,
        scope_revision: Option<u64>,
        local_album: bool,
        cx: &mut Context<Self>,
    ) {
        self.configure_with_restriction(
            source,
            sort,
            Some(restriction),
            scope_revision,
            local_album,
            cx,
        );
    }

    fn configure_with_restriction(
        &mut self,
        source: Arc<SearchIndex>,
        sort: Sort,
        restriction: Option<IndexRestriction>,
        scope_revision: Option<u64>,
        local_album: bool,
        cx: &mut Context<Self>,
    ) {
        let query = self.input.read(cx).value().trim().to_lowercase();
        let replaced = !Arc::ptr_eq(&self.source, &source);
        let restriction_changed = self.scope_revision != scope_revision
            || self.local_album != local_album
            || self.restriction.is_some() != restriction.is_some();
        if !replaced && !restriction_changed && self.query == query && self.sort == sort {
            return;
        }
        if replaced || restriction_changed || self.sort != sort {
            self.ordered = None;
        }
        // Keep the lane occupied until the synchronous CPU work acknowledges cancellation.
        if (replaced || restriction_changed)
            && let Some(cancel) = &self.cancel
        {
            cancel.store(true, AtomicOrdering::Release);
        }
        self.sort = sort;
        self.source = source;
        self.restriction = restriction;
        self.scope_revision = scope_revision;
        self.local_album = local_album;
        self.query = query;
        if replaced || restriction_changed {
            // Old indices must never be interpreted against a replacement catalog.
            self.visible = Arc::default();
            self.album = Arc::default();
            cx.emit(Changed);
        }
        self.request(cx);
    }
    fn request(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = &self.cancel {
            // Keep the lane occupied until the worker acknowledges cancellation.
            cancel.store(true, AtomicOrdering::Release);
        }
        self.requests
            .replace((self.source.clone(), self.query.clone(), self.sort));
        self.pump(cx);
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, (index, query, sort))) = self.requests.start() else {
            return;
        };
        let cached = self.ordered.clone();
        let restriction = self.restriction.clone();
        let scope_revision = self.scope_revision;
        let local_album = self.local_album;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let ordered = match cached {
                Some(ordered) => ordered,
                None => Arc::new(index.sorted_order_cancellable(
                    sort,
                    &worker_cancel,
                    restriction.as_ref(),
                )?),
            };
            let visible = index.matching_order_cancellable(&query, &ordered, &worker_cancel)?;
            if worker_cancel.load(AtomicOrdering::Acquire) {
                return None;
            }
            let local_album_discs = if local_album {
                Some(index.disc_numbers_cancellable(&ordered, &worker_cancel)?)
            } else {
                None
            };
            let album = album::Layout::build_cancellable(
                &index,
                sort,
                &ordered,
                &visible,
                local_album_discs.as_ref(),
                &worker_cancel,
            )?;
            Some((
                index,
                sort,
                scope_revision,
                local_album,
                ordered,
                visible,
                album,
            ))
        });
        self.cancel = Some(cancel);
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                this.cancel = None;
                let current = this.requests.finish(generation);
                if let Some((index, sort, scope_revision, local_album, ordered, visible, album)) =
                    result
                {
                    // Even an obsolete query may warm the order for the next keystroke.
                    if Arc::ptr_eq(&this.source, &index)
                        && this.sort == sort
                        && this.scope_revision == scope_revision
                        && this.local_album == local_album
                    {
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
    use super::{Arc, Field, LatestRequest, SearchIndex, Sort, Values};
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
                disc: None,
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
        let storage = index.pages[0].text.as_ptr();
        for _ in 0..50 {
            assert_eq!(index.matching("song 09999"), [9999]);
            assert_eq!(index.matching("artist").len(), 10_000);
            assert_eq!(index.pages[0].text.as_ptr(), storage);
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

    #[test]
    fn matching_stops_after_query_cancellation() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let index =
            SearchIndex::build([(0, ["first", "", ""]), (1, ["second", "", ""])].into_iter());
        let cancelled = AtomicBool::new(false);
        let mut visited = 0;
        let result = index.for_each_match("", &cancelled, |_| {
            visited += 1;
            cancelled.store(true, Ordering::Release);
        });

        assert!(result.is_none());
        assert_eq!(visited, 1);
    }
}

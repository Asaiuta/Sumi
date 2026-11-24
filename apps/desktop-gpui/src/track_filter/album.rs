//! Multi-disc headings share the song's virtual row, preserving action indices.
use crate::{navigation::Route, track_sort::Sort};
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
pub struct Layout {
    /// Visible row, disc number, complete disc song count.
    pub headers: Vec<(usize, u32, usize)>,
    pub numbers: Vec<usize>,
}
impl Layout {
    #[cfg(test)]
    pub(super) fn build(
        index: &super::SearchIndex,
        sort: Sort,
        order: &[usize],
        visible: &[usize],
    ) -> Self {
        Self::build_inner(index, sort, order, visible, None).unwrap_or_default()
    }
    pub(super) fn build_cancellable(
        index: &super::SearchIndex,
        sort: Sort,
        order: &[usize],
        visible: &[usize],
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Option<Self> {
        Self::build_inner(index, sort, order, visible, Some(cancelled))
    }
    fn build_inner(
        index: &super::SearchIndex,
        sort: Sort,
        order: &[usize],
        visible: &[usize],
        cancelled: Option<&std::sync::atomic::AtomicBool>,
    ) -> Option<Self> {
        if sort != Sort::default() {
            return Some(Self::default());
        }
        if let Some(discs) = &index.album_discs {
            Self::for_album(
                order,
                visible,
                |i| discs.get(&i).copied().unwrap_or(1),
                cancelled,
            )
        } else if let Some((library, scope)) = &index.local
            && matches!(scope.route, Route::Album(_))
        {
            Self::for_album(
                order,
                visible,
                |i| library.tracks[i].disc_number.unwrap_or(1).max(1),
                cancelled,
            )
        } else {
            Some(Self::default())
        }
    }
    fn for_album(
        order: &[usize],
        visible: &[usize],
        disc: impl Fn(usize) -> u32,
        cancelled: Option<&std::sync::atomic::AtomicBool>,
    ) -> Option<Self> {
        let mut counts = BTreeMap::new();
        let mut numbers = HashMap::with_capacity(order.len());
        for &i in order {
            if cancelled.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
                return None;
            }
            let count = counts.entry(disc(i)).or_insert(0);
            *count += 1;
            numbers.insert(i, *count);
        }
        if counts.len() < 2 {
            return Some(Self::default());
        }
        let mut result = Self::default();
        let mut previous = None;
        for (row, &i) in visible.iter().enumerate() {
            if cancelled.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
                return None;
            }
            let d = disc(i);
            if previous != Some(d) {
                result.headers.push((row, d, counts[&d]));
                previous = Some(d);
            }
            result.numbers.push(numbers[&i]);
        }
        Some(result)
    }
    pub fn wrap(
        &self,
        row: usize,
        track: gpui_kit::AnyElement,
        cx: &gpui_kit::App,
    ) -> gpui_kit::AnyElement {
        use gpui_kit::*;
        let Ok(index) = self.headers.binary_search_by_key(&row, |h| h.0) else {
            return track;
        };
        let (_, disc, count) = self.headers[index];
        let colors = crate::theme::colors(cx);
        div()
            .child(
                div()
                    .mx(px(24.))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .text_color(rgb(colors.muted))
                    .text_size(px(14.))
                    .child(crate::assets::icon("account.albums", 16., colors.accent))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("CD {disc}")),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .opacity(0.5)
                            .child(crate::tf!("daily.songs", count = count)),
                    ),
            )
            .child(track)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        local_catalog::{Collections, TrackFilter},
        model::Library,
        navigation::Route,
        track_sort::{Field, Sort},
    };
    use std::sync::Arc;
    #[test]
    fn album_disc_counts_and_numbers_survive_filter_and_explicit_sort_flattens() {
        let library: Library = serde_json::from_value(serde_json::json!({
            "revision":"1","total_count":4,"total_size_bytes":0,"tracks":[
                {"track_key":1,"media_id":"a","file_name":"a.wav","title":"Alpha","album":"Double","disc_number":2,"track_number":2},
                {"track_key":2,"media_id":"b","file_name":"b.wav","title":"Beta","album":"Double","disc_number":1,"track_number":2},
                {"track_key":3,"media_id":"c","file_name":"c.wav","title":"First","album":"Double","track_number":1},
                {"track_key":4,"media_id":"d","file_name":"d.wav","title":"Delta","album":"Double","disc_number":2,"track_number":1}
            ]})).unwrap();
        let library = Arc::new(library);
        let index = Collections::build(&library).search.scoped(
            library,
            TrackFilter {
                route: Route::Album("Double".into()),
                ..Default::default()
            },
        );
        let order = index.sorted_order(Sort::default());
        assert_eq!(order, [2, 1, 3, 0]);
        let all = super::Layout::build(&index, Sort::default(), &order, &order);
        assert_eq!(all.headers, [(0, 1, 2), (2, 2, 2)]);
        assert_eq!(all.numbers, [1, 2, 1, 2]);
        let visible = index.matching_order("alpha", &order);
        let filtered = super::Layout::build(&index, Sort::default(), &order, &visible);
        assert_eq!(filtered.headers, [(0, 2, 2)]);
        assert_eq!(filtered.numbers, [2]);
        assert!(
            super::Layout::build(
                &index,
                Sort {
                    field: Field::Title,
                    descending: false
                },
                &order,
                &order
            )
            .headers
            .is_empty()
        );
    }
}

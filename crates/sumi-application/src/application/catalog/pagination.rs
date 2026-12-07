use super::{
    CatalogEntry, CatalogError, CatalogId, CatalogQuery,
    types::{MAX_NORMALIZED_PAGE_SIZE, Provider},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CatalogPosition {
    NcmOffset(u64),
    Page(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Continuation {
    query: CatalogQuery,
    next_position: CatalogPosition,
    previous_page_ids: Vec<CatalogId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogPageRequest {
    query: CatalogQuery,
    position: CatalogPosition,
    previous_page_ids: Vec<CatalogId>,
}

impl CatalogPageRequest {
    pub(crate) fn first(query: CatalogQuery) -> Self {
        let position = match query.provider() {
            Provider::Ncm => CatalogPosition::NcmOffset(0),
            Provider::Qq | Provider::Kugou => CatalogPosition::Page(1),
        };
        Self {
            query,
            position,
            previous_page_ids: Vec::new(),
        }
    }

    pub(crate) fn from_continuation(
        query: CatalogQuery,
        continuation: Option<Continuation>,
    ) -> Result<Self, CatalogError> {
        let Some(continuation) = continuation else {
            return Ok(Self::first(query));
        };

        if continuation.query != query {
            return Err(CatalogError::ContinuationMismatch);
        }
        let position_matches_provider = matches!(
            (continuation.next_position, query.provider()),
            (CatalogPosition::NcmOffset(_), Provider::Ncm)
                | (CatalogPosition::Page(_), Provider::Qq | Provider::Kugou)
        );
        if !position_matches_provider {
            return Err(CatalogError::ContinuationMismatch);
        }

        Ok(Self {
            query,
            position: continuation.next_position,
            previous_page_ids: continuation.previous_page_ids,
        })
    }

    pub fn query(&self) -> &CatalogQuery {
        &self.query
    }

    pub fn position(&self) -> CatalogPosition {
        self.position
    }

    pub(crate) fn finish(self, parsed: ParsedCatalogPage) -> Result<CatalogPage, CatalogError> {
        self.finish_using(parsed, None)
    }

    pub(crate) fn finish_with_more(
        self,
        parsed: ParsedCatalogPage,
        has_more: bool,
    ) -> Result<CatalogPage, CatalogError> {
        self.finish_using(parsed, Some(has_more))
    }

    fn finish_using(
        self,
        parsed: ParsedCatalogPage,
        has_more: Option<bool>,
    ) -> Result<CatalogPage, CatalogError> {
        if parsed.raw_item_count > MAX_NORMALIZED_PAGE_SIZE
            || parsed.entries.len() > self.query.normalized_page_size_limit()
            || (self.query.provider() != Provider::Ncm
                && parsed.raw_item_count > self.query.page_size())
        {
            return Err(CatalogError::PageTooLarge);
        }
        if parsed.raw_item_count == 0 && !parsed.entries.is_empty() {
            return Err(CatalogError::UnexpectedResponseShape);
        }
        if parsed.entries.iter().any(|entry| {
            entry.kind() != self.query.kind() || entry.provider() != self.query.provider()
        }) {
            return Err(CatalogError::EntryIdentityMismatch);
        }

        if !parsed.entries.is_empty()
            && !self.previous_page_ids.is_empty()
            && parsed
                .entries
                .iter()
                .all(|entry| self.previous_page_ids.contains(&entry.id()))
        {
            return Err(CatalogError::RepeatedPage);
        }

        let current_page_ids = parsed
            .entries
            .iter()
            .map(CatalogEntry::id)
            .collect::<Vec<_>>();
        let previous_page_ids = if current_page_ids.is_empty() {
            self.previous_page_ids.clone()
        } else {
            current_page_ids
        };
        let continuation = self.next_continuation(
            parsed.raw_item_count,
            parsed.total,
            previous_page_ids,
            has_more,
        )?;
        Ok(CatalogPage {
            entries: parsed.entries,
            raw_item_count: parsed.raw_item_count,
            rejected_count: parsed.rejected_count,
            continuation,
        })
    }

    fn next_continuation(
        &self,
        raw_item_count: usize,
        total: Option<u64>,
        previous_page_ids: Vec<CatalogId>,
        has_more_override: Option<bool>,
    ) -> Result<Option<Continuation>, CatalogError> {
        if raw_item_count == 0 {
            return Ok(None);
        }

        let page_size =
            u64::try_from(self.query.page_size()).map_err(|_| CatalogError::PositionOverflow)?;
        let raw_item_count =
            u64::try_from(raw_item_count).map_err(|_| CatalogError::PositionOverflow)?;

        let (next_position, consumed, unknown_total_has_more) = match self.position {
            CatalogPosition::NcmOffset(offset) => {
                let next = offset
                    .checked_add(raw_item_count)
                    .ok_or(CatalogError::PositionOverflow)?;
                (
                    CatalogPosition::NcmOffset(next),
                    next,
                    raw_item_count >= page_size,
                )
            }
            CatalogPosition::Page(page) => {
                let consumed = u64::from(page)
                    .checked_mul(page_size)
                    .ok_or(CatalogError::PositionOverflow)?;
                let next = page.checked_add(1).ok_or(CatalogError::PositionOverflow)?;
                (
                    CatalogPosition::Page(next),
                    consumed,
                    raw_item_count >= page_size,
                )
            }
        };

        let has_more = has_more_override
            .unwrap_or_else(|| total.map_or(unknown_total_has_more, |total| consumed < total));
        Ok(has_more.then(|| Continuation {
            query: self.query.clone(),
            next_position,
            previous_page_ids,
        }))
    }
}

impl CatalogQuery {
    pub fn first_page(&self) -> CatalogPageRequest {
        CatalogPageRequest::first(self.clone())
    }

    pub fn page_from(
        &self,
        continuation: Option<Continuation>,
    ) -> Result<CatalogPageRequest, CatalogError> {
        CatalogPageRequest::from_continuation(self.clone(), continuation)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CatalogPage {
    pub entries: Vec<CatalogEntry>,
    /// Number of top-level items consumed from the provider response.
    pub raw_item_count: usize,
    /// Invalid identities and within-page duplicate entries omitted by parsing.
    pub rejected_count: usize,
    pub continuation: Option<Continuation>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParsedCatalogPage {
    pub(crate) entries: Vec<CatalogEntry>,
    pub(crate) raw_item_count: usize,
    pub(crate) rejected_count: usize,
    pub(crate) total: Option<u64>,
}

impl ParsedCatalogPage {
    pub(crate) fn new(
        entries: Vec<CatalogEntry>,
        raw_item_count: usize,
        rejected_count: usize,
        total: Option<u64>,
    ) -> Self {
        Self {
            entries,
            raw_item_count,
            rejected_count,
            total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::catalog::{CatalogKind, Provider};

    fn query(
        provider: Provider,
        kind: CatalogKind,
        keywords: &str,
        page_size: usize,
        generation: u64,
    ) -> CatalogQuery {
        CatalogQuery::new(provider, kind, keywords, page_size, generation, None).unwrap()
    }

    #[test]
    fn qq_artist_limit_is_part_of_the_query_identity() {
        let query = query(Provider::Qq, CatalogKind::Artist, "artist", 50, 4);
        assert_eq!(query.page_size(), 30);
        assert_eq!(query.first_page().position(), CatalogPosition::Page(1));
    }

    #[test]
    fn qq_album_uses_observed_30_item_page_size_and_advances_by_page() {
        let query = query(Provider::Qq, CatalogKind::Album, "album", 50, 4);
        assert_eq!(query.page_size(), 30);

        let first_page = query
            .first_page()
            .finish(ParsedCatalogPage::new(Vec::new(), 30, 30, Some(838)))
            .unwrap();
        let second_page = query.page_from(first_page.continuation).unwrap();
        assert_eq!(second_page.query(), &query);
        assert_eq!(second_page.position(), CatalogPosition::Page(2));
    }

    #[test]
    fn kugou_track_limit_keeps_group_expansion_within_page_budget() {
        let query = query(Provider::Kugou, CatalogKind::Track, "song", 50, 4);
        assert_eq!(query.page_size(), 30);
        assert_eq!(query.normalized_page_size_limit(), 100);
        assert_eq!(query.first_page().position(), CatalogPosition::Page(1));
    }

    #[test]
    fn qq_artist_continuation_advances_from_raw_page_progress() {
        let query = query(Provider::Qq, CatalogKind::Artist, "artist", 50, 4);
        let first_page = query
            .first_page()
            .finish(ParsedCatalogPage::new(Vec::new(), 30, 30, Some(75)))
            .unwrap();
        assert_eq!(first_page.entries.len(), 0);
        assert_eq!(first_page.raw_item_count, 30);

        let second_page = query.page_from(first_page.continuation).unwrap();
        assert_eq!(second_page.position(), CatalogPosition::Page(2));
    }

    #[test]
    fn filtered_ncm_page_advances_by_raw_items() {
        let query = query(Provider::Ncm, CatalogKind::Track, "song", 20, 1);
        let page = query
            .first_page()
            .finish(ParsedCatalogPage::new(Vec::new(), 7, 7, Some(20)))
            .unwrap();

        assert_eq!(page.raw_item_count, 7);
        assert_eq!(page.rejected_count, 7);
        let request = query.page_from(page.continuation).unwrap();
        assert_eq!(request.position(), CatalogPosition::NcmOffset(7));
    }

    #[test]
    fn page_number_provider_cannot_advance_after_an_oversize_raw_page() {
        let query = query(Provider::Qq, CatalogKind::Track, "song", 10, 1);
        let result =
            query
                .first_page()
                .finish(ParsedCatalogPage::new(Vec::new(), 11, 11, Some(100)));
        assert_eq!(result, Err(CatalogError::PageTooLarge));
    }

    #[test]
    fn fully_repeated_provider_page_stops_continuation() {
        let query = query(Provider::Qq, CatalogKind::Track, "song", 1, 1);
        let repeated = CatalogEntry::Track(super::super::types::CatalogTrack {
            ncm: None,
            id: crate::TrackId::from_parts("qq", "001qvvgF38HVc4").unwrap(),
            title: "Song".into(),
            artists: Vec::new(),
            album: None,
            artwork_url: None,
            duration_secs: None,
            quality_label: None,
            provider_metadata: crate::track_metadata::ProviderTrackMetadata::Qq {
                numeric_song_id: None,
                media_mid: None,
            },
        });
        let first = query
            .first_page()
            .finish(ParsedCatalogPage::new(
                vec![repeated.clone()],
                1,
                0,
                Some(10),
            ))
            .unwrap();
        let next = query.page_from(first.continuation).unwrap();
        assert_eq!(
            next.finish(ParsedCatalogPage::new(vec![repeated], 1, 0, Some(10))),
            Err(CatalogError::RepeatedPage)
        );
    }

    #[test]
    fn continuation_cannot_cross_query_identity() {
        let first = query(Provider::Qq, CatalogKind::Track, "same", 20, 5);
        let page = first
            .first_page()
            .finish(ParsedCatalogPage::new(Vec::new(), 20, 20, Some(100)))
            .unwrap();
        let continuation = page.continuation.unwrap();

        let different_provider = query(Provider::Kugou, CatalogKind::Track, "same", 20, 5);
        assert_eq!(
            different_provider.page_from(Some(continuation.clone())),
            Err(CatalogError::ContinuationMismatch)
        );
        let different_generation = query(Provider::Qq, CatalogKind::Track, "same", 20, 6);
        assert_eq!(
            different_generation.page_from(Some(continuation)),
            Err(CatalogError::ContinuationMismatch)
        );
    }
}

use super::{
    CatalogCollection, CatalogEntry, CatalogError, CatalogId, CatalogKind, CollectionId,
    CollectionKind, types::MAX_NORMALIZED_PAGE_SIZE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CollectionSection {
    Tracks,
    Albums,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CollectionQuery {
    collection: CollectionId,
    section: CollectionSection,
    page_size: usize,
    generation: u64,
}

impl CollectionQuery {
    pub fn new(
        collection: CollectionId,
        section: CollectionSection,
        requested_page_size: usize,
        generation: u64,
    ) -> Result<Self, CatalogError> {
        if requested_page_size == 0 {
            return Err(CatalogError::InvalidPageSize);
        }
        if section == CollectionSection::Albums && collection.kind() != CollectionKind::Artist {
            return Err(CatalogError::EntryIdentityMismatch);
        }

        Ok(Self {
            collection,
            section,
            page_size: requested_page_size.min(MAX_NORMALIZED_PAGE_SIZE),
            generation,
        })
    }

    pub fn collection(&self) -> &CollectionId {
        &self.collection
    }

    pub fn section(&self) -> CollectionSection {
        self.section
    }

    pub fn page_size(&self) -> usize {
        self.page_size
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn first_page(&self) -> CollectionPageRequest {
        CollectionPageRequest::first(self.clone())
    }

    pub fn page_from(
        &self,
        continuation: Option<CollectionContinuation>,
    ) -> Result<CollectionPageRequest, CatalogError> {
        CollectionPageRequest::from_continuation(self.clone(), continuation)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionContinuation {
    query: CollectionQuery,
    next_page: u32,
    previous_page_ids: Vec<CatalogId>,
}

impl CollectionContinuation {
    pub fn next_page(&self) -> u32 {
        self.next_page
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionPageRequest {
    query: CollectionQuery,
    page: u32,
    previous_page_ids: Vec<CatalogId>,
}

impl CollectionPageRequest {
    fn first(query: CollectionQuery) -> Self {
        Self {
            query,
            page: 1,
            previous_page_ids: Vec::new(),
        }
    }

    fn from_continuation(
        query: CollectionQuery,
        continuation: Option<CollectionContinuation>,
    ) -> Result<Self, CatalogError> {
        let Some(continuation) = continuation else {
            return Ok(Self::first(query));
        };
        if continuation.query != query || continuation.next_page == 0 {
            return Err(CatalogError::ContinuationMismatch);
        }
        Ok(Self {
            query,
            page: continuation.next_page,
            previous_page_ids: continuation.previous_page_ids,
        })
    }

    pub fn query(&self) -> &CollectionQuery {
        &self.query
    }

    pub fn page(&self) -> u32 {
        self.page
    }

    pub(crate) fn finish(
        self,
        parsed: ParsedCollectionPage,
    ) -> Result<CatalogCollectionPage, CatalogError> {
        if parsed.raw_item_count > MAX_NORMALIZED_PAGE_SIZE
            || parsed.entries.len() > self.query.page_size
            || parsed.raw_item_count > self.query.page_size
        {
            return Err(CatalogError::PageTooLarge);
        }
        if parsed.entries.iter().any(|entry| {
            entry.provider() != self.query.collection.provider()
                || match self.query.section {
                    CollectionSection::Tracks => entry.kind() != CatalogKind::Track,
                    CollectionSection::Albums => entry.kind() != CatalogKind::Album,
                }
        }) {
            return Err(CatalogError::EntryIdentityMismatch);
        }
        if parsed
            .collection
            .as_ref()
            .is_some_and(|collection| collection.id != self.query.collection)
        {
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

        let current_ids = parsed
            .entries
            .iter()
            .map(CatalogEntry::id)
            .collect::<Vec<_>>();
        let previous_page_ids = if current_ids.is_empty() {
            self.previous_page_ids.clone()
        } else {
            current_ids
        };
        let next_page = self
            .page
            .checked_add(1)
            .ok_or(CatalogError::PositionOverflow)?;
        let consumed = u64::from(self.page)
            .checked_mul(self.query.page_size as u64)
            .ok_or(CatalogError::PositionOverflow)?;
        let has_more = parsed.has_more.unwrap_or_else(|| {
            parsed
                .total
                .map_or(parsed.raw_item_count >= self.query.page_size, |total| {
                    consumed < total
                })
        });
        let continuation =
            (parsed.raw_item_count > 0 && has_more).then(|| CollectionContinuation {
                query: self.query.clone(),
                next_page,
                previous_page_ids,
            });

        Ok(CatalogCollectionPage {
            collection: parsed.collection,
            description: parsed.description,
            entries: parsed.entries,
            raw_item_count: parsed.raw_item_count,
            rejected_count: parsed.rejected_count,
            total_count: parsed.total,
            continuation,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CatalogCollectionPage {
    pub collection: Option<CatalogCollection>,
    pub description: Option<String>,
    pub entries: Vec<CatalogEntry>,
    pub raw_item_count: usize,
    pub rejected_count: usize,
    pub total_count: Option<u64>,
    pub continuation: Option<CollectionContinuation>,
}

pub(crate) struct ParsedCollectionPage {
    pub(crate) collection: Option<CatalogCollection>,
    pub(crate) description: Option<String>,
    pub(crate) entries: Vec<CatalogEntry>,
    pub(crate) raw_item_count: usize,
    pub(crate) rejected_count: usize,
    pub(crate) total: Option<u64>,
    pub(crate) has_more: Option<bool>,
}

impl ParsedCollectionPage {
    pub(crate) fn new(
        collection: Option<CatalogCollection>,
        description: Option<String>,
        entries: Vec<CatalogEntry>,
        raw_item_count: usize,
        rejected_count: usize,
        total: Option<u64>,
    ) -> Self {
        Self {
            collection,
            description,
            entries,
            raw_item_count,
            rejected_count,
            total,
            has_more: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::catalog::{CatalogTrack, CollectionReference, Provider};
    use crate::track_metadata::ProviderTrackMetadata;

    fn collection() -> CollectionId {
        CollectionId::new(Provider::Qq, CollectionKind::Album, "001abc").unwrap()
    }

    fn track(mid: &str) -> CatalogEntry {
        CatalogEntry::Track(CatalogTrack {
            ncm: None,
            id: crate::TrackId::from_parts("qq", mid).unwrap(),
            title: mid.into(),
            artists: vec![CollectionReference {
                id: None,
                name: "Artist".into(),
            }],
            album: None,
            artwork_url: None,
            duration_secs: None,
            quality_label: None,
            provider_metadata: ProviderTrackMetadata::Qq {
                numeric_song_id: None,
                media_mid: None,
            },
        })
    }

    #[test]
    fn continuation_is_bound_to_collection_section_and_generation() {
        let query = CollectionQuery::new(collection(), CollectionSection::Tracks, 2, 4).unwrap();
        let first = query.first_page();
        let page = first
            .finish(ParsedCollectionPage::new(
                None,
                None,
                vec![track("001qvvgF38HVc4"), track("002qvvgF38HVc4")],
                2,
                0,
                Some(4),
            ))
            .unwrap();
        assert_eq!(page.total_count, Some(4));
        let continuation = page.continuation.unwrap();

        assert_eq!(
            query.page_from(Some(continuation.clone())).unwrap().page(),
            2
        );
        let other_generation =
            CollectionQuery::new(collection(), CollectionSection::Tracks, 2, 5).unwrap();
        assert_eq!(
            other_generation.page_from(Some(continuation.clone())),
            Err(CatalogError::ContinuationMismatch)
        );
        let other_section =
            CollectionQuery::new(collection(), CollectionSection::Tracks, 3, 4).unwrap();
        assert_eq!(
            other_section.page_from(Some(continuation)),
            Err(CatalogError::ContinuationMismatch)
        );
    }

    #[test]
    fn all_duplicate_collection_pages_stop_as_upstream_repeats() {
        let query = CollectionQuery::new(collection(), CollectionSection::Tracks, 1, 1).unwrap();
        let first = query.first_page();
        let page = first
            .finish(ParsedCollectionPage::new(
                None,
                None,
                vec![track("001qvvgF38HVc4")],
                1,
                0,
                Some(2),
            ))
            .unwrap();
        let request = query.page_from(page.continuation).unwrap();
        assert_eq!(
            request.finish(ParsedCollectionPage::new(
                None,
                None,
                vec![track("001qvvgF38HVc4")],
                1,
                0,
                Some(2),
            )),
            Err(CatalogError::RepeatedPage)
        );
    }
}

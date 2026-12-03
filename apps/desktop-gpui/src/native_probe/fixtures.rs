//! Offline presentation fixtures. These seed view projections, never provider responses.
pub(crate) fn track(artwork_key: String) -> sumi_application::application::catalog::CatalogTrack {
    use sumi_application::application::catalog::{
        CatalogTrack, CollectionReference, NcmTrackDetails,
    };
    CatalogTrack {
        id: sumi_application::TrackId::Ncm(424242),
        title: "Release My Soul".into(),
        artists: vec![CollectionReference {
            id: None,
            name: "Aimee Blackschleger".into(),
        }],
        album: Some(CollectionReference {
            id: None,
            name: "Offline menu fixture".into(),
        }),
        artwork_url: Some(artwork_key),
        duration_secs: Some(40.),
        quality_label: None,
        provider_metadata: sumi_application::track_metadata::ProviderTrackMetadata::Ncm,
        ncm: Some(NcmTrackDetails {
            cloud: true,
            ..Default::default()
        }),
    }
}
pub(crate) fn index(
    tracks: &[sumi_application::application::catalog::CatalogTrack],
) -> std::sync::Arc<crate::track_filter::SearchIndex> {
    std::sync::Arc::new(crate::track_filter::SearchIndex::build(
        tracks.iter().enumerate().map(|(i, t)| {
            (
                i,
                [t.title.clone(), t.artist_names(), t.album_name().to_owned()],
            )
        }),
    ))
}

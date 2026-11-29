//! Offline presentation fixtures. These seed view projections, never provider responses.
pub(crate) fn track(artwork_key: String) -> crate::ncm::Entry {
    crate::ncm::Entry {
        id: crate::ncm::Id::Track(sumi_app::TrackId::Ncm(424242)),
        kind: crate::ncm::Kind::Song,
        name: "Release My Soul".into(),
        artist: "Aimee Blackschleger".into(),
        album: "Offline menu fixture".into(),
        duration: 40.,
        cover: Some(artwork_key),
        quality: None,
        download_max_level: None,
        provider_metadata: sumi_app::application::catalog::ProviderTrackMetadata::Ncm,
        vip: false,
        cloud: true,
        alias: String::new(),
        artists: vec![],
        album_id: None,
        track_count: None,
    }
}
pub(crate) fn index(
    tracks: &[crate::ncm::Entry],
) -> std::sync::Arc<crate::track_filter::SearchIndex> {
    std::sync::Arc::new(crate::track_filter::SearchIndex::build(
        tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (i, [t.name.as_str(), t.artist.as_str(), t.album.as_str()])),
    ))
}

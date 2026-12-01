use super::{
    clear_active_ncm_account, daily_signin_active_ncm_account, delete_ncm_account,
    delete_ncm_cloud_track, dislike_ncm_daily_song, enqueue_ncm_track,
    get_ncm_discover_playlist_categories, get_ncm_home_feed, get_ncm_playlist_detail,
    handle_request, list_ncm_accounts, list_ncm_album_tracks, list_ncm_artist_tracks,
    list_ncm_cloud_tracks, list_ncm_daily_song_tracks, list_ncm_discover_albums,
    list_ncm_discover_artists, list_ncm_discover_playlists, list_ncm_discover_songs,
    list_ncm_discover_toplists, list_ncm_heartbeat_tracks, list_ncm_likelist_ids,
    list_ncm_personal_fm_tracks, list_ncm_playlist_tracks, list_ncm_song_detail_tracks,
    list_ncm_user_playlists, logout_active_ncm_account, match_ncm_cloud_track, play_ncm_track,
    refresh_active_ncm_account, resolve_ncm_track, resolve_ncm_track_lyrics,
    resolve_ncm_track_supplement, search_ncm_playlists, search_ncm_tracks, set_active_ncm_account,
    trash_ncm_personal_fm_track, update_ncm_playlist_tracks, upsert_ncm_account,
};

crate::server::http_contracts::define_http_routes! {
    POST "/domain/ncm/track/resolve" => resolve_ncm_track,
    POST "/domain/ncm/track/play" => play_ncm_track,
    POST "/domain/ncm/track/enqueue" => enqueue_ncm_track,
    POST "/domain/ncm/track/supplement" => resolve_ncm_track_supplement,
    POST "/domain/ncm/track/lyrics" => resolve_ncm_track_lyrics,
    POST "/domain/ncm/home_feed" => get_ncm_home_feed,
    POST "/domain/ncm/discover/playlists" => list_ncm_discover_playlists,
    POST "/domain/ncm/discover/albums" => list_ncm_discover_albums,
    POST "/domain/ncm/discover/artists" => list_ncm_discover_artists,
    POST "/domain/ncm/discover/toplists" => list_ncm_discover_toplists,
    POST "/domain/ncm/discover/songs" => list_ncm_discover_songs,
    POST "/domain/ncm/discover/playlist_categories" => get_ncm_discover_playlist_categories,
    GET "/domain/ncm/accounts" => list_ncm_accounts,
    POST "/domain/ncm/accounts" => upsert_ncm_account,
    POST "/domain/ncm/accounts/active" => set_active_ncm_account,
    POST "/domain/ncm/accounts/refresh" => refresh_active_ncm_account,
    POST "/domain/ncm/accounts/logout" => logout_active_ncm_account,
    POST "/domain/ncm/accounts/clear_active" => clear_active_ncm_account,
    POST "/domain/ncm/accounts/daily_signin" => daily_signin_active_ncm_account,
    POST "/domain/ncm/user/playlists" => list_ncm_user_playlists,
    POST "/domain/ncm/search/tracks" => search_ncm_tracks,
    POST "/domain/ncm/search/playlists" => search_ncm_playlists,
    POST "/domain/ncm/playlist/tracks" => list_ncm_playlist_tracks,
    POST "/domain/ncm/playlist/tracks/update" => update_ncm_playlist_tracks,
    POST "/domain/ncm/playlist/detail" => get_ncm_playlist_detail,
    POST "/domain/ncm/recommend/songs/tracks" => list_ncm_daily_song_tracks,
    POST "/domain/ncm/recommend/songs/dislike" => dislike_ncm_daily_song,
    POST "/domain/ncm/song/details/tracks" => list_ncm_song_detail_tracks,
    POST "/domain/ncm/personal_fm/tracks" => list_ncm_personal_fm_tracks,
    POST "/domain/ncm/personal_fm/trash" => trash_ncm_personal_fm_track,
    POST "/domain/ncm/heartbeat/tracks" => list_ncm_heartbeat_tracks,
    POST "/domain/ncm/album/tracks" => list_ncm_album_tracks,
    POST "/domain/ncm/artist/tracks" => list_ncm_artist_tracks,
    POST "/domain/ncm/user/likelist" => list_ncm_likelist_ids,
    POST "/domain/ncm/user/cloud" => list_ncm_cloud_tracks,
    POST "/domain/ncm/user/cloud/delete" => delete_ncm_cloud_track,
    POST "/domain/ncm/user/cloud/match" => match_ncm_cloud_track,
    DELETE "/domain/ncm/accounts/{user_id}" => delete_ncm_account,
    GET "/api/ncm/{tail:.*}" => handle_request,
    POST "/api/ncm/{tail:.*}" => handle_request,
}

#[cfg(test)]
pub(super) fn domain_route_contracts() -> impl Iterator<Item = (&'static str, &'static str)> {
    HTTP_ROUTES
        .iter()
        .filter(|route| route.path.starts_with("/domain/ncm/"))
        .map(|route| (route.method, route.path))
}

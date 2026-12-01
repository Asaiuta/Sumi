mod accounts;
mod cloud;
mod discover;
mod playback_actions;
mod playlists;
mod proxy;
mod requests;
mod routes;
mod search;
mod tracks;
mod types;

use accounts::{
    clear_active_ncm_account, daily_signin_active_ncm_account, delete_ncm_account,
    list_ncm_accounts, logout_active_ncm_account, refresh_active_ncm_account,
    set_active_ncm_account, upsert_ncm_account,
};
use cloud::{
    delete_ncm_cloud_track, list_ncm_cloud_tracks, list_ncm_likelist_ids, match_ncm_cloud_track,
};
use discover::{
    get_ncm_discover_playlist_categories, get_ncm_home_feed, list_ncm_discover_albums,
    list_ncm_discover_artists, list_ncm_discover_playlists, list_ncm_discover_songs,
    list_ncm_discover_toplists,
};
use playback_actions::{
    enqueue_ncm_track, play_ncm_track, resolve_ncm_track, resolve_ncm_track_lyrics,
    resolve_ncm_track_supplement,
};
use playlists::{
    get_ncm_playlist_detail, list_ncm_playlist_tracks, list_ncm_user_playlists,
    update_ncm_playlist_tracks,
};
use proxy::handle_request;
use search::{search_ncm_playlists, search_ncm_tracks};
use tracks::{
    dislike_ncm_daily_song, list_ncm_album_tracks, list_ncm_artist_tracks,
    list_ncm_daily_song_tracks, list_ncm_heartbeat_tracks, list_ncm_personal_fm_tracks,
    list_ncm_song_detail_tracks, trash_ncm_personal_fm_track,
};
use types::{ActiveNcmAccountRequest, NcmAccountPath, UpsertNcmAccountRequest};

pub(crate) use routes::{configure_routes, HTTP_ROUTES};

#[cfg(test)]
mod tests;

use gpui_kit::*;
use std::borrow::Cow;

pub struct Assets;
macro_rules! asset {
    ($path:literal) => {
        ($path, include_bytes!(concat!("../assets/", $path)) as &[u8])
    };
}
static ASSETS: &[(&str, &[u8])] = &[
    asset!("icons/next/server.svg"),
    asset!("icons/next/lock.svg"),
    asset!("icons/next/unlock.svg"),
    asset!("icons/next/monitor.svg"),
    asset!("icons/next/sun.svg"),
    asset!("icons/next/moon.svg"),
    asset!("icons/next/scaling.svg"),
    asset!("icons/next/terminal.svg"),
    asset!("song.jpg"),
    asset!("icons/next/check.svg"),
    asset!("icons/next/list-checks.svg"),
    asset!("icons/next/list-end.svg"),
    asset!("icons/next/arrow-left-right.svg"),
    asset!("icons/next/settings-about.svg"),
    asset!("icons/next/settings-aiIntegration.svg"),
    asset!("icons/next/settings-appearance.svg"),
    asset!("icons/next/settings-download.svg"),
    asset!("icons/next/settings-externalLyric.svg"),
    asset!("icons/next/settings-general.svg"),
    asset!("icons/next/settings-hotkeys.svg"),
    asset!("icons/next/settings-localCache.svg"),
    asset!("icons/next/settings-lyric.svg"),
    asset!("icons/next/settings-mediaSource.svg"),
    asset!("icons/next/settings-other.svg"),
    asset!("icons/next/settings-player.svg"),
    asset!("icons/next/settings-plugins.svg"),
    asset!("icons/next/settings-services.svg"),
    asset!("icons/sumi.svg"),
    asset!("icons/next/audio-lines.svg"),
    asset!("icons/next/audio-waveform.svg"),
    asset!("icons/next/sliders-horizontal.svg"),
    asset!("icons/next/brand-disc.svg"),
    asset!("icons/next/brand-note.svg"),
    asset!("icons/next/captions.svg"),
    asset!("icons/next/calendar-days.svg"),
    asset!("icons/next/dices.svg"),
    asset!("icons/next/headphones.svg"),
    asset!("icons/next/radio.svg"),
    asset!("icons/next/chart.svg"),
    asset!("icons/next/clock.svg"),
    asset!("icons/next/chevron-down.svg"),
    asset!("icons/next/chevron-left.svg"),
    asset!("icons/next/chevron-right.svg"),
    asset!("icons/next/cloud.svg"),
    asset!("icons/next/cloud-upload.svg"),
    asset!("icons/next/file-plus-2.svg"),
    asset!("icons/next/info.svg"),
    asset!("icons/next/cloud-off.svg"),
    asset!("icons/next/hard-drive.svg"),
    asset!("icons/next/globe.svg"),
    asset!("icons/next/copy.svg"),
    asset!("icons/next/disc.svg"),
    asset!("icons/next/folder-plus.svg"),
    asset!("icons/next/folder.svg"),
    asset!("icons/next/flame.svg"),
    asset!("icons/next/zap.svg"),
    asset!("icons/next/folder-open.svg"),
    asset!("icons/next/hard-drive.svg"),
    asset!("icons/next/heart-filled.svg"),
    asset!("icons/next/heart-mode.svg"),
    asset!("icons/next/heart.svg"),
    asset!("icons/next/history.svg"),
    asset!("icons/next/home.svg"),
    asset!("icons/next/library.svg"),
    asset!("icons/next/list-music.svg"),
    asset!("icons/next/list-plus.svg"),
    asset!("icons/next/locate.svg"),
    asset!("icons/next/maximize.svg"),
    asset!("icons/next/log-out.svg"),
    asset!("icons/next/message-circle.svg"),
    asset!("icons/next/mic.svg"),
    asset!("icons/next/minus.svg"),
    asset!("icons/next/more-horizontal.svg"),
    asset!("icons/next/more-vertical.svg"),
    asset!("icons/next/music.svg"),
    asset!("icons/next/pause.svg"),
    asset!("icons/next/play-order.svg"),
    asset!("icons/next/play.svg"),
    asset!("icons/next/plus.svg"),
    asset!("icons/next/refresh.svg"),
    asset!("icons/next/rotate-ccw.svg"),
    asset!("icons/next/repeat.svg"),
    asset!("icons/next/repeat-1.svg"),
    asset!("icons/next/repeat-2.svg"),
    asset!("icons/next/search.svg"),
    asset!("icons/next/search-x.svg"),
    asset!("icons/next/settings-2.svg"),
    asset!("icons/next/settings.svg"),
    asset!("icons/next/shuffle.svg"),
    asset!("icons/next/heart-off.svg"),
    asset!("icons/next/infinity.svg"),
    asset!("icons/next/skip-back.svg"),
    asset!("icons/next/skip-forward.svg"),
    asset!("icons/next/square.svg"),
    asset!("icons/next/star.svg"),
    asset!("icons/next/text-quote.svg"),
    asset!("icons/next/trash.svg"),
    asset!("icons/next/user-round.svg"),
    asset!("icons/next/user.svg"),
    asset!("icons/next/users.svg"),
    asset!("icons/next/sort.svg"),
    asset!("icons/next/hourglass.svg"),
    asset!("icons/next/volume.svg"),
    asset!("icons/next/volume-1.svg"),
    asset!("icons/next/volume-x.svg"),
    asset!("icons/next/x.svg"),
];
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(ASSETS
            .iter()
            .find(|(key, _)| *key == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }
    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(ASSETS
            .iter()
            .filter(|(key, _)| key.starts_with(path))
            .map(|(key, _)| (*key).into())
            .collect())
    }
}
pub fn icon_path(label: &str) -> Option<&'static str> {
    Some(match label {
        "assets.online" => "icons/next/globe.svg",
        "assets.local" => "icons/next/hard-drive.svg",
        "assets.updated" => "icons/next/calendar-days.svg",
        "account.sign_out" => "icons/next/log-out.svg",
        "assets.remove_from_queue" => "icons/next/x.svg",
        "assets.clear" => "icons/next/trash.svg",
        "assets.current_track_in_queue" => "icons/next/music.svg",
        "assets.close_play_queue" => "icons/next/x.svg",
        "assets.artists" => "icons/next/mic.svg",
        "account.albums" => "icons/next/disc.svg",
        "assets.search" => "icons/next/search.svg",
        "assets.no_matching_songs" => "icons/next/search-x.svg",
        "assets.trending_searches" => "icons/next/flame.svg",
        "assets.quick_search" => "icons/next/zap.svg",
        "assets.library_size" => "icons/next/hard-drive.svg",
        "assets.tracks" => "icons/next/music.svg",
        "assets.artists_31" => "icons/next/users.svg",
        "assets.sort_mode" => "icons/next/sort.svg",
        "assets.duration" => "icons/next/hourglass.svg",
        "assets.total_duration" => "icons/next/clock.svg",
        "assets.pause" => "icons/next/pause.svg",
        "assets.home" => "icons/next/home.svg",
        "assets.feeling_lucky" => "icons/next/dices.svg",
        "assets.daily_picks" => "icons/next/calendar-days.svg",
        "assets.personal_fm" => "icons/next/radio.svg",
        "assets.listening_history" => "icons/next/headphones.svg",
        "assets.library" => "icons/next/music.svg",
        "account.artists" => "icons/next/user-round.svg",
        "assets.folders" => "icons/next/folder.svg",
        "assets.open_folder" => "icons/next/folder-open.svg",
        "assets.stats" => "icons/next/chart.svg",
        "assets.liked_songs" => "icons/next/heart.svg",
        "assets.recommend_less" => "icons/next/heart-off.svg",
        "assets.endless_recommendations" => "icons/next/infinity.svg",
        "assets.fm_mode_scene" => "icons/next/radio.svg",
        "assets.heart_mode" => "icons/next/heart-mode.svg",
        "assets.favorites" => "icons/next/star.svg",
        "assets.upload" => "icons/next/cloud-upload.svg",
        "assets.file_plus_2" => "icons/next/file-plus-2.svg",
        "assets.info" => "icons/next/info.svg",
        "cloud.upload.done" => "icons/next/check.svg",
        "assets.my_cloud" => "icons/next/cloud.svg",
        "assets.downloads" | "assets.download_song" | "assets.download" => {
            "icons/next/settings-download.svg"
        }
        "assets.remove_from_cloud" => "icons/next/cloud-off.svg",
        "assets.media_sources" => "icons/next/library.svg",
        "assets.server" => "icons/next/server.svg",
        "assets.play_history" => "icons/next/history.svg",
        "assets.create_playlist" | "assets.add_media_source" => "icons/next/plus.svg",
        "assets.collapse_created_playlists" | "assets.expand_options" => {
            "icons/next/chevron-down.svg"
        }
        "assets.back" => "icons/next/chevron-left.svg",
        "assets.forward" => "icons/next/chevron-right.svg",
        "account.current_account_signed_out" => "icons/next/user.svg",
        "assets.settings" => "icons/next/settings.svg",
        "assets.minimize" => "icons/next/minus.svg",
        "assets.maximize" => "icons/next/square.svg",
        "account.close" => "icons/next/x.svg",
        "assets.play" => "icons/next/play.svg",
        "assets.refresh" => "icons/next/refresh.svg",
        "assets.reset" => "icons/next/rotate-ccw.svg",
        "assets.more" => "icons/next/more-horizontal.svg",
        "assets.music_recognition" => "icons/next/audio-lines.svg",
        "assets.manage_music_folders" => "icons/next/folder-plus.svg",
        "assets.open_full_player" => "icons/next/chevron-down.svg",
        "assets.like" => "icons/next/heart.svg",
        "assets.liked" => "icons/next/heart-filled.svg",
        "assets.more_77" => "icons/next/more-horizontal.svg",
        "assets.shuffle_off" | "assets.unknown_shuffle_mode" => "icons/next/play-order.svg",
        "assets.shuffle_on" => "icons/next/shuffle.svg",
        "assets.previous" => "icons/next/skip-back.svg",
        "assets.next" => "icons/next/skip-forward.svg",
        "assets.repeat_off" | "assets.repeat_all" | "assets.unknown_repeat_mode" => {
            "icons/next/repeat.svg"
        }
        "assets.repeat_one" => "icons/next/repeat-1.svg",
        "assets.desktop_lyric" => "icons/next/captions.svg",
        "assets.more_controls" => "icons/next/more-vertical.svg",
        "assets.output_information" => "icons/next/audio-waveform.svg",
        "assets.equalizer" => "icons/next/sliders-horizontal.svg",
        "assets.open_volume_control" => "icons/next/volume.svg",
        "assets.mute" => "icons/next/volume-x.svg",
        "assets.low_volume" => "icons/next/volume-1.svg",
        "account.play_queue" => "icons/next/list-music.svg",
        "assets.enter_lyrics_view" => "icons/next/text-quote.svg",
        "assets.enter_full_screen" => "icons/next/maximize.svg",
        "assets.close_full_player" => "icons/next/chevron-down.svg",
        "assets.add_to_playlist" => "icons/next/list-plus.svg",
        "assets.add_to_queue" => "icons/next/list-end.svg",
        "assets.invert" => "icons/next/arrow-left-right.svg",
        "assets.delete_file" | "assets.delete_media_source" | "assets.remove_music_folder" => {
            "icons/next/trash.svg"
        }
        "assets.copy_lyrics" => "icons/next/copy.svg",
        "assets.lyrics_500_ms" => "icons/next/minus.svg",
        "assets.lyrics_500_ms_105" => "icons/next/plus.svg",
        "assets.lyrics" => "icons/next/settings-2.svg",
        "assets.comments" => "icons/next/message-circle.svg",
        "assets.locate_current_track" => "icons/next/locate.svg",
        _ => return None,
    })
}

pub fn icon(label: &str, size: f32, color: u32) -> Div {
    let mut element = div().size(px(size)).flex_shrink_0();
    if let Some(path) = icon_path(label) {
        element = element.child(svg().path(path).size(px(size)).text_color(rgb(color)));
    }
    element
}

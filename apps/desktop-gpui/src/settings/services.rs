use super::*;

impl SettingsView {
    pub(super) fn services(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        let network = self.network.clone();
        let network_section =
            network.update(cx, |model, cx| model.section(&network, self, window, cx));
        let lastfm = self.lastfm.clone();
        let lastfm_section =
            lastfm.update(cx, |model, cx| model.section(&lastfm, self, window, cx));
        vec![
            network_section,
            self.section(
                "settings.media_controls",
                [self.toggle(
                    "system-media-controls",
                    settings::SYSTEM_MEDIA_CONTROLS,
                    |p| p.system_media_controls,
                    |p, enabled| p.system_media_controls = enabled,
                    window,
                    cx,
                )],
                cx,
            ),
            unavailable::section("settings.group_presence", self, cx),
            lastfm_section,
            unavailable::section("settings.group_remote", self, cx),
        ]
    }
}

describe_settings! {
    SYSTEM_MEDIA_CONTROLS = Setting::text(
        Category::Services,
        "settings.system_media_controls",
        "settings.show_playback_info_in_system_media_controls",
    );
    LASTFM_ENABLED = Setting::text(
        Category::Services,
        "settings.option_lastfm_enabled",
        "settings.lastfm_enabled_help",
    ).in_group("settings.group_lastfm");
    LASTFM_ACCOUNT = Setting::text(
        Category::Services,
        "settings.option_lastfm_account",
        "settings.lastfm_account_help",
    ).in_group("settings.group_lastfm");
    LASTFM_SCROBBLE = Setting::text(
        Category::Services,
        "settings.option_lastfm_scrobble",
        "settings.lastfm_scrobble_help",
    ).in_group("settings.group_lastfm");
    LASTFM_NOW_PLAYING = Setting::text(
        Category::Services,
        "settings.option_lastfm_now_playing",
        "settings.lastfm_now_playing_help",
    ).in_group("settings.group_lastfm");
    LASTFM_LOVE_SYNC = Setting::text(
        Category::Services,
        "settings.option_lastfm_love_sync",
        "settings.lastfm_love_sync_help",
    ).in_group("settings.group_lastfm");
}

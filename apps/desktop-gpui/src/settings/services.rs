use super::*;

impl SettingsView {
    pub(super) fn services(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        let network = self.network.clone();
        let network_section =
            network.update(cx, |model, cx| model.section(&network, self, window, cx));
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
            unavailable::section("settings.group_lastfm", self, cx),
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
}

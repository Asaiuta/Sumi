use super::*;

impl SettingsView {
    pub(super) fn services(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        vec![self.section(
            "settings.media_controls",
            [self.toggle(
                "system-media-controls",
                (
                    "settings.system_media_controls",
                    crate::tr!("settings.show_playback_info_in_system_media_controls"),
                ),
                |p| p.system_media_controls,
                |p, enabled| p.system_media_controls = enabled,
                window,
                cx,
            )],
            cx,
        )]
    }
}

use super::*;

impl SettingsView {
    pub(super) fn services(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        vec![self.section(
            "媒体控制",
            [self.toggle(
                "system-media-controls",
                ("系统媒体控制", "在系统媒体控制中显示当前播放信息"),
                |p| p.system_media_controls,
                |p, enabled| p.system_media_controls = enabled,
                window,
                cx,
            )],
            cx,
        )]
    }
}

use super::*;
const GIB: u64 = 1024 * 1024 * 1024;
impl SettingsView {
    pub(super) fn cache(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let model = self.online.read(cx);
        let disabled = model.disabled();
        let enabled = model.value.as_ref().is_some_and(|v| v.cache_enabled);
        let bytes = model.value.as_ref().map_or(4 * GIB, |v| v.cache_max_bytes);
        let error = model.error.clone();
        if !self.cache_dragging && !model.busy() {
            let value = ((bytes as f64 / GIB as f64) as f32).clamp(1., 50.);
            if self.cache_size.read(cx).value().end() != value {
                self.cache_size
                    .update(cx, |slider, cx| slider.set_value(value, window, cx));
            }
        }
        let model = self.online.clone();
        let mut sections = vec![
            self.section(
                "歌曲缓存",
                [
                    self.row(
                        "歌曲缓存",
                        "播放在线歌曲时缓存至本地，提升加载速度",
                        crate::controls::toggle_scaled(
                            "song-cache",
                            "歌曲缓存",
                            enabled,
                            self.scale,
                            window,
                            cx,
                        )
                        .disabled(disabled)
                        .on_change(move |v, _, _, cx| {
                            model.update(cx, |m, cx| m.change(online::Change::Cache(v), cx))
                        }),
                        cx,
                    ),
                    self.row(
                        "缓存上限",
                        format!(
                            "当前 {:.1} GiB，超出后自动清理较早使用的歌曲缓存",
                            bytes as f64 / GIB as f64
                        ),
                        slider::SettingSlider::new(
                            &self.cache_size,
                            "缓存上限",
                            &[1., 10., 20., 50.],
                        )
                        .gigabytes()
                        .scaled(self.scale)
                        .disabled(disabled || !enabled),
                        cx,
                    ),
                ],
                cx,
            ),
        ];
        if error.is_some() {
            let model = self.online.clone();
            sections.push(
                self.section(
                    "缓存管理",
                    [self.row(
                        "暂时无法更新设置",
                        "已保留上次确认的设置，请重试",
                        crate::controls::ActionButton::labeled("cache-retry", "重试", "", 32.)
                            .scaled(self.scale)
                            .on_click(move |_, _, cx| model.update(cx, |m, cx| m.refresh(cx))),
                        cx,
                    )],
                    cx,
                ),
            );
        }
        sections
    }
}

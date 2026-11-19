use super::*;
use audio::Change;

impl SettingsView {
    pub(super) fn playback(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let audio = self.audio.read(cx);
        let busy = audio.busy();
        let disabled = audio.disabled();
        let failed = audio.error.is_some();
        let value = audio.value.clone();
        let snapshot = value.as_ref().map(|v| &v.snapshot);
        let devices = value.as_ref().map_or(&[][..], |v| v.devices.as_slice());
        let values = snapshot.map(|s| &s.desired);
        let mut options = vec![devices.iter().find(|d| d.is_default).map_or_else(
            || "系统默认".to_owned(),
            |d| format!("系统默认（{}）", d.name),
        )];
        options.extend(devices.iter().map(|d| d.name.clone()));
        let mut ids: Vec<_> = std::iter::once(None)
            .chain(devices.iter().map(|d| Some(d.id)))
            .collect();
        let selected_id = values.and_then(|v| v.device_id);
        let selected = ids
            .iter()
            .position(|id| *id == selected_id)
            .unwrap_or_else(|| {
                // Keep a disconnected device visible instead of falsely claiming that
                // the saved configuration has switched to the system default.
                options.push("设备不可用".into());
                ids.push(selected_id);
                ids.len() - 1
            });
        let exclusive = values.is_some_and(|v| v.exclusive_mode);
        let normalization = values.is_some_and(|v| v.loudness_enabled);
        let prefetch = values.is_some_and(|v| v.use_next_prefetch);
        let description = |field: &str, text: &str| {
            snapshot.map_or_else(|| text.to_owned(), |s| s.description(field, text))
        };
        let mut sections = Vec::new();
        if failed {
            let model = self.audio.clone();
            sections.push(
                self.section(
                    "音频设置",
                    [self.row(
                        "暂时无法更新设置",
                        "已保留上次确认的设置，请重试",
                        crate::controls::ActionButton::labeled("audio-retry", "重试", "", 32.)
                            .disabled(busy)
                            .scaled(self.scale)
                            .on_click(move |_, _, cx| model.update(cx, |m, cx| m.refresh(cx))),
                        cx,
                    )],
                    cx,
                ),
            );
        }
        let toggle =
            |id, label, checked, change: fn(bool) -> Change, window: &mut Window, cx: &mut App| {
                let model = self.audio.clone();
                crate::controls::toggle_scaled(id, label, checked, self.scale, window, cx)
                    .disabled(disabled)
                    .when(disabled, |el| el.opacity(0.5))
                    .on_change(move |value, _, _, cx| {
                        model.update(cx, |m, cx| m.change(change(value), cx))
                    })
            };
        sections.push(self.section(
            "播放控制",
            [self.row(
                "音量均衡",
                description("loudness_enabled", "自动调节不同歌曲之间的音量差异"),
                toggle(
                    "audio-normalization",
                    "音量均衡",
                    normalization,
                    Change::Loudness,
                    window,
                    cx,
                ),
                cx,
            )],
            cx,
        ));
        let mut sources = self.online_rows(window, cx);
        sources.push(self.row(
            "预载下一首歌曲",
            description(
                "use_next_prefetch",
                "提前缓存并解码下一曲，可能会增加网络占用",
            ),
            toggle(
                "audio-prefetch",
                "预载下一首歌曲",
                prefetch,
                Change::Prefetch,
                window,
                cx,
            ),
            cx,
        ));
        sections.push(self.section("播放音源", sources, cx));
        let enabled = cx.global::<Preferences>().spectrum_enabled;
        let width = cx.global::<Preferences>().spectrum_bar_width as f32;
        if self.spectrum_width.read(cx).value().end() != width {
            self.spectrum_width
                .update(cx, |slider, cx| slider.set_value(width, window, cx));
        }
        let mut spectrum = self.section(
            "音乐频谱",
            [
                self.toggle(
                    "spectrum-enabled",
                    (
                        "启用音乐频谱",
                        "实时频谱分析会持续占用一定的 CPU，性能敏感设备建议关闭",
                    ),
                    |p| p.spectrum_enabled,
                    |p, value| p.spectrum_enabled = value,
                    window,
                    cx,
                ),
                self.row(
                    "频谱条宽度",
                    "数值越小柱条越细越密",
                    super::slider::SettingSlider::new(
                        &self.spectrum_width,
                        "频谱条宽度",
                        &[1., 4., 8., 12.],
                    )
                    .scaled(self.scale),
                    cx,
                )
                .child_of("启用音乐频谱", enabled),
                self.toggle(
                    "spectrum-reverse",
                    ("频谱反向", "启用后频率从中间向两侧递减，否则递增"),
                    |p| p.spectrum_reverse,
                    |p, value| p.spectrum_reverse = value,
                    window,
                    cx,
                )
                .child_of("启用音乐频谱", enabled),
            ],
            cx,
        );
        spectrum.beta = true;
        sections.push(spectrum);
        let model = self.audio.clone();
        let device =
            crate::select_field::SelectField::new("audio-device", "输出设备", &options, selected)
                .scaled(self.scale)
                .disabled(disabled)
                .on_change(move |index, _, cx| {
                    model.update(cx, |m, cx| m.change(Change::Device(ids[index]), cx))
                });
        let owner = cx.entity().downgrade();
        let mode = crate::select_field::SelectField::new(
            "audio-output-mode",
            "音频输出模式",
            &["共享模式", "WASAPI 独占模式"],
            usize::from(exclusive),
        )
        .scaled(self.scale)
        .disabled(disabled)
        .on_change(move |index, window, cx| {
            let _ = owner.update(cx, |this, cx| {
                if index == usize::from(exclusive) {
                    return;
                }
                if index == 1 {
                    this.audio_restore_focus = window.focused(cx);
                    this.exclusive_confirm = true;
                    this.audio_confirm_focus.focus(window, cx);
                    cx.notify();
                } else {
                    this.audio
                        .update(cx, |m, cx| m.change(Change::Exclusive(false), cx));
                }
            });
        });
        sections.push(self.section(
            "输出设备",
            [
                self.row(
                    "输出设备",
                    description("device_id", "选择音频输出设备"),
                    device,
                    cx,
                ),
                self.row(
                    "音频输出模式",
                    description("exclusive_mode", "切换当前 Windows WASAPI 音频的输出模式"),
                    mode,
                    cx,
                ),
            ],
            cx,
        ));
        sections
    }

    fn online_rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<SettingRow> {
        let online = self.online.read(cx);
        let disabled = online.disabled();
        let busy = online.busy();
        let failed = online.error.is_some();
        let value = online.value.clone();
        let current = value.as_ref();
        let level = current.map(|v| v.default_level.as_str());
        let mut labels: Vec<String> = online::LABELS.iter().map(|v| (*v).to_owned()).collect();
        let selected = online::LEVELS
            .iter()
            .position(|v| Some(*v) == level)
            .unwrap_or_else(|| {
                if let Some(level) = level {
                    // Preserve a service tier not present in this reference's five options.
                    labels.push(format!("当前音质（{level}）"));
                    labels.len() - 1
                } else {
                    2
                }
            });
        let quality_model = self.online.clone();
        let trial_model = self.online.clone();
        let mut rows = vec![
            self.row(
                "在线歌曲音质",
                "在线歌曲的音质偏好，取决于账号实际可用级别",
                crate::select_field::SelectField::new(
                    "online-quality",
                    "在线歌曲音质",
                    &labels,
                    selected,
                )
                .scaled(self.scale)
                .disabled(disabled)
                .on_change(move |index, _, cx| {
                    if let Some(level) = online::LEVELS.get(index) {
                        quality_model
                            .update(cx, |m, cx| m.change(online::Change::Quality(level), cx));
                    }
                }),
                cx,
            ),
            self.row(
                "允许播放试听",
                "完整音源和插件都不可用时，允许播放平台返回的试听片段",
                crate::controls::toggle_scaled(
                    "online-trial",
                    "允许播放试听",
                    current.is_some_and(|v| v.allow_trial_playback),
                    self.scale,
                    window,
                    cx,
                )
                .disabled(disabled)
                .when(disabled, |el| el.opacity(0.5))
                .on_change(move |value, _, _, cx| {
                    trial_model.update(cx, |m, cx| m.change(online::Change::Trial(value), cx));
                }),
                cx,
            ),
        ];
        if failed {
            let model = self.online.clone();
            rows.push(
                self.row(
                    "暂时无法更新音源设置",
                    "已保留上次确认的设置，请重试",
                    crate::controls::ActionButton::labeled("online-retry", "重试", "", 32.)
                        .scaled(self.scale)
                        .disabled(busy)
                        .on_click(move |_, _, cx| model.update(cx, |m, cx| m.refresh(cx))),
                    cx,
                ),
            );
        }
        rows
    }

    pub(super) fn audio_confirmation(&self, cx: &Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        crate::confirmation::Confirmation::new("audio-exclusive", self.exclusive_confirm,
            "切换到独占模式", "独占模式绕过系统混音器。播放器的音量、均衡器等处理仍然生效。独占期间其他应用可能无法播放声音。确定切换吗？",
            self.audio_confirm_focus.clone(), move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    this.exclusive_confirm = false;
                    if let Some(focus) = this.audio_restore_focus.take() { focus.focus(window, cx); }
                    if confirmed { this.audio.update(cx, |m, cx| m.change(Change::Exclusive(true), cx)); }
                    cx.notify();
                });
            }).warning()
    }
}

use super::*;

pub(super) struct Fields {
    weight: Entity<SliderState>,
    played: Entity<color::ColorField>,
    unplayed: Entity<color::ColorField>,
    stroke: Entity<color::ColorField>,
    mask: Entity<color::ColorField>,
    _weight: Subscription,
}
impl Fields {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let weight = cx.new(|_| {
            SliderState::new()
                .min(100.)
                .max(900.)
                .step(100.)
                .default_value(600.)
        });
        let mut original = None;
        let subscription = cx.subscribe(&weight, move |_, _, event, cx| match event {
            SliderEvent::Change(v) => {
                original.get_or_insert(cx.global::<Preferences>().desktop_lyric.weight);
                preferences::preview(cx, |p| p.desktop_lyric.weight = v.end());
            }
            SliderEvent::Release(v) => {
                original = None;
                preferences::change(cx, |p| p.desktop_lyric.weight = v.end())
            }
            SliderEvent::Cancel => {
                if let Some(value) = original.take() {
                    preferences::preview(cx, |p| p.desktop_lyric.weight = value);
                }
            }
        });
        Self {
            weight,
            played: cx.new(|cx| color::ColorField::new(color::Target::DesktopPlayed, window, cx)),
            unplayed: cx
                .new(|cx| color::ColorField::new(color::Target::DesktopUnplayed, window, cx)),
            stroke: cx.new(|cx| color::ColorField::new(color::Target::DesktopStroke, window, cx)),
            mask: cx.new(|cx| color::ColorField::new(color::Target::DesktopMask, window, cx)),
            _weight: subscription,
        }
    }
    pub fn sync(&self, scale: f32, window: &mut Window, cx: &mut App) {
        let value = cx.global::<Preferences>().desktop_lyric.weight;
        if self.weight.read(cx).value().end() != value {
            self.weight
                .update(cx, |state, cx| state.set_value(value, window, cx));
        }
        for field in [&self.played, &self.unplayed, &self.stroke, &self.mask] {
            field.update(cx, |f, cx| f.configure(scale, window, cx));
        }
    }
}
impl SettingsView {
    pub(super) fn external_lyrics(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        let options: Vec<_> = (20..=96).map(|size| format!("{size} px")).collect();
        let size = crate::select_field::SelectField::new(
            "desktop-lyric-size",
            "字号",
            &options,
            cx.global::<Preferences>().desktop_lyric.font_size as usize - 20,
        )
        .scaled(self.scale)
        .on_change(|i, _, cx| {
            preferences::change(cx, |p| p.desktop_lyric.font_size = i as f32 + 20.)
        });
        let align = crate::select_field::SelectField::new(
            "desktop-lyric-align",
            "对齐方式",
            &["左对齐", "居中", "右对齐", "交错对齐"],
            cx.global::<Preferences>().desktop_lyric.alignment,
        )
        .scaled(self.scale)
        .on_change(|i, _, cx| preferences::change(cx, |p| p.desktop_lyric.alignment = i));
        let rows = vec![
            self.toggle(
                "desktop-lyric-enabled",
                ("开启桌面歌词", "在桌面显示一个独立的歌词悬浮窗口"),
                |p| p.desktop_lyric.enabled,
                |p, v| p.desktop_lyric.enabled = v,
                window,
                cx,
            ),
            self.row("字号", "桌面歌词的文字大小（像素）", size, cx),
            self.row(
                "字重",
                "桌面歌词的文字粗细",
                slider::SettingSlider::new(
                    &self.external_fields.weight,
                    "字重",
                    &[100., 400., 700., 900.],
                )
                .scaled(self.scale),
                cx,
            ),
            self.toggle(
                "desktop-double",
                ("双行显示", "同时显示当前行与下一行"),
                |p| p.desktop_lyric.double_line,
                |p, v| p.desktop_lyric.double_line = v,
                window,
                cx,
            ),
            self.row("对齐方式", "歌词文本的水平对齐", align, cx),
            self.toggle(
                "desktop-word",
                ("逐字高亮", "按单词进度逐字渲染高亮"),
                |p| p.desktop_lyric.word_by_word,
                |p, v| p.desktop_lyric.word_by_word = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-auto-timing",
                ("自动生成逐字效果", "关闭后仅真正的逐字歌词生效"),
                |p| p.desktop_lyric.auto_timing,
                |p, v| p.desktop_lyric.auto_timing = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-translation",
                ("显示翻译", "在桌面歌词中显示翻译文本"),
                |p| p.desktop_lyric.translation,
                |p, v| p.desktop_lyric.translation = v,
                window,
                cx,
            ),
            self.row(
                "已播放颜色",
                "已播放的歌词文字颜色",
                self.external_fields.played.clone(),
                cx,
            ),
            self.row(
                "未播放颜色",
                "未播放的歌词文字颜色",
                self.external_fields.unplayed.clone(),
                cx,
            ),
            self.row(
                "描边颜色",
                "歌词文字的描边颜色，透明则视为关闭描边",
                self.external_fields.stroke.clone(),
                cx,
            ),
            self.toggle(
                "desktop-mask",
                (
                    "文本背景遮罩",
                    "为每行歌词文字加半透明背景色块，提升弱对比下的可读性",
                ),
                |p| p.desktop_lyric.background_mask,
                |p, v| p.desktop_lyric.background_mask = v,
                window,
                cx,
            ),
            self.row(
                "遮罩颜色",
                "文本背景遮罩的颜色与透明度",
                self.external_fields.mask.clone(),
                cx,
            )
            .child_of(
                "文本背景遮罩",
                cx.global::<Preferences>().desktop_lyric.background_mask,
            ),
            self.toggle(
                "desktop-song-info",
                (
                    "常驻显示歌曲信息",
                    "始终显示歌曲名与艺术家，关闭后仅悬停时显示",
                ),
                |p| p.desktop_lyric.song_info,
                |p, v| p.desktop_lyric.song_info = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-animation",
                ("切换动画", "歌词行切换时的滑入 / 滑出过渡动画"),
                |p| p.desktop_lyric.animation,
                |p, v| p.desktop_lyric.animation = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-limit-bounds",
                (
                    "限制在屏幕内",
                    "拖拽时把窗口边界限制在当前屏幕的工作区范围内",
                ),
                |p| p.desktop_lyric.limit_bounds,
                |p, v| p.desktop_lyric.limit_bounds = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-top",
                ("窗口置顶", "桌面歌词窗口始终保持在最前"),
                |p| p.desktop_lyric.always_on_top,
                |p, v| p.desktop_lyric.always_on_top = v,
                window,
                cx,
            ),
            self.toggle(
                "desktop-lock",
                ("锁定窗口", "锁定后鼠标点击将穿透到下层窗口，无法拖动"),
                |p| p.desktop_lyric.locked,
                |p, v| p.desktop_lyric.locked = v,
                window,
                cx,
            ),
        ];
        vec![self.section("桌面歌词", rows, cx)]
    }
}

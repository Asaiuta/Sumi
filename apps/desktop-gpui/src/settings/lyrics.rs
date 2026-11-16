use super::*;
use crate::preferences::LyricStyle;

#[derive(Clone, Copy)]
enum Range {
    Size,
    Secondary,
    Weight,
    Position,
    Opacity,
    Mass,
    Damping,
    Stiffness,
    FadeWidth,
}
impl Range {
    const ALL: [Self; 9] = [
        Self::Size,
        Self::Secondary,
        Self::Weight,
        Self::Position,
        Self::Opacity,
        Self::Mass,
        Self::Damping,
        Self::Stiffness,
        Self::FadeWidth,
    ];
    fn spec(self) -> (&'static str, &'static str, f32, f32, f32) {
        match self {
            Self::Size => ("歌词字号", "主行文字大小", 12., 80., 1.),
            Self::Secondary => ("翻译/音译字号", "关闭跟随主行后生效", 12., 48., 1.),
            Self::Weight => ("歌词字重", "歌词文字粗细", 100., 900., 100.),
            Self::Position => (
                "对齐位置",
                "当前行在歌词区域中的垂直位置（0 = 顶部，1 = 底部）",
                0.1,
                0.9,
                0.01,
            ),
            Self::Opacity => (
                "非激活行透明度",
                "非当前行的基础透明度，同时影响翻译和音译的透明度",
                0.,
                1.,
                0.01,
            ),
            Self::Mass => ("质量", "值越大运动越迟钝，惯性越大", 0.1, 5., 0.1),
            Self::Damping => ("阻尼", "值越大振荡衰减越快，运动越平滑", 1., 50., 0.5),
            Self::FadeWidth => ("渐变宽度", "逐字高亮掩码的渐变宽度比例", 0.1, 1., 0.1),
            Self::Stiffness => ("刚度", "值越大弹簧回弹越快，频率越高", 10., 300., 5.),
        }
    }
    fn value(self, p: &LyricStyle) -> f32 {
        match self {
            Self::Size => p.font_size,
            Self::Secondary => p.secondary_size,
            Self::Weight => p.weight,
            Self::Position => p.align_position,
            Self::Opacity => p.inactive_opacity,
            Self::Mass => p.mass,
            Self::Damping => p.damping,
            Self::Stiffness => p.stiffness,
            Self::FadeWidth => p.word_fade_width,
        }
    }
    fn set(self, p: &mut LyricStyle, value: f32) {
        if matches!(self, Self::Mass | Self::Damping | Self::Stiffness) {
            p.spring_preset = 6;
        }
        match self {
            Self::Size => p.font_size = value,
            Self::Secondary => p.secondary_size = value,
            Self::Weight => p.weight = value,
            Self::Position => p.align_position = value,
            Self::Opacity => p.inactive_opacity = value,
            Self::Mass => p.mass = value,
            Self::Damping => p.damping = value,
            Self::Stiffness => p.stiffness = value,
            Self::FadeWidth => p.word_fade_width = value,
        }
    }
}
pub(super) struct Ranges {
    states: Vec<Entity<SliderState>>,
    _subscriptions: Vec<Subscription>,
}
impl Ranges {
    pub fn sync(&self, window: &mut Window, cx: &mut App) {
        let style = cx.global::<Preferences>().lyrics;
        for field in Range::ALL {
            let state = &self.states[field as usize];
            let value = field.value(&style);
            if state.read(cx).value().end() != value {
                state.update(cx, |state, cx| state.set_value(value, window, cx));
            }
        }
    }
    pub fn new(cx: &mut Context<SettingsView>) -> Self {
        let mut states = Vec::new();
        let mut subscriptions = Vec::new();
        for field in Range::ALL {
            let (_, _, min, max, step) = field.spec();
            let value = field.value(&cx.global::<Preferences>().lyrics);
            let state = cx.new(|_| {
                SliderState::new()
                    .min(min)
                    .max(max)
                    .step(step)
                    .default_value(value)
            });
            let mut original = None;
            subscriptions.push(cx.subscribe(&state, move |_, _, event, cx| {
                match event {
                    SliderEvent::Change(v) => {
                        let style = &cx.global::<Preferences>().lyrics;
                        original.get_or_insert((field.value(style), style.spring_preset));
                        preferences::preview(cx, |p| field.set(&mut p.lyrics, v.end()));
                    }
                    SliderEvent::Release(v) => {
                        original = None;
                        preferences::change(cx, |p| field.set(&mut p.lyrics, v.end()))
                    }
                    SliderEvent::Cancel => {
                        if let Some((value, preset)) = original.take() {
                            preferences::preview(cx, |p| {
                                field.set(&mut p.lyrics, value);
                                if matches!(field, Range::Mass | Range::Damping | Range::Stiffness)
                                {
                                    p.lyrics.spring_preset = preset;
                                }
                            });
                        }
                    }
                }
                cx.notify();
            }));
            states.push(state);
        }
        Self {
            states,
            _subscriptions: subscriptions,
        }
    }
}
impl SettingsView {
    fn lyric_range(&self, field: Range, cx: &App) -> SettingRow {
        let (label, description, _, _, _) = field.spec();
        let state = &self.lyric_ranges.states[field as usize];
        let marks: &[f32] = match field {
            Range::Size => &[12., 48., 80.],
            Range::Secondary => &[12., 24., 48.],
            Range::Weight => &[100., 400., 700., 900.],
            Range::Position => &[0.1, 0.35, 0.9],
            Range::Opacity => &[0., 0.2, 1.],
            Range::Mass => &[0.1, 0.9, 5.],
            Range::Damping => &[1., 15., 50.],
            Range::Stiffness => &[10., 90., 300.],
            Range::FadeWidth => &[0.1, 0.5, 1.],
        };
        let style = cx.global::<Preferences>().lyrics;
        let preset_parameter = matches!(field, Range::Mass | Range::Damping | Range::Stiffness);
        let preset_disabled = preset_parameter && style.spring_preset != 6;
        let disabled =
            preset_disabled || (matches!(field, Range::Secondary) && style.secondary_follows);
        self.row(
            label,
            description,
            super::slider::SettingSlider::new(state, label, marks)
                .scaled(self.scale)
                .disabled(disabled)
                .disabled_opacity(if preset_parameter { 1. } else { 0.4 }),
            cx,
        )
        .dimmed(preset_disabled)
    }
    pub(super) fn lyrics(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        let content = self.section(
            "内容样式",
            [
                self.toggle(
                    "lyric-adaptive",
                    ("自适应字号", "歌词字号随窗口高度调整"),
                    |p| p.lyrics.adaptive_size,
                    |p, v| p.lyrics.adaptive_size = v,
                    window,
                    cx,
                ),
                self.lyric_range(Range::Size, cx),
                self.toggle(
                    "lyric-follow",
                    ("副行字号跟随主行", "副行字号为主行的一半"),
                    |p| p.lyrics.secondary_follows,
                    |p, v| p.lyrics.secondary_follows = v,
                    window,
                    cx,
                ),
                self.lyric_range(Range::Secondary, cx),
                self.lyric_range(Range::Weight, cx),
                self.toggle(
                    "lyric-translation",
                    ("显示翻译", "显示歌词的翻译文本"),
                    |p| p.lyrics.translation,
                    |p, v| p.lyrics.translation = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-romanization",
                    ("显示逐行音译", "显示歌词行的音译文本"),
                    |p| p.lyrics.romanization,
                    |p, v| p.lyrics.romanization = v,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        let alignment = self.row(
            "歌词水平对齐",
            "自动按演唱声部分左右显示，也可统一靠左、居中或靠右",
            crate::select_field::SelectField::new(
                "lyric-align",
                "歌词水平对齐",
                &["自动", "左对齐", "居中", "右对齐"],
                cx.global::<Preferences>().lyrics.alignment,
            )
            .scaled(self.scale)
            .on_change(|i, _, cx| preferences::change(cx, |p| p.lyrics.alignment = i)),
            cx,
        );
        let effects = self.section(
            "显示效果",
            [
                alignment,
                self.toggle(
                    "lyric-scale",
                    ("歌词缩放", "聚焦播放行，非激活行轻微缩小"),
                    |p| p.lyrics.scale,
                    |p, v| p.lyrics.scale = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-word",
                    ("逐字高亮", "逐字显示歌词高亮进度"),
                    |p| p.lyrics.word_highlight,
                    |p, v| p.lyrics.word_highlight = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "lyric-hide",
                    ("隐藏已播放行", "播放过的歌词行自动隐藏"),
                    |p| p.lyrics.hide_played,
                    |p, v| p.lyrics.hide_played = v,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        let spring = self.section(
            "弹簧动画",
            [
                self.row(
                    "弹簧预设",
                    "歌词滚动动画的弹簧物理参数预设",
                    crate::select_field::SelectField::new(
                        "lyric-spring",
                        "弹簧预设",
                        &[
                            "默认",
                            "更平滑",
                            "快速跟手",
                            "果冻感",
                            "厚重缓慢",
                            "无弹跳",
                            "自定义",
                        ],
                        cx.global::<Preferences>().lyrics.spring_preset,
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        preferences::change(cx, |p| p.lyrics.set_spring_preset(index))
                    }),
                    cx,
                ),
                self.lyric_range(Range::Mass, cx),
                self.lyric_range(Range::Damping, cx),
                self.lyric_range(Range::Stiffness, cx),
            ],
            cx,
        );
        let layout = self.section(
            "布局与透明度",
            [
                self.lyric_range(Range::Position, cx),
                self.lyric_range(Range::FadeWidth, cx),
                self.lyric_range(Range::Opacity, cx),
            ],
            cx,
        );
        vec![content, effects, spring, layout]
    }
}

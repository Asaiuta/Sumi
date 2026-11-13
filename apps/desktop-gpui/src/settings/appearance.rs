use super::*;

impl SettingsView {
    pub(super) fn appearance(&self, window: &mut Window, cx: &mut App) -> Vec<Section> {
        use preferences::ColorMode;
        let mode = cx.global::<Preferences>().color_mode;
        let modes = [ColorMode::Light, ColorMode::Dark, ColorMode::System];
        let selector = crate::select_field::SelectField::new(
            "theme-mode",
            "主题模式",
            &["浅色模式", "深色模式", "跟随系统"],
            modes.iter().position(|value| *value == mode).unwrap_or(2),
        )
        .scaled(self.scale)
        .on_change(move |index, _, cx| preferences::change(cx, |p| p.color_mode = modes[index]));
        let source = crate::select_field::SelectField::new(
            "theme-source",
            "主题色来源",
            &["默认主题色", "自定义主色", "跟随封面 / 背景", "无主题色"],
            cx.global::<Preferences>().theme_source.index(),
        )
        .scaled(self.scale)
        .on_change(|i, _, cx| {
            preferences::change(cx, |p| p.theme_source = preferences::ThemeSource::ALL[i])
        });
        let custom = self
            .row(
                "自定义主题色",
                "自定义来源使用的主色",
                self.custom_color.clone(),
                cx,
            )
            .child_of(
                "主题色来源",
                cx.global::<Preferences>().theme_source == preferences::ThemeSource::Custom,
            );
        let theme = self.section(
            "主题与颜色",
            [
                self.row("主题模式", "应用的颜色主题", selector, cx),
                self.row("主题色来源", "主题色的获取方式", source, cx),
                custom,
                self.toggle(
                    "global-tint",
                    ("全局着色", "将主题色应用到全局界面"),
                    |p| p.global_tint,
                    |p, v| p.global_tint = v,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        let fonts = self.fonts.clone();
        let font = self.section(
            "字体",
            [self.row(
                "字体配置",
                "统一配置应用、歌词和外部歌词窗口的字体",
                crate::controls::ActionButton::labeled("configure-fonts", "配置", "", 32.)
                    .solid(
                        crate::theme::colors(cx).accent,
                        crate::theme::colors(cx).accent,
                    )
                    .fill(0.1)
                    .hover_fill(0.16)
                    .scaled(self.scale)
                    .on_click(move |_, window, cx| {
                        fonts.update(cx, |fonts, cx| fonts.open(window, cx))
                    }),
                cx,
            )],
            cx,
        );
        let layout = self.section(
            "布局",
            [
                self.row(
                    "歌曲列表样式",
                    "配置歌曲列表的展示密度",
                    crate::select_field::SelectField::new(
                        "track-density",
                        "歌曲列表样式",
                        &["舒适", "紧凑"],
                        usize::from(cx.global::<Preferences>().compact_tracks),
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        preferences::change(cx, |p| p.compact_tracks = index == 1)
                    }),
                    cx,
                ),
                self.toggle(
                    "collapsed-sidebar",
                    ("折叠侧边栏", "将侧边栏折叠为图标模式"),
                    |p| p.collapsed_sidebar,
                    |p, v| p.collapsed_sidebar = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "sidebar-playlist-cover",
                    ("歌单显示封面", "侧边栏的歌单项以歌单封面替代默认图标"),
                    |p| p.sidebar_playlist_cover,
                    |p, v| p.sidebar_playlist_cover = v,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        let reduce = self.toggle(
            "reduce-motion",
            ("减弱动画", "减少界面动态效果，降低性能消耗"),
            |p| p.reduce_motion,
            |p, v| p.reduce_motion = v,
            window,
            cx,
        );
        let fade = cx.global::<Preferences>().route_fade;
        let select = crate::select_field::SelectField::new(
            "route-transition",
            "页面切换",
            &["无", "淡入淡出"],
            usize::from(fade),
        )
        .scaled(self.scale)
        .on_change(|index, _, cx| preferences::change(cx, |p| p.route_fade = index == 1));
        let route = self.row("页面切换", "切换页面时的过渡动画效果", select, cx);
        let motion = self.section("过渡与动画", [reduce, route], cx);
        let time = self.row(
            "时间显示格式",
            "底栏右侧和播放页面底部的时间如何显示（单击时间可以快速切换）",
            crate::select_field::SelectField::new(
                "time-format",
                "时间显示格式",
                &preferences::TimeFormat::LABELS,
                cx.global::<Preferences>().time_format.index(),
            )
            .scaled(self.scale)
            .on_change(|index, _, cx| {
                preferences::change(cx, |p| p.time_format = preferences::TimeFormat::ALL[index])
            }),
            cx,
        );
        let progress_lyrics = self
            .toggle(
                "progress-lyrics",
                (
                    "进度条悬浮时显示歌词",
                    "悬浮提示框中同时显示当前时间对应的歌词",
                ),
                |p| p.progress_lyrics,
                |p, v| p.progress_lyrics = v,
                window,
                cx,
            )
            .child_of(
                "显示进度条悬浮信息",
                cx.global::<Preferences>().progress_tooltip,
            );
        let bar = self.section(
            "播放栏",
            [
                self.toggle(
                    "bar-lyrics",
                    ("播放时显示歌词", "底部播放栏播放时将歌手名替换为当前歌词"),
                    |p| p.bar_lyrics,
                    |p, v| p.bar_lyrics = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "progress-tooltip",
                    ("显示进度条悬浮信息", "拖拽进度条时显示悬浮提示框"),
                    |p| p.progress_tooltip,
                    |p, v| p.progress_tooltip = v,
                    window,
                    cx,
                ),
                progress_lyrics,
                self.toggle(
                    "snap-to-lyric",
                    ("进度调节吸附最近歌词", "调节进度时自动吸附到最近的歌词行"),
                    |p| p.snap_to_lyric,
                    |p, v| p.snap_to_lyric = v,
                    window,
                    cx,
                ),
                time,
            ],
            cx,
        );
        let slider =
            super::slider::SettingSlider::new(&self.ratio, "封面/歌词占比", &[0.3, 0.45, 0.6])
                .percent()
                .scaled(self.scale);
        let ratio = self.row(
            "封面/歌词占比",
            "播放页封面与歌词区域的宽度比例",
            slider,
            cx,
        );
        let full = self.section(
            "播放页",
            [
                self.row(
                    "播放器背景",
                    "全屏播放器的背景类型",
                    crate::select_field::SelectField::new(
                        "player-background",
                        "播放器背景",
                        &preferences::PlayerBackground::LABELS,
                        cx.global::<Preferences>().player_background.index(),
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        preferences::change(cx, |p| {
                            p.player_background = preferences::PlayerBackground::ALL[index]
                        })
                    }),
                    cx,
                ),
                self.row(
                    "封面布局",
                    "全屏播放器封面的呈现方式",
                    crate::select_field::SelectField::new(
                        "cover-layout",
                        "封面布局",
                        &["默认", "全屏封面"],
                        usize::from(cx.global::<Preferences>().fullscreen_cover),
                    )
                    .scaled(self.scale)
                    .on_change(|index, _, cx| {
                        preferences::change(cx, |p| p.fullscreen_cover = index == 1)
                    }),
                    cx,
                ),
                ratio,
                self.toggle(
                    "auto-center",
                    ("自动居中封面", "无歌词时自动居中封面并隐藏歌词区域"),
                    |p| p.auto_center_cover,
                    |p, v| p.auto_center_cover = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "follow-cover-color",
                    ("跟随封面颜色", "歌词颜色跟随当前封面主色调"),
                    |p| p.follow_cover_color,
                    |p, v| p.follow_cover_color = v,
                    window,
                    cx,
                ),
                self.toggle(
                    "auto-immersive",
                    (
                        "自动沉浸模式",
                        "鼠标静止或离开窗口时，自动隐藏全屏播放器顶/底栏与鼠标",
                    ),
                    |p| p.auto_immersive,
                    |p, v| p.auto_immersive = v,
                    window,
                    cx,
                ),
            ],
            cx,
        );
        vec![theme, font, layout, motion, bar, full]
    }
}

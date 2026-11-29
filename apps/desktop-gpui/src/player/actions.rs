use super::*;
use crate::assets::Icon;
use crate::controls::standard;

impl PlayerView {
    pub(super) fn lyric_actions(
        &self,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.offset.update(cx, |control, cx| {
            control.configure(&self.snapshot.playback, self.ink, self.full, window, cx);
        });
        let visible = !self.immersive.read(cx).active()
            && (self.full_hovered || self.offset.read(cx).is_open());
        let alpha = motion::transition(
            "lyric-actions-opacity",
            if visible { 1. } else { 0. },
            standard(300),
            window,
            cx,
        );
        let ink = self.ink;
        let separator = || div().h(px(1.)).w(px(24.)).my(px(4.)).bg(tint(ink, 0.25));
        div()
            .absolute()
            .right(px(12.))
            .top(px((height - 24. - 250.) / 2.))
            .w(px(40.))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(8.))
            .opacity(alpha)
            .when(!visible && alpha < 0.001, |el| el.invisible())
            .child(
                circle("lyric-copy", "assets.copy_lyrics", Icon::Copy, 40., ink)
                    .glyph(20.)
                    .hover_fill(0.1)
                    .disabled(self.snapshot.lyrics.lines.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.copy_lyrics.update(cx, |dialog, cx| {
                            dialog.open(
                                &this.snapshot.playback,
                                this.snapshot.lyrics.lines.clone(),
                                window,
                                cx,
                            )
                        });
                    })),
            )
            .child(separator())
            .child(
                circle(
                    "lyric-advance",
                    "assets.lyrics_500_ms_105",
                    Icon::Plus,
                    40.,
                    ink,
                )
                .glyph(20.)
                .hover_fill(0.1)
                .on_click(cx.listener(|this, _, _, cx| this.shift_lyrics(500, cx))),
            )
            .child(self.offset.clone())
            .child(
                circle("lyric-delay", "assets.lyrics_500_ms", Icon::Minus, 40., ink)
                    .glyph(20.)
                    .hover_fill(0.1)
                    .on_click(cx.listener(|this, _, _, cx| this.shift_lyrics(-500, cx))),
            )
            .child(separator())
            .child(
                circle("lyric-settings", "assets.lyrics", Icon::Settings2, 40., ink)
                    .glyph(20.)
                    .hover_fill(0.1)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.settings.update(cx, |settings, cx| {
                            settings.open_category(crate::settings::Category::Lyrics, window, cx)
                        });
                    })),
            )
    }
    fn shift_lyrics(&self, delta: i32, cx: &mut App) {
        crate::preferences::change(cx, |p| {
            let value = p.lyric_offsets.get(&self.snapshot.playback);
            p.lyric_offsets.set(&self.snapshot.playback, value + delta);
        });
    }
}

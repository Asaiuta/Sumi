//! Inspect the platform-resolved faces used by the native text stack.
use gpui_kit::*;
fn main() {
    application().run(|cx| {
        let text_system = WindowTextSystem::new(cx.text_system().clone());
        for family in ["Segoe UI", "Microsoft YaHei UI"] {
            for weight in [
                FontWeight::NORMAL,
                FontWeight::MEDIUM,
                FontWeight::SEMIBOLD,
                FontWeight::BOLD,
            ] {
                let text: SharedString = "月明かりの宴 Visual Study".into();
                let font = Font {
                    weight,
                    fallbacks: Some(FontFallbacks::from_fonts(vec!["Microsoft YaHei UI".into()])),
                    ..font(family)
                };
                let line = text_system.shape_line(
                    text.clone(),
                    px(16.),
                    &[TextRun {
                        len: text.len(),
                        font,
                        color: rgb(0).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                println!(
                    "{family} {weight:?}: {:?}",
                    line.runs
                        .iter()
                        .map(|r| cx.text_system().get_font_for_id(r.font_id))
                        .collect::<Vec<_>>()
                );
            }
        }
        cx.quit();
    });
}

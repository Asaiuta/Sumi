//! Resolve mixed-script labels using the installed reference's Windows faces.
//! Pin CJK titles to the face observed through CDP instead of the platform's
//! language-dependent fallback. CSS medium uses regular in a regular/bold family.
use gpui_kit::*;

#[derive(IntoElement)]
pub struct Label(SharedString);
pub fn label(value: impl Into<SharedString>) -> Label {
    Label(value.into())
}

/// Chromium's normal line box rounds the platform ascent and descent separately.
/// Resolve the chosen face so custom fonts retain their own vertical metrics.
pub fn normal_line_height(font: &Font, size: f32, window: &Window) -> Pixels {
    let system = window.text_system();
    let id = system.resolve_font(font);
    px(f32::from(system.ascent(id, px(size))).round()
        + f32::from(system.descent(id, px(size))).abs().round())
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32, 0x2e80..=0xa4cf | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xffef | 0x20000..=0x323af)
}
fn cjk_weight(weight: FontWeight) -> FontWeight {
    if weight <= FontWeight::MEDIUM {
        FontWeight::NORMAL
    } else {
        FontWeight::BOLD
    }
}
impl RenderOnce for Label {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let style = window.text_style();
        let runs = runs(&self.0, style.font(), style.color);
        StyledText::new(self.0).with_runs(runs)
    }
}

/// Measurement and custom lyric painting must resolve the same faces as Label.
pub fn runs(text: &str, font: Font, color: Hsla) -> Vec<TextRun> {
    let mut runs: Vec<TextRun> = Vec::new();
    let mut previous = None;
    for ch in text.chars() {
        let cjk = is_cjk(ch);
        if previous == Some(cjk) {
            if let Some(run) = runs.last_mut() {
                run.len += ch.len_utf8();
            }
        } else {
            let mut font = font.clone();
            if cjk && font.family.as_ref() == "Segoe UI" {
                font.family = "Microsoft YaHei UI".into();
                font.weight = cjk_weight(font.weight);
            }
            runs.push(TextRun {
                len: ch.len_utf8(),
                font,
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
            previous = Some(cjk);
        }
    }
    runs
}

/// Shape paragraphs separately. GPUI 0.3.11 advances the third paragraph's
/// run offset by its own length, which misassigns mixed-script font runs when
/// explicit newline-separated paragraphs have different UTF-8 lengths.
pub fn paragraphs(
    text: &str,
    fonts: &crate::preferences::fonts::LyricFonts,
    size: Pixels,
    color: Hsla,
    width: Pixels,
    window: &Window,
) -> anyhow::Result<Vec<WrappedLine>> {
    let mut shaped = Vec::new();
    for paragraph in text.split('\n') {
        shaped.extend(window.text_system().shape_text(
            paragraph.to_owned().into(),
            size,
            &lyric_runs(paragraph, fonts, color),
            Some(width),
            None,
        )?);
    }
    Ok(shaped)
}

fn lyric_runs(
    text: &str,
    fonts: &crate::preferences::fonts::LyricFonts,
    color: Hsla,
) -> Vec<TextRun> {
    let japanese = text
        .chars()
        .any(|ch| matches!(ch as u32, 0x3040..=0x30ff | 0x31f0..=0x31ff));
    let mut result: Vec<TextRun> = Vec::new();
    let mut previous_font = None;
    for ch in text.chars() {
        let index = match ch as u32 {
            0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af => 2,
            _ if is_cjk(ch) => usize::from(japanese),
            _ => 3,
        };
        let use_default_cjk = is_cjk(ch) && fonts.0[index].family.as_ref() == "Segoe UI";
        let font_key = (index, use_default_cjk);
        if previous_font == Some(font_key)
            && let Some(last) = result.last_mut()
        {
            last.len += ch.len_utf8();
            continue;
        }
        previous_font = Some(font_key);
        let mut font = fonts.0[index].clone();
        if use_default_cjk {
            font.family = "Microsoft YaHei UI".into();
            font.weight = cjk_weight(font.weight);
        }
        if let Some(last) = result.last_mut()
            && last.font == font
        {
            last.len += ch.len_utf8();
        } else {
            result.push(TextRun {
                len: ch.len_utf8(),
                font,
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{lyric_runs, runs};
    use crate::preferences::fonts::LyricFonts;
    use gpui_kit::{FontWeight, font, rgb};

    #[test]
    fn configured_faces_survive_mixed_script_shaping_with_utf8_offsets() {
        let faces = LyricFonts([
            font("Chinese"),
            font("Japanese"),
            font("Korean"),
            font("Latin"),
        ])
        .weighted(500.);
        let text = "中文한글ABC";
        let shaped = lyric_runs(text, &faces, rgb(0xffffff).into());
        assert_eq!(shaped.iter().map(|run| run.len).sum::<usize>(), text.len());
        assert_eq!(
            shaped
                .iter()
                .map(|run| (run.len, run.font.family.as_ref()))
                .collect::<Vec<_>>(),
            [(6, "Chinese"), (6, "Korean"), (3, "Latin")]
        );
        assert!(
            shaped
                .iter()
                .all(|run| run.font.weight == FontWeight::MEDIUM)
        );
        assert_eq!(
            lyric_runs("帰り道", &faces, rgb(0xffffff).into())[0]
                .font
                .family
                .as_ref(),
            "Japanese"
        );
    }

    #[test]
    fn explicit_global_font_is_not_overwritten_by_the_default_cjk_face() {
        let shaped = runs("A中文", font("Noto Sans CJK SC"), rgb(0xffffff).into());
        assert!(
            shaped
                .iter()
                .all(|run| run.font.family.as_ref() == "Noto Sans CJK SC")
        );
        let defaults = runs("A中文", font("Segoe UI"), rgb(0xffffff).into());
        assert_eq!(defaults[0].font.family.as_ref(), "Segoe UI");
        assert_eq!(defaults[1].font.family.as_ref(), "Microsoft YaHei UI");
    }

    #[test]
    fn lyric_runs_preserve_mixed_scripts_fallbacks_and_equivalent_faces() {
        let distinct = LyricFonts([
            font("Chinese"),
            font("Japanese"),
            font("Korean"),
            font("Latin"),
        ]);
        let shared = LyricFonts(std::array::from_fn(|_| font("Segoe UI")));
        let custom = LyricFonts(std::array::from_fn(|_| font("Noto Sans CJK SC")));
        for fonts in [distinct, shared, custom] {
            for weight in [100., 400., 500., 700., 900.] {
                let fonts = fonts.weighted(weight);
                for text in [
                    "",
                    "AB中文CD한글",
                    "帰り道 日本語ABC",
                    "夜色 slowly 𠮷𠮷",
                    "e\u{301} العربية ไทย 🙂",
                    "first\n中文\nthird",
                    "かなカナ中文123漢字한글",
                ] {
                    let color = rgb(0x7356a1).into();
                    let expected = reference_lyric_runs(text, &fonts, color);
                    let actual = lyric_runs(text, &fonts, color);
                    assert_eq!(actual, expected, "text={text:?}, weight={weight}");
                    assert_eq!(actual.iter().map(|r| r.len).sum::<usize>(), text.len());
                }
            }
        }
    }
    fn reference_lyric_runs(
        text: &str,
        fonts: &LyricFonts,
        color: gpui_kit::Hsla,
    ) -> Vec<gpui_kit::TextRun> {
        let japanese = text
            .chars()
            .any(|ch| matches!(ch as u32, 0x3040..=0x30ff | 0x31f0..=0x31ff));
        let mut result: Vec<gpui_kit::TextRun> = Vec::new();
        for ch in text.chars() {
            let index = match ch as u32 {
                0x1100..=0x11ff | 0x3130..=0x318f | 0xac00..=0xd7af => 2,
                _ if super::is_cjk(ch) => usize::from(japanese),
                _ => 3,
            };
            let mut font = fonts.0[index].clone();
            if super::is_cjk(ch) && font.family.as_ref() == "Segoe UI" {
                font.family = "Microsoft YaHei UI".into();
                font.weight = super::cjk_weight(font.weight);
            }
            if let Some(last) = result.last_mut()
                && last.font == font
            {
                last.len += ch.len_utf8();
            } else {
                result.push(gpui_kit::TextRun {
                    len: ch.len_utf8(),
                    font,
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
            }
        }
        result
    }
}

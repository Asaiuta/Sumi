//! Font chains are persisted as user-editable strings; native faces are resolved
//! once when preferences change, not independently by each page.
use gpui_kit::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FontPreferences {
    pub global: String,
    pub lyric: String,
    pub chinese: String,
    pub japanese: String,
    pub korean: String,
    pub latin: String,
    pub desktop_lyric: String,
    pub dynamic_island: String,
    pub taskbar_lyric: String,
}

#[derive(Clone)]
pub struct LyricFonts(pub [Font; 4]);
impl LyricFonts {
    pub fn weighted(&self, weight: f32) -> Self {
        Self(self.0.clone().map(|mut font| {
            font.weight = FontWeight(weight);
            font
        }))
    }
}

pub struct ResolvedFonts {
    pub app: Font,
    pub lyrics: LyricFonts,
    pub desktop_lyric: Font,
    pub dynamic_island: Font,
    pub taskbar_lyric: Font,
    pub revision: u64,
}
impl Global for ResolvedFonts {}

pub fn parse_chain(value: &str) -> Vec<String> {
    // Commas inside quoted family names are part of that family.
    let mut chain = Vec::new();
    let mut family = String::new();
    let mut quote = None;
    for ch in value.chars() {
        if Some(ch) == quote {
            quote = None;
        } else if quote.is_none() && matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if quote.is_none() && ch == ',' {
            push_family(&mut chain, &mut family);
        } else {
            family.push(ch);
        }
    }
    push_family(&mut chain, &mut family);
    chain
}
fn push_family(chain: &mut Vec<String>, family: &mut String) {
    let value = family.trim();
    if !value.is_empty() && !chain.iter().any(|f| f.eq_ignore_ascii_case(value)) {
        chain.push(value.to_owned());
    }
    family.clear();
}
pub fn format_chain(chain: &[String]) -> String {
    chain
        .iter()
        .map(|name| {
            if name.chars().any(|ch| ch.is_whitespace() || ch == ',') {
                format!("\"{name}\"")
            } else {
                name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn resolve(chain: &str, inherited: &Font) -> Font {
    let names = parse_chain(chain);
    let Some(first) = names.first() else {
        return inherited.clone();
    };
    let mut fallbacks: Vec<String> = names.iter().skip(1).cloned().collect();
    fallbacks.extend(["Segoe UI".into(), "Microsoft YaHei UI".into()]);
    Font {
        fallbacks: Some(FontFallbacks::from_fonts(fallbacks)),
        ..font(first.clone())
    }
}

pub fn apply(preferences: &FontPreferences, cx: &mut App) {
    let default = Font {
        fallbacks: Some(FontFallbacks::from_fonts(vec!["Microsoft YaHei UI".into()])),
        ..font("Segoe UI")
    };
    let app = resolve(&preferences.global, &default);
    let lyric = resolve(&preferences.lyric, &app);
    let lyrics = LyricFonts([
        resolve(&preferences.chinese, &lyric),
        resolve(&preferences.japanese, &lyric),
        resolve(&preferences.korean, &lyric),
        resolve(&preferences.latin, &lyric),
    ]);
    let revision = cx
        .try_global::<ResolvedFonts>()
        .map_or(0, |fonts| fonts.revision + 1);
    cx.set_global(ResolvedFonts {
        desktop_lyric: resolve(&preferences.desktop_lyric, &app),
        dynamic_island: resolve(&preferences.dynamic_island, &app),
        taskbar_lyric: resolve(&preferences.taskbar_lyric, &app),
        app,
        lyrics,
        revision,
    });
}

#[cfg(test)]
mod tests {
    use super::{format_chain, parse_chain};

    #[test]
    fn chains_preserve_order_and_quoted_names_without_duplicate_fallbacks() {
        let names = parse_chain(" 'Noto Sans CJK SC', \"Family, Alternate\", Arial, arial, ,");
        assert_eq!(names, ["Noto Sans CJK SC", "Family, Alternate", "Arial"]);
        assert_eq!(parse_chain(&format_chain(&names)), names);
        assert!(parse_chain(" , '' ").is_empty());
    }
}

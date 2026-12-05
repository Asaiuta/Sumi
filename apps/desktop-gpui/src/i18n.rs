//! Embedded UI catalogs. Locale is shared with GPUI Component; domain data is never translated.
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Locale {
    #[serde(rename = "en-US")]
    English,
    #[default]
    #[serde(rename = "zh-CN", other)]
    Chinese,
}

impl Locale {
    pub const ALL: [Self; 2] = [Self::Chinese, Self::English];
    pub const NAMES: [&'static str; 2] = ["简体中文", "English"];

    pub fn code(self) -> &'static str {
        match self {
            Self::Chinese => "zh-CN",
            Self::English => "en-US",
        }
    }

    pub fn current() -> Self {
        match &*rust_i18n::locale() {
            "en-US" => Self::English,
            _ => Self::Chinese,
        }
    }

    pub fn index(self) -> usize {
        usize::from(self == Self::English)
    }

    pub fn apply(self) {
        // The component dictionary resolves en-US through its en fallback.
        gpui_kit::component::set_locale(self.code());
    }
}

/// The embedded, immutable backend only returns borrowed values. Unknown keys
/// remain readable; catalog validation rejects missing product keys before shipping.
pub fn text_in(key: &'static str, locale: Locale) -> &'static str {
    match crate::_rust_i18n_try_translate(locale.code(), key)
        .or_else(|| crate::_rust_i18n_try_translate("en-US", key))
    {
        Some(Cow::Borrowed(value)) => value,
        _ => key,
    }
}

pub fn text(key: &'static str) -> &'static str {
    text_in(key, Locale::current())
}

/// A control may have an application-supplied label instead of a catalog key.
pub fn control_label(key: &str) -> Cow<'_, str> {
    crate::_rust_i18n_try_translate(Locale::current().code(), key).unwrap_or(Cow::Borrowed(key))
}

/// Retained UI notices keep their identity and arguments, so a language change
/// does not require replaying the operation that produced them.
#[derive(Clone, Debug, PartialEq, Eq, gpui_kit::IntoElement)]
pub enum Message {
    Key(&'static str),
    Formatted(&'static str, Vec<(&'static str, Message)>),
    Literal(String),
    Diagnostic(String),
    Service(&'static str, String),
    Joined(Vec<Message>, &'static str),
}

impl Default for Message {
    fn default() -> Self {
        Self::Literal(String::new())
    }
}

impl From<Message> for gpui_kit::SharedString {
    fn from(message: Message) -> Self {
        message.to_string().into()
    }
}

impl gpui_kit::RenderOnce for Message {
    fn render(self, _: &mut gpui_kit::Window, _: &mut gpui_kit::App) -> impl gpui_kit::IntoElement {
        self.to_string()
    }
}

impl Message {
    pub fn joined(messages: Vec<Self>, separator: &'static str) -> Self {
        Self::Joined(messages, separator)
    }
    /// Keep a nested failure translatable instead of freezing it in a string.
    pub fn context(self, key: &'static str, parameter: &'static str) -> Self {
        Self::Formatted(key, vec![(parameter, self)])
    }

    pub fn render(&self, locale: Locale) -> String {
        match self {
            Self::Joined(messages, separator) => messages
                .iter()
                .map(|message| message.render(locale))
                .collect::<Vec<_>>()
                .join(separator),
            Self::Key(key) => text_in(key, locale).to_owned(),
            Self::Literal(value) => value.clone(),
            Self::Diagnostic(value) => diagnostic_text(value, locale),
            Self::Service(key, detail) => rust_i18n::replace_patterns(
                text_in(key, locale),
                &["detail"],
                &[diagnostic_text(detail, locale)],
            ),
            Self::Formatted(key, values) => {
                let keys: Vec<_> = values.iter().map(|(key, _)| *key).collect();
                let values: Vec<_> = values
                    .iter()
                    .map(|(_, value)| match value {
                        Self::Literal(value) => Cow::Borrowed(value.as_str()),
                        Self::Key(key) => Cow::Borrowed(text_in(key, locale)),
                        _ => Cow::Owned(value.render(locale)),
                    })
                    .collect();
                rust_i18n::replace_patterns_cow(text_in(key, locale), &keys, &values)
            }
        }
    }
}

impl std::fmt::Display for Message {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.render(Locale::current()))
    }
}

impl From<String> for Message {
    fn from(value: String) -> Self {
        Self::Literal(value)
    }
}

impl From<&str> for Message {
    fn from(value: &str) -> Self {
        Self::Literal(value.to_owned())
    }
}

impl std::error::Error for Message {}

/// Translate the typed service category at the presentation boundary. Diagnostic
/// details and external messages are bounded literals, never catalog identities.
pub fn error(error: &(impl std::fmt::Display + std::any::Any)) -> Message {
    use sumi_application::application::AppError;
    let any = error as &dyn std::any::Any;
    if let Some(message) = any.downcast_ref::<Message>() {
        return message.clone();
    }
    if let Some(value) = any.downcast_ref::<String>() {
        return Message::Diagnostic(diagnostic_detail(value));
    }
    let service = any.downcast_ref::<AppError>().or_else(|| {
        any.downcast_ref::<anyhow::Error>()
            .and_then(|error| error.downcast_ref::<AppError>())
    });
    if let Some(error) = any.downcast_ref::<anyhow::Error>()
        && let Some(message) = error.downcast_ref::<Message>()
    {
        return message.clone();
    }
    let key = match service {
        Some(AppError::Closing) => "error.closing",
        Some(AppError::Busy) => "error.busy",
        Some(AppError::Cancelled) => "error.cancelled",
        Some(AppError::Timeout(_)) => "error.timeout",
        Some(AppError::InvalidInput(_)) => "error.invalid_input",
        Some(AppError::NotFound(_)) => "error.not_found",
        Some(AppError::Conflict(_)) => "error.conflict",
        Some(AppError::Unauthorized(_) | AppError::NcmSessionExpired) => "error.unauthorized",
        Some(AppError::RateLimited(_)) => "error.rate_limited",
        Some(AppError::Upstream(_)) => "error.upstream",
        Some(AppError::OutcomeUnknown(_)) => "error.outcome_unknown",
        Some(AppError::Database(_) | AppError::Failed(_) | AppError::WorkerTerminated(_))
        | None => "error.failed",
    };
    if matches!(
        service,
        Some(AppError::Closing | AppError::Busy | AppError::Cancelled)
    ) {
        return Message::Key(key);
    }
    let detail = match service {
        Some(
            AppError::Timeout(value)
            | AppError::InvalidInput(value)
            | AppError::NotFound(value)
            | AppError::Conflict(value)
            | AppError::Unauthorized(value)
            | AppError::RateLimited(value)
            | AppError::Upstream(value)
            | AppError::OutcomeUnknown(value)
            | AppError::Failed(value),
        ) => value.clone(),
        _ => error.to_string(),
    };
    Message::Service(key, diagnostic_detail(&detail))
}

/// Exact source-message IDs are limited to known service diagnostics. This also
/// handles saved job messages from before the UI had a locale. Never use this
/// accessor for track metadata, paths, lyrics, or other user-authored content.
fn diagnostic_text(value: &str, locale: Locale) -> String {
    if let Some(text) =
        crate::_rust_i18n_try_translate(locale.code(), format!("diagnostic.{value}"))
    {
        return text.into_owned();
    }
    if value.contains('；') {
        return value
            .split('；')
            .map(|part| diagnostic_text(part, locale))
            .collect::<Vec<_>>()
            .join(if locale == Locale::Chinese {
                "；"
            } else {
                "; "
            });
    }
    // Known format-message prefixes end before an opaque diagnostic argument.
    // No substring replacement: paths, credentials and upstream prose are data.
    if let Some((prefix, detail)) = value.split_once(['：', ':'])
        && let Some(text) =
            crate::_rust_i18n_try_translate(locale.code(), format!("diagnostic.{prefix}"))
    {
        return format!(
            "{text}{}{}",
            if locale == Locale::Chinese {
                "："
            } else {
                ": "
            },
            diagnostic_text(detail.trim(), locale)
        );
    }
    value.to_owned()
}

pub fn diagnostic(value: &str) -> Message {
    Message::Diagnostic(diagnostic_detail(value))
}

pub fn fm_category(
    category: sumi_application::application::ncm::radio::SceneCategory,
) -> &'static str {
    use sumi_application::application::ncm::radio::SceneCategory;
    match category {
        SceneCategory::Activities => crate::tr!("fm.category_activities"),
        SceneCategory::Mood => crate::tr!("fm.category_mood"),
        SceneCategory::Genres => crate::tr!("fm.category_genres"),
    }
}

pub fn fm_scene(id: &str) -> Cow<'_, str> {
    crate::_rust_i18n_try_translate(Locale::current().code(), id).unwrap_or(Cow::Borrowed(id))
}

fn diagnostic_detail(value: &str) -> String {
    let bounded: String = value.chars().take(512).collect();
    bounded
        .split_whitespace()
        .map(|word| {
            if word.contains("://") && (word.contains('?') || word.contains('@')) {
                "[URL]"
            } else if ["music_u=", "token=", "cookie=", "password="]
                .iter()
                .any(|key| word.to_ascii_lowercase().contains(key))
            {
                "[redacted]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(512)
        .collect()
}

pub fn compact_count(count: u64, locale: Locale) -> String {
    if locale == Locale::English {
        for (threshold, suffix) in [(1_000_000_000, "B"), (1_000_000, "M"), (1_000, "K")] {
            if count >= threshold {
                return format!("{:.1}{suffix}", count as f64 / threshold as f64);
            }
        }
    } else {
        for (threshold, key) in [
            (100_000_000, "statistics.hundred_millions"),
            (10_000, "search.ten_thousands"),
        ] {
            if count >= threshold {
                return rust_i18n::replace_patterns(
                    text_in(key, locale),
                    &["a0"],
                    &[format!("{:.1}", count as f64 / threshold as f64)],
                );
            }
        }
    }
    count.to_string()
}

pub fn month_label(month: u32, locale: Locale) -> &'static str {
    const MONTHS: [&str; 12] = [
        "date.jan", "date.feb", "date.mar", "date.apr", "date.may", "date.jun", "date.jul",
        "date.aug", "date.sep", "date.oct", "date.nov", "date.dec",
    ];
    month
        .checked_sub(1)
        .and_then(|index| MONTHS.get(index as usize))
        .map_or("", |key| text_in(key, locale))
}

pub fn date_label(value: &str, locale: Locale) -> String {
    use chrono::Datelike;
    let Ok(date) = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") else {
        return value.to_owned();
    };
    rust_i18n::replace_patterns(
        text_in("date.month_day", locale),
        &["month", "day"],
        &[
            month_label(date.month(), locale).to_owned(),
            date.day().to_string(),
        ],
    )
}

#[macro_export]
macro_rules! tm {
    ($key:literal) => { $crate::i18n::Message::Key($key) };
    ($key:literal $(, $name:ident = $value:expr)+ $(,)?) => {
        $crate::i18n::Message::Formatted($key, vec![$((stringify!($name), $crate::i18n::Message::Literal(($value).to_string()))),+])
    };
}

#[macro_export]
macro_rules! tr {
    ($key:literal) => {
        $crate::i18n::text($key)
    };
}

#[macro_export]
macro_rules! tf {
    ($key:literal $(, $name:ident = $value:expr)* $(,)?) => {
        rust_i18n::t!($key, locale = $crate::i18n::Locale::current().code(), $($name = $value),*).into_owned()
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_service_scene_category_has_both_localized_labels() {
        for key in [
            "fm.category_activities",
            "fm.category_mood",
            "fm.category_genres",
        ] {
            for locale in [Locale::Chinese, Locale::English] {
                assert_ne!(text_in(key, locale), key);
            }
        }
    }

    #[test]
    fn locale_wire_values_and_unknown_values_are_stable() {
        assert_eq!(
            serde_json::to_string(&Locale::English).unwrap(),
            "\"en-US\""
        );
        assert_eq!(
            serde_json::from_str::<Locale>("\"future\"").unwrap(),
            Locale::Chinese
        );
        assert_eq!(
            text_in("settings.interface_language", Locale::English),
            "Interface Language"
        );
        assert_eq!(text_in("unknown.key", Locale::Chinese), "unknown.key");
    }

    #[test]
    fn catalogs_share_keys_and_parameters_and_borrow_static_text() {
        use std::collections::{BTreeMap, BTreeSet};
        let zh: BTreeMap<String, String> =
            serde_json::from_str(include_str!("../locales/zh-CN.json")).unwrap();
        let en: BTreeMap<String, String> =
            serde_json::from_str(include_str!("../locales/en-US.json")).unwrap();
        assert_eq!(zh.keys().collect::<Vec<_>>(), en.keys().collect::<Vec<_>>());
        let parameters = |value: &str| -> BTreeSet<String> {
            value
                .split("%{")
                .skip(1)
                .map(|part| part.split('}').next().unwrap().to_owned())
                .collect()
        };
        for (key, value) in &zh {
            assert_eq!(parameters(value), parameters(&en[key]), "{key}");
            for locale in Locale::ALL {
                assert!(
                    matches!(
                        crate::_rust_i18n_try_translate(locale.code(), key),
                        Some(Cow::Borrowed(_))
                    ),
                    "{key}"
                );
            }
        }
    }

    #[test]
    fn retained_messages_retranslate_without_translating_user_data() {
        let message = Message::Formatted("cloud.tracks", vec![("a0", "12".into())]);
        assert_eq!(message.render(Locale::Chinese), "共 12 首");
        assert_eq!(message.render(Locale::English), "Tracks: 12");
        let user = Message::Literal("播放 · settings.interface_language".into());
        assert_eq!(user.render(Locale::Chinese), user.render(Locale::English));
        let failure = error(&sumi_application::application::AppError::Busy)
            .context("cloud.matching_failed", "detail");
        assert!(failure.render(Locale::English).contains("busy"));
        assert!(failure.render(Locale::Chinese).contains("稍后"));
        assert!(!failure.render(Locale::English).contains("稍后"));
    }

    #[test]
    fn counts_follow_locale_units() {
        assert_eq!(compact_count(12_500, Locale::Chinese), "1.2万");
        assert_eq!(compact_count(12_500, Locale::English), "12.5K");
        assert_eq!(compact_count(1_250_000, Locale::English), "1.2M");
        assert_eq!(compact_count(9, Locale::English), "9");
    }

    #[test]
    fn dates_follow_locale_order_and_keep_unknown_values() {
        assert_eq!(date_label("2026-11-21", Locale::English), "Nov 21");
        assert_eq!(date_label("2026-11-21", Locale::Chinese), "11月21日");
        assert_eq!(date_label("unknown", Locale::English), "unknown");
        assert_eq!(month_label(0, Locale::English), "");
    }

    #[test]
    fn unknown_remote_outcome_keeps_its_distinct_category() {
        use sumi_application::application::AppError;
        let message = error(&AppError::OutcomeUnknown(
            "NCM update may have committed".into(),
        ));
        assert!(
            message
                .render(Locale::English)
                .contains("outcome is unknown")
        );
        assert!(message.render(Locale::Chinese).contains("操作结果未知"));
    }

    #[test]
    fn typed_service_errors_keep_their_category_through_anyhow() {
        use sumi_application::application::AppError;
        let failure = anyhow::Error::from(AppError::Busy).context("Refreshing library");
        let message = error(&failure);
        assert_eq!(message, Message::Key("error.busy"));
        assert!(message.render(Locale::Chinese).contains("稍后"));
        assert!(message.render(Locale::English).contains("busy"));
        let diagnostic = AppError::Upstream(format!(
            "https://example.test/audio?token=secret MUSIC_U=private {}",
            "x".repeat(4096)
        ));
        let text = error(&diagnostic).render(Locale::English);
        assert!(!text.contains("secret") && !text.contains("private"));
        assert!(text.len() < 600);
        let message = error(&AppError::Conflict("下载任务已发生变化".into()));
        assert!(
            message
                .render(Locale::English)
                .contains("The download task has changed")
        );
        assert!(
            message
                .render(Locale::Chinese)
                .contains("下载任务已发生变化")
        );
        let current = error(&AppError::Conflict("The download task has changed".into()));
        assert!(
            current
                .render(Locale::Chinese)
                .contains("下载任务已发生变化")
        );
        assert!(
            current
                .render(Locale::English)
                .contains("The download task has changed")
        );
        let detail = super::diagnostic("Could not write the lyrics file: disk full");
        assert!(
            detail
                .render(Locale::Chinese)
                .contains("歌词文件写入失败：disk full")
        );
        let saved =
            super::diagnostic("Provider failed: 下载文件为空或不完整；歌词文件写入失败：disk full");
        assert_eq!(
            saved.render(Locale::English),
            "Service request failed: The download is empty or incomplete; Could not write the lyrics file: disk full"
        );
    }

    #[test]
    fn preference_defaults_and_close_reopen_preserve_locale() {
        use crate::{json_store::JsonStore, preferences::Preferences};
        let defaults = Preferences::default();
        assert_eq!(defaults.locale, Locale::Chinese);
        let mut unknown_document = serde_json::to_value(&defaults).unwrap();
        unknown_document["locale"] = "future".into();
        let unknown: Preferences = serde_json::from_value(unknown_document).unwrap();
        assert_eq!(unknown.locale, Locale::Chinese);
        let directory = std::env::temp_dir().join(format!(
            "locale-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let path = directory.join("preferences.json");
        {
            let store = JsonStore::<Preferences>::open(path.clone(), "preferences").unwrap();
            store.save(Preferences {
                locale: Locale::English,
                ..defaults
            });
        }
        {
            let reopened = JsonStore::<Preferences>::open(path, "preferences").unwrap();
            assert_eq!(reopened.initial.locale, Locale::English);
        }
        std::fs::remove_dir_all(directory).unwrap();
    }
}

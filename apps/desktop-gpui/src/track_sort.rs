//! Presentation ordering. Keys are transient and only built on projection workers.
use icu_collator::{
    Collator, CollatorBorrowed,
    options::{CollatorOptions, Strength},
};
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, sync::LazyLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    #[default]
    Default,
    Title,
    Artist,
    Album,
    Path,
    Duration,
    Size,
    Modified,
    Created,
    Track,
}
impl Field {
    pub const ALL: [Self; 10] = [
        Self::Default,
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::Path,
        Self::Duration,
        Self::Size,
        Self::Modified,
        Self::Created,
        Self::Track,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => crate::tr!("collections.default"),
            Self::Title => crate::tr!("track_sort.sort_by_title"),
            Self::Artist => crate::tr!("track_sort.sort_by_artist"),
            Self::Album => crate::tr!("track_sort.sort_by_album"),
            Self::Path => crate::tr!("track_sort.sort_by_local_path"),
            Self::Duration => crate::tr!("track_sort.sort_by_duration"),
            Self::Size => crate::tr!("track_sort.sort_by_size"),
            Self::Modified => crate::tr!("track_sort.sort_by_modified_time"),
            Self::Created => crate::tr!("track_sort.sort_by_created_time"),
            Self::Track => crate::tr!("track_sort.sort_by_track_number"),
        }
    }
    pub fn online(self) -> bool {
        matches!(
            self,
            Self::Default | Self::Title | Self::Artist | Self::Album | Self::Duration
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sort {
    pub field: Field,
    pub descending: bool,
}
impl Sort {
    pub fn for_online(self) -> Self {
        if self.field.online() {
            self
        } else {
            Self::default()
        }
    }
}

#[derive(Clone, Default)]
pub struct Values {
    pub identity: String,
    pub path: String,
    pub duration: Option<f64>,
    pub size: Option<u64>,
    pub modified: Option<f64>,
    pub created: Option<f64>,
    pub track: Option<u32>,
}
impl From<&crate::ncm::Entry> for Values {
    fn from(t: &crate::ncm::Entry) -> Self {
        Self {
            identity: format!("{:?}", t.id),
            duration: Some(t.duration),
            ..Default::default()
        }
    }
}
impl From<&crate::model::Track> for Values {
    fn from(track: &crate::model::Track) -> Self {
        Self {
            identity: track.media_id.clone(),
            path: track.source_path.clone(),
            duration: track.duration_secs,
            size: track.size_bytes,
            modified: track.modified_at,
            created: track.created_at,
            track: track.track_number,
        }
    }
}

static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Primary);
    Collator::try_new(
        "zh-u-co-pinyin-kn"
            .parse::<icu_locale::Locale>()
            .expect("valid collation locale")
            .into(),
        options,
    )
    .expect("compiled Chinese pinyin collation data")
});
pub fn text_key(text: &str) -> Vec<u8> {
    let mut key = Vec::new();
    let Ok(()) = COLLATOR.write_sort_key_to(text, &mut key);
    key
}

pub struct Key {
    text: Vec<u8>,
    title: Option<Vec<u8>>,
    number: Option<f64>,
    integer: Option<u64>,
}
impl Key {
    pub fn new(text: &str, values: &Values, field: Field) -> Self {
        let mut fields = text.split('\0');
        let title = fields.next().unwrap_or_default();
        let artist = fields.next().unwrap_or_default();
        let album = fields.next().unwrap_or_default();
        let text = text_key(match field {
            Field::Title => title,
            Field::Artist => artist,
            Field::Album => album,
            Field::Path => &values.path,
            _ => "",
        });
        Self {
            title: (field != Field::Title).then(|| text_key(title)),
            text,
            number: match field {
                Field::Duration => values.duration,
                Field::Modified => values.modified,
                Field::Created => values.created,
                _ => None,
            }
            .filter(|n| n.is_finite()),
            integer: match field {
                Field::Size => values.size,
                Field::Track => values.track.map(u64::from),
                _ => None,
            },
        }
    }
    pub fn compare(&self, other: &Self) -> Ordering {
        self.text
            .cmp(&other.text)
            .then_with(|| match (self.number, other.number) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                (None, Some(_)) => Ordering::Less,
                (Some(_), None) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            })
            .then_with(|| self.integer.cmp(&other.integer))
            .then_with(|| match (&self.title, &other.title) {
                (Some(a), Some(b)) => a.cmp(b),
                _ => Ordering::Equal,
            })
    }
}

pub fn preference(scope: &str, online: bool, cx: &gpui_kit::App) -> Sort {
    let sort = cx
        .global::<crate::preferences::Preferences>()
        .track_sorts
        .get(scope)
        .copied()
        .unwrap_or_default();
    if online { sort.for_online() } else { sort }
}
pub fn save(scope: &str, sort: Sort, cx: &mut gpui_kit::App) {
    crate::preferences::change(cx, |prefs| {
        if sort == Sort::default() {
            prefs.track_sorts.remove(scope);
        } else {
            prefs.track_sorts.insert(scope.into(), sort);
        }
    });
}

pub fn trigger<T: 'static>(
    scope: &'static str,
    online: bool,
    apply: fn(&mut T, &mut gpui_kit::Context<T>),
    cx: &gpui_kit::Context<T>,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        base::{Popover, RadioGroup},
        *,
    };
    let view = cx.entity().downgrade();
    let current = preference(scope, online, cx);
    let title = if current == Sort::default() {
        crate::tr!("downloads.title").into()
    } else {
        crate::tf!(
            "track_sort.title",
            a0 = current.field.label(),
            a1 = if current.descending { "↓" } else { "↑" }
        )
    };
    Popover::new("track-sort-popover")
        .anchor(Anchor::TopLeft)
        .offset(px(6.))
        .trigger_with(move |_, _, cx| {
            let colors = crate::theme::colors(cx);
            gpui_kit::base::Button::new("track-sort")
                .accessibility_label(title.clone())
                .h(px(28.))
                .w_full()
                .px(px(6.))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_start()
                .cursor_pointer()
                .hover(move |s| s.bg(crate::controls::tint(colors.ink, 0.08)))
                .child(crate::typography::label(title.clone()))
                .into_any_element()
        })
        .content(move |_, window, cx| {
            let colors = crate::theme::colors(cx);
            let current = preference(scope, online, cx);
            let fields: Vec<_> = Field::ALL
                .into_iter()
                .filter(|f| !online || f.online())
                .collect();
            let mut options = RadioGroup::new("sort-fields")
                .flex()
                .flex_wrap()
                .gap(px(12.));
            for (index, field) in fields.iter().copied().enumerate() {
                let view = view.clone();
                options = options.child(
                    crate::controls::radio(
                        ("sort-field", index),
                        field.label(),
                        current.field == field,
                        8. / 9.,
                        window,
                        cx,
                    )
                    .set_position(index + 1, fields.len())
                    .on_change(move |_, _, _, cx| {
                        let mut next = preference(scope, online, cx);
                        next.field = field;
                        if field == Field::Default {
                            next.descending = false;
                        }
                        save(scope, next, cx);
                        let _ = view.update(cx, apply);
                    }),
                );
            }
            let mut directions = RadioGroup::new("sort-directions").flex().gap(px(12.));
            for (index, label) in [
                crate::tr!("track_sort.ascending"),
                crate::tr!("track_sort.descending"),
            ]
            .into_iter()
            .enumerate()
            {
                let view = view.clone();
                directions = directions.child(
                    crate::controls::radio(
                        ("sort-direction", index),
                        label,
                        current.descending == (index == 1),
                        8. / 9.,
                        window,
                        cx,
                    )
                    .set_position(index + 1, 2)
                    .disabled(current.field == Field::Default)
                    .opacity(if current.field == Field::Default {
                        0.5
                    } else {
                        1.
                    })
                    .on_change(move |_, _, _, cx| {
                        let mut next = preference(scope, online, cx);
                        next.descending = index == 1;
                        save(scope, next, cx);
                        let _ = view.update(cx, apply);
                    }),
                );
            }
            let caption = |text: &'static str, icon: &'static str| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(12.))
                    .text_color(rgb(colors.muted))
                    .child(svg().path(icon).size(px(14.)).text_color(rgb(colors.muted)))
                    .child(crate::typography::label(text))
            };
            div()
                .w(px(264.))
                .p(px(12.))
                .rounded(px(12.))
                .shadow_lg()
                .bg(rgb(colors.panel))
                .text_color(rgb(colors.ink))
                .text_size(px(14.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(caption(
                    crate::tr!("assets.sort_mode"),
                    "icons/next/sort.svg",
                ))
                .child(options)
                .child(div().h(px(1.)).bg(crate::controls::tint(colors.ink, 0.1)))
                .child(caption(
                    crate::tr!("track_sort.sort_order"),
                    "icons/next/sort.svg",
                ))
                .child(directions)
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Field, Key, Sort, Values, text_key};
    use crate::{json_store::JsonStore, preferences::Preferences};
    #[test]
    fn page_scopes_survive_store_restart_and_online_rejects_local_fields() {
        let dir = std::env::temp_dir().join(format!("lyne-sort-prefs-{}", rand::random::<u64>()));
        let path = dir.join("preferences.json");
        let store = JsonStore::<Preferences>::open(path.clone(), "test sort").unwrap();
        let mut prefs = store.initial.clone();
        prefs.track_sorts.insert(
            "playlist".into(),
            Sort {
                field: Field::Title,
                descending: true,
            },
        );
        prefs.track_sorts.insert(
            "library".into(),
            Sort {
                field: Field::Size,
                descending: false,
            },
        );
        store.save(prefs.clone());
        drop(store);
        let reopened = JsonStore::<Preferences>::open(path, "test sort").unwrap();
        assert_eq!(reopened.initial.track_sorts, prefs.track_sorts);
        assert_eq!(
            reopened.initial.track_sorts["playlist"].for_online(),
            prefs.track_sorts["playlist"]
        );
        assert_eq!(
            reopened.initial.track_sorts["library"].for_online(),
            Sort::default()
        );
        assert!(!reopened.initial.track_sorts.contains_key("cloud"));
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn title_sort_reuses_the_primary_collation_key() {
        let key = Key::new("Title\0Artist\0Album", &Values::default(), Field::Title);
        assert_eq!(key.text, text_key("Title"));
        assert!(key.title.is_none());
    }
}

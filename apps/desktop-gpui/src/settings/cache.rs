use super::*;
use crate::model::format_bytes;
use crate::theme::tokens;
use lyne_app::application::{
    AppServices,
    cache_usage::{CacheUsage, ClearCache},
};

pub(super) const CATEGORY: usize = 10;
const GIB: u64 = 1024 * 1024 * 1024;

pub(super) struct Usage {
    services: AppServices,
    request: Option<Task<()>>,
    table: Option<UsageTable>,
    error: Option<SharedString>,
    pub(super) confirm: Option<ClearCache>,
    focus: FocusHandle,
}

impl Usage {
    pub(super) fn new(services: AppServices, focus: FocusHandle) -> Self {
        Self {
            services,
            request: None,
            table: None,
            error: None,
            confirm: None,
            focus,
        }
    }
}

struct UsageTable {
    total: SharedString,
    directory: std::path::PathBuf,
    rows: [(SharedString, SharedString); 3],
    occupied: [bool; 3],
}

impl From<CacheUsage> for UsageTable {
    fn from(usage: CacheUsage) -> Self {
        let total = crate::tf!("settings.total", a0 = format_bytes(usage.total_bytes())).into();
        let songs = usage
            .song_directories
            .map(|path| path.display().to_string())
            .join("；");
        Self {
            total,
            directory: usage.resample_directory.clone(),
            occupied: [
                usage.song_bytes > 0,
                usage.lyric_bytes > 0,
                usage.resample_bytes > 0,
            ],
            rows: [
                (songs.into(), format_bytes(usage.song_bytes).into()),
                (
                    usage.lyric_directory.display().to_string().into(),
                    format_bytes(usage.lyric_bytes).into(),
                ),
                (
                    usage
                        .resample_directory
                        .join("*.bin")
                        .display()
                        .to_string()
                        .into(),
                    format_bytes(usage.resample_bytes).into(),
                ),
            ],
        }
    }
}

impl SettingsView {
    pub(super) fn refresh_cache_usage(&mut self, cx: &mut Context<Self>) {
        self.run_cache_operation(None, cx);
    }

    fn run_cache_operation(&mut self, clear: Option<ClearCache>, cx: &mut Context<Self>) {
        if self.usage.request.is_some() {
            return;
        }
        self.usage.error = None;
        let service = self.usage.services.diagnostics();
        let ticket = match clear {
            Some(category) => service.clear_cache(category),
            None => service.cache_usage(),
        };
        self.usage.request = Some(cx.spawn(async move |this, cx| {
            let result = match ticket {
                Ok(ticket) => ticket.result().await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                this.usage.request = None;
                match result {
                    Ok(usage) => this.usage.table = Some(usage.into()),
                    Err(error) => {
                        this.usage.table = None;
                        this.usage.error = Some(
                            crate::tf!("settings.cache_operation_failed", error = error).into(),
                        )
                    }
                }
                if this.open && this.category == CATEGORY {
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    fn confirm_clear(&mut self, category: ClearCache, window: &mut Window, cx: &mut Context<Self>) {
        self.usage.confirm = Some(category);
        self.usage.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn cache_confirmation(&self, cx: &Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        let selected = self.usage.confirm;
        let all = selected == Some(ClearCache::All);
        let name = match selected {
            Some(ClearCache::Songs) => crate::tr!("settings.song_files"),
            Some(ClearCache::Lyrics) => crate::tr!("settings.lyric_cache"),
            Some(ClearCache::Resamples) => crate::tr!("settings.resampling_cache"),
            _ => "",
        };
        let prompt = crate::confirmation::Confirmation::new(
            "cache-clear-confirm",
            selected.is_some(),
            if all {
                crate::tr!("settings.clear_all_file_caches").to_owned()
            } else {
                crate::tf!("settings.clear", name = name)
            },
            if all {
                crate::tr!(
                    "settings.delete_all_file_caches_listed_above_they_will_be_recreated_whe"
                )
            } else {
                crate::tr!(
                    "settings.delete_this_category_of_cached_data_this_cannot_be_undone_play"
                )
            },
            self.usage.focus.clone(),
            move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if let Some(category) = this.usage.confirm.take() {
                        this.focus.focus(window, cx);
                        if confirmed {
                            this.run_cache_operation(Some(category), cx);
                        }
                        cx.notify();
                    }
                });
            },
        )
        .layer(1, true);
        if all { prompt } else { prompt.warning() }
    }

    fn usage_card(&self, window: &mut Window, cx: &mut Context<Self>) -> SettingRow {
        let title = crate::tr!("settings.usage");
        if self.category != CATEGORY {
            return SettingRow::block(title, div());
        }
        let colors = crate::theme::colors(cx);
        let table = self.usage.table.as_ref();
        let busy = self.usage.request.is_some();
        let line = || {
            div()
                .w_full()
                .px(self.unit(16.))
                .py(self.unit(10.))
                .flex()
                .items_center()
                .gap(self.unit(12.))
        };
        let mut card = div()
            .w_full()
            .rounded(self.unit(12.))
            .overflow_hidden()
            .border_1()
            .border_color(tint(colors.border, 0.15))
            .bg(rgb(colors.panel))
            .child(
                line()
                    .child(div().flex_1().child(crate::typography::label(title)))
                    .child(crate::typography::label(if busy {
                        crate::tr!("settings.calculating").into()
                    } else {
                        table.map_or_else(
                            || crate::tr!("settings.total_741").into(),
                            |table| table.total.clone(),
                        )
                    }))
                    .child(
                        circle("cache-usage-refresh", "assets.refresh", 32., colors.muted)
                            .scaled(self.scale)
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_cache_usage(cx))),
                    ),
            );
        for (index, (category, name, asset)) in [
            (
                ClearCache::Songs,
                crate::tr!("settings.song_files"),
                "icons/next/music.svg",
            ),
            (
                ClearCache::Lyrics,
                crate::tr!("settings.lyric_cache"),
                "icons/next/captions.svg",
            ),
            (
                ClearCache::Resamples,
                crate::tr!("settings.resampling_cache"),
                "icons/next/audio-waveform.svg",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let (path, bytes) = table.map_or_else(
                || ("—".into(), "—".into()),
                |table| table.rows[index].clone(),
            );
            let id = ("cache-usage-path", index);
            let path_label = div()
                .id(id)
                .relative()
                .truncate()
                .text_size(self.unit(12.))
                .text_color(tint(colors.muted, 0.6))
                .font_family("Consolas")
                .child(path.clone());
            card = card.child(
                line()
                    .border_t_1()
                    .border_color(tint(colors.border, 0.15))
                    .child(
                        svg()
                            .path(asset)
                            .size(self.unit(16.))
                            .flex_shrink_0()
                            .text_color(rgb(colors.muted)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(crate::typography::label(name))
                            .child(crate::tooltip::hint(
                                id,
                                path_label,
                                path,
                                gpui_kit::base::Placement::Top,
                                window,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .w(self.unit(96.))
                            .flex_shrink_0()
                            .text_right()
                            .child(bytes),
                    )
                    .child(
                        circle(("cache-clear", index), "player.clear", 32., colors.muted)
                            .icon("assets.clear")
                            .scaled(self.scale)
                            .disabled(busy || table.is_none_or(|table| !table.occupied[index]))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_clear(category, window, cx)
                            })),
                    ),
            );
        }
        if let Some(error) = &self.usage.error {
            card = card.child(line().child(crate::typography::label(error.clone())));
        }
        SettingRow::block(title, card)
    }

    pub(super) fn cache(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let model = self.online.read(cx);
        let disabled = model.disabled();
        let enabled = model.value.as_ref().is_some_and(|v| v.cache_enabled);
        let bytes = model.value.as_ref().map_or(4 * GIB, |v| v.cache_max_bytes);
        let error = model.error.clone();
        if !self.cache_dragging && !model.busy() {
            let value = ((bytes as f64 / GIB as f64) as f32).clamp(1., 50.);
            if self.cache_size.read(cx).value().end() != value {
                self.cache_size
                    .update(cx, |slider, cx| slider.set_value(value, window, cx));
            }
        }
        let model = self.online.clone();
        let songs = self.section(
            "settings.song_cache",
            [
                self.row(
                    "settings.song_cache",
                    crate::tr!("settings.cache_online_tracks_locally_to_improve_loading_speed"),
                    crate::controls::toggle_scaled(
                        "song-cache",
                        crate::tr!("settings.song_cache"),
                        enabled,
                        self.scale,
                        window,
                        cx,
                    )
                    .disabled(disabled)
                    .on_change(move |v, _, _, cx| {
                        model.update(cx, |m, cx| m.change(online::Change::Cache(v), cx))
                    }),
                    cx,
                ),
                self.row(
                    "settings.size_limit",
                    crate::tf!(
                        "settings.current_gib_older_cached_tracks_are_removed_when_the_limit_is",
                        a0 = format!("{:.1}", bytes as f64 / GIB as f64)
                    ),
                    slider::SettingSlider::new(
                        &self.cache_size,
                        crate::tr!("settings.size_limit"),
                        &[1., 10., 20., 50.],
                    )
                    .gigabytes()
                    .scaled(self.scale)
                    .disabled(disabled || !enabled),
                    cx,
                ),
            ],
            cx,
        );
        let path = self
            .usage
            .table
            .as_ref()
            .map(|table| table.directory.clone());
        let directory_label: SharedString = path
            .as_deref()
            .map_or_else(|| "—".into(), |path| path.display().to_string().into());
        let default = crate::runtime::data_directory()
            .ok()
            .map(|data| data.join("cache"));
        let is_default = path == default;
        let change = self.data_settings.clone();
        let reset = change.clone();
        let controls = div()
            .flex()
            .items_center()
            .gap(self.unit(8.))
            .child(
                circle(
                    "cache-open-directory",
                    "settings.open_in_file_manager",
                    32.,
                    crate::theme::colors(cx).muted,
                )
                .icon("assets.open_folder")
                .scaled(self.scale)
                .disabled(path.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(path) = &path {
                        cx.open_with_system(path);
                    }
                }),
            )
            .child(
                circle(
                    "cache-default-directory",
                    "settings.reset",
                    32.,
                    crate::theme::colors(cx).muted,
                )
                .icon("assets.reset")
                .scaled(self.scale)
                .disabled(is_default || self.usage.request.is_some())
                .on_click(move |_, window, cx| {
                    reset.update(cx, |data, cx| data.cache_directory(true, window, cx))
                }),
            )
            .child(
                crate::controls::ActionButton::labeled(
                    "cache-change-directory",
                    crate::tr!("settings.change"),
                    "",
                    32.,
                )
                .scaled(self.scale)
                .on_click(move |_, window, cx| {
                    change.update(cx, |data, cx| data.cache_directory(false, window, cx))
                }),
            );
        let mut management = vec![
            self.row_with_detail(
                "settings.cache_directory",
                directory_label.clone(),
                div()
                    .truncate()
                    .font_family("Consolas")
                    .child(directory_label),
                controls,
                cx,
            ),
            self.usage_card(window, cx),
            self.row(
                "settings.clear_file_caches",
                crate::tr!("settings.clear_all_caches_this_cannot_be_undone"),
                crate::controls::ActionButton::labeled(
                    "cache-clear-all",
                    crate::tr!("settings.clear_all"),
                    "",
                    32.,
                )
                .tonal(tokens::ERROR)
                .scaled(self.scale)
                .disabled(
                    self.usage.request.is_some()
                        || self
                            .usage
                            .table
                            .as_ref()
                            .is_none_or(|table| !table.occupied.contains(&true)),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.confirm_clear(ClearCache::All, window, cx)
                })),
                cx,
            ),
        ];
        if error.is_some() {
            let model = self.online.clone();
            management.push(
                self.row(
                    "settings.settings_could_not_be_updated",
                    crate::tr!("settings.your_last_confirmed_settings_have_been_kept_try_again"),
                    crate::controls::ActionButton::labeled(
                        "cache-retry",
                        crate::tr!("cloud.retry"),
                        "",
                        32.,
                    )
                    .scaled(self.scale)
                    .on_click(move |_, _, cx| model.update(cx, |m, cx| m.refresh(cx))),
                    cx,
                ),
            );
        }
        vec![
            songs,
            self.section("settings.cache_management", management, cx),
        ]
    }
}

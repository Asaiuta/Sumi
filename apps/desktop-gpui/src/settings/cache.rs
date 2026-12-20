use super::*;
use crate::assets::Icon;
use crate::controls::ActionButton;
use crate::formatting::format_bytes;
use crate::theme::tokens;
use sumi_application::application::{
    AppServices,
    cache::{CacheUsage, ClearCache, MOTION_COVER_LIMITS_MIB},
};

const GIB: u64 = 1024 * 1024 * 1024;

pub(super) struct Usage {
    services: AppServices,
    request: Option<Task<()>>,
    snapshot: Option<CacheUsage>,
    error: Option<crate::i18n::Message>,
    confirm: Option<ClearCache>,
    focus: FocusHandle,
    restore: crate::modal::FocusRestore,
}

impl Usage {
    pub(super) fn new(services: AppServices, cx: &mut Context<Self>) -> Self {
        Self {
            services,
            request: None,
            snapshot: None,
            error: None,
            confirm: None,
            focus: cx.focus_handle(),
            restore: crate::modal::FocusRestore::default(),
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        // A confirmation reserves the idle operation slot for the user's decision.
        if !self.confirming() {
            self.run(None, cx);
        }
    }

    fn run(&mut self, clear: Option<ClearCache>, cx: &mut Context<Self>) {
        if self.request.is_some() {
            return;
        }
        let service = self.services.cache();
        let invalidate_lyrics = matches!(
            clear,
            Some(ClearCache::Lyrics | ClearCache::Ttml | ClearCache::Matches | ClearCache::All)
        );
        let invalidate_remote_covers =
            matches!(clear, Some(ClearCache::RemoteCovers | ClearCache::All));
        let ticket = match clear {
            Some(category) => service.clear(category),
            None => service.usage(),
        };
        self.receive_with_refresh(ticket, invalidate_lyrics, invalidate_remote_covers, cx);
    }

    fn receive(
        &mut self,
        ticket: Result<
            sumi_application::application::jobs::Ticket<CacheUsage>,
            sumi_application::application::AppError,
        >,
        cx: &mut Context<Self>,
    ) {
        self.receive_with_refresh(ticket, false, false, cx);
    }

    fn receive_with_refresh(
        &mut self,
        ticket: Result<
            sumi_application::application::jobs::Ticket<CacheUsage>,
            sumi_application::application::AppError,
        >,
        invalidate_lyrics: bool,
        invalidate_remote_covers: bool,
        cx: &mut Context<Self>,
    ) {
        self.error = None;
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = match ticket {
                Ok(ticket) => ticket.result().await,
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                match result {
                    Ok(usage) => {
                        this.snapshot = Some(usage);
                        if (invalidate_lyrics || invalidate_remote_covers)
                            && let Some(controller) = cx.try_global::<crate::actions::Controller>()
                        {
                            if invalidate_lyrics {
                                controller.client.refresh_lyrics();
                            }
                            if invalidate_remote_covers {
                                controller.client.covers.invalidate_remote();
                            }
                        }
                    }
                    Err(error) => {
                        this.snapshot = None;
                        this.error = Some(
                            crate::i18n::error(&error)
                                .context("settings.cache_operation_failed", "error"),
                        );
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn confirming(&self) -> bool {
        self.confirm.is_some()
    }

    pub(super) fn cache_directory(&self) -> Option<&std::path::Path> {
        self.snapshot
            .as_ref()
            .map(|usage| usage.cache_directory.as_path())
    }

    pub(super) fn clear_disabled(&self, category: ClearCache) -> bool {
        self.request.is_some()
            || self.confirming()
            || self.snapshot.as_ref().is_none_or(|usage| {
                (match category {
                    ClearCache::Songs => usage.song_bytes,
                    ClearCache::Lyrics => usage.lyric_bytes,
                    ClearCache::Ttml => usage.ttml_bytes,
                    ClearCache::Matches => usage.matched_lyric_bytes,
                    ClearCache::RemoteCovers => usage.remote_cover_bytes,
                    ClearCache::MotionCovers => usage.motion_cover_bytes,
                    ClearCache::All => usage.total_bytes(),
                }) == 0
            })
    }

    pub(super) fn confirm(
        &mut self,
        category: ClearCache,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.clear_disabled(category) {
            return;
        }
        self.restore.capture(window, cx);
        self.confirm = Some(category);
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.take().is_some() {
            self.restore.restore_if_owned_by(&self.focus, window, cx);
            cx.notify();
        }
        // Closing the presentation does not cancel an accepted cache mutation.
    }

    fn card(&self, scale: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let title = crate::i18n::text(settings::USAGE.key);
        let unit = |value| px(value * scale);
        let colors = crate::theme::colors(cx);
        let table = self.snapshot.as_ref();
        let busy = self.request.is_some();
        let line = || {
            div()
                .w_full()
                .px(unit(16.))
                .py(unit(10.))
                .flex()
                .items_center()
                .gap(unit(12.))
        };
        let mut card = setting_card(scale, cx).w_full().overflow_hidden().child(
            line()
                .child(div().flex_1().child(crate::typography::label(title)))
                .child(crate::typography::label(if busy {
                    crate::tr!("settings.calculating").into()
                } else {
                    table.map_or_else(
                        || crate::tr!("settings.total_741").into(),
                        |usage| -> SharedString {
                            crate::tf!("settings.total", a0 = format_bytes(usage.total_bytes()))
                                .into()
                        },
                    )
                }))
                .child(
                    circle(
                        "cache-usage-refresh",
                        "assets.refresh",
                        Icon::Refresh,
                        32.,
                        colors.muted,
                    )
                    .scaled(scale)
                    .disabled(busy || self.confirming())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                ),
        );
        for (index, (category, name, icon)) in [
            (
                ClearCache::Songs,
                crate::tr!("settings.song_files"),
                Icon::Music,
            ),
            (
                ClearCache::Lyrics,
                crate::tr!("settings.lyric_cache"),
                Icon::Captions,
            ),
            (
                ClearCache::RemoteCovers,
                crate::tr!("settings.remote_cover_cache"),
                Icon::Disc,
            ),
            (
                ClearCache::MotionCovers,
                crate::tr!("settings.motion_cover_cache"),
                Icon::Music,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let (path, bytes) = table.map_or_else(
                || ("—".into(), "—".into()),
                |usage| {
                    let (path, bytes) = match category {
                        ClearCache::Songs => (
                            usage
                                .song_directories
                                .iter()
                                .map(|path| path.display().to_string())
                                .collect::<Vec<_>>()
                                .join("；"),
                            usage.song_bytes,
                        ),
                        ClearCache::Lyrics => (
                            usage.lyric_directory.display().to_string(),
                            usage.lyric_bytes,
                        ),
                        ClearCache::RemoteCovers => (
                            usage.remote_cover_directory.display().to_string(),
                            usage.remote_cover_bytes,
                        ),
                        ClearCache::MotionCovers => (
                            usage.motion_cover_directory.display().to_string(),
                            usage.motion_cover_bytes,
                        ),
                        ClearCache::Ttml | ClearCache::Matches | ClearCache::All => {
                            unreachable!("the usage card lists individual top-level categories")
                        }
                    };
                    (
                        SharedString::from(path),
                        SharedString::from(format_bytes(bytes)),
                    )
                },
            );
            let id = ("cache-usage-path", index);
            let path_label = div()
                .id(id)
                .relative()
                .truncate()
                .text_size(unit(12.))
                .text_color(tint(colors.muted, 0.6))
                .font_family("Consolas")
                .child(path.clone());
            card = card.child(
                line()
                    .border_t_1()
                    .border_color(tint(colors.border, 0.15))
                    .child(
                        svg()
                            .path(icon.path())
                            .size(unit(16.))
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
                    .child(div().w(unit(96.)).flex_shrink_0().text_right().child(bytes))
                    .child(
                        circle(
                            ("cache-clear", index),
                            "player.clear",
                            Icon::Trash,
                            32.,
                            colors.muted,
                        )
                        .scaled(scale)
                        .disabled(self.clear_disabled(category))
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.confirm(category, window, cx),
                        )),
                    ),
            );
        }
        if let Some(error) = &self.error {
            card = card.child(
                line().child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .child(crate::typography::label(error.to_string())),
                ),
            );
        }
        card
    }
}

impl Render for Usage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        let selected = self.confirm;
        let all = selected == Some(ClearCache::All);
        let name = match selected {
            Some(ClearCache::Songs) => crate::tr!("settings.song_files"),
            Some(ClearCache::Lyrics) => crate::tr!("settings.lyric_cache"),
            Some(ClearCache::Ttml) => crate::tr!("settings.ttml_cache"),
            Some(ClearCache::Matches) => crate::tr!("settings.lyric_match_cache"),
            Some(ClearCache::RemoteCovers) => crate::tr!("settings.remote_cover_cache"),
            Some(ClearCache::MotionCovers) => crate::tr!("settings.motion_cover_cache"),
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
            self.focus.clone(),
            move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    let category = this.confirm;
                    this.dismiss(window, cx);
                    if confirmed && let Some(category) = category {
                        this.run(Some(category), cx);
                    }
                });
            },
        )
        .layer(1, true);
        if all { prompt } else { prompt.warning() }
    }
}

#[derive(IntoElement)]
struct UsageCard {
    usage: Entity<Usage>,
    scale: f32,
}

impl RenderOnce for UsageCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.usage
            .update(cx, |usage, cx| usage.card(self.scale, window, cx))
    }
}

impl SettingsView {
    pub(super) fn cache(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let model = self.online.read(cx);
        let disabled = model.disabled();
        let enabled = model.value().is_some_and(|v| v.cache_enabled);
        let bytes = model.value().map_or(4 * GIB, |v| v.cache_max_bytes);
        let limit = model
            .value()
            .map(|settings| settings.motion_cover_cache_mib);
        if !self.cache_dragging && !model.busy() {
            let value = ((bytes as f64 / GIB as f64) as f32).clamp(1., 50.);
            slider::sync(&self.cache_size, value, window, cx);
        }
        let model = self.online.clone();
        let songs = self.section(
            "settings.song_cache",
            [
                self.row(
                    settings::SONG_CACHE,
                    |window, cx| {
                        crate::controls::toggle_scaled(
                            "song-cache",
                            crate::i18n::text(settings::SONG_CACHE.key),
                            enabled,
                            self.scale,
                            window,
                            cx,
                        )
                        .disabled(disabled)
                        .on_change(move |v, _, _, cx| {
                            model.update(cx, |m, cx| m.change(online::Change::Cache(v), cx))
                        })
                    },
                    cx,
                    window,
                ),
                unavailable::row("settings.option_cache_streaming"),
                self.row(
                    settings::SIZE_LIMIT,
                    |_window, _cx| {
                        slider::SettingSlider::new(
                            &self.cache_size,
                            crate::i18n::text(settings::SIZE_LIMIT.key),
                            &[1., 10., 20., 50.],
                        )
                        .gigabytes()
                        .scaled(self.scale)
                        .disabled(disabled || !enabled)
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        );
        let path = self
            .usage
            .read(cx)
            .cache_directory()
            .map(std::path::Path::to_owned);
        let default = crate::runtime::data_directory()
            .ok()
            .map(|data| data.join("cache"));
        let is_default = path == default;
        let change = self.data_settings.clone();
        let reset = change.clone();
        let scale = self.scale;
        let clear_disabled = self.usage.read(cx).clear_disabled(ClearCache::All);
        let directory = self.row_with_detail(
            settings::CACHE_DIRECTORY,
            move |description| div().truncate().font_family("Consolas").child(description),
            move |_window, cx| {
                let open_path = path.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(8. * scale))
                    .child(
                        circle(
                            "cache-open-directory",
                            "settings.open_in_file_manager",
                            Icon::FolderOpen,
                            32.,
                            crate::theme::colors(cx).muted,
                        )
                        .scaled(scale)
                        .disabled(open_path.is_none())
                        .on_click(move |_, _, cx| {
                            if let Some(path) = &open_path {
                                cx.open_with_system(path);
                            }
                        }),
                    )
                    .child(
                        circle(
                            "cache-default-directory",
                            "settings.reset",
                            Icon::RotateCcw,
                            32.,
                            crate::theme::colors(cx).muted,
                        )
                        .scaled(scale)
                        .disabled(is_default || clear_disabled)
                        .on_click(move |_, window, cx| {
                            reset.update(cx, |data, cx| data.cache_directory(true, window, cx))
                        }),
                    )
                    .child(
                        crate::controls::ActionButton::labeled(
                            "cache-change-directory",
                            crate::tr!("settings.change"),
                            32.,
                        )
                        .scaled(scale)
                        .on_click(move |_, window, cx| {
                            change.update(cx, |data, cx| data.cache_directory(false, window, cx))
                        }),
                    )
            },
            cx,
            window,
        );
        let usage = self.usage.clone();
        let clear_all = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            usage.update(cx, |usage, cx| usage.confirm(ClearCache::All, window, cx));
        };
        let usage = self.usage.clone();
        let busy = usage.read(cx).request.is_some() || usage.read(cx).confirming();
        let motion_limit = self.row(
            settings::MOTION_LIMIT,
            move |_, _| {
                crate::select_field::SelectField::new(
                    "motion-cover-cache-limit",
                    crate::i18n::text(settings::MOTION_LIMIT.key),
                    &["100 MiB", "300 MiB", "500 MiB", "1 GiB"],
                    MOTION_COVER_LIMITS_MIB
                        .iter()
                        .position(|mib| Some(*mib) == limit)
                        .unwrap_or(1),
                )
                .scaled(scale)
                .disabled(disabled || busy)
                .on_change(move |index, _, cx| {
                    usage.update(cx, |usage, cx| {
                        let mib = MOTION_COVER_LIMITS_MIB[index];
                        if usage.request.is_none() && !usage.confirming() && Some(mib) != limit {
                            usage.receive(usage.services.cache().set_motion_cover_limit(mib), cx);
                        }
                    })
                })
            },
            cx,
            window,
        );
        let clear_motion = self.usage.clone();
        let clear_motion_disabled = clear_motion
            .read(cx)
            .clear_disabled(ClearCache::MotionCovers);
        let covers = self.covers.clone();
        let clear_artists = self.row(
            settings::CLEAR_ARTIST,
            move |_, _| {
                ActionButton::labeled("cache-clear-artist-images", crate::tr!("assets.clear"), 32.)
                    .scaled(scale)
                    .on_click(move |_, _, _| covers.invalidate_artists())
            },
            cx,
            window,
        );
        let player = self.player.clone();
        let clear_background = self.row(
            settings::CLEAR_BACKGROUND,
            move |_, _| {
                ActionButton::labeled(
                    "cache-clear-background-images",
                    crate::tr!("assets.clear"),
                    32.,
                )
                .scaled(scale)
                .disabled(player.is_none())
                .on_click(move |_, _, cx| {
                    if let Some(player) = &player {
                        let _ = player.update(cx, |player, cx| {
                            player.clear_background_cache(cx);
                        });
                    }
                })
            },
            cx,
            window,
        );
        let clear_ttml = self.usage.clone();
        let clear_ttml_disabled = clear_ttml.read(cx).clear_disabled(ClearCache::Ttml);
        let ttml_row = self.row(
            settings::CLEAR_TTML,
            move |_, _| {
                ActionButton::labeled("cache-clear-ttml", crate::tr!("assets.clear"), 32.)
                    .scaled(scale)
                    .disabled(clear_ttml_disabled)
                    .on_click(move |_, window, cx| {
                        clear_ttml.update(cx, |usage, cx| {
                            usage.confirm(ClearCache::Ttml, window, cx);
                        })
                    })
            },
            cx,
            window,
        );
        let clear_matches = self.usage.clone();
        let clear_matches_disabled = clear_matches.read(cx).clear_disabled(ClearCache::Matches);
        let match_row = self.row(
            settings::CLEAR_MATCH,
            move |_, _| {
                ActionButton::labeled("cache-clear-match", crate::tr!("assets.clear"), 32.)
                    .scaled(scale)
                    .disabled(clear_matches_disabled)
                    .on_click(move |_, window, cx| {
                        clear_matches.update(cx, |usage, cx| {
                            usage.confirm(ClearCache::Matches, window, cx);
                        })
                    })
            },
            cx,
            window,
        );
        let mut management = vec![
            motion_limit,
            directory,
            self.block(settings::USAGE, || {
                div().w_full().child(UsageCard {
                    usage: self.usage.clone(),
                    scale,
                })
            }),
            self.row(
                settings::CLEAR_MOTION,
                move |_, _| {
                    ActionButton::labeled(
                        "clear-motion-cover-cache",
                        crate::tr!("assets.clear"),
                        32.,
                    )
                    .scaled(scale)
                    .disabled(clear_motion_disabled)
                    .on_click(move |_, window, cx| {
                        clear_motion.update(cx, |usage, cx| {
                            usage.confirm(ClearCache::MotionCovers, window, cx);
                        })
                    })
                },
                cx,
                window,
            ),
            clear_artists,
            clear_background,
            self.row(
                settings::CLEAR_FILE_CACHES,
                move |_window, _cx| {
                    crate::controls::ActionButton::labeled(
                        "cache-clear-all",
                        crate::tr!("settings.clear_all"),
                        32.,
                    )
                    .tonal(tokens::ERROR)
                    .scaled(scale)
                    .disabled(clear_disabled)
                    .on_click(clear_all)
                },
                cx,
                window,
            ),
        ];
        if settings::SETTINGS_COULD_NOT_BE_UPDATED.is_available(self, cx) {
            let model = self.online.clone();
            management.push(self.row(
                settings::SETTINGS_COULD_NOT_BE_UPDATED,
                |_window, _cx| {
                    crate::controls::ActionButton::labeled(
                        "cache-retry",
                        crate::tr!("cloud.retry"),
                        32.,
                    )
                    .scaled(self.scale)
                    .on_click(move |_, _, cx| model.update(cx, |m, cx| m.retry(cx)))
                },
                cx,
                window,
            ));
        }
        vec![
            songs,
            self.section("settings.cache_management", management, cx),
            self.section("settings.lyric_cache_management", [ttml_row, match_row], cx),
        ]
    }
}

describe_settings! {
    MOTION_LIMIT = Setting::text(Category::LocalCache, "settings.option_motion_cover_size_limit", "settings.motion_cover_cache_limit_help");
    CLEAR_MOTION = Setting::text(Category::LocalCache, "settings.option_clear_motion_cover", "settings.motion_cover_cache_help");
    CLEAR_TTML = Setting::text(
        Category::LocalCache,
        "settings.option_clear_ttml",
        "settings.ttml_cache_help",
    );
    CLEAR_MATCH = Setting::text(
        Category::LocalCache,
        "settings.option_clear_match",
        "settings.lyric_match_cache_help",
    );
    CLEAR_ARTIST = Setting::text(
        Category::LocalCache,
        "settings.option_clear_artist",
        "settings.artist_image_cache_help",
    );
    CLEAR_BACKGROUND = Setting::text(
        Category::LocalCache,
        "settings.option_clear_background",
        "settings.background_image_cache_help",
    );
    SONG_CACHE = Setting::text(
        Category::LocalCache,
        "settings.song_cache",
        "settings.cache_online_tracks_locally_to_improve_loading_speed",
    );
    SIZE_LIMIT = Setting::dynamic(
        Category::LocalCache,
        "settings.size_limit",
        cache_limit,
    );
    CACHE_DIRECTORY = Setting::dynamic(
        Category::LocalCache,
        "settings.cache_directory",
        cache_directory,
    );
    USAGE = Setting::text(
        Category::LocalCache,
        "settings.usage",
        "settings.usage",
    );
    CLEAR_FILE_CACHES = Setting::text(
        Category::LocalCache,
        "settings.clear_file_caches",
        "settings.clear_all_caches_this_cannot_be_undone",
    );
    SETTINGS_COULD_NOT_BE_UPDATED = Setting::text(
        Category::LocalCache,
        "settings.settings_could_not_be_updated",
        "settings.your_last_confirmed_settings_have_been_kept_try_again",
    ).when(online_failed);
}

fn online_failed(view: &SettingsView, cx: &App) -> bool {
    view.online.read(cx).error().is_some()
}
fn cache_directory(view: &SettingsView, cx: &App) -> SharedString {
    view.usage
        .read(cx)
        .cache_directory()
        .map_or_else(|| "—".into(), |path| path.display().to_string().into())
}
fn cache_limit(view: &SettingsView, cx: &App) -> SharedString {
    let bytes = view
        .online
        .read(cx)
        .value()
        .map_or(4 * GIB, |v| v.cache_max_bytes);
    crate::tf!(
        "settings.current_gib_older_cached_tracks_are_removed_when_the_limit_is",
        a0 = format!("{:.1}", bytes as f64 / GIB as f64)
    )
    .into()
}

#[cfg(all(windows, feature = "native-probe"))]
pub(in crate::settings) mod probe;

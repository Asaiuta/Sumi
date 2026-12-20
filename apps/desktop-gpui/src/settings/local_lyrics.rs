use super::*;
use crate::assets::Icon;
use crate::{
    controls::ActionButton,
    modal::{FocusRestore, Presentation},
    service_adapter::Client,
};
use std::sync::Arc;

pub(super) struct RepositoryDialog {
    client: Arc<Client>,
    open: bool,
    focus: FocusHandle,
    restore: FocusRestore,
    scroll: ScrollHandle,
    picker: Option<Task<()>>,
    _preferences: Subscription,
    _lyrics: Task<()>,
}
impl RepositoryDialog {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client.updates.subscribe(crate::updates::LYRICS);
        let lyrics = crate::updates::observe(updates, cx, |this, cx| {
            if this.open {
                cx.notify();
            }
        });
        Self {
            _lyrics: lyrics,
            client,
            open: false,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            scroll: ScrollHandle::new(),
            picker: None,
            _preferences: preferences::observe(preferences::Scope::LyricLibrary, cx, |this, cx| {
                if this.open {
                    cx.notify();
                }
            }),
        }
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore.capture(window, cx);
        self.focus.focus(window, cx);
        self.open = true;
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.picker = None;
        self.restore.restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }
    fn choose(&mut self, cx: &mut Context<Self>) {
        if self.picker.is_some() {
            return;
        }
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(crate::tr!("settings.lyric_repository_choose").into()),
        });
        self.picker = Some(cx.spawn(async move |this, cx| {
            let result = picker.await;
            let _ = this.update(cx, |this, cx| {
                this.picker = None;
                match result {
                    Ok(Ok(Some(paths))) => {
                        let selected: Vec<_> = paths
                            .into_iter()
                            .map(|path| path.to_string_lossy().into_owned())
                            .collect();
                        if !selected.is_empty() {
                            let mut library = cx.global::<Preferences>().local_lyrics.clone();
                            let addition = library.add_directories(selected);
                            if addition.added > 0 {
                                preferences::change(cx, |p| p.local_lyrics = library);
                            }
                            let rejected_all = addition.added == 0
                                && (addition.invalid > 0 || addition.over_capacity > 0);
                            crate::feedback::show(
                                crate::tf!(
                                    "settings.lyric_repository_added",
                                    added = addition.added,
                                    duplicates = addition.duplicates,
                                    invalid = addition.invalid,
                                    over_capacity = addition.over_capacity
                                ),
                                rejected_all,
                                cx,
                            );
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                    Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                }
                cx.notify();
            });
        }));
    }
}
impl Render for RepositoryDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Presentation::sample("lyric-repository-dialog", self.open, window, cx);
        if !p.visible {
            return div().absolute();
        }
        let colors = crate::theme::colors(cx);
        let directories = &cx.global::<Preferences>().local_lyrics.directories;
        let full =
            directories.len() >= sumi_application::application::assets::MAX_LOCAL_LYRIC_DIRECTORIES;
        let empty = directories.is_empty();
        let mut list = div()
            .id("lyric-repository-list")
            .min_h_0()
            .max_h(p.unit(280.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(p.unit(8.));
        if empty {
            list = list.child(
                div()
                    .py(p.unit(24.))
                    .text_center()
                    .text_color(tint(colors.muted, 0.5))
                    .child(crate::typography::label(crate::tr!(
                        "settings.lyric_repository_empty"
                    ))),
            );
        }
        for (index, path) in directories.iter().enumerate() {
            let name = path
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(path);
            list = list.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(p.unit(12.))
                    .rounded(p.unit(8.))
                    .bg(tint(colors.ink, 0.04))
                    .px(p.unit(12.))
                    .py(p.unit(8.))
                    .child(icon(Icon::Folder, 16. * p.scale, colors.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(p.unit(14.))
                                    .child(crate::typography::label(name.to_owned())),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(p.unit(12.))
                                    .line_height(p.unit(16.))
                                    .text_color(tint(colors.muted, 0.6))
                                    .child(crate::typography::label(path.clone())),
                            ),
                    )
                    .child(
                        ActionButton::new(
                            ("remove-lyric-repository", index),
                            "settings.lyric_repository_remove",
                            Icon::Trash,
                            32.,
                            colors.ink,
                        )
                        .glyph(16.)
                        .fill(0.)
                        .scaled(p.scale)
                        .w(p.unit(36.))
                        .on_click(move |_, _, cx| {
                            preferences::change(cx, |p| {
                                if index < p.local_lyrics.directories.len() {
                                    p.local_lyrics.directories.remove(index);
                                }
                            })
                        }),
                    ),
            );
        }
        let error = self.client.state.snapshot().lyrics.error.clone();
        let view = cx.entity().downgrade();
        div().absolute().child(
            p.dialog(cx)
                .layer(1, self.open)
                .focus_handle(self.focus.clone())
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .popup(
                    p.frame_with_description(
                        crate::tr!("settings.lyric_repository"),
                        Some(crate::tr!("settings.lyric_repository_description").into()),
                        480.,
                        false,
                        window,
                        cx,
                    )
                    .child(
                        div()
                            .px(p.unit(20.))
                            .min_h_0()
                            .child(list)
                            .when_some(error, |view, error| {
                                view.child(
                                    div()
                                        .mt(p.unit(8.))
                                        .text_size(p.unit(12.))
                                        .text_color(rgb(crate::theme::tokens::ERROR))
                                        .child(error),
                                )
                            })
                            .child(
                                ActionButton::labeled(
                                    "choose-lyric-repository",
                                    crate::tr!("settings.lyric_repository_choose"),
                                    36.,
                                )
                                .icon(Icon::FolderPlus)
                                .fill(0.12)
                                .hover_fill(0.18)
                                .scaled(p.scale)
                                .w_full()
                                .mt(p.unit(12.))
                                .disabled(full || self.picker.is_some())
                                .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                            ),
                    )
                    .child(
                        p.footer()
                            .items_center()
                            .when(!empty, |footer| {
                                footer.child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(p.unit(12.))
                                        .line_height(p.unit(16.))
                                        .text_color(rgb(colors.muted))
                                        .child(crate::typography::label(crate::tr!(
                                            "settings.lyric_repository_refresh_hint"
                                        ))),
                                )
                            })
                            .child(
                                ActionButton::labeled(
                                    "refresh-lyric-repository",
                                    crate::tr!("settings.lyric_repository_refresh"),
                                    32.,
                                )
                                .icon(Icon::Refresh)
                                .scaled(p.scale)
                                .disabled(empty)
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.client.refresh_lyrics();
                                        crate::feedback::show(
                                            crate::tm!("settings.lyric_repository_refreshed"),
                                            false,
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    ),
                ),
        )
    }
}

impl SettingsView {
    pub(super) fn lyric_repository(&self, window: &mut Window, cx: &mut App) -> Section {
        let dialog = self.lyric_repository.clone();
        self.section(
            "settings.lyric_repository",
            [
                self.toggle(
                    "online-amll-lyrics",
                    settings::AMLL_ENABLED,
                    |p| p.lyric_resolution.amll_enabled,
                    |p, enabled| p.lyric_resolution.amll_enabled = enabled,
                    window,
                    cx,
                ),
                self.row(
                    settings::AMLL_SERVER,
                    |_window, _cx| {
                        ActionButton::labeled(
                            "configure-amll-server",
                            crate::tr!("settings.configure"),
                            32.,
                        )
                        .icon(Icon::Settings2)
                        .scaled(self.scale)
                        .on_click({
                            let dialog = self.lyric_resolution.clone();
                            move |_, window, cx| {
                                dialog.update(cx, |dialog, cx| {
                                    dialog.open(lyric_resolution::Page::AmllServer, window, cx)
                                });
                            }
                        })
                    },
                    cx,
                    window,
                ),
                self.toggle(
                    "local-lyric-library",
                    settings::LYRIC_REPOSITORY_ENABLED,
                    |p| p.local_lyrics.enabled,
                    |p, enabled| p.local_lyrics.enabled = enabled,
                    window,
                    cx,
                ),
                self.row(
                    settings::LYRIC_REPOSITORY_DIRECTORIES,
                    |_window, cx| {
                        ActionButton::labeled(
                            "configure-lyric-repository",
                            crate::tr!("settings.configure"),
                            32.,
                        )
                        .solid(
                            crate::theme::colors(cx).accent,
                            crate::theme::colors(cx).accent,
                        )
                        .fill(0.1)
                        .hover_fill(0.16)
                        .scaled(self.scale)
                        .on_click(move |_, window, cx| {
                            dialog.update(cx, |dialog, cx| dialog.open(window, cx))
                        })
                    },
                    cx,
                    window,
                ),
            ],
            cx,
        )
    }
}

describe_settings! {
    AMLL_ENABLED = Setting::text(
        Category::Lyrics,
        "settings.option_enable_online_ttmllyric",
        "settings.amll_enabled_help",
    )
    .with_status(Status::Beta);
    AMLL_SERVER = Setting::text(
        Category::Lyrics,
        "settings.option_amll_db_server",
        "settings.amll_server_description",
    );
    LYRIC_REPOSITORY_ENABLED = Setting::text(
        Category::Lyrics,
        "settings.lyric_repository_enabled",
        "settings.lyric_repository_priority",
    );
    LYRIC_REPOSITORY_DIRECTORIES = Setting::text(
        Category::Lyrics,
        "settings.lyric_repository_directories",
        "settings.lyric_repository_description",
    );
}

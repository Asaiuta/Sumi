use super::*;
use crate::{
    controls::{ActionButton, standard, tint},
    typography::label,
};
use gpui_kit::{
    base::{Button, motion},
    prelude::FluentBuilder,
};

pub struct OpenSettings;
pub struct MediaSourcesView {
    model: Entity<Sources>,
    active: bool,
    tab: usize,
    source: Option<String>,
    source_revision: u64,
    path: String,
    entries: Vec<Entry>,
    error: Option<crate::i18n::Message>,
    lane: crate::latest_request::LatestRequest<String>,
    task: Option<Task<()>>,
    adding: Option<Task<()>>,
    notice: Option<String>,
    browsed: bool,
    scroll: UniformListScrollHandle,
    _model: Subscription,
}
impl EventEmitter<OpenSettings> for MediaSourcesView {}
impl MediaSourcesView {
    pub fn new(model: Entity<Sources>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&model, |this, _, cx| {
            this.sync(cx);
            cx.notify();
        });
        Self {
            model,
            active: false,
            tab: 0,
            source: None,
            source_revision: 0,
            path: "/".into(),
            entries: Vec::new(),
            error: None,
            lane: Default::default(),
            task: None,
            adding: None,
            notice: None,
            browsed: false,
            scroll: UniformListScrollHandle::new(),
            _model: subscription,
        }
    }
    pub fn activate(&mut self, active: bool, cx: &mut Context<Self>) {
        self.active = active;
        if active {
            self.model.update(cx, |model, cx| model.refresh(cx));
            self.sync(cx);
            if self.source.is_some() && self.entries.is_empty() && self.task.is_none() {
                self.load(self.path.clone(), cx);
            }
        }
    }
    fn sync(&mut self, cx: &mut Context<Self>) {
        let source = self.model.read(cx).current().map(|s| s.source_key.clone());
        let revision = self.model.read(cx).revision;
        if source != self.source || revision != self.source_revision {
            self.source_revision = revision;
            self.source = source;
            self.lane.invalidate();
            self.entries.clear();
            self.path = "/".into();
            self.error = None;
            self.browsed = false;
            self.notice = None;
            if self.active && self.source.is_some() {
                self.load("/".into(), cx);
            }
        }
    }
    fn load(&mut self, path: String, cx: &mut Context<Self>) {
        self.path = path.clone();
        self.browsed = false;
        self.notice = None;
        self.error = None;
        self.entries.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.lane.replace(path);
        self.pump(cx);
        cx.notify();
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, path)) = self.lane.start() else {
            return;
        };
        let source = self.source.clone().unwrap_or_default();
        let app = self.model.read(cx).client.services.clone();
        let work = cx.background_executor().spawn(async move {
            browse(&app, &source, &path)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if this.lane.finish(generation) {
                    match result {
                        Ok(entries) => {
                            this.entries = entries;
                            this.browsed = true;
                        }
                        Err(error) => {
                            log::error!("Media source browsing failed: {error}");
                            this.error = Some(crate::tm!("media_sources.connection_failed_check_the_media_source_or_try_again_later"));
                        }
                    }
                    cx.notify();
                }
                this.pump(cx);
            });
        }));
    }
    fn open(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(index).cloned() else {
            return;
        };
        if entry.is_dir {
            self.load(entry.href, cx);
        } else {
            self.model
                .read(cx)
                .client
                .send(crate::client::Command::Load {
                    path: entry.url,
                    source_key: self.source.clone(),
                });
        }
    }
    fn add_folder(&mut self, cx: &mut Context<Self>) {
        if !self.browsed || self.adding.is_some() || self.model.read(cx).busy() {
            return;
        }
        let Some(source_key) = self.source.clone() else {
            return;
        };
        let path = self.path.clone();
        let requested_path = path.clone();
        let generation = self.source_revision;
        let app = self.model.read(cx).client.services.clone();
        let work = cx.background_executor().spawn(async move {
            app.analysis()
                .scan_library(lyne_app::application::analysis::LibraryScanRequest {
                    path,
                    source_key: Some(source_key),
                    display_name: None,
                    mode: Default::default(),
                })?
                .result()
                .await
        });
        self.adding = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.adding = None;
                if this.source_revision == generation && this.path == requested_path {
                    this.notice = Some(match result {
                        Ok(_) => {
                            crate::tr!("media_sources.scan_queued_view_progress_in_music_folders")
                                .into()
                        }
                        Err(error) => {
                            crate::tf!("media_sources.could_not_add_to_library", error = error)
                        }
                    });
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn empty(&self, cx: &mut Context<Self>) -> Div {
        let model = self.model.read(cx);
        let colors = crate::theme::colors(cx);
        let error = model.error.clone().or(self.error.clone());
        let configured = self.source.is_some();
        let message = error.clone().unwrap_or_else(|| {
            if model.busy() || self.task.is_some() {
                crate::tr!("cloud.loading").into()
            } else if !configured {
                crate::tr!("media_sources.no_streaming_server_configured").into()
            } else if self.tab != 0 {
                crate::tr!("media_sources.browse_webdav_music_by_folder").into()
            } else {
                crate::tr!("media_sources.this_folder_is_empty").into()
            }
        });
        let mut center = div()
            .flex()
            .flex_col()
            .items_center()
            .text_size(px(14.))
            .line_height(px(20.))
            .child(
                svg()
                    .path("icons/next/server.svg")
                    .size(px(48.))
                    .text_color(tint(colors.muted, 0.2)),
            )
            .child(
                div()
                    .mt(px(16.))
                    .text_color(tint(colors.muted, 0.6))
                    .child(label(message)),
            );
        if !configured && error.is_none() {
            center = center
                .child(
                    div()
                        .mt(px(4.))
                        .text_size(px(12.))
                        .text_color(tint(colors.muted, 0.4))
                        .child(label(crate::tr!(
                            "media_sources.click_the_button_at_the_top_right_to_add_one"
                        ))),
                )
                .child(
                    div().mt(px(16.)).child(
                        ActionButton::labeled(
                            "source-go-settings",
                            crate::tr!("media_sources.go_to_settings"),
                            "",
                            36.,
                        )
                        .tonal(colors.accent)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenSettings))),
                    ),
                );
        } else if error.is_some() {
            center = center.child(div().mt(px(16.)).child(
                ActionButton::labeled("source-retry", crate::tr!("cloud.retry"), "", 36.).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.model.update(cx, |m, cx| m.refresh(cx));
                        if this.source.is_some() {
                            this.load(this.path.clone(), cx);
                        }
                    }),
                ),
            ));
        }
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .items_center()
            .justify_center()
            .child(center)
    }
}
impl Render for MediaSourcesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = crate::theme::colors(cx);
        let left = motion::transition(
            "source-tab",
            14. + self.tab as f32 * 64.,
            standard(320),
            window,
            cx,
        );
        let heading = div()
            .px(px(20.))
            .pt(px(8.))
            .pb(px(8.))
            .flex_shrink_0()
            .child(
                div()
                    .h(px(36.))
                    .mb(px(16.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::BOLD)
                            .child(label(crate::tr!("assets.media_sources"))),
                    )
                    .when(self.source.is_some(), |el| {
                        el.child(
                            ActionButton::labeled(
                                "source-manage",
                                crate::tr!("media_sources.manage_media_sources"),
                                "",
                                32.,
                            )
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenSettings))),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .h(px(36.))
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .absolute()
                            .left(px(left))
                            .bottom(px(2.))
                            .w(px(24.))
                            .h(px(3.))
                            .rounded_full()
                            .bg(rgb(colors.accent)),
                    )
                    .children(
                        [
                            crate::tr!("library.songs"),
                            crate::tr!("account.albums"),
                            crate::tr!("assets.artists"),
                            crate::tr!("account.playlists"),
                        ]
                        .into_iter()
                        .enumerate()
                        .map(|(i, name)| {
                            Button::new(("source-tab", i))
                                .w(px(52.))
                                .h(px(32.))
                                .text_color(rgb(if i == self.tab {
                                    colors.accent
                                } else {
                                    colors.muted
                                }))
                                .child(label(name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.tab = i;
                                    cx.notify();
                                }))
                        }),
                    ),
            );
        let mut page = div().size_full().flex().flex_col().child(heading);
        if self.source.is_none() || self.tab != 0 {
            page = page.child(self.empty(cx));
        } else {
            let source = self
                .model
                .read(cx)
                .current()
                .map(|s| s.display_name.clone())
                .unwrap_or_default();
            page = page.child(
                div()
                    .px(px(20.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        ActionButton::labeled(
                            "source-up",
                            crate::tr!("media_sources.parent_folder"),
                            "",
                            32.,
                        )
                        .disabled(self.path == "/")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let path = this
                                .path
                                .trim_end_matches('/')
                                .rsplit_once('/')
                                .map(|(parent, _)| if parent.is_empty() { "/" } else { parent })
                                .unwrap_or("/")
                                .to_owned();
                            this.load(path, cx);
                        })),
                    )
                    .child(label(format!("{source} · {}", self.path)))
                    .child(div().flex_1())
                    .child(
                        ActionButton::labeled(
                            "source-add-folder",
                            crate::tr!("media_sources.add_to_library"),
                            "",
                            32.,
                        )
                        .disabled(!self.browsed || self.adding.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.add_folder(cx))),
                    )
                    .child(
                        crate::theme::circle("source-refresh", "assets.refresh", 32., colors.ink)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.load(this.path.clone(), cx)),
                            ),
                    ),
            );
            if let Some(notice) = &self.notice {
                page = page.child(
                    div()
                        .px(px(20.))
                        .py(px(8.))
                        .text_color(rgb(colors.muted))
                        .child(label(notice.clone())),
                );
            }
            if self.entries.is_empty() {
                return page.child(self.empty(cx));
            }
            page = page.child(
                div().flex_1().min_h_0().relative().child(
                    uniform_list(
                        "source-files",
                        self.entries.len(),
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            let colors = crate::theme::colors(cx);
                            range
                                .map(|i| {
                                    let entry = &this.entries[i];
                                    div().w_full().h(px(56.)).px(px(20.)).child(
                                        div()
                                            .id(("source-file", i))
                                            .h(px(56.))
                                            .w_full()
                                            .px(px(12.))
                                            .rounded(px(8.))
                                            .flex()
                                            .items_center()
                                            .gap(px(12.))
                                            .cursor_pointer()
                                            .hover(|el| el.bg(tint(colors.accent, 0.08)))
                                            .child(crate::assets::icon(
                                                if entry.is_dir {
                                                    "assets.folders"
                                                } else {
                                                    "assets.library"
                                                },
                                                24.,
                                                colors.muted,
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .overflow_hidden()
                                                    .child(label(entry.display_name.clone())),
                                            )
                                            .child(
                                                div().text_color(rgb(colors.muted)).child(
                                                    entry
                                                        .content_length
                                                        .map(|n| {
                                                            format!(
                                                                "{:.1} MB",
                                                                n as f64 / 1_048_576.
                                                            )
                                                        })
                                                        .unwrap_or_default(),
                                                ),
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| this.open(i, cx)),
                                            ),
                                    )
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .track_scroll(&self.scroll)
                    .h_full(),
                ),
            );
        }
        page
    }
}

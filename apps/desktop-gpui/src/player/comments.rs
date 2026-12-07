use crate::assets::Icon;
use crate::{
    controls::{ActionButton, BarTabs, tint},
    modal::{FocusRestore, Presentation},
    select_field::SelectField,
    service_adapter::Client,
    theme::{circle, colors},
    typography::label,
};
use gpui_kit::{prelude::FluentBuilder, *};
use std::sync::Arc;
use sumi_application::application::jobs::Cancellation;
use sumi_application::{
    TrackId,
    application::comments::{
        Comment, CommentKind, CommentLikeRequest, CommentPage, CommentSource, CommentsRequest,
    },
};

fn source_label(source: CommentSource) -> &'static str {
    match source {
        CommentSource::Netease => "NCM",
        CommentSource::QqMusic => "QM",
        CommentSource::Kugou => "KG",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Hot,
    Latest,
}

impl Tab {
    fn kind(self) -> CommentKind {
        match self {
            Self::Hot => CommentKind::Hot,
            Self::Latest => CommentKind::Latest,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Hot => 0,
            Self::Latest => 1,
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Hot => Self::Latest,
            Self::Latest => Self::Hot,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hot => crate::tr!("player.top_comments"),
            Self::Latest => crate::tr!("player.latest_comments"),
        }
    }
}

#[derive(Clone, Debug)]
struct PageState {
    page: usize,
    total: usize,
    data: Option<CommentPage>,
    error: Option<crate::i18n::Message>,
    request_id: u64,
}

impl Default for PageState {
    fn default() -> Self {
        Self {
            page: 1,
            total: 0,
            data: None,
            error: None,
            request_id: 0,
        }
    }
}

impl PageState {
    fn accepts(&self, request: &Request, generation: u64) -> bool {
        request.generation == generation
            && request.page == self.page
            && request.request_id == self.request_id
    }

    fn loading<'a>(
        &self,
        tab: Tab,
        generation: u64,
        mut requests: impl Iterator<Item = &'a Request>,
    ) -> bool {
        requests.any(|request| request.tab == tab && self.accepts(request, generation))
    }

    fn begin(&mut self, page: usize, request_id: u64) {
        if self.page != page {
            self.data = None;
        }
        self.page = page;
        self.error = None;
        self.request_id = request_id;
    }
}

#[derive(Clone, Copy)]
struct Request {
    tab: Tab,
    page: usize,
    generation: u64,
    request_id: u64,
}

struct PageWork {
    request: Request,
    cancel: Cancellation,
    _task: Task<()>,
}

impl Drop for PageWork {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(super) struct CommentsDialog {
    client: Arc<Client>,
    open: bool,
    title: String,
    song_id: Option<TrackId>,
    artist: Option<String>,
    source: CommentSource,
    tab: Tab,
    pages: [PageState; 2],
    like_work: Option<Task<()>>,
    generation: u64,
    pending: Option<Request>,
    work: Option<PageWork>,
    next_request_id: u64,
    focus: FocusHandle,
    restore_focus: FocusRestore,
    scroll: ScrollHandle,
}

impl CommentsDialog {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        Self {
            client,
            open: false,
            title: String::new(),
            song_id: None,
            artist: None,
            source: CommentSource::Netease,
            tab: Tab::Hot,
            pages: std::array::from_fn(|_| PageState::default()),
            like_work: None,
            generation: 0,
            pending: None,
            work: None,
            next_request_id: 0,
            focus: cx.focus_handle(),
            restore_focus: FocusRestore::default(),
            scroll: ScrollHandle::default(),
        }
    }

    pub fn open(
        &mut self,
        title: &str,
        artist: &str,
        track_id: Option<TrackId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.generation = self.generation.wrapping_add(1);
        self.open = true;
        self.title = if title.trim().is_empty() {
            crate::tr!("library.songs").to_owned()
        } else {
            title.to_owned()
        };
        self.song_id = track_id;
        self.artist = (!artist.trim().is_empty()).then(|| artist.to_owned());
        self.source = CommentSource::for_track(track_id);
        self.tab = Tab::Hot;
        self.pages = std::array::from_fn(|_| PageState::default());
        self.restore_focus.capture(window, cx);
        self.focus.focus(window, cx);
        self.enqueue(Tab::Hot, 1);
        self.pump(cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        if let Some(work) = &self.work {
            work.cancel.cancel();
        }
        self.restore_focus
            .restore_if_owned_by(&self.focus, window, cx);
        cx.notify();
    }

    fn page(&self) -> &PageState {
        &self.pages[self.tab.index()]
    }

    fn loading(&self) -> bool {
        self.open
            && self.page().loading(
                self.tab,
                self.generation,
                self.pending
                    .iter()
                    .chain(self.work.iter().map(|work| &work.request)),
            )
    }

    fn request(&mut self, tab: Tab, page: usize, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.tab = tab;
        let state = &self.pages[tab.index()];
        if state.page == page && state.data.is_some() {
            cx.notify();
            return;
        }
        self.enqueue(tab, page);
        self.pump(cx);
        cx.notify();
    }

    fn enqueue(&mut self, tab: Tab, page: usize) {
        if let Some(work) = &self.work {
            work.cancel.cancel();
        }
        self.next_request_id = self.next_request_id.wrapping_add(1);
        let request_id = self.next_request_id;
        self.pages[tab.index()].begin(page, request_id);
        self.pending = Some(Request {
            tab,
            page,
            generation: self.generation,
            request_id,
        });
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.pages = std::array::from_fn(|_| PageState::default());
        self.enqueue(self.tab, 1);
        self.pump(cx);
        cx.notify();
    }

    fn select_source(&mut self, source: CommentSource, cx: &mut Context<Self>) {
        if !self.open || self.source == source {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        self.source = source;
        self.tab = Tab::Hot;
        self.pages = std::array::from_fn(|_| PageState::default());
        self.pending = None;
        self.enqueue(Tab::Hot, 1);
        self.pump(cx);
        cx.notify();
    }

    fn toggle_like(&mut self, comment_id: String, liked: bool, cx: &mut Context<Self>) {
        if self.like_work.is_some() || !self.open || self.source != CommentSource::Netease {
            return;
        }
        let generation = self.generation;
        let request = if let Some(song_id) = self.song_id.filter(|id| id.ncm().is_some()) {
            CommentLikeRequest::for_song(song_id, comment_id.clone(), liked)
        } else {
            CommentLikeRequest::for_metadata(
                self.title.clone(),
                self.artist.clone(),
                comment_id.clone(),
                liked,
            )
        };
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            app.comments()
                .set_liked(request)?
                .result()
                .await
                .map_err(anyhow::Error::from)
        });
        self.like_work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.like_work = None;
                if this.generation != generation {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(liked) => {
                        for page in &mut this.pages {
                            if let Some(comment) = page.data.as_mut().and_then(|page| {
                                page.items.iter_mut().find(|item| item.id == comment_id)
                            }) {
                                comment.liked_count =
                                    count_after_like(comment.liked_count, comment.liked, liked);
                                comment.liked = liked;
                            }
                        }
                    }
                    Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                }
                cx.notify();
            });
        }));
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        if self.work.is_some() {
            return;
        }
        let Some(request) = self.pending.take() else {
            return;
        };
        let app = self.client.services.clone();
        let song_id = self.song_id;
        let title = self.title.clone();
        let artist = self.artist.clone();
        let source = self.source;
        let cancel = Cancellation::default();
        let request_cancel = cancel.clone();
        let work = cx.background_executor().spawn(async move {
            let offset = (request.page - 1).saturating_mul(20);
            let query = CommentsRequest {
                source,
                kind: request.tab.kind(),
                song_id: song_id.filter(|id| CommentSource::for_track(Some(*id)) == source),
                title: Some(title),
                artist,
                limit: 20,
                offset,
            };
            app.comments()
                .page(query, request_cancel)?
                .result()
                .await
                .map_err(anyhow::Error::from)
        });
        self.work = Some(PageWork {
            request,
            cancel,
            _task: cx.spawn(async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |this, cx| {
                    let was_cancelled = this
                        .work
                        .as_ref()
                        .is_some_and(|work| work.cancel.is_cancelled());
                    this.work = None;
                    let state = &mut this.pages[request.tab.index()];
                    if !was_cancelled && this.open && state.accepts(&request, this.generation) {
                        let page = &mut this.pages[request.tab.index()];
                        match result {
                            Ok(data) => {
                                page.page = request.page;
                                page.total = data.total;
                                page.data = Some(data);
                                page.error = None;
                            }
                            Err(error) => page.error = Some(crate::i18n::error(&error)),
                        }
                        let next_tab = request.tab.other();
                        let next_page = &this.pages[next_tab.index()];
                        if this.source != CommentSource::Kugou
                            && this.pending.is_none()
                            && next_page.data.is_none()
                            && next_page.error.is_none()
                        {
                            this.enqueue(next_tab, 1);
                        }
                    }
                    this.pump(cx);
                    cx.notify();
                });
            }),
        });
    }

    fn status(&self, p: &Presentation, cx: &mut Context<Self>) -> Div {
        let colors = colors(cx);
        let page = self.page();
        let message = if self.loading() {
            crate::tr!("player.loading_comments")
        } else if page.error.is_some() {
            crate::tr!("player.could_not_load_comments")
        } else {
            crate::tr!("player.no_comments_yet")
        };
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(p.unit(12.))
            .text_color(tint(colors.ink, 0.55))
            .child(label(message))
            .when(page.error.is_some() && !self.loading(), |el| {
                el.child(
                    ActionButton::labeled("comments-retry", crate::tr!("cloud.retry"), 34.)
                        .scaled(p.scale)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let page = this.page().page;
                            this.request(this.tab, page, cx);
                        })),
                )
            })
    }

    fn card(
        &self,
        comment: &Comment,
        can_like: bool,
        p: &Presentation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let palette = colors(cx);
        let avatar = comment
            .avatar_url
            .as_deref()
            .and_then(|url| self.client.covers.get(url, 36., window));
        let mut content = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(p.unit(12.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(p.unit(2.))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(p.unit(14.))
                                    .line_height(p.unit(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(label(
                                        comment
                                            .user
                                            .as_deref()
                                            .unwrap_or(crate::tr!("player.user")),
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(p.unit(12.))
                                    .line_height(p.unit(16.))
                                    .text_color(rgb(palette.muted))
                                    .child(comment_metadata(comment)),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(p.unit(4.))
                            .text_size(p.unit(12.))
                            .line_height(p.unit(16.))
                            .text_color(rgb(palette.muted))
                            .child(
                                ActionButton::new(
                                    format!("comment-like-{}", comment.id),
                                    if comment.liked {
                                        "player.unlike"
                                    } else {
                                        "player.like"
                                    },
                                    Icon::ThumbsUp,
                                    14.,
                                    if comment.liked {
                                        palette.accent
                                    } else {
                                        palette.muted
                                    },
                                )
                                .glyph(14.)
                                .scaled(p.scale)
                                .disabled(self.like_work.is_some() || !can_like)
                                .on_click(cx.listener({
                                    let comment_id = comment.id.clone();
                                    let liked = !comment.liked;
                                    move |this, _, _, cx| {
                                        this.toggle_like(comment_id.clone(), liked, cx)
                                    }
                                })),
                            )
                            .child(comment.liked_count.to_string()),
                    ),
            )
            .child(
                div()
                    .mt(p.unit(8.))
                    .text_size(p.unit(14.))
                    .line_height(p.unit(24.))
                    .child(label(comment.content.clone())),
            );
        if !comment.images.is_empty() {
            let edge = if comment.images.len() == 1 { 192. } else { 96. };
            content = content.child(
                div()
                    .mt(p.unit(8.))
                    .max_w_full()
                    .w(p.unit(300.))
                    .flex()
                    .flex_wrap()
                    .gap(p.unit(6.))
                    .children(comment.images.iter().filter_map(|url| {
                        self.client.covers.get(url, edge, window).map(|image| {
                            img(image)
                                .size(p.unit(edge))
                                .rounded(p.unit(8.))
                                .into_any_element()
                        })
                    })),
            );
        }
        if !comment.replies.is_empty() {
            content = content.child(
                div()
                    .mt(p.unit(8.))
                    .px(p.unit(12.))
                    .py(p.unit(8.))
                    .rounded(p.unit(6.))
                    .bg(tint(palette.ink, 0.05))
                    .text_size(p.unit(12.))
                    .line_height(p.unit(20.))
                    .text_color(rgb(palette.muted))
                    .children(comment.replies.iter().map(|reply| {
                        div().child(label(format!(
                            "{}：{}",
                            reply.user.as_deref().unwrap_or(crate::tr!("player.user")),
                            reply.content
                        )))
                    })),
            );
        }
        div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_start()
            .gap(p.unit(12.))
            .px(p.unit(12.))
            .py(p.unit(8.))
            .rounded(p.unit(8.))
            .border(p.unit(1.))
            .border_color(tint(palette.accent, 0.2))
            .bg(rgb(palette.panel))
            .child(match avatar {
                Some(image) => img(image)
                    .size(p.unit(36.))
                    .flex_shrink_0()
                    .rounded_full()
                    .border(p.unit(1.))
                    .border_color(tint(palette.ink, 0.1))
                    .into_any_element(),
                None => div()
                    .size(p.unit(36.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(tint(palette.ink, 0.08))
                    .into_any_element(),
            })
            .child(content)
    }

    fn body(&self, p: &Presentation, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let palette = colors(cx);
        let can_like = self.source == CommentSource::Netease
            && self.client.online_likes.snapshot().user.is_some();
        let current = self.page();
        let max_page = current.total.div_ceil(20).max(1);
        let available_tabs = [Tab::Hot, Tab::Latest]
            .into_iter()
            .filter(|tab| self.source != CommentSource::Kugou || *tab == Tab::Hot)
            .collect::<Vec<_>>();
        let selected_tab = available_tabs
            .iter()
            .position(|tab| *tab == self.tab)
            .unwrap_or(0);
        let view = cx.entity().downgrade();
        let mut body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(p.unit(12.))
            .px(p.unit(20.))
            .pb(p.unit(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(p.unit(12.))
                    .child(
                        BarTabs::new(
                            "comments-tabs",
                            available_tabs.iter().map(|tab| {
                                format!("{} ({})", tab.label(), self.pages[tab.index()].total)
                            }),
                            selected_tab,
                        )
                        .scaled(p.scale)
                        .on_change(move |index, _, cx| {
                            let tab = if index == 0 { Tab::Hot } else { Tab::Latest };
                            let _ = view.update(cx, |this, cx| this.request(tab, 1, cx));
                        }),
                    )
                    .child(div().flex_1())
                    .child(
                        circle(
                            "comments-refresh",
                            "player.refresh_comments",
                            Icon::Refresh,
                            32.,
                            palette.ink,
                        )
                        .glyph(15.)
                        .scaled(p.scale)
                        .disabled(self.loading())
                        .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .child(self.source_select(p, cx)),
            );
        if let Some(page) = &current.data {
            if page.items.is_empty() && !self.loading() {
                body = body.child(self.status(p, cx));
            } else {
                if self.loading() {
                    body = body.child(
                        div()
                            .flex_shrink_0()
                            .text_size(p.unit(12.))
                            .text_color(tint(palette.ink, 0.55))
                            .child(label(crate::tr!("player.loading_comments"))),
                    );
                }
                body =
                    body.child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(
                                div()
                                    .id("comments-list")
                                    .size_full()
                                    .flex()
                                    .flex_col()
                                    .gap(p.unit(6.))
                                    .pr(p.unit(10.))
                                    .track_scroll(&self.scroll)
                                    .overflow_y_scroll()
                                    .children(page.items.iter().map(|comment| {
                                        self.card(comment, can_like, p, window, cx)
                                    })),
                            )
                            .child(crate::controls::scrollbar(
                                "comments-scrollbar",
                                &self.scroll,
                                palette.ink,
                            )),
                    );
            }
        } else {
            body = body.child(self.status(p, cx));
        }
        let page_number = current.page;
        body.child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(p.unit(8.))
                .child(
                    div()
                        .flex_1()
                        .text_size(p.unit(12.))
                        .text_color(tint(palette.ink, 0.55))
                        .child(crate::tf!(
                            "player.page",
                            page_number = page_number,
                            max_page = max_page
                        )),
                )
                .child(
                    ActionButton::labeled(
                        "comments-previous",
                        crate::tr!("downloads.previous"),
                        32.,
                    )
                    .scaled(p.scale)
                    .disabled(self.loading() || page_number <= 1)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.request(this.tab, page_number - 1, cx)
                    })),
                )
                .child(
                    ActionButton::labeled("comments-next", crate::tr!("downloads.next"), 32.)
                        .scaled(p.scale)
                        .disabled(self.loading() || page_number >= max_page)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.request(this.tab, page_number + 1, cx)
                        })),
                ),
        )
    }

    fn source_select(&self, p: &Presentation, cx: &mut Context<Self>) -> SelectField {
        let sources = [
            CommentSource::Netease,
            CommentSource::QqMusic,
            CommentSource::Kugou,
        ];
        let selected = match self.source {
            CommentSource::Netease => 0,
            CommentSource::QqMusic => 1,
            CommentSource::Kugou => 2,
        };
        let owner = cx.entity().downgrade();
        SelectField::new(
            "comments-source",
            crate::tr!("player.song_comments"),
            &sources.map(source_label),
            selected,
        )
        .width(112.)
        .scaled(p.scale)
        .disabled(self.loading())
        .on_change(move |index, _, cx| {
            let _ = owner.update(cx, |this, cx| this.select_source(sources[index], cx));
        })
    }
}

fn count_after_like(count: u64, was_liked: bool, liked: bool) -> u64 {
    match (was_liked, liked) {
        (false, true) => count.saturating_add(1),
        (true, false) => count.saturating_sub(1),
        _ => count,
    }
}

fn comment_metadata(comment: &Comment) -> String {
    let date = comment
        .time
        .and_then(|time| chrono::DateTime::from_timestamp(time / 1000, 0))
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%Y/%m/%d")
                .to_string()
        });
    match (date, comment.location.as_deref()) {
        (Some(date), Some(location)) => crate::tf!("player.from", date = date, location = location),
        (Some(date), None) => date,
        (None, Some(location)) => crate::tf!("player.from_456", location = location),
        (None, None) => String::new(),
    }
}

impl Render for CommentsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let presentation = Presentation::sample("player-comments", self.open, window, cx);
        if !presentation.visible {
            return div().absolute();
        }
        let view = cx.entity().downgrade();
        let open = self.open;
        let title = if self.title.is_empty() {
            crate::tr!("player.song_comments").to_owned()
        } else {
            crate::tf!("player.comments_on", a0 = self.title)
        };
        let body = self.body(&presentation, window, cx);
        div().absolute().child(
            presentation
                .dialog(cx)
                .focus_handle(self.focus.clone())
                .layer(2, true)
                .on_ok(|_, _, _| false)
                .on_cancel(move |_, _, _| open)
                .request_close(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.close(window, cx));
                })
                .popup(
                    presentation
                        .frame(title, 860., self.loading(), window, cx)
                        .h(presentation.unit(720.))
                        .max_h(presentation.unit(f32::from(window.viewport_size().height) * 0.84))
                        .child(body),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{PageState, Request, Tab, count_after_like};
    use sumi_application::application::comments::CommentPage;

    #[test]
    fn changing_pages_drops_old_rows_but_retains_total_for_error_paging() {
        let mut state = PageState {
            page: 1,
            total: 41,
            data: Some(CommentPage {
                items: Vec::new(),
                total: 41,
            }),
            error: None,
            request_id: 3,
        };

        state.begin(2, 4);
        state.error = Some("offline".into());

        assert!(state.data.is_none());
        assert_eq!(state.page, 2);
        assert_eq!(state.total, 41);
        assert_eq!(
            state.error.as_ref().map(ToString::to_string).as_deref(),
            Some("offline")
        );
    }

    #[test]
    fn same_page_refresh_replaces_the_in_flight_request_identity() {
        let mut state = PageState {
            page: 1,
            total: 0,
            data: None,
            error: None,
            request_id: 7,
        };

        state.begin(1, 8);
        assert_eq!(state.request_id, 8);
    }

    #[test]
    fn reopening_waits_for_current_request_even_while_an_old_request_finishes() {
        let mut page = PageState::default();
        let old = Request {
            tab: Tab::Hot,
            page: 1,
            generation: 1,
            request_id: 1,
        };
        let pending = Request {
            generation: 3,
            request_id: 2,
            ..old
        };
        page.begin(1, pending.request_id);
        assert!(page.loading(Tab::Hot, 3, [&pending, &old].into_iter()));
        assert!(!page.accepts(&old, 3));
        assert!(page.loading(Tab::Hot, 3, [&pending].into_iter()));
        assert!(!page.loading(Tab::Hot, 3, std::iter::empty()));
    }

    #[test]
    fn other_tab_prefetch_does_not_block_current_page_or_lose_its_receipt() {
        let mut page = PageState::default();
        page.begin(1, 7);
        let request = Request {
            tab: Tab::Latest,
            page: 1,
            generation: 2,
            request_id: 7,
        };
        assert!(!page.loading(Tab::Hot, 2, [&request].into_iter()));
        assert!(page.loading(Tab::Latest, 2, [&request].into_iter()));
        assert!(page.accepts(&request, 2));
        page.begin(1, 8);
        assert!(!page.accepts(&request, 2));
    }

    #[test]
    fn like_count_changes_only_after_a_confirmed_state_transition() {
        assert_eq!(count_after_like(4, false, true), 5);
        assert_eq!(count_after_like(4, true, false), 3);
        assert_eq!(count_after_like(4, true, true), 4);
        assert_eq!(count_after_like(0, true, false), 0);
    }
}

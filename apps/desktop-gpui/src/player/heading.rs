//! The title/like group remains clean when the adjacent subtitle clock changes.
use super::*;

pub(super) struct Heading {
    client: Arc<Client>,
    title: String,
    identity: Option<crate::selection::TrackRef>,
    compact: bool,
    ink: u32,
    likes_revision: (u64, u64),
    _updates: Task<()>,
}
impl Heading {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        let updates = client
            .updates
            .subscribe(crate::updates::PLAYBACK | crate::updates::LIKES);
        let task = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let mut heading = Self {
            client,
            title: String::new(),
            identity: None,
            compact: false,
            ink: 0,
            likes_revision: (0, 0),
            _updates: task,
        };
        heading.refresh(cx);
        heading
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.client.state.snapshot();
        let playback = &snapshot.playback;
        let likes_revision = (
            self.client.likes.snapshot().revision,
            self.client.online_likes.snapshot().revision,
        );
        let identity = crate::likes::playback_id(playback);
        if self.title != playback.title
            || self.identity != identity
            || self.likes_revision != likes_revision
        {
            self.title = playback.title.clone();
            self.identity = identity;
            self.likes_revision = likes_revision;
            cx.notify();
        }
    }
    pub fn configure(&mut self, compact: bool, ink: u32, cx: &mut Context<Self>) {
        if self.compact != compact || self.ink != ink {
            self.compact = compact;
            self.ink = ink;
            cx.notify();
        }
    }
}
impl Render for Heading {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let compact = self.compact;
        let button = if compact { 24. } else { 28. };
        let glyph = if compact { 16. } else { 18. };
        div()
            .flex()
            .items_center()
            .min_w_0()
            .text_size(px(if compact { 14. } else { 16. }))
            .line_height(px(if compact { 17.5 } else { 24. }))
            .font_weight(if compact {
                FontWeight::MEDIUM
            } else {
                FontWeight::BOLD
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(crate::typography::label(self.title.clone())),
            )
            .child(
                crate::likes::for_track(
                    "bar-like",
                    &self.client,
                    self.identity.clone(),
                    button,
                    glyph,
                    self.ink,
                )
                .my(px(-4.)),
            )
    }
}

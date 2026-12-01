use crate::{i18n::Message, modal::FocusRestore, service_adapter::Client};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::sync::Arc;
use sumi_application::application::ncm::native_operations::PlaylistEdit;

#[derive(Clone, Copy)]
pub(super) struct Target {
    pub id: u64,
    pub account: super::data::NcmAccountIdentity,
    pub generation: u64,
    pub selection_epoch: u64,
}

pub(super) enum Intent {
    Rename,
    Delete,
    Remove(Vec<sumi_application::TrackId>),
}

pub(super) struct Finished {
    pub target: Target,
    pub deleted: bool,
    pub result: Result<(), Message>,
}

pub(super) struct Editor {
    client: Arc<Client>,
    target: Option<Target>,
    intent: Intent,
    open: bool,
    suppressed: bool,
    name: Entity<InputState>,
    focus: FocusHandle,
    restore: FocusRestore,
    work: Option<(Target, Task<()>)>,
    _input: Subscription,
}

impl EventEmitter<Finished> for Editor {}

impl Editor {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let input = cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify());
        Self {
            client,
            target: None,
            intent: Intent::Rename,
            open: false,
            suppressed: true,
            name,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            work: None,
            _input: input,
        }
    }

    pub fn busy(&self) -> bool {
        self.work.is_some()
    }

    pub fn owns_completion(&self, generation: u64) -> bool {
        self.work
            .as_ref()
            .is_some_and(|(target, _)| target.generation == generation)
    }

    pub fn open(
        &mut self,
        target: Target,
        intent: Intent,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() || matches!(&intent, Intent::Remove(ids) if ids.is_empty()) {
            return;
        }
        self.target = Some(target);
        self.intent = intent;
        self.name
            .update(cx, |name, cx| name.set_value(title, window, cx));
        self.restore.capture(window, cx);
        self.open = true;
        self.suppressed = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Hide stale account/route UI while retaining the waiter for an accepted edit.
    pub fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.suppressed = true;
        self.target = None;
        self.restore = FocusRestore::default();
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.restore
            .restore_if(self.focus.contains_focused(window, cx), window, cx);
        cx.notify();
    }

    fn decide(&mut self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() || !self.open {
            return;
        }
        if !confirmed {
            self.close(window, cx);
            return;
        }
        let Some(target) = self.target else {
            return;
        };
        let edit = match &self.intent {
            Intent::Rename => PlaylistEdit::Rename(self.name.read(cx).value().to_string()),
            Intent::Delete => PlaylistEdit::Delete,
            Intent::Remove(ids) => PlaylistEdit::RemoveTracks(ids.clone()),
        };
        let deleted = matches!(edit, PlaylistEdit::Delete);
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            app.ncm_playlists()
                .edit_online_playlist(
                    (target.account.user_id, target.account.revision),
                    target.id,
                    edit,
                )?
                .result()
                .await
        });
        let waiter = cx.spawn_in(window, async move |this, cx| {
            let result = work.await.map_err(|error| crate::i18n::error(&error));
            let _ = this.update_in(cx, |this, window, cx| {
                this.work = None;
                if result.is_ok() {
                    this.close(window, cx);
                }
                cx.emit(Finished {
                    target,
                    deleted,
                    result,
                });
                cx.notify();
            });
        });
        self.work = Some((target, waiter));
        cx.notify();
    }

    fn confirmation(&self, cx: &Context<Self>) -> crate::confirmation::Confirmation {
        let delete = matches!(self.intent, Intent::Delete);
        let count = match &self.intent {
            Intent::Remove(ids) => ids.len(),
            _ => 0,
        };
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "online-playlist-delete",
            self.open,
            if delete {
                crate::tr!("library.delete_playlist")
            } else {
                crate::tr!("batch_toolbar.remove_from_playlist")
            },
            if delete {
                crate::tr!("online.delete_this_playlist_this_cannot_be_undone").into()
            } else {
                crate::tf!("library.remove_tracks_from_this_playlist", a0 = count)
            },
            self.focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| this.decide(confirmed, window, cx));
            },
        )
        .busy(self.busy())
    }

    fn rename(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::base::Dialog;
        let p = crate::modal::Presentation::sample("online-playlist-rename", self.open, window, cx);
        if !p.visible {
            return div().into_any_element();
        }
        let view = cx.entity().downgrade();
        let active = self.open;
        let busy = self.busy();
        let colors = crate::theme::colors(cx);
        Dialog::new(cx)
            .focus_handle(self.focus.clone())
            .on_ok(move |_, _, _| active && !busy)
            .on_cancel(move |_, _, _| active && !busy)
            .request_close(move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| this.decide(confirmed, window, cx));
            })
            .backdrop(p.backdrop())
            .popup(
                p.frame(crate::tr!("online.rename_playlist"), 400., busy, window, cx)
                    .child(div().px(p.unit(20.)).child(crate::text_input::field(
                        "online-playlist-name",
                        crate::text_input::TextInput::new(&self.name),
                        busy,
                        crate::text_input::FieldSurface {
                            scale: p.scale,
                            background: colors.surface,
                        },
                        window,
                        cx,
                    )))
                    .child(
                        p.footer().child(p.cancel(busy)).child(
                            crate::controls::ActionButton::labeled(
                                "online-name-confirm",
                                crate::tr!("close.confirm"),
                                36.,
                            )
                            .solid(colors.accent, colors.on_accent)
                            .disabled(busy || self.name.read(cx).value().trim().is_empty())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(
                                    Box::new(gpui_kit::base::actions::Confirm { secondary: false }),
                                    cx,
                                )
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.suppressed {
            return div().into_any_element();
        }
        match self.intent {
            Intent::Rename => self.rename(window, cx),
            _ => self.confirmation(cx).into_any_element(),
        }
    }
}

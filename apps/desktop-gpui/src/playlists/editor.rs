//! Local playlist management uses a single dialog-owned mutation lane.
use super::data::Playlist;
use crate::theme::tokens;
use crate::{
    controls::ActionButton,
    modal::{FocusRestore, Presentation},
    navigation::{Navigate, Route},
    service_adapter::Client,
};
use gpui_kit::{
    base::{Dialog, actions::Confirm},
    component::input::{InputEvent, InputState},
    prelude::FluentBuilder,
    *,
};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Edit,
    Delete,
}
pub struct PlaylistEditor {
    client: Arc<Client>,
    playlist: Option<Playlist>,
    open: bool,
    mode: Mode,
    name: Entity<InputState>,
    description: Entity<InputState>,
    focus: FocusHandle,
    restore: FocusRestore,
    task: Option<Task<()>>,
    error: Option<crate::i18n::Message>,
    _inputs: Vec<Subscription>,
}
impl EventEmitter<Navigate> for PlaylistEditor {}
impl PlaylistEditor {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        let description = cx.new(|cx| InputState::new(window, cx));
        let inputs = [&name, &description]
            .into_iter()
            .map(|input| {
                cx.subscribe(input, |_, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
            })
            .collect();
        Self {
            client,
            playlist: None,
            open: false,
            mode: Mode::Edit,
            name,
            description,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            task: None,
            error: None,
            _inputs: inputs,
        }
    }
    pub fn open(
        &mut self,
        playlist: Playlist,
        delete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.task.is_some() {
            return;
        }
        self.name
            .update(cx, |s, cx| s.set_value(playlist.name.clone(), window, cx));
        self.description.update(cx, |s, cx| {
            s.set_value(playlist.description.clone().unwrap_or_default(), window, cx)
        });
        self.playlist = Some(playlist);
        self.open = true;
        self.mode = if delete { Mode::Delete } else { Mode::Edit };
        self.error = None;
        self.restore.capture(window, cx);
        let focus = if delete {
            self.focus.clone()
        } else {
            self.name.focus_handle(cx)
        };
        window.focus(&focus, cx);
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        self.open = false;
        let owns_focus = self.focus.contains_focused(window, cx)
            || self.name.focus_handle(cx).contains_focused(window, cx)
            || self
                .description
                .focus_handle(cx)
                .contains_focused(window, cx);
        self.restore.restore_if(owns_focus, window, cx);
        cx.notify();
    }
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open || self.task.is_some() {
            return;
        }
        let Some(playlist) = &self.playlist else {
            return;
        };
        let name = self.name.read(cx).value().trim().to_owned();
        if self.mode == Mode::Edit && name.is_empty() {
            return;
        }
        let description = self.description.read(cx).value().trim().to_owned();
        let id = playlist.playlist_id.clone();
        let app = self.client.services.clone();
        let delete = self.mode == Mode::Delete;
        self.error = None;
        let work = cx.background_executor().spawn(async move {
            let result: anyhow::Result<()> = async {
                if delete {
                    app.library().delete_playlist(id)?.result().await?;
                } else {
                    app.library()
                        .update_playlist(id, Some(name), Some(description))?
                        .result()
                        .await?;
                }
                Ok(())
            }
            .await;
            result.map_err(|e| crate::i18n::error(&e))
        });
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.task = None;
                match result {
                    Ok(()) => {
                        this.close(window, cx);
                        this.client.updates.publish(crate::updates::PLAYLISTS);
                        if delete {
                            cx.emit(Navigate(Route::Library));
                        }
                        crate::feedback::show(
                            if delete {
                                crate::tm!("playlists.playlist_deleted")
                            } else {
                                crate::tm!("playlists.playlist_updated")
                            },
                            false,
                            cx,
                        );
                    }
                    Err(error) => {
                        if delete {
                            crate::feedback::show(error.clone(), true, cx);
                        }
                        this.error = Some(error);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
impl Render for PlaylistEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let busy = self.task.is_some();
        if self.mode == Mode::Delete {
            let message = crate::tf!(
                "playlists.delete_playlist_this_cannot_be_undone",
                a0 = self.playlist.as_ref().map_or("", |p| p.name.as_str())
            );
            return div().absolute().child(
                crate::confirmation::Confirmation::new(
                    "playlist-delete",
                    self.open,
                    crate::tr!("library.delete_playlist"),
                    message,
                    self.focus.clone(),
                    move |confirmed, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            if confirmed {
                                this.submit(window, cx)
                            } else {
                                this.close(window, cx)
                            }
                        });
                    },
                )
                .busy(busy),
            );
        }
        let p = Presentation::sample("playlist-edit", self.open, window, cx);
        if !p.visible {
            return div().absolute();
        }
        let colors = crate::theme::colors(cx);
        let mut fields = div().px(p.unit(20.)).flex().flex_col().gap(p.unit(16.));
        for (id, label, input) in [
            (
                "edit-playlist-name",
                crate::tr!("playlist_picker.playlist_name"),
                &self.name,
            ),
            (
                "edit-playlist-description",
                crate::tr!("playlists.playlist_description"),
                &self.description,
            ),
        ] {
            fields = fields.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(p.unit(6.))
                    .child(div().ml(p.unit(4.)).child(label))
                    .child(crate::text_input::field(
                        id,
                        crate::text_input::TextInput::new(input),
                        busy,
                        crate::text_input::FieldSurface {
                            scale: p.scale,
                            background: colors.surface,
                        },
                        window,
                        cx,
                    )),
            );
        }
        let active = self.open;
        div().absolute().child(
            Dialog::new(cx)
                .focus_handle(self.focus.clone())
                .on_ok(move |_, _, _| active && !busy)
                .on_cancel(move |_, _, _| active && !busy)
                .request_close(move |confirmed, window, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if confirmed {
                            this.submit(window, cx)
                        } else {
                            this.close(window, cx)
                        }
                    });
                })
                .backdrop(p.backdrop())
                .popup(
                    p.frame(crate::tr!("library.edit_playlist"), 400., busy, window, cx)
                        .child(fields)
                        .when_some(self.error.clone(), |el, error| {
                            el.child(
                                div()
                                    .px(p.unit(20.))
                                    .pt(p.unit(8.))
                                    .text_color(rgb(tokens::ERROR))
                                    .child(error),
                            )
                        })
                        .child(
                            p.footer().child(p.cancel(busy)).child(
                                ActionButton::labeled(
                                    "playlist-edit-confirm",
                                    crate::tr!("close.confirm"),
                                    36.,
                                )
                                .solid(colors.accent, colors.on_accent)
                                .scaled(p.scale)
                                .disabled(busy || self.name.read(cx).value().trim().is_empty())
                                .on_click(|_, window, cx| {
                                    window
                                        .dispatch_action(Box::new(Confirm { secondary: false }), cx)
                                }),
                            ),
                        ),
                ),
        )
    }
}

//! Player-owned modal and picker lifetimes.
use crate::{modal::FocusRestore, selection::TrackRef, service_adapter::Client};
use gpui_kit::*;
use std::sync::Arc;

pub(super) struct PlayerDialogs {
    client: Arc<Client>,
    player_focus: FocusHandle,
    playlist_picker: Option<Entity<crate::playlist_picker::PlaylistPicker>>,
    comments: Entity<super::comments::CommentsDialog>,
    delete_target: Option<(String, String)>,
    delete_restore: FocusRestore,
    delete_work: Option<Task<()>>,
}

impl PlayerDialogs {
    pub fn new(client: Arc<Client>, player_focus: FocusHandle, cx: &mut Context<Self>) -> Self {
        Self {
            comments: cx.new(|cx| super::comments::CommentsDialog::new(client.clone(), cx)),
            client,
            player_focus,
            playlist_picker: None,
            delete_target: None,
            delete_restore: FocusRestore::default(),
            delete_work: None,
        }
    }

    pub fn add_to_playlist(
        &mut self,
        ids: Vec<TrackRef>,
        user: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = self.playlist_picker.get_or_insert_with(|| {
            cx.new(|cx| {
                crate::playlist_picker::PlaylistPicker::new(self.client.clone(), window, cx)
            })
        });
        picker.update(cx, |picker, cx| picker.open(ids, user, window, cx));
        cx.notify();
    }

    pub fn open_comments(
        &mut self,
        title: &str,
        artist: &str,
        track_id: Option<sumi_application::TrackId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.comments.update(cx, |dialog, cx| {
            dialog.open(title, artist, track_id, window, cx)
        });
    }

    pub fn confirm_delete_file(
        &mut self,
        media_id: Option<String>,
        path: Option<String>,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.delete_work.is_none()
            && let Some(target) = super::delete_target(media_id, path, title)
        {
            self.delete_restore.capture(window, cx);
            self.delete_target = Some(target);
            window.focus(&self.player_focus, cx);
            cx.notify();
        }
    }

    fn delete_confirmation(&self, cx: &mut Context<Self>) -> crate::confirmation::Confirmation {
        let dialog = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "player-delete-file",
            self.delete_target.is_some(),
            crate::tr!("assets.delete_file"),
            crate::tf!(
                "liked.delete_from_disk_this_cannot_be_undone",
                a0 = self
                    .delete_target
                    .as_ref()
                    .map(|(_, title)| title.as_str())
                    .unwrap_or_default()
            ),
            self.player_focus.clone(),
            move |confirmed, window, cx| {
                let _ = dialog.update(cx, |this, cx| {
                    let target = this.delete_target.take();
                    this.delete_restore
                        .restore_if_owned_by(&this.player_focus, window, cx);
                    if confirmed
                        && this.delete_work.is_none()
                        && let Some((media_id, title)) = target
                    {
                        let client = this.client.clone();
                        let work = cx.background_executor().spawn(async move {
                            crate::local_actions::execute_and_refresh(
                                &client,
                                crate::local_actions::Operation::DeleteFiles,
                                vec![(media_id, title)],
                            )
                            .await
                            .failures
                        });
                        this.delete_work = Some(cx.spawn(async move |this, cx| {
                            let result = work.await;
                            let _ = this.update(cx, |this, cx| {
                                this.delete_work = None;
                                if !result.is_empty() {
                                    crate::feedback::show(result.join("\n"), true, cx);
                                }
                                cx.notify();
                            });
                        }));
                    }
                    cx.notify();
                });
            },
        )
        .layer(3, true)
        .confirm_label(crate::tr!("downloads.delete"))
    }
}

impl Render for PlayerDialogs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .children(self.playlist_picker.clone())
            .child(self.comments.clone())
            .child(self.delete_confirmation(cx))
    }
}

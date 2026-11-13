use super::*;
use crate::{
    batch_toolbar::{Action, BatchToolbar},
    selection::TrackRef,
};

impl LikedView {
    pub(super) fn summarize_selection(&mut self) {
        let selected = if self.selection.len() == 0 {
            0
        } else {
            self.visible
                .iter()
                .filter(|&i| {
                    if self.online {
                        self.remote[*i]
                            .id
                            .track()
                            .is_some_and(|id| self.selection.contains_online(id))
                    } else {
                        self.selection
                            .contains_local(&self.catalog.library.tracks[*i].media_id)
                    }
                })
                .count()
        };
        self.selection.summarize(selected);
    }
    pub(super) fn row_id(&self, row: usize) -> Option<TrackRef> {
        let index = self.visible[row];
        if self.online {
            self.remote[index].id.track().map(TrackRef::Online)
        } else {
            Some(TrackRef::Local(
                self.catalog.library.tracks[index].media_id.clone(),
            ))
        }
    }
    pub(super) fn row_selected(&self, row: usize) -> bool {
        self.row_id(row)
            .is_some_and(|id| self.selection.contains(&id))
    }
    fn visible_ids(&self) -> Vec<TrackRef> {
        (0..self.visible.len())
            .filter_map(|row| self.row_id(row))
            .collect()
    }
    fn selected_ids(&self) -> Vec<TrackRef> {
        self.visible_ids()
            .into_iter()
            .filter(|id| self.selection.contains(id))
            .collect()
    }
    pub(super) fn toggle_row(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.row_id(row) {
            self.selection.toggle_visible(id);
        }
        cx.notify();
    }
    fn enqueue_selected(&mut self, cx: &mut Context<Self>) {
        let ids = self.selected_ids();
        if ids.is_empty() || self.prepare.is_some() {
            return;
        }
        if !self.online {
            self.client.send(Command::EnqueueMedia(
                ids.into_iter()
                    .filter_map(|id| match id {
                        TrackRef::Local(id) => Some(id),
                        _ => None,
                    })
                    .collect(),
            ));
            self.selection.exit();
            cx.notify();
            return;
        }
        let client = self.client.clone();
        let generation = client.begin_online_preparation();
        let epoch = self.selection.epoch;
        let ids = ids
            .into_iter()
            .filter_map(|id| match id {
                TrackRef::Online(id) => Some(id),
                _ => None,
            })
            .collect::<Vec<_>>();
        let work = cx.background_executor().spawn(async move {
            if let Some(paths) = crate::online_playback::resolve(&client, &ids, generation).await? {
                client.send(Command::PreparedOnline {
                    generation,
                    paths,
                    start: 0,
                    append: true,
                });
            }
            anyhow::Ok(())
        });
        self.prepare = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.prepare = None;
                match result {
                    Ok(()) if this.selection.epoch == epoch => this.selection.exit(),
                    Ok(()) => {}
                    Err(e) => crate::feedback::show(e.to_string(), true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn request_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.online || self.mutation.is_some() {
            return;
        }
        self.confirm = self
            .visible
            .iter()
            .filter_map(|index| {
                let track = &self.catalog.library.tracks[*index];
                self.selection
                    .contains_local(&track.media_id)
                    .then(|| (track.media_id.clone(), track.label().to_owned()))
            })
            .collect();
        if self.confirm.is_empty() {
            return;
        }
        self.restore_focus = window.focused(cx);
        window.focus(&self.confirm_focus, cx);
        cx.notify();
    }
    fn delete_selected(&mut self, targets: Vec<(String, String)>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let epoch = self.selection.epoch;
        let work = cx.background_executor().spawn(async move {
            let mut removed = Vec::new();
            let mut failures = Vec::new();
            for (id, name) in targets {
                let result = async {
                    client
                        .services
                        .library()
                        .delete_file(id.clone())?
                        .result()
                        .await
                }
                .await;
                match result {
                    Ok(_) => removed.push(id),
                    Err(e) => failures.push(format!("{name}: {e}")),
                }
            }
            client.send(Command::Library);
            client.likes.refresh();
            (removed, failures)
        });
        self.mutation = Some(cx.spawn(async move |this, cx| {
            let (removed, failures) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.mutation = None;
                if failures.is_empty() && this.selection.epoch == epoch {
                    this.selection.exit();
                } else if !failures.is_empty() {
                    for id in removed {
                        if this.selection.contains(&TrackRef::Local(id.clone())) {
                            this.selection.toggle(TrackRef::Local(id));
                        }
                    }
                    this.summarize_selection();
                    crate::feedback::show(failures.join("\n"), true, cx);
                }
                cx.notify();
            });
        }));
    }
    pub(super) fn batch_toolbar(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        BatchToolbar {
            count: self.selection.len(),
            all: self.selection.all_visible(self.visible.len()),
            busy: self.mutation.is_some() || self.prepare.is_some(),
            delete: (!self.online).then_some(("删除文件", "删除文件")),
        }
        .render(window, cx, Self::batch_action)
    }
    fn batch_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::SelectAll => self.selection.toggle_all(self.visible_ids()),
            Action::Invert => self.selection.invert(self.visible_ids()),
            Action::Enqueue => self.enqueue_selected(cx),
            Action::AddToPlaylist => {
                let ids = self.selected_ids();
                self.picker
                    .update(cx, |picker, cx| picker.open(ids, self.user, window, cx));
            }
            Action::Delete => self.request_delete(window, cx),
            Action::Exit => self.selection.exit(),
        }
        cx.notify();
    }
    pub(super) fn deletion_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> crate::confirmation::Confirmation {
        let message = if self.confirm.len() == 1 {
            format!("确认从磁盘删除「{}」？此操作不可撤销", self.confirm[0].1)
        } else {
            format!(
                "确认从磁盘删除选中的 {} 首歌曲？此操作不可撤销",
                self.confirm.len()
            )
        };
        let view = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "liked-delete",
            !self.confirm.is_empty(),
            "删除文件",
            message,
            self.confirm_focus.clone(),
            move |confirmed, window, cx| {
                let _ = view.update(cx, |this, cx| {
                    let targets = std::mem::take(&mut this.confirm);
                    if let Some(focus) = this.restore_focus.take() {
                        window.focus(&focus, cx);
                    }
                    if confirmed && this.mutation.is_none() {
                        this.delete_selected(targets, cx);
                    }
                    cx.notify();
                });
            },
        )
    }
}

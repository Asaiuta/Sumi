//! One controlled root-manager entity; services own accepted scans and mutations.
mod data;
#[cfg(test)]
mod tests;
mod view;

use crate::modal::FocusRestore;
use crate::service_adapter::Client;
use gpui_kit::*;
use std::sync::Arc;

pub struct RootManager {
    client: Arc<Client>,
    open: bool,
    generation: u64,
    snapshot: data::Snapshot,
    error: Option<crate::i18n::Message>,
    work: Option<Task<()>>,
    mutating: bool,
    picker: Option<Task<()>>,
    refresh_pending: bool,
    subscription: Option<Task<()>>,
    focus: FocusHandle,
    restore: FocusRestore,
    remove: Option<i64>,
    confirm_focus: FocusHandle,
    scroll: UniformListScrollHandle,
}
impl RootManager {
    pub fn new(client: Arc<Client>, cx: &mut Context<Self>) -> Self {
        Self {
            client,
            open: false,
            generation: 0,
            snapshot: Default::default(),
            error: None,
            work: None,
            mutating: false,
            picker: None,
            refresh_pending: false,
            subscription: None,
            focus: cx.focus_handle(),
            restore: FocusRestore::default(),
            remove: None,
            confirm_focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return;
        }
        self.open = true;
        self.generation = self.generation.wrapping_add(1);
        self.restore.capture(window, cx);
        window.focus(&self.focus, cx);
        self.error = None;
        // Subscribe before the first read. Ignore transport clocks so player ticks
        // cannot turn this small popup into a full catalog refresh loop.
        match self.client.services.subscribe() {
            Ok(mut changes) => {
                self.subscription = Some(cx.spawn(async move |this, cx| {
                    let mut revision = changes.initial;
                    while let Ok(next) = changes.changed().await {
                        let relevant =
                            next.catalog != revision.catalog || next.analysis != revision.analysis;
                        revision = next;
                        if relevant && this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(error) => self.error = Some(crate::i18n::error(&error)),
        }
        self.refresh(cx);
    }
    fn busy(&self) -> bool {
        self.mutating || self.picker.is_some()
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss(cx);
        self.restore.restore_if(
            self.focus.contains_focused(window, cx)
                || self.confirm_focus.contains_focused(window, cx),
            window,
            cx,
        );
    }
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.generation = self.generation.wrapping_add(1);
        self.remove = None;
        self.subscription = None;
        self.picker = None;
        self.refresh_pending = false;
        // Do not drop an admitted mutation's completion just because the dialog
        // closed. Its reply cannot publish into a later opening generation.
        cx.notify();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        if self.work.is_some() || self.picker.is_some() {
            self.refresh_pending = true;
        } else {
            self.start(None, cx);
        }
    }
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.refresh(cx);
    }
    fn change(&mut self, action: data::Action, cx: &mut Context<Self>) {
        if !self.open || self.busy() {
            return;
        }
        self.error = None;
        self.start(Some(action), cx);
    }
    fn start(&mut self, action: Option<data::Action>, cx: &mut Context<Self>) {
        // A user mutation supersedes a read-only refresh. Dropping its UI reply
        // cannot cancel any admitted scan, and progress reads never lock actions.
        self.work = None;
        self.mutating = action.is_some();
        self.refresh_pending = false;
        let generation = self.generation;
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            data::perform(&app, action)
                .await
                .map_err(|error| crate::i18n::error(&error))
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.work = None;
                this.mutating = false;
                if this.open && this.generation == generation {
                    match result {
                        Ok(snapshot) => {
                            if !snapshot.failures.is_empty() {
                                this.error = Some(snapshot.failures.join("\n").into());
                            }
                            this.snapshot = snapshot;
                        }
                        Err(error) => this.error = Some(crate::i18n::error(&error)),
                    }
                }
                if this.open
                    && (std::mem::take(&mut this.refresh_pending) || generation != this.generation)
                {
                    this.refresh(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn choose(&mut self, cx: &mut Context<Self>) {
        if !self.open || self.busy() {
            return;
        }
        let generation = self.generation;
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(crate::tr!("library.choose_music_folder").into()),
        });
        self.picker = Some(cx.spawn(async move |this, cx| {
            let result = prompt.await;
            let _ = this.update(cx, |this, cx| {
                this.picker = None;
                if !this.open || this.generation != generation {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        this.change(
                            data::Action::Add(
                                paths
                                    .into_iter()
                                    .map(|path| path.to_string_lossy().into_owned())
                                    .collect(),
                            ),
                            cx,
                        );
                    }
                    Ok(Err(error)) => this.error = Some(crate::i18n::error(&error)),
                    _ => {}
                }
                if this.refresh_pending && !this.busy() {
                    this.refresh(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn ask_remove(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open || self.busy() {
            return;
        }
        if self.snapshot.roots.iter().any(|root| root.root_id == id) {
            self.remove = Some(id);
            window.focus(&self.confirm_focus, cx);
            cx.notify();
        }
    }
    fn decide_remove(&mut self, confirmed: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open || self.busy() {
            return;
        }
        let Some(id) = self.remove.take() else {
            return;
        };
        if confirmed {
            self.change(data::Action::Remove(id), cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }
}

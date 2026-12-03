//! A bounded dialog-owned lane for playlist reads and explicit mutations.
mod data;
mod view;
use crate::{modal::FocusRestore, selection::TrackRef, service_adapter::Client};
use data::{Job, Outcome, Playlist, Target};
use gpui_kit::{
    component::input::{InputEvent, InputState},
    *,
};
use std::sync::Arc;

pub struct PlaylistPicker {
    client: Arc<Client>,
    open: bool,
    create: bool,
    standalone: bool,
    create_online: bool,
    private: bool,
    user: Option<u64>,
    target: Target,
    lists: Vec<Playlist>,
    name: Entity<InputState>,
    focus: FocusHandle,
    create_focus: FocusHandle,
    restore_focus: FocusRestore,
    pending_focus: Option<FocusHandle>,
    scroll: UniformListScrollHandle,
    generation: u64,
    pending: Option<Job>,
    task: Option<Task<()>>,
    error: Option<crate::i18n::Message>,
    _input: Subscription,
    _covers: Option<Task<()>>,
}
impl EventEmitter<crate::navigation::Navigate> for PlaylistPicker {}
impl PlaylistPicker {
    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::render_probe::record_playlist_picker();
        let name = cx.new(|cx| {
            crate::text_input::localized_state(
                "playlist_picker.enter_a_playlist_name_546",
                window,
                cx,
            )
        });
        let input = cx.subscribe(&name, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            client,
            open: false,
            create: false,
            standalone: false,
            create_online: false,
            private: false,
            user: None,
            target: Target::Local(vec![]),
            lists: vec![],
            name,
            focus: cx.focus_handle(),
            create_focus: cx.focus_handle(),
            restore_focus: FocusRestore::default(),
            pending_focus: None,
            scroll: UniformListScrollHandle::new(),
            generation: 0,
            pending: None,
            task: None,
            error: None,
            _input: input,
            _covers: None,
        }
    }
    fn observe_open(&mut self, cx: &mut Context<Self>) {
        if self._covers.is_none() {
            let updates = self
                .client
                .updates
                .subscribe(crate::updates::COVERS | crate::updates::LIKES);
            self._covers = Some(crate::updates::observe(updates, cx, |this, cx| {
                this.sync_account(cx);
                cx.notify();
            }));
        }
    }

    pub fn open(
        &mut self,
        ids: Vec<TrackRef>,
        user: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match Target::from_selection(ids, user) {
            Ok(target) => self.target = target,
            Err(e) => {
                crate::feedback::show(crate::i18n::error(&e), true, cx);
                return;
            }
        }
        self.generation += 1;
        self.open = true;
        self.observe_open(cx);
        self.user = user;
        self.create = false;
        self.standalone = false;
        self.error = None;
        self.lists.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.restore_focus.capture(window, cx);
        window.focus(&self.focus, cx);
        self.pending = Some(Job::Load);
        self.pump(cx);
        cx.notify();
    }
    pub fn create(
        &mut self,
        online: bool,
        user: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.task.is_some() {
            return;
        }
        self.generation += 1;
        self.standalone = true;
        self.open = true;
        self.observe_open(cx);
        self.create = true;
        self.create_online = online;
        self.private = false;
        self.user = user;
        self.error = None;
        self.restore_focus.capture(window, cx);
        self.name.update(cx, |s, cx| s.set_value("", window, cx));
        window.focus(&self.name.focus_handle(cx), cx);
        cx.notify();
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self._covers = None;
        self.create = false;
        self.pending = None;
        self.generation += 1;
        self.restore_focus
            .restore_if(self.owns_focus(window, cx), window, cx);
        cx.notify();
    }
    fn sync_account(&mut self, cx: &mut Context<Self>) {
        let active = self.client.online_likes.snapshot().user;
        if self.user == active {
            return;
        }
        if (!self.standalone && self.target.online()) || (self.create && self.create_online) {
            self.open = false;
            self._covers = None;
            self.create = false;
            self.generation += 1;
            self.pending = None;
            self.pending_focus = None;
            self.restore_focus.defer();
        }
        self.user = active;
        cx.notify();
    }
    fn begin_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open || self.create || self.task.is_some() {
            return;
        }
        self.create = true;
        self.create_online = self.target.online();
        self.private = false;
        self.error = None;
        self.name.update(cx, |s, cx| s.set_value("", window, cx));
        window.focus(&self.name.focus_handle(cx), cx);
        cx.notify();
    }

    fn owns_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
            || self.create_focus.contains_focused(window, cx)
            || self.name.focus_handle(cx).contains_focused(window, cx)
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if !self.open || self.task.is_some() || !self.create || name.is_empty() {
            return;
        }
        if self.create_online && self.user.is_none() {
            self.error = Some(crate::tm!("actions.sign_in_to_your_music_service_first"));
            cx.notify();
            return;
        }
        self.pending = Some(Job::Create {
            name,
            user: self.user.filter(|_| self.create_online),
            private: self.private,
        });
        self.pump(cx);
    }
    fn add(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.open || self.create || self.task.is_some() {
            return;
        }
        self.pending = Some(Job::Add(id));
        self.pump(cx);
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let Some(job) = self.pending.take() else {
            return;
        };
        self.error = None;
        let target = self.target.clone();
        let generation = self.generation;
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            data::run(&app, &target, job)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                if this.open {
                    this.sync_account(cx);
                }
                if this.generation == generation && this.open {
                    match result {
                        Ok(Outcome::Listed(lists)) => this.lists = lists,
                        Ok(Outcome::Created { id, user }) => {
                            this.create = false;
                            this.client.updates.publish(crate::updates::PLAYLISTS);
                            if this.standalone {
                                this.open = false;
                                this._covers = None;
                                this.restore_focus.defer();
                                let route = if user.is_some() {
                                    crate::navigation::Route::Online(
                                        crate::online::data::DetailRoute::new(
                                            crate::online::data::CollectionKind::Playlist,
                                            id.parse().expect("normalized created ID"),
                                        ),
                                    )
                                } else {
                                    crate::navigation::Route::Playlist(id)
                                };
                                cx.emit(crate::navigation::Navigate(route));
                            } else {
                                this.pending_focus = Some(this.focus.clone());
                                this.pending = Some(Job::Load);
                            }
                        }
                        Ok(Outcome::Added) => {
                            this.client.updates.publish(crate::updates::PLAYLISTS);
                            this.open = false;
                            this._covers = None;
                            this.restore_focus.defer();
                            crate::feedback::show(
                                crate::tm!("playlist_picker.added_to_playlist"),
                                false,
                                cx,
                            );
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                }
                this.pump(cx);
            });
        }));
        cx.notify();
    }
}

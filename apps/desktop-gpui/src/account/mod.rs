mod data;
mod popup;
#[cfg(test)]
mod tests;
mod trigger;
mod view;
use crate::{client::Client, latest_request::LatestRequest};
use gpui_kit::{
    component::input::{InputEvent, TextareaState},
    *,
};
use std::{sync::Arc, time::Duration};

pub struct Changed;
pub struct OpenCollection(pub crate::ncm::Kind);
pub struct AccountView {
    client: Arc<Client>,
    accounts: data::Accounts,
    counts: data::Counts,
    popup_open: bool,
    popup_focus: FocusHandle,
    popup_restore: Option<FocusHandle>,
    trigger_bounds: crate::popup::TriggerBounds,
    logout_confirm: bool,
    logout_focus: FocusHandle,
    open: bool,
    manual: bool,
    busy: bool,
    accounts_dirty: bool,
    status: &'static str,
    error: Option<crate::i18n::Message>,
    key: Option<sumi_app::application::accounts::login::QrLoginChallenge>,
    image: Option<Arc<RenderImage>>,
    input: Entity<TextareaState>,
    window: AnyWindowHandle,
    focus: FocusHandle,
    manual_focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
    lane: LatestRequest<data::Job>,
    cancelled: sumi_app::application::jobs::Cancellation,
    work: Option<Task<()>>,
    timer: Option<Task<()>>,
    _input: Subscription,
    _covers: Task<()>,
    _accounts: Task<()>,
    _locale: Subscription,
}
impl EventEmitter<Changed> for AccountView {}
impl EventEmitter<OpenCollection> for AccountView {}
impl AccountView {
    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_surfaces(&self) -> (bool, bool) {
        (self.open, self.popup_open)
    }

    #[cfg(all(windows, feature = "native-probe"))]
    pub(crate) fn probe_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open && self.active_user_id().is_none() && !self.open {
            self.open(window, cx);
        } else if !open && self.open {
            self.close(window, cx);
        } else if self.active_user_id().is_some() && self.popup_open != open {
            self.toggle_popup(window, cx);
        }
    }

    pub fn new(client: Arc<Client>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .rows(4)
                .placeholder(crate::tr!("account.cookie_prompt"))
        });
        let subscription = cx.subscribe(&input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let updates = client.updates.subscribe(crate::updates::COVERS);
        let covers = cx.spawn(async move |this, cx| {
            while updates.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        if data::active(&this.accounts)
                            .and_then(|a| a.avatar_url.as_ref())
                            .is_some()
                        {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let account_changes = client.updates.subscribe(crate::updates::ACCOUNTS);
        let accounts_task = cx.spawn(async move |this, cx| {
            while account_changes.recv().await.is_ok() {
                if this
                    .update(cx, |this, cx| {
                        this.accounts_dirty = true;
                        this.refresh_accounts(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        cx.on_release(|this, cx| {
            this.cancelled.cancel();
            if let Some(image) = this.image.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let mut locale = cx.global::<crate::preferences::Preferences>().locale;
        let mut this = Self {
            client,
            accounts: data::Accounts {
                revision: 0,
                accounts: Vec::new(),
                active_user_id: None,
            },
            counts: data::Counts::default(),
            popup_open: false,
            popup_focus: cx.focus_handle(),
            popup_restore: None,
            trigger_bounds: Default::default(),
            logout_confirm: false,
            logout_focus: cx.focus_handle(),
            open: false,
            manual: false,
            busy: false,
            accounts_dirty: false,
            status: "account.scan_qr",
            error: None,
            key: None,
            image: None,
            input,
            window: window.window_handle(),
            focus: cx.focus_handle(),
            manual_focus: cx.focus_handle(),
            restore_focus: None,
            lane: LatestRequest::default(),
            cancelled: data::cancellation(),
            work: None,
            timer: None,
            _input: subscription,
            _covers: covers,
            _accounts: accounts_task,
            _locale: cx.observe_global_in::<crate::preferences::Preferences>(
                window,
                move |this, window, cx| {
                    let next = cx.global::<crate::preferences::Preferences>().locale;
                    if locale == next {
                        return;
                    }
                    locale = next;
                    this.input.update(cx, |input, cx| {
                        input.set_placeholder(crate::tr!("account.cookie_prompt"), window, cx)
                    });
                    cx.notify();
                },
            ),
        };
        this.request(data::Job::Accounts, cx);
        this
    }
    pub fn label(&self) -> String {
        data::active(&self.accounts)
            .and_then(|a| a.nickname.clone())
            .map(|name| crate::tf!("account.current", name = name))
            .unwrap_or_else(|| crate::tr!("account.current_account_signed_out").into())
    }
    pub fn active_user_id(&self) -> Option<u64> {
        data::active_user_id(&self.accounts)
    }
    pub fn revision(&self) -> u64 {
        self.accounts.revision
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_focus = window.focused(cx);
        self.open = true;
        self.manual = false;
        self.error = None;
        window.focus(&self.focus, cx);
        self.request(data::Job::Accounts, cx);
    }
    fn stop(&mut self) {
        self.cancelled.cancel();
        self.lane.invalidate();
        self.timer = None;
        self.busy = false;
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop();
        self.open = false;
        self.manual = false;
        self.key = None;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        if let Some(image) = self.image.take() {
            cx.drop_image(image, Some(window));
        }
        if let Some(focus) = self.restore_focus.take() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }
    fn manual(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.stop();
        self.manual = open;
        self.error = None;
        if open {
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
        } else {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            window.focus(&self.focus, cx);
            self.request(data::Job::Create, cx);
        }
        cx.notify();
    }
    fn login(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let cookie = self.input.read(cx).value().to_string();
        if cookie.trim().is_empty() {
            self.error = Some(crate::tm!("account.enter_cookie"));
            cx.notify();
            return;
        }
        self.request(data::Job::Login(cookie), cx);
    }
    fn request(&mut self, job: data::Job, cx: &mut Context<Self>) {
        self.cancelled.cancel();
        self.cancelled = data::cancellation();
        self.timer = None;
        self.busy = true;
        self.error = None;
        self.lane.replace(job);
        self.pump(cx);
        cx.notify();
    }
    // A domain notification must not cancel login or replace a user action.
    // Keep one dirty bit until the ordered lane becomes idle.
    fn refresh_accounts(&mut self, cx: &mut Context<Self>) {
        if !self.accounts_dirty || self.busy || self.work.is_some() {
            return;
        }
        self.accounts_dirty = false;
        self.cancelled = data::cancellation();
        self.lane.replace(data::Job::Accounts);
        self.pump(cx);
    }
    fn pump(&mut self, cx: &mut Context<Self>) {
        let Some((generation, job)) = self.lane.start() else {
            return;
        };
        let app = self.client.services.clone();
        let cancelled = self.cancelled.clone();
        let window = self.window;
        let work = cx.background_executor().spawn(async move {
            data::run(&app, job, &cancelled)
                .await
                .map_err(|error| crate::i18n::error(&error))
        });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.work = None;
                    if this.lane.finish(generation) {
                        this.busy = false;
                        match result {
                            Ok(data::Outcome::Accounts(accounts)) => {
                                if this.accounts.active_user_id != accounts.active_user_id {
                                    this.counts = data::Counts::default();
                                }
                                this.accounts = accounts;
                                this.client.online_likes.set_account(this.active_user_id());
                                if data::active(&this.accounts).is_none() {
                                    this.popup_open = false;
                                }
                                cx.emit(Changed);
                                if this.open
                                    && !this.manual
                                    && this.key.is_none()
                                    && data::active(&this.accounts).is_none()
                                {
                                    this.request(data::Job::Create, cx);
                                }
                            }
                            Ok(data::Outcome::Summary { user, counts }) => {
                                if this.active_user_id() == Some(user) {
                                    this.counts = counts;
                                }
                            }
                            Ok(data::Outcome::SignedIn(accounts)) => {
                                this.accounts = accounts;
                                this.client.online_likes.set_account(this.active_user_id());
                                cx.emit(Changed);
                                crate::feedback::show(crate::tm!("account.signed_in"), false, cx);
                                this.close(window, cx);
                            }
                            Ok(data::Outcome::Created { key, image }) => {
                                if let Some(old) =
                                    this.image.replace(crate::image_decode::render_image(image))
                                {
                                    cx.drop_image(old, Some(window));
                                }
                                this.key = Some(key);
                                this.status = "account.scan_qr";
                                this.poll(cx);
                            }
                            Ok(data::Outcome::Waiting) => {
                                this.status = "account.scan_qr";
                                this.poll(cx);
                            }
                            Ok(data::Outcome::Scanned) => {
                                this.status = "account.confirm_on_phone";
                                this.poll(cx);
                            }
                            Ok(data::Outcome::Expired) => {
                                this.key = None;
                                this.status = "account.qr_expired";
                            }
                            Ok(data::Outcome::Cancelled) => {}
                            Err(error) => {
                                this.key = None;
                                if !this.open {
                                    crate::feedback::show(error.clone(), true, cx);
                                }
                                this.error = Some(error.clone());
                            }
                        }
                        cx.notify();
                    }
                    this.pump(cx);
                    this.refresh_accounts(cx);
                })
            });
        }));
    }
    fn poll(&mut self, cx: &mut Context<Self>) {
        if !self.open || self.manual {
            return;
        }
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| {
                this.timer = None;
                if this.open
                    && !this.manual
                    && let Some(key) = this.key.clone()
                {
                    this.request(data::Job::Poll(key), cx);
                }
            });
        }));
    }
}

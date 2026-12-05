mod data;
mod popup;
#[cfg(test)]
mod tests;
mod trigger;
mod view;
#[cfg(windows)]
mod web_login;
use crate::{latest_request::LatestRequest, modal::FocusRestore, service_adapter::Client};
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
    popup_restore: FocusRestore,
    trigger_bounds: crate::popup::TriggerBounds,
    logout_confirm: bool,
    logout_focus: FocusHandle,
    open: bool,
    manual: bool,
    busy: bool,
    accounts_dirty: bool,
    status: &'static str,
    error: Option<crate::i18n::Message>,
    key: Option<sumi_application::application::accounts::login::QrLoginChallenge>,
    image: Option<Arc<RenderImage>>,
    input: Entity<TextareaState>,
    window: AnyWindowHandle,
    focus: FocusHandle,
    manual_focus: FocusHandle,
    restore_focus: FocusRestore,
    lane: LatestRequest<data::Job>,
    cancelled: sumi_application::application::jobs::Cancellation,
    work: Option<Task<()>>,
    timer: Option<Task<()>>,
    session_check: Option<Task<()>>,
    #[cfg(windows)]
    web_login: Option<web_login::LoginWindow>,
    _input: Subscription,
    _covers: Task<()>,
    _accounts: Task<()>,
    _session_timer: Task<()>,
    _activation: Subscription,
    _locale: Subscription,
}
impl EventEmitter<Changed> for AccountView {}
impl EventEmitter<OpenCollection> for AccountView {}
impl AccountView {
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
        let covers = crate::updates::observe(updates, cx, |this, cx| {
            if data::active(&this.accounts)
                .and_then(|a| a.avatar_url.as_ref())
                .is_some()
            {
                cx.notify();
            }
        });
        let account_changes = client.updates.subscribe(crate::updates::ACCOUNTS);
        let accounts_task = crate::updates::observe(account_changes, cx, |this, cx| {
            this.accounts_dirty = true;
            this.refresh_accounts(cx);
        });
        let window_handle = window.window_handle();
        let session_timer = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(5 * 60))
                    .await;
                if window_handle
                    .update(cx, |_, window, cx| {
                        if window.is_window_active() {
                            let _ = this.update(cx, |this, cx| this.validate_session(cx));
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.validate_session(cx);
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
            popup_restore: FocusRestore::default(),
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
            restore_focus: FocusRestore::default(),
            lane: LatestRequest::default(),
            cancelled: data::cancellation(),
            work: None,
            timer: None,
            session_check: None,
            #[cfg(windows)]
            web_login: None,
            _input: subscription,
            _covers: covers,
            _accounts: accounts_task,
            _session_timer: session_timer,
            _activation: activation,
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
        this.validate_session(cx);
        this
    }

    fn validate_session(&mut self, cx: &mut Context<Self>) {
        if self.session_check.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx
            .background_executor()
            .spawn(async move { app.accounts().refresh()?.result().await });
        self.session_check = Some(cx.spawn(async move |this, cx| {
            if let Err(error) = work.await {
                log::debug!("NetEase session validation deferred: {error}");
            }
            let _ = this.update(cx, |this, _| this.session_check = None);
        }));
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
    fn apply_accounts(&mut self, accounts: data::Accounts, cx: &mut Context<Self>) {
        if self.accounts.revision != accounts.revision
            || self.accounts.active_user_id != accounts.active_user_id
        {
            self.counts = data::Counts::default();
        }
        self.accounts = accounts;
        self.client.online_likes.set_account(
            sumi_application::application::ncm::types::NcmAccountIdentity {
                user_id: self.active_user_id(),
                revision: self.revision(),
            },
        );
        cx.emit(Changed);
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.restore_focus.capture(window, cx);
        self.open = true;
        self.manual = false;
        self.error = None;
        window.focus(&self.focus, cx);
        self.request(data::Job::Accounts, cx);
    }
    fn stop(&mut self, _cx: &mut App) {
        self.cancelled.cancel();
        self.lane.invalidate();
        self.timer = None;
        self.busy = false;
        #[cfg(windows)]
        if let Some(login) = self.web_login.take() {
            login.close(_cx);
        }
    }
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
        self.open = false;
        self.manual = false;
        self.key = None;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        if let Some(image) = self.image.take() {
            cx.drop_image(image, Some(window));
        }
        self.restore_focus.restore_if(
            self.focus.contains_focused(window, cx)
                || self.manual_focus.contains_focused(window, cx),
            window,
            cx,
        );
        cx.notify();
    }
    fn manual(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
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
                                this.apply_accounts(accounts, cx);
                                let signed_in = data::active(&this.accounts).is_some();
                                if !signed_in {
                                    this.popup_open = false;
                                }
                                if this.open && signed_in {
                                    this.close(window, cx);
                                } else if this.open
                                    && !this.manual
                                    && !this.web_login_open()
                                    && this.key.is_none()
                                {
                                    this.request(data::Job::Create, cx);
                                }
                            }
                            Ok(data::Outcome::Summary { account, counts }) => {
                                if this.active_user_id() == Some(account.0)
                                    && this.revision() == account.1
                                {
                                    this.counts = counts;
                                }
                            }
                            Ok(data::Outcome::SignedIn(accounts)) => {
                                this.apply_accounts(accounts, cx);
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
                                if this.open && !this.manual {
                                    this.request(data::Job::Create, cx);
                                }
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

    fn web_login_open(&self) -> bool {
        #[cfg(windows)]
        return self.web_login.is_some();
        #[cfg(not(windows))]
        false
    }
}

#[cfg(all(windows, feature = "native-probe"))]
pub(crate) mod probe;

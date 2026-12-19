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
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use sumi_application::{
    app_database::{AccountProvider, ProviderAccountSummary, StoredProviderAccounts},
    application::provider_accounts::KugouAccountEdition,
};

pub struct Changed;
pub struct OpenCollection(pub crate::ncm::Kind);
pub struct AccountView {
    client: Arc<Client>,
    accounts: data::Accounts,
    kugou: Option<StoredProviderAccounts>,
    qq: Option<StoredProviderAccounts>,
    platform: data::AccountPlatform,
    panel_entered: Instant,
    kugou_edition: KugouAccountEdition,
    relogin_qr: bool,
    counts: data::Counts,
    popup_open: bool,
    popup_focus: FocusHandle,
    popup_restore: FocusRestore,
    trigger_bounds: crate::popup::TriggerBounds,
    logout_confirm: Option<data::AccountPlatform>,
    logout_focus: FocusHandle,
    open: bool,
    manual: bool,
    busy: bool,
    accounts_dirty: bool,
    status: &'static str,
    error: Option<crate::i18n::Message>,
    key: Option<data::QrChallenge>,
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
        let account_changes = client
            .updates
            .subscribe(crate::updates::ACCOUNTS | crate::updates::PROVIDERS);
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
            kugou: None,
            qq: None,
            platform: data::AccountPlatform::Ncm,
            panel_entered: Instant::now(),
            kugou_edition: KugouAccountEdition::Lite,
            relogin_qr: false,
            counts: data::Counts::default(),
            popup_open: false,
            popup_focus: cx.focus_handle(),
            popup_restore: FocusRestore::default(),
            trigger_bounds: Default::default(),
            logout_confirm: None,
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
        if let Some(name) = data::active(&self.accounts).and_then(|a| a.nickname.clone()) {
            return crate::tf!("account.current", name = name);
        }
        for provider in [AccountProvider::Kugou, AccountProvider::Qq] {
            if let Some(account) = self.active_provider_summary(provider) {
                let name = account
                    .nickname
                    .clone()
                    .unwrap_or_else(|| account.account_id.clone());
                return crate::tf!("account.current", name = name);
            }
        }
        crate::tr!("account.current_account_signed_out").into()
    }
    pub fn active_user_id(&self) -> Option<u64> {
        data::active_user_id(&self.accounts)
    }
    pub fn revision(&self) -> u64 {
        self.accounts.revision
    }
    pub(super) fn active_provider_summary(
        &self,
        provider: AccountProvider,
    ) -> Option<&ProviderAccountSummary> {
        match provider {
            AccountProvider::Kugou => self.kugou.as_ref().and_then(data::active_provider),
            AccountProvider::Qq => self.qq.as_ref().and_then(data::active_provider),
        }
    }
    pub(super) fn platform_signed_in(&self, platform: data::AccountPlatform) -> bool {
        match platform {
            data::AccountPlatform::Ncm => data::active(&self.accounts).is_some(),
            data::AccountPlatform::Kugou => self
                .active_provider_summary(AccountProvider::Kugou)
                .is_some(),
            data::AccountPlatform::Qq => {
                self.active_provider_summary(AccountProvider::Qq).is_some()
            }
        }
    }
    pub(super) fn primary_signed_in_platform(&self) -> Option<data::AccountPlatform> {
        data::AccountPlatform::ALL
            .into_iter()
            .find(|platform| self.platform_signed_in(*platform))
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
    fn apply_provider_snapshot(&mut self, snapshot: StoredProviderAccounts) {
        match snapshot.provider {
            AccountProvider::Kugou => {
                if let Some(active) = data::active_provider(&snapshot)
                    && let Some(edition) = KugouAccountEdition::parse(&active.edition)
                {
                    self.kugou_edition = edition;
                }
                self.kugou = Some(snapshot);
            }
            AccountProvider::Qq => self.qq = Some(snapshot),
        }
    }
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_platform(self.platform, false, window, cx);
    }
    pub(super) fn open_platform(
        &mut self,
        platform: data::AccountPlatform,
        manual: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restore_focus.capture(window, cx);
        self.stop(cx);
        self.platform = platform;
        self.panel_entered = Instant::now();
        self.open = true;
        self.manual = manual;
        self.relogin_qr = self.platform_signed_in(platform);
        self.key = None;
        self.error = None;
        self.status = "account.scan_qr";
        if let Some(image) = self.image.take() {
            cx.drop_image(image, Some(window));
        }
        if manual {
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
            cx.notify();
        } else {
            window.focus(&self.focus, cx);
            self.request(data::Job::Accounts, cx);
        }
    }
    pub(super) fn select_platform(
        &mut self,
        platform: data::AccountPlatform,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.platform == platform {
            return;
        }
        self.platform = platform;
        self.panel_entered = Instant::now();
        self.error = None;
        if self.open {
            self.stop(cx);
            self.relogin_qr = false;
            self.key = None;
            self.status = "account.scan_qr";
            if let Some(image) = self.image.take() {
                cx.drop_image(image, Some(window));
            }
            if !self.manual && !self.platform_signed_in(platform) {
                self.request_qr(cx);
                return;
            }
        } else if self.popup_open
            && platform == data::AccountPlatform::Ncm
            && let Some(user) = self.active_user_id()
        {
            self.request(data::Job::Summary((user, self.revision())), cx);
            return;
        }
        cx.notify();
    }
    pub(super) fn toggle_kugou_edition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.kugou_edition = match self.kugou_edition {
            KugouAccountEdition::Lite => KugouAccountEdition::Standard,
            KugouAccountEdition::Standard => KugouAccountEdition::Lite,
        };
        if self.platform == data::AccountPlatform::Kugou
            && self.open
            && !self.manual
            && (!self.platform_signed_in(data::AccountPlatform::Kugou) || self.relogin_qr)
        {
            self.stop(cx);
            self.key = None;
            if let Some(image) = self.image.take() {
                cx.drop_image(image, Some(window));
            }
            self.request_qr(cx);
        } else {
            cx.notify();
        }
    }
    pub(super) fn begin_relogin_qr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
        self.relogin_qr = true;
        self.panel_entered = Instant::now();
        self.key = None;
        self.error = None;
        if let Some(image) = self.image.take() {
            cx.drop_image(image, Some(window));
        }
        self.request_qr(cx);
    }
    pub(super) fn request_qr(&mut self, cx: &mut Context<Self>) {
        self.request(
            data::Job::Create {
                platform: self.platform,
                kugou_edition: self.kugou_edition,
            },
            cx,
        );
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
        self.relogin_qr = false;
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
            if !self.platform_signed_in(self.platform) || self.relogin_qr {
                self.request_qr(cx);
            }
        }
        cx.notify();
    }
    fn login(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let raw = self.input.read(cx).value().to_string();
        if raw.trim().is_empty() {
            self.error = Some(crate::tm!("account.enter_cookie"));
            cx.notify();
            return;
        }
        self.request(
            data::Job::Login {
                platform: self.platform,
                kugou_edition: self.kugou_edition,
                raw,
            },
            cx,
        );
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
                            Ok(data::Outcome::Accounts { ncm, providers }) => {
                                this.apply_accounts(ncm, cx);
                                for snap in providers {
                                    this.apply_provider_snapshot(snap);
                                }
                                if this.primary_signed_in_platform().is_none() {
                                    this.popup_open = false;
                                }
                                if this.open
                                    && !this.manual
                                    && !this.web_login_open()
                                    && this.key.is_none()
                                    && (!this.platform_signed_in(this.platform) || this.relogin_qr)
                                {
                                    this.request_qr(cx);
                                }
                            }
                            Ok(data::Outcome::Summary { account, counts }) => {
                                if this.active_user_id() == Some(account.0)
                                    && this.revision() == account.1
                                {
                                    this.counts = counts;
                                }
                            }
                            Ok(data::Outcome::SignedInNcm(accounts)) => {
                                this.apply_accounts(accounts, cx);
                                crate::feedback::show(crate::tm!("account.signed_in"), false, cx);
                                this.close(window, cx);
                            }
                            Ok(data::Outcome::SignedInProvider(snapshot)) => {
                                this.apply_provider_snapshot(snapshot);
                                crate::feedback::show(crate::tm!("account.signed_in"), false, cx);
                                this.close(window, cx);
                            }
                            Ok(data::Outcome::ProviderUpdated {
                                snapshot,
                                refreshed,
                            }) => {
                                this.apply_provider_snapshot(snapshot);
                                if this.primary_signed_in_platform().is_none() {
                                    this.popup_open = false;
                                }
                                if refreshed {
                                    crate::feedback::show(
                                        crate::tm!("account.provider_session_refreshed"),
                                        false,
                                        cx,
                                    );
                                } else if this.open
                                    && !this.manual
                                    && !this.platform_signed_in(this.platform)
                                {
                                    this.request_qr(cx);
                                }
                            }
                            Ok(data::Outcome::Created { key, image }) => {
                                if key.platform() == this.platform {
                                    if let Some(old) =
                                        this.image.replace(crate::image_decode::render_image(image))
                                    {
                                        cx.drop_image(old, Some(window));
                                    }
                                    this.key = Some(key);
                                    this.status = "account.scan_qr";
                                    this.poll(cx);
                                }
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
                                    this.request_qr(cx);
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
        let delay = match self.platform {
            data::AccountPlatform::Ncm => Duration::from_secs(1),
            data::AccountPlatform::Kugou | data::AccountPlatform::Qq => Duration::from_secs(2),
        };
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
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

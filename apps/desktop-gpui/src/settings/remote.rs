//! Confirmed service settings with one request lane per domain. Reopening while
//! saving coalesces a refresh; failures retain the last confirmed values.
use crate::client::{Client, Command};
use anyhow::Result;
use gpui_kit::{Context, Task};
use std::future::Future;
use std::sync::Arc;
use sumi_app::application::AppServices;

pub(crate) trait Configuration: Clone + Send + 'static {
    type Change: Send + 'static;
    const TOPIC: u16;
    fn load(app: &AppServices) -> impl Future<Output = Result<Self>> + Send;
    fn commit(
        &self,
        app: &AppServices,
        change: Self::Change,
    ) -> impl Future<Output = Result<Self>> + Send;
}

pub(crate) struct Remote<T: Configuration> {
    client: Arc<Client>,
    pub value: Option<T>,
    pub error: Option<crate::i18n::Message>,
    request: Option<Task<()>>,
    refresh_pending: bool,
    subscription: Option<Task<()>>,
}
impl<T: Configuration> Remote<T> {
    pub fn new(client: Arc<Client>) -> Self {
        Self {
            client,
            value: None,
            error: None,
            request: None,
            refresh_pending: false,
            subscription: None,
        }
    }
    pub fn busy(&self) -> bool {
        self.request.is_some()
    }
    pub fn disabled(&self) -> bool {
        self.busy() || self.value.is_none() || self.error.is_some()
    }
    /// Stop observation without cancelling an already accepted mutation. Reopen
    /// calls refresh on the same lane, so a hidden dialog cannot duplicate work.
    pub fn suspend(&mut self) {
        self.subscription = None;
        self.refresh_pending = false;
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.subscription.is_none() {
            let updates = self.client.updates.subscribe(T::TOPIC);
            let _ = updates.try_recv();
            self.subscription = Some(cx.spawn(async move |this, cx| {
                while updates.recv().await.is_ok() {
                    if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        if self.busy() {
            self.refresh_pending = true;
            return;
        }
        self.refresh_pending = false;
        self.error = None;
        self.start(|app| async move { T::load(&app).await }, false, cx);
    }
    pub fn change(&mut self, change: T::Change, cx: &mut Context<Self>) {
        if self.disabled() {
            return;
        }
        let Some(value) = self.value.clone() else {
            return;
        };
        self.start(
            move |app| async move { value.commit(&app, change).await },
            true,
            cx,
        );
    }
    fn start<F: Future<Output = Result<T>> + Send + 'static>(
        &mut self,
        operation: impl FnOnce(AppServices) -> F + Send + 'static,
        mutation: bool,
        cx: &mut Context<Self>,
    ) {
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            operation(app)
                .await
                .map_err(|error| crate::i18n::error(&error))
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                match result {
                    Ok(value) => {
                        this.value = Some(value);
                        this.error = None;
                        if mutation {
                            this.client.send(Command::Refresh);
                        }
                    }
                    Err(error) => this.error = Some(error),
                }
                if this.refresh_pending {
                    this.refresh(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

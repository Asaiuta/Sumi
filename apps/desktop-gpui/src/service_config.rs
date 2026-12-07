//! Service-owned settings with a responsive draft and one ordered request lane.
mod state;

use crate::service_adapter::{Client, Command};
use anyhow::Result;
use gpui_kit::{Context, EventEmitter, Task};
use state::{Operation, State};
use std::future::Future;
use std::sync::Arc;
use sumi_application::application::AppServices;

/// Field assignments can show a draft; explicit actions wait for confirmation.
#[derive(Clone, Copy)]
pub(crate) enum EditMode {
    Confirmed,
    Draft,
}

pub(crate) trait Configuration: Clone + Send + 'static {
    type Change: Clone + Send + 'static;
    const TOPIC: u32;
    const EDIT_MODE: EditMode = EditMode::Confirmed;
    fn load(app: &AppServices) -> impl Future<Output = Result<Self>> + Send;
    fn commit(
        &self,
        app: &AppServices,
        change: Self::Change,
    ) -> impl Future<Output = Result<Self>> + Send;
    /// Project a field assignment for display without changing committed metadata.
    fn apply(&mut self, change: &Self::Change);
    /// Only unsent assignments to the same field may replace one another.
    /// Setter-only enums may use their discriminant; compound setters share one field.
    fn same_field(left: &Self::Change, right: &Self::Change) -> bool;
}

/// A mutation receipt is independent of any refresh queued after the write.
#[derive(Clone, Copy)]
pub(crate) enum CommitOutcome {
    Succeeded,
    Failed,
}

pub(crate) struct ServiceConfig<T: Configuration> {
    client: Arc<Client>,
    state: State<T>,
    request: Option<Task<()>>,
    subscription: Option<Task<()>>,
}
impl<T: Configuration> EventEmitter<CommitOutcome> for ServiceConfig<T> {}

impl<T: Configuration> ServiceConfig<T> {
    pub fn new(client: Arc<Client>) -> Self {
        Self {
            client,
            state: State::default(),
            request: None,
            subscription: None,
        }
    }
    pub fn value(&self) -> Option<&T> {
        self.state.value.as_ref()
    }
    pub fn error(&self) -> Option<&crate::i18n::Message> {
        self.state.error.as_ref()
    }
    pub fn busy(&self) -> bool {
        self.request.is_some()
    }
    pub fn disabled(&self) -> bool {
        self.state.disabled()
    }
    /// Stop observation without cancelling accepted writes or their pending draft.
    pub fn suspend(&mut self) {
        self.subscription = None;
        self.state.refresh_pending = false;
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.subscription.is_none() && T::TOPIC != 0 {
            let updates = self.client.updates.subscribe(T::TOPIC);
            let _ = updates.try_recv();
            self.subscription = Some(crate::updates::observe(updates, cx, Self::invalidate));
        }
        self.state.refresh_pending = true;
        self.run(cx);
    }
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        self.state.retry();
        self.refresh(cx);
    }
    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.state.refresh_pending = true;
        self.run(cx);
    }
    pub fn change(&mut self, change: T::Change, cx: &mut Context<Self>) {
        self.state.change(change);
        self.run(cx);
    }
    fn run(&mut self, cx: &mut Context<Self>) {
        let Some(operation) = self.state.next() else {
            cx.notify();
            return;
        };
        let mutation = matches!(&operation, Operation::Commit { .. });
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            match operation {
                Operation::Load => T::load(&app).await,
                Operation::Commit { base, change } => base.commit(&app, change).await,
            }
            .map_err(|error| crate::i18n::error(&error))
        });
        self.request = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.request = None;
                let committed = this.state.complete(result);
                if committed {
                    this.client.send(Command::Refresh);
                }
                if mutation {
                    cx.emit(if committed {
                        CommitOutcome::Succeeded
                    } else {
                        CommitOutcome::Failed
                    });
                }
                this.run(cx);
            });
        }));
        cx.notify();
    }
}

//! Saved WebDAV sources share one ordered request lane between settings and browsing.
pub mod editor;
pub mod view;
use crate::client::Client;
use anyhow::Result;
use gpui_kit::*;
use std::sync::Arc;
use sumi_app::application::{
    AppServices,
    webdav::{SaveSource, WebDavSourceRecord},
};
use sumi_app::webdav::DavEntry;
pub use view::MediaSourcesView;
#[cfg(test)]
mod tests;

pub enum Change {
    Save(SaveSource),
    Select(String),
    Delete(String),
}
pub enum Changed {
    Saved,
    Updated,
}
pub struct Sources {
    pub client: Arc<Client>,
    pub items: Vec<WebDavSourceRecord>,
    pub revision: u64,
    pub error: Option<crate::i18n::Message>,
    task: Option<Task<()>>,
    refresh_pending: bool,
    subscription: Option<Task<()>>,
}
impl EventEmitter<Changed> for Sources {}
impl Sources {
    pub fn new(client: Arc<Client>) -> Self {
        Self {
            client,
            items: Vec::new(),
            revision: 0,
            error: None,
            task: None,
            refresh_pending: false,
            subscription: None,
        }
    }
    pub fn busy(&self) -> bool {
        self.task.is_some()
    }
    pub fn current(&self) -> Option<&WebDavSourceRecord> {
        self.items.iter().find(|s| s.is_default)
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.subscription.is_none() {
            let updates = self.client.updates.subscribe(crate::updates::PROVIDERS);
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
        self.start(None, cx);
    }
    pub fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        if !self.busy() {
            self.start(Some(change), cx);
        }
    }
    fn start(&mut self, change: Option<Change>, cx: &mut Context<Self>) {
        self.error = None;
        let saved = matches!(&change, Some(Change::Save(_)));
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            update(&app, change)
                .await
                .map_err(|e| crate::i18n::error(&e))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                match result {
                    Ok(items) => {
                        this.items = items;
                        this.revision += 1;
                        cx.emit(if saved {
                            Changed::Saved
                        } else {
                            Changed::Updated
                        });
                    }
                    Err(error) => {
                        log::error!("Media source configuration failed: {error}");
                        this.error = Some(crate::tm!("media_sources.operation_failed"));
                    }
                }
                if std::mem::take(&mut this.refresh_pending) {
                    this.refresh(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
async fn update(app: &AppServices, change: Option<Change>) -> Result<Vec<WebDavSourceRecord>> {
    match change {
        Some(Change::Save(source)) => {
            app.webdav().save(source)?.result().await?;
        }
        Some(Change::Select(key)) => {
            app.webdav().set_default(key)?.result().await?;
        }
        Some(Change::Delete(key)) => {
            app.webdav().delete(key)?.result().await?;
        }
        None => {}
    }
    Ok(app.webdav().sources()?.result().await?)
}

async fn browse(app: &AppServices, source: &str, path: &str) -> Result<Vec<DavEntry>> {
    let result = app
        .webdav()
        .browse_source(source.into(), Some(path.into()))?
        .result()
        .await?;
    let mut entries = result.entries;
    entries.retain(|e| e.href.trim_end_matches('/') != path.trim_end_matches('/'));
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        })
    });
    Ok(entries)
}

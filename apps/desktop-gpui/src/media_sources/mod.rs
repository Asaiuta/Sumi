//! Saved WebDAV sources share one ordered request lane between settings and browsing.
pub mod editor;
pub mod view;
use crate::client::Client;
use anyhow::Result;
use gpui_kit::*;
use lyne_app::application::AppServices;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
pub use view::MediaSourcesView;
#[cfg(test)]
mod tests;

#[derive(Clone, Deserialize)]
pub struct Source {
    pub source_key: String,
    pub display_name: String,
    pub base_url: String,
    pub is_default: bool,
}
// Deliberately neither Debug nor persisted by the presentation store.
#[derive(Serialize)]
pub struct Draft {
    pub source_key: String,
    pub display_name: String,
    pub base_url: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub is_default: bool,
}
pub enum Change {
    Save(Draft),
    Select(String),
    Delete(String),
}
pub enum Changed {
    Saved,
    Updated,
}
pub struct Sources {
    pub client: Arc<Client>,
    pub items: Vec<Source>,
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
    pub fn current(&self) -> Option<&Source> {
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
async fn update(app: &AppServices, change: Option<Change>) -> Result<Vec<Source>> {
    match change {
        Some(Change::Save(draft)) => {
            app.webdav()
                .save(lyne_app::application::webdav::SaveSource {
                    source_key: draft.source_key,
                    display_name: Some(draft.display_name),
                    base_url: draft.base_url,
                    username: draft.username,
                    password: draft.password,
                    make_default: draft.is_default,
                })?
                .result()
                .await?;
        }
        Some(Change::Select(key)) => {
            app.webdav().set_default(key)?.result().await?;
        }
        Some(Change::Delete(key)) => {
            app.webdav().delete(key)?.result().await?;
        }
        None => {}
    }
    Ok(app
        .webdav()
        .sources()?
        .result()
        .await?
        .into_iter()
        .map(|s| Source {
            source_key: s.source_key,
            display_name: s.display_name,
            base_url: s.base_url,
            is_default: s.is_default,
        })
        .collect())
}

#[derive(Clone, Deserialize)]
struct Entry {
    href: String,
    display_name: String,
    is_dir: bool,
    content_length: Option<u64>,
    url: String,
}
async fn browse(app: &AppServices, source: &str, path: &str) -> Result<Vec<Entry>> {
    let result = app
        .webdav()
        .browse_source(source.into(), Some(path.into()))?
        .result()
        .await?;
    let mut entries: Vec<_> = result
        .entries
        .into_iter()
        .map(|e| Entry {
            href: e.href,
            display_name: e.display_name,
            is_dir: e.is_dir,
            content_length: e.content_length,
            url: e.url,
        })
        .collect();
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

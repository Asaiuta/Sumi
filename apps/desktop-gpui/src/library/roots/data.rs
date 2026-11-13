//! Thin local-root adapter: application services remain the mutation/scan owner.
use anyhow::{Result, bail};
use lyne_app::{
    app_database::LibraryRootRecord,
    application::{
        AppServices,
        analysis::{
            library::LibraryScanRequest,
            tasks::{LibraryScanProgress, TaskKind, TaskRecord, TaskResult},
        },
    },
};

#[derive(Default)]
pub(super) struct Snapshot {
    pub roots: Vec<LibraryRootRecord>,
    pub tasks: Vec<TaskRecord>,
}
impl Snapshot {
    /// Latest admitted scan for one root: identity comes from the typed progress
    /// record, never from the display path or row order.
    pub fn task(&self, root_id: i64) -> Option<&TaskRecord> {
        self.tasks
            .iter()
            .filter(|task| {
                task.task_type == TaskKind::LibraryScan
                    && matches!(&task.result, Some(TaskResult::Library(progress)) if progress.root_id == root_id)
            })
            .max_by_key(|task| task.task_id)
    }

    pub fn progress(&self, root_id: i64) -> Option<&LibraryScanProgress> {
        match self.task(root_id)?.result.as_ref()? {
            TaskResult::Library(progress) => Some(progress),
            TaskResult::Loudness(_) => None,
        }
    }

    /// True while the application still owns work for this root. Terminal task
    /// status alone is not enough: a cancelled owner keeps the root scanning until
    /// it actually exits, so destructive actions stay locked until then.
    pub fn scanning(&self, root: &LibraryRootRecord) -> bool {
        root.scan_status == "scanning"
            || self
                .task(root.root_id)
                .is_some_and(|task| !task.status.is_terminal())
    }
}

pub(super) enum Action {
    Add(String),
    Rescan(i64),
    Remove(i64),
    Cancel(i64),
}

pub(super) async fn perform(app: &AppServices, action: Option<Action>) -> Result<Snapshot> {
    if let Some(action) = action {
        match action {
            Action::Add(path) => {
                // A local directory picker must never become a remote-source adapter.
                if path.contains("://") || path.trim().is_empty() {
                    bail!("请选择本地音乐目录");
                }
                app.analysis()
                    .scan_library(LibraryScanRequest {
                        path,
                        display_name: None,
                        source_key: None,
                    })?
                    .result()
                    .await?;
            }
            Action::Rescan(id) => {
                let root = local_root(app, id).await?;
                app.analysis()
                    .scan_library(LibraryScanRequest {
                        path: root.source_path,
                        display_name: Some(root.display_name),
                        source_key: None,
                    })?
                    .result()
                    .await?;
            }
            Action::Remove(id) => {
                local_root(app, id).await?;
                app.library().delete_root(id)?.result().await?;
            }
            Action::Cancel(id) => {
                local_root(app, id).await?;
                let tasks = app
                    .analysis()
                    .tasks(Some(TaskKind::LibraryScan), 500)?
                    .result()
                    .await?;
                let snapshot = Snapshot {
                    roots: Vec::new(),
                    tasks,
                };
                let Some(task) = snapshot.task(id).filter(|task| !task.status.is_terminal()) else {
                    bail!("目录扫描已结束，请刷新后重试");
                };
                app.analysis()
                    .cancel(task.task_id, TaskKind::LibraryScan)?
                    .result()
                    .await?;
            }
        }
    }
    let roots = app.library().roots()?;
    let tasks = app.analysis().tasks(Some(TaskKind::LibraryScan), 500)?;
    let (mut roots, tasks) = tokio::try_join!(roots.result(), tasks.result())?;
    roots.retain(|root| root.source_kind == "local");
    Ok(Snapshot { roots, tasks })
}

async fn local_root(app: &AppServices, id: i64) -> Result<LibraryRootRecord> {
    app.library()
        .roots()?
        .result()
        .await?
        .into_iter()
        .find(|root| root.root_id == id && root.source_kind == "local")
        .ok_or_else(|| anyhow::anyhow!("本地目录不存在，请刷新后重试"))
}

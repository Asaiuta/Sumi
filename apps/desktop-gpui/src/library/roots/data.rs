//! Thin root adapter: application services remain the mutation/scan owner.
use anyhow::{Result, bail};
use sumi_application::{
    app_database::{LibraryRootRecord, LibraryRootScanStatus},
    application::{
        AppServices,
        analysis::{
            library::{LibraryScanMode, LibraryScanRequest},
            tasks::{LibraryScanProgress, TaskKind, TaskRecord, TaskResult},
        },
    },
    cue_sheet::CueTextEncoding,
};

#[derive(Default)]
pub(super) struct Snapshot {
    pub roots: Vec<LibraryRootRecord>,
    pub tasks: Vec<TaskRecord>,
    pub failures: Vec<String>,
    pub settings: sumi_application::application::library::LibraryScanSettings,
}
impl Snapshot {
    pub fn cancellable(&self, root_id: i64) -> bool {
        self.tasks.iter().any(|task| {
            task.task_type == TaskKind::LibraryScan
                && !task.status.is_terminal()
                && matches!(&task.result, Some(TaskResult::Library(p)) if p.root_id == root_id)
        })
    }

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
        root.scan_status == LibraryRootScanStatus::Scanning
            || self
                .task(root.root_id)
                .is_some_and(|task| !task.status.is_terminal())
    }
}

pub(super) enum Action {
    Add(Vec<String>),
    Rescan(i64, LibraryScanMode),
    CueEncoding(i64, CueTextEncoding),
    Settings(sumi_application::application::library::LibraryScanSettings),
    Remove(i64),
    Cancel(i64),
}

pub(super) async fn perform(app: &AppServices, action: Option<Action>) -> Result<Snapshot> {
    let mut failures = Vec::new();
    if let Some(action) = action {
        match action {
            Action::Add(paths) => {
                for path in paths {
                    let result = add_local(app, path.clone()).await;
                    if let Err(error) = result {
                        failures.push(format!("{path}：{error}"));
                    }
                }
            }
            Action::Rescan(id, mode) => {
                app.analysis().rescan_library(id, mode)?.result().await?;
            }
            Action::CueEncoding(id, encoding) => {
                app.library()
                    .set_cue_encoding(id, encoding)?
                    .result()
                    .await?;
                app.analysis()
                    .rescan_library(id, LibraryScanMode::Incremental)?
                    .result()
                    .await?;
            }
            Action::Settings(settings) => {
                app.library().save_scan_settings(settings)?.result().await?;
            }
            Action::Remove(id) => {
                root(app, id).await?;
                app.library().delete_root(id)?.result().await?;
            }
            Action::Cancel(id) => {
                root(app, id).await?;
                let mut tasks = app
                    .analysis()
                    .tasks(Some(TaskKind::LibraryScan), 500)?
                    .result()
                    .await?;
                tasks.sort_by_key(|task| std::cmp::Reverse(task.task_id));
                let mut canceled = false;
                // Retire the pending rerun before canceling the running owner.
                for task in tasks.iter().filter(|task| {
                    !task.status.is_terminal()
                        && matches!(&task.result, Some(TaskResult::Library(p)) if p.root_id == id)
                }) {
                    app.analysis()
                        .cancel(task.task_id, TaskKind::LibraryScan)?
                        .result()
                        .await?;
                    canceled = true;
                }
                if !canceled {
                    bail!(crate::tm!(
                        "library.the_scan_has_ended_refresh_and_try_again"
                    ));
                }
            }
        }
    }
    let roots = app.library().roots()?;
    let tasks = app.analysis().tasks(Some(TaskKind::LibraryScan), 500)?;
    let (roots, tasks) = tokio::try_join!(roots.result(), tasks.result())?;
    let settings = app.library().scan_settings()?.result().await?;
    Ok(Snapshot {
        roots,
        tasks,
        failures,
        settings,
    })
}

async fn root(app: &AppServices, id: i64) -> Result<LibraryRootRecord> {
    app.library()
        .roots()?
        .result()
        .await?
        .into_iter()
        .find(|root| root.root_id == id)
        .ok_or_else(|| {
            anyhow::anyhow!(crate::tm!(
                "library.the_folder_no_longer_exists_refresh_and_try_again"
            ))
        })
}

async fn add_local(app: &AppServices, path: String) -> Result<()> {
    if path.contains("://") || path.trim().is_empty() {
        bail!(crate::tm!("library.choose_a_local_music_folder"));
    }
    app.analysis()
        .scan_library(LibraryScanRequest {
            path,
            display_name: None,
            source_key: None,
            mode: LibraryScanMode::Incremental,
        })?
        .result()
        .await?;
    Ok(())
}

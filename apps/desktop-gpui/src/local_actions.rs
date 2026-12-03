//! Local destructive actions keep removal and disk deletion explicitly separate.
use sumi_application::application::AppServices;

pub fn enqueue_next<T: 'static>(
    app: AppServices,
    ids: Vec<String>,
    cx: &mut gpui_kit::Context<T>,
    complete: impl FnOnce(
        &mut T,
        Result<(), sumi_application::application::AppError>,
        &mut gpui_kit::Context<T>,
    ) + 'static,
) -> gpui_kit::Task<()> {
    let work = cx
        .background_executor()
        .spawn(async move { app.queue().insert_media_batch_next(ids)?.result().await });
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| complete(this, result, cx));
    })
}

#[derive(Clone)]
pub enum Operation {
    RemoveLibrary,
    RemovePlaylist(String),
    DeleteFiles,
}
pub struct Outcome {
    pub removed: Vec<String>,
    pub failures: Vec<String>,
}

pub async fn execute_and_refresh(
    client: &crate::service_adapter::Client,
    operation: Operation,
    targets: Vec<(String, String)>,
) -> Outcome {
    let outcome = execute(&client.services, operation, targets).await;
    client.send(crate::service_adapter::Command::Library);
    client.likes.refresh();
    outcome
}

pub async fn execute(
    app: &AppServices,
    operation: Operation,
    targets: Vec<(String, String)>,
) -> Outcome {
    let ids: Vec<_> = targets.iter().map(|(id, _)| id.clone()).collect();
    let result = match operation {
        Operation::RemoveLibrary => {
            async {
                app.library()
                    .delete_media(ids.clone())?
                    .result()
                    .await
                    .map(|_| ())
            }
            .await
        }
        Operation::RemovePlaylist(id) => {
            async {
                app.library()
                    .remove_playlist_items(id, ids.clone())?
                    .result()
                    .await
                    .map(|_| ())
            }
            .await
        }
        Operation::DeleteFiles => {
            let mut outcome = Outcome {
                removed: vec![],
                failures: vec![],
            };
            for (id, title) in targets {
                match async { app.library().delete_file(id.clone())?.result().await }.await {
                    Ok(_) => outcome.removed.push(id),
                    Err(error) => outcome.failures.push(format!("{title}: {error}")),
                }
            }
            return outcome;
        }
    };
    match result {
        Ok(()) => Outcome {
            removed: ids,
            failures: vec![],
        },
        Err(error) => Outcome {
            removed: vec![],
            failures: vec![crate::i18n::error(&error).to_string()],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Operation, execute};
    use sumi_application::{
        app_database::{AppDatabase, LibraryRootScanStatus, LibraryRootSourceKind},
        application::{AppOptions, AppRuntime},
    };
    #[test]
    fn removal_keeps_files_and_partial_delete_only_removes_successful_selection() {
        let directory =
            std::env::temp_dir().join(format!("sumi-list-actions-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&directory).unwrap();
        let options = AppOptions::in_directory(&directory);
        let music = directory.join("music");
        std::fs::create_dir(&music).unwrap();
        let files = [
            music.join("keep.wav"),
            music.join("delete.wav"),
            music.join("untouched.wav"),
        ];
        for file in &files {
            std::fs::write(file, b"owned deletion fixture").unwrap();
        }
        let (owner, services) = AppRuntime::start(options.clone()).unwrap();
        owner.shutdown().unwrap();
        drop(services);
        let db = AppDatabase::open(options.paths.app_db_path.clone()).unwrap();
        let root = db
            .upsert_library_root(
                None,
                &music.to_string_lossy(),
                LibraryRootSourceKind::Local,
                "fixture",
                LibraryRootScanStatus::Completed,
            )
            .unwrap();
        let ids: Vec<_> = files
            .iter()
            .map(|p| db.record_media_stub(&p.to_string_lossy()).unwrap())
            .collect();
        db.begin_library_scan_seen_set(9001).unwrap();
        db.mark_library_scan_seen_media_ids(9001, &ids).unwrap();
        db.finalize_library_root_scan(root, 9001, 1).unwrap();
        drop(db);
        let (owner, services) = AppRuntime::start(options).unwrap();
        services
            .queue()
            .enqueue_media(ids.clone())
            .unwrap()
            .blocking_result()
            .unwrap();
        let queue_ids = || {
            services
                .queue()
                .entries()
                .unwrap()
                .blocking_result()
                .unwrap()
                .into_iter()
                .map(|e| e.entry_id)
                .collect::<Vec<_>>()
        };
        let before = queue_ids();
        let revision = services.queue().revision().unwrap();
        services
            .queue()
            .insert_media_batch_next(vec![ids[2].clone()])
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(
            queue_ids(),
            before,
            "one selected existing song must not move or duplicate"
        );
        assert_eq!(services.queue().revision().unwrap(), revision);
        let removed = futures_lite::future::block_on(execute(
            &services,
            Operation::RemoveLibrary,
            vec![(ids[0].clone(), "keep".into())],
        ));
        assert!(removed.failures.is_empty());
        assert_eq!(removed.removed, [ids[0].clone()]);
        assert!(files[0].exists());
        let deleted = futures_lite::future::block_on(execute(
            &services,
            Operation::DeleteFiles,
            vec![
                (ids[1].clone(), "delete".into()),
                ("missing".into(), "missing".into()),
            ],
        ));
        assert_eq!(deleted.removed, [ids[1].clone()]);
        assert_eq!(deleted.failures.len(), 1);
        assert!(!files[1].exists());
        assert!(files[0].exists());
        assert!(files[2].exists());
        let catalog = services
            .library()
            .catalog()
            .unwrap()
            .blocking_result()
            .unwrap();
        assert_eq!(
            catalog
                .tracks
                .iter()
                .map(|t| t.media_id.as_str())
                .collect::<Vec<_>>(),
            [ids[2].as_str()]
        );
        owner.shutdown().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }
}

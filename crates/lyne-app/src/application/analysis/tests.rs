use super::{tasks::*, *};
use crate::application::{jobs::Cancellation, queue::QueueSource, AppOptions, AppRuntime};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn directory(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("lyne-analysis-{label}-{}", rand::random::<u64>()))
}

fn write_wave(path: &Path, seconds: u32) {
    // Local 440 Hz PCM; library scans intentionally skip untagged clips under 30 seconds.
    let frames = 48_000_u32 * seconds;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&48_000_u32.to_le_bytes());
    bytes.extend_from_slice(&96_000_u32.to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(frames * 2).to_le_bytes());
    for index in 0..frames {
        let sample =
            ((f64::from(index) * 440.0 * std::f64::consts::TAU / 48_000.0).sin() * 8192.0) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

fn wait_task(service: &AnalysisService, id: u64, kind: TaskKind) -> TaskRecord {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        let task = service.task(id, kind).unwrap().blocking_result().unwrap();
        if task.status.is_terminal() {
            return task;
        }
        assert!(Instant::now() < end, "task did not terminate: {task:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn library_scan_publishes_typed_completion_without_subscribers_and_survives_restart() {
    let dir = directory("library");
    let music = dir.join("music");
    std::fs::create_dir_all(&music).unwrap();
    let file = music.join("tone.wav");
    write_wave(&file, 31);
    let options = AppOptions::in_directory(dir.join("data"));
    let (owner, services) = AppRuntime::start(options.clone()).unwrap();
    let initial = services.subscribe().unwrap().initial;
    let started = services
        .analysis()
        .scan_library(LibraryScanRequest {
            path: music.to_string_lossy().into_owned(),
            display_name: None,
            source_key: None,
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    let task = wait_task(&services.analysis(), started.task_id, TaskKind::LibraryScan);
    assert_eq!(task.status, TaskStatus::Success, "{task:?}");
    let Some(TaskResult::Library(progress)) = task.result else {
        panic!("untyped result")
    };
    assert_eq!((progress.scanned_files, progress.indexed_files), (1, 1));
    let revision = services.subscribe().unwrap().initial;
    assert!(revision.analysis > initial.analysis && revision.catalog > initial.catalog);
    assert_eq!(
        services
            .library()
            .catalog()
            .unwrap()
            .blocking_result()
            .unwrap()
            .tracks
            .len(),
        1
    );
    owner.shutdown().unwrap();
    std::fs::remove_file(file).unwrap();
    let (owner, services) = AppRuntime::start(options).unwrap();
    let second = services
        .analysis()
        .scan_library(LibraryScanRequest {
            path: music.to_string_lossy().into_owned(),
            display_name: None,
            source_key: None,
        })
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(second.task_id > started.task_id);
    let task = wait_task(&services.analysis(), second.task_id, TaskKind::LibraryScan);
    assert_eq!(task.status, TaskStatus::Success, "{task:?}");
    let Some(TaskResult::Library(progress)) = task.result else {
        panic!("untyped result")
    };
    assert_eq!(progress.removed_files, 1);
    assert!(services
        .library()
        .catalog()
        .unwrap()
        .blocking_result()
        .unwrap()
        .tracks
        .is_empty());
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn loudness_service_analyzes_local_pcm_and_returns_persisted_typed_task() {
    let dir = directory("loudness");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("tone.wav");
    write_wave(&file, 2);
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(dir.join("data"))).unwrap();
    let source = QueueSource {
        path: file.to_string_lossy().into_owned(),
        source_key: None,
    };
    let fresh = services
        .analysis()
        .scan_loudness(source.clone(), Cancellation::default())
        .unwrap()
        .blocking_result()
        .unwrap();
    assert!(fresh.track_loudness.integrated_lufs.is_finite());
    assert!(matches!(fresh.source, AnalysisSource::Fresh));
    let started = services
        .analysis()
        .start_loudness(source.clone(), true)
        .unwrap()
        .blocking_result()
        .unwrap();
    let task = wait_task(
        &services.analysis(),
        started.task_id,
        TaskKind::ScanLoudness,
    );
    assert_eq!(task.status, TaskStatus::Success, "{task:?}");
    assert!(matches!(task.result, Some(TaskResult::Loudness(_))));
    let cancel = Cancellation::default();
    cancel.cancel();
    assert!(matches!(
        services
            .analysis()
            .scan_loudness(source, cancel)
            .unwrap()
            .blocking_result(),
        Err(AppError::Cancelled)
    ));
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cleanup_preserves_active_workers_and_cancel_cannot_be_overwritten_by_late_progress() {
    let dir = directory("retention");
    let mut options = AppOptions::in_directory(&dir);
    options.limits.scan_task_max_entries = 1;
    let (owner, services) = AppRuntime::start(options).unwrap();
    let state = services.state().unwrap();
    let mut tokens = Vec::new();
    let mut ids = Vec::new();
    for index in 0..4 {
        let token = AnalysisCancelToken::new();
        let started = tasks::create_task(
            &state,
            TaskKind::ScanLoudness,
            format!("fixture-{index}"),
            true,
            None,
            token.clone(),
        )
        .unwrap();
        tokens.push(token);
        ids.push(started.task_id);
    }
    assert!(matches!(
        services
            .analysis()
            .cancel(ids[0], TaskKind::LibraryScan)
            .unwrap()
            .blocking_result(),
        Err(AppError::NotFound(_))
    ));
    assert!(!tokens[0].is_cancelled());
    assert_eq!(
        services
            .analysis()
            .cancel(ids[0], TaskKind::ScanLoudness)
            .unwrap()
            .blocking_result()
            .unwrap(),
        CancelResult::Canceled
    );
    assert!(tokens[0].is_cancelled());
    tasks::cleanup(&state);
    assert_eq!(state.analysis.scan_tasks.lock().len(), 4);
    assert_eq!(state.analysis.scan_task_cancels.lock().len(), 4);
    tasks::update(&state, ids[0], TaskStatus::Success, None, None).unwrap();
    assert_eq!(
        tasks::read_task(&state, ids[0], TaskKind::ScanLoudness)
            .unwrap()
            .status,
        TaskStatus::Canceled
    );
    for id in ids {
        drop(tasks::TaskOwner::new(state.clone(), id));
    }
    assert!(state.analysis.scan_task_cancels.lock().is_empty());
    assert!(state.analysis.scan_tasks.lock().len() <= 1);
    drop(state);
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn startup_recovers_interrupted_tasks_and_sequence_outside_retained_window() {
    let dir = directory("recovery");
    let options = AppOptions::in_directory(&dir);
    let (owner, services) = AppRuntime::start(options.clone()).unwrap();
    let state = services.state().unwrap();
    state
        .app_db
        .upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
            task_id: 999,
            task_type: "scan_loudness",
            source_path: "fixture",
            status: "running",
            store_result: true,
            created_at_epoch_secs: 1,
            updated_at_epoch_secs: 1,
            result: None,
            error: None,
        })
        .unwrap();
    drop(state);
    owner.shutdown().unwrap();
    let (owner, services) = AppRuntime::start(options).unwrap();
    // Use a current timestamp because the DB intentionally expires old history.
    let state = services.state().unwrap();
    let now = crate::application::playback::now_epoch_secs();
    state
        .app_db
        .upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
            task_id: 999,
            task_type: "scan_loudness",
            source_path: "fixture",
            status: "running",
            store_result: true,
            created_at_epoch_secs: now,
            updated_at_epoch_secs: now,
            result: None,
            error: None,
        })
        .unwrap();
    drop(state);
    owner.shutdown().unwrap();
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let task = services
        .analysis()
        .task(999, TaskKind::ScanLoudness)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(task.status, TaskStatus::Canceled);
    let state = services.state().unwrap();
    let next = tasks::create_task(
        &state,
        TaskKind::ScanLoudness,
        "fixture-2".into(),
        false,
        None,
        AnalysisCancelToken::new(),
    )
    .unwrap();
    assert!(next.task_id > 999);
    drop(tasks::TaskOwner::new(state.clone(), next.task_id));
    drop(state);
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn terminal_persistence_failure_remains_visible_to_task_read_and_list() {
    let dir = directory("terminal-persistence");
    let (owner, services) = AppRuntime::start(AppOptions::in_directory(&dir)).unwrap();
    let state = services.state().unwrap();
    let task = create_task(
        &state,
        TaskKind::ScanLoudness,
        "fixture.wav".into(),
        true,
        None,
        AnalysisCancelToken::new(),
    )
    .unwrap();
    update(&state, task.task_id, TaskStatus::Running, None, None).unwrap();
    let connection = rusqlite::Connection::open(&state.runtime_paths.app_db_path).unwrap();
    connection.execute_batch("CREATE TRIGGER fail_task_terminal BEFORE UPDATE ON analysis_tasks WHEN NEW.status = 'success' BEGIN SELECT RAISE(FAIL, 'fixture terminal failure'); END;").unwrap();
    assert!(update(&state, task.task_id, TaskStatus::Success, None, None).is_err());
    let observed = services
        .analysis()
        .task(task.task_id, TaskKind::ScanLoudness)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(observed.status, TaskStatus::Success);
    assert!(observed.error.unwrap().contains("fixture terminal failure"));
    let listed = services
        .analysis()
        .tasks(None, 10)
        .unwrap()
        .blocking_result()
        .unwrap();
    assert_eq!(listed[0].status, TaskStatus::Success);
    drop(TaskOwner::new(state.clone(), task.task_id));
    assert!(!state
        .analysis
        .scan_task_cancels
        .lock()
        .contains_key(&task.task_id));
    drop(connection);
    drop(state);
    owner.shutdown().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

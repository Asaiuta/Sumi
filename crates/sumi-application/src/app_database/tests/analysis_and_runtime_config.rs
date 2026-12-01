use super::*;

#[test]
fn persists_analysis_tasks() {
    let db = AppDatabase::in_memory().unwrap();
    let result = serde_json::json!({ "integrated_lufs": -14.2 });

    db.upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
        task_id: 42,
        task_type: "scan_loudness",
        source_path: "D:/music/test.flac",
        status: "success",
        store_result: true,
        created_at_epoch_secs: 100,
        updated_at_epoch_secs: 101,
        result: Some(&result),
        error: None,
    })
    .unwrap();

    let stored = db.get_analysis_task(42).unwrap().unwrap();
    assert_eq!(stored.task_id, 42);
    assert_eq!(stored.status, "success");
    assert_eq!(stored.result.unwrap()["integrated_lufs"], -14.2);

    db.upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
        task_id: 43,
        task_type: "library_scan",
        source_path: "/library",
        status: "success",
        store_result: true,
        created_at_epoch_secs: 102,
        updated_at_epoch_secs: 103,
        result: Some(&serde_json::json!({ "indexed_files": 3 })),
        error: None,
    })
    .unwrap();
    let only_library_scans = db
        .recent_analysis_tasks_by_type(Some("library_scan"), 10)
        .unwrap();
    assert_eq!(only_library_scans.len(), 1);
    assert_eq!(only_library_scans[0].task_id, 43);
}

#[test]
fn analysis_task_database_failures_preserve_sqlite_sources() {
    let db = AppDatabase::in_memory().unwrap();
    db.conn
        .lock()
        .unwrap()
        .execute_batch("ALTER TABLE analysis_tasks RENAME TO broken_analysis_tasks")
        .unwrap();

    let error = db.get_analysis_task(42).unwrap_err();
    match error {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "read analysis task");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }

    let error = db
        .recent_analysis_tasks_by_type(Some("library_scan"), 10)
        .unwrap_err();
    match error {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "prepare filtered analysis tasks query");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }

    let error = db
        .upsert_analysis_task(crate::app_database::AnalysisTaskWrite {
            task_id: 42,
            task_type: "scan_loudness",
            source_path: "fixture",
            status: "queued",
            store_result: false,
            created_at_epoch_secs: 1,
            updated_at_epoch_secs: 1,
            result: None,
            error: None,
        })
        .unwrap_err();
    match error {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "persist analysis task");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }

    match db.recover_analysis_tasks().unwrap_err() {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "read analysis task sequence");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }
}

#[test]
fn runtime_config_reads_preserve_sqlite_sources_and_legacy_json_fallback() {
    let db = AppDatabase::in_memory().unwrap();
    assert!(db.get_device_config("active_output").unwrap().is_none());
    assert!(db.list_dsp_configs().unwrap().is_empty());

    db.conn
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO dsp_configs (config_key, payload_json, updated_at) VALUES (?1, ?2, ?3)",
            params!["legacy", "not valid JSON", 1_i64],
        )
        .unwrap();
    assert_eq!(
        db.list_dsp_configs().unwrap()[0].payload,
        serde_json::Value::Null
    );

    db.conn
        .lock()
        .unwrap()
        .execute_batch("ALTER TABLE device_configs RENAME TO broken_device_configs")
        .unwrap();
    match db.get_device_config("active_output").unwrap_err() {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "read device config");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }

    db.conn
        .lock()
        .unwrap()
        .execute_batch("ALTER TABLE dsp_configs RENAME TO broken_dsp_configs")
        .unwrap();
    match db.list_dsp_configs().unwrap_err() {
        DbError::Sqlite { context, source } => {
            assert_eq!(context, "prepare DSP configs query");
            assert!(matches!(
                source.as_ref(),
                rusqlite::Error::SqliteFailure(_, _)
            ));
        }
        other => panic!("expected source-bearing SQLite error, got {other:?}"),
    }
}

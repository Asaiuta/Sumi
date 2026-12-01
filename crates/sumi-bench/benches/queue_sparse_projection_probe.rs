use std::{
    hint::black_box,
    path::{Path, PathBuf},
    time::Instant,
};

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use sumi_bench::bench_provenance::{self, ProvenanceRequest};

const ROWS: i64 = 10_000;
const KEY_STEP: i64 = 1_i64 << 32;
const PATH_BYTES: usize = 1024;
const MOVE_ENTRY_ID: i64 = 101;
const MOVE_FORWARD_ANCHOR_ID: i64 = 9_001;
const MOVE_BACK_ANCHOR_ID: i64 = 102;
const INSERT_ENTRY_ID: i64 = ROWS + 1;
const INSERT_AFTER_ID: i64 = 9_001;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProjectionRow {
    entry_id: i64,
    order_key: i64,
    source_path: String,
}

#[derive(Serialize)]
struct CaseReport {
    operation: &'static str,
    projection: &'static str,
    queue_rows: usize,
    samples_ms: Vec<f64>,
    p50_ms: f64,
    p95_ms: f64,
    max_ms: f64,
    full_projection_rows_read: usize,
    sql_rows_written: usize,
    projection_position_delta: usize,
}

#[derive(Serialize)]
struct Report {
    benchmark: &'static str,
    sqlite_version: String,
    rows: usize,
    source_path_bytes: usize,
    sparse_key_step: i64,
    warmups: usize,
    samples_per_case: usize,
    storage: &'static str,
    fixture: &'static str,
    measured_boundary: &'static str,
    elapsed_ms: f64,
    cases: Vec<CaseReport>,
    provenance: bench_provenance::Provenance,
}

fn percentile(sorted: &[f64], rank: f64) -> f64 {
    sorted[((sorted.len() as f64 * rank).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1)]
}

fn distribution(
    operation: &'static str,
    projection: &'static str,
    queue_rows: usize,
    samples_ms: Vec<f64>,
    full_projection_rows_read: usize,
    projection_position_delta: usize,
) -> CaseReport {
    let mut sorted = samples_ms.clone();
    sorted.sort_by(f64::total_cmp);
    CaseReport {
        operation,
        projection,
        queue_rows,
        samples_ms,
        p50_ms: percentile(&sorted, 0.50),
        p95_ms: percentile(&sorted, 0.95),
        max_ms: *sorted.last().expect("non-empty samples"),
        full_projection_rows_read,
        sql_rows_written: 1,
        projection_position_delta,
    }
}

fn make_path(entry_id: i64) -> String {
    let prefix = format!("https://example.invalid/audio/{entry_id:05}/");
    format!("{prefix}{}", "x".repeat(PATH_BYTES - prefix.len()))
}

fn create_database(path: &Path) -> Connection {
    let mut connection = Connection::open(path).expect("open probe database");
    connection
        .execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA cache_size = -2000;
             PRAGMA mmap_size = 0;
             CREATE TABLE queue_rows (
                 entry_id INTEGER PRIMARY KEY,
                 order_key INTEGER NOT NULL,
                 source_path TEXT NOT NULL
             );
             CREATE INDEX queue_rows_order ON queue_rows(order_key, entry_id);",
        )
        .expect("configure probe database");
    let tx = connection.transaction().expect("start fixture transaction");
    {
        let mut insert = tx
            .prepare("INSERT INTO queue_rows VALUES (?1, ?2, ?3)")
            .expect("prepare fixture insert");
        for offset in 0..ROWS {
            let entry_id = offset + 1;
            insert
                .execute(params![entry_id, offset * KEY_STEP, make_path(entry_id)])
                .expect("insert fixture row");
        }
    }
    tx.commit().expect("commit fixture");
    connection
}

fn load_projection(connection: &Connection) -> Vec<ProjectionRow> {
    let mut statement = connection
        .prepare(
            "SELECT entry_id, order_key, source_path FROM queue_rows ORDER BY order_key, entry_id",
        )
        .expect("prepare projection query");
    statement
        .query_map([], |row| {
            Ok(ProjectionRow {
                entry_id: row.get(0)?,
                order_key: row.get(1)?,
                source_path: row.get(2)?,
            })
        })
        .expect("read projection")
        .collect::<Result<Vec<_>, _>>()
        .expect("decode projection")
}

fn midpoint(lower: i64, upper: i64) -> i64 {
    let gap = upper.checked_sub(lower).expect("ordered keys");
    assert!(gap > 1, "fixture unexpectedly exhausted sparse-key gap");
    lower + gap / 2
}

fn move_sparse(connection: &mut Connection, entry_id: i64, before_id: i64) -> i64 {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .expect("start sparse move");
    let upper: i64 = tx
        .query_row(
            "SELECT order_key FROM queue_rows WHERE entry_id = ?1",
            params![before_id],
            |row| row.get(0),
        )
        .expect("read move anchor");
    let lower: Option<i64> = tx
        .query_row(
            "SELECT order_key FROM queue_rows
             WHERE order_key < ?1 AND entry_id <> ?2
             ORDER BY order_key DESC LIMIT 1",
            params![upper, entry_id],
            |row| row.get(0),
        )
        .optional()
        .expect("read preceding order key");
    let new_key = midpoint(lower.unwrap_or(upper - KEY_STEP), upper);
    assert_eq!(
        tx.execute(
            "UPDATE queue_rows SET order_key = ?1 WHERE entry_id = ?2",
            params![new_key, entry_id],
        )
        .expect("write moved key"),
        1
    );
    tx.commit().expect("commit sparse move");
    new_key
}

fn insert_sparse(connection: &mut Connection, entry_id: i64) -> (i64, String) {
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .expect("start sparse insert");
    let lower: i64 = tx
        .query_row(
            "SELECT order_key FROM queue_rows WHERE entry_id = ?1",
            params![INSERT_AFTER_ID],
            |row| row.get(0),
        )
        .expect("read insertion anchor");
    let upper: Option<i64> = tx
        .query_row(
            "SELECT order_key FROM queue_rows WHERE order_key > ?1
             ORDER BY order_key LIMIT 1",
            params![lower],
            |row| row.get(0),
        )
        .optional()
        .expect("read following order key");
    let new_key = midpoint(lower, upper.unwrap_or(lower + KEY_STEP));
    let source_path = make_path(entry_id);
    assert_eq!(
        tx.execute(
            "INSERT INTO queue_rows VALUES (?1, ?2, ?3)",
            params![entry_id, new_key, source_path],
        )
        .expect("write inserted queue row"),
        1
    );
    tx.commit().expect("commit sparse insert");
    (new_key, source_path)
}

fn project_move(projection: &mut Vec<ProjectionRow>, entry_id: i64, before_id: i64, key: i64) {
    let source = projection
        .iter()
        .position(|row| row.entry_id == entry_id)
        .expect("find moved projection row");
    let mut row = projection.remove(source);
    let destination = projection
        .iter()
        .position(|row| row.entry_id == before_id)
        .expect("find projection anchor");
    row.order_key = key;
    projection.insert(destination, row);
}

fn assert_matches_database(connection: &Connection, projection: &[ProjectionRow]) {
    assert_eq!(&load_projection(connection), projection);
}

fn apply_move(
    connection: &mut Connection,
    projection: &mut Vec<ProjectionRow>,
    incremental: bool,
    anchor: i64,
) {
    let key = move_sparse(connection, MOVE_ENTRY_ID, anchor);
    if incremental {
        project_move(projection, MOVE_ENTRY_ID, anchor, key);
    } else {
        *projection = load_projection(connection);
        black_box(&*projection);
    }
}

fn measure_move(path: &Path, incremental: bool, samples: usize) -> CaseReport {
    let mut connection = create_database(path);
    let mut projection = load_projection(&connection);
    apply_move(
        &mut connection,
        &mut projection,
        incremental,
        MOVE_FORWARD_ANCHOR_ID,
    );
    apply_move(
        &mut connection,
        &mut projection,
        incremental,
        MOVE_BACK_ANCHOR_ID,
    );

    let mut elapsed = Vec::with_capacity(samples);
    for _ in 0..samples {
        let started = Instant::now();
        apply_move(
            &mut connection,
            &mut projection,
            incremental,
            MOVE_FORWARD_ANCHOR_ID,
        );
        elapsed.push(started.elapsed().as_secs_f64() * 1_000.0);
        assert_matches_database(&connection, &projection);
        apply_move(
            &mut connection,
            &mut projection,
            incremental,
            MOVE_BACK_ANCHOR_ID,
        );
        assert_matches_database(&connection, &projection);
    }
    distribution(
        "move_before",
        if incremental {
            "incremental_vec_move"
        } else {
            "full_sql_projection_reload"
        },
        ROWS as usize,
        elapsed,
        if incremental { 0 } else { ROWS as usize },
        (MOVE_FORWARD_ANCHOR_ID - MOVE_ENTRY_ID - 1) as usize,
    )
}

fn apply_insert(
    connection: &mut Connection,
    projection: &mut Vec<ProjectionRow>,
    incremental: bool,
) {
    let (key, source_path) = insert_sparse(connection, INSERT_ENTRY_ID);
    if incremental {
        let anchor = projection
            .iter()
            .position(|row| row.entry_id == INSERT_AFTER_ID)
            .expect("find insertion anchor");
        projection.insert(
            anchor + 1,
            ProjectionRow {
                entry_id: INSERT_ENTRY_ID,
                order_key: key,
                source_path,
            },
        );
    } else {
        *projection = load_projection(connection);
        black_box(&*projection);
    }
}

fn reset_insert(connection: &Connection, projection: &mut Vec<ProjectionRow>) {
    connection
        .execute(
            "DELETE FROM queue_rows WHERE entry_id = ?1",
            params![INSERT_ENTRY_ID],
        )
        .expect("reset inserted row outside timing");
    projection.retain(|row| row.entry_id != INSERT_ENTRY_ID);
}

fn measure_insert(path: &Path, incremental: bool, samples: usize) -> CaseReport {
    let mut connection = create_database(path);
    let mut projection = load_projection(&connection);
    apply_insert(&mut connection, &mut projection, incremental);
    assert_matches_database(&connection, &projection);
    reset_insert(&connection, &mut projection);

    let mut elapsed = Vec::with_capacity(samples);
    for _ in 0..samples {
        let started = Instant::now();
        apply_insert(&mut connection, &mut projection, incremental);
        elapsed.push(started.elapsed().as_secs_f64() * 1_000.0);
        assert_matches_database(&connection, &projection);
        reset_insert(&connection, &mut projection);
        assert_matches_database(&connection, &projection);
    }
    distribution(
        "insert_after",
        if incremental {
            "incremental_vec_insert"
        } else {
            "full_sql_projection_reload"
        },
        ROWS as usize + 1,
        elapsed,
        if incremental { 0 } else { ROWS as usize + 1 },
        (ROWS - INSERT_AFTER_ID) as usize,
    )
}

fn main() {
    let args = std::env::args().collect::<Vec<_>>();
    let samples = args
        .windows(2)
        .find(|pair| pair[0] == "--samples")
        .map(|pair| pair[1].parse::<usize>().expect("valid sample count"))
        .unwrap_or(5);
    assert!(
        (3..=9).contains(&samples),
        "samples must be between 3 and 9"
    );
    let report_path = args
        .windows(2)
        .find(|pair| pair[0] == "--report")
        .map(|pair| PathBuf::from(&pair[1]));

    let started = Instant::now();
    let directory = std::env::temp_dir().join(format!(
        "sumi-queue-projection-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&directory).expect("create isolated probe directory");
    let cases = vec![
        measure_move(&directory.join("move-incremental.db"), true, samples),
        measure_move(&directory.join("move-reload.db"), false, samples),
        measure_insert(&directory.join("insert-incremental.db"), true, samples),
        measure_insert(&directory.join("insert-reload.db"), false, samples),
    ];
    let binary_path = std::env::current_exe().ok();
    let provenance = bench_provenance::collect(&ProvenanceRequest {
        binary_path: binary_path.as_deref(),
        fixture_paths: Vec::new(),
        profile: Some("bench"),
        attribution: vec![
            "synthetic-10000-row-sparse-key-fixture",
            "sqlite-wal-full-sync-single-row-mutation",
            "incremental-rust-vec-edit-versus-full-sql-row-decode",
            "does-not-call-production-queue-api-or-measure-gpui-rendering",
        ],
    });
    let report = Report {
        benchmark: "queue_sparse_projection_probe",
        sqlite_version: rusqlite::version().to_owned(),
        rows: ROWS as usize,
        source_path_bytes: PATH_BYTES,
        sparse_key_step: KEY_STEP,
        warmups: 1,
        samples_per_case: samples,
        storage: "temporary file; WAL; synchronous=FULL; warm OS cache",
        fixture: "10k synthetic URL-like paths; 1024 bytes each",
        measured_boundary: "SQLite sparse-key transaction plus Vec edit or full SQL row decode",
        elapsed_ms: started.elapsed().as_secs_f64() * 1_000.0,
        cases,
        provenance,
    };
    let json = serde_json::to_string_pretty(&report).expect("serialize probe report");
    println!("{json}");
    if let Some(path) = report_path {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create report directory");
        }
        std::fs::write(path, json).expect("write probe report");
    }
    std::fs::remove_dir_all(directory).expect("remove isolated probe directory");
}

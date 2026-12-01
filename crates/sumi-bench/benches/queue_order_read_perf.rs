use std::{
    hint::black_box,
    path::{Path, PathBuf},
    time::Instant,
};

use serde::Serialize;
use sumi_application::app_database::AppDatabase;
use sumi_bench::bench_provenance::{self, ProvenanceRequest};

#[derive(Serialize)]
struct Distribution {
    p50_ms: f64,
    p95_ms: f64,
    max_ms: f64,
}

#[derive(Serialize)]
struct CaseReport {
    dataset: &'static str,
    key_scheme: &'static str,
    rows: usize,
    read: Distribution,
}

#[derive(Serialize)]
struct Report {
    schema_version: u32,
    benchmark: &'static str,
    sqlite_version: String,
    warmups: usize,
    samples: usize,
    cache_condition: &'static str,
    fixture_source: &'static str,
    cases: Vec<CaseReport>,
    provenance: bench_provenance::Provenance,
}

fn percentile(sorted: &[f64], rank: f64) -> f64 {
    sorted[((sorted.len() as f64 * rank).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1)]
}

fn measure(
    source: &Path,
    dataset: &'static str,
    key_scheme: &'static str,
    samples: usize,
) -> CaseReport {
    let directory = std::env::temp_dir().join(format!(
        "sumi-queue-read-{}-{}-{}-{}",
        std::process::id(),
        dataset,
        key_scheme,
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&directory).expect("create isolated queue fixture directory");
    let database_path = directory.join("app.db");
    std::fs::copy(source, &database_path).expect("copy frozen queue fixture");
    let database = AppDatabase::open(&database_path).expect("open migrated fixture copy");

    let mut row_count = 0;
    for _ in 0..3 {
        let rows = database
            .list_queue_entries("active")
            .expect("warm queue projection");
        row_count = rows.len();
        black_box(&rows);
    }
    assert_eq!(row_count, 10_000, "fixture queue row count changed");

    let mut elapsed_ms = Vec::with_capacity(samples);
    for _ in 0..samples {
        let started = Instant::now();
        let rows = database
            .list_queue_entries("active")
            .expect("read queue projection");
        black_box(&rows);
        row_count = rows.len();
        drop(rows);
        elapsed_ms.push(started.elapsed().as_secs_f64() * 1_000.0);
    }
    elapsed_ms.sort_by(f64::total_cmp);
    drop(database);
    std::fs::remove_dir_all(&directory).expect("remove isolated queue fixture directory");

    CaseReport {
        dataset,
        key_scheme,
        rows: row_count,
        read: Distribution {
            p50_ms: percentile(&elapsed_ms, 0.50),
            p95_ms: percentile(&elapsed_ms, 0.95),
            max_ms: *elapsed_ms.last().expect("at least one sample"),
        },
    }
}

fn main() {
    let args = std::env::args().collect::<Vec<_>>();
    let fixture_dir = args
        .windows(2)
        .find(|pair| pair[0] == "--fixtures")
        .map(|pair| PathBuf::from(&pair[1]))
        .expect("pass --fixtures <p0-run-directory>");
    let report_path = args
        .windows(2)
        .find(|pair| pair[0] == "--report")
        .map(|pair| PathBuf::from(&pair[1]));
    let samples = if args.iter().any(|arg| arg == "--quick") {
        5
    } else {
        21
    };
    let fixture_paths = [
        fixture_dir.join("base-local-dense.sqlite"),
        fixture_dir.join("base-local-sparse.sqlite"),
        fixture_dir.join("base-url-dense.sqlite"),
        fixture_dir.join("base-url-sparse.sqlite"),
    ];
    let binary_path = std::env::current_exe().ok();
    let provenance = bench_provenance::collect(&ProvenanceRequest {
        binary_path: binary_path.as_deref(),
        fixture_paths: fixture_paths.iter().map(PathBuf::as_path).collect(),
        profile: Some("bench"),
        attribution: vec![
            "synthetic-offline-p0-fixtures",
            "app-database-current-schema-on-private-copies",
            "rust-list-queue-entries-and-record-allocation",
            "warm-sqlite-connection-and-retained-os-cache",
            "does-not-measure-queue-mutations-or-desktop-projection",
        ],
    });
    let mut cases = Vec::with_capacity(4);
    for (path, dataset, scheme) in [
        (&fixture_paths[0], "local", "dense"),
        (&fixture_paths[1], "local", "sparse"),
        (&fixture_paths[2], "url", "dense"),
        (&fixture_paths[3], "url", "sparse"),
    ] {
        cases.push(measure(path, dataset, scheme, samples));
    }

    let report = Report {
        schema_version: 1,
        benchmark: "queue_order_read_perf",
        sqlite_version: rusqlite::version().to_owned(),
        warmups: 3,
        samples,
        cache_condition: "warm connection; OS cache retained; not disk-cold",
        fixture_source: "queue-order-keys-p0-v1 frozen base fixtures",
        cases,
        provenance,
    };
    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    println!("{json}");
    if let Some(path) = report_path {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create report directory");
        }
        std::fs::write(path, json).expect("write report");
    }
}

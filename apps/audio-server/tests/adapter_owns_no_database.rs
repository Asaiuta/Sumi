//! The headless adapter reaches storage only through `lyne_app` service
//! tickets, which run SQL on the application's own threads. A database handle
//! held here would put blocking SQLite work back on Actix workers.

use std::path::{Path, PathBuf};

fn rust_sources(directory: &Path, sources: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).expect("read adapter source directory") {
        let path = entry.expect("read adapter source entry").path();
        if path.is_dir() {
            rust_sources(&path, sources);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            sources.push(path);
        }
    }
}

#[test]
fn adapter_code_holds_no_database_handle() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    rust_sources(&manifest_dir.join("src"), &mut sources);
    assert!(!sources.is_empty());

    for source in sources {
        let text = std::fs::read_to_string(&source)
            .expect("read adapter source")
            .replace("\r\n", "\n");
        // A trailing test module may open the database to seed fixtures.
        let production = text
            .find("#[cfg(test)]\nmod ")
            .map_or(text.as_str(), |tests| &text[..tests]);
        for handle in ["AppDatabase", "app_db", "rusqlite", "Connection::open"] {
            assert!(
                !production.contains(handle),
                "{} refers to `{handle}`; adapter handlers must go through application services",
                source.display()
            );
        }
    }

    let manifest =
        std::fs::read_to_string(manifest_dir.join("Cargo.toml")).expect("read adapter manifest");
    assert!(
        !manifest.contains("rusqlite"),
        "the adapter must not depend on SQLite directly"
    );
}

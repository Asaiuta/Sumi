//! Performance artifact provenance (PERF-005 remediation).
//!
//! One versioned, machine-readable provenance block shared conceptually by
//! Rust benchmark JSON and the optional Node reports (Node
//! mirror: `tools/performance/scripts/shared/provenance-utils.cjs`).
//!
//! The block records source identity (git HEAD, a privacy-safe dirty-tree
//! fingerprint, branch), build identity (profile, toolchain, binary SHA-256),
//! host identity (OS / architecture / CPU class) and input fixture hashes so
//! that artifacts from different dirty trees or binaries can be detected as
//! incomparable even when their `gitHead` matches.
//!
//! Privacy contract: v2 hashes framed Git status, index blob identities and
//! working-tree content digests, never raw content or a path list in reports.
//! File names are recorded relative to the repo root only. No tokens,
//! credentials or unrestricted user paths enter the block.

use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest, Sha256};

pub const PROVENANCE_SCHEMA_VERSION: u32 = 2;
pub const DIRTY_FINGERPRINT_PROTOCOL: &str = "sumi-dirty-v2";

/// Inputs the bench/report writer supplies; everything else is probed.
#[derive(Debug, Clone, Default)]
pub struct ProvenanceRequest<'a> {
    pub binary_path: Option<&'a Path>,
    pub fixture_paths: Vec<&'a Path>,
    pub profile: Option<&'a str>,
    pub attribution: Vec<&'a str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceIdentity {
    pub git_head: Option<String>,
    pub dirty: bool,
    pub fingerprint_protocol: String,
    pub dirty_fingerprint: Option<String>,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildIdentity {
    pub profile: Option<String>,
    pub toolchain: Option<String>,
    pub binary: Option<BinaryIdentity>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BinaryIdentity {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct FixtureIdentity {
    pub name: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostIdentity {
    pub os: &'static str,
    pub arch: &'static str,
    pub cpu_class: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Provenance {
    pub schema_version: u32,
    pub generated_at: String,
    pub source: SourceIdentity,
    pub build: BuildIdentity,
    pub host: HostIdentity,
    pub fixtures: Vec<FixtureIdentity>,
    pub attribution: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparisonResult {
    pub comparable: bool,
    pub mismatches: Vec<String>,
}

/// Collect provenance for the current tree. Git/rustc/file probes are
/// best-effort: failures yield `null` fields, never a panic.
pub fn collect(request: &ProvenanceRequest<'_>) -> Provenance {
    let git_head = run_git(&["rev-parse", "HEAD"]);
    let branch = run_git(&["branch", "--show-current"]);
    let (dirty, dirty_fingerprint) = dirty_fingerprint_at(Path::new("."));

    Provenance {
        schema_version: PROVENANCE_SCHEMA_VERSION,
        generated_at: utc_iso8601(),
        source: SourceIdentity {
            git_head,
            dirty,
            fingerprint_protocol: DIRTY_FINGERPRINT_PROTOCOL.to_owned(),
            dirty_fingerprint,
            branch,
        },
        build: BuildIdentity {
            profile: request.profile.map(str::to_owned),
            toolchain: rustc_toolchain(),
            binary: request
                .binary_path
                .and_then(|p| hash_file(p).map(|(path, sha256)| BinaryIdentity { path, sha256 })),
        },
        host: host_identity(),
        fixtures: request
            .fixture_paths
            .iter()
            .map(|p| match hash_file(p) {
                Some((name, sha256)) => FixtureIdentity { name, sha256 },
                None => FixtureIdentity {
                    name: repo_relative(p),
                    sha256: String::new(),
                },
            })
            .collect(),
        attribution: request
            .attribution
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
    }
}

/// Compare two provenance blocks for comparability eligibility. A matching
/// `gitHead` alone is *not* sufficient — source, binary, toolchain and host
/// identities must be nonblank and match, as must the complete fixture set.
pub fn compare(left: &Provenance, right: &Provenance) -> ComparisonResult {
    let mut mismatches = Vec::new();

    if left.schema_version != PROVENANCE_SCHEMA_VERSION
        || right.schema_version != PROVENANCE_SCHEMA_VERSION
    {
        return ComparisonResult {
            comparable: false,
            mismatches: vec!["unsupported-provenance-schema: expected v2; recollect legacy status-only v1 reports".to_owned()],
        };
    }
    if left.source.fingerprint_protocol != DIRTY_FINGERPRINT_PROTOCOL
        || right.source.fingerprint_protocol != DIRTY_FINGERPRINT_PROTOCOL
    {
        mismatches.push("unsupported-dirty-fingerprint-protocol".to_owned());
    }
    if left.schema_version != right.schema_version {
        mismatches.push(format!(
            "schema-version {} != {}",
            left.schema_version, right.schema_version
        ));
    }
    match (
        left.source.git_head.as_deref(),
        right.source.git_head.as_deref(),
    ) {
        (Some(l), Some(r)) if !l.trim().is_empty() && !r.trim().is_empty() => {
            if l != r {
                mismatches.push(format!(
                    "git-head {:?} != {:?}",
                    left.source.git_head, right.source.git_head
                ));
            }
        }
        _ => mismatches.push("missing-git-head".to_owned()),
    }
    match (
        &left.source.dirty_fingerprint,
        &right.source.dirty_fingerprint,
    ) {
        (Some(l), Some(r)) if !l.trim().is_empty() && !r.trim().is_empty() => {
            if l != r {
                mismatches.push("dirty-tree-differs".to_owned());
            }
        }
        _ => mismatches.push("missing-dirty-fingerprint".to_owned()),
    }
    match (&left.build.binary, &right.build.binary) {
        (Some(l), Some(r)) if !l.sha256.trim().is_empty() && !r.sha256.trim().is_empty() => {
            if l.sha256 != r.sha256 {
                mismatches.push("binary-sha-differs".to_owned());
            }
        }
        _ => mismatches.push("binary-identity-missing".to_owned()),
    }
    if [left.host.os, left.host.arch, right.host.os, right.host.arch]
        .iter()
        .any(|value| value.trim().is_empty())
    {
        mismatches.push("host-identity-missing".to_owned());
    } else if left.host.os != right.host.os || left.host.arch != right.host.arch {
        mismatches.push(format!(
            "host-identity {} {} != {} {}",
            left.host.os, left.host.arch, right.host.os, right.host.arch
        ));
    }

    for (label, l, r) in [
        ("cpu-class", &left.host.cpu_class, &right.host.cpu_class),
        ("build-profile", &left.build.profile, &right.build.profile),
        ("toolchain", &left.build.toolchain, &right.build.toolchain),
    ] {
        match (l.as_deref(), r.as_deref()) {
            (Some(l), Some(r)) if !l.trim().is_empty() && !r.trim().is_empty() => {
                if l != r {
                    mismatches.push(format!("{label}-differs"));
                }
            }
            _ => mismatches.push(format!("{label}-missing")),
        }
    }
    let fixture_set = |fixtures: &[FixtureIdentity]| {
        let mut entries: Vec<_> = fixtures
            .iter()
            .map(|f| (f.name.clone(), f.sha256.clone()))
            .collect();
        entries.sort();
        if entries
            .iter()
            .any(|(name, sha)| name.trim().is_empty() || sha.trim().is_empty())
            || entries.windows(2).any(|w| w[0].0 == w[1].0)
        {
            None
        } else {
            Some(entries)
        }
    };
    match (fixture_set(&left.fixtures), fixture_set(&right.fixtures)) {
        (Some(l), Some(r)) if l != r => mismatches.push("fixture-sha-differs".to_owned()),
        (Some(_), Some(_)) => {}
        _ => mismatches.push("fixture-identity-missing-or-duplicate".to_owned()),
    }

    ComparisonResult {
        comparable: mismatches.is_empty(),
        mismatches,
    }
}

// Canonical v2 byte protocol is mirrored in Node's fingerprintRecords.
fn fingerprint_records(mut records: Vec<[Vec<u8>; 6]>) -> String {
    records.sort_by(|a, b| a[1].cmp(&b[1]));
    let mut hash = Sha256::new();
    hash.update(b"sumi-dirty-v2\0");
    for record in records {
        for field in record {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field);
        }
    }
    format!("{:x}", hash.finalize())
}

fn git_bytes(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

fn sensitive_path(name: &str) -> bool {
    name.split('/').any(|part| {
        let part = part.to_ascii_lowercase();
        [
            ".env",
            ".ssh",
            ".aws",
            ".gnupg",
            "credential",
            "credentials",
            "secret",
            "secrets",
            "id_rsa",
            "id_dsa",
            "id_ecdsa",
            "id_ed25519",
        ]
        .iter()
        .any(|prefix| part == *prefix || part.starts_with(&format!("{prefix}.")))
            || [".pem", ".key", ".p12", ".pfx"]
                .iter()
                .any(|suffix| part.ends_with(suffix))
    })
}

/// A failed probe has no fingerprint. Unknown source state is never clean.
/// Git's own ignore handling prunes untracked target/node_modules directories.
/// Sensitive tracked changes and unsupported types make identity unavailable.
fn dirty_fingerprint_at(cwd: &Path) -> (bool, Option<String>) {
    let mut dirty = true;
    let fingerprint = (|| {
        let root_bytes = git_bytes(cwd, &["rev-parse", "--show-toplevel"])?;
        let root_text = std::str::from_utf8(&root_bytes)
            .ok()?
            .trim_end_matches(['\r', '\n']);
        let root = Path::new(root_text);
        let index_bytes = git_bytes(root, &["ls-files", "--stage", "-z"])?;
        let mut index_entries = std::collections::BTreeMap::<String, Vec<u8>>::new();
        for entry in index_bytes.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let tab = entry.iter().position(|b| *b == b'\t')?;
            let name = std::str::from_utf8(&entry[tab + 1..]).ok()?.to_owned();
            let raw = index_entries.entry(name).or_default();
            raw.extend_from_slice(entry);
            raw.push(0);
        }
        let status = git_bytes(
            root,
            &["status", "--porcelain=v1", "-z", "--untracked-files=no"],
        )?;
        let mut fields = status.split(|b| *b == 0).filter(|f| !f.is_empty());
        let mut entries = Vec::new();
        while let Some(field) = fields.next() {
            if field.len() < 4 || field[2] != b' ' {
                return None;
            }
            let state = std::str::from_utf8(&field[..2]).ok()?.to_owned();
            let name = std::str::from_utf8(&field[3..]).ok()?.to_owned();
            let original = if state.contains(['R', 'C']) {
                std::str::from_utf8(fields.next()?).ok()?.to_owned()
            } else {
                String::new()
            };
            entries.push((state, name, original));
        }
        let untracked = git_bytes(
            root,
            &[
                "ls-files",
                "--others",
                "--exclude-standard",
                "--exclude=target/",
                "--exclude=node_modules/",
                "-z",
            ],
        )?;
        for field in untracked.split(|b| *b == 0).filter(|f| !f.is_empty()) {
            let name = std::str::from_utf8(field).ok()?;
            if !sensitive_path(name) {
                entries.push(("??".to_owned(), name.to_owned(), String::new()));
            }
        }
        dirty = !entries.is_empty();
        let mut records = Vec::new();
        for (state, name, original) in entries {
            if sensitive_path(&name) || sensitive_path(&original) {
                return None;
            }
            let parts: Vec<_> = name.split('/').collect();
            if parts
                .iter()
                .any(|part| ["..", "target", "node_modules"].contains(part))
            {
                return None;
            }
            let mut parent = root.to_path_buf();
            for part in &parts[..parts.len() - 1] {
                parent.push(part);
                match std::fs::symlink_metadata(&parent) {
                    Ok(meta) if meta.is_dir() => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    _ => return None,
                }
            }
            let file = root.join(&name);
            let (kind, digest) = match std::fs::symlink_metadata(&file) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    let link = std::fs::read_link(&file).ok()?;
                    let text = link.to_str()?;
                    ("symlink", format!("{:x}", Sha256::digest(text.as_bytes())))
                }
                Ok(meta) if meta.is_file() => {
                    #[cfg(unix)]
                    let executable = {
                        use std::os::unix::fs::PermissionsExt;
                        meta.permissions().mode() & 0o111 != 0
                    };
                    #[cfg(not(unix))]
                    let executable = false;
                    (
                        if executable { "executable" } else { "file" },
                        format!("{:x}", Sha256::digest(std::fs::read(&file).ok()?)),
                    )
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::NotFound && state.contains('D') =>
                {
                    ("deleted", String::new())
                }
                _ => return None,
            };
            let index = index_entries.get(&name).cloned().unwrap_or_default();
            records.push([
                state.into_bytes(),
                name.into_bytes(),
                original.into_bytes(),
                index,
                kind.as_bytes().to_vec(),
                digest.into_bytes(),
            ]);
        }
        Some(fingerprint_records(records))
    })();
    (dirty, fingerprint)
}

fn run_git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout)
        .ok()
        .map(|s| s.trim().to_owned())
}

fn hash_file(path: &Path) -> Option<(String, String)> {
    let bytes = std::fs::read(path).ok()?;
    let sha = format!("{:x}", Sha256::digest(&bytes));
    let name = repo_relative(path);
    Some((name, sha))
}

/// Repo-root-relative name when possible (privacy + reproducibility). Uses
/// `/` separators so Node/Rust fixture identities compare equal cross-family.
fn repo_relative(path: &Path) -> String {
    if let Some(root) = run_git(&["rev-parse", "--show-toplevel"]) {
        let root = Path::new(root.trim());
        // Normalize to absolute so relative inputs (e.g. `.tmp/x.wav`) still
        // strip the absolute repo root.
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        };
        if let Ok(rel) = absolute.strip_prefix(root) {
            let joined = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            return joined;
        }
    }
    // Fallback: basename only — never an absolute user path (privacy).
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn rustc_toolchain() -> Option<String> {
    let out = Command::new("rustc").arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout)
        .ok()
        .map(|s| s.trim().to_owned())
}

fn host_identity() -> HostIdentity {
    HostIdentity {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        cpu_class: std::env::var("PROCESSOR_IDENTIFIER")
            .ok()
            .or_else(|| std::env::var("CPU_MODEL").ok()),
    }
}

fn utc_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    let sod = secs % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

/// Days-from-epoch to civil date (Howard Hinnant's days_from_civil inverse).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(head: &str, finger: Option<&str>, dirty: bool) -> Provenance {
        Provenance {
            schema_version: PROVENANCE_SCHEMA_VERSION,
            generated_at: "2026-08-08T00:00:00Z".to_owned(),
            source: SourceIdentity {
                git_head: Some(head.to_owned()),
                dirty,
                fingerprint_protocol: DIRTY_FINGERPRINT_PROTOCOL.to_owned(),
                dirty_fingerprint: finger.map(str::to_owned),
                branch: Some("feat/desktop-lyric".to_owned()),
            },
            build: BuildIdentity {
                profile: Some("release".to_owned()),
                toolchain: Some("rustc 1.85.0 (windows-x86_64)".to_owned()),
                binary: Some(BinaryIdentity {
                    path: "target/release/sumi-desktop-gpui.exe".to_owned(),
                    sha256: "ab".repeat(32),
                }),
            },
            host: HostIdentity {
                os: "windows",
                arch: "x86_64",
                cpu_class: Some("test-cpu".to_owned()),
            },
            fixtures: vec![FixtureIdentity {
                name: "fixtures/music.wav".to_owned(),
                sha256: "cd".repeat(32),
            }],
            attribution: vec!["in-process".to_owned()],
        }
    }

    #[test]
    fn identical_blocks_are_comparable() {
        let a = sample("abc", Some("fp1"), true);
        let b = sample("abc", Some("fp1"), true);
        let r = compare(&a, &b);
        assert!(r.comparable, "expected comparable: {:?}", r.mismatches);
        assert!(r.mismatches.is_empty());
    }

    #[test]
    fn same_head_different_dirty_tree_is_incomparable() {
        let a = sample("abc", Some("fp1"), true);
        let b = sample("abc", Some("fp2"), true);
        let r = compare(&a, &b);
        assert!(!r.comparable);
        assert!(r.mismatches.contains(&"dirty-tree-differs".to_owned()));
    }

    #[test]
    fn different_git_head_is_incomparable() {
        let a = sample("abc", Some("fp1"), true);
        let b = sample("def", Some("fp1"), true);
        let r = compare(&a, &b);
        assert!(!r.comparable);
        assert!(r.mismatches.iter().any(|m| m.starts_with("git-head")));
    }

    #[test]
    fn clean_vs_dirty_is_incomparable() {
        let a = sample("abc", Some("fp-clean"), false);
        let b = sample("abc", Some("fp-dirty"), true);
        let r = compare(&a, &b);
        assert!(!r.comparable);
        assert!(r.mismatches.contains(&"dirty-tree-differs".to_owned()));
    }

    #[test]
    fn missing_dirty_fingerprint_is_incomparable() {
        let a = sample("abc", None, false);
        let b = sample("abc", Some("fp"), true);
        let r = compare(&a, &b);
        assert!(!r.comparable);
        assert!(
            r.mismatches
                .contains(&"missing-dirty-fingerprint".to_owned())
        );
    }
    #[test]
    fn binary_sha_mismatch_is_incomparable() {
        let mut a = sample("abc", Some("fp1"), true);
        a.build.binary.as_mut().unwrap().sha256 = "ff".repeat(32);
        let b = sample("abc", Some("fp1"), true);
        let r = compare(&a, &b);
        assert!(!r.comparable);
        assert!(r.mismatches.contains(&"binary-sha-differs".to_owned()));
    }

    #[test]
    fn fixture_sha_mismatch_is_incomparable() {
        let mut a = sample("abc", Some("fp1"), true);
        a.fixtures[0].sha256 = "ee".repeat(32);
        let b = sample("abc", Some("fp1"), true);
        let r = compare(&a, &b);
        assert!(!r.comparable);
        assert!(r.mismatches.contains(&"fixture-sha-differs".to_owned()));
    }

    #[test]
    fn civil_date_roundtrip() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }

    #[test]
    fn repo_relative_falls_back_to_basename_outside_repo() {
        // A parent-directory path stays outside the repo regardless of where
        // the process temp directory is configured.
        let root = run_git(&["rev-parse", "--show-toplevel"]).expect("repository root");
        let outside = Path::new(&root)
            .parent()
            .expect("repository parent")
            .join("sumi-source-seek-bench-12345.wav");
        assert_eq!(repo_relative(&outside), "sumi-source-seek-bench-12345.wav");
    }

    #[test]
    fn repo_relative_uses_forward_slashes_inside_repo() {
        // Absolute path inside the repo -> repo-relative with '/' separators.
        let root = run_git(&["rev-parse", "--show-toplevel"]).expect("repository root");
        let absolute = Path::new(&root).join(".tmp").join("fixture.wav");
        let relative = repo_relative(&absolute);
        assert!(
            !relative.contains('\\'),
            "repo-relative names must use '/': {relative}"
        );
        assert_eq!(relative, ".tmp/fixture.wav");
    }
    #[test]
    fn canonical_v2_golden_handles_unicode_newline_empty_and_deleted() {
        let rows = vec![
            [
                " M".to_owned(),
                "新 曲\n.wav".to_owned(),
                String::new(),
                format!("100644 {} 0\t新 曲\n.wav\0", "a".repeat(40)),
                "file".to_owned(),
                "b".repeat(64),
            ],
            [
                " D".to_owned(),
                "gone.wav".to_owned(),
                String::new(),
                String::new(),
                "deleted".to_owned(),
                String::new(),
            ],
            [
                "??".to_owned(),
                "empty.wav".to_owned(),
                String::new(),
                String::new(),
                "file".to_owned(),
                format!("{:x}", Sha256::digest(b"")),
            ],
        ];
        let records: Vec<_> = rows
            .into_iter()
            .map(|row| row.map(String::into_bytes))
            .collect();
        assert_eq!(
            fingerprint_records(records.clone()),
            "6c0bf0b1562e1d826cc2e5ad22a46cf7f39e4fe66484ee1814fc905cdabc7c6f"
        );
        let mut reversed = records.clone();
        reversed.reverse();
        assert_eq!(fingerprint_records(records), fingerprint_records(reversed));
    }

    #[test]
    fn comparison_requires_complete_experiment_identity() {
        let baseline = sample("abc", Some("fp"), false);
        for field in ["cpu", "profile", "compiler", "fixture", "binary"] {
            let mut changed = baseline.clone();
            match field {
                "cpu" => changed.host.cpu_class = Some("different CPU".into()),
                "profile" => changed.build.profile = Some("debug".into()),
                "compiler" => changed.build.toolchain = Some("different rustc".into()),
                "fixture" => changed.fixtures.clear(),
                "binary" => changed.build.binary = None,
                _ => unreachable!(),
            }
            assert!(!compare(&baseline, &changed).comparable, "{field}");
            assert!(!compare(&changed, &baseline).comparable, "{field}");
        }
        let mut no_binary = baseline.clone();
        no_binary.build.binary = None;
        assert!(!compare(&no_binary, &no_binary).comparable);
        let mut legacy = baseline;
        legacy.schema_version = 1;
        assert!(
            compare(&legacy, &legacy).mismatches[0].starts_with("unsupported-provenance-schema")
        );
    }

    #[test]
    fn comparison_rejects_missing_or_blank_required_identities() {
        let baseline = sample("abc", Some("fp"), false);
        assert!(compare(&baseline, &baseline).comparable);
        for (field, reason) in [
            ("os", "host-identity-missing"),
            ("arch", "host-identity-missing"),
            ("cpu", "cpu-class-missing"),
            ("profile", "build-profile-missing"),
            ("compiler", "toolchain-missing"),
            ("binary", "binary-identity-missing"),
            ("head", "missing-git-head"),
            ("fingerprint", "missing-dirty-fingerprint"),
            ("fixture-name", "fixture-identity-missing-or-duplicate"),
            ("fixture-sha", "fixture-identity-missing-or-duplicate"),
        ] {
            for value in [None, Some(""), Some(" \t\r\n"), Some("\u{2003}")] {
                let mut changed = baseline.clone();
                match field {
                    // Required string fields cannot represent absence; exercise direct empty values.
                    "os" => changed.host.os = value.unwrap_or_default(),
                    "arch" => changed.host.arch = value.unwrap_or_default(),
                    "cpu" => changed.host.cpu_class = value.map(str::to_owned),
                    "profile" => changed.build.profile = value.map(str::to_owned),
                    "compiler" => changed.build.toolchain = value.map(str::to_owned),
                    "binary" => match value {
                        Some(value) => changed.build.binary.as_mut().unwrap().sha256 = value.into(),
                        None => changed.build.binary = None,
                    },
                    "head" => changed.source.git_head = value.map(str::to_owned),
                    "fingerprint" => changed.source.dirty_fingerprint = value.map(str::to_owned),
                    "fixture-name" => changed.fixtures[0].name = value.unwrap_or_default().into(),
                    "fixture-sha" => changed.fixtures[0].sha256 = value.unwrap_or_default().into(),
                    _ => unreachable!(),
                }
                for (left, right) in [
                    (&changed, &baseline),
                    (&baseline, &changed),
                    (&changed, &changed),
                ] {
                    let result = compare(left, right);
                    assert!(!result.comparable, "{field}: {value:?}");
                    assert_eq!(result.mismatches, vec![reason], "{field}: {value:?}");
                }
            }
        }
    }

    #[test]
    fn comparison_keeps_nonblank_identity_values_exact() {
        let baseline = sample("abc", Some("fp"), false);
        for field in [
            "os",
            "arch",
            "cpu",
            "profile",
            "compiler",
            "binary",
            "head",
            "fingerprint",
            "fixture-name",
            "fixture-sha",
        ] {
            let mut padded = baseline.clone();
            match field {
                "os" => padded.host.os = "windows ",
                "arch" => padded.host.arch = "x86_64 ",
                "cpu" => padded.host.cpu_class.as_mut().unwrap().push(' '),
                "profile" => padded.build.profile.as_mut().unwrap().push(' '),
                "compiler" => padded.build.toolchain.as_mut().unwrap().push(' '),
                "binary" => padded.build.binary.as_mut().unwrap().sha256.push(' '),
                "head" => padded.source.git_head.as_mut().unwrap().push(' '),
                "fingerprint" => padded.source.dirty_fingerprint.as_mut().unwrap().push(' '),
                "fixture-name" => padded.fixtures[0].name.push(' '),
                "fixture-sha" => padded.fixtures[0].sha256.push(' '),
                _ => unreachable!(),
            }
            assert!(compare(&padded, &padded).comparable, "{field}");
            assert!(!compare(&baseline, &padded).comparable, "{field}");
            assert!(!compare(&padded, &baseline).comparable, "{field}");
        }
        let mut empty_fixtures = baseline;
        empty_fixtures.fixtures.clear();
        assert!(compare(&empty_fixtures, &empty_fixtures).comparable);
    }

    #[test]
    fn content_fingerprint_tracks_worktree_index_rename_and_delete() {
        let root = std::env::current_dir().unwrap().join(".tmp").join(format!(
            "provenance-rust-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "Git operation failed");
        };
        git(&["init", "-q"]);
        let file = root.join("新 曲.wav");
        std::fs::write(&file, b"original").unwrap();
        git(&["add", "-A"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-qm",
            "seed",
        ]);
        let clean = dirty_fingerprint_at(&root).1.unwrap();
        std::fs::write(&file, b"first").unwrap();
        let first = dirty_fingerprint_at(&root).1.unwrap();
        std::fs::write(&file, b"second").unwrap();
        let second = dirty_fingerprint_at(&root).1.unwrap();
        assert_ne!(first, second);
        git(&["add", "-A"]);
        std::fs::write(&file, b"original").unwrap();
        let staged = dirty_fingerprint_at(&root).1.unwrap();
        assert_ne!(staged, clean);
        git(&["mv", "新 曲.wav", "renamed.wav"]);
        let renamed = dirty_fingerprint_at(&root).1.unwrap();
        std::fs::remove_file(root.join("renamed.wav")).unwrap();
        assert_ne!(renamed, dirty_fingerprint_at(&root).1.unwrap());
        std::fs::write(root.join("untracked.txt"), b"first").unwrap();
        let untracked = dirty_fingerprint_at(&root).1.unwrap();
        std::fs::write(root.join("untracked.txt"), b"second").unwrap();
        assert_ne!(untracked, dirty_fingerprint_at(&root).1.unwrap());
        std::fs::remove_dir_all(root).unwrap();
    }
}

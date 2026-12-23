use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

mod installer;
mod worker;
pub(crate) use installer::launch_pending_installer;
pub(crate) use worker::Updater;
mod dialog;
mod notes;
pub(crate) use dialog::UpdateDialog;
pub(crate) use notes::Notes;

pub(crate) const SUPPORTED: bool = cfg!(all(windows, target_arch = "x86_64"));
pub(crate) const RELEASE_VERSION: &str = env!("SUMI_RELEASE_VERSION");
const REPOSITORY: &str = "Asaiuta/Sumi";
const PAGE_SIZE: usize = 30;
const MAX_PAGES: usize = 10;
const MAX_BODY_BYTES: u64 = 8 * 1024 * 1024;
const MAX_NOTES_CHARS: usize = 8_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Channel {
    #[default]
    Installed,
    Stable,
    Preview,
}

impl Channel {
    pub(crate) const ALL: [Self; 3] = [Self::Installed, Self::Stable, Self::Preview];

    fn stable_only(self, current: Option<&Version>) -> bool {
        match self {
            Self::Installed => current.is_some_and(|version| version.pre.is_empty()),
            Self::Stable => true,
            Self::Preview => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct Preferences {
    pub channel: Channel,
    pub check_on_startup: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            channel: Channel::default(),
            check_on_startup: SUPPORTED && !RELEASE_VERSION.is_empty(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Available(ReleaseDetails),
    Published(ReleaseDetails),
    UpToDate,
    NoRelease,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ReleaseDetails {
    pub version: Version,
    installer: Installer,
    published_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    notes: notes::Notes,
}

/// The release asset and the SHA-256 digest GitHub computed when it was uploaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Installer {
    name: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    published_at: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

pub(crate) fn release_url(version: &Version) -> String {
    format!("https://github.com/{REPOSITORY}/releases/tag/v{version}")
}

async fn check(channel: Channel, client: reqwest::Client) -> Result<Status> {
    let current = if RELEASE_VERSION.is_empty() {
        None
    } else {
        Some(Version::parse(RELEASE_VERSION).context("invalid built-in Sumi version")?)
    };
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut releases = Vec::new();
    for page in 1..=MAX_PAGES {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "Sumi release check timed out");
        let mut response = client
            .get(format!(
                "https://api.github.com/repos/{REPOSITORY}/releases?per_page={PAGE_SIZE}&page={page}"
            ))
            .header(
                reqwest::header::USER_AGENT,
                concat!("Sumi/", env!("CARGO_PKG_VERSION")),
            )
            .header(reqwest::header::ACCEPT, "application/vnd.github+json")
            .timeout(remaining)
            .send().await?
            .error_for_status()?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                (body.len() + chunk.len()) as u64 <= MAX_BODY_BYTES,
                "release response is too large"
            );
            body.extend_from_slice(&chunk);
        }
        let batch: Vec<Release> =
            serde_json::from_slice(&body).context("invalid release response")?;
        let done = batch.len() < PAGE_SIZE;
        releases.extend(batch);
        if done {
            return Ok(select(&releases, current.as_ref(), channel));
        }
    }
    bail!("release listing exceeded the page limit");
}

fn select(releases: &[Release], current: Option<&Version>, channel: Channel) -> Status {
    let stable_only = channel.stable_only(current);
    let latest = releases
        .iter()
        .filter_map(|release| {
            if release.draft || (stable_only && release.prerelease) {
                return None;
            }
            let version = Version::parse(release.tag_name.strip_prefix('v')?).ok()?;
            if stable_only && !version.pre.is_empty() {
                return None;
            }
            let name = format!("Sumi-{version}-x64-setup.exe");
            let asset = release
                .assets
                .iter()
                .find(|asset| asset.name == name && asset.state == "uploaded")?;
            let sha256 = asset.digest.as_deref()?.strip_prefix("sha256:")?;
            if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return None;
            }
            let installer = Installer {
                url: format!(
                    "https://github.com/{REPOSITORY}/releases/download/{}/{name}",
                    release.tag_name
                ),
                name,
                size: asset.size,
                sha256: sha256.to_ascii_lowercase(),
            };
            Some((version, release, installer))
        })
        .max_by(|(left, _, _), (right, _, _)| left.cmp_precedence(right));
    match (latest, current) {
        (None, _) => Status::NoRelease,
        (Some((version, release, installer)), current) => {
            if current.is_some_and(|current| !version.cmp_precedence(current).is_gt()) {
                return Status::UpToDate;
            }
            let notes = release.body.as_deref().unwrap_or_default().trim();
            let mut chars = notes.chars();
            let mut notes: String = chars.by_ref().take(MAX_NOTES_CHARS).collect();
            if chars.next().is_some() {
                notes.push('…');
            }
            let details = ReleaseDetails {
                version,
                installer,
                published_at: release
                    .published_at
                    .as_deref()
                    .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok()),
                notes: notes::Notes::parse(&notes),
            };
            if current.is_some() {
                Status::Available(details)
            } else {
                Status::Published(details)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(value: &str) -> Version {
        Version::parse(value).unwrap()
    }

    fn release(value: &str) -> Release {
        Release {
            tag_name: format!("v{value}"),
            draft: false,
            prerelease: !version(value).pre.is_empty(),
            body: None,
            published_at: None,
            assets: vec![Asset {
                name: format!("Sumi-{value}-x64-setup.exe"),
                state: "uploaded".into(),
                size: 1024,
                digest: Some(format!("sha256:{}", "AB".repeat(32))),
            }],
        }
    }

    fn details(value: &str) -> ReleaseDetails {
        ReleaseDetails {
            version: version(value),
            installer: Installer {
                name: format!("Sumi-{value}-x64-setup.exe"),
                url: format!(
                    "https://github.com/{REPOSITORY}/releases/download/v{value}/Sumi-{value}-x64-setup.exe"
                ),
                size: 1024,
                sha256: "ab".repeat(32),
            },
            published_at: None,
            notes: notes::Notes::default(),
        }
    }

    #[test]
    fn releases_without_a_sha256_digest_are_not_offered() {
        let mut missing = release("2.0.0");
        missing.assets[0].digest = None;
        let mut other = release("1.5.0");
        other.assets[0].digest = Some("sha512:00".into());
        let mut short = release("1.2.0");
        short.assets[0].digest = Some("sha256:abcd".into());
        assert_eq!(
            select(
                &[missing, other, short],
                Some(&version("1.0.0")),
                Channel::Installed
            ),
            Status::NoRelease
        );
    }

    #[test]
    fn preview_order_is_numeric_and_stable_supersedes_the_preview() {
        let mut releases = vec![release("0.1.0-preview.10"), release("0.1.0-preview.2")];
        let current = version("0.1.0-preview.2");
        assert_eq!(
            select(&releases, Some(&current), Channel::Installed),
            Status::Available(details("0.1.0-preview.10"))
        );
        releases.push(release("0.1.0"));
        assert_eq!(
            select(&releases, Some(&current), Channel::Installed),
            Status::Available(details("0.1.0"))
        );
    }

    #[test]
    fn ignores_drafts_incomplete_installers_and_prereleases_on_stable() {
        let mut draft = release("3.0.0");
        draft.draft = true;
        let mut incomplete = release("2.0.0");
        incomplete.assets[0].state = "new".into();
        let releases = [draft, incomplete, release("1.0.0-preview.1")];
        assert_eq!(
            select(&releases, Some(&version("0.1.0")), Channel::Installed),
            Status::NoRelease
        );
        assert_eq!(
            select(&releases, None, Channel::Installed),
            Status::Published(details("1.0.0-preview.1"))
        );
    }

    #[test]
    fn up_to_date_ignores_build_metadata_and_never_offers_a_downgrade() {
        let releases = [release("0.1.0+other")];
        for current in ["0.1.0+local", "0.2.0"] {
            assert_eq!(
                select(&releases, Some(&version(current)), Channel::Installed),
                Status::UpToDate
            );
        }
    }

    #[test]
    fn explicit_channel_overrides_build_defaults_without_downgrading() {
        let releases = [release("0.1.0"), release("1.0.0-preview.2")];
        assert_eq!(
            select(&releases, Some(&version("0.1.0")), Channel::Preview),
            Status::Available(details("1.0.0-preview.2"))
        );
        assert_eq!(
            select(
                &releases,
                Some(&version("1.0.0-preview.1")),
                Channel::Stable
            ),
            Status::UpToDate
        );
        assert_eq!(
            select(&releases[1..], None, Channel::Stable),
            Status::NoRelease
        );
    }

    #[test]
    fn incomplete_profiles_are_rejected_and_explicit_choices_round_trip() {
        let mut profile = serde_json::to_value(crate::preferences::Preferences::default()).unwrap();
        profile.as_object_mut().unwrap().remove("software_update");
        assert!(serde_json::from_value::<crate::preferences::Preferences>(profile).is_err());
        let restored = crate::preferences::Preferences {
            software_update: Preferences {
                channel: Channel::Stable,
                check_on_startup: false,
            },
            ..Default::default()
        };
        let encoded = serde_json::to_value(&restored).unwrap();
        let decoded: crate::preferences::Preferences = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.software_update, restored.software_update);
    }
}

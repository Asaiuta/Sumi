//! Staging, verification and post-shutdown handoff of Windows updates.
use super::Installer;
use anyhow::{Context, Result, bail, ensure};
use futures_util::TryStreamExt;
use semver::Version;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::watch,
};
use tokio_util::io::StreamReader;

const MAX_REDIRECTS: usize = 5;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Only a completed size and digest check can create an installation request.
#[derive(Debug)]
pub(super) struct VerifiedInstaller(PathBuf);
static PENDING: Mutex<Option<VerifiedInstaller>> = Mutex::new(None);

impl VerifiedInstaller {
    pub(super) fn install_on_exit(self) {
        *PENDING.lock().unwrap_or_else(|error| error.into_inner()) = Some(self);
    }

    fn launch(&self, spawn: impl FnOnce(&Path) -> std::io::Result<()>) -> Result<(), String> {
        spawn(&self.0).map_err(|error| {
            crate::tf!(
                "settings.update_launch_failed",
                path = self.0.display().to_string(),
                error = error.to_string()
            )
        })
    }
}

/// Called once the application runtime and single-instance lock have been released.
pub(crate) fn launch_pending_installer() -> Result<(), String> {
    let pending = PENDING
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    let Some(installer) = pending else {
        return Ok(());
    };
    installer.launch(|path| {
        let language = match crate::i18n::Locale::current() {
            crate::i18n::Locale::English => "english",
            crate::i18n::Locale::Chinese => "chinesesimplified",
        };
        std::process::Command::new(path)
            .args([
                "/SILENT",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                "/RELAUNCH=1",
            ])
            .arg(format!("/LANG={language}"))
            .spawn()
            .map(|_| ())
    })
}

/// Run once before accepting work. Keep newer installers for manual recovery or
/// a verified retry, even if the previous process could not launch the installer.
pub(super) async fn clean_stale(directory: &Path, installed: &str) {
    let current = Version::parse(installed).ok();
    let Ok(mut entries) = fs::read_dir(directory).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let Some(suffix) = name.to_str().and_then(|s| s.strip_prefix("Sumi-")) else {
            continue;
        };
        let obsolete = suffix
            .strip_suffix("-x64-setup.exe")
            .and_then(|v| Version::parse(v).ok())
            .zip(current.as_ref())
            .is_some_and(|(version, current)| !version.cmp_precedence(current).is_gt());
        if (obsolete || suffix.ends_with(".part"))
            && let Err(error) = fs::remove_file(entry.path()).await
        {
            log::debug!(
                "Cannot remove old update {}: {error}",
                entry.path().display()
            );
        }
    }
}

fn trusted_download_url(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .is_some_and(|host| host == "github.com" || host.ends_with(".githubusercontent.com"))
}

async fn fetch(asset: &Installer, client: reqwest::Client) -> Result<reqwest::Response> {
    let mut url = reqwest::Url::parse(&asset.url)?;
    for _ in 0..=MAX_REDIRECTS {
        ensure!(
            trusted_download_url(&url),
            "untrusted installer location {url}"
        );
        let response = client
            .get(url.clone())
            .header(
                reqwest::header::USER_AGENT,
                concat!("Sumi/", env!("CARGO_PKG_VERSION")),
            )
            .send()
            .await?;
        if !response.status().is_redirection() {
            return Ok(response.error_for_status()?);
        }
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .context("installer redirect without a location")?
            .to_str()?;
        url = url.join(location)?;
    }
    bail!("too many installer redirects")
}

pub(super) async fn download(
    asset: &Installer,
    client: reqwest::Client,
    directory: &Path,
    progress: watch::Sender<u64>,
) -> Result<VerifiedInstaller> {
    fs::create_dir_all(directory).await?;
    let path = directory.join(&asset.name);
    // The disk is not a trust source. Match the current release's digest again.
    if let Ok(saved) = fs::File::open(&path).await
        && verify(saved, tokio::io::sink(), asset, None).await.is_ok()
    {
        return Ok(VerifiedInstaller(path));
    }
    tokio::time::timeout(DOWNLOAD_TIMEOUT, async {
        let response = fetch(asset, client).await?;
        let body = StreamReader::new(response.bytes_stream().map_err(std::io::Error::other));
        stage(body, directory, asset, progress).await
    })
    .await
    .context("installer download timed out")?
}

async fn stage(
    body: impl AsyncRead + Unpin,
    directory: &Path,
    asset: &Installer,
    progress: watch::Sender<u64>,
) -> Result<VerifiedInstaller> {
    // A unique, drop-owned path also covers cancellation during a stalled read.
    let root = directory.to_owned();
    let temporary = tokio::task::spawn_blocking(move || {
        tempfile::Builder::new()
            .prefix("Sumi-")
            .suffix(".part")
            .tempfile_in(root)
    })
    .await??;
    let (file, partial) = temporary.into_parts();
    verify(body, fs::File::from_std(file), asset, Some(&progress)).await?;
    let path = directory.join(&asset.name);
    tokio::task::spawn_blocking(move || {
        partial.persist(&path).map_err(|error| error.error)?;
        Ok(VerifiedInstaller(path))
    })
    .await?
}

// Report the first bytes immediately. A fast stream can yield thousands of
// chunks per second, each of which would otherwise wake the dialog and About.
fn progress_due(next: &mut Option<Instant>, now: Instant) -> bool {
    if next.is_some_and(|at| now < at) {
        return false;
    }
    *next = Some(now + PROGRESS_INTERVAL);
    true
}

async fn verify(
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin,
    asset: &Installer,
    progress: Option<&watch::Sender<u64>>,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut received = 0;
    let mut next_progress = None;
    loop {
        let size = input.read(&mut buffer).await?;
        if size == 0 {
            break;
        }
        received += size as u64;
        ensure!(
            received <= asset.size,
            "installer is larger than the release listing"
        );
        hash.update(&buffer[..size]);
        output.write_all(&buffer[..size]).await?;
        if received < asset.size
            && let Some(progress) = progress
            && progress_due(&mut next_progress, Instant::now())
        {
            progress.send_replace(received);
        }
    }
    ensure!(received == asset.size, "installer download is incomplete");
    ensure!(
        format!("{:x}", hash.finalize()) == asset.sha256,
        "installer checksum does not match the release"
    );
    output.flush().await?;
    if let Some(progress) = progress {
        progress.send_replace(received);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(body: &[u8]) -> Installer {
        Installer {
            name: "Sumi-2.0.0-x64-setup.exe".into(),
            // Fail if the retry ever attempts to contact a server.
            url: "invalid".into(),
            size: body.len() as u64,
            sha256: format!("{:x}", Sha256::digest(body)),
        }
    }

    #[test]
    fn progress_coalesces_bursts_and_does_not_catch_up_after_a_stall() {
        let now = Instant::now();
        let mut next = None;
        assert!(progress_due(&mut next, now));
        for _ in 0..1600 {
            assert!(!progress_due(&mut next, now + Duration::from_millis(99)));
        }
        assert!(progress_due(&mut next, now + PROGRESS_INTERVAL));
        let later = now + Duration::from_secs(15);
        assert!(progress_due(&mut next, later));
        assert!(!progress_due(&mut next, later));
    }

    #[tokio::test]
    async fn final_progress_is_immediate_only_for_a_verified_download() {
        let bytes = vec![7u8; 3 * 64 * 1024];
        let expected = asset(&bytes);
        let (progress, receipt) = watch::channel(0);
        verify(
            bytes.as_slice(),
            tokio::io::sink(),
            &expected,
            Some(&progress),
        )
        .await
        .unwrap();
        assert_eq!(*receipt.borrow(), expected.size);
        let (progress, receipt) = watch::channel(0);
        let mut invalid = bytes;
        invalid[0] ^= 1;
        assert!(
            verify(
                invalid.as_slice(),
                tokio::io::sink(),
                &expected,
                Some(&progress)
            )
            .await
            .is_err()
        );
        assert!(*receipt.borrow() < expected.size);
    }

    #[test]
    fn installer_downloads_stay_on_github_https_hosts() {
        let trusted = |url: &str| trusted_download_url(&reqwest::Url::parse(url).unwrap());
        assert!(trusted(
            "https://github.com/Asaiuta/Sumi/releases/download/v1.0.0/Sumi-1.0.0-x64-setup.exe"
        ));
        assert!(trusted(
            "https://release-assets.githubusercontent.com/github-production/1"
        ));
        assert!(!trusted("http://github.com/Asaiuta/Sumi"));
        assert!(!trusted("https://github.com.example.test/Sumi.exe"));
        assert!(!trusted("https://evilgithubusercontent.com/Sumi.exe"));
    }

    #[tokio::test]
    async fn invalid_body_never_replaces_a_saved_installer_or_leaves_parts() {
        let directory = tempfile::tempdir().unwrap();
        let expected = asset(b"sumi installer");
        let path = directory.path().join(&expected.name);
        fs::write(&path, b"previous").await.unwrap();
        for (body, reason) in [
            (b"sumi installeR".as_slice(), "checksum"),
            (b"sumi", "incomplete"),
            (b"sumi installer!", "larger"),
        ] {
            let error = stage(body, directory.path(), &expected, watch::channel(0).0)
                .await
                .unwrap_err();
            assert!(error.to_string().contains(reason), "{error:#}");
            assert_eq!(fs::read(&path).await.unwrap(), b"previous");
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        }
    }

    #[tokio::test]
    async fn cancellation_during_stalled_body_removes_only_its_own_file() {
        let directory = tempfile::tempdir().unwrap();
        let expected = asset(b"sumi installer");
        let (mut server, body) = tokio::io::duplex(64);
        server.write_all(b"sumi").await.unwrap();
        let (progress, mut received) = watch::channel(0);
        let mut task = Box::pin(stage(body, directory.path(), &expected, progress));
        tokio::select! {
            _ = received.changed() => assert_eq!(*received.borrow(), 4),
            _ = &mut task => panic!("the response should still be pending"),
        }
        drop(task);
        let result = stage(
            b"sumi installer".as_slice(),
            directory.path(),
            &expected,
            watch::channel(0).0,
        )
        .await
        .unwrap();
        assert_eq!(fs::read(result.0).await.unwrap(), b"sumi installer");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn launch_failure_is_visible_and_retry_revalidates_the_saved_package() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let body = b"sumi installer";
        let expected = asset(body);
        let saved = stage(body.as_slice(), dir, &expected, watch::channel(0).0)
            .await
            .unwrap();
        let message = saved
            .launch(|_| Err(std::io::Error::other("test launch error")))
            .unwrap_err();
        assert!(message.contains(&saved.0.display().to_string()));
        assert!(message.contains("test launch error"));
        fs::write(dir.join("Sumi-old.part"), b"partial")
            .await
            .unwrap();
        fs::write(dir.join("Sumi-1.0.0-x64-setup.exe"), b"old")
            .await
            .unwrap();
        fs::write(dir.join("other.txt"), b"other").await.unwrap();
        clean_stale(dir, "1.0.0").await;
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 2);
        assert!(dir.join("other.txt").exists());
        let retry = || download(&expected, reqwest::Client::new(), dir, watch::channel(0).0);
        assert_eq!(retry().await.unwrap().0, saved.0);
        fs::write(&saved.0, b"sumi installeR").await.unwrap();
        assert!(retry().await.is_err());
        clean_stale(dir, "2.0.0").await;
        assert!(!saved.0.exists());
    }
}

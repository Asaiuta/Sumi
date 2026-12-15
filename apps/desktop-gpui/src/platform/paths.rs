use anyhow::{Context, Result};
use std::path::PathBuf;

pub(crate) fn data_directory() -> Result<PathBuf> {
    std::env::var_os("SUMI_DATA_DIR")
        .map(PathBuf::from)
        .or_else(default_data_directory)
        .context("Set SUMI_DATA_DIR or a supported platform data directory")
}

#[cfg(windows)]
fn default_data_directory() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("Sumi"))
}

#[cfg(target_os = "linux")]
fn default_data_directory() -> Option<PathBuf> {
    linux_data_directory(
        std::env::var_os("XDG_DATA_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

#[cfg(not(any(windows, target_os = "linux")))]
fn default_data_directory() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "linux")]
fn linux_data_directory(xdg_data_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg_data_home
        .filter(|path| path.is_absolute())
        .map(|path| path.join("Sumi"))
        .or_else(|| {
            home.filter(|path| path.is_absolute())
                .map(|path| path.join(".local").join("share").join("Sumi"))
        })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::linux_data_directory;
    use std::path::PathBuf;

    #[test]
    fn uses_absolute_xdg_data_home_before_home_fallback() {
        assert_eq!(
            linux_data_directory(
                Some(PathBuf::from("/var/tmp/user-data")),
                Some(PathBuf::from("/home/sumi")),
            ),
            Some(PathBuf::from("/var/tmp/user-data/Sumi")),
        );
    }

    #[test]
    fn ignores_relative_xdg_data_home_and_uses_home_fallback() {
        assert_eq!(
            linux_data_directory(
                Some(PathBuf::from("relative/data")),
                Some(PathBuf::from("/home/sumi")),
            ),
            Some(PathBuf::from("/home/sumi/.local/share/Sumi")),
        );
    }

    #[test]
    fn rejects_missing_or_relative_data_roots() {
        assert_eq!(
            linux_data_directory(Some(PathBuf::from("relative/data")), None),
            None,
        );
    }
}

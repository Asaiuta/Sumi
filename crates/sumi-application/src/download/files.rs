//! Durable publication and ownership records; filesystem effects belong to the download worker.
use serde::{Deserialize, Serialize};
use std::fs;
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct OwnedFile {
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
    pub(crate) modified: SystemTime,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Published {
    pub path: PathBuf,
    pub owned: Vec<OwnedFile>,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Publication {
    pub(crate) expected: OwnedFile,
    pub(crate) previous: Option<OwnedFile>,
    pub(crate) temporary: OwnedFile,
    pub(crate) sidecars: Vec<(String, String)>,
    pub(crate) warning: Option<String>,
}

impl OwnedFile {
    pub(crate) fn matches_path(&self, path: &Path) -> std::io::Result<bool> {
        Ok(self.path == path && self.matches()?)
    }
    pub(crate) fn matches(&self) -> std::io::Result<bool> {
        let meta = match fs::symlink_metadata(&self.path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        Ok(meta.is_file()
            && !meta.file_type().is_symlink()
            && meta.len() == self.size
            && meta.modified()? == self.modified)
    }
}

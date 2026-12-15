//! Bounded, coalescing disk writer shared by UI preferences and search history.
use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

pub(crate) const MAX_BYTES: u64 = 64 * 1024;
const WRITE_QUIET_PERIOD: Duration = Duration::from_millis(250);

pub struct JsonStore<T> {
    pub initial: T,
    pub errors: async_channel::Receiver<crate::i18n::Message>,
    pending: Arc<Mutex<Option<T>>>,
    wake: Option<mpsc::SyncSender<()>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl<T: Default + Serialize + DeserializeOwned + Send + 'static> JsonStore<T> {
    /// Startup reads precede the UI event loop. All subsequent writes run off it.
    pub fn open(path: PathBuf, label: &'static str) -> Result<Self> {
        let (errors_tx, errors) = async_channel::bounded(1);
        let initial = read(&path).unwrap_or_else(|error| {
            log::error!("Cannot load {label}: {error:#}");
            let _ = errors_tx.try_send(crate::tm!("json_store.could_not_read", label = label));
            T::default()
        });
        let pending = Arc::new(Mutex::new(None::<T>));
        let work = pending.clone();
        let (wake, receiver) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name(format!("native-json-{label}"))
            .spawn(move || {
                let flush = || {
                    let value = work.lock().ok().and_then(|mut value| value.take());
                    if let Some(value) = value
                        && let Err(error) = write(&path, &value)
                    {
                        log::error!("Cannot save {label}: {error:#}");
                        let _ = errors_tx
                            .try_send(crate::tm!("json_store.could_not_save", label = label));
                    }
                };
                loop {
                    match receiver.recv() {
                        Ok(()) => {
                            let disconnected = loop {
                                match receiver.recv_timeout(WRITE_QUIET_PERIOD) {
                                    Ok(()) => continue,
                                    Err(mpsc::RecvTimeoutError::Timeout) => break false,
                                    Err(mpsc::RecvTimeoutError::Disconnected) => break true,
                                }
                            };
                            flush();
                            if disconnected {
                                break;
                            }
                        }
                        Err(_) => {
                            flush();
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            initial,
            errors,
            pending,
            wake: Some(wake),
            worker: Some(worker),
        })
    }

    pub fn save(&self, value: T) {
        if let Ok(mut pending) = self.pending.lock() {
            *pending = Some(value);
        }
        if let Some(wake) = &self.wake {
            let _ = wake.try_send(());
        }
    }
}
impl<T> Drop for JsonStore<T> {
    fn drop(&mut self) {
        self.wake.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn read<T: Default + DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(read_optional(path, MAX_BYTES)?.unwrap_or_default())
}

pub(crate) fn read_optional<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "JSON document exceeds size limit"
    );
    Ok(Some(serde_json::from_slice(&bytes)?))
}
pub(crate) fn write<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    write_bounded(path, value, MAX_BYTES)
}

pub(crate) fn check_size<T: Serialize>(value: &T) -> Result<()> {
    ensure!(
        serde_json::to_vec(value)?.len() as u64 <= MAX_BYTES,
        crate::tr!("json_store.settings_exceed_the_size_limit")
    );
    Ok(())
}

pub(crate) fn write_bounded<T: Serialize>(path: &Path, value: &T, limit: u64) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "JSON document exceeds size limit"
    );
    fs::create_dir_all(path.parent().context("JSON path has no parent")?)?;
    let temporary = path.with_extension(format!("{}.tmp", rand::random::<u64>()));
    let result = (|| {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.context("Replace JSON document atomically")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn last_edit_and_clear_survive_close_and_reopen() {
        let directory = std::env::temp_dir().join(format!(
            "native-json-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let path = directory.join("preferences.json");
        {
            let store = JsonStore::<Vec<String>>::open(path.clone(), "测试配置").unwrap();
            for i in 0..100 {
                store.save(vec![format!("value {i}")]);
            }
            store.save(vec!["latest".into()]);
        }
        {
            let store = JsonStore::<Vec<String>>::open(path.clone(), "测试配置").unwrap();
            assert_eq!(store.initial, ["latest"]);
            store.save(Vec::new());
        }
        assert!(read::<Vec<String>>(&path).unwrap().is_empty());
        write(&path, &["preserved"]).unwrap();
        assert!(write(&path, &["x".repeat(MAX_BYTES as usize)]).is_err());
        assert_eq!(read::<Vec<String>>(&path).unwrap(), ["preserved"]);
        fs::remove_dir_all(directory).unwrap();
    }
}

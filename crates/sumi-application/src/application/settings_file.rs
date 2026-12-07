//! Durable application settings. Runtime publication follows successful replacement.
use parking_lot::Mutex;
use serde::{Serialize, de::DeserializeOwned};
use std::{io::Read, path::PathBuf};

const MAX_BYTES: usize = 128 * 1024;

pub(crate) struct SettingsFile<T> {
    value: Mutex<T>,
    path: PathBuf,
}

impl<T: Clone + Default + Serialize + DeserializeOwned> SettingsFile<T> {
    pub(crate) fn load(path: PathBuf) -> Self {
        let value = std::fs::File::open(&path)
            .ok()
            .and_then(|file| {
                let mut bytes = Vec::new();
                file.take((MAX_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .ok()?;
                if bytes.len() > MAX_BYTES {
                    log::warn!("Application settings exceed the size limit; using defaults");
                    return None;
                }
                serde_json::from_slice(&bytes)
                    .map_err(|error| {
                        log::warn!("Invalid application settings ({error}); using defaults");
                    })
                    .ok()
            })
            .unwrap_or_default();
        Self {
            value: Mutex::new(value),
            path,
        }
    }

    pub(crate) fn get(&self) -> T {
        self.value.lock().clone()
    }

    #[cfg(test)]
    pub(crate) fn update(&self, next: T, apply: impl FnOnce(&T)) -> Result<T, String> {
        self.change(
            |value| {
                *value = next;
                Ok(())
            },
            apply,
        )
    }

    /// Read/modify/persist on one lock, so disjoint field edits cannot lose updates.
    pub(crate) fn change(
        &self,
        change: impl FnOnce(&mut T) -> Result<(), String>,
        apply: impl FnOnce(&T),
    ) -> Result<T, String> {
        let mut current = self.value.lock();
        let mut next = current.clone();
        change(&mut next)?;
        let bytes = serde_json::to_vec_pretty(&next)
            .map_err(|error| format!("Failed to encode application settings: {error}"))?;
        if bytes.len() > MAX_BYTES {
            return Err("Application settings exceed the size limit".into());
        }
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                format!("Failed to create application settings directory: {error}")
            })?;
        }
        crate::atomic_file::write(&self.path, &bytes)?;
        *current = next.clone();
        apply(&next);
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::SettingsFile;
    use serde::{Deserialize, Serialize};
    use std::sync::{Arc, Barrier};

    #[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
    struct Values {
        first: u32,
        second: u32,
    }

    #[test]
    fn concurrent_field_changes_preserve_both_and_rejected_changes_do_not_publish() {
        let path =
            std::env::temp_dir().join(format!("sumi-settings-{}.json", rand::random::<u64>()));
        let store = Arc::new(SettingsFile::<Values>::load(path.clone()));
        let barrier = Arc::new(Barrier::new(2));
        std::thread::scope(|scope| {
            for first in [true, false] {
                let store = store.clone();
                let barrier = barrier.clone();
                scope.spawn(move || {
                    barrier.wait();
                    store
                        .change(
                            |value| {
                                if first {
                                    value.first = 7
                                } else {
                                    value.second = 11
                                };
                                Ok(())
                            },
                            |_| {},
                        )
                        .unwrap();
                });
            }
        });
        let expected = Values {
            first: 7,
            second: 11,
        };
        assert_eq!(store.get(), expected);
        assert_eq!(SettingsFile::<Values>::load(path.clone()).get(), expected);
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            store
                .change(
                    |value| {
                        value.first = 0;
                        Err("invalid".into())
                    },
                    |_| panic!("must not publish")
                )
                .is_err()
        );
        assert_eq!(store.get(), expected);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn oversized_file_falls_back_and_oversized_update_preserves_previous_value() {
        let path = std::env::temp_dir().join(format!(
            "sumi-settings-bound-{}.json",
            rand::random::<u64>()
        ));
        let store = SettingsFile::<String>::load(path.clone());
        store.update("retained".into(), |_| {}).unwrap();
        assert!(
            store
                .update("x".repeat(super::MAX_BYTES), |_| panic!("must not publish"))
                .is_err()
        );
        assert_eq!(store.get(), "retained");
        assert_eq!(SettingsFile::<String>::load(path.clone()).get(), "retained");
        std::fs::write(&path, vec![b' '; super::MAX_BYTES + 1]).unwrap();
        assert_eq!(SettingsFile::<String>::load(path.clone()).get(), "");
        std::fs::remove_file(path).unwrap();
    }
}

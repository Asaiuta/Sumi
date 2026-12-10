//! Per-directory, per-login-session single instance with an explicit HWND-ready
//! handoff. Acquisition happens before Runtime::launch and creates no threads.
use std::{
    fs::{self, OpenOptions},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    sync::atomic::{AtomicU32, AtomicU64, Ordering},
};

use anyhow::{Context, Result, bail, ensure};
use windows::{
    Win32::{
        Foundation::{
            ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE,
            LPARAM, SetLastError, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
        },
        Storage::FileSystem::{
            FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        },
        System::{
            Memory::{
                CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
                PAGE_READWRITE, UnmapViewOfFile,
            },
            Threading::{
                CreateEventW, CreateMutexW, GetCurrentProcessId, ResetEvent, SetEvent,
                WaitForSingleObject,
            },
        },
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, GetWindowThreadProcessId, IsWindow, RegisterWindowMessageW,
            SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT, SendMessageTimeoutW, WM_COPYDATA,
        },
    },
    core::PCWSTR,
};

const READY_TIMEOUT_MS: u32 = 15_000;
const SEND_TIMEOUT_MS: u32 = 1_500;
const SHARED_VERSION: u32 = 1;
pub const ORPHEUS_COPYDATA_TAG: usize = 0x5355_4f52;

#[repr(C)]
pub(super) struct CopyDataStruct {
    pub(super) dw_data: usize,
    pub(super) cb_data: u32,
    pub(super) lp_data: *const std::ffi::c_void,
}

#[repr(C)]
struct Shared {
    pid: AtomicU32,
    version: AtomicU32,
    hwnd: AtomicU64,
}

/// Kernel handles and the atomic shared mapping are safe to retain in an Arc.
/// No thread owns the mutex: its named-object lifetime is the instance lease.
/// Keep this object until AppRuntime has completely shut down.
pub struct Instance {
    shared: SharedMapping,
    ready: OwnedHandle,
    wake_message: u32,
    primary: bool,
    // Close this last, after the rendezvous objects are released.
    _mutex: OwnedHandle,
}

impl Instance {
    #[cfg(test)]
    pub fn acquire(directory: &Path) -> Result<Option<Self>> {
        Self::acquire_with_activation(directory, None)
    }

    pub fn acquire_with_activation(
        directory: &Path,
        activation: Option<&crate::orpheus_protocol::ActivationRequest>,
    ) -> Result<Option<Self>> {
        Self::acquire_with_timeout(directory, READY_TIMEOUT_MS, activation)
    }

    fn acquire_with_timeout(
        directory: &Path,
        ready_timeout_ms: u32,
        activation: Option<&crate::orpheus_protocol::ActivationRequest>,
    ) -> Result<Option<Self>> {
        let key = directory_key(directory)?;
        let name = format!("Local\\Sumi-{key}");
        let mutex_name = wide(&name);
        // GetLastError must be sampled immediately: CreateMutex succeeds both
        // for a new object and for a handle to the existing instance's object.
        let (mutex, primary) = unsafe {
            SetLastError(ERROR_SUCCESS);
            let handle = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()))
                .context("create instance mutex")?;
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            (OwnedHandle::from_raw_handle(handle.0), !existed)
        };
        let ready_name = wide(&format!("{name}-ready"));
        // SAFETY: successful CreateEventW transfers a new, uniquely owned kernel handle.
        let ready = unsafe {
            OwnedHandle::from_raw_handle(
                CreateEventW(None, true, false, PCWSTR(ready_name.as_ptr()))
                    .context("create instance readiness event")?
                    .0,
            )
        };
        let shared = SharedMapping::new(&format!("{name}-state"))?;
        let message_name = wide(&format!("Sumi-{key}-show-v1"));
        let wake_message = unsafe { RegisterWindowMessageW(PCWSTR(message_name.as_ptr())) };
        ensure!(
            wake_message != 0,
            "could not register instance wake message"
        );
        let instance = Self {
            shared,
            ready,
            wake_message,
            primary,
            _mutex: mutex,
        };
        if primary {
            unsafe { ResetEvent(HANDLE(instance.ready.as_raw_handle())) }
                .context("reset instance readiness")?;
            let state = instance.shared.get();
            state.hwnd.store(0, Ordering::Release);
            state.version.store(SHARED_VERSION, Ordering::Release);
            state
                .pid
                .store(unsafe { GetCurrentProcessId() }, Ordering::Release);
            return Ok(Some(instance));
        }
        instance.wake_existing(ready_timeout_ms, activation)?;
        Ok(None)
    }

    pub fn wake_message(&self) -> u32 {
        self.wake_message
    }

    /// Call after NativeHost::install succeeds and the event receiver is ready.
    /// Publishing the HWND before signaling closes the early-second-launch race.
    pub fn mark_ready(&self, hwnd: isize) -> Result<()> {
        ensure!(
            self.primary,
            "only the primary instance can publish readiness"
        );
        let hwnd = HWND(hwnd as _);
        let mut pid = 0;
        unsafe {
            ensure!(
                IsWindow(Some(hwnd)).as_bool(),
                "cannot publish an invalid main window"
            );
            ensure!(
                GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0 && pid == GetCurrentProcessId(),
                "main window belongs to another process"
            );
        }
        let state = self.shared.get();
        state.hwnd.store(hwnd.0 as usize as u64, Ordering::Release);
        if let Err(error) = unsafe { SetEvent(HANDLE(self.ready.as_raw_handle())) } {
            state.hwnd.store(0, Ordering::Release);
            return Err(error).context("publish instance readiness");
        }
        Ok(())
    }

    fn wake_existing(
        &self,
        ready_timeout_ms: u32,
        activation: Option<&crate::orpheus_protocol::ActivationRequest>,
    ) -> Result<()> {
        // This wait runs only in the short-lived second process, before GPUI
        // starts. Timeout is an error, never a falsely acknowledged wakeup.
        match unsafe { WaitForSingleObject(HANDLE(self.ready.as_raw_handle()), ready_timeout_ms) } {
            WAIT_OBJECT_0 => {}
            WAIT_TIMEOUT => bail!(
                "the existing instance did not publish its window within {ready_timeout_ms} ms"
            ),
            _ => {
                return Err(windows::core::Error::from_thread())
                    .context("wait for the existing instance");
            }
        }
        let state = self.shared.get();
        ensure!(
            state.version.load(Ordering::Acquire) == SHARED_VERSION,
            "incompatible instance rendezvous data"
        );
        let pid = state.pid.load(Ordering::Acquire);
        let raw_hwnd = state.hwnd.load(Ordering::Acquire);
        ensure!(
            pid != 0 && raw_hwnd != 0 && raw_hwnd <= usize::MAX as u64,
            "existing instance has no ready window"
        );
        let hwnd = HWND(raw_hwnd as usize as _);
        let mut actual_pid = 0;
        unsafe {
            ensure!(
                IsWindow(Some(hwnd)).as_bool()
                    && GetWindowThreadProcessId(hwnd, Some(&mut actual_pid)) != 0
                    && actual_pid == pid,
                "existing instance window has already exited"
            );
            // Restrict the foreground grant to the actual owner. Windows may
            // deny it when this launch itself lacks foreground permission; still
            // deliver Show so the first process can restore its visible window.
            if let Err(error) = AllowSetForegroundWindow(pid) {
                log::debug!("could not grant foreground activation to process {pid}: {error}");
            }
            let mut acknowledged = 0;
            SetLastError(ERROR_SUCCESS);
            let delivered = if let Some(activation) = activation {
                let uri = activation
                    .uri()
                    .encode_utf16()
                    .chain(Some(0))
                    .collect::<Vec<_>>();
                let data = CopyDataStruct {
                    dw_data: ORPHEUS_COPYDATA_TAG,
                    cb_data: u32::try_from(uri.len() * size_of::<u16>())
                        .context("Orpheus URI payload is too large")?,
                    lp_data: uri.as_ptr().cast(),
                };
                // WM_COPYDATA is marshalled by Windows across process
                // boundaries. The receiver copies the bounded URI into its
                // owner channel before returning the enqueue acknowledgement.
                SendMessageTimeoutW(
                    hwnd,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM((&data as *const CopyDataStruct) as isize),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                    SEND_TIMEOUT_MS,
                    Some(&mut acknowledged),
                )
            } else {
                SendMessageTimeoutW(
                    hwnd,
                    self.wake_message,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK | SMTO_ERRORONEXIT,
                    SEND_TIMEOUT_MS,
                    Some(&mut acknowledged),
                )
            };
            ensure!(
                delivered.0 != 0,
                "existing instance did not accept the wake message within {SEND_TIMEOUT_MS} ms (Win32 {})",
                GetLastError().0
            );
            ensure!(
                acknowledged == 1,
                "existing instance could not enqueue the wake action"
            );
        }
        Ok(())
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        if self.primary {
            let _ = unsafe { ResetEvent(HANDLE(self.ready.as_raw_handle())) };
            self.shared.get().hwnd.store(0, Ordering::Release);
            self.shared.get().pid.store(0, Ordering::Release);
        }
    }
}

struct SharedMapping {
    address: usize,
    _mapping: OwnedHandle,
}
impl SharedMapping {
    fn new(name: &str) -> Result<Self> {
        let name = wide(name);
        // SAFETY: successful CreateFileMappingW returns a new kernel handle owned here.
        let mapping = unsafe {
            OwnedHandle::from_raw_handle(
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    None,
                    PAGE_READWRITE,
                    0,
                    size_of::<Shared>() as u32,
                    PCWSTR(name.as_ptr()),
                )
                .context("create instance rendezvous mapping")?
                .0,
            )
        };
        let view = unsafe {
            MapViewOfFile(
                HANDLE(mapping.as_raw_handle()),
                FILE_MAP_ALL_ACCESS,
                0,
                0,
                size_of::<Shared>(),
            )
        };
        ensure!(
            !view.Value.is_null(),
            "could not map instance rendezvous data"
        );
        Ok(Self {
            address: view.Value as usize,
            _mapping: mapping,
        })
    }

    fn get(&self) -> &Shared {
        // SAFETY: page-aligned, shared read/write memory of size Shared remains
        // mapped for this owner's lifetime. Fresh mappings are zero-initialized;
        // all fields have valid zero representations and every access is atomic.
        unsafe { &*(self.address as *const Shared) }
    }
}
impl Drop for SharedMapping {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.address as _,
            });
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn directory_key(directory: &Path) -> Result<String> {
    fs::create_dir_all(directory)
        .with_context(|| format!("create data directory {}", directory.display()))?;
    let directory_handle = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(directory)
        .with_context(|| format!("open data directory {}", directory.display()))?;
    let mut identity = FILE_ID_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(directory_handle.as_raw_handle()),
            FileIdInfo,
            (&mut identity as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    }
    .context("read data directory identity")?;
    // File identity resolves junctions, relative components, case and alternate
    // drive/UNC spellings without lossy UTF-16 -> Unicode -> lowercase conversion.
    let mut bytes = [0u8; 24];
    bytes[..8].copy_from_slice(&identity.VolumeSerialNumber.to_le_bytes());
    bytes[8..].copy_from_slice(&identity.FileId.Identifier);
    Ok(format!("{:016x}", stable_hash(&bytes)))
}

fn stable_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Directory(PathBuf);
    impl Directory {
        fn new() -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("sumi-instance-test-{}-{stamp}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn stable_hash_uses_published_fnv1a_vectors() {
        assert_eq!(stable_hash(b""), 0xcbf29ce484222325);
        assert_eq!(stable_hash(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(stable_hash(b"hello"), 0xa430d84680aabd0b);
        assert_ne!(stable_hash(b"a/b"), stable_hash(b"a/c"));
    }

    #[test]
    fn equivalent_directory_paths_share_the_same_identity() {
        let directory = Directory::new();
        let nested = directory.0.join("nested");
        fs::create_dir(&nested).unwrap();
        let key = directory_key(&directory.0).unwrap();
        assert_eq!(key, directory_key(&directory.0.join(".")).unwrap());
        assert_eq!(key, directory_key(&nested.join("..")).unwrap());
        assert_eq!(
            key,
            directory_key(&fs::canonicalize(&directory.0).unwrap()).unwrap()
        );
        assert_ne!(key, directory_key(&nested).unwrap());
    }

    #[test]
    fn early_second_launch_times_out_instead_of_claiming_a_lost_wakeup() {
        let directory = Directory::new();
        let first = Instance::acquire(&directory.0).unwrap().unwrap();
        assert!(Instance::acquire_with_timeout(&directory.0, 0, None).is_err());
        assert!(first.mark_ready(0).is_err());
        drop(first);
        // All mapping, readiness and mutex handles have been reclaimed.
        assert!(Instance::acquire(&directory.0).unwrap().is_some());
    }

    #[test]
    fn instance_ownership_can_be_retained_in_a_thread_safe_arc() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Instance>();
    }
}

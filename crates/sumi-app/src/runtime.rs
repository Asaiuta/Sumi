use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, LineWriter, Write};
use std::path::{Path, PathBuf};

pub use audio_engine_core::runtime::flush_subnormal_sample;
pub use audio_runtime_paths::{
    ENV_AUDIO_APP_DATA_DIR, ENV_AUDIO_APP_DB_PATH, ENV_AUDIO_CACHE_DIR, ENV_AUDIO_LOG_DIR,
    ENV_AUDIO_LOUDNESS_DB_PATH, ENV_AUDIO_SETTINGS_PATH, FILE_AUDIO_SETTINGS, FILE_ONLINE_SETTINGS,
};

const DEFAULT_APP_DIR_NAME: &str = "AudioPlayer";

static PANIC_HOOK: std::sync::Once = std::sync::Once::new();
// The callback hook cannot format or log; a later non-real-time panic log reports this count.
static DEFERRED_AUDIO_PANICS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

thread_local! {
    static REALTIME_AUDIO_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Initialize both float mode and the operating system's audio scheduling
/// class once on the actual output thread, before entering the callback guard.
pub fn audio_thread_init() {
    audio_engine_core::runtime::audio_thread_init();
    #[cfg(windows)]
    realtime::initialize();
    REALTIME_AUDIO_THREAD.with(|is_audio_thread| is_audio_thread.set(true));
}

#[cfg(windows)]
mod realtime {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{
        AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority,
        GetCurrentThread, SetThreadPriority, AVRT_PRIORITY_HIGH, THREAD_PRIORITY_HIGHEST,
    };

    struct AudioScheduling(HANDLE);

    impl AudioScheduling {
        fn register() -> Self {
            let mut task = 0;
            // SAFETY: task names are terminated static UTF-16 strings, the
            // index is writable, and this call registers the calling thread.
            let handle = unsafe {
                let mut handle =
                    AvSetMmThreadCharacteristicsW(windows_sys::core::w!("Pro Audio"), &mut task);
                if handle.is_null() {
                    handle =
                        AvSetMmThreadCharacteristicsW(windows_sys::core::w!("Audio"), &mut task);
                }
                if handle.is_null() {
                    // GetCurrentThread returns a handle, unlike a thread ID.
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                } else {
                    AvSetMmThreadPriority(handle, AVRT_PRIORITY_HIGH);
                }
                handle
            };
            Self(handle)
        }
    }

    impl Drop for AudioScheduling {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the registration is owned by this thread-local
                // value and is reverted once on the same output thread.
                unsafe {
                    AvRevertMmThreadCharacteristics(self.0);
                }
            }
        }
    }

    thread_local! {
        static SCHEDULING: AudioScheduling = AudioScheduling::register();
    }

    pub(super) fn initialize() {
        SCHEDULING.with(|_| {});
    }
}

#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub app_data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub cover_cache_dir: PathBuf,
    pub log_dir: PathBuf,
    pub settings_path: PathBuf,
    pub loudness_db_path: PathBuf,
    pub app_db_path: PathBuf,
}

impl RuntimePaths {
    /// Native desktop layout, supplied explicitly to avoid process environment
    /// mutation when several isolated runtimes are created in one process.
    pub fn in_directory(app_data_dir: impl Into<PathBuf>) -> Self {
        let app_data_dir = app_data_dir.into();
        Self {
            cache_dir: app_data_dir.join("cache"),
            cover_cache_dir: app_data_dir.join("cache/local-cover-art"),
            log_dir: app_data_dir.join("logs"),
            settings_path: app_data_dir.join(FILE_AUDIO_SETTINGS),
            loudness_db_path: app_data_dir.join("loudness.db"),
            app_db_path: app_data_dir.join("app.db"),
            app_data_dir,
        }
    }

    pub fn resolve() -> Self {
        let app_data_dir =
            read_path_env(ENV_AUDIO_APP_DATA_DIR).unwrap_or_else(default_app_data_dir);
        let mut paths = Self::in_directory(app_data_dir);
        let default_cache_dir = paths.app_data_dir.join("cache");
        paths.cache_dir = read_path_env(ENV_AUDIO_CACHE_DIR).unwrap_or(default_cache_dir);
        paths.cover_cache_dir = paths.cache_dir.join("local-cover-art");
        paths.log_dir =
            read_path_env(ENV_AUDIO_LOG_DIR).unwrap_or_else(|| paths.app_data_dir.join("logs"));
        paths.settings_path = read_path_env(ENV_AUDIO_SETTINGS_PATH)
            .unwrap_or_else(|| paths.app_data_dir.join(FILE_AUDIO_SETTINGS));
        paths.loudness_db_path = read_path_env(ENV_AUDIO_LOUDNESS_DB_PATH)
            .unwrap_or_else(|| paths.app_data_dir.join("loudness.db"));
        paths.app_db_path = read_path_env(ENV_AUDIO_APP_DB_PATH)
            .unwrap_or_else(|| paths.app_data_dir.join("app.db"));
        paths
    }

    pub fn ensure(&self) -> Result<(), String> {
        ensure_dir(&self.app_data_dir)?;
        ensure_dir(&self.cache_dir)?;
        ensure_dir(&self.log_dir)?;
        ensure_parent_dir(&self.settings_path)?;
        ensure_parent_dir(&self.loudness_db_path)?;
        ensure_parent_dir(&self.app_db_path)?;
        Ok(())
    }

    pub fn server_log_path(&self) -> PathBuf {
        self.log_dir.join("audio_server.log")
    }
}

/// Exclusive ownership of an application's persistent directory. The OS releases
/// the lock on close/crash; the marker file is never deleted while another owner
/// could be opening it. Keep this owner alive until every writer has joined.
pub struct DataDirectoryLease {
    _file: File,
}

impl DataDirectoryLease {
    pub fn acquire(directory: &Path) -> Result<Self, String> {
        ensure_dir(directory)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join(".sumi.lock"))
            .map_err(|error| format!("Open application data lock: {error}"))?;
        file.try_lock().map_err(|error| {
            format!("Application data directory is already in use or cannot be locked: {error}")
        })?;
        Ok(Self { _file: file })
    }
}

pub fn init_file_logger(paths: &RuntimePaths) -> Result<(), String> {
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.server_log_path())
        .map_err(|e| format!("Failed to open server log file: {}", e))?;

    let mut builder =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));
    builder.format_timestamp_millis();
    builder.target(env_logger::Target::Pipe(Box::new(TeeWriter::new(log_file))));
    builder
        .try_init()
        .map_err(|e| format!("Failed to initialize logger: {}", e))?;
    install_panic_hook();
    Ok(())
}

fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        std::panic::set_hook(Box::new(|panic| {
            if REALTIME_AUDIO_THREAD
                .try_with(|is_audio_thread| is_audio_thread.get())
                .unwrap_or(false)
            {
                DEFERRED_AUDIO_PANICS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return;
            }

            let current = std::thread::current();
            let thread_name = current.name().unwrap_or("unnamed");
            let deferred_audio_panics =
                DEFERRED_AUDIO_PANICS.swap(0, std::sync::atomic::Ordering::Relaxed);
            log::error!(
                "Panic on thread '{}' ({:?}); deferred audio-thread panics={}: {}",
                thread_name,
                current.id(),
                deferred_audio_panics,
                panic
            );
        }));
    });
}

fn read_path_env(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|value| !value.as_os_str().is_empty())
}

fn default_app_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = read_path_env("LOCALAPPDATA") {
            return local.join(DEFAULT_APP_DIR_NAME);
        }
        if let Some(roaming) = read_path_env("APPDATA") {
            return roaming.join(DEFAULT_APP_DIR_NAME);
        }
    }

    if let Some(xdg_data_home) = read_path_env("XDG_DATA_HOME") {
        return xdg_data_home.join(DEFAULT_APP_DIR_NAME);
    }

    if let Some(home_dir) = read_path_env("HOME") {
        return home_dir
            .join(".local")
            .join("share")
            .join(DEFAULT_APP_DIR_NAME);
    }

    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".audio_player")
}

fn ensure_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| {
        format!(
            "Failed to create runtime directory '{}': {}",
            path.display(),
            e
        )
    })
}

fn ensure_parent_dir(path: &Path) -> Result<(), String> {
    match path.parent() {
        Some(parent) => ensure_dir(parent),
        None => Ok(()),
    }
}

struct TeeWriter {
    file: LineWriter<File>,
    stderr: io::Stderr,
}

impl TeeWriter {
    fn new(file: File) -> Self {
        Self {
            file: LineWriter::new(file),
            stderr: io::stderr(),
        }
    }
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stderr.write_all(buf)?;
        self.file.write_all(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stderr.flush()?;
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_lease_excludes_another_owner_and_releases_on_drop() {
        let root = env::temp_dir().join(format!("sumi-lease-{}", rand::random::<u64>()));
        let first = DataDirectoryLease::acquire(&root).expect("first owner");
        assert!(DataDirectoryLease::acquire(&root).is_err());
        let other = root.join("independent");
        let independent = DataDirectoryLease::acquire(&other).expect("distinct directory");
        drop(first);
        let replacement = DataDirectoryLease::acquire(&root).expect("released ownership");
        drop(replacement);
        drop(independent);
        fs::remove_dir_all(root).expect("remove fixture");
    }

    #[test]
    fn explicit_paths_preserve_native_filenames_without_environment_changes() {
        let before = env::var_os(ENV_AUDIO_APP_DB_PATH);
        let first = RuntimePaths::in_directory("first");
        let second = RuntimePaths::in_directory("second");
        assert_eq!(first.app_db_path, Path::new("first").join("app.db"));
        assert_eq!(
            second.loudness_db_path,
            Path::new("second").join("loudness.db")
        );
        assert_eq!(env::var_os(ENV_AUDIO_APP_DB_PATH), before);
    }
}

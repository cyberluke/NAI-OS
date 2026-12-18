use notify_debouncer_full::{
    DebounceEventResult, Debouncer, FileIdMap, new_debouncer,
    notify::{ReadDirectoryChangesWatcher, RecursiveMode},
};
use seelen_core::system_state::FolderType;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        LazyLock, Once,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    time::Duration,
};
use tauri::Manager;

use crate::{
    app::get_app_handle,
    error::{Result, ResultLogExt},
    event_manager,
    utils::lock_free::TracedMutex,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserFoldersManagerEvent {
    FolderChanged(FolderType),
}

/// Set once the first (potentially slow, huge/deep trees or slow/unavailable paths)
/// indexing of the known user folders has finished.
static INITIALIZED: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub struct FolderDetails {
    pub path: PathBuf,
    pub content: Vec<PathBuf>,
    /// `None` when the folder could not be watched (missing path, denied access, etc).
    /// The already scanned content is still served in that case.
    _watcher: Option<Debouncer<ReadDirectoryChangesWatcher, FileIdMap>>,
}

#[derive(Debug)]
pub struct UserFoldersManager {
    pub folders: HashMap<FolderType, FolderDetails>,
}

unsafe impl Send for UserFoldersManager {}
unsafe impl Send for UserFoldersManagerEvent {}

event_manager!(UserFoldersManager, UserFoldersManagerEvent);

impl UserFoldersManager {
    /// Blocks until the manager is built, prefer [`Self::is_initialized`] + this, or
    /// [`Self::init_in_background`], on paths that shouldn't wait (like IPC commands).
    pub fn instance() -> &'static TracedMutex<Self> {
        static USER_FOLDERS_MANAGER: LazyLock<TracedMutex<UserFoldersManager>> =
            LazyLock::new(|| {
                let manager = TracedMutex::new(UserFoldersManager::new());
                INITIALIZED.store(true, Ordering::Release);
                manager
            });
        &USER_FOLDERS_MANAGER
    }

    /// Indexing the known user folders scans and starts watching all of them, which on
    /// some systems takes a long time (huge trees, slow/unavailable paths). Doing that
    /// lazily from an IPC command left widgets waiting forever on `get_user_folder_content`,
    /// so the work is done once on a background thread instead.
    pub fn init_in_background() {
        static SPAWNED: Once = Once::new();
        SPAWNED.call_once(|| {
            std::thread::spawn(|| {
                let _ = Self::instance();
                // widgets that got an empty list while this was running are updated by these
                for &folder_type in FolderType::values() {
                    Self::send(UserFoldersManagerEvent::FolderChanged(folder_type));
                }
            });
        });
    }

    pub fn is_initialized() -> bool {
        INITIALIZED.load(Ordering::Acquire)
    }

    fn get_path_from_folder(folder_type: &FolderType) -> Option<PathBuf> {
        let resolver = get_app_handle().path();
        match folder_type {
            FolderType::Recent => {
                Some(resolver.data_dir().ok()?.join("Microsoft\\Windows\\Recent"))
            }
            FolderType::Desktop => resolver.desktop_dir().ok(),
            FolderType::Downloads => resolver.download_dir().ok(),
            FolderType::Documents => resolver.document_dir().ok(),
            FolderType::Pictures => resolver.picture_dir().ok(),
            FolderType::Videos => resolver.video_dir().ok(),
            FolderType::Music => resolver.audio_dir().ok(),
        }
    }

    fn get_folder_content(base_path: PathBuf, folder_type: FolderType) -> Result<Vec<PathBuf>> {
        // Recent is a flat folder of .lnk shortcuts; others are scanned up to 5 levels deep
        // to avoid exploding on large/deep folder trees.
        let max_depth = match folder_type {
            FolderType::Recent => 1,
            _ => 5,
        };

        let mut list = Vec::new();

        for entry in walkdir::WalkDir::new(&base_path)
            .follow_links(false)
            .max_depth(max_depth)
            .into_iter()
            .filter_entry(|e| !is_ignored_entry(e.path()))
            .filter_map(|e| e.ok())
        {
            // `DirEntry::file_type` is cached from the directory listing on Windows
            // (FindFirstFile/FindNextFile attributes), so this avoids a metadata syscall
            // per entry — `path.is_file()` would issue one. `into_path` additionally
            // avoids cloning the path.
            if !entry.file_type().is_file() || is_ignored_file(entry.path()) {
                continue;
            }

            list.push(entry.into_path());
        }

        Ok(list)
    }

    fn create_folder_watcher(
        path: &PathBuf,
        folder_type: FolderType,
    ) -> Result<Debouncer<ReadDirectoryChangesWatcher, FileIdMap>> {
        // Short debounce: bursts (editors, build tools, downloads) are already coalesced by
        // the debouncer itself, and the actual rescan runs on the dedicated worker thread,
        // so a small window only makes the widget lists fresher without extra rescans.
        let mut debouncer = new_debouncer(
            Duration::from_millis(300),
            Some(Duration::from_millis(100)),
            move |result: DebounceEventResult| match result {
                Ok(_events) => {
                    Self::request_rescan(folder_type);
                }
                Err(errors) => {
                    log::error!("Folder Watcher Error for {:?}: {errors:?}", folder_type);
                }
            },
        )?;
        debouncer.watch(path, RecursiveMode::Recursive)?;
        Ok(debouncer)
    }

    /// Enqueues a re-scan on the dedicated worker thread. The debouncer callback only does
    /// this channel send (microseconds), so a slow scan never blocks the notify-rs loop
    /// thread again — the panic source is gone by construction.
    fn request_rescan(folder_type: FolderType) {
        if rescan_tx().send(folder_type).is_err() {
            // Worker died (shouldn't happen): fall back to a synchronous scan so the
            // folder stays fresh instead of silently going stale.
            Self::rescan_folder(folder_type).log_error();
        }
    }

    /// Re-scans a folder and publishes a `FolderChanged` event when its content changed.
    ///
    /// The filesystem walk is performed **without holding the manager lock** (it can take
    /// seconds on huge trees); the lock is only taken for the path lookup and the final
    /// swap, and the replaced content is dropped outside the lock too, so the critical
    /// section stays a few microseconds on any machine.
    fn rescan_folder(folder_type: FolderType) -> Result<()> {
        let path = {
            let manager = Self::instance().lock();
            manager
                .folders
                .get(&folder_type)
                .map(|details| details.path.clone())
        };
        let Some(path) = path else {
            return Ok(());
        };

        let content = Self::get_folder_content(path, folder_type)?;

        let mut old_content = None;
        let changed = {
            let mut manager = Self::instance().lock();
            let Some(details) = manager.folders.get_mut(&folder_type) else {
                return Ok(());
            };
            let changed = details.content != content;
            if changed {
                // move the old list out so its deallocation happens outside the lock
                old_content = Some(std::mem::replace(&mut details.content, content));
            }
            changed
        };
        // deallocating tens of thousands of PathBufs takes a few ms; do it unlocked
        drop(old_content);

        if changed {
            let _ = Self::event_tx().send(UserFoldersManagerEvent::FolderChanged(folder_type));
        }

        Ok(())
    }

    /// Infallible on purpose: this runs lazily from the `get_user_folder_content` command,
    /// so panicking here would leave that IPC call pending forever and poison the lazy
    /// instance for every later call. Folders that can't be read or watched are skipped or
    /// degraded instead.
    pub fn new() -> Self {
        // Folders are independent, so the initial scan + watcher setup runs in parallel
        // across all cores — huge trees (Documents, Pictures) benefit a lot on multi-core
        // machines, and the 7 folders finish in roughly the time of the slowest one.
        let folders = std::thread::scope(|scope| {
            let handles: Vec<_> = FolderType::values()
                .iter()
                .copied()
                .map(|folder_type| {
                    scope.spawn(move || {
                        let path = Self::get_path_from_folder(&folder_type)?;

                        if !path.is_dir() {
                            log::warn!(
                                "Skipping user folder {folder_type:?}, missing directory: {path:?}"
                            );
                            return None;
                        }

                        let content =
                            Self::get_folder_content(path.clone(), folder_type).unwrap_or_default();
                        // watching is best effort, a folder that can't be watched is still listed
                        let watcher = match Self::create_folder_watcher(&path, folder_type) {
                            Ok(watcher) => Some(watcher),
                            Err(err) => {
                                log::error!(
                                    "Failed to watch user folder {folder_type:?} ({path:?}): {err:?}"
                                );
                                None
                            }
                        };

                        Some((
                            folder_type,
                            FolderDetails {
                                path,
                                content,
                                _watcher: watcher,
                            },
                        ))
                    })
                })
                .collect();

            handles
                .into_iter()
                .filter_map(|handle| handle.join().ok().flatten())
                .collect()
        });

        Self { folders }
    }
}

/// Lazily spawns the single rescan worker and returns its channel sender.
fn rescan_tx() -> &'static Sender<FolderType> {
    static TX: LazyLock<Sender<FolderType>> = LazyLock::new(|| {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("user-folders-rescan".to_string())
            .spawn(move || rescan_worker(rx))
            .log_error();
        tx
    });
    &TX
}

/// Serial rescan worker with burst coalescing:
///
/// - All requests that arrive while a scan batch runs are merged into the next batch,
///   so a folder is scanned at most once per batch (hyperclicks never pile up work).
/// - Folders in a batch are scanned in parallel (bounded by `FolderType::values()`),
///   so simultaneous changes across several folders use all cores.
/// - The worker never holds the manager lock while walking, so it can never trip the
///   `TracedMutex` timeout watchdog.
fn rescan_worker(rx: Receiver<FolderType>) {
    let mut pending: HashSet<FolderType> = HashSet::new();
    while let Ok(folder_type) = rx.recv() {
        pending.insert(folder_type);
        while let Ok(folder_type) = rx.try_recv() {
            pending.insert(folder_type);
        }

        // Scans can take a long time; requests arriving meanwhile are picked up below
        // and coalesced into the next batch.
        while !pending.is_empty() {
            let batch: Vec<FolderType> = pending.drain().collect();
            std::thread::scope(|scope| {
                for &folder_type in &batch {
                    scope.spawn(move || {
                        UserFoldersManager::rescan_folder(folder_type).log_error();
                    });
                }
            });
            while let Ok(folder_type) = rx.try_recv() {
                pending.insert(folder_type);
            }
        }
    }
}

/// Returns true if the entry should be excluded from the file list.
/// When applied via `filter_entry`, returning true for a directory prunes its entire subtree.
fn is_ignored_entry(path: &std::path::Path) -> bool {
    static IGNORED_LOWER: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
        HashSet::from([
            // Dev artifact & dependency directories (all lowercase for case-insensitive matching)
            "node_modules",
            "target",
            "dist",
            "build",
            "out",
            "obj",
            "bin",
            "packages",
            "__pycache__",
            "venv",
            ".venv",
            "env",
            "vendor",
            "site-packages",
            "deriveddata",
            ".turbo",
            ".parcel-cache",
            ".pnpm-store",
            ".npm",
            ".yarn",
            ".cargo",
            ".rustup",
            ".gradle",
            ".m2",
            // VCS
            ".git",
            ".svn",
            ".hg",
            // IDE/editor/backup/history
            ".idea",
            ".vscode",
            ".vscode-insiders",
            ".next",
            "backups",
            "history",
            "workspacestorage",
            "globalstorage",
            "cacheddata",
            "cachedextensionvsixs",
            "cachedextensions",
            "extensions",
            // Cache / browser / logs / temp
            ".cache",
            "cache",
            "code cache",
            "gpucache",
            "dawncache",
            "service worker",
            "blob_storage",
            "crashdumps",
            "logs",
            "tmp",
            "temp",
            "__macosx",
            // Windows system
            "$recycle.bin",
            "system volume information",
            "windowsapps",
            "microsoftedgebackups",
        ])
    });

    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| IGNORED_LOWER.contains(name.to_ascii_lowercase().as_str()))
}

fn is_ignored_file(path: &std::path::Path) -> bool {
    static IGNORED: &[&str] = &[
        // Temp / backup
        "ini",
        "dat",
        "bak",
        "tmp",
        "temp",
        "old",
        "swp",
        "save",
        // Crash / memory dumps
        "dmp",
        "blk",
        // In-progress downloads
        "download",
        "crdownload",
        "part",
        // Lock / pid files
        "lock",
        "pid",
        // Log files
        "log",
        // Database / cache files
        "db",
        "sqlite",
        "sqlite3",
        "ldb",
        // Build artifacts
        "obj",
        "pdb",
        "ilk",
        "exp",
        "iobj",
        "ipdb",
        // Windows shortcut noise (internet shortcuts, not file shortcuts)
        "url",
        // System / driver files
        "dll",
        "sys",
        "lib",
        "cat",
        "inf",
        "winmd",
        // Certificates & keys
        "pfx",
        "pem",
        "crl",
        "p7b",
        // Checksums
        "sha512",
        "sha256",
        "sha1",
        "md5",
        // Game / engine packages
        "pak",
        "pck",
        "vdf",
        // iTunes library metadata
        "itdb",
        "itl",
        // Compiled shader cache
        "fxo",
        // Numbered / no-semantic extension (autotools, Python dist)
        "0",
        "1",
        "2",
        "3",
        "4",
        "5",
        "6",
        "7",
        "8",
        "9",
        // Obscure image formats (raw scientific / legacy)
        "pbm",
        "pgm",
        "ppm",
        "ras",
        "sgi",
        "xbm",
        "xpm",
        // Obscure / legacy audio formats
        "8svx",
        "hcom",
        "sndt",
        "voc",
        "spx",
        "aifc",
    ];

    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return true; // filter files without extension
    };

    // Backup files can have numbers in their name (e.g. 1, 2, 3, etc.)
    // `get(..3)` is byte-boundary safe: a multi-byte prefix can't match ASCII "bak".
    if ext
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bak"))
    {
        return true;
    }

    // No allocation per file: case-insensitive compare against the static list instead
    // of lowercasing the extension into a fresh String for a HashMap lookup.
    IGNORED
        .iter()
        .any(|&ignored| ext.eq_ignore_ascii_case(ignored))
}

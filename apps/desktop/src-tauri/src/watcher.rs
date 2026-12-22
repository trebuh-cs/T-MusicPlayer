//! Real-time filesystem watcher for registered music folders using `notify`.
//!
//! Debounces rapid filesystem bursts (e.g. downloading or copying large audio files)
//! and automatically rescans changed folders, emitting `"library-changed"` to the UI.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use t_music_core::models::MusicFolder;
use t_music_core::scanner::is_supported_audio_file;
use tauri::{AppHandle, Emitter, Manager};

use crate::commands;
use crate::db::Database;

pub struct FolderWatcherManager {
    watcher: Mutex<Option<RecommendedWatcher>>,
    watched_paths: Mutex<HashSet<PathBuf>>,
    stop_flag: Arc<Mutex<bool>>,
}

impl FolderWatcherManager {
    pub fn start(app: AppHandle, initial_folders: Vec<MusicFolder>) -> Self {
        let (tx, rx) = mpsc::channel::<()>();
        let stop_flag = Arc::new(Mutex::new(false));
        let stop_bg = Arc::clone(&stop_flag);

        let watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
            let Ok(event) = res else {
                return;
            };
            let interesting_kind = matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            );
            if !interesting_kind {
                return;
            }
            let touches_audio = event.paths.iter().any(|p| {
                is_supported_audio_file(p) || p.is_dir() || p.extension().is_none()
            });
            if touches_audio {
                let _ = tx.send(());
            }
        })
        .ok();

        // Debounced background rescan thread (850ms quiet period after last FS event).
        std::thread::spawn(move || {
            let mut dirty_since: Option<Instant> = None;
            loop {
                if *stop_bg.lock().unwrap_or_else(|e| e.into_inner()) {
                    break;
                }
                let timeout = if dirty_since.is_some() {
                    Duration::from_millis(250)
                } else {
                    Duration::from_secs(2)
                };
                match rx.recv_timeout(timeout) {
                    Ok(()) => {
                        dirty_since = Some(Instant::now());
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(last) = dirty_since {
                            if last.elapsed() >= Duration::from_millis(850) {
                                dirty_since = None;
                                let db = app.state::<Database>();
                                if let Ok(report) = commands::rescan_library_internal(&db) {
                                    if report.tracks_added > 0
                                        || report.tracks_updated > 0
                                        || report.tracks_removed > 0
                                    {
                                        let _ = app.emit("library-changed", report);
                                    }
                                }
                            }
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        });

        let mgr = Self {
            watcher: Mutex::new(watcher),
            watched_paths: Mutex::new(HashSet::new()),
            stop_flag,
        };
        mgr.sync_folders(&initial_folders);
        mgr
    }

    /// Synchronizes the watched directories with the current list of registered folders.
    pub fn sync_folders(&self, folders: &[MusicFolder]) {
        let Ok(mut guard) = self.watcher.lock() else {
            return;
        };
        let Some(ref mut watcher) = *guard else {
            return;
        };
        let Ok(mut watched) = self.watched_paths.lock() else {
            return;
        };

        let desired: HashSet<PathBuf> = folders
            .iter()
            .map(|f| PathBuf::from(&f.path))
            .filter(|p| p.is_dir())
            .collect();

        // Unwatch removed folders
        let to_remove: Vec<PathBuf> = watched.difference(&desired).cloned().collect();
        for path in to_remove {
            let _ = watcher.unwatch(&path);
            watched.remove(&path);
        }

        // Watch newly added folders
        for path in desired {
            if !watched.contains(&path) {
                if watcher.watch(&path, RecursiveMode::Recursive).is_ok() {
                    watched.insert(path);
                }
            }
        }
    }

    pub fn stop(&self) {
        if let Ok(mut f) = self.stop_flag.lock() {
            *f = true;
        }
        if let Ok(mut guard) = self.watcher.lock() {
            *guard = None;
        }
    }
}

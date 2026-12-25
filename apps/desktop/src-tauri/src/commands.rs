//! Tauri IPC commands exposing library management, WMP playlist import, playlists, and settings.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use t_music_core::loudness::{analyze_file_lufs, detect_actual_container_extension};
use t_music_core::models::{
    AuthResponse, DetectedPlaylistFile, ExactDuplicateGroup, HealthTrackItem,
    ImportPlaylistReport, LibraryHealthReport, LoudnessAnalysisReport, MisnamedContainerIssue,
    NearDuplicateGroup, ParsedPlaylist, Playlist, ScanReport, ServerHealth, Track,
};
use t_music_core::scanner::{compute_file_hash, extract_track_metadata, scan_directory};
use t_music_core::wmp::{export_m3u8, is_supported_playlist_file, parse_playlist_file};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use uuid::Uuid;

use crate::db::{Database, LibrarySnapshot, UpsertOutcome};
use crate::sync::{self, SyncSummary};
use crate::watcher::FolderWatcherManager;

#[tauri::command]
pub fn get_library(db: State<'_, Database>) -> Result<LibrarySnapshot, String> {
    db.get_library_snapshot()
}

#[tauri::command]
pub fn add_music_folder(
    db: State<'_, Database>,
    watcher: State<'_, FolderWatcherManager>,
    path: String,
) -> Result<ScanReport, String> {
    let folder_path = Path::new(&path);
    if !folder_path.is_dir() {
        return Err(format!("Selected path is not a directory: {path}"));
    }

    let canonical = folder_path
        .canonicalize()
        .unwrap_or_else(|_| folder_path.to_path_buf());
    let clean_path = strip_windows_verbatim_prefix(&canonical);
    let folder = db.register_folder(&clean_path)?;

    if let Ok(all_folders) = db.list_folders() {
        watcher.sync_folders(&all_folders);
    }

    let (added, updated, removed) = scan_single_folder(&db, &folder.id, Path::new(&clean_path))?;
    let total_tracks = db.count_tracks()?;

    Ok(ScanReport {
        folders_scanned: 1,
        tracks_added: added,
        tracks_updated: updated,
        tracks_removed: removed,
        total_tracks,
    })
}

#[tauri::command]
pub fn remove_music_folder(
    db: State<'_, Database>,
    watcher: State<'_, FolderWatcherManager>,
    folder_id: String,
) -> Result<(), String> {
    db.remove_folder(&folder_id)?;
    if let Ok(all_folders) = db.list_folders() {
        watcher.sync_folders(&all_folders);
    }
    Ok(())
}

pub(crate) fn rescan_library_internal(db: &Database) -> Result<ScanReport, String> {
    let folders = db.list_folders()?;
    let mut tracks_added = 0;
    let mut tracks_updated = 0;
    let mut tracks_removed = 0;

    for folder in &folders {
        let path = Path::new(&folder.path);
        let (added, updated, removed) = scan_single_folder(db, &folder.id, path)?;
        tracks_added += added;
        tracks_updated += updated;
        tracks_removed += removed;
    }

    let total_tracks = db.count_tracks()?;
    Ok(ScanReport {
        folders_scanned: folders.len(),
        tracks_added,
        tracks_updated,
        tracks_removed,
        total_tracks,
    })
}

#[tauri::command]
pub fn rescan_library(db: State<'_, Database>) -> Result<ScanReport, String> {
    rescan_library_internal(&db)
}

#[tauri::command]
pub fn detect_wmp_playlists(db: State<'_, Database>) -> Result<Vec<DetectedPlaylistFile>, String> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(music_dir) = dirs::audio_dir() {
        roots.push(music_dir.join("Playlists"));
        roots.push(music_dir);
    }
    if let Ok(folders) = db.list_folders() {
        for folder in folders {
            roots.push(PathBuf::from(folder.path));
        }
    }

    let mut seen_paths = HashSet::new();
    let mut detected = Vec::new();

    for root in roots {
        if !root.is_dir() {
            continue;
        }
        collect_playlists_recursive(&root, 0, 3, &mut seen_paths, &mut detected);
    }

    detected.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(detected)
}

#[tauri::command]
pub fn preview_playlist_file(path: String) -> Result<ParsedPlaylist, String> {
    parse_playlist_file(Path::new(&path)).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn import_playlist_file(
    db: State<'_, Database>,
    path: String,
    custom_name: Option<String>,
) -> Result<ImportPlaylistReport, String> {
    let parsed = parse_playlist_file(Path::new(&path)).map_err(|e| e.to_string())?;
    let playlist_name = custom_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| parsed.name.clone());

    let mut track_ids = Vec::new();
    let mut missing_entries = Vec::new();

    for entry in &parsed.entries {
        if !entry.exists {
            missing_entries.push(entry.raw_src.clone());
            continue;
        }
        let Some(resolved) = &entry.resolved_path else {
            missing_entries.push(entry.raw_src.clone());
            continue;
        };

        let resolved_path = Path::new(resolved);
        match ensure_track_indexed(&db, None, resolved_path) {
            Ok((track_id, _)) => track_ids.push(track_id),
            Err(_) => missing_entries.push(entry.raw_src.clone()),
        }
    }

    let source_type = match parsed.format.as_str() {
        "wpl" | "zpl" => "wmp",
        _ => "m3u",
    };

    let created = db.create_playlist(&playlist_name, "", source_type, Some(&path))?;
    let playlist = if track_ids.is_empty() {
        created
    } else {
        db.add_tracks_to_playlist(&created.id, &track_ids)?
    };

    Ok(ImportPlaylistReport {
        imported_count: track_ids.len(),
        playlist,
        missing_entries,
    })
}

#[tauri::command]
pub fn create_playlist(
    db: State<'_, Database>,
    name: String,
    description: Option<String>,
) -> Result<Playlist, String> {
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return Err("Playlist name cannot be empty".to_string());
    }
    db.create_playlist(clean_name, description.as_deref().unwrap_or(""), "custom", None)
}

#[tauri::command]
pub fn rename_playlist(
    db: State<'_, Database>,
    playlist_id: String,
    name: String,
) -> Result<Playlist, String> {
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return Err("Playlist name cannot be empty".to_string());
    }
    db.rename_playlist(&playlist_id, clean_name)
}

#[tauri::command]
pub fn delete_playlist(db: State<'_, Database>, playlist_id: String) -> Result<(), String> {
    db.delete_playlist(&playlist_id)
}

#[tauri::command]
pub fn get_playlist_tracks(
    db: State<'_, Database>,
    playlist_id: String,
) -> Result<Vec<Track>, String> {
    db.get_playlist_tracks(&playlist_id)
}

#[tauri::command]
pub fn add_tracks_to_playlist(
    db: State<'_, Database>,
    playlist_id: String,
    track_ids: Vec<String>,
) -> Result<Playlist, String> {
    db.add_tracks_to_playlist(&playlist_id, &track_ids)
}

#[tauri::command]
pub fn remove_track_from_playlist(
    db: State<'_, Database>,
    playlist_id: String,
    track_id: String,
) -> Result<Playlist, String> {
    db.remove_track_from_playlist(&playlist_id, &track_id)
}

#[tauri::command]
pub fn reorder_playlist_tracks(
    db: State<'_, Database>,
    playlist_id: String,
    ordered_track_ids: Vec<String>,
) -> Result<Vec<Track>, String> {
    db.reorder_playlist_tracks(&playlist_id, &ordered_track_ids)
}

#[tauri::command]
pub fn export_playlist_m3u8(
    db: State<'_, Database>,
    playlist_id: String,
    dest_path: String,
) -> Result<(), String> {
    let playlist = db.get_playlist(&playlist_id)?;
    let tracks = db.get_playlist_tracks(&playlist_id)?;
    let content = export_m3u8(&playlist.name, &tracks);
    fs::write(&dest_path, content).map_err(|e| format!("Failed to export playlist: {e}"))
}

#[tauri::command]
pub fn toggle_favorite(db: State<'_, Database>, track_id: String) -> Result<bool, String> {
    db.toggle_favorite(&track_id)
}

#[tauri::command]
pub fn record_play(
    db: State<'_, Database>,
    track_id: String,
    is_manual: Option<bool>,
) -> Result<Track, String> {
    db.record_play(&track_id, is_manual.unwrap_or(false))
}

#[tauri::command]
pub fn record_skip(
    db: State<'_, Database>,
    track_id: String,
    from_auto_playlist: Option<bool>,
) -> Result<Track, String> {
    db.record_skip(&track_id, from_auto_playlist.unwrap_or(false))
}

#[tauri::command]
pub fn reset_auto_playlist_stats(
    db: State<'_, Database>,
) -> Result<t_music_core::models::AutoPlaylistConfig, String> {
    db.reset_auto_playlist_stats()
}

#[tauri::command]
pub fn set_track_auto_excluded(
    db: State<'_, Database>,
    track_id: String,
    excluded: bool,
) -> Result<Track, String> {
    db.set_track_auto_excluded(&track_id, excluded)
}

#[tauri::command]
pub fn get_auto_playlist_config(
    db: State<'_, Database>,
) -> Result<t_music_core::models::AutoPlaylistConfig, String> {
    db.get_auto_playlist_config()
}

#[tauri::command]
pub fn save_auto_playlist_config(
    db: State<'_, Database>,
    config: t_music_core::models::AutoPlaylistConfig,
) -> Result<t_music_core::models::AutoPlaylistConfig, String> {
    db.save_auto_playlist_config(&config)
}

#[tauri::command]
pub fn save_setting(
    db: State<'_, Database>,
    key: String,
    value: String,
) -> Result<(), String> {
    db.save_setting(&key, &value)
}

#[tauri::command]
pub fn import_cinematic_image(db: State<'_, Database>, path: String) -> Result<String, String> {
    let img_path = Path::new(&path);
    let data = fs::read(img_path).map_err(|e| format!("Failed to read image file: {e}"))?;
    let mime = match img_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("gif") => "image/gif",
        _ => return Err("Unsupported image format. Please choose PNG, JPG, WebP, SVG, or GIF.".to_string()),
    };

    let hash = format!("cinematic-custom-{}", Uuid::new_v4());
    db.save_cover(&hash, mime, &data)?;
    Ok(hash)
}

#[tauri::command]
pub fn set_window_fullscreen(window: WebviewWindow, fullscreen: bool) -> Result<bool, String> {
    window
        .set_fullscreen(fullscreen)
        .map_err(|e| format!("Failed to set fullscreen: {e}"))?;
    window
        .is_fullscreen()
        .map_err(|e| format!("Failed to read fullscreen state: {e}"))
}

#[tauri::command]
pub fn is_window_fullscreen(window: WebviewWindow) -> Result<bool, String> {
    window
        .is_fullscreen()
        .map_err(|e| format!("Failed to read fullscreen state: {e}"))
}

#[tauri::command]
pub fn close_app_window(window: WebviewWindow) -> Result<(), String> {
    window
        .destroy()
        .map_err(|e| format!("Failed to close window: {e}"))
}

#[tauri::command]
pub async fn server_health(server_url: String) -> Result<ServerHealth, String> {
    sync::check_health(&server_url).await
}

#[tauri::command]
pub async fn server_login(
    db: State<'_, Database>,
    server_url: String,
    username: String,
    password: String,
) -> Result<AuthResponse, String> {
    sync::login(&db, &server_url, &username, &password).await
}

#[tauri::command]
pub async fn server_register(
    db: State<'_, Database>,
    server_url: String,
    username: String,
    password: String,
    invite_code: Option<String>,
) -> Result<AuthResponse, String> {
    sync::register(&db, &server_url, &username, &password, invite_code.as_deref()).await
}

#[tauri::command]
pub fn server_logout(db: State<'_, Database>) -> Result<(), String> {
    sync::logout(&db)
}

#[tauri::command]
pub async fn sync_with_server(
    app: tauri::AppHandle,
    db: State<'_, Database>,
) -> Result<SyncSummary, String> {
    sync::sync_library(&app, &db).await
}

#[tauri::command]
pub async fn upload_app_download(
    db: State<'_, Database>,
    platform: String,
    file_path: String,
) -> Result<String, String> {
    sync::upload_app_download(&db, &platform, &file_path).await
}

#[tauri::command]
pub fn save_track_edit(
    db: State<'_, Database>,
    track_id: String,
    speed: f32,
    gain_db: f32,
    trim_start_ms: u64,
    trim_end_ms: Option<u64>,
) -> Result<Track, String> {
    db.save_track_edit(&track_id, speed, gain_db, trim_start_ms, trim_end_ms)
}

#[tauri::command]
pub fn reset_track_edit(db: State<'_, Database>, track_id: String) -> Result<Track, String> {
    db.reset_track_edit(&track_id)
}

#[tauri::command]
pub fn reveal_track_in_explorer(db: State<'_, Database>, track_id: String) -> Result<(), String> {
    let Some(file_path) = db.get_track_file_path(&track_id)? else {
        return Err("Track not found".to_string());
    };
    if file_path.starts_with("remote://") {
        return Err("This track is streamed from your home server and has no local file path.".to_string());
    }
    let path = Path::new(&file_path);
    if !path.exists() {
        return Err(format!("File no longer exists on disk: {file_path}"));
    }

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", file_path))
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-R", &file_path])
            .spawn()
            .map_err(|e| format!("Failed to open Finder: {e}"))?;
        Ok(())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_string_lossy()
            .into_owned();
        std::process::Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .map_err(|e| format!("Failed to open file manager: {e}"))?;
        Ok(())
    }
}

#[tauri::command]
pub async fn export_track_as_mp3(
    db: State<'_, Database>,
    track_id: String,
    dest_path: String,
) -> Result<String, String> {
    sync::export_track_as_mp3(&db, &track_id, &dest_path).await
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LoudnessProgressEvent {
    pub current: usize,
    pub total: usize,
    pub analyzed: usize,
    pub failed: usize,
    pub done: bool,
}

/// Measures integrated ITU-R BS.1770-4 loudness (LUFS) for a single local track on demand.
#[tauri::command]
pub async fn analyze_track_loudness(
    app: AppHandle,
    track_id: String,
) -> Result<Track, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Database>();
        let Some((file_path, is_remote, existing)) = db.get_track_loudness_info(&track_id)? else {
            return Err("Track not found".to_string());
        };
        if let Some(lufs) = existing {
            return db.set_track_loudness(&track_id, lufs);
        }
        if is_remote {
            return Err("Loudness analysis requires a local audio file".to_string());
        }
        let lufs = analyze_file_lufs(Path::new(&file_path))?;
        db.set_track_loudness(&track_id, lufs)
    })
    .await
    .map_err(|e| format!("Loudness worker failed: {e}"))?
}

/// Analyzes integrated LUFS loudness for all unmeasured local tracks with live progress events.
#[tauri::command]
pub async fn analyze_library_loudness(app: AppHandle) -> Result<LoudnessAnalysisReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Database>();
        let pending = db.list_tracks_needing_loudness()?;
        let total = pending.len();
        let mut analyzed = 0usize;
        let mut failed = 0usize;

        for (idx, (id, file_path)) in pending.into_iter().enumerate() {
            let p = Path::new(&file_path);
            if p.is_file() {
                match analyze_file_lufs(p) {
                    Ok(lufs) => {
                        if db.set_track_loudness(&id, lufs).is_ok() {
                            analyzed += 1;
                        } else {
                            failed += 1;
                        }
                    }
                    Err(_) => {
                        failed += 1;
                    }
                }
            } else {
                failed += 1;
            }

            if idx % 3 == 0 || idx + 1 == total {
                let _ = app.emit(
                    "loudness-progress",
                    LoudnessProgressEvent {
                        current: idx + 1,
                        total,
                        analyzed,
                        failed,
                        done: idx + 1 == total,
                    },
                );
            }
        }

        let remaining = db.list_tracks_needing_loudness().map(|v| v.len()).unwrap_or(0);
        let _ = app.emit(
            "loudness-progress",
            LoudnessProgressEvent {
                current: total,
                total,
                analyzed,
                failed,
                done: true,
            },
        );

        Ok(LoudnessAnalysisReport {
            analyzed,
            failed,
            total_remaining: remaining,
        })
    })
    .await
    .map_err(|e| format!("Batch loudness analysis failed: {e}"))?
}

fn normalize_text_key(s: &str) -> String {
    s.to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Inspects the entire library for exact/near duplicates, misnamed containers, broken files,
/// missing metadata/artwork, low bitrates, and unanalyzed loudness.
#[tauri::command]
pub async fn analyze_library_health(app: AppHandle) -> Result<LibraryHealthReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Database>();
        let mut rows = db.list_health_tracks()?;

        let total_tracks = rows.len();
        let mut analyzed_loudness_count = 0usize;
        let mut unanalyzed_loudness_count = 0usize;
        let mut missing_artwork_count = 0usize;
        let mut missing_files = Vec::new();
        let mut missing_metadata = Vec::new();
        let mut low_bitrate_tracks = Vec::new();
        let mut misnamed_containers = Vec::new();

        // Populate missing SHA-256 content hashes for local files so exact duplicate detection is 100% accurate.
        for (item, hash_opt) in &mut rows {
            if item.loudness_lufs.is_some() {
                analyzed_loudness_count += 1;
            } else if !item.is_remote {
                unanalyzed_loudness_count += 1;
            }

            if item.cover_hash.is_none() {
                missing_artwork_count += 1;
            }

            let is_missing_meta = item.artist.eq_ignore_ascii_case("Unknown Artist")
                || item.album.eq_ignore_ascii_case("Unknown Album")
                || item.duration_ms == 0;
            if is_missing_meta {
                missing_metadata.push(item.clone());
            }

            if let Some(br) = item.bitrate_kbps {
                let is_lossy = matches!(
                    item.format.as_str(),
                    "mp3" | "aac" | "m4a" | "ogg" | "opus" | "webm"
                );
                if is_lossy && br > 0 && br < 160 {
                    low_bitrate_tracks.push(item.clone());
                }
            }

            if !item.is_remote {
                let p = Path::new(&item.file_path);
                if !p.is_file() {
                    missing_files.push(item.clone());
                } else {
                    if hash_opt.is_none() {
                        if let Ok(h) = compute_file_hash(p) {
                            let _ = db.set_track_content_hash(&item.id, &h);
                            *hash_opt = Some(h);
                        }
                    }

                    if let (Some(cur_ext), Some(detected_ext)) = (
                        p.extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.to_ascii_lowercase()),
                        detect_actual_container_extension(p),
                    ) {
                        let compatible = cur_ext == detected_ext
                            || (detected_ext == "ogg" && cur_ext == "opus")
                            || (detected_ext == "m4a" && cur_ext == "aac");
                        if !compatible {
                            misnamed_containers.push(MisnamedContainerIssue {
                                track: item.clone(),
                                current_ext: cur_ext,
                                detected_ext: detected_ext.to_string(),
                            });
                        }
                    }
                }
            }
        }

        // Exact duplicates by SHA-256 content hash
        let mut by_hash: HashMap<String, Vec<HealthTrackItem>> = HashMap::new();
        for (item, hash_opt) in &rows {
            if let Some(h) = hash_opt {
                if !h.is_empty() {
                    by_hash.entry(h.clone()).or_default().push(item.clone());
                }
            }
        }
        let mut exact_dup_ids = HashSet::new();
        let mut exact_duplicates: Vec<ExactDuplicateGroup> = by_hash
            .into_iter()
            .filter(|(_, list)| list.len() > 1)
            .map(|(content_hash, mut tracks)| {
                tracks.sort_by(|a, b| {
                    b.playlist_count
                        .cmp(&a.playlist_count)
                        .then_with(|| b.is_favorite.cmp(&a.is_favorite))
                        .then_with(|| b.bitrate_kbps.unwrap_or(0).cmp(&a.bitrate_kbps.unwrap_or(0)))
                });
                for t in &tracks {
                    exact_dup_ids.insert(t.id.clone());
                }
                ExactDuplicateGroup {
                    content_hash,
                    tracks,
                }
            })
            .collect();
        exact_duplicates.sort_by(|a, b| b.tracks.len().cmp(&a.tracks.len()));

        // Near-duplicates by normalized title + artist (excluding pairs already covered by exact duplicates)
        let mut by_title_artist: HashMap<String, Vec<HealthTrackItem>> = HashMap::new();
        for (item, _) in &rows {
            let norm_title = normalize_text_key(&item.title);
            if norm_title.len() < 3 {
                continue;
            }
            let norm_artist = if item.artist.eq_ignore_ascii_case("Unknown Artist") {
                String::new()
            } else {
                normalize_text_key(&item.artist)
            };
            let key = format!("{norm_title}::{norm_artist}");
            by_title_artist.entry(key).or_default().push(item.clone());
        }
        let mut near_duplicates: Vec<NearDuplicateGroup> = by_title_artist
            .into_iter()
            .filter_map(|(key, mut tracks)| {
                if tracks.len() < 2 {
                    return None;
                }
                // Skip if all members are already in a single exact duplicate group
                if tracks.iter().all(|t| exact_dup_ids.contains(&t.id)) {
                    return None;
                }
                tracks.sort_by(|a, b| {
                    b.bitrate_kbps
                        .unwrap_or(0)
                        .cmp(&a.bitrate_kbps.unwrap_or(0))
                        .then_with(|| b.file_size.cmp(&a.file_size))
                });
                let display_label = format!("{} — {}", tracks[0].title, tracks[0].artist);
                Some(NearDuplicateGroup {
                    normalized_key: key,
                    display_label,
                    tracks,
                })
            })
            .collect();
        near_duplicates.sort_by(|a, b| a.display_label.to_lowercase().cmp(&b.display_label.to_lowercase()));

        Ok(LibraryHealthReport {
            total_tracks,
            analyzed_loudness_count,
            unanalyzed_loudness_count,
            exact_duplicates,
            near_duplicates,
            misnamed_containers,
            missing_files,
            missing_metadata,
            missing_artwork_count,
            low_bitrate_tracks,
        })
    })
    .await
    .map_err(|e| format!("Library health analysis failed: {e}"))?
}

/// Keeps `keep_id`, migrates playlist entries/favorites/play counts from `remove_id`,
/// removes `remove_id` from SQLite, and optionally deletes its file from disk.
#[tauri::command]
pub fn resolve_duplicate_track(
    db: State<'_, Database>,
    keep_id: String,
    remove_id: String,
    delete_file: bool,
) -> Result<(), String> {
    let (removed_path, was_remote) = db.merge_and_remove_duplicate_track(&keep_id, &remove_id)?;
    if delete_file && !was_remote {
        let p = Path::new(&removed_path);
        if p.is_file() {
            fs::remove_file(p).map_err(|e| {
                format!("Removed from library, but failed deleting file on disk: {e}")
            })?;
        }
    }
    Ok(())
}

/// Safely renames a misnamed audio file (e.g. `song.mp3` -> `song.m4a`) on disk and updates SQLite in-place.
#[tauri::command]
pub fn fix_misnamed_track_extension(
    db: State<'_, Database>,
    track_id: String,
) -> Result<Track, String> {
    let Some((file_path, is_remote, _)) = db.get_track_loudness_info(&track_id)? else {
        return Err("Track not found".to_string());
    };
    if is_remote {
        return Err("Cannot rename remote-only tracks".to_string());
    }
    let src = Path::new(&file_path);
    if !src.is_file() {
        return Err("Audio file no longer exists on disk".to_string());
    }
    let detected = detect_actual_container_extension(src)
        .ok_or_else(|| "Could not detect actual audio container from magic bytes".to_string())?;
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Invalid file name".to_string())?;
    let parent = src
        .parent()
        .ok_or_else(|| "Invalid file directory".to_string())?;

    let mut dest = parent.join(format!("{stem}.{detected}"));
    if dest.exists() && dest != src {
        let mut n = 2u32;
        while dest.exists() {
            dest = parent.join(format!("{stem} ({n}).{detected}"));
            n += 1;
        }
    }

    fs::rename(src, &dest).map_err(|e| format!("Failed renaming file on disk: {e}"))?;
    let new_path = dest.to_string_lossy().into_owned();
    db.update_track_file_path_and_format(&track_id, &new_path, detected)
}

/// Prunes broken local track entries whose files no longer exist on disk.
#[tauri::command]
pub fn prune_missing_tracks(
    db: State<'_, Database>,
    track_ids: Vec<String>,
) -> Result<usize, String> {
    db.delete_tracks_by_ids(&track_ids)
}

fn scan_single_folder(
    db: &Database,
    folder_id: &str,
    folder_path: &Path,
) -> Result<(usize, usize, usize), String> {
    let audio_files = scan_directory(folder_path);
    let mut present_paths = HashSet::with_capacity(audio_files.len());
    let mut added = 0;
    let mut updated = 0;

    for path in audio_files {
        let path_str = path.to_string_lossy().into_owned();
        present_paths.insert(path_str.to_ascii_lowercase());

        if let Ok((_, outcome)) = ensure_track_indexed(db, Some(folder_id), &path) {
            match outcome {
                UpsertOutcome::Added => added += 1,
                UpsertOutcome::Updated => updated += 1,
                UpsertOutcome::Unchanged => {}
            }
        }
    }

    let removed = db.prune_missing_folder_tracks(folder_id, &present_paths)?;
    Ok((added, updated, removed))
}

fn ensure_track_indexed(
    db: &Database,
    folder_id: Option<&str>,
    path: &Path,
) -> Result<(String, UpsertOutcome), String> {
    let path_str = path.to_string_lossy().into_owned();
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    let size = meta.len();
    let modified_at = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    if let Some((existing_id, old_size, old_mod)) = db.get_track_fingerprint(&path_str)? {
        if old_size == size && old_mod == modified_at {
            if let Some(fid) = folder_id {
                db.attach_track_to_folder(&existing_id, fid)?;
            }
            return Ok((existing_id, UpsertOutcome::Unchanged));
        }
    }

    let (scanned, cover) = extract_track_metadata(path).map_err(|e| e.to_string())?;
    db.upsert_track(folder_id, &scanned, cover.as_ref())
}

fn collect_playlists_recursive(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<DetectedPlaylistFile>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < max_depth {
                collect_playlists_recursive(&path, depth + 1, max_depth, seen, out);
            }
            continue;
        }
        if !is_supported_playlist_file(&path) {
            continue;
        }

        let key = path.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }

        if let Ok(parsed) = parse_playlist_file(&path) {
            out.push(DetectedPlaylistFile {
                name: parsed.name,
                path: parsed.source_path,
                format: parsed.format,
                entry_count: parsed.entries.len(),
            });
        }
    }
}

fn strip_windows_verbatim_prefix(path: &Path) -> String {
    let s = path.to_string_lossy().into_owned();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

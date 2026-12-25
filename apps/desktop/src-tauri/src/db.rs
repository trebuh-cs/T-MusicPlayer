//! Local SQLite persistence for tracks, deduplicated covers, playlists, and settings.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, Row};
use t_music_core::models::{
    AutoPlaylistConfig, HealthTrackItem, MusicFolder, Playlist, ScannedTrack, ServerTrack,
    SyncFavoritePayload, SyncPlaylistPayload, SyncTrackEditPayload, SyncTrackStatsPayload, Track,
};
use t_music_core::scanner::ExtractedCover;
use uuid::Uuid;

/// Local track fields needed during home-server synchronization.
#[derive(Debug, Clone)]
pub struct LocalTrackSyncRow {
    pub id: String,
    pub file_path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub content_hash: Option<String>,
    pub server_track_id: Option<String>,
    pub is_remote: bool,
    pub is_favorite: bool,
    pub favorite_updated_at: i64,
    pub edit_speed: f32,
    pub edit_gain_db: f32,
    pub trim_start_ms: u64,
    pub trim_end_ms: Option<u64>,
    pub edit_updated_at: i64,
    pub play_count: u64,
    pub manual_play_count: u64,
    pub skip_count: u64,
    pub minor_skip_count: u64,
    pub auto_excluded: bool,
    pub last_played_at: i64,
    pub stats_updated_at: i64,
}

/// Local playlist snapshot mapped to server track IDs for sync push.
#[derive(Debug, Clone)]
pub struct LocalPlaylistSyncRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub is_shared: bool,
    pub updated_at: i64,
    pub deleted: bool,
    pub track_server_ids: Vec<String>,
}

/// Thread-safe SQLite database wrapper managed as Tauri application state.
pub struct Database {
    conn: Mutex<Connection>,
}

/// Complete library snapshot returned on application startup and resync.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LibrarySnapshot {
    pub tracks: Vec<Track>,
    pub folders: Vec<MusicFolder>,
    pub playlists: Vec<Playlist>,
    pub settings: HashMap<String, String>,
}

/// Outcome of upserting a scanned track into SQLite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpsertOutcome {
    Added,
    Updated,
    Unchanged,
}

impl Database {
    /// Opens or creates a SQLite library database at `db_path` and initializes schema tables.
    pub fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create database directory: {e}"))?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| format!("Failed to open SQLite database: {e}"))?;
        Self::from_connection(conn)
    }

    /// Wraps an existing SQLite connection (used by unit tests with `:memory:`).
    pub fn from_connection(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;",
        )
        .map_err(|e| format!("Failed to configure SQLite pragmas: {e}"))?;

        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS folders (
                id TEXT PRIMARY KEY,
                path TEXT NOT NULL UNIQUE,
                added_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS covers (
                hash TEXT PRIMARY KEY,
                mime TEXT NOT NULL,
                data BLOB NOT NULL
            );

            CREATE TABLE IF NOT EXISTS tracks (
                id TEXT PRIMARY KEY,
                folder_id TEXT REFERENCES folders(id) ON DELETE CASCADE,
                file_path TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                album TEXT NOT NULL,
                album_artist TEXT,
                track_number INTEGER,
                disc_number INTEGER,
                year INTEGER,
                genre TEXT,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                format TEXT NOT NULL,
                bitrate_kbps INTEGER,
                file_size INTEGER NOT NULL DEFAULT 0,
                modified_at INTEGER NOT NULL DEFAULT 0,
                cover_hash TEXT REFERENCES covers(hash) ON DELETE SET NULL,
                play_count INTEGER NOT NULL DEFAULT 0,
                is_favorite INTEGER NOT NULL DEFAULT 0,
                added_at INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_tracks_folder ON tracks(folder_id);
            CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist);
            CREATE INDEX IF NOT EXISTS idx_tracks_album ON tracks(album);

            CREATE TABLE IF NOT EXISTS playlists (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                source_type TEXT NOT NULL DEFAULT 'custom',
                source_path TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS playlist_tracks (
                playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
                track_id TEXT NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
                position INTEGER NOT NULL,
                added_at INTEGER NOT NULL,
                PRIMARY KEY (playlist_id, track_id)
            );

            CREATE INDEX IF NOT EXISTS idx_playlist_tracks_order
                ON playlist_tracks(playlist_id, position);

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
        )
        .map_err(|e| format!("Failed to initialize SQLite schema: {e}"))?;

        for migration in [
            "ALTER TABLE tracks ADD COLUMN content_hash TEXT",
            "ALTER TABLE tracks ADD COLUMN server_track_id TEXT",
            "ALTER TABLE tracks ADD COLUMN is_remote INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN favorite_updated_at INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN edit_speed REAL NOT NULL DEFAULT 1.0",
            "ALTER TABLE tracks ADD COLUMN edit_gain_db REAL NOT NULL DEFAULT 0.0",
            "ALTER TABLE tracks ADD COLUMN trim_start_ms INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN trim_end_ms INTEGER",
            "ALTER TABLE tracks ADD COLUMN edit_updated_at INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN manual_play_count INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN skip_count INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN minor_skip_count INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN auto_excluded INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN last_played_at INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN stats_updated_at INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE playlists ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE playlists ADD COLUMN is_shared INTEGER NOT NULL DEFAULT 0",
            "ALTER TABLE tracks ADD COLUMN loudness_lufs REAL",
        ] {
            let _ = conn.execute(migration, []);
        }

        let _ = conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_tracks_server_id ON tracks(server_track_id);
             CREATE INDEX IF NOT EXISTS idx_tracks_content_hash ON tracks(content_hash);",
        );

        Ok(())
    }

    /// Returns the complete library state (tracks, folders, playlists, settings).
    pub fn get_library_snapshot(&self) -> Result<LibrarySnapshot, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        Ok(LibrarySnapshot {
            tracks: query_all_tracks(&conn)?,
            folders: query_folders(&conn)?,
            playlists: query_playlists(&conn)?,
            settings: query_settings(&conn)?,
        })
    }

    /// Registers a folder path or returns its existing record.
    pub fn register_folder(&self, path: &str) -> Result<MusicFolder, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        if let Some(existing) = conn
            .query_row(
                "SELECT f.id, f.path, COUNT(t.id), f.added_at
                 FROM folders f
                 LEFT JOIN tracks t ON t.folder_id = f.id
                 WHERE LOWER(f.path) = LOWER(?1)
                 GROUP BY f.id",
                params![path],
                map_folder_row,
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            return Ok(existing);
        }

        let id = Uuid::new_v4().to_string();
        let now = Utc::now().timestamp();
        conn.execute(
            "INSERT INTO folders (id, path, added_at) VALUES (?1, ?2, ?3)",
            params![id, path, now],
        )
        .map_err(|e| e.to_string())?;

        Ok(MusicFolder {
            id,
            path: path.to_string(),
            track_count: 0,
            added_at: now,
        })
    }

    /// Lists all registered folders.
    pub fn list_folders(&self) -> Result<Vec<MusicFolder>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        query_folders(&conn)
    }

    /// Removes a registered folder while preserving any server-synced tracks (converting them to
    /// remote tracks so playlists, favorites, edits, and play stats are never destroyed by CASCADE).
    pub fn remove_folder(&self, folder_id: &str) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        // Detach synced tracks from this folder before deleting the folder row so
        // `tracks.folder_id ON DELETE CASCADE` -> `playlist_tracks ON DELETE CASCADE`
        // never wipes out playlists, favorites, edits, or play stats.
        let synced_rows: Vec<(String, String)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT id, server_track_id
                     FROM tracks
                     WHERE folder_id = ?1 AND server_track_id IS NOT NULL",
                )
                .map_err(|e| e.to_string())?;
            collect_rows(&mut stmt, params![folder_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        };

        for (track_id, srv_id) in synced_rows {
            let remote_path = format!("remote://{srv_id}");
            let conflict_exists: bool = tx
                .query_row(
                    "SELECT 1 FROM tracks WHERE LOWER(file_path) = LOWER(?1) AND id != ?2",
                    params![remote_path, track_id],
                    |_| Ok(true),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .unwrap_or(false);

            if !conflict_exists {
                tx.execute(
                    "UPDATE tracks
                     SET folder_id = NULL, is_remote = 1, file_path = ?1
                     WHERE id = ?2",
                    params![remote_path, track_id],
                )
                .map_err(|e| e.to_string())?;
            }
        }

        tx.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Checks whether a file already exists in SQLite with the exact same `file_size` and `modified_at`.
    pub fn get_track_fingerprint(&self, file_path: &str) -> Result<Option<(String, u64, i64)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT id, file_size, modified_at FROM tracks WHERE LOWER(file_path) = LOWER(?1)",
            params![file_path],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Links an existing track (e.g. previously imported via WMP) to a folder if its folder_id is NULL.
    pub fn attach_track_to_folder(&self, track_id: &str, folder_id: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tracks SET folder_id = COALESCE(folder_id, ?1) WHERE id = ?2",
            params![folder_id, track_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Inserts or updates a scanned track and stores its deduplicated cover artwork if present.
    pub fn upsert_track(
        &self,
        folder_id: Option<&str>,
        scanned: &ScannedTrack,
        cover: Option<&ExtractedCover>,
    ) -> Result<(String, UpsertOutcome), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;

        if let Some((hash, mime, data)) = cover {
            conn.execute(
                "INSERT OR IGNORE INTO covers (hash, mime, data) VALUES (?1, ?2, ?3)",
                params![hash, mime, data],
            )
            .map_err(|e| e.to_string())?;
        }

        let existing: Option<(String, i64, i64)> = conn
            .query_row(
                "SELECT id, file_size, modified_at FROM tracks WHERE LOWER(file_path) = LOWER(?1)",
                params![scanned.file_path],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        if let Some((existing_id, old_size, old_mod)) = existing {
            if old_size == scanned.file_size as i64 && old_mod == scanned.modified_at {
                if let Some(fid) = folder_id {
                    conn.execute(
                        "UPDATE tracks SET folder_id = COALESCE(folder_id, ?1) WHERE id = ?2",
                        params![fid, existing_id],
                    )
                    .map_err(|e| e.to_string())?;
                }
                return Ok((existing_id, UpsertOutcome::Unchanged));
            }

            conn.execute(
                "UPDATE tracks SET
                    folder_id = COALESCE(?1, folder_id),
                    file_path = ?2,
                    title = ?3,
                    artist = ?4,
                    album = ?5,
                    album_artist = ?6,
                    track_number = ?7,
                    disc_number = ?8,
                    year = ?9,
                    genre = ?10,
                    duration_ms = ?11,
                    format = ?12,
                    bitrate_kbps = ?13,
                    file_size = ?14,
                    modified_at = ?15,
                    cover_hash = ?16,
                    content_hash = NULL,
                    server_track_id = NULL
                 WHERE id = ?17",
                params![
                    folder_id,
                    scanned.file_path,
                    scanned.title,
                    scanned.artist,
                    scanned.album,
                    scanned.album_artist,
                    scanned.track_number,
                    scanned.disc_number,
                    scanned.year,
                    scanned.genre,
                    scanned.duration_ms as i64,
                    scanned.format,
                    scanned.bitrate_kbps,
                    scanned.file_size as i64,
                    scanned.modified_at,
                    scanned.cover_hash,
                    existing_id,
                ],
            )
            .map_err(|e| e.to_string())?;

            return Ok((existing_id, UpsertOutcome::Updated));
        }

        // If a previously detached/remote track matches this local file's exact metadata & size
        // (e.g. after removing and re-adding a music folder), re-attach it in place to keep
        // playlists, favorites, edits, and play stats intact instead of minting a duplicate UUID.
        if let Some(remote_id) = conn
            .query_row(
                "SELECT id FROM tracks
                 WHERE is_remote = 1
                   AND file_size = ?1
                   AND LOWER(title) = LOWER(?2)
                   AND LOWER(artist) = LOWER(?3)
                 LIMIT 1",
                params![scanned.file_size as i64, scanned.title, scanned.artist],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            conn.execute(
                "UPDATE tracks SET
                    folder_id = COALESCE(?1, folder_id),
                    file_path = ?2,
                    is_remote = 0,
                    modified_at = ?3,
                    cover_hash = COALESCE(?4, cover_hash)
                 WHERE id = ?5",
                params![
                    folder_id,
                    scanned.file_path,
                    scanned.modified_at,
                    scanned.cover_hash,
                    remote_id,
                ],
            )
            .map_err(|e| e.to_string())?;
            return Ok((remote_id, UpsertOutcome::Updated));
        }

        let id = Uuid::new_v4().to_string();
        let now = Utc::now().timestamp();
        conn.execute(
            "INSERT INTO tracks (
                id, folder_id, file_path, title, artist, album, album_artist,
                track_number, disc_number, year, genre, duration_ms, format,
                bitrate_kbps, file_size, modified_at, cover_hash, play_count,
                is_favorite, added_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12, ?13,
                ?14, ?15, ?16, ?17, 0,
                0, ?18
            )",
            params![
                id,
                folder_id,
                scanned.file_path,
                scanned.title,
                scanned.artist,
                scanned.album,
                scanned.album_artist,
                scanned.track_number,
                scanned.disc_number,
                scanned.year,
                scanned.genre,
                scanned.duration_ms as i64,
                scanned.format,
                scanned.bitrate_kbps,
                scanned.file_size as i64,
                scanned.modified_at,
                scanned.cover_hash,
                now,
            ],
        )
        .map_err(|e| e.to_string())?;

        Ok((id, UpsertOutcome::Added))
    }

    /// Removes tracks belonging to `folder_id` whose paths are no longer present on disk.
    pub fn prune_missing_folder_tracks(
        &self,
        folder_id: &str,
        present_paths_lower: &std::collections::HashSet<String>,
    ) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT id, file_path FROM tracks WHERE folder_id = ?1")
            .map_err(|e| e.to_string())?;

        let rows: Vec<(String, String)> = stmt
            .query_map(params![folder_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let mut removed = 0;
        for (id, path) in rows {
            if !present_paths_lower.contains(&path.to_ascii_lowercase()) {
                conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])
                    .map_err(|e| e.to_string())?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Counts all tracks currently indexed in the library.
    pub fn count_tracks(&self) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        Ok(count as usize)
    }

    /// Looks up the local filesystem path for a track ID (used by the custom `tmusic` protocol).
    pub fn get_track_file_path(&self, track_id: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT file_path FROM tracks WHERE id = ?1",
            params![track_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Looks up cover bytes and MIME type by SHA-256 hash.
    pub fn get_cover(&self, cover_hash: &str) -> Result<Option<(String, Vec<u8>)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT mime, data FROM covers WHERE hash = ?1",
            params![cover_hash],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Saves or replaces a cover image blob under the specified key/hash.
    pub fn save_cover(&self, hash: &str, mime: &str, data: &[u8]) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO covers (hash, mime, data) VALUES (?1, ?2, ?3)",
            params![hash, mime, data],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Toggles `is_favorite` on a track and returns the updated state.
    pub fn toggle_favorite(&self, track_id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let now = Utc::now().timestamp();
        conn.execute(
            "UPDATE tracks
             SET is_favorite = CASE WHEN is_favorite = 1 THEN 0 ELSE 1 END,
                 favorite_updated_at = ?1
             WHERE id = ?2",
            params![now, track_id],
        )
        .map_err(|e| e.to_string())?;

        let fav: i64 = conn
            .query_row(
                "SELECT is_favorite FROM tracks WHERE id = ?1",
                params![track_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok(fav != 0)
    }

    /// Increments `play_count` (and `manual_play_count` when user-selected) and returns the updated `Track`.
    pub fn record_play(&self, track_id: &str, is_manual: bool) -> Result<Track, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let reset_at = read_stats_reset_at(&conn);
        let now = Utc::now().timestamp().max(reset_at);
        conn.execute(
            "UPDATE tracks
             SET play_count = play_count + 1,
                 manual_play_count = manual_play_count + ?1,
                 last_played_at = ?2,
                 stats_updated_at = MAX(stats_updated_at + 1, ?2)
             WHERE id = ?3",
            params![if is_manual { 1 } else { 0 }, now, track_id],
        )
        .map_err(|e| e.to_string())?;

        conn.query_row(
            &format!("SELECT {TRACK_SELECT_COLUMNS} FROM tracks t WHERE t.id = ?1"),
            params![track_id],
            map_track_row,
        )
        .map_err(|e| e.to_string())
    }

    /// Increments skip stats for a track when skipped early:
    /// - `from_auto_playlist = true` counts as a full skip (`skip_count += 1`, weight 1.0).
    /// - `from_auto_playlist = false` counts as a minor skip (`minor_skip_count += 1`, weight 0.1).
    pub fn record_skip(&self, track_id: &str, from_auto_playlist: bool) -> Result<Track, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let reset_at = read_stats_reset_at(&conn);
        let now = Utc::now().timestamp().max(reset_at);
        if from_auto_playlist {
            conn.execute(
                "UPDATE tracks
                 SET skip_count = skip_count + 1,
                     stats_updated_at = MAX(stats_updated_at + 1, ?1)
                 WHERE id = ?2",
                params![now, track_id],
            )
            .map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "UPDATE tracks
                 SET minor_skip_count = minor_skip_count + 1,
                     stats_updated_at = MAX(stats_updated_at + 1, ?1)
                 WHERE id = ?2",
                params![now, track_id],
            )
            .map_err(|e| e.to_string())?;
        }

        conn.query_row(
            &format!("SELECT {TRACK_SELECT_COLUMNS} FROM tracks t WHERE t.id = ?1"),
            params![track_id],
            map_track_row,
        )
        .map_err(|e| e.to_string())
    }

    /// Sets or clears whether a track is excluded from the weighted Auto Playlist.
    pub fn set_track_auto_excluded(&self, track_id: &str, excluded: bool) -> Result<Track, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let reset_at = read_stats_reset_at(&conn);
        let now = Utc::now().timestamp().max(reset_at);
        conn.execute(
            "UPDATE tracks
             SET auto_excluded = ?1,
                 stats_updated_at = MAX(stats_updated_at + 1, ?2)
             WHERE id = ?3",
            params![if excluded { 1 } else { 0 }, now, track_id],
        )
        .map_err(|e| e.to_string())?;

        conn.query_row(
            &format!("SELECT {TRACK_SELECT_COLUMNS} FROM tracks t WHERE t.id = ?1"),
            params![track_id],
            map_track_row,
        )
        .map_err(|e| e.to_string())
    }

    /// Resets all Auto Playlist playback/skip/exclusion stats cleanly and advances `stats_reset_at`
    /// so synced clients and the home server also honor the reset instead of restoring old counters.
    pub fn reset_auto_playlist_stats(&self) -> Result<AutoPlaylistConfig, String> {
        let prev = self.get_auto_playlist_config().unwrap_or_default();
        let now = Utc::now().timestamp();
        let reset_ts = now.max(prev.stats_reset_at + 1);
        let next_updated = reset_ts.max(prev.updated_at + 1);
        let clean = AutoPlaylistConfig {
            max_duration_ms: prev.max_duration_ms.filter(|&v| v > 0),
            favorite_boost_enabled: prev.favorite_boost_enabled,
            favorite_boost_factor: prev.favorite_boost_factor.clamp(1.5, 10.0),
            cooldown_enabled: prev.cooldown_enabled,
            cooldown_tracks: prev.cooldown_tracks.clamp(10, 50),
            updated_at: next_updated,
            stats_reset_at: reset_ts,
        };
        let encoded = serde_json::to_string(&clean).map_err(|e| e.to_string())?;

        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE tracks
             SET play_count = 0,
                 manual_play_count = 0,
                 skip_count = 0,
                 minor_skip_count = 0,
                 auto_excluded = 0,
                 last_played_at = 0,
                 stats_updated_at = 0",
            [],
        )
        .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM settings WHERE key = 'auto_recent_play_ids'", [])
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO settings (key, value) VALUES ('auto_playlist_config', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![encoded],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(clean)
    }

    /// Reads the synced Auto Playlist configuration from local settings.
    pub fn get_auto_playlist_config(&self) -> Result<AutoPlaylistConfig, String> {
        let raw = self.get_setting("auto_playlist_config")?;
        let Some(json_str) = raw else {
            return Ok(AutoPlaylistConfig::default());
        };
        serde_json::from_str::<AutoPlaylistConfig>(&json_str)
            .map(|mut c| {
                c.favorite_boost_factor = c.favorite_boost_factor.clamp(1.5, 10.0);
                c.cooldown_tracks = c.cooldown_tracks.clamp(10, 50);
                c
            })
            .or_else(|_| Ok(AutoPlaylistConfig::default()))
    }

    /// Persists updated Auto Playlist configuration locally with a strictly monotonic timestamp.
    pub fn save_auto_playlist_config(
        &self,
        config: &AutoPlaylistConfig,
    ) -> Result<AutoPlaylistConfig, String> {
        let prev = self.get_auto_playlist_config().unwrap_or_default();
        let now = Utc::now().timestamp();
        let clean = AutoPlaylistConfig {
            max_duration_ms: config.max_duration_ms.filter(|&v| v > 0),
            favorite_boost_enabled: config.favorite_boost_enabled,
            favorite_boost_factor: config.favorite_boost_factor.clamp(1.5, 10.0),
            cooldown_enabled: config.cooldown_enabled,
            cooldown_tracks: config.cooldown_tracks.clamp(10, 50),
            updated_at: now.max(prev.updated_at + 1),
            stats_reset_at: prev.stats_reset_at.max(config.stats_reset_at),
        };
        let encoded = serde_json::to_string(&clean).map_err(|e| e.to_string())?;
        self.save_setting("auto_playlist_config", &encoded)?;
        Ok(clean)
    }

    /// Applies remote Auto Playlist config pulled from the home server using last-write-wins,
    /// wiping any pre-reset local track stats whenever `remote.stats_reset_at` advances.
    pub fn apply_remote_auto_playlist_config(
        &self,
        remote: &AutoPlaylistConfig,
    ) -> Result<bool, String> {
        let prev = self.get_auto_playlist_config().unwrap_or_default();
        let reset_advanced = remote.stats_reset_at > prev.stats_reset_at;
        let next_reset_at = prev.stats_reset_at.max(remote.stats_reset_at);

        if reset_advanced {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "UPDATE tracks
                 SET play_count = 0,
                     manual_play_count = 0,
                     skip_count = 0,
                     minor_skip_count = 0,
                     auto_excluded = 0,
                     last_played_at = 0,
                     stats_updated_at = 0
                 WHERE stats_updated_at < ?1",
                params![next_reset_at],
            )
            .map_err(|e| e.to_string())?;
            let _ = conn.execute("DELETE FROM settings WHERE key = 'auto_recent_play_ids'", []);
        }

        if remote.updated_at < prev.updated_at && !reset_advanced {
            return Ok(false);
        }

        let clean = if remote.updated_at >= prev.updated_at {
            AutoPlaylistConfig {
                max_duration_ms: remote.max_duration_ms.filter(|&v| v > 0),
                favorite_boost_enabled: remote.favorite_boost_enabled,
                favorite_boost_factor: remote.favorite_boost_factor.clamp(1.5, 10.0),
                cooldown_enabled: remote.cooldown_enabled,
                cooldown_tracks: remote.cooldown_tracks.clamp(10, 50),
                updated_at: remote.updated_at,
                stats_reset_at: next_reset_at,
            }
        } else {
            AutoPlaylistConfig {
                stats_reset_at: next_reset_at,
                ..prev
            }
        };
        let encoded = serde_json::to_string(&clean).map_err(|e| e.to_string())?;
        self.save_setting("auto_playlist_config", &encoded)?;
        Ok(true)
    }

    /// Creates a new playlist and returns its summary row.
    pub fn create_playlist(
        &self,
        name: &str,
        description: &str,
        source_type: &str,
        source_path: Option<&str>,
    ) -> Result<Playlist, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().timestamp();

        conn.execute(
            "INSERT INTO playlists (id, name, description, source_type, source_path, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, name, description, source_type, source_path, now, now],
        )
        .map_err(|e| e.to_string())?;

        Ok(Playlist {
            id,
            name: name.to_string(),
            description: description.to_string(),
            source_type: source_type.to_string(),
            source_path: source_path.map(str::to_string),
            track_count: 0,
            total_duration_ms: 0,
            created_at: now,
            updated_at: now,
        })
    }

    /// Fetches a single playlist summary by ID.
    pub fn get_playlist(&self, playlist_id: &str) -> Result<Playlist, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        query_playlist_by_id(&conn, playlist_id)?
            .ok_or_else(|| format!("Playlist not found: {playlist_id}"))
    }

    /// Renames an existing playlist and bumps `updated_at`.
    pub fn rename_playlist(&self, playlist_id: &str, name: &str) -> Result<Playlist, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let now = Utc::now().timestamp();
        conn.execute(
            "UPDATE playlists SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![name, now, playlist_id],
        )
        .map_err(|e| e.to_string())?;

        query_playlist_by_id(&conn, playlist_id)?
            .ok_or_else(|| format!("Playlist not found: {playlist_id}"))
    }

    /// Soft-deletes a playlist so deletion propagates during server sync.
    pub fn delete_playlist(&self, playlist_id: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let now = Utc::now().timestamp();
        conn.execute(
            "UPDATE playlists SET deleted = 1, updated_at = ?1 WHERE id = ?2",
            params![now, playlist_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Returns ordered tracks belonging to a playlist.
    pub fn get_playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {TRACK_SELECT_COLUMNS}
                 FROM playlist_tracks pt
                 INNER JOIN tracks t ON t.id = pt.track_id
                 WHERE pt.playlist_id = ?1
                 ORDER BY pt.position ASC"
            ))
            .map_err(|e| e.to_string())?;

        let tracks = stmt
            .query_map(params![playlist_id], map_track_row)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(tracks)
    }

    /// Appends tracks to the end of a playlist (ignoring duplicates already in that playlist).
    pub fn add_tracks_to_playlist(
        &self,
        playlist_id: &str,
        track_ids: &[String],
    ) -> Result<Playlist, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        let max_pos: Option<i64> = tx
            .query_row(
                "SELECT MAX(position) FROM playlist_tracks WHERE playlist_id = ?1",
                params![playlist_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;

        let mut next_pos = max_pos.map(|p| p + 1).unwrap_or(0);
        let now = Utc::now().timestamp();

        for track_id in track_ids {
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![playlist_id, track_id, next_pos, now],
                )
                .map_err(|e| e.to_string())?;
            if changed > 0 {
                next_pos += 1;
            }
        }

        tx.execute(
            "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
            params![now, playlist_id],
        )
        .map_err(|e| e.to_string())?;

        tx.commit().map_err(|e| e.to_string())?;

        query_playlist_by_id(&conn, playlist_id)?
            .ok_or_else(|| format!("Playlist not found: {playlist_id}"))
    }

    /// Removes a track from a playlist and re-compacts positions.
    pub fn remove_track_from_playlist(
        &self,
        playlist_id: &str,
        track_id: &str,
    ) -> Result<Playlist, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
            params![playlist_id, track_id],
        )
        .map_err(|e| e.to_string())?;

        let remaining: Vec<String> = {
            let mut stmt = tx
                .prepare(
                    "SELECT track_id FROM playlist_tracks
                     WHERE playlist_id = ?1 ORDER BY position ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![playlist_id], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<String>, _>>()
                .map_err(|e| e.to_string())?;
            rows
        };

        for (idx, tid) in remaining.iter().enumerate() {
            tx.execute(
                "UPDATE playlist_tracks SET position = ?1 WHERE playlist_id = ?2 AND track_id = ?3",
                params![idx as i64, playlist_id, tid],
            )
            .map_err(|e| e.to_string())?;
        }

        let now = Utc::now().timestamp();
        tx.execute(
            "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
            params![now, playlist_id],
        )
        .map_err(|e| e.to_string())?;

        tx.commit().map_err(|e| e.to_string())?;

        query_playlist_by_id(&conn, playlist_id)?
            .ok_or_else(|| format!("Playlist not found: {playlist_id}"))
    }

    /// Reorders tracks inside a playlist according to `ordered_track_ids`.
    pub fn reorder_playlist_tracks(
        &self,
        playlist_id: &str,
        ordered_track_ids: &[String],
    ) -> Result<Vec<Track>, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        for (idx, track_id) in ordered_track_ids.iter().enumerate() {
            tx.execute(
                "UPDATE playlist_tracks SET position = ?1 WHERE playlist_id = ?2 AND track_id = ?3",
                params![idx as i64, playlist_id, track_id],
            )
            .map_err(|e| e.to_string())?;
        }

        let now = Utc::now().timestamp();
        tx.execute(
            "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
            params![now, playlist_id],
        )
        .map_err(|e| e.to_string())?;

        tx.commit().map_err(|e| e.to_string())?;
        drop(conn);

        self.get_playlist_tracks(playlist_id)
    }

    /// Persists a user setting key/value pair.
    pub fn save_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Reads a single setting value by key.
    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Removes a setting key.
    pub fn delete_setting(&self, key: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM settings WHERE key = ?1", params![key])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Checks whether a cover hash already exists in local SQLite.
    pub fn has_cover(&self, hash: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let exists = conn
            .query_row(
                "SELECT 1 FROM covers WHERE hash = ?1",
                params![hash],
                |_| Ok(true),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or(false);
        Ok(exists)
    }

    /// Stores the SHA-256 content hash for a local track.
    pub fn set_track_content_hash(&self, track_id: &str, hash: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tracks SET content_hash = ?1 WHERE id = ?2",
            params![hash, track_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Links a local track record to its remote `server_track_id`.
    pub fn set_track_server_id(
        &self,
        track_id: &str,
        server_track_id: &str,
    ) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tracks SET server_track_id = ?1 WHERE id = ?2",
            params![server_track_id, track_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Lists all tracks with fields needed for sync hashing/uploads/favorites/edits/stats.
    pub fn list_tracks_for_sync(&self) -> Result<Vec<LocalTrackSyncRow>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, file_path, title, artist, album, content_hash,
                        server_track_id, is_remote, is_favorite, favorite_updated_at,
                        edit_speed, edit_gain_db, trim_start_ms, trim_end_ms, edit_updated_at,
                        play_count, manual_play_count, skip_count, minor_skip_count, auto_excluded, last_played_at, stats_updated_at
                 FROM tracks",
            )
            .map_err(|e| e.to_string())?;

        collect_rows(&mut stmt, [], |row| {
            Ok(LocalTrackSyncRow {
                id: row.get(0)?,
                file_path: row.get(1)?,
                title: row.get(2)?,
                artist: row.get(3)?,
                album: row.get(4)?,
                content_hash: row.get(5)?,
                server_track_id: row.get(6)?,
                is_remote: row.get::<_, i64>(7)? != 0,
                is_favorite: row.get::<_, i64>(8)? != 0,
                favorite_updated_at: row.get(9)?,
                edit_speed: row.get::<_, f64>(10)? as f32,
                edit_gain_db: row.get::<_, f64>(11)? as f32,
                trim_start_ms: row.get::<_, i64>(12)?.max(0) as u64,
                trim_end_ms: row.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
                edit_updated_at: row.get(14)?,
                play_count: row.get::<_, i64>(15)?.max(0) as u64,
                manual_play_count: row.get::<_, i64>(16)?.max(0) as u64,
                skip_count: row.get::<_, i64>(17)?.max(0) as u64,
                minor_skip_count: row.get::<_, i64>(18)?.max(0) as u64,
                auto_excluded: row.get::<_, i64>(19)? != 0,
                last_played_at: row.get(20)?,
                stats_updated_at: row.get(21)?,
            })
        })
    }

    /// Lists all playlists (including deleted tombstones) mapped to `server_track_id`s.
    pub fn list_playlists_for_sync(&self) -> Result<Vec<LocalPlaylistSyncRow>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, name, description, is_shared, updated_at, deleted
                 FROM playlists",
            )
            .map_err(|e| e.to_string())?;

        let headers = collect_rows(&mut stmt, [], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)? != 0,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)? != 0,
            ))
        })?;

        let mut pt_stmt = conn
            .prepare(
                "SELECT t.server_track_id
                 FROM playlist_tracks pt
                 INNER JOIN tracks t ON t.id = pt.track_id
                 WHERE pt.playlist_id = ?1 AND t.server_track_id IS NOT NULL
                 ORDER BY pt.position ASC",
            )
            .map_err(|e| e.to_string())?;

        let mut out = Vec::with_capacity(headers.len());
        for (id, name, description, is_shared, updated_at, deleted) in headers {
            let track_server_ids = if deleted {
                Vec::new()
            } else {
                collect_rows(&mut pt_stmt, params![id], |r| r.get::<_, String>(0))?
            };
            out.push(LocalPlaylistSyncRow {
                id,
                name,
                description,
                is_shared,
                updated_at,
                deleted,
                track_server_ids,
            });
        }
        Ok(out)
    }

    /// Upserts a track pulled from the home server, linking existing local tracks by hash if found.
    pub fn upsert_remote_track(&self, srv: &ServerTrack) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;

        if let Some(existing_id) = conn
            .query_row(
                "SELECT id FROM tracks WHERE server_track_id = ?1 OR content_hash = ?2",
                params![srv.id, srv.content_hash],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
        {
            conn.execute(
                "UPDATE tracks
                 SET server_track_id = ?1,
                     content_hash = COALESCE(content_hash, ?2),
                     cover_hash = COALESCE(cover_hash, ?3)
                 WHERE id = ?4",
                params![srv.id, srv.content_hash, srv.cover_hash, existing_id],
            )
            .map_err(|e| e.to_string())?;
            return Ok(false);
        }

        let id = Uuid::new_v4().to_string();
        let remote_path = format!("remote://{}", srv.id);
        let now = Utc::now().timestamp();
        conn.execute(
            "INSERT INTO tracks (
                id, folder_id, file_path, title, artist, album, album_artist,
                track_number, disc_number, year, genre, duration_ms, format,
                bitrate_kbps, file_size, modified_at, cover_hash, play_count,
                is_favorite, added_at, content_hash, server_track_id, is_remote, favorite_updated_at
            ) VALUES (
                ?1, NULL, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, 0, ?15, 0,
                0, ?16, ?17, ?18, 1, 0
            )",
            params![
                id,
                remote_path,
                srv.title,
                srv.artist,
                srv.album,
                srv.album_artist,
                srv.track_number,
                srv.disc_number,
                srv.year,
                srv.genre,
                srv.duration_ms as i64,
                srv.format,
                srv.bitrate_kbps,
                srv.file_size as i64,
                srv.cover_hash,
                now,
                srv.content_hash,
                srv.id,
            ],
        )
        .map_err(|e| e.to_string())?;

        Ok(true)
    }

    /// Removes remote-only tracks (`is_remote = 1`) that are no longer in the user's server library.
    pub fn prune_remote_tracks_not_in(&self, valid_server_ids: &[String]) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let valid: HashSet<&str> = valid_server_ids.iter().map(String::as_str).collect();
        let mut stmt = conn
            .prepare("SELECT id, server_track_id FROM tracks WHERE is_remote = 1")
            .map_err(|e| e.to_string())?;
        let remote_rows = collect_rows(&mut stmt, [], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        drop(stmt);

        let mut removed = 0usize;
        for (local_id, srv_id) in remote_rows {
            let keep = srv_id.as_deref().is_some_and(|sid| valid.contains(sid));
            if !keep {
                conn.execute("DELETE FROM tracks WHERE id = ?1", params![local_id])
                    .map_err(|e| e.to_string())?;
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Removes cached remote tracks and clears `server_track_id` links when signing out.
    pub fn clear_remote_tracks(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM tracks WHERE is_remote = 1", [])
            .map_err(|e| e.to_string())?;
        conn.execute("UPDATE tracks SET server_track_id = NULL WHERE is_remote = 0", [])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Applies a playlist snapshot pulled from the server using last-write-wins.
    pub fn apply_remote_playlist_sync(&self, pl: &SyncPlaylistPayload) -> Result<bool, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        let existing_updated: Option<i64> = tx
            .query_row(
                "SELECT updated_at FROM playlists WHERE id = ?1",
                params![pl.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        if existing_updated.is_none() && pl.deleted {
            return Ok(false);
        }
        if existing_updated.is_some_and(|ts| pl.updated_at < ts) {
            return Ok(false);
        }

        let now = Utc::now().timestamp();
        if existing_updated.is_some() {
            tx.execute(
                "UPDATE playlists
                 SET name = ?1, description = ?2, is_shared = ?3, updated_at = ?4, deleted = ?5
                 WHERE id = ?6",
                params![
                    pl.name,
                    pl.description,
                    if pl.is_shared { 1 } else { 0 },
                    pl.updated_at,
                    if pl.deleted { 1 } else { 0 },
                    pl.id,
                ],
            )
            .map_err(|e| e.to_string())?;
        } else {
            tx.execute(
                "INSERT INTO playlists (
                    id, name, description, source_type, source_path,
                    created_at, updated_at, deleted, is_shared
                ) VALUES (?1, ?2, ?3, 'sync', NULL, ?4, ?5, ?6, ?7)",
                params![
                    pl.id,
                    pl.name,
                    pl.description,
                    now,
                    pl.updated_at,
                    if pl.deleted { 1 } else { 0 },
                    if pl.is_shared { 1 } else { 0 },
                ],
            )
            .map_err(|e| e.to_string())?;
        }

        tx.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
            params![pl.id],
        )
        .map_err(|e| e.to_string())?;

        if !pl.deleted {
            for (pos, server_tid) in pl.track_ids.iter().enumerate() {
                let local_tid: Option<String> = tx
                    .query_row(
                        "SELECT id FROM tracks WHERE server_track_id = ?1",
                        params![server_tid],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                if let Some(tid) = local_tid {
                    tx.execute(
                        "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at)
                         VALUES (?1, ?2, ?3, ?4)",
                        params![pl.id, tid, pos as i64, now],
                    )
                    .map_err(|e| e.to_string())?;
                }
            }
        }

        tx.commit().map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Applies a per-user favorite state pulled from the server using last-write-wins.
    pub fn apply_remote_favorite_sync(&self, fav: &SyncFavoritePayload) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let existing: Option<(String, i64)> = conn
            .query_row(
                "SELECT id, favorite_updated_at FROM tracks WHERE server_track_id = ?1",
                params![fav.track_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some((local_id, existing_ts)) = existing else {
            return Ok(false);
        };
        if fav.updated_at < existing_ts {
            return Ok(false);
        }

        conn.execute(
            "UPDATE tracks SET is_favorite = ?1, favorite_updated_at = ?2 WHERE id = ?3",
            params![if fav.is_favorite { 1 } else { 0 }, fav.updated_at, local_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Saves non-destructive playback defaults (speed, gain_db, trim_start_ms, trim_end_ms) for a track.
    pub fn save_track_edit(
        &self,
        track_id: &str,
        speed: f32,
        gain_db: f32,
        trim_start_ms: u64,
        trim_end_ms: Option<u64>,
    ) -> Result<Track, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let (duration_ms, prev_ts): (i64, i64) = conn
            .query_row(
                "SELECT duration_ms, edit_updated_at FROM tracks WHERE id = ?1",
                params![track_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Track not found".to_string())?;

        let clamped_speed = (speed.clamp(0.5, 2.0) * 100.0).round() / 100.0;
        let clamped_gain = (gain_db.clamp(-18.0, 12.0) * 10.0).round() / 10.0;
        let max_dur = duration_ms.max(0) as u64;
        let clean_start = if max_dur > 500 {
            trim_start_ms.min(max_dur - 500)
        } else {
            trim_start_ms
        };
        let clean_end = trim_end_ms.and_then(|end| {
            let capped = if max_dur > 0 { end.min(max_dur) } else { end };
            if capped > clean_start + 250 && (max_dur == 0 || capped < max_dur) {
                Some(capped)
            } else {
                None
            }
        });

        let now = Utc::now().timestamp();
        let next_ts = now.max(prev_ts + 1);

        conn.execute(
            "UPDATE tracks
             SET edit_speed = ?1, edit_gain_db = ?2, trim_start_ms = ?3, trim_end_ms = ?4, edit_updated_at = ?5
             WHERE id = ?6",
            params![
                clamped_speed as f64,
                clamped_gain as f64,
                clean_start as i64,
                clean_end.map(|v| v as i64),
                next_ts,
                track_id,
            ],
        )
        .map_err(|e| e.to_string())?;

        conn.query_row(
            &format!("SELECT {TRACK_SELECT_COLUMNS} FROM tracks t WHERE t.id = ?1"),
            params![track_id],
            map_track_row,
        )
        .map_err(|e| e.to_string())
    }

    /// Resets a track's non-destructive playback defaults back to original (1.0x, 0 dB, untrimmed).
    pub fn reset_track_edit(&self, track_id: &str) -> Result<Track, String> {
        self.save_track_edit(track_id, 1.0, 0.0, 0, None)
    }

    /// Applies a per-track playback edit pulled from the home server using last-write-wins.
    pub fn apply_remote_track_edit_sync(&self, edit: &SyncTrackEditPayload) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let existing: Option<(String, i64)> = conn
            .query_row(
                "SELECT id, edit_updated_at FROM tracks WHERE server_track_id = ?1",
                params![edit.track_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some((local_id, existing_ts)) = existing else {
            return Ok(false);
        };
        if edit.updated_at < existing_ts {
            return Ok(false);
        }

        conn.execute(
            "UPDATE tracks
             SET edit_speed = ?1, edit_gain_db = ?2, trim_start_ms = ?3, trim_end_ms = ?4, edit_updated_at = ?5
             WHERE id = ?6",
            params![
                edit.speed.clamp(0.5, 2.0) as f64,
                edit.gain_db.clamp(-18.0, 12.0) as f64,
                edit.trim_start_ms as i64,
                edit.trim_end_ms.map(|v| v as i64),
                edit.updated_at,
                local_id,
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Merges remote playback stats (monotonic counters + LWW `auto_excluded`) pulled from the server,
    /// ignoring any stats older than the active `stats_reset_at` epoch.
    pub fn apply_remote_track_stats_sync(&self, stats: &SyncTrackStatsPayload) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let reset_at = read_stats_reset_at(&conn);
        if stats.updated_at < reset_at {
            return Ok(false);
        }

        let existing: Option<(String, i64, i64, i64, i64, i64, i64, i64)> = conn
            .query_row(
                "SELECT id, play_count, manual_play_count, skip_count, minor_skip_count, auto_excluded, last_played_at, stats_updated_at
                 FROM tracks WHERE server_track_id = ?1",
                params![stats.track_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some((local_id, ex_play, ex_manual, ex_skip, ex_minor, ex_excl, ex_last, ex_ts)) = existing else {
            return Ok(false);
        };

        let next_excl = if stats.updated_at >= ex_ts {
            if stats.auto_excluded { 1 } else { 0 }
        } else {
            ex_excl
        };

        conn.execute(
            "UPDATE tracks
             SET play_count = ?1,
                 manual_play_count = ?2,
                 skip_count = ?3,
                 minor_skip_count = ?4,
                 auto_excluded = ?5,
                 last_played_at = ?6,
                 stats_updated_at = ?7
             WHERE id = ?8",
            params![
                ex_play.max(stats.play_count as i64),
                ex_manual.max(stats.manual_play_count as i64),
                ex_skip.max(stats.skip_count as i64),
                ex_minor.max(stats.minor_skip_count as i64),
                next_excl,
                ex_last.max(stats.last_played_at),
                ex_ts.max(stats.updated_at),
                local_id,
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Looks up path/format/server info needed to export a track as MP3.
    pub fn get_track_export_info(
        &self,
        track_id: &str,
    ) -> Result<Option<(String, String, Option<String>, bool)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT file_path, format, server_track_id, is_remote FROM tracks WHERE id = ?1",
            params![track_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)? != 0,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Persists measured integrated loudness (LUFS) for a track and returns the updated Track.
    pub fn set_track_loudness(&self, track_id: &str, lufs: f32) -> Result<Track, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tracks SET loudness_lufs = ?1 WHERE id = ?2",
            params![lufs as f64, track_id],
        )
        .map_err(|e| e.to_string())?;
        conn.query_row(
            &format!("SELECT {TRACK_SELECT_COLUMNS} FROM tracks t WHERE t.id = ?1"),
            params![track_id],
            map_track_row,
        )
        .map_err(|e| e.to_string())
    }

    /// Returns `(id, file_path)` for all local tracks that do not yet have a measured LUFS value.
    pub fn list_tracks_needing_loudness(&self) -> Result<Vec<(String, String)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT id, file_path FROM tracks
                 WHERE is_remote = 0 AND loudness_lufs IS NULL
                 ORDER BY added_at DESC",
            )
            .map_err(|e| e.to_string())?;
        collect_rows(&mut stmt, [], |r| Ok((r.get(0)?, r.get(1)?)))
    }

    /// Returns a single track's `(file_path, is_remote, loudness_lufs)`.
    pub fn get_track_loudness_info(
        &self,
        track_id: &str,
    ) -> Result<Option<(String, bool, Option<f32>)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT file_path, is_remote, loudness_lufs FROM tracks WHERE id = ?1",
            params![track_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? != 0,
                    r.get::<_, Option<f64>>(2)?.map(|v| v as f32),
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())
    }

    /// Lists all tracks with playlist reference count & content hash for Library Health inspection.
    pub fn list_health_tracks(&self) -> Result<Vec<(HealthTrackItem, Option<String>)>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare(
                "SELECT t.id, t.title, t.artist, t.album, t.file_path, t.format,
                        t.bitrate_kbps, t.file_size, t.duration_ms, t.is_favorite,
                        t.is_remote, t.cover_hash, t.loudness_lufs, t.content_hash,
                        COUNT(pt.playlist_id) AS pl_count
                 FROM tracks t
                 LEFT JOIN playlist_tracks pt ON pt.track_id = t.id
                 GROUP BY t.id
                 ORDER BY LOWER(t.artist) ASC, LOWER(t.title) ASC",
            )
            .map_err(|e| e.to_string())?;

        collect_rows(&mut stmt, [], |row| {
            let item = HealthTrackItem {
                id: row.get(0)?,
                title: row.get(1)?,
                artist: row.get(2)?,
                album: row.get(3)?,
                file_path: row.get(4)?,
                format: row.get(5)?,
                bitrate_kbps: row.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u32),
                file_size: row.get::<_, i64>(7)?.max(0) as u64,
                duration_ms: row.get::<_, i64>(8)?.max(0) as u64,
                is_favorite: row.get::<_, i64>(9)? != 0,
                is_remote: row.get::<_, i64>(10)? != 0,
                cover_hash: row.get(11)?,
                loudness_lufs: row.get::<_, Option<f64>>(12)?.map(|v| v as f32),
                playlist_count: row.get::<_, i64>(14)?.max(0) as usize,
            };
            let content_hash: Option<String> = row.get(13)?;
            Ok((item, content_hash))
        })
    }

    /// Safely removes a duplicate track (`remove_id`) after migrating all its playlist memberships,
    /// favorite flag, and play stats onto `keep_id`. Returns `(removed_file_path, was_remote)`.
    pub fn merge_and_remove_duplicate_track(
        &self,
        keep_id: &str,
        remove_id: &str,
    ) -> Result<(String, bool), String> {
        if keep_id == remove_id {
            return Err("Cannot merge a track with itself".to_string());
        }
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        let (rem_path, rem_remote, rem_fav, rem_plays, rem_manual, rem_skips, rem_minor_skips, rem_srv): (
            String,
            bool,
            bool,
            i64,
            i64,
            i64,
            i64,
            Option<String>,
        ) = tx
            .query_row(
                "SELECT file_path, is_remote, is_favorite, play_count, manual_play_count, skip_count, minor_skip_count, server_track_id
                 FROM tracks WHERE id = ?1",
                params![remove_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, i64>(1)? != 0,
                        r.get::<_, i64>(2)? != 0,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Duplicate track no longer exists".to_string())?;

        let keep_exists: bool = tx
            .query_row(
                "SELECT 1 FROM tracks WHERE id = ?1",
                params![keep_id],
                |_| Ok(true),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .unwrap_or(false);
        if !keep_exists {
            return Err("Target track to keep does not exist".to_string());
        }

        // Transfer playlist memberships from `remove_id` -> `keep_id`
        let memberships: Vec<(String, i64, i64)> = {
            let mut stmt = tx
                .prepare(
                    "SELECT playlist_id, position, added_at
                     FROM playlist_tracks WHERE track_id = ?1",
                )
                .map_err(|e| e.to_string())?;
            collect_rows(&mut stmt, params![remove_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
        };
        let now = Utc::now().timestamp();
        for (pl_id, pos, added_at) in memberships {
            tx.execute(
                "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position, added_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![pl_id, keep_id, pos, added_at],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now, pl_id],
            )
            .map_err(|e| e.to_string())?;
        }

        // Preserve favorite status & combine play counts on the kept track
        tx.execute(
            "UPDATE tracks
             SET is_favorite = CASE WHEN ?1 != 0 THEN 1 ELSE is_favorite END,
                 play_count = play_count + ?2,
                 manual_play_count = manual_play_count + ?3,
                 skip_count = skip_count + ?4,
                 minor_skip_count = minor_skip_count + ?5,
                 server_track_id = COALESCE(server_track_id, ?6),
                 stats_updated_at = ?7
             WHERE id = ?8",
            params![
                if rem_fav { 1 } else { 0 },
                rem_plays.max(0),
                rem_manual.max(0),
                rem_skips.max(0),
                rem_minor_skips.max(0),
                rem_srv,
                now,
                keep_id,
            ],
        )
        .map_err(|e| e.to_string())?;

        tx.execute("DELETE FROM tracks WHERE id = ?1", params![remove_id])
            .map_err(|e| e.to_string())?;

        tx.commit().map_err(|e| e.to_string())?;
        Ok((rem_path, rem_remote))
    }

    /// Updates a track's `file_path` and `format` in-place (preserving UUID & playlists) after renaming.
    pub fn update_track_file_path_and_format(
        &self,
        track_id: &str,
        new_path: &str,
        new_format: &str,
    ) -> Result<Track, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE tracks SET file_path = ?1, format = ?2 WHERE id = ?3",
            params![new_path, new_format, track_id],
        )
        .map_err(|e| e.to_string())?;
        conn.query_row(
            &format!("SELECT {TRACK_SELECT_COLUMNS} FROM tracks t WHERE t.id = ?1"),
            params![track_id],
            map_track_row,
        )
        .map_err(|e| e.to_string())
    }

    /// Deletes local tracks by ID (used when pruning missing/broken files from Health Inspector).
    pub fn delete_tracks_by_ids(&self, track_ids: &[String]) -> Result<usize, String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut removed = 0usize;
        for id in track_ids {
            let n = tx
                .execute("DELETE FROM tracks WHERE id = ?1 AND is_remote = 0", params![id])
                .map_err(|e| e.to_string())?;
            removed += n;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(removed)
    }
}

const TRACK_SELECT_COLUMNS: &str = "
    t.id, t.file_path, t.title, t.artist, t.album, t.album_artist,
    t.track_number, t.disc_number, t.year, t.genre, t.duration_ms,
    t.format, t.bitrate_kbps, t.file_size, t.modified_at, t.cover_hash,
    t.play_count, t.manual_play_count, t.skip_count, t.minor_skip_count, t.auto_excluded, t.last_played_at,
    t.is_favorite, t.added_at,
    t.edit_speed, t.edit_gain_db, t.trim_start_ms, t.trim_end_ms, t.loudness_lufs
";

fn read_stats_reset_at(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT value FROM settings WHERE key = 'auto_playlist_config'",
        [],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .and_then(|raw| serde_json::from_str::<AutoPlaylistConfig>(&raw).ok())
    .map(|cfg| cfg.stats_reset_at)
    .unwrap_or(0)
}

fn map_track_row(row: &Row<'_>) -> rusqlite::Result<Track> {
    Ok(Track {
        id: row.get(0)?,
        file_path: row.get(1)?,
        title: row.get(2)?,
        artist: row.get(3)?,
        album: row.get(4)?,
        album_artist: row.get(5)?,
        track_number: row.get(6)?,
        disc_number: row.get(7)?,
        year: row.get(8)?,
        genre: row.get(9)?,
        duration_ms: row.get::<_, i64>(10)? as u64,
        format: row.get(11)?,
        bitrate_kbps: row.get(12)?,
        file_size: row.get::<_, i64>(13)? as u64,
        modified_at: row.get(14)?,
        cover_hash: row.get(15)?,
        play_count: row.get::<_, i64>(16)? as u64,
        manual_play_count: row.get::<_, i64>(17)?.max(0) as u64,
        skip_count: row.get::<_, i64>(18)?.max(0) as u64,
        minor_skip_count: row.get::<_, i64>(19)?.max(0) as u64,
        auto_excluded: row.get::<_, i64>(20)? != 0,
        last_played_at: row.get(21)?,
        is_favorite: row.get::<_, i64>(22)? != 0,
        added_at: row.get(23)?,
        edit_speed: row.get::<_, f64>(24)? as f32,
        edit_gain_db: row.get::<_, f64>(25)? as f32,
        trim_start_ms: row.get::<_, i64>(26)?.max(0) as u64,
        trim_end_ms: row.get::<_, Option<i64>>(27)?.map(|v| v.max(0) as u64),
        loudness_lufs: row.get::<_, Option<f64>>(28)?.map(|v| v as f32),
    })
}

fn map_folder_row(row: &Row<'_>) -> rusqlite::Result<MusicFolder> {
    Ok(MusicFolder {
        id: row.get(0)?,
        path: row.get(1)?,
        track_count: row.get::<_, i64>(2)? as usize,
        added_at: row.get(3)?,
    })
}

fn map_playlist_row(row: &Row<'_>) -> rusqlite::Result<Playlist> {
    Ok(Playlist {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        source_type: row.get(3)?,
        source_path: row.get(4)?,
        track_count: row.get::<_, i64>(5)? as usize,
        total_duration_ms: row.get::<_, i64>(6)? as u64,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn collect_rows<T, F>(
    stmt: &mut rusqlite::Statement<'_>,
    query_params: impl rusqlite::Params,
    mapper: F,
) -> Result<Vec<T>, String>
where
    F: FnMut(&Row<'_>) -> rusqlite::Result<T>,
{
    stmt.query_map(query_params, mapper)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<T>, _>>()
        .map_err(|e| e.to_string())
}

fn query_all_tracks(conn: &Connection) -> Result<Vec<Track>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {TRACK_SELECT_COLUMNS}
             FROM tracks t
             ORDER BY LOWER(t.artist) ASC, LOWER(t.album) ASC,
                      COALESCE(t.disc_number, 1) ASC, COALESCE(t.track_number, 9999) ASC,
                      LOWER(t.title) ASC"
        ))
        .map_err(|e| e.to_string())?;

    collect_rows(&mut stmt, [], map_track_row)
}

fn query_folders(conn: &Connection) -> Result<Vec<MusicFolder>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT f.id, f.path, COUNT(t.id), f.added_at
             FROM folders f
             LEFT JOIN tracks t ON t.folder_id = f.id
             GROUP BY f.id
             ORDER BY f.added_at ASC",
        )
        .map_err(|e| e.to_string())?;

    collect_rows(&mut stmt, [], map_folder_row)
}

fn query_playlists(conn: &Connection) -> Result<Vec<Playlist>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT p.id, p.name, p.description, p.source_type, p.source_path,
                    COUNT(pt.track_id), COALESCE(SUM(t.duration_ms), 0),
                    p.created_at, p.updated_at
             FROM playlists p
             LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id
             LEFT JOIN tracks t ON t.id = pt.track_id
             WHERE p.deleted = 0
             GROUP BY p.id
             ORDER BY p.updated_at DESC, LOWER(p.name) ASC",
        )
        .map_err(|e| e.to_string())?;

    collect_rows(&mut stmt, [], map_playlist_row)
}

fn query_playlist_by_id(conn: &Connection, playlist_id: &str) -> Result<Option<Playlist>, String> {
    conn.query_row(
        "SELECT p.id, p.name, p.description, p.source_type, p.source_path,
                COUNT(pt.track_id), COALESCE(SUM(t.duration_ms), 0),
                p.created_at, p.updated_at
         FROM playlists p
         LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id
         LEFT JOIN tracks t ON t.id = pt.track_id
         WHERE p.id = ?1 AND p.deleted = 0
         GROUP BY p.id",
        params![playlist_id],
        map_playlist_row,
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn query_settings(conn: &Connection) -> Result<HashMap<String, String>, String> {
    let mut stmt = conn
        .prepare("SELECT key, value FROM settings")
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;

    Ok(rows.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_scanned(path: &str, title: &str, cover_hash: Option<&str>) -> ScannedTrack {
        ScannedTrack {
            file_path: path.to_string(),
            title: title.to_string(),
            artist: "Test Artist".to_string(),
            album: "Test Album".to_string(),
            album_artist: None,
            track_number: Some(1),
            disc_number: Some(1),
            year: Some(2026),
            genre: Some("Electronic".to_string()),
            duration_ms: 180_000,
            format: "flac".to_string(),
            bitrate_kbps: Some(950),
            file_size: 2048,
            modified_at: 1000,
            cover_hash: cover_hash.map(str::to_string),
        }
    }

    #[test]
    fn upserts_tracks_and_deduplicates_covers() {
        let db = Database::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        let folder = db.register_folder("C:\\Music").unwrap();

        let cover: ExtractedCover = (
            "abc123".to_string(),
            "image/png".to_string(),
            vec![1, 2, 3, 4],
        );
        let t1 = sample_scanned("C:\\Music\\01.flac", "Intro", Some("abc123"));
        let t2 = sample_scanned("C:\\Music\\02.flac", "Outro", Some("abc123"));

        let (id1, out1) = db.upsert_track(Some(&folder.id), &t1, Some(&cover)).unwrap();
        let (_, out2) = db.upsert_track(Some(&folder.id), &t2, Some(&cover)).unwrap();
        let (_, out3) = db.upsert_track(Some(&folder.id), &t1, Some(&cover)).unwrap();

        assert_eq!(out1, UpsertOutcome::Added);
        assert_eq!(out2, UpsertOutcome::Added);
        assert_eq!(out3, UpsertOutcome::Unchanged);
        assert_eq!(db.count_tracks().unwrap(), 2);
        assert_eq!(
            db.get_cover("abc123").unwrap(),
            Some(("image/png".to_string(), vec![1, 2, 3, 4]))
        );

        assert!(db.toggle_favorite(&id1).unwrap());
        let played = db.record_play(&id1, true).unwrap();
        assert_eq!(played.play_count, 1);
        assert_eq!(played.manual_play_count, 1);
        let skipped_auto = db.record_skip(&id1, true).unwrap();
        assert_eq!(skipped_auto.skip_count, 1);
        assert_eq!(skipped_auto.minor_skip_count, 0);
        let skipped_minor = db.record_skip(&id1, false).unwrap();
        assert_eq!(skipped_minor.skip_count, 1);
        assert_eq!(skipped_minor.minor_skip_count, 1);
        let excluded = db.set_track_auto_excluded(&id1, true).unwrap();
        assert!(excluded.auto_excluded);

        let cfg = AutoPlaylistConfig {
            max_duration_ms: Some(420_000),
            favorite_boost_enabled: true,
            favorite_boost_factor: 5.5,
            cooldown_enabled: true,
            cooldown_tracks: 10,
            updated_at: 0,
            stats_reset_at: 0,
        };
        let saved_cfg = db.save_auto_playlist_config(&cfg).unwrap();
        assert_eq!(saved_cfg.max_duration_ms, Some(420_000));
        assert!((saved_cfg.favorite_boost_factor - 5.5).abs() < 0.01);
        assert!(saved_cfg.updated_at > 0);

        let reset_cfg = db.reset_auto_playlist_stats().unwrap();
        assert!(reset_cfg.stats_reset_at > 0);
        let after_reset = db.get_library_snapshot().unwrap();
        let t1_after = after_reset.tracks.iter().find(|t| t.id == id1).unwrap();
        assert_eq!(t1_after.play_count, 0);
        assert_eq!(t1_after.skip_count, 0);
        assert_eq!(t1_after.minor_skip_count, 0);
        assert!(!t1_after.auto_excluded);
        assert!(t1_after.is_favorite); // favorites preserved across Auto Playlist reset

        // Stale remote stats older than stats_reset_at must be ignored.
        db.set_track_server_id(&id1, "srv-reset-check").unwrap();
        let stale_stats = SyncTrackStatsPayload {
            track_id: "srv-reset-check".to_string(),
            play_count: 99,
            manual_play_count: 50,
            skip_count: 10,
            minor_skip_count: 5,
            auto_excluded: true,
            last_played_at: reset_cfg.stats_reset_at - 10,
            updated_at: reset_cfg.stats_reset_at - 1,
        };
        assert!(!db.apply_remote_track_stats_sync(&stale_stats).unwrap());
        let after_stale = db.get_library_snapshot().unwrap();
        let t1_stale = after_stale.tracks.iter().find(|t| t.id == id1).unwrap();
        assert_eq!(t1_stale.play_count, 0);
        assert_eq!(t1_stale.skip_count, 0);
    }

    #[test]
    fn creates_reorders_and_deletes_playlists() {
        let db = Database::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        let (id1, _) = db
            .upsert_track(None, &sample_scanned("C:\\a.mp3", "Alpha", None), None)
            .unwrap();
        let (id2, _) = db
            .upsert_track(None, &sample_scanned("C:\\b.mp3", "Beta", None), None)
            .unwrap();

        let pl = db.create_playlist("Focus", "Coding mix", "custom", None).unwrap();
        let pl = db
            .add_tracks_to_playlist(&pl.id, &[id1.clone(), id2.clone()])
            .unwrap();
        assert_eq!(pl.track_count, 2);
        assert_eq!(pl.total_duration_ms, 360_000);

        let reordered = db
            .reorder_playlist_tracks(&pl.id, &[id2.clone(), id1.clone()])
            .unwrap();
        assert_eq!(reordered[0].id, id2);
        assert_eq!(reordered[1].id, id1);

        let pl_after_remove = db.remove_track_from_playlist(&pl.id, &id2).unwrap();
        assert_eq!(pl_after_remove.track_count, 1);

        db.delete_playlist(&pl.id).unwrap();
        assert!(db.get_library_snapshot().unwrap().playlists.is_empty());
    }

    #[test]
    fn persists_settings() {
        let db = Database::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        db.save_setting("theme", "retro-vfd").unwrap();
        db.save_setting("theme", "obsidian").unwrap();

        let snap = db.get_library_snapshot().unwrap();
        assert_eq!(snap.settings.get("theme").map(String::as_str), Some("obsidian"));
    }

    #[test]
    fn merges_remote_tracks_and_two_way_playlists() {
        let db = Database::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        let srv_track = ServerTrack {
            id: "srv-t1".into(),
            content_hash: "deadbeef".into(),
            title: "Cloud Song".into(),
            artist: "TPX".into(),
            album: "Home Server".into(),
            album_artist: None,
            track_number: Some(1),
            disc_number: None,
            year: Some(2026),
            genre: Some("Electronic".into()),
            duration_ms: 200_000,
            format: "flac".into(),
            bitrate_kbps: Some(980),
            file_size: 123456,
            cover_hash: None,
            uploaded_by: Some("alice".into()),
            created_at: 1000,
        };
        assert!(db.upsert_remote_track(&srv_track).unwrap());
        assert!(!db.upsert_remote_track(&srv_track).unwrap());

        let pl = SyncPlaylistPayload {
            id: "pl-sync-1".into(),
            name: "Synced Mix".into(),
            description: "From Phone".into(),
            track_ids: vec!["srv-t1".into()],
            is_shared: false,
            owner_username: "alice".into(),
            updated_at: 2000,
            deleted: false,
        };
        assert!(db.apply_remote_playlist_sync(&pl).unwrap());

        let snap = db.get_library_snapshot().unwrap();
        assert_eq!(snap.tracks.len(), 1);
        assert_eq!(snap.tracks[0].file_path, "remote://srv-t1");
        assert_eq!(snap.playlists.len(), 1);
        assert_eq!(snap.playlists[0].track_count, 1);

        let fav = SyncFavoritePayload {
            track_id: "srv-t1".into(),
            is_favorite: true,
            updated_at: 3000,
        };
        assert!(db.apply_remote_favorite_sync(&fav).unwrap());
        assert!(db.get_library_snapshot().unwrap().tracks[0].is_favorite);

        // Save, reset, and remote-sync non-destructive per-track edits.
        let local_id = db.get_library_snapshot().unwrap().tracks[0].id.clone();
        let edited = db
            .save_track_edit(&local_id, 1.25, 4.5, 3000, Some(180_000))
            .unwrap();
        assert!((edited.edit_speed - 1.25).abs() < 0.001);
        assert!((edited.edit_gain_db - 4.5).abs() < 0.001);
        assert_eq!(edited.trim_start_ms, 3000);
        assert_eq!(edited.trim_end_ms, Some(180_000));

        let reset = db.reset_track_edit(&local_id).unwrap();
        assert!((reset.edit_speed - 1.0).abs() < 0.001);
        assert!((reset.edit_gain_db - 0.0).abs() < 0.001);
        assert_eq!(reset.trim_start_ms, 0);
        assert_eq!(reset.trim_end_ms, None);

        let remote_edit = SyncTrackEditPayload {
            track_id: "srv-t1".into(),
            speed: 0.85,
            gain_db: -3.0,
            trim_start_ms: 1500,
            trim_end_ms: Some(150_000),
            updated_at: Utc::now().timestamp() + 100,
        };
        assert!(db.apply_remote_track_edit_sync(&remote_edit).unwrap());
        let after_sync = db.get_library_snapshot().unwrap().tracks[0].clone();
        assert!((after_sync.edit_speed - 0.85).abs() < 0.001);
        assert_eq!(after_sync.trim_start_ms, 1500);

        // Pruning remote tracks removes stale server entries without touching local files.
        let removed = db.prune_remote_tracks_not_in(&[]).unwrap();
        assert_eq!(removed, 1);
        assert!(db.get_library_snapshot().unwrap().tracks.is_empty());
    }

    #[test]
    fn removing_and_readding_folder_preserves_synced_playlists() {
        let db = Database::from_connection(Connection::open_in_memory().unwrap()).unwrap();
        let folder = db.register_folder(r"C:\Music").unwrap();
        let scanned = ScannedTrack {
            file_path: r"C:\Music\song.mp3".into(),
            title: "My Track".into(),
            artist: "My Artist".into(),
            album: "My Album".into(),
            album_artist: None,
            track_number: None,
            disc_number: None,
            year: None,
            genre: None,
            duration_ms: 180_000,
            format: "mp3".into(),
            bitrate_kbps: Some(320),
            file_size: 4_500_000,
            modified_at: 1_700_000_000,
            cover_hash: None,
        };
        let (track_id, _) = db.upsert_track(Some(&folder.id), &scanned, None).unwrap();
        db.set_track_server_id(&track_id, "srv-keep-1").unwrap();
        db.toggle_favorite(&track_id).unwrap();

        let pl = db.create_playlist("Party", "", "custom", None).unwrap();
        db.add_tracks_to_playlist(&pl.id, std::slice::from_ref(&track_id))
            .unwrap();

        // Remove folder: synced track detaches cleanly to remote instead of cascading deletion.
        db.remove_folder(&folder.id).unwrap();
        let after_remove = db.get_library_snapshot().unwrap();
        assert_eq!(after_remove.playlists[0].track_count, 1);
        assert_eq!(after_remove.tracks[0].is_favorite, true);
        assert_eq!(after_remove.tracks[0].file_path, "remote://srv-keep-1");

        // Re-add folder: track re-attaches in place with original UUID and playlist membership intact.
        let folder2 = db.register_folder(r"C:\Music").unwrap();
        let (reattached_id, _) = db.upsert_track(Some(&folder2.id), &scanned, None).unwrap();
        assert_eq!(reattached_id, track_id);
        let after_readd = db.get_library_snapshot().unwrap();
        assert_eq!(after_readd.tracks.len(), 1);
        assert_eq!(after_readd.tracks[0].file_path, r"C:\Music\song.mp3");
        assert_eq!(after_readd.playlists[0].track_count, 1);
    }
}

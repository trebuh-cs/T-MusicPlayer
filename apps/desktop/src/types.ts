export interface Track {
  id: string;
  file_path: string;
  title: string;
  artist: string;
  album: string;
  album_artist: string | null;
  track_number: number | null;
  disc_number: number | null;
  year: number | null;
  genre: string | null;
  duration_ms: number;
  format: string;
  bitrate_kbps: number | null;
  file_size: number;
  modified_at: number;
  cover_hash: string | null;
  play_count: number;
  manual_play_count: number;
  skip_count: number;
  minor_skip_count?: number;
  auto_excluded: boolean;
  last_played_at: number;
  is_favorite: boolean;
  added_at: number;
  edit_speed: number;
  edit_gain_db: number;
  trim_start_ms: number;
  trim_end_ms: number | null;
  loudness_lufs?: number | null;
}

export interface AutoPlaylistConfig {
  max_duration_ms: number | null;
  favorite_boost_enabled: boolean;
  favorite_boost_factor: number;
  cooldown_enabled: boolean;
  cooldown_tracks: number;
  updated_at: number;
  stats_reset_at?: number;
}

export interface TrackEditDraft {
  speed: number;
  gain_db: number;
  trim_start_ms: number;
  trim_end_ms: number | null;
  loudness_lufs?: number | null;
}

export interface Playlist {
  id: string;
  name: string;
  description: string;
  source_type: "custom" | "wmp" | "m3u" | string;
  source_path: string | null;
  track_count: number;
  total_duration_ms: number;
  created_at: number;
  updated_at: number;
}

export interface MusicFolder {
  id: string;
  path: string;
  track_count: number;
  added_at: number;
}

export interface DetectedPlaylistFile {
  name: string;
  path: string;
  format: string;
  entry_count: number;
}

export interface ParsedPlaylistEntry {
  raw_src: string;
  resolved_path: string | null;
  exists: boolean;
  title_hint: string | null;
  artist_hint: string | null;
}

export interface ParsedPlaylist {
  name: string;
  source_path: string;
  format: string;
  entries: ParsedPlaylistEntry[];
}

export interface ImportPlaylistReport {
  playlist: Playlist;
  imported_count: number;
  missing_entries: string[];
}

export interface ScanReport {
  folders_scanned: number;
  tracks_added: number;
  tracks_updated: number;
  tracks_removed: number;
  total_tracks: number;
}

export interface LibrarySnapshot {
  tracks: Track[];
  folders: MusicFolder[];
  playlists: Playlist[];
  settings: Record<string, string>;
}

export type ActiveView =
  | { kind: "library" }
  | { kind: "favorites" }
  | { kind: "auto" }
  | { kind: "stats" }
  | { kind: "health" }
  | { kind: "playlist"; playlistId: string }
  | { kind: "sync" };

export type RepeatMode = "off" | "all" | "one";
export type VisualizerStyle = "bars" | "mirrored" | "off";

export interface EqSettings {
  bass: number;   // dB -12..12
  mid: number;    // dB -12..12
  treble: number; // dB -12..12
}

export type PlayingItem = { kind: "track"; track: Track };

import {
  DEFAULT_VISUALIZER_CONFIG,
  type VisualizerCenterSource,
  type VisualizerColorMode,
  type VisualizerConfig,
  type VisualizerTitlePosition,
} from "@shared/visualizer/types";

export * from "@shared/visualizer/types";

export type CinematicColorMode = VisualizerColorMode;
export type CinematicTitlePosition = VisualizerTitlePosition;
export type CinematicCenterSource = VisualizerCenterSource;
export type CinematicConfig = VisualizerConfig;

export const DEFAULT_CINEMATIC_CONFIG: CinematicConfig = {
  ...DEFAULT_VISUALIZER_CONFIG,
  centerSource: "auto",
  titlePosition: "below",
  titleSource: "auto-media",
  showSubtitle: true,
  showArtistInTitle: true,
  enterFullscreen: true,
};

export interface MonitorInfo {
  id: string;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  is_primary: boolean;
}

export interface DesktopWallpaperPayload {
  config: CinematicConfig;
  themeId: string;
  isPlaying: boolean;
  title: string;
  artist: string;
  coverUrl: string | null;
}

export interface UserProfile {
  id: string;
  username: string;
  role: string;
  created_at: number;
}

export interface AuthResponse {
  token: string;
  user: UserProfile;
}

export interface ServerHealth {
  status: string;
  version: string;
  registration_open: boolean;
  invite_required: boolean;
}

export interface SyncSummary {
  uploaded_tracks: number;
  pulled_tracks: number;
  synced_playlists: number;
  synced_favorites: number;
  server_time: number;
}

export interface HealthTrackItem {
  id: string;
  title: string;
  artist: string;
  album: string;
  file_path: string;
  format: string;
  bitrate_kbps: number | null;
  file_size: number;
  duration_ms: number;
  is_favorite: boolean;
  is_remote: boolean;
  playlist_count: number;
  cover_hash: string | null;
  loudness_lufs: number | null;
}

export interface ExactDuplicateGroup {
  content_hash: string;
  tracks: HealthTrackItem[];
}

export interface NearDuplicateGroup {
  normalized_key: string;
  display_label: string;
  tracks: HealthTrackItem[];
}

export interface MisnamedContainerIssue {
  track: HealthTrackItem;
  current_ext: string;
  detected_ext: string;
}

export interface LibraryHealthReport {
  total_tracks: number;
  analyzed_loudness_count: number;
  unanalyzed_loudness_count: number;
  exact_duplicates: ExactDuplicateGroup[];
  near_duplicates: NearDuplicateGroup[];
  misnamed_containers: MisnamedContainerIssue[];
  missing_files: HealthTrackItem[];
  missing_metadata: HealthTrackItem[];
  missing_artwork_count: number;
  low_bitrate_tracks: HealthTrackItem[];
}

export interface LoudnessAnalysisReport {
  analyzed: number;
  failed: number;
  total_remaining: number;
}

export interface LoudnessProgressEvent {
  current: number;
  total: number;
  analyzed: number;
  failed: number;
  done: boolean;
}

export interface SyncProgressEvent {
  phase:
    | "hashing"
    | "checking"
    | "uploading"
    | "pushing"
    | "pulling"
    | "covers"
    | "done"
    | "error";
  percent: number;
  current: number;
  total: number;
  file_name: string | null;
  bytes_sent: number;
  bytes_total: number;
  message: string;
}

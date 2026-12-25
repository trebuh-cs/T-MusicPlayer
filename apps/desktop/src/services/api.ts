import { invoke } from "@tauri-apps/api/core";
import type {
  AuthResponse,
  AutoPlaylistConfig,
  DetectedPlaylistFile,
  ImportPlaylistReport,
  LibraryHealthReport,
  LibrarySnapshot,
  LoudnessAnalysisReport,
  MonitorInfo,
  ParsedPlaylist,
  Playlist,
  ScanReport,
  ServerHealth,
  SyncSummary,
  Track,
} from "../types";

const IS_WINDOWS =
  typeof navigator !== "undefined" &&
  (/Windows/i.test(navigator.userAgent) || navigator.platform.startsWith("Win"));

const PROTOCOL_ORIGIN = IS_WINDOWS ? "http://tmusic.localhost" : "tmusic://localhost";

export function getStreamUrl(trackId: string): string {
  return `${PROTOCOL_ORIGIN}/stream/${encodeURIComponent(trackId)}`;
}

export function getTrackPlaybackUrl(
  track: Track,
  serverUrl?: string,
  serverToken?: string
): string {
  if (track.file_path.startsWith("remote://") && serverUrl && serverToken) {
    const serverTrackId = track.file_path.slice("remote://".length);
    const cleanBase = serverUrl.replace(/\/+$/, "");
    return `${cleanBase}/api/v1/stream/${encodeURIComponent(serverTrackId)}?token=${encodeURIComponent(serverToken)}`;
  }
  return getStreamUrl(track.id);
}

export function getCoverUrl(coverHash: string | null | undefined): string | null {
  if (!coverHash) return null;
  return `${PROTOCOL_ORIGIN}/cover/${encodeURIComponent(coverHash)}`;
}

export const api = {
  getLibrary: () => invoke<LibrarySnapshot>("get_library"),
  addMusicFolder: (path: string) => invoke<ScanReport>("add_music_folder", { path }),
  removeMusicFolder: (folderId: string) =>
    invoke<void>("remove_music_folder", { folderId }),
  rescanLibrary: () => invoke<ScanReport>("rescan_library"),
  detectWmpPlaylists: () => invoke<DetectedPlaylistFile[]>("detect_wmp_playlists"),
  previewPlaylistFile: (path: string) =>
    invoke<ParsedPlaylist>("preview_playlist_file", { path }),
  importPlaylistFile: (path: string, customName?: string) =>
    invoke<ImportPlaylistReport>("import_playlist_file", {
      path,
      customName: customName ?? null,
    }),
  createPlaylist: (name: string, description?: string) =>
    invoke<Playlist>("create_playlist", { name, description: description ?? null }),
  renamePlaylist: (playlistId: string, name: string) =>
    invoke<Playlist>("rename_playlist", { playlistId, name }),
  deletePlaylist: (playlistId: string) =>
    invoke<void>("delete_playlist", { playlistId }),
  getPlaylistTracks: (playlistId: string) =>
    invoke<Track[]>("get_playlist_tracks", { playlistId }),
  addTracksToPlaylist: (playlistId: string, trackIds: string[]) =>
    invoke<Playlist>("add_tracks_to_playlist", { playlistId, trackIds }),
  removeTrackFromPlaylist: (playlistId: string, trackId: string) =>
    invoke<Playlist>("remove_track_from_playlist", { playlistId, trackId }),
  reorderPlaylistTracks: (playlistId: string, orderedTrackIds: string[]) =>
    invoke<Track[]>("reorder_playlist_tracks", { playlistId, orderedTrackIds }),
  exportPlaylistM3u8: (playlistId: string, destPath: string) =>
    invoke<void>("export_playlist_m3u8", { playlistId, destPath }),
  toggleFavorite: (trackId: string) =>
    invoke<boolean>("toggle_favorite", { trackId }),
  recordPlay: (trackId: string, isManual = false) =>
    invoke<Track>("record_play", { trackId, isManual }),
  recordSkip: (trackId: string, fromAutoPlaylist = false) =>
    invoke<Track>("record_skip", { trackId, fromAutoPlaylist }),
  resetAutoPlaylistStats: () =>
    invoke<AutoPlaylistConfig>("reset_auto_playlist_stats"),
  setTrackAutoExcluded: (trackId: string, excluded: boolean) =>
    invoke<Track>("set_track_auto_excluded", { trackId, excluded }),
  getAutoPlaylistConfig: () =>
    invoke<AutoPlaylistConfig>("get_auto_playlist_config"),
  saveAutoPlaylistConfig: (config: AutoPlaylistConfig) =>
    invoke<AutoPlaylistConfig>("save_auto_playlist_config", { config }),
  saveSetting: (key: string, value: string) =>
    invoke<void>("save_setting", { key, value }),
  importCinematicImage: (path: string) =>
    invoke<string>("import_cinematic_image", { path }),
  setWindowFullscreen: (fullscreen: boolean) =>
    invoke<boolean>("set_window_fullscreen", { fullscreen }),
  isWindowFullscreen: () => invoke<boolean>("is_window_fullscreen"),
  closeAppWindow: () => invoke<void>("close_app_window"),
  serverHealth: (serverUrl: string) =>
    invoke<ServerHealth>("server_health", { serverUrl }),
  serverLogin: (serverUrl: string, username: string, password: string) =>
    invoke<AuthResponse>("server_login", { serverUrl, username, password }),
  serverRegister: (
    serverUrl: string,
    username: string,
    password: string,
    inviteCode?: string
  ) =>
    invoke<AuthResponse>("server_register", {
      serverUrl,
      username,
      password,
      inviteCode: inviteCode ?? null,
    }),
  serverLogout: () => invoke<void>("server_logout"),
  syncWithServer: () => invoke<SyncSummary>("sync_with_server"),
  uploadAppDownload: (platform: "android" | "windows", filePath: string) =>
    invoke<string>("upload_app_download", { platform, filePath }),
  saveTrackEdit: (
    trackId: string,
    speed: number,
    gainDb: number,
    trimStartMs: number,
    trimEndMs: number | null
  ) =>
    invoke<Track>("save_track_edit", {
      trackId,
      speed,
      gainDb,
      trimStartMs,
      trimEndMs,
    }),
  resetTrackEdit: (trackId: string) =>
    invoke<Track>("reset_track_edit", { trackId }),
  revealTrackInExplorer: (trackId: string) =>
    invoke<void>("reveal_track_in_explorer", { trackId }),
  exportTrackAsMp3: (trackId: string, destPath: string) =>
    invoke<string>("export_track_as_mp3", { trackId, destPath }),
  analyzeTrackLoudness: (trackId: string) =>
    invoke<Track>("analyze_track_loudness", { trackId }),
  analyzeLibraryLoudness: () =>
    invoke<LoudnessAnalysisReport>("analyze_library_loudness"),
  analyzeLibraryHealth: () =>
    invoke<LibraryHealthReport>("analyze_library_health"),
  resolveDuplicateTrack: (keepId: string, removeId: string, deleteFile: boolean) =>
    invoke<void>("resolve_duplicate_track", { keepId, removeId, deleteFile }),
  fixMisnamedTrackExtension: (trackId: string) =>
    invoke<Track>("fix_misnamed_track_extension", { trackId }),
  pruneMissingTracks: (trackIds: string[]) =>
    invoke<number>("prune_missing_tracks", { trackIds }),
  listMonitors: () => invoke<MonitorInfo[]>("list_monitors"),
  isWallpaperMode: () => invoke<boolean>("is_wallpaper_mode"),
  setWallpaperMode: (enabled: boolean, monitorId: string | null) =>
    invoke<boolean>("set_wallpaper_mode", { enabled, monitorId }),
  pushWallpaperFft: (bins: number[]) =>
    invoke<void>("push_wallpaper_fft", { bins }),
  async getWallpaperFft(): Promise<Uint8Array> {
    const raw = await invoke<ArrayBuffer | number[] | Uint8Array>("get_wallpaper_fft");
    if (raw instanceof Uint8Array) return raw;
    if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
    return new Uint8Array(raw);
  },
  syncWallpaperPayload: (payloadJson: string) =>
    invoke<void>("sync_wallpaper_payload", { payloadJson }),
  getWallpaperPayload: () => invoke<string | null>("get_wallpaper_payload"),
  loadImageAsDataUrl: (path: string) =>
    invoke<string>("load_image_as_data_url", { path }),
  saveTextFile: (path: string, content: string) =>
    invoke<void>("save_text_file", { path, content }),
  readTextFile: (path: string) => invoke<string>("read_text_file", { path }),
};

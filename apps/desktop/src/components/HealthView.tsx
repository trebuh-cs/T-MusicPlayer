import { useCallback, useEffect, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  Copy,
  FileWarning,
  FolderOpen,
  Gauge,
  Heart,
  Loader2,
  Play,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
  Wrench,
} from "lucide-react";
import { api } from "../services/api";
import type {
  HealthTrackItem,
  LibraryHealthReport,
  LoudnessProgressEvent,
  Track,
} from "../types";

interface HealthViewProps {
  tracks: Track[];
  normalizeLoudness: boolean;
  targetLufs: number;
  isAnalyzingLoudness: boolean;
  loudnessProgress: LoudnessProgressEvent | null;
  onToggleNormalize: (enabled: boolean) => void;
  onChangeTargetLufs: (lufs: number) => void;
  onAnalyzeLibraryLoudness: () => void;
  onPlayTrackById: (trackId: string) => void;
  onLibraryMutated: (message: string) => void;
}

type HealthTab = "duplicates" | "near" | "misnamed" | "missing" | "quality";

function formatSize(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatDur(ms: number): string {
  if (!ms || ms <= 0) return "0:00";
  const sec = Math.floor(ms / 1000);
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${m}:${s.toString().padStart(2, "0")}`;
}

export function HealthView({
  normalizeLoudness,
  targetLufs,
  isAnalyzingLoudness,
  loudnessProgress,
  onToggleNormalize,
  onChangeTargetLufs,
  onAnalyzeLibraryLoudness,
  onPlayTrackById,
  onLibraryMutated,
}: HealthViewProps) {
  const [report, setReport] = useState<LibraryHealthReport | null>(null);
  const [loading, setLoading] = useState(false);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [deleteFilesOnDisk, setDeleteFilesOnDisk] = useState(false);
  const [activeTab, setActiveTab] = useState<HealthTab>("duplicates");

  const runScan = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const next = await api.analyzeLibraryHealth();
      setReport(next);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void runScan();
  }, [runScan]);

  // Refresh health counters when batch loudness finishes
  useEffect(() => {
    if (loudnessProgress?.done) {
      void runScan();
    }
  }, [loudnessProgress?.done, runScan]);

  const handleKeepOneRemoveOthers = async (
    keep: HealthTrackItem,
    others: HealthTrackItem[]
  ) => {
    setBusyId(keep.id);
    setError(null);
    try {
      for (const rem of others) {
        await api.resolveDuplicateTrack(keep.id, rem.id, deleteFilesOnDisk);
      }
      await runScan();
      onLibraryMutated(
        `Kept "${keep.title}" and merged ${others.length} duplicate${
          others.length === 1 ? "" : "s"
        } (playlists & favorites preserved).`
      );
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleFixExtension = async (trackId: string) => {
    setBusyId(trackId);
    setError(null);
    try {
      const updated = await api.fixMisnamedTrackExtension(trackId);
      await runScan();
      onLibraryMutated(`Renamed to real format (.${updated.format}): ${updated.title}`);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleFixAllMisnamed = async () => {
    if (!report || report.misnamed_containers.length === 0) return;
    setBusyId("fix-all-misnamed");
    setError(null);
    let fixed = 0;
    try {
      for (const issue of report.misnamed_containers) {
        try {
          await api.fixMisnamedTrackExtension(issue.track.id);
          fixed++;
        } catch {
          // Continue fixing remaining files
        }
      }
      await runScan();
      onLibraryMutated(`Fixed file extensions for ${fixed} misnamed audio files.`);
    } finally {
      setBusyId(null);
    }
  };

  const handlePruneMissing = async (ids: string[]) => {
    if (ids.length === 0) return;
    setBusyId("prune-missing");
    setError(null);
    try {
      const n = await api.pruneMissingTracks(ids);
      await runScan();
      onLibraryMutated(`Pruned ${n} missing file entries from library.`);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusyId(null);
    }
  };

  const exactDupExtraCount =
    report?.exact_duplicates.reduce((acc, g) => acc + (g.tracks.length - 1), 0) ?? 0;

  return (
    <div className="flex-1 min-h-0 overflow-y-auto px-6 py-5 space-y-5">
      {/* Header */}
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <div className="flex items-center gap-2 text-xs font-semibold uppercase tracking-wider text-[var(--accent)]">
            <ShieldCheck className="w-4 h-4" />
            Library Health &amp; Loudness Studio
          </div>
          <h1 className="text-2xl font-bold text-[var(--text-primary)] mt-0.5">
            Duplicates, File Integrity &amp; Auto-Volume (LUFS)
          </h1>
          <p className="text-xs text-[var(--text-secondary)] mt-0.5">
            Real-time folder watcher is active · Duplicate cleanup safely migrates playlists &amp;
            favorites before removing copies
          </p>
        </div>

        <button
          type="button"
          onClick={() => void runScan()}
          disabled={loading}
          className="flex items-center gap-1.5 px-3.5 py-2 rounded-xl text-xs font-semibold bg-[var(--bg-elevated)] hover:bg-[var(--bg-hover)] border border-[var(--border-subtle)] text-[var(--text-primary)] cursor-pointer disabled:opacity-50"
        >
          {loading ? (
            <Loader2 className="w-3.5 h-3.5 animate-spin text-[var(--accent)]" />
          ) : (
            <RefreshCw className="w-3.5 h-3.5 text-[var(--accent)]" />
          )}
          Re-Scan Library Health
        </button>
      </div>

      {error && (
        <div className="px-4 py-2.5 rounded-xl bg-rose-500/15 border border-rose-500/35 text-xs text-rose-300">
          {error}
        </div>
      )}

      {/* Auto Loudness Normalization (LUFS) Card */}
      <section className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-2.5">
            <Gauge className="w-5 h-5 text-[var(--accent)] shrink-0" />
            <div>
              <h2 className="text-sm font-bold text-[var(--text-primary)]">
                Auto Loudness Normalization (ITU-R BS.1770 LUFS)
              </h2>
              <p className="text-[11px] text-[var(--text-secondary)]">
                Levels quiet YouTube rips and loud mastered tracks to the same perceived volume
                automatically
              </p>
            </div>
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={() => onToggleNormalize(!normalizeLoudness)}
              className="flex items-center gap-2 px-3.5 py-1.5 rounded-lg text-xs font-semibold cursor-pointer"
              style={
                normalizeLoudness
                  ? {
                      background: "var(--accent)",
                      color: "var(--accent-contrast)",
                    }
                  : {
                      background: "var(--bg-surface)",
                      color: "var(--text-secondary)",
                      border: "1px solid var(--border-subtle)",
                    }
              }
            >
              {normalizeLoudness ? "Normalization: ON" : "Normalization: OFF"}
            </button>

            <button
              type="button"
              onClick={onAnalyzeLibraryLoudness}
              disabled={isAnalyzingLoudness || (report?.unanalyzed_loudness_count ?? 1) === 0}
              className="flex items-center gap-1.5 px-3.5 py-1.5 rounded-lg text-xs font-semibold bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] border border-[var(--border-subtle)] text-[var(--text-primary)] cursor-pointer disabled:opacity-45"
            >
              {isAnalyzingLoudness ? (
                <Loader2 className="w-3.5 h-3.5 animate-spin text-[var(--accent)]" />
              ) : (
                <Sparkles className="w-3.5 h-3.5 text-[var(--accent)]" />
              )}
              {isAnalyzingLoudness
                ? `Analyzing (${loudnessProgress?.current ?? 0}/${loudnessProgress?.total ?? "?"})…`
                : report && report.unanalyzed_loudness_count === 0
                ? "All Tracks Measured"
                : `Analyze ${report?.unanalyzed_loudness_count ?? ""} Unmeasured Tracks`}
            </button>
          </div>
        </div>

        <div className="grid sm:grid-cols-[1fr_240px] gap-4 items-center pt-1">
          <div className="space-y-1">
            <div className="flex items-center justify-between text-[11px]">
              <span className="text-[var(--text-secondary)]">
                Loudness Coverage ({report?.analyzed_loudness_count ?? 0} /{" "}
                {report?.total_tracks ?? 0} tracks measured)
              </span>
              <span className="font-mono-num text-[var(--accent)]">
                {report && report.total_tracks > 0
                  ? `${Math.round((report.analyzed_loudness_count / report.total_tracks) * 100)}%`
                  : "0%"}
              </span>
            </div>
            <div className="h-2 rounded-full bg-[var(--bg-base)] border border-[var(--border-subtle)] overflow-hidden">
              <div
                className="h-full rounded-full transition-[width] duration-150"
                style={{
                  width: `${
                    isAnalyzingLoudness && loudnessProgress && loudnessProgress.total > 0
                      ? Math.round((loudnessProgress.current / loudnessProgress.total) * 100)
                      : report && report.total_tracks > 0
                      ? Math.round((report.analyzed_loudness_count / report.total_tracks) * 100)
                      : 0
                  }%`,
                  backgroundColor: "var(--accent)",
                }}
              />
            </div>
          </div>

          <label className="block space-y-1">
            <div className="flex items-center justify-between text-[11px]">
              <span className="text-[var(--text-secondary)]">Target Loudness</span>
              <span className="font-mono-num text-[var(--accent)]">
                {targetLufs.toFixed(0)} LUFS
              </span>
            </div>
            <input
              type="range"
              min={-20}
              max={-10}
              step={1}
              value={targetLufs}
              onChange={(e) => onChangeTargetLufs(Number(e.target.value))}
              className="t-slider w-full"
              style={{ background: "var(--bg-surface)", borderRadius: 9999, height: 5 }}
            />
          </label>
        </div>
      </section>

      {/* Health Summary Tabs */}
      {loading && !report ? (
        <div className="py-16 flex flex-col items-center justify-center gap-2 text-xs text-[var(--text-secondary)]">
          <Loader2 className="w-6 h-6 animate-spin text-[var(--accent)]" />
          <span>Inspecting SHA-256 hashes, audio containers, and tags…</span>
        </div>
      ) : report ? (
        <>
          <div className="grid grid-cols-2 sm:grid-cols-5 gap-2">
            {(
              [
                ["duplicates", "Exact Duplicates", exactDupExtraCount, Copy],
                ["near", "Near-Duplicates", report.near_duplicates.length, AlertTriangle],
                ["misnamed", "Wrong Extension", report.misnamed_containers.length, Wrench],
                ["missing", "Missing Files", report.missing_files.length, FileWarning],
                [
                  "quality",
                  "Tags & Bitrate",
                  report.low_bitrate_tracks.length + report.missing_metadata.length,
                  Sparkles,
                ],
              ] as [HealthTab, string, number, typeof Copy][]
            ).map(([tab, label, count, Icon]) => (
              <button
                key={tab}
                type="button"
                onClick={() => setActiveTab(tab)}
                className={`p-3 rounded-xl border text-left cursor-pointer transition-colors ${
                  activeTab === tab
                    ? "bg-[var(--accent-soft)] border-[var(--accent)]"
                    : "bg-[var(--bg-elevated)] border-[var(--border-subtle)] hover:bg-[var(--bg-hover)]"
                }`}
              >
                <div className="flex items-center justify-between text-[11px] text-[var(--text-secondary)]">
                  <span>{label}</span>
                  <Icon className="w-3.5 h-3.5 text-[var(--accent)]" />
                </div>
                <div className="text-lg font-bold font-mono-num text-[var(--text-primary)] mt-1">
                  {count}
                </div>
              </button>
            ))}
          </div>

          {/* Exact Duplicates Tab */}
          {activeTab === "duplicates" && (
            <section className="space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-xs text-[var(--text-secondary)]">
                  Byte-for-byte identical files (same SHA-256 hash). Keeping one copy automatically
                  transfers playlists, favorites, and play counts from removed duplicates.
                </p>
                <label className="flex items-center gap-2 text-xs text-[var(--text-secondary)] cursor-pointer">
                  <input
                    type="checkbox"
                    checked={deleteFilesOnDisk}
                    onChange={(e) => setDeleteFilesOnDisk(e.target.checked)}
                    className="accent-[var(--accent)]"
                  />
                  Also delete duplicate file from disk
                </label>
              </div>

              {report.exact_duplicates.length === 0 ? (
                <div className="p-8 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] flex items-center justify-center gap-2 text-xs text-[var(--text-secondary)]">
                  <CheckCircle2 className="w-4 h-4 text-[var(--accent)]" />
                  Zero exact duplicates found — your library is clean!
                </div>
              ) : (
                report.exact_duplicates.map((group) => (
                  <div
                    key={group.content_hash}
                    className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-2"
                  >
                    <div className="flex items-center justify-between text-[11px] text-[var(--text-muted)]">
                      <span className="font-mono-num">
                        SHA-256: {group.content_hash.slice(0, 16)}…
                      </span>
                      <span>{group.tracks.length} identical copies</span>
                    </div>
                    <div className="space-y-1.5">
                      {group.tracks.map((t) => {
                        const others = group.tracks.filter((x) => x.id !== t.id);
                        return (
                          <div
                            key={t.id}
                            className="flex flex-wrap items-center justify-between gap-2 p-2.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                          >
                            <div className="min-w-0 flex-1">
                              <div className="flex items-center gap-2">
                                <span className="text-xs font-semibold text-[var(--text-primary)] truncate">
                                  {t.title} — {t.artist}
                                </span>
                                {t.is_favorite && (
                                  <Heart className="w-3 h-3 text-rose-400 fill-current shrink-0" />
                                )}
                                {t.playlist_count > 0 && (
                                  <span className="px-1.5 py-0.5 rounded text-[10px] bg-[var(--accent-soft)] text-[var(--accent)] shrink-0">
                                    In {t.playlist_count} playlist{t.playlist_count === 1 ? "" : "s"}
                                  </span>
                                )}
                              </div>
                              <div className="text-[10px] font-mono-num text-[var(--text-muted)] truncate mt-0.5">
                                {t.file_path} · {t.format.toUpperCase()} · {formatSize(t.file_size)}
                              </div>
                            </div>

                            <div className="flex items-center gap-1.5 shrink-0">
                              <button
                                type="button"
                                onClick={() => onPlayTrackById(t.id)}
                                className="p-1.5 rounded-lg bg-[var(--bg-base)] hover:bg-[var(--bg-hover)] text-[var(--text-secondary)] cursor-pointer"
                                title="Play"
                              >
                                <Play className="w-3.5 h-3.5" />
                              </button>
                              <button
                                type="button"
                                disabled={busyId !== null}
                                onClick={() => void handleKeepOneRemoveOthers(t, others)}
                                className="px-2.5 py-1.5 rounded-lg text-[11px] font-semibold cursor-pointer disabled:opacity-45"
                                style={{
                                  background: "var(--accent)",
                                  color: "var(--accent-contrast)",
                                }}
                              >
                                Keep This &amp; Merge Others
                              </button>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                ))
              )}
            </section>
          )}

          {/* Near-Duplicates Tab */}
          {activeTab === "near" && (
            <section className="space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-xs text-[var(--text-secondary)]">
                  Tracks with matching title &amp; artist but different files (e.g. higher bitrate
                  version, FLAC vs MP3, or alternate rip). Compare and keep the best copy.
                </p>
                <label className="flex items-center gap-2 text-xs text-[var(--text-secondary)] cursor-pointer">
                  <input
                    type="checkbox"
                    checked={deleteFilesOnDisk}
                    onChange={(e) => setDeleteFilesOnDisk(e.target.checked)}
                    className="accent-[var(--accent)]"
                  />
                  Also delete removed file from disk
                </label>
              </div>

              {report.near_duplicates.length === 0 ? (
                <div className="p-8 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] flex items-center justify-center gap-2 text-xs text-[var(--text-secondary)]">
                  <CheckCircle2 className="w-4 h-4 text-[var(--accent)]" />
                  No near-duplicate songs detected.
                </div>
              ) : (
                report.near_duplicates.map((group) => (
                  <div
                    key={group.normalized_key}
                    className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-2"
                  >
                    <div className="text-xs font-bold text-[var(--text-primary)]">
                      {group.display_label}
                    </div>
                    <div className="space-y-1.5">
                      {group.tracks.map((t) => {
                        const others = group.tracks.filter((x) => x.id !== t.id);
                        return (
                          <div
                            key={t.id}
                            className="flex flex-wrap items-center justify-between gap-2 p-2.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                          >
                            <div className="min-w-0 flex-1">
                              <div className="flex flex-wrap items-center gap-2 text-xs">
                                <span className="font-semibold text-[var(--accent)] uppercase">
                                  {t.format}
                                </span>
                                <span className="font-mono-num text-[var(--text-primary)]">
                                  {t.bitrate_kbps ? `${t.bitrate_kbps} kbps` : "—"} ·{" "}
                                  {formatDur(t.duration_ms)} · {formatSize(t.file_size)}
                                </span>
                                {t.playlist_count > 0 && (
                                  <span className="px-1.5 py-0.5 rounded text-[10px] bg-[var(--accent-soft)] text-[var(--accent)]">
                                    In {t.playlist_count} playlist{t.playlist_count === 1 ? "" : "s"}
                                  </span>
                                )}
                              </div>
                              <div className="text-[10px] font-mono-num text-[var(--text-muted)] truncate mt-0.5">
                                {t.file_path}
                              </div>
                            </div>

                            <div className="flex items-center gap-1.5 shrink-0">
                              <button
                                type="button"
                                onClick={() => onPlayTrackById(t.id)}
                                className="p-1.5 rounded-lg bg-[var(--bg-base)] hover:bg-[var(--bg-hover)] text-[var(--text-secondary)] cursor-pointer"
                                title="Preview track"
                              >
                                <Play className="w-3.5 h-3.5" />
                              </button>
                              <button
                                type="button"
                                disabled={busyId !== null}
                                onClick={() => void handleKeepOneRemoveOthers(t, others)}
                                className="px-2.5 py-1.5 rounded-lg text-[11px] font-semibold bg-[var(--bg-base)] hover:bg-[var(--bg-hover)] border border-[var(--border-subtle)] text-[var(--text-primary)] cursor-pointer disabled:opacity-45"
                              >
                                Keep This Copy
                              </button>
                            </div>
                          </div>
                        );
                      })}
                    </div>
                  </div>
                ))
              )}
            </section>
          )}

          {/* Misnamed Containers Tab */}
          {activeTab === "misnamed" && (
            <section className="space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <p className="text-xs text-[var(--text-secondary)]">
                  Files whose real audio header doesn&apos;t match their extension (for example M4A
                  files downloaded as <code>.mp3</code>). Fixing renames safely in-place and keeps
                  all playlists intact.
                </p>
                {report.misnamed_containers.length > 1 && (
                  <button
                    type="button"
                    disabled={busyId !== null}
                    onClick={() => void handleFixAllMisnamed()}
                    className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-semibold cursor-pointer disabled:opacity-45"
                    style={{
                      background: "var(--accent)",
                      color: "var(--accent-contrast)",
                    }}
                  >
                    <Wrench className="w-3.5 h-3.5" />
                    Fix All ({report.misnamed_containers.length})
                  </button>
                )}
              </div>

              {report.misnamed_containers.length === 0 ? (
                <div className="p-8 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] flex items-center justify-center gap-2 text-xs text-[var(--text-secondary)]">
                  <CheckCircle2 className="w-4 h-4 text-[var(--accent)]" />
                  All audio file extensions match their actual headers!
                </div>
              ) : (
                <div className="space-y-2">
                  {report.misnamed_containers.map((issue) => (
                    <div
                      key={issue.track.id}
                      className="flex flex-wrap items-center justify-between gap-3 p-3 rounded-xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)]"
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2 text-xs font-semibold text-[var(--text-primary)]">
                          <span className="truncate">{issue.track.title}</span>
                          <span className="px-1.5 py-0.5 rounded text-[10px] font-mono-num bg-amber-500/15 text-amber-300 shrink-0">
                            .{issue.current_ext} → .{issue.detected_ext}
                          </span>
                        </div>
                        <div className="text-[10px] font-mono-num text-[var(--text-muted)] truncate mt-0.5">
                          {issue.track.file_path}
                        </div>
                      </div>
                      <button
                        type="button"
                        disabled={busyId !== null}
                        onClick={() => void handleFixExtension(issue.track.id)}
                        className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-semibold cursor-pointer disabled:opacity-45 shrink-0"
                        style={{
                          background: "var(--accent)",
                          color: "var(--accent-contrast)",
                        }}
                      >
                        <Wrench className="w-3.5 h-3.5" />
                        Rename to .{issue.detected_ext}
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </section>
          )}

          {/* Missing Files Tab */}
          {activeTab === "missing" && (
            <section className="space-y-3">
              <div className="flex items-center justify-between gap-2">
                <p className="text-xs text-[var(--text-secondary)]">
                  Local library entries whose audio file can no longer be found on disk.
                </p>
                {report.missing_files.length > 0 && (
                  <button
                    type="button"
                    disabled={busyId !== null}
                    onClick={() =>
                      void handlePruneMissing(report.missing_files.map((t) => t.id))
                    }
                    className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-semibold bg-rose-500/20 hover:bg-rose-500/30 border border-rose-500/40 text-rose-300 cursor-pointer disabled:opacity-45"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                    Prune All ({report.missing_files.length})
                  </button>
                )}
              </div>

              {report.missing_files.length === 0 ? (
                <div className="p-8 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] flex items-center justify-center gap-2 text-xs text-[var(--text-secondary)]">
                  <CheckCircle2 className="w-4 h-4 text-[var(--accent)]" />
                  Every local track file exists on disk!
                </div>
              ) : (
                <div className="space-y-1.5">
                  {report.missing_files.map((t) => (
                    <div
                      key={t.id}
                      className="flex items-center justify-between gap-2 p-3 rounded-xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)]"
                    >
                      <div className="min-w-0">
                        <div className="text-xs font-semibold text-[var(--text-primary)] truncate">
                          {t.title} — {t.artist}
                        </div>
                        <div className="text-[10px] font-mono-num text-rose-300/80 truncate">
                          {t.file_path}
                        </div>
                      </div>
                      <button
                        type="button"
                        disabled={busyId !== null}
                        onClick={() => void handlePruneMissing([t.id])}
                        className="px-2.5 py-1.5 rounded-lg text-xs font-medium bg-[var(--bg-surface)] hover:bg-rose-500/20 text-rose-300 cursor-pointer shrink-0"
                      >
                        Remove
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </section>
          )}

          {/* Quality & Metadata Tab */}
          {activeTab === "quality" && (
            <section className="grid lg:grid-cols-2 gap-4">
              <div className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-2.5">
                <h3 className="text-xs font-bold uppercase tracking-wider text-[var(--text-muted)]">
                  Low Bitrate (&lt; 160 kbps) · {report.low_bitrate_tracks.length}
                </h3>
                {report.low_bitrate_tracks.length === 0 ? (
                  <div className="py-6 text-center text-xs text-[var(--text-muted)]">
                    No low-bitrate files found.
                  </div>
                ) : (
                  <div className="max-h-96 overflow-y-auto space-y-1.5 pr-1">
                    {report.low_bitrate_tracks.map((t) => (
                      <div
                        key={t.id}
                        className="flex items-center justify-between gap-2 px-2.5 py-2 rounded-lg bg-[var(--bg-surface)]"
                      >
                        <div className="min-w-0">
                          <div className="text-xs font-medium text-[var(--text-primary)] truncate">
                            {t.title}
                          </div>
                          <div className="text-[10px] font-mono-num text-[var(--text-muted)]">
                            {t.bitrate_kbps} kbps · {t.format.toUpperCase()} · {t.artist}
                          </div>
                        </div>
                        <div className="flex items-center gap-1 shrink-0">
                          <button
                            type="button"
                            onClick={() => onPlayTrackById(t.id)}
                            className="p-1.5 rounded hover:bg-[var(--bg-hover)] text-[var(--text-secondary)] cursor-pointer"
                            title="Play"
                          >
                            <Play className="w-3.5 h-3.5" />
                          </button>
                          {!t.is_remote && (
                            <button
                              type="button"
                              onClick={() => void api.revealTrackInExplorer(t.id)}
                              className="p-1.5 rounded hover:bg-[var(--bg-hover)] text-[var(--text-secondary)] cursor-pointer"
                              title="Show in Explorer"
                            >
                              <FolderOpen className="w-3.5 h-3.5" />
                            </button>
                          )}
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-2.5">
                <div className="flex items-center justify-between">
                  <h3 className="text-xs font-bold uppercase tracking-wider text-[var(--text-muted)]">
                    Missing Tags · {report.missing_metadata.length}
                  </h3>
                  <span className="text-[10px] text-[var(--text-muted)]">
                    {report.missing_artwork_count} without cover art
                  </span>
                </div>
                {report.missing_metadata.length === 0 ? (
                  <div className="py-6 text-center text-xs text-[var(--text-muted)]">
                    All tracks have artist &amp; album tags!
                  </div>
                ) : (
                  <div className="max-h-96 overflow-y-auto space-y-1.5 pr-1">
                    {report.missing_metadata.slice(0, 120).map((t) => (
                      <div
                        key={t.id}
                        className="flex items-center justify-between gap-2 px-2.5 py-2 rounded-lg bg-[var(--bg-surface)]"
                      >
                        <div className="min-w-0">
                          <div className="text-xs font-medium text-[var(--text-primary)] truncate">
                            {t.title}
                          </div>
                          <div className="text-[10px] text-[var(--text-muted)] truncate">
                            {t.artist} · {t.album}
                            {t.duration_ms === 0 ? " · 0:00 duration" : ""}
                          </div>
                        </div>
                        <div className="flex items-center gap-1 shrink-0">
                          <button
                            type="button"
                            onClick={() => onPlayTrackById(t.id)}
                            className="p-1.5 rounded hover:bg-[var(--bg-hover)] text-[var(--text-secondary)] cursor-pointer"
                            title="Play"
                          >
                            <Play className="w-3.5 h-3.5" />
                          </button>
                          {!t.is_remote && (
                            <button
                              type="button"
                              onClick={() => void api.revealTrackInExplorer(t.id)}
                              className="p-1.5 rounded hover:bg-[var(--bg-hover)] text-[var(--text-secondary)] cursor-pointer"
                              title="Show in Explorer"
                            >
                              <FolderOpen className="w-3.5 h-3.5" />
                            </button>
                          )}
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </section>
          )}
        </>
      ) : null}
    </div>
  );
}

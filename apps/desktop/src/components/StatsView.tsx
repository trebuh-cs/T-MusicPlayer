import { useMemo } from "react";
import {
  BarChart3,
  Clock,
  Disc3,
  Flame,
  Heart,
  ListMusic,
  Music,
  Play,
  SkipForward,
  Sparkles,
  TrendingUp,
} from "lucide-react";
import { getCoverUrl } from "../services/api";
import type { Playlist, Track } from "../types";
import { formatSkipScore, getEffectiveSkipScore } from "../utils/autoPlaylist";

interface StatsViewProps {
  tracks: Track[];
  playlists: Playlist[];
  activeTrackId: string | null;
  onPlayTrack: (track: Track, context: Track[]) => void;
  onOpenPlaylist: (playlistId: string) => void;
  onToggleFavorite: (trackId: string) => void;
  onToggleAutoExcluded: (track: Track, excluded: boolean) => void;
}

function formatHoursMinutes(totalMs: number): string {
  const totalSec = Math.max(0, Math.floor(totalMs / 1000));
  const hrs = Math.floor(totalSec / 3600);
  const mins = Math.floor((totalSec % 3600) / 60);
  if (hrs > 0) return `${hrs}h ${mins}m`;
  return `${mins}m`;
}

function formatRelativeTime(unixSec: number): string {
  if (!unixSec || unixSec <= 0) return "Never";
  const diffSec = Math.max(0, Math.floor(Date.now() / 1000) - unixSec);
  if (diffSec < 60) return "Just now";
  if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m ago`;
  if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}h ago`;
  if (diffSec < 86400 * 30) return `${Math.floor(diffSec / 86400)}d ago`;
  return new Date(unixSec * 1000).toLocaleDateString();
}

function formatBytes(bytes: number): string {
  if (bytes >= 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }
  return `${(bytes / (1024 * 1024)).toFixed(0)} MB`;
}

export function StatsView({
  tracks,
  playlists,
  activeTrackId,
  onPlayTrack,
  onOpenPlaylist,
  onToggleFavorite,
  onToggleAutoExcluded,
}: StatsViewProps) {
  const stats = useMemo(() => {
    let totalPlays = 0;
    let totalManualPlays = 0;
    let totalSkips = 0;
    let estimatedListenMs = 0;
    let totalLibraryMs = 0;
    let totalLibraryBytes = 0;
    let favoriteCount = 0;
    let loudnessMeasured = 0;
    let bitrateSum = 0;
    let bitrateCount = 0;

    const artistMap = new Map<
      string,
      { artist: string; plays: number; trackCount: number; listenMs: number; favs: number }
    >();
    const formatMap = new Map<string, { format: string; count: number; bytes: number }>();

    for (const t of tracks) {
      totalPlays += t.play_count;
      totalManualPlays += t.manual_play_count;
      totalSkips += getEffectiveSkipScore(t);
      estimatedListenMs += t.play_count * (t.duration_ms || 0);
      totalLibraryMs += t.duration_ms || 0;
      totalLibraryBytes += t.file_size || 0;
      if (t.is_favorite) favoriteCount++;
      if (typeof t.loudness_lufs === "number") loudnessMeasured++;
      if (t.bitrate_kbps && t.bitrate_kbps > 0) {
        bitrateSum += t.bitrate_kbps;
        bitrateCount++;
      }

      const artistName = t.artist?.trim() || "Unknown Artist";
      const aEntry = artistMap.get(artistName) ?? {
        artist: artistName,
        plays: 0,
        trackCount: 0,
        listenMs: 0,
        favs: 0,
      };
      aEntry.plays += t.play_count;
      aEntry.trackCount += 1;
      aEntry.listenMs += t.play_count * (t.duration_ms || 0);
      if (t.is_favorite) aEntry.favs += 1;
      artistMap.set(artistName, aEntry);

      const fmt = (t.format || "audio").toUpperCase();
      const fEntry = formatMap.get(fmt) ?? { format: fmt, count: 0, bytes: 0 };
      fEntry.count += 1;
      fEntry.bytes += t.file_size || 0;
      formatMap.set(fmt, fEntry);
    }

    const topTracks = [...tracks]
      .filter((t) => t.play_count > 0)
      .sort(
        (a, b) =>
          b.play_count - a.play_count ||
          b.manual_play_count - a.manual_play_count ||
          b.last_played_at - a.last_played_at
      )
      .slice(0, 12);

    const topArtists = Array.from(artistMap.values())
      .filter((a) => a.plays > 0)
      .sort((a, b) => b.plays - a.plays || b.listenMs - a.listenMs)
      .slice(0, 10);

    const mostSkipped = [...tracks]
      .filter((t) => getEffectiveSkipScore(t) > 0)
      .sort(
        (a, b) =>
          getEffectiveSkipScore(b) - getEffectiveSkipScore(a) ||
          a.play_count - b.play_count
      )
      .slice(0, 8);

    const recentlyPlayed = [...tracks]
      .filter((t) => t.last_played_at > 0)
      .sort((a, b) => b.last_played_at - a.last_played_at)
      .slice(0, 12);

    const formats = Array.from(formatMap.values()).sort((a, b) => b.count - a.count);

    const sortedPlaylists = [...playlists].sort((a, b) => b.track_count - a.track_count);

    const completionRate =
      totalPlays + totalSkips > 0
        ? Math.round((totalPlays / (totalPlays + totalSkips)) * 100)
        : 100;

    return {
      totalPlays,
      totalManualPlays,
      totalSkips,
      estimatedListenMs,
      totalLibraryMs,
      totalLibraryBytes,
      favoriteCount,
      loudnessMeasured,
      avgBitrate: bitrateCount > 0 ? Math.round(bitrateSum / bitrateCount) : 0,
      completionRate,
      topTracks,
      topArtists,
      mostSkipped,
      recentlyPlayed,
      formats,
      sortedPlaylists,
    };
  }, [tracks, playlists]);

  const maxTrackPlays = Math.max(1, stats.topTracks[0]?.play_count ?? 1);
  const maxArtistPlays = Math.max(1, stats.topArtists[0]?.plays ?? 1);

  return (
    <div className="flex-1 min-h-0 overflow-y-auto px-6 py-5 space-y-6">
      {/* Header */}
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <div className="flex items-center gap-2 text-xs font-semibold uppercase tracking-wider text-[var(--accent)]">
            <BarChart3 className="w-4 h-4" />
            T-Wrapped · Listening Stats
          </div>
          <h1 className="text-2xl font-bold text-[var(--text-primary)] mt-0.5">
            Your Music Analytics
          </h1>
          <p className="text-xs text-[var(--text-secondary)] mt-0.5">
            Combined PC &amp; synced Android listening history across {tracks.length} tracks
          </p>
        </div>

        <div className="flex items-center gap-2 text-xs text-[var(--text-secondary)]">
          <span className="px-3 py-1.5 rounded-xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] font-mono-num">
            {formatBytes(stats.totalLibraryBytes)} · {formatHoursMinutes(stats.totalLibraryMs)} catalog
          </span>
        </div>
      </div>

      {/* KPI Strip */}
      <div className="grid grid-cols-2 md:grid-cols-3 xl:grid-cols-6 gap-3">
        {[
          {
            label: "Total Plays",
            value: stats.totalPlays.toLocaleString(),
            sub: `${stats.totalManualPlays} manual picks`,
            icon: Flame,
          },
          {
            label: "Est. Listening Time",
            value: formatHoursMinutes(stats.estimatedListenMs),
            sub: "across played tracks",
            icon: Clock,
          },
          {
            label: "Completion Rate",
            value: `${stats.completionRate}%`,
            sub: `${formatSkipScore(stats.totalSkips)} weighted skips`,
            icon: TrendingUp,
          },
          {
            label: "Favorites",
            value: stats.favoriteCount.toLocaleString(),
            sub: `${tracks.length > 0 ? Math.round((stats.favoriteCount / tracks.length) * 100) : 0}% of library`,
            icon: Heart,
          },
          {
            label: "Avg Bitrate",
            value: stats.avgBitrate > 0 ? `${stats.avgBitrate} kbps` : "—",
            sub: `${stats.formats.length} audio format${stats.formats.length === 1 ? "" : "s"}`,
            icon: Disc3,
          },
          {
            label: "LUFS Measured",
            value: `${stats.loudnessMeasured}/${tracks.length}`,
            sub: "ready for normalization",
            icon: Sparkles,
          },
        ].map((card) => {
          const Icon = card.icon;
          return (
            <div
              key={card.label}
              className="p-3.5 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-1.5"
            >
              <div className="flex items-center justify-between text-[11px] text-[var(--text-muted)]">
                <span>{card.label}</span>
                <Icon className="w-3.5 h-3.5 text-[var(--accent)]" />
              </div>
              <div className="text-xl font-bold font-mono-num text-[var(--text-primary)]">
                {card.value}
              </div>
              <div className="text-[11px] text-[var(--text-secondary)] truncate">{card.sub}</div>
            </div>
          );
        })}
      </div>

      {/* Main 2-column analytics grid */}
      <div className="grid xl:grid-cols-[1.25fr_1fr] gap-5">
        {/* Top Played Tracks */}
        <section className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-3">
          <div className="flex items-center justify-between">
            <h2 className="text-xs font-bold uppercase tracking-wider text-[var(--text-muted)] flex items-center gap-1.5">
              <Flame className="w-3.5 h-3.5 text-[var(--accent)]" />
              Most Played Tracks
            </h2>
            <span className="text-[11px] text-[var(--text-muted)]">Click any track to play</span>
          </div>

          {stats.topTracks.length === 0 ? (
            <div className="py-10 text-center text-xs text-[var(--text-muted)]">
              No play history recorded yet — play a few songs to build your T-Wrapped!
            </div>
          ) : (
            <div className="space-y-1.5">
              {stats.topTracks.map((track, idx) => {
                const cover = getCoverUrl(track.cover_hash);
                const pct = Math.max(6, Math.round((track.play_count / maxTrackPlays) * 100));
                const isActive = track.id === activeTrackId;
                return (
                  <div
                    key={track.id}
                    className={`group flex items-center gap-3 p-2 rounded-xl border transition-colors ${
                      isActive
                        ? "bg-[var(--accent-soft)] border-[var(--accent)]"
                        : "bg-[var(--bg-surface)] border-transparent hover:border-[var(--border-subtle)]"
                    }`}
                  >
                    <span className="w-6 text-right text-xs font-bold font-mono-num text-[var(--text-muted)] shrink-0">
                      #{idx + 1}
                    </span>
                    <button
                      type="button"
                      onClick={() => onPlayTrack(track, stats.topTracks)}
                      className="relative w-9 h-9 rounded-lg overflow-hidden bg-[var(--bg-base)] border border-[var(--border-subtle)] flex items-center justify-center shrink-0 cursor-pointer"
                    >
                      {cover ? (
                        <img src={cover} alt="" className="w-full h-full object-cover" />
                      ) : (
                        <Music className="w-4 h-4 text-[var(--text-muted)]" />
                      )}
                      <span className="absolute inset-0 bg-black/50 opacity-0 group-hover:opacity-100 flex items-center justify-center transition-opacity">
                        <Play className="w-3.5 h-3.5 text-white fill-current" />
                      </span>
                    </button>

                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="flex items-center justify-between gap-2">
                        <button
                          type="button"
                          onClick={() => onPlayTrack(track, stats.topTracks)}
                          className="text-xs font-semibold text-[var(--text-primary)] truncate text-left hover:text-[var(--accent)] cursor-pointer"
                        >
                          {track.title}
                        </button>
                        <span className="text-[11px] font-mono-num text-[var(--accent)] shrink-0">
                          {track.play_count} plays
                        </span>
                      </div>
                      <div className="flex items-center gap-2">
                        <div className="flex-1 h-1.5 rounded-full bg-[var(--bg-base)] overflow-hidden">
                          <div
                            className="h-full rounded-full"
                            style={{ width: `${pct}%`, backgroundColor: "var(--accent)" }}
                          />
                        </div>
                        <span className="text-[10px] text-[var(--text-muted)] truncate max-w-[140px]">
                          {track.artist}
                        </span>
                      </div>
                    </div>

                    <button
                      type="button"
                      onClick={() => onToggleFavorite(track.id)}
                      className={`p-1.5 rounded-lg cursor-pointer shrink-0 ${
                        track.is_favorite
                          ? "text-rose-400"
                          : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                      }`}
                      title="Toggle favorite"
                    >
                      <Heart className={`w-3.5 h-3.5 ${track.is_favorite ? "fill-current" : ""}`} />
                    </button>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* Right Column: Top Artists + Formats */}
        <div className="space-y-5">
          <section className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-3">
            <h2 className="text-xs font-bold uppercase tracking-wider text-[var(--text-muted)] flex items-center gap-1.5">
              <TrendingUp className="w-3.5 h-3.5 text-[var(--accent)]" />
              Top Artists
            </h2>

            {stats.topArtists.length === 0 ? (
              <div className="py-6 text-center text-xs text-[var(--text-muted)]">
                Play tracks to rank your top artists.
              </div>
            ) : (
              <div className="space-y-2.5">
                {stats.topArtists.map((a, idx) => {
                  const pct = Math.max(8, Math.round((a.plays / maxArtistPlays) * 100));
                  return (
                    <div key={a.artist} className="space-y-1">
                      <div className="flex items-center justify-between text-xs gap-2">
                        <span className="font-medium text-[var(--text-primary)] truncate">
                          <span className="text-[var(--text-muted)] font-mono-num mr-1.5">
                            {idx + 1}.
                          </span>
                          {a.artist}
                        </span>
                        <span className="text-[11px] font-mono-num text-[var(--text-secondary)] shrink-0">
                          {a.plays} plays · {formatHoursMinutes(a.listenMs)}
                        </span>
                      </div>
                      <div className="h-1.5 rounded-full bg-[var(--bg-base)] overflow-hidden">
                        <div
                          className="h-full rounded-full"
                          style={{ width: `${pct}%`, backgroundColor: "var(--accent)" }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          {/* Audio Formats */}
          <section className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-3">
            <h2 className="text-xs font-bold uppercase tracking-wider text-[var(--text-muted)] flex items-center gap-1.5">
              <Disc3 className="w-3.5 h-3.5 text-[var(--accent)]" />
              Audio Formats &amp; Storage
            </h2>
            <div className="grid grid-cols-2 sm:grid-cols-3 gap-2">
              {stats.formats.map((f) => (
                <div
                  key={f.format}
                  className="p-2.5 rounded-xl bg-[var(--bg-surface)] border border-[var(--border-subtle)]"
                >
                  <div className="text-xs font-bold text-[var(--accent)]">{f.format}</div>
                  <div className="text-sm font-bold font-mono-num text-[var(--text-primary)]">
                    {f.count} tracks
                  </div>
                  <div className="text-[10px] text-[var(--text-muted)] font-mono-num">
                    {formatBytes(f.bytes)}
                  </div>
                </div>
              ))}
            </div>
          </section>
        </div>
      </div>

      {/* Bottom 3-column grid: Recently Played, Most Skipped, Playlists */}
      <div className="grid lg:grid-cols-3 gap-5">
        {/* Recently Played */}
        <section className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-2.5">
          <h2 className="text-xs font-bold uppercase tracking-wider text-[var(--text-muted)] flex items-center gap-1.5">
            <Clock className="w-3.5 h-3.5 text-[var(--accent)]" />
            Recently Played
          </h2>
          {stats.recentlyPlayed.length === 0 ? (
            <div className="py-6 text-center text-xs text-[var(--text-muted)]">
              No recent listening activity yet.
            </div>
          ) : (
            <div className="space-y-1.5">
              {stats.recentlyPlayed.map((t) => (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => onPlayTrack(t, stats.recentlyPlayed)}
                  className="w-full flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] text-left cursor-pointer"
                >
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-[var(--text-primary)] truncate">
                      {t.title}
                    </div>
                    <div className="text-[10px] text-[var(--text-muted)] truncate">{t.artist}</div>
                  </div>
                  <span className="text-[10px] font-mono-num text-[var(--text-secondary)] shrink-0">
                    {formatRelativeTime(t.last_played_at)}
                  </span>
                </button>
              ))}
            </div>
          )}
        </section>

        {/* Most Skipped */}
        <section className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-2.5">
          <h2 className="text-xs font-bold uppercase tracking-wider text-[var(--text-muted)] flex items-center gap-1.5">
            <SkipForward className="w-3.5 h-3.5 text-[var(--accent)]" />
            Most Skipped
          </h2>
          {stats.mostSkipped.length === 0 ? (
            <div className="py-6 text-center text-xs text-[var(--text-muted)]">
              No skipped tracks recorded yet.
            </div>
          ) : (
            <div className="space-y-1.5">
              {stats.mostSkipped.map((t) => (
                <div
                  key={t.id}
                  className="flex items-center justify-between gap-2 px-2.5 py-1.5 rounded-lg bg-[var(--bg-surface)]"
                >
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-[var(--text-primary)] truncate">
                      {t.title}
                    </div>
                    <div
                      className="text-[10px] text-[var(--text-muted)]"
                      title={`Auto Playlist skips: ${t.skip_count} (×1.0) · Outside Auto skips: ${t.minor_skip_count ?? 0} (×0.1)`}
                    >
                      {formatSkipScore(getEffectiveSkipScore(t))} skips · {t.play_count} plays
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => onToggleAutoExcluded(t, !t.auto_excluded)}
                    className={`px-2 py-1 rounded text-[10px] font-semibold border cursor-pointer shrink-0 ${
                      t.auto_excluded
                        ? "bg-rose-500/15 border-rose-500/40 text-rose-300"
                        : "bg-[var(--bg-base)] border-[var(--border-subtle)] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                    }`}
                  >
                    {t.auto_excluded ? "Excluded" : "Exclude Auto"}
                  </button>
                </div>
              ))}
            </div>
          )}
        </section>

        {/* Playlists Overview */}
        <section className="p-4 rounded-2xl bg-[var(--bg-elevated)] border border-[var(--border-subtle)] space-y-2.5">
          <h2 className="text-xs font-bold uppercase tracking-wider text-[var(--text-muted)] flex items-center gap-1.5">
            <ListMusic className="w-3.5 h-3.5 text-[var(--accent)]" />
            Playlists ({stats.sortedPlaylists.length})
          </h2>
          {stats.sortedPlaylists.length === 0 ? (
            <div className="py-6 text-center text-xs text-[var(--text-muted)]">
              No playlists created yet.
            </div>
          ) : (
            <div className="space-y-1.5">
              {stats.sortedPlaylists.map((pl) => (
                <button
                  key={pl.id}
                  type="button"
                  onClick={() => onOpenPlaylist(pl.id)}
                  className="w-full flex items-center justify-between gap-2 px-2.5 py-2 rounded-lg bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] text-left cursor-pointer"
                >
                  <span className="text-xs font-medium text-[var(--text-primary)] truncate">
                    {pl.name}
                  </span>
                  <span className="text-[10px] font-mono-num text-[var(--text-secondary)] shrink-0">
                    {pl.track_count} tracks · {formatHoursMinutes(pl.total_duration_ms)}
                  </span>
                </button>
              ))}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}

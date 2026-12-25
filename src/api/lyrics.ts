/**
 * @file lyrics.ts
 * Typed Tauri IPC wrapper for lyrics lookup (local LRC, embedded tags, LRCLIB/cache)
 * and per-track cache invalidation.
 *
 * Cross-layer contract:
 * - Commands invoked (2): `get_track_lyrics`, `clear_track_lyrics_cache`.
 *
 * Units contract:
 * - `LyricLine.timeMs`, `LyricsResult.offsetMs`, and request `durationMs` are in milliseconds (`ms`).
 *
 * Consumers: `LyricsDrawer`.
 */
import { invoke } from "@tauri-apps/api/core";
import type { MediaType } from "./audio";

export type LyricsSource =
  | "localLrc"
  | "embedded"
  | "lrclib"
  | "lrclibCached"
  | "none";

export interface LyricLine {
  /** Timestamp for this lyric line in milliseconds (`ms`). */
  timeMs: number;
  text: string;
}

export interface LyricsResult {
  trackUri: string;
  source: LyricsSource;
  synced: boolean;
  instrumental: boolean;
  lines: LyricLine[];
  plainLyrics: string | null;
  /** Timing offset from LRC metadata in milliseconds (`ms`). */
  offsetMs: number;
}

/**
 * IPC `get_track_lyrics`: resolves synced or plain lyrics for a track.
 * `params.durationMs` is in milliseconds (`ms`). Set `forceRefresh` to bypass cached LRCLIB entries.
 */
export const getTrackLyrics = (params: {
  trackUri: string;
  title: string;
  artist: string;
  album: string;
  durationMs: number;
  mediaType: MediaType;
  forceRefresh?: boolean;
}) =>
  invoke<LyricsResult>("get_track_lyrics", {
    trackUri: params.trackUri,
    title: params.title,
    artist: params.artist,
    album: params.album,
    durationMs: params.durationMs,
    mediaType: params.mediaType,
    forceRefresh: params.forceRefresh ?? false,
  });

/** IPC `clear_track_lyrics_cache`: removes cached lyrics for `trackUri`. */
export const clearTrackLyricsCache = (trackUri: string) =>
  invoke<void>("clear_track_lyrics_cache", { trackUri });

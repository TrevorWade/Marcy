import { invoke } from "@tauri-apps/api/core";
import type { MediaType } from "./audio";

export type LyricsSource =
  | "localLrc"
  | "embedded"
  | "lrclib"
  | "lrclibCached"
  | "none";

export interface LyricLine {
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
  offsetMs: number;
}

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

export const clearTrackLyricsCache = (trackUri: string) =>
  invoke<void>("clear_track_lyrics_cache", { trackUri });

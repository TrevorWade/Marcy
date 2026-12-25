/**
 * @file TrackArtwork.tsx
 *
 * Shared cover-art thumbnail component for tracks, albums, audiobooks, and
 * player chrome across desktop and mobile views.
 *
 * Cross-layer connections:
 * - Resolves `artHash` via `artUrl()` (`src/api/library.ts`), returning
 *   `http://marcy-art.localhost/<artHash>.jpg` (Tauri custom art protocol).
 *   `artHash` is null/undefined when embedded artwork is absent.
 *
 * Critical invariants:
 * - Tracks `failedHash` as the exact hash that errored (`failedHash !== artHash`)
 *   and keys the `<img>` on `artHash` so list virtualization and track changes
 *   immediately attempt the new URL instead of sticking on a prior failure.
 */

import { useState } from "react";
import { BookOpen, Music } from "lucide-react";
import { artUrl } from "../../api/library";
import type { MediaType } from "../../api/audio";

/** Props for {@link TrackArtwork}. */
interface TrackArtworkProps {
  /** Content-addressed artwork hash; falsy values render the media-type icon fallback. */
  artHash: string | null | undefined;
  /** Selects the fallback icon (`BookOpen` for `"audiobook"`, `Music` otherwise). */
  mediaType?: MediaType;
  /** Accessible alt text for the rendered `<img>`. */
  alt?: string;
  /** Tailwind sizing classes for the outer container (default `"w-12 h-12"`). */
  className?: string;
  /** Pixel size for the fallback `Music` / `BookOpen` icon. */
  iconSize?: number;
  /** Border-radius preset mapped via {@link ROUNDED_MAP}. */
  rounded?: "md" | "lg" | "xl" | "2xl" | "full";
  /** Renders an active crimson border/ring and corner indicator dot when playing. */
  isPlaying?: boolean;
}

const ROUNDED_MAP: Record<NonNullable<TrackArtworkProps["rounded"]>, string> = {
  md: "rounded-md",
  lg: "rounded-lg",
  xl: "rounded-xl",
  "2xl": "rounded-2xl",
  full: "rounded-full",
};

/**
 * Renders track or audiobook cover art loaded lazily from the `marcy-art`
 * custom protocol, falling back cleanly to a `BookOpen` or `Music` icon if
 * `artHash` is missing or the image fails to load.
 */
export function TrackArtwork({
  artHash,
  mediaType = "music",
  alt = "Cover art",
  className = "w-12 h-12",
  iconSize = 20,
  rounded = "lg",
  isPlaying = false,
}: TrackArtworkProps) {
  // Compare against the exact hash that failed so switching tracks clears the
  // error state without needing a separate useEffect.
  const [failedHash, setFailedHash] = useState<string | null>(null);
  const src = artHash && failedHash !== artHash ? artUrl(artHash) : null;
  const roundCls = ROUNDED_MAP[rounded];

  return (
    <div
      className={`relative shrink-0 overflow-hidden bg-[#161012] border ${
        isPlaying
          ? "border-[#EF4444] ring-1 ring-[#EF4444]/40"
          : "border-[#2A1619]"
      } ${roundCls} ${className} flex items-center justify-center`}
    >
      {src ? (
        <img
          key={artHash}
          src={src}
          alt={alt}
          loading="lazy"
          decoding="async"
          onError={() => setFailedHash(artHash ?? null)}
          className="h-full w-full object-cover"
        />
      ) : mediaType === "audiobook" ? (
        <BookOpen size={iconSize} className="text-[#F87171]/80" />
      ) : (
        <Music size={iconSize} className="text-[#A1A1AA]" />
      )}

      {isPlaying && (
        <span
          className="absolute bottom-1 right-1 h-2.5 w-2.5 rounded-full bg-[#EF4444] shadow-[0_0_8px_#EF4444] ring-2 ring-[#110C0D]"
          aria-hidden="true"
        />
      )}
    </div>
  );
}

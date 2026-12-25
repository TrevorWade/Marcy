/**
 * @file PlaylistCoverGrid.tsx
 *
 * Cover-art tile component for playlists and folder collections.
 *
 * Rendering priority:
 * 1. `customArtHash` (if set): single full-bleed custom cover image.
 * 2. 2×2 mosaic fallback: when `artHashes.length >= 2` (repeating entries for
 *    2- and 3-hash inputs so all four grid quadrants are filled).
 * 3. Single cover image when `artHashes.length === 1`.
 * 4. `ListMusic` fallback icon when no hashes are provided.
 *
 * Cross-layer connections:
 * - Resolves artwork hashes via `artUrl()` (`src/api/library.ts`), which emits
 *   `http://marcy-art.localhost/<hash>.jpg` served by Tauri's custom protocol.
 *
 * Critical invariants:
 * - `MosaicTile` tracks failures by the exact hash string (`failedHash !== hash`)
 *   rather than a boolean so swapping `hash` automatically retries loading
 *   without requiring a reset effect.
 */

import { useState } from "react";
import { ListMusic } from "lucide-react";
import { artUrl } from "../../api/library";

/** Props for {@link PlaylistCoverGrid}. */
interface PlaylistCoverGridProps {
  /** Content-addressed artwork hashes from tracks inside the playlist (used for mosaic fallback). */
  artHashes: string[];
  /** Optional user-uploaded or folder-specific custom artwork hash; takes priority over `artHashes`. */
  customArtHash?: string | null;
  /** Accessible alt text forwarded to rendered `<img>` tiles. */
  alt?: string;
  /** Tailwind sizing/layout classes for the outer square container. */
  className?: string;
  /** Pixel size for the `ListMusic` fallback icon when no art is available. */
  iconSize?: number;
  /** Corner-radius preset mapped via {@link ROUNDED_MAP}. */
  rounded?: "md" | "lg" | "xl" | "2xl";
  /** Highlights the frame with a crimson ring and corner dot when this playlist is actively playing. */
  isPlaying?: boolean;
}

const ROUNDED_MAP: Record<
  NonNullable<PlaylistCoverGridProps["rounded"]>,
  string
> = {
  md: "rounded-md",
  lg: "rounded-lg",
  xl: "rounded-xl",
  "2xl": "rounded-2xl",
};

/**
 * Renders a single lazily decoded cover image with per-hash error fallback.
 * Storing `failedHash` instead of a boolean avoids stale error state when a
 * virtualized row or reused slot receives a different artwork hash.
 */
function MosaicTile({ hash, alt }: { hash: string; alt: string }) {
  const [failedHash, setFailedHash] = useState<string | null>(null);
  const src = failedHash !== hash ? artUrl(hash) : null;
  if (!src) {
    return (
      <div className="flex h-full w-full items-center justify-center bg-[#1A1013]">
        <ListMusic size={14} className="text-[#A1A1AA]/60" />
      </div>
    );
  }
  return (
    <img
      key={hash}
      src={src}
      alt={alt}
      loading="lazy"
      decoding="async"
      onError={() => setFailedHash(hash)}
      className="h-full w-full object-cover"
    />
  );
}

/**
 * Displays a playlist's custom cover when present, otherwise builds a 4-tile
 * mosaic (for 2+ unique track hashes), a single cover (for 1 hash), or a
 * `ListMusic` placeholder icon.
 */
export function PlaylistCoverGrid({
  artHashes,
  customArtHash = null,
  alt = "Playlist cover",
  className = "w-14 h-14",
  iconSize = 22,
  rounded = "lg",
  isPlaying = false,
}: PlaylistCoverGridProps) {
  const roundCls = ROUNDED_MAP[rounded];

  // Build a 4-slot 2x2 mosaic only when no custom cover overrides it.
  // For 2 or 3 hashes, duplicate diagonally so the grid never shows blank cells.
  let tiles: string[] = [];
  if (!customArtHash) {
    if (artHashes.length >= 4) {
      tiles = artHashes.slice(0, 4);
    } else if (artHashes.length === 3) {
      tiles = [artHashes[0], artHashes[1], artHashes[2], artHashes[0]];
    } else if (artHashes.length === 2) {
      tiles = [artHashes[0], artHashes[1], artHashes[1], artHashes[0]];
    }
  }

  return (
    <div
      className={`relative shrink-0 overflow-hidden bg-gradient-to-br from-[#2B1014] to-[#120A0C] ${
        isPlaying ? "ring-2 ring-[#EF4444]" : ""
      } ${roundCls} ${className} flex items-center justify-center`}
    >
      {customArtHash ? (
        <MosaicTile hash={customArtHash} alt={alt} />
      ) : tiles.length === 4 ? (
        <div className="grid h-full w-full grid-cols-2 grid-rows-2">
          {tiles.map((hash, idx) => (
            <MosaicTile key={`${hash}-${idx}`} hash={hash} alt={alt} />
          ))}
        </div>
      ) : artHashes.length === 1 ? (
        <MosaicTile hash={artHashes[0]} alt={alt} />
      ) : (
        <ListMusic size={iconSize} className="text-[#F87171]" />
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

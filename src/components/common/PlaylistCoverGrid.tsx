import { useState } from "react";
import { ListMusic } from "lucide-react";
import { artUrl } from "../../api/library";

interface PlaylistCoverGridProps {
  artHashes: string[];
  customArtHash?: string | null;
  alt?: string;
  className?: string;
  iconSize?: number;
  rounded?: "md" | "lg" | "xl" | "2xl";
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

import { useState } from "react";
import { BookOpen, Music } from "lucide-react";
import { artUrl } from "../../api/library";
import type { MediaType } from "../../api/audio";

interface TrackArtworkProps {
  artHash: string | null | undefined;
  mediaType?: MediaType;
  alt?: string;
  className?: string;
  iconSize?: number;
  rounded?: "md" | "lg" | "xl" | "2xl" | "full";
  isPlaying?: boolean;
}

const ROUNDED_MAP: Record<NonNullable<TrackArtworkProps["rounded"]>, string> = {
  md: "rounded-md",
  lg: "rounded-lg",
  xl: "rounded-xl",
  "2xl": "rounded-2xl",
  full: "rounded-full",
};

export function TrackArtwork({
  artHash,
  mediaType = "music",
  alt = "Cover art",
  className = "w-12 h-12",
  iconSize = 20,
  rounded = "lg",
  isPlaying = false,
}: TrackArtworkProps) {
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

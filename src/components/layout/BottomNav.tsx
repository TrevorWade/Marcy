/**
 * @file BottomNav.tsx
 *
 * Mobile-only bottom navigation bar (`md:hidden`) for the responsive shell.
 * Paired with `MiniPlayer` below the `md` breakpoint; desktop replaces both
 * with `Sidebar` and `DesktopPlayerBar`.
 *
 * Cross-layer connections:
 * - Reads `activeRoute`, `libraryModePref`, `musicCount`, and `audiobookCount`
 *   and invokes `setRoute` / `openBooksHome` on `useMarcyStore`.
 * - Mounted directly by `App.tsx` below `MiniPlayer`.
 *
 * Critical invariants:
 * - Hybrid tab order is `Home | Search | Your Library` (3 equal grid columns).
 * - Audiobooks-only tab order is `Home | Books | Search` (3 equal grid columns).
 * - Uses `pb-safe` so touch targets clear the Android gesture/navigation bar
 *   in edge-to-edge WebView layouts.
 */

import { BookOpen, Home, Library, Search } from "lucide-react";
import { type AppRoute, useMarcyStore } from "../../store/useMarcyStore";
import { getEffectiveAudiobookOnly } from "../../utils/audiobooks";

/**
 * Renders the 3-tab mobile navigation bar (`Home | Search | Your Library` in
 * hybrid mode, `Home | Books | Search` in audiobooks-only mode).
 * Hidden at `md` and above where {@link Sidebar} provides primary navigation.
 */
export function BottomNav() {
  const activeRoute = useMarcyStore((s) => s.activeRoute);
  const libraryModePref = useMarcyStore((s) => s.libraryModePref);
  const musicCount = useMarcyStore((s) => s.musicCount);
  const audiobookCount = useMarcyStore((s) => s.audiobookCount);
  const setRoute = useMarcyStore((s) => s.setRoute);
  const openBooksHome = useMarcyStore((s) => s.openBooksHome);

  const audiobookOnly = getEffectiveAudiobookOnly(
    libraryModePref,
    musicCount,
    audiobookCount
  );

  // Preserve exact mobile tab order:
  // - Hybrid: Home | Search | Your Library
  // - Audiobooks-only: Home | Books | Search
  const tabs: {
    id: AppRoute;
    label: string;
    icon: typeof Home;
    onSelect: () => void;
  }[] = audiobookOnly
    ? [
        {
          id: "home",
          label: "Home",
          icon: Home,
          onSelect: () => setRoute("home"),
        },
        {
          id: "library",
          label: "Books",
          icon: BookOpen,
          onSelect: () => openBooksHome(),
        },
        {
          id: "search",
          label: "Search",
          icon: Search,
          onSelect: () => setRoute("search"),
        },
      ]
    : [
        {
          id: "home",
          label: "Home",
          icon: Home,
          onSelect: () => setRoute("home"),
        },
        {
          id: "search",
          label: "Search",
          icon: Search,
          onSelect: () => setRoute("search"),
        },
        {
          id: "library",
          label: "Your Library",
          icon: Library,
          onSelect: () => setRoute("library"),
        },
      ];

  return (
    <nav
      aria-label="Mobile navigation"
      className="md:hidden shrink-0 bg-gradient-to-t from-black via-black/95 to-black/85 pb-safe"
    >
      <div className="grid grid-cols-3">
        {tabs.map(({ id, label, icon: Icon, onSelect }) => {
          const active = activeRoute === id;
          return (
            <button
              key={id}
              type="button"
              onClick={onSelect}
              aria-current={active ? "page" : undefined}
              className={`flex min-h-[56px] flex-col items-center justify-center gap-1 transition-colors ${
                active ? "text-white" : "text-[#A1A1AA] hover:text-white"
              }`}
            >
              <Icon
                size={21}
                className={active ? "text-[#EF4444]" : "text-current"}
                strokeWidth={active ? 2.4 : 1.8}
              />
              <span
                className={`text-xs font-semibold ${
                  active ? "text-white" : "text-[#A1A1AA]"
                }`}
              >
                {label}
              </span>
            </button>
          );
        })}
      </div>
    </nav>
  );
}

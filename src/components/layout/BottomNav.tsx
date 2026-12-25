/**
 * @file BottomNav.tsx
 *
 * Mobile-only bottom navigation bar (`md:hidden`) for the responsive shell.
 * Paired with `MiniPlayer` below the `md` breakpoint; desktop replaces both
 * with `Sidebar` and `DesktopPlayerBar`.
 *
 * Cross-layer connections:
 * - Reads `activeRoute` and invokes `setRoute` on `useMarcyStore`.
 * - Mounted directly by `App.tsx` below `MiniPlayer`.
 *
 * Critical invariants:
 * - Exact tab order is `Home | Search | Your Library` (3 equal grid columns).
 * - Uses `pb-safe` so touch targets clear the Android gesture/navigation bar
 *   in edge-to-edge WebView layouts.
 */

import { Home, Library, Search } from "lucide-react";
import { type AppRoute, useMarcyStore } from "../../store/useMarcyStore";

/**
 * Renders the 3-tab mobile navigation bar (`Home | Search | Your Library`).
 * Hidden at `md` and above where {@link Sidebar} provides primary navigation.
 */
export function BottomNav() {
  const activeRoute = useMarcyStore((s) => s.activeRoute);
  const setRoute = useMarcyStore((s) => s.setRoute);

  // Preserve exact mobile tab order: Home | Search | Your Library.
  const tabs: { id: AppRoute; label: string; icon: typeof Home }[] = [
    { id: "home", label: "Home", icon: Home },
    { id: "search", label: "Search", icon: Search },
    { id: "library", label: "Your Library", icon: Library },
  ];

  return (
    <nav
      aria-label="Mobile navigation"
      className="md:hidden shrink-0 bg-gradient-to-t from-black via-black/95 to-black/85 pb-safe"
    >
      <div className="grid grid-cols-3">
        {tabs.map(({ id, label, icon: Icon }) => {
          const active = activeRoute === id;
          return (
            <button
              key={id}
              type="button"
              onClick={() => setRoute(id)}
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

import { Home, Library, Search } from "lucide-react";
import { type AppRoute, useMarcyStore } from "../../store/useMarcyStore";

export function BottomNav() {
  const activeRoute = useMarcyStore((s) => s.activeRoute);
  const setRoute = useMarcyStore((s) => s.setRoute);

  const tabs: { id: AppRoute; label: string; icon: typeof Home }[] = [
    { id: "library", label: "Your Library", icon: Library },
    { id: "search", label: "Search", icon: Search },
    { id: "home", label: "Home", icon: Home },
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
              className={`flex min-h-[54px] flex-col items-center justify-center gap-1 transition-colors ${
                active ? "text-white" : "text-[#A1A1AA] hover:text-white"
              }`}
            >
              <Icon
                size={21}
                className={active ? "text-[#EF4444]" : "text-current"}
                strokeWidth={active ? 2.4 : 1.8}
              />
              <span
                className={`text-[10px] font-semibold ${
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

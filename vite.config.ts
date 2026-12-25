/**
 * @file vite.config.ts
 * Vite + React + Tailwind v4 build and dev-server configuration tuned for Tauri v2.
 *
 * Cross-layer invariants:
 * - Dev server binds strictly to port `1420` (matching Tauri's `devUrl`).
 * - When `TAURI_DEV_HOST` is set (e.g., Android device/emulator live reload), exposes the dev
 *   server on that host and pins HMR WebSocket traffic to port `1421`.
 * - Ignores `src-tauri/**` in Vite's file watcher so Rust/Gradle builds do not trigger web reloads.
 * - `manualChunks` splits heavy vendor dependencies into dedicated cacheable chunks so app code
 *   updates do not invalidate unchanged library bundles.
 */
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

/** Optional host injected by Tauri CLI for remote/mobile WebView dev connections. */
const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  plugins: [react(), tailwindcss()],
  // Preserve Rust compiler diagnostics alongside Vite logs in the Tauri CLI terminal.
  clearScreen: false,
  build: {
    rollupOptions: {
      output: {
        // Isolate third-party runtime packages into stable vendor chunks for faster incremental builds & caching.
        manualChunks(id) {
          if (!id.includes("node_modules")) return;
          if (id.includes("react-dom") || id.includes("/react/")) return "react-vendor";
          if (id.includes("@dnd-kit")) return "dnd-vendor";
          if (id.includes("lucide-react")) return "icons-vendor";
          if (id.includes("@tauri-apps")) return "tauri-vendor";
          if (id.includes("@tanstack/react-virtual") || id.includes("zustand")) {
            return "state-vendor";
          }
        },
      },
    },
  },
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    // Separate HMR WebSocket port (1421) is required when proxying mobile/remote dev hosts.
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});

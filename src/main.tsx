/**
 * @file main.tsx
 * Vite/React DOM entry point mounting `<App />` into `#root`.
 *
 * StrictMode note:
 * `<StrictMode>` intentionally double-invokes `useEffect` setup/cleanup in development.
 * All Tauri event listeners, timers, and `window.__marcyHandleBack` registrations inside
 * `useMarcyStore.init()` and `App.tsx` must remain idempotent and clean up reliably.
 */
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import App from "./App";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>
);

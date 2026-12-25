/**
 * @file useDialogFocusTrap.ts
 * Accessible LIFO modal/drawer focus trap and Escape key coordinator.
 *
 * Cross-layer callers/consumers:
 * - Used by modal/drawer overlays (settings, sleep timer, diagnostics, Spotify import, etc.).
 * - `App.tsx` queries `hasOpenDialog()` in its global `keydown` handler so desktop playback
 *   and search shortcuts do not fire while a dialog is open.
 *
 * Critical invariants:
 * - A module-level LIFO stack (`openDialogStack`) ensures that when dialogs are stacked, only
 *   the topmost dialog receives initial focus, handles `Escape`, and wraps `Tab`/`Shift+Tab`.
 * - Keydown listeners are attached in the capture phase (`true`) so Escape closes the active
 *   dialog before inner handlers or `window` listeners observe it.
 * - On unmount/close, focus is restored to `previousFocus` only if the closed entry was on top,
 *   the previous element is still connected, and restoring it will not pull focus out of an
 *   underlying stacked dialog.
 */
import { type RefObject, useEffect, useRef } from "react";

interface DialogStackEntry {
  id: symbol;
  containerRef: RefObject<HTMLElement | null>;
}

/** LIFO stack of currently mounted/open trapped dialogs; the last entry is the active top dialog. */
const openDialogStack: DialogStackEntry[] = [];

/**
 * Returns `true` if at least one dialog/drawer focus trap is currently active.
 * Used by `App.tsx` to gate global keyboard shortcuts while overlays are open.
 */
export function hasOpenDialog(): boolean {
  return openDialogStack.length > 0;
}

const FOCUSABLE_SELECTOR = [
  'a[href]:not([tabindex="-1"])',
  'button:not([disabled]):not([tabindex="-1"])',
  'input:not([disabled]):not([tabindex="-1"])',
  'select:not([disabled]):not([tabindex="-1"])',
  'textarea:not([disabled]):not([tabindex="-1"])',
  'summary:not([tabindex="-1"])',
  '[contenteditable="true"]:not([tabindex="-1"])',
  '[tabindex]:not([tabindex="-1"])',
].join(",");

/**
 * Returns visible, non-`aria-hidden` focusable descendants inside `container`.
 * Uses `getClientRects().length > 0` to skip `display: none` nodes while preserving the
 * currently focused element even if layout rects are temporarily empty.
 */
function getFocusable(container: HTMLElement): HTMLElement[] {
  return Array.from(
    container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)
  ).filter((el) => {
    if (el.getAttribute("aria-hidden") === "true") return false;
    return el.getClientRects().length > 0 || el === document.activeElement;
  });
}

/**
 * Traps keyboard focus inside `containerRef` while `open` is `true`, closes on `Escape`,
 * and restores prior focus on teardown.
 *
 * @param open Whether the dialog/drawer is currently visible and trapped.
 * @param containerRef Ref to the dialog root element (should have `tabIndex={-1}` if it may
 *   contain zero focusable children).
 * @param onClose Optional callback invoked when the user presses `Escape` while this dialog
 *   is on top of the stack. Stored in a ref so inline callbacks do not re-register the stack entry.
 */
export function useDialogFocusTrap(
  open: boolean,
  containerRef: RefObject<HTMLElement | null>,
  onClose?: () => void
) {
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const id = Symbol("dialog");
    openDialogStack.push({ id, containerRef });
    const previousFocus =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;

    // Defer initial focus by one animation frame so portal/conditional children have mounted
    // and laid out; bail if another dialog stacked above or this one unmounted.
    const raf = window.requestAnimationFrame(() => {
      const top = openDialogStack[openDialogStack.length - 1];
      if (!top || top.id !== id) return;
      const container = containerRef.current;
      if (!container) return;
      if (!container.contains(document.activeElement)) {
        const focusable = getFocusable(container);
        if (focusable.length > 0) {
          focusable[0].focus({ preventScroll: true });
        } else {
          container.focus({ preventScroll: true });
        }
      }
    });

    const onKeyDown = (e: KeyboardEvent) => {
      const top = openDialogStack[openDialogStack.length - 1];
      if (!top || top.id !== id) return;

      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        onCloseRef.current?.();
        return;
      }

      if (e.key !== "Tab") return;
      const container = containerRef.current;
      if (!container) return;

      const focusable = getFocusable(container);
      if (focusable.length === 0) {
        e.preventDefault();
        container.focus({ preventScroll: true });
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement as HTMLElement | null;

      if (e.shiftKey) {
        if (
          !active ||
          active === first ||
          active === container ||
          !container.contains(active)
        ) {
          e.preventDefault();
          last.focus();
        }
      } else if (!active || active === last || !container.contains(active)) {
        e.preventDefault();
        first.focus();
      }
    };

    // Capture phase ensures Escape/Tab interception runs before bubbling child/window listeners.
    document.addEventListener("keydown", onKeyDown, true);

    return () => {
      window.cancelAnimationFrame(raf);
      document.removeEventListener("keydown", onKeyDown, true);
      const wasTop = openDialogStack[openDialogStack.length - 1]?.id === id;
      const idx = openDialogStack.findIndex((entry) => entry.id === id);
      if (idx >= 0) {
        openDialogStack.splice(idx, 1);
      }
      // Restore focus only when closing the top dialog and when the target stays valid inside
      // whichever dialog (if any) is now exposed beneath it.
      if (wasTop && previousFocus && previousFocus.isConnected) {
        const newTop = openDialogStack[openDialogStack.length - 1];
        if (!newTop || newTop.containerRef.current?.contains(previousFocus)) {
          previousFocus.focus({ preventScroll: true });
        }
      }
    };
  }, [open, containerRef]);
}

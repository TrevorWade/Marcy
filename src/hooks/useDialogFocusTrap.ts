import { type RefObject, useEffect, useRef } from "react";

interface DialogStackEntry {
  id: symbol;
  containerRef: RefObject<HTMLElement | null>;
}

const openDialogStack: DialogStackEntry[] = [];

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

function getFocusable(container: HTMLElement): HTMLElement[] {
  return Array.from(
    container.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)
  ).filter((el) => {
    if (el.getAttribute("aria-hidden") === "true") return false;
    return el.getClientRects().length > 0 || el === document.activeElement;
  });
}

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

    document.addEventListener("keydown", onKeyDown, true);

    return () => {
      window.cancelAnimationFrame(raf);
      document.removeEventListener("keydown", onKeyDown, true);
      const wasTop = openDialogStack[openDialogStack.length - 1]?.id === id;
      const idx = openDialogStack.findIndex((entry) => entry.id === id);
      if (idx >= 0) {
        openDialogStack.splice(idx, 1);
      }
      if (wasTop && previousFocus && previousFocus.isConnected) {
        const newTop = openDialogStack[openDialogStack.length - 1];
        if (!newTop || newTop.containerRef.current?.contains(previousFocus)) {
          previousFocus.focus({ preventScroll: true });
        }
      }
    };
  }, [open, containerRef]);
}

import { useEffect, useRef } from "react";
import { findDialogDefaultButton, topmostDesktopDialogLayer } from "../lib/dialogBehavior";

const FOCUSABLE_SELECTOR = [
  "button:not(:disabled)",
  "[href]",
  "input:not(:disabled):not([type='hidden'])",
  "select:not(:disabled)",
  "textarea:not(:disabled)",
  "[contenteditable]:not([contenteditable='false'])",
  "[tabindex]:not([tabindex='-1'])",
].join(",");

export function useDesktopDialogLayer(open: boolean, onClose: () => void) {
  const layerRef = useRef<HTMLDivElement | null>(null);
  const onCloseRef = useRef(onClose);

  useEffect(() => {
    onCloseRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    if (!open) return undefined;
    const layer = layerRef.current;
    if (!layer) return undefined;
    const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;

    const focusFrame = window.requestAnimationFrame(() => {
      if (layer.contains(document.activeElement)) return;
      layer.querySelector<HTMLElement>("[autofocus], input:not(:disabled), textarea:not(:disabled), select:not(:disabled), button:not(:disabled)")?.focus();
    });

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || document.querySelector(".confirm-layer")) return;
      if (topmostDesktopDialogLayer() !== layer) return;

      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        onCloseRef.current();
        return;
      }

      if (event.key === "Enter" && !event.ctrlKey && !event.metaKey && !event.altKey && !event.shiftKey) {
        const target = event.target;
        const isSingleLineInput = target instanceof HTMLInputElement
          && !["button", "submit", "reset", "checkbox", "radio", "file", "range", "color"].includes(target.type);
        if (isSingleLineInput) {
          const button = findDialogDefaultButton(layer);
          if (button) {
            event.preventDefault();
            event.stopPropagation();
            button.click();
            return;
          }
        }
      }

      if (event.key !== "Tab") return;
      const focusable = Array.from(layer.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR))
        .filter((element) => element.offsetParent !== null || element === document.activeElement);
      if (!focusable.length) {
        event.preventDefault();
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (event.shiftKey && (active === first || !layer.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      window.cancelAnimationFrame(focusFrame);
      document.removeEventListener("keydown", handleKeyDown);
      if (previousFocus?.isConnected) previousFocus.focus();
    };
  }, [open]);

  return layerRef;
}

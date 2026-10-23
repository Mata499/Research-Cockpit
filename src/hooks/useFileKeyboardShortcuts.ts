import { useEffect, useRef } from "react";

export interface FileKeyboardShortcutHandlers {
  enabled?: boolean;
  onOpen?: () => void;
  onRename?: () => void;
  onDelete?: () => void;
  onCopy?: () => void;
  onPaste?: () => void;
  onReveal?: () => void;
  onEscape?: () => void;
}

function isEditableTarget(target: EventTarget | null) {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  return Boolean(target.closest("input, textarea, select, [contenteditable='true'], [data-file-shortcuts='ignore']"));
}

function hasBlockingLayer() {
  return Boolean(document.querySelector("[data-desktop-dialog-layer='true'], .confirm-layer, .floating-menu"));
}

function hasDocumentSelection() {
  return Boolean(window.getSelection()?.toString().trim());
}

export function useFileKeyboardShortcuts(handlers: FileKeyboardShortcutHandlers) {
  const handlersRef = useRef(handlers);

  useEffect(() => {
    handlersRef.current = handlers;
  }, [handlers]);

  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      const current = handlersRef.current;
      if (current.enabled === false || event.defaultPrevented || isEditableTarget(event.target)) return;

      if (hasBlockingLayer()) return;

      if (event.key === "Escape") {
        if (!current.onEscape) return;
        event.preventDefault();
        current.onEscape();
        return;
      }

      const primary = event.ctrlKey || event.metaKey;
      const key = event.key.toLowerCase();

      if (primary && !event.altKey && !event.shiftKey && key === "c" && current.onCopy) {
        if (hasDocumentSelection()) return;
        event.preventDefault();
        current.onCopy();
        return;
      }

      if (primary && !event.altKey && !event.shiftKey && key === "v" && current.onPaste) {
        event.preventDefault();
        current.onPaste();
        return;
      }

      if (!primary && !event.altKey && !event.shiftKey && event.key === "Enter" && current.onOpen) {
        event.preventDefault();
        current.onOpen();
        return;
      }

      if (!primary && !event.altKey && !event.shiftKey && event.key === "F2" && current.onRename) {
        event.preventDefault();
        current.onRename();
        return;
      }

      if (!primary && !event.altKey && !event.shiftKey && event.key === "Delete" && current.onDelete) {
        event.preventDefault();
        current.onDelete();
        return;
      }

      if (!primary && event.altKey && !event.shiftKey && event.key === "Enter" && current.onReveal) {
        event.preventDefault();
        current.onReveal();
      }
    };

    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, []);
}

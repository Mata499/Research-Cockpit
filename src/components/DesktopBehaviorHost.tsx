import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { createPortal } from "react-dom";
import { TransientNotice } from "./TransientNotice";
import { activateTopmostDialogDefaultButton } from "../lib/dialogBehavior";
import {
  copyDocumentSelection,
  editableSelectionText,
  findEditableTarget,
  getDesktopShortcutAction,
  isEditableWritable,
  performEditableAction,
  selectedDocumentText,
  type EditableAction,
  type EditableTarget,
} from "../lib/desktopBehavior";

type ContextState =
  | { kind: "editable"; target: EditableTarget; x: number; y: number }
  | { kind: "selection"; x: number; y: number }
  | null;

type ContextItem = {
  id: EditableAction | "copySelection";
  label: string;
  shortcut?: string;
  disabled?: boolean;
  dividerBefore?: boolean;
};

const MENU_WIDTH = 220;
const VIEWPORT_PADDING = 8;

function clampMenuPosition(x: number, y: number, height: number) {
  return {
    left: Math.max(VIEWPORT_PADDING, Math.min(x, window.innerWidth - MENU_WIDTH - VIEWPORT_PADDING)),
    top: Math.max(VIEWPORT_PADDING, Math.min(y, window.innerHeight - height - VIEWPORT_PADDING)),
  };
}

export function DesktopBehaviorHost() {
  const [context, setContext] = useState<ContextState>(null);
  const [position, setPosition] = useState({ left: VIEWPORT_PADDING, top: VIEWPORT_PADDING });
  const [notice, setNotice] = useState("");
  const menuRef = useRef<HTMLDivElement | null>(null);
  const contextRef = useRef<ContextState>(null);

  const closeMenu = useCallback(() => setContext(null), []);
  const showNotice = useCallback((message: string) => {
    if (message) setNotice(message);
  }, []);

  // Mirror context into a ref so the global listener effect below does not
  // re-register nine document/window listeners on every menu open/close.
  useEffect(() => {
    contextRef.current = context;
  }, [context]);

  useEffect(() => {
    const handleContextMenu = (event: MouseEvent) => {
      if (event.defaultPrevented) {
        closeMenu();
        return;
      }

      const element = event.target instanceof Element ? event.target : null;
      if (element?.closest("[data-allow-native-context-menu='true']")) {
        closeMenu();
        return;
      }

      event.preventDefault();
      const editable = findEditableTarget(event.target);
      if (editable) {
        editable.focus();
        setContext({ kind: "editable", target: editable, x: event.clientX, y: event.clientY });
        return;
      }

      if (selectedDocumentText().trim()) {
        setContext({ kind: "selection", x: event.clientX, y: event.clientY });
        return;
      }

      closeMenu();
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && contextRef.current) {
        event.preventDefault();
        closeMenu();
        return;
      }
      if (event.defaultPrevented) return;
      const eventTarget = event.target instanceof Element ? event.target : null;
      const isInlineAutosaveShortcut = (event.ctrlKey || event.metaKey)
        && event.key.toLowerCase() === "s"
        && Boolean(eventTarget?.closest("[data-inline-autosave='true']"));
      if (isInlineAutosaveShortcut) return;
      const action = getDesktopShortcutAction(event);
      if (!action) return;
      if (action === "find") {
        const findEvent = new CustomEvent("app:find", { cancelable: true });
        window.dispatchEvent(findEvent);
        event.preventDefault();
        event.stopPropagation();
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      if (action === "save") {
        if (activateTopmostDialogDefaultButton()) return;
        const saveEvent = new CustomEvent("app:save-current", { cancelable: true });
        const wasHandled = !window.dispatchEvent(saveEvent);
        if (!wasHandled) showNotice("当前页面没有需要保存的编辑内容。");
      }
    };

    const handlePointerDown = (event: PointerEvent) => {
      if (!contextRef.current) return;
      const target = event.target;
      if (target instanceof Node && menuRef.current?.contains(target)) return;
      closeMenu();
    };

    const handleMiddleMouse = (event: MouseEvent) => {
      if (event.button !== 1) return;
      const element = event.target instanceof Element ? event.target : null;
      if (element?.closest("[data-allow-middle-click='true']")) return;
      event.preventDefault();
    };

    const handleDragStart = (event: DragEvent) => {
      const element = event.target instanceof Element ? event.target : null;
      if (!element || element.closest("[data-allow-dom-drag='true']")) return;
      if (element.closest("img, svg, a")) event.preventDefault();
    };

    const handleWheel = (event: WheelEvent) => {
      if (!event.ctrlKey) return;
      event.preventDefault();
    };

    document.addEventListener("contextmenu", handleContextMenu);
    document.addEventListener("keydown", handleKeyDown, true);
    document.addEventListener("pointerdown", handlePointerDown, true);
    document.addEventListener("mousedown", handleMiddleMouse, true);
    document.addEventListener("dragstart", handleDragStart, true);
    document.addEventListener("wheel", handleWheel, { passive: false });
    window.addEventListener("blur", closeMenu);
    window.addEventListener("resize", closeMenu);
    window.addEventListener("scroll", closeMenu, true);

    return () => {
      document.removeEventListener("contextmenu", handleContextMenu);
      document.removeEventListener("keydown", handleKeyDown, true);
      document.removeEventListener("pointerdown", handlePointerDown, true);
      document.removeEventListener("mousedown", handleMiddleMouse, true);
      document.removeEventListener("dragstart", handleDragStart, true);
      document.removeEventListener("wheel", handleWheel);
      window.removeEventListener("blur", closeMenu);
      window.removeEventListener("resize", closeMenu);
      window.removeEventListener("scroll", closeMenu, true);
    };
  }, [closeMenu, showNotice]);

  useLayoutEffect(() => {
    if (!context) return;
    const frame = window.requestAnimationFrame(() => {
      const height = menuRef.current?.offsetHeight ?? 220;
      setPosition(clampMenuPosition(context.x, context.y, height));
      const firstEnabled = menuRef.current?.querySelector<HTMLButtonElement>("button:not(:disabled)");
      firstEnabled?.focus();
    });
    return () => window.cancelAnimationFrame(frame);
  }, [context]);

  const items = useMemo<ContextItem[]>(() => {
    if (!context) return [];
    if (context.kind === "selection") {
      return [{ id: "copySelection", label: "复制", shortcut: "Ctrl+C" }];
    }

    const selected = editableSelectionText(context.target);
    const writable = isEditableWritable(context.target);
    return [
      { id: "undo", label: "撤销", shortcut: "Ctrl+Z", disabled: !writable },
      { id: "redo", label: "重做", shortcut: "Ctrl+Y", disabled: !writable },
      { id: "cut", label: "剪切", shortcut: "Ctrl+X", disabled: !writable || !selected, dividerBefore: true },
      { id: "copy", label: "复制", shortcut: "Ctrl+C", disabled: !selected },
      { id: "paste", label: "粘贴", shortcut: "Ctrl+V", disabled: !writable },
      { id: "selectAll", label: "全选", shortcut: "Ctrl+A", dividerBefore: true },
    ];
  }, [context]);

  const runItem = async (item: ContextItem) => {
    if (!context || item.disabled) return;
    try {
      if (item.id === "copySelection") {
        const copied = await copyDocumentSelection();
        if (!copied) showNotice("没有可复制的文字。");
      } else if (context.kind === "editable") {
        const result = await performEditableAction(item.id, context.target);
        if (!result.ok && result.message) showNotice(result.message);
      }
    } catch (cause) {
      showNotice(cause instanceof Error ? cause.message : "操作失败，请使用键盘快捷键重试。");
    } finally {
      closeMenu();
    }
  };

  const handleMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp" && event.key !== "Home" && event.key !== "End") return;
    event.preventDefault();
    const buttons = Array.from(menuRef.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? []);
    if (!buttons.length) return;
    const current = document.activeElement instanceof HTMLButtonElement ? buttons.indexOf(document.activeElement) : -1;
    let next = 0;
    if (event.key === "End") next = buttons.length - 1;
    else if (event.key === "Home") next = 0;
    else if (event.key === "ArrowDown") next = current < 0 ? 0 : (current + 1) % buttons.length;
    else next = current <= 0 ? buttons.length - 1 : current - 1;
    buttons[next]?.focus();
  };

  return (
    <>
      {context ? createPortal(
        <div
          ref={menuRef}
          className="desktop-context-menu"
          role="menu"
          aria-label={context.kind === "editable" ? "文本编辑操作" : "文字操作"}
          style={position}
          onKeyDown={handleMenuKeyDown}
        >
          {items.map((item) => (
            <div key={item.id} className={item.dividerBefore ? "desktop-context-menu__item desktop-context-menu__item--divider" : "desktop-context-menu__item"}>
              <button role="menuitem" disabled={item.disabled} onClick={() => void runItem(item)}>
                <span>{item.label}</span>
                {item.shortcut ? <kbd>{item.shortcut}</kbd> : null}
              </button>
            </div>
          ))}
        </div>,
        document.body,
      ) : null}
      <TransientNotice message={notice} onClose={() => setNotice("")} />
    </>
  );
}

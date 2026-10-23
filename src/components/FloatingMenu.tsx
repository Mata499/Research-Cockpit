import {
  type CSSProperties,
  type MouseEvent,
  type ReactNode,
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";

type FloatingMenuProps = {
  anchor: HTMLElement | null;
  point?: { x: number; y: number } | null;
  open: boolean;
  onClose: () => void;
  children: ReactNode;
  className?: string;
  width?: number;
  gap?: number;
  viewportPadding?: number;
  ariaLabel?: string;
};

type MenuPosition = {
  top: number;
  left: number;
  placement: "top" | "bottom";
  ready: boolean;
};

const INITIAL_POSITION: MenuPosition = {
  top: 0,
  left: 0,
  placement: "bottom",
  ready: false,
};

/**
 * Renders a menu under document.body so it cannot be clipped by tables,
 * cards, panes, or any ancestor using overflow/transform/contain.
 */
export function FloatingMenu({
  anchor,
  point = null,
  open,
  onClose,
  children,
  className = "",
  width = 180,
  gap = 6,
  viewportPadding = 8,
  ariaLabel = "更多操作",
}: FloatingMenuProps) {
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [position, setPosition] = useState<MenuPosition>(INITIAL_POSITION);

  const updatePosition = useCallback(() => {
    if (!open) {
      setPosition(INITIAL_POSITION);
      return;
    }
    if (!point && (!anchor || !document.body.contains(anchor))) {
      setPosition(INITIAL_POSITION);
      onClose();
      return;
    }

    const measuredHeight = menuRef.current?.offsetHeight ?? 0;
    const menuHeight = measuredHeight || 180;
    const maxLeft = Math.max(viewportPadding, window.innerWidth - width - viewportPadding);
    const anchorRect = anchor?.getBoundingClientRect();
    const originLeft = point?.x ?? anchorRect?.right ?? viewportPadding;
    const originTop = point?.y ?? anchorRect?.bottom ?? viewportPadding;
    const left = point
      ? Math.min(Math.max(originLeft, viewportPadding), maxLeft)
      : Math.min(Math.max(originLeft - width, viewportPadding), maxLeft);
    const spaceBelow = window.innerHeight - originTop - viewportPadding;
    const spaceAbove = originTop - viewportPadding;
    const shouldOpenAbove = spaceBelow < menuHeight + gap && spaceAbove > spaceBelow;
    let unclampedTop = point ? originTop : originTop + gap;
    if (shouldOpenAbove) unclampedTop = originTop - menuHeight - gap;
    const maxTop = Math.max(viewportPadding, window.innerHeight - menuHeight - viewportPadding);
    const top = Math.min(Math.max(unclampedTop, viewportPadding), maxTop);

    // Skip the state update when nothing moved; scroll/resize fire per frame.
    setPosition((current) => (
      current.ready
      && current.top === top
      && current.left === left
      && current.placement === (shouldOpenAbove ? "top" : "bottom")
        ? current
        : {
          top,
          left,
          placement: shouldOpenAbove ? "top" : "bottom",
          ready: true,
        }
    ));
  }, [anchor, gap, onClose, open, point, viewportPadding, width]);

  useLayoutEffect(() => {
    if (!open || (!anchor && !point)) {
      setPosition(INITIAL_POSITION);
      return undefined;
    }

    updatePosition();
    const animationFrame = window.requestAnimationFrame(updatePosition);

    const handlePointerDown = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (menuRef.current?.contains(target) || anchor?.contains(target)) return;
      onClose();
    };

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        onClose();
        anchor?.focus();
        return;
      }
      if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
      const items = Array.from(
        menuRef.current?.querySelectorAll<HTMLElement>(
          '[role="menuitem"]:not([disabled]), button:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ) ?? [],
      ).filter((item, index, values) => values.indexOf(item) === index);
      if (!items.length) return;
      event.preventDefault();
      const currentIndex = items.indexOf(document.activeElement as HTMLElement);
      if (event.key === "Home") {
        items[0]?.focus();
        return;
      }
      if (event.key === "End") {
        items.at(-1)?.focus();
        return;
      }
      const delta = event.key === "ArrowDown" ? 1 : -1;
      const nextIndex = currentIndex < 0
        ? delta > 0 ? 0 : items.length - 1
        : (currentIndex + delta + items.length) % items.length;
      items[nextIndex]?.focus();
    };

    const handleViewportChange = () => updatePosition();

    document.addEventListener("pointerdown", handlePointerDown, true);
    document.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("resize", handleViewportChange);
    window.addEventListener("scroll", handleViewportChange, true);
    window.visualViewport?.addEventListener("resize", handleViewportChange);
    window.visualViewport?.addEventListener("scroll", handleViewportChange);

    return () => {
      window.cancelAnimationFrame(animationFrame);
      document.removeEventListener("pointerdown", handlePointerDown, true);
      document.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("resize", handleViewportChange);
      window.removeEventListener("scroll", handleViewportChange, true);
      window.visualViewport?.removeEventListener("resize", handleViewportChange);
      window.visualViewport?.removeEventListener("scroll", handleViewportChange);
    };
  }, [anchor, onClose, open, point, updatePosition]);

  if (!open || (!anchor && !point) || typeof document === "undefined") return null;

  const style: CSSProperties = {
    top: position.top,
    left: position.left,
    width,
    visibility: position.ready ? "visible" : "hidden",
  };

  const stopReactPropagation = (event: MouseEvent<HTMLDivElement>) => {
    event.stopPropagation();
  };

  return createPortal(
    <div
      ref={menuRef}
      className={`floating-menu floating-menu--${position.placement} ${className}`.trim()}
      style={style}
      role="menu"
      aria-label={ariaLabel}
      onClick={stopReactPropagation}
    >
      {children}
    </div>,
    document.body,
  );
}

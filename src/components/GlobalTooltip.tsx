import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

const SHOW_DELAY_MS = 350;
const FOCUS_DELAY_MS = 80;
const VIEWPORT_MARGIN = 8;
const TRIGGER_GAP = 9;

type Placement = "top" | "bottom";

interface ActiveTooltip {
  target: HTMLElement;
  text: string;
}

interface TooltipPosition {
  left: number;
  top: number;
  placement: Placement;
  ready: boolean;
}

const initialPosition: TooltipPosition = {
  left: 0,
  top: 0,
  placement: "top",
  ready: false,
};

function tooltipTarget(source: EventTarget | null): HTMLElement | null {
  if (!(source instanceof Element)) return null;
  return source.closest<HTMLElement>("[data-tooltip]");
}

function tooltipText(target: HTMLElement): string {
  return target.dataset.tooltip?.trim() ?? "";
}

export function GlobalTooltip() {
  const [active, setActive] = useState<ActiveTooltip | null>(null);
  const [position, setPosition] = useState<TooltipPosition>(initialPosition);
  const tooltipRef = useRef<HTMLDivElement | null>(null);
  const activeRef = useRef<ActiveTooltip | null>(null);
  const showTimerRef = useRef<number | null>(null);

  const clearShowTimer = useCallback(() => {
    if (showTimerRef.current !== null) {
      window.clearTimeout(showTimerRef.current);
      showTimerRef.current = null;
    }
  }, []);

  const hide = useCallback(() => {
    clearShowTimer();
    activeRef.current = null;
    setActive(null);
    setPosition(initialPosition);
  }, [clearShowTimer]);

  const reposition = useCallback(() => {
    const current = activeRef.current;
    const tooltip = tooltipRef.current;
    if (!current || !tooltip) return;
    if (!current.target.isConnected) {
      hide();
      return;
    }

    const targetRect = current.target.getBoundingClientRect();
    const tooltipRect = tooltip.getBoundingClientRect();
    const viewportWidth = window.innerWidth;
    const viewportHeight = window.innerHeight;

    const roomAbove = targetRect.top - VIEWPORT_MARGIN;
    const roomBelow = viewportHeight - targetRect.bottom - VIEWPORT_MARGIN;
    let placement: Placement = roomAbove >= tooltipRect.height + TRIGGER_GAP ? "top" : "bottom";

    if (placement === "bottom" && roomBelow < tooltipRect.height + TRIGGER_GAP && roomAbove > roomBelow) {
      placement = "top";
    }

    let top = placement === "top"
      ? targetRect.top - tooltipRect.height - TRIGGER_GAP
      : targetRect.bottom + TRIGGER_GAP;
    let left = targetRect.left + targetRect.width / 2 - tooltipRect.width / 2;

    const maxLeft = Math.max(VIEWPORT_MARGIN, viewportWidth - tooltipRect.width - VIEWPORT_MARGIN);
    const maxTop = Math.max(VIEWPORT_MARGIN, viewportHeight - tooltipRect.height - VIEWPORT_MARGIN);
    left = Math.min(Math.max(left, VIEWPORT_MARGIN), maxLeft);
    top = Math.min(Math.max(top, VIEWPORT_MARGIN), maxTop);

    setPosition((currentPosition) => {
      if (
        currentPosition.ready
        && currentPosition.left === left
        && currentPosition.top === top
        && currentPosition.placement === placement
      ) {
        return currentPosition;
      }
      return { left, top, placement, ready: true };
    });
  }, [hide]);

  const scheduleShow = useCallback((target: HTMLElement, delay: number) => {
    const text = tooltipText(target);
    if (!text || target.dataset.tooltipDisabled === "true") return;

    clearShowTimer();
    if (activeRef.current?.target === target && activeRef.current.text === text) return;
    if (activeRef.current) {
      activeRef.current = null;
      setActive(null);
      setPosition(initialPosition);
    }

    showTimerRef.current = window.setTimeout(() => {
      const next = { target, text };
      activeRef.current = next;
      setPosition(initialPosition);
      setActive(next);
      showTimerRef.current = null;
    }, delay);
  }, [clearShowTimer]);

  useLayoutEffect(() => {
    if (!active) return;
    reposition();
  }, [active, reposition]);

  useEffect(() => {
    const handlePointerOver = (event: PointerEvent) => {
      const target = tooltipTarget(event.target);
      if (!target) return;
      if (event.relatedTarget instanceof Node && target.contains(event.relatedTarget)) return;
      scheduleShow(target, SHOW_DELAY_MS);
    };

    const handlePointerOut = (event: PointerEvent) => {
      const target = tooltipTarget(event.target);
      if (!target) return;
      if (event.relatedTarget instanceof Node && target.contains(event.relatedTarget)) return;
      if (activeRef.current?.target === target || showTimerRef.current !== null) hide();
    };

    const handleFocusIn = (event: FocusEvent) => {
      const target = tooltipTarget(event.target);
      if (target) scheduleShow(target, FOCUS_DELAY_MS);
    };

    const handleFocusOut = (event: FocusEvent) => {
      const target = tooltipTarget(event.target);
      if (!target) return;
      if (event.relatedTarget instanceof Node && target.contains(event.relatedTarget)) return;
      if (activeRef.current?.target === target || showTimerRef.current !== null) hide();
    };

    const handlePointerDown = () => hide();
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") hide();
    };

    document.addEventListener("pointerover", handlePointerOver, true);
    document.addEventListener("pointerout", handlePointerOut, true);
    document.addEventListener("focusin", handleFocusIn, true);
    document.addEventListener("focusout", handleFocusOut, true);
    document.addEventListener("pointerdown", handlePointerDown, true);
    document.addEventListener("keydown", handleKeyDown, true);
    document.addEventListener("scroll", reposition, true);
    window.addEventListener("resize", reposition);
    window.visualViewport?.addEventListener("resize", reposition);
    window.visualViewport?.addEventListener("scroll", reposition);

    return () => {
      clearShowTimer();
      document.removeEventListener("pointerover", handlePointerOver, true);
      document.removeEventListener("pointerout", handlePointerOut, true);
      document.removeEventListener("focusin", handleFocusIn, true);
      document.removeEventListener("focusout", handleFocusOut, true);
      document.removeEventListener("pointerdown", handlePointerDown, true);
      document.removeEventListener("keydown", handleKeyDown, true);
      document.removeEventListener("scroll", reposition, true);
      window.removeEventListener("resize", reposition);
      window.visualViewport?.removeEventListener("resize", reposition);
      window.visualViewport?.removeEventListener("scroll", reposition);
    };
  }, [clearShowTimer, hide, reposition, scheduleShow]);

  if (!active || typeof document === "undefined") return null;

  return createPortal(
    <div
      ref={tooltipRef}
      className={`global-tooltip global-tooltip--${position.placement}${position.ready ? " global-tooltip--visible" : ""}`}
      role="tooltip"
      style={{ left: position.left, top: position.top }}
    >
      <span>{active.text}</span>
      <i aria-hidden="true" />
    </div>,
    document.body,
  );
}

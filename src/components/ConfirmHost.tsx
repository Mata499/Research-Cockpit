import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AlertTriangle, X } from "lucide-react";
import { settleConfirm, subscribeConfirm, type ConfirmRequest } from "../lib/confirm";

export function ConfirmHost() {
  const [request, setRequest] = useState<ConfirmRequest | null>(null);
  const dialogRef = useRef<HTMLElement | null>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);

  useEffect(() => subscribeConfirm(setRequest), []);

  useEffect(() => {
    if (!request) return undefined;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const timer = window.setTimeout(() => cancelRef.current?.focus(), 0);
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        settleConfirm(false);
        return;
      }
      if (event.key === "Enter") {
        event.preventDefault();
        event.stopPropagation();
        settleConfirm(true);
        return;
      }
      if (event.key !== "Tab") return;
      const buttons = Array.from(dialogRef.current?.querySelectorAll<HTMLButtonElement>("button:not(:disabled)") ?? []);
      if (!buttons.length) {
        event.preventDefault();
        return;
      }
      const first = buttons[0];
      const last = buttons[buttons.length - 1];
      const active = document.activeElement;
      if (event.shiftKey && (active === first || !dialogRef.current?.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", handleKeyDown, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("keydown", handleKeyDown, true);
      previous?.focus();
    };
  }, [request]);

  if (!request) return null;

  return createPortal(
    <div
      className="confirm-layer"
      role="presentation"
      onMouseDown={(event) => {
        if (event.currentTarget === event.target) settleConfirm(false);
      }}
    >
      <section
        ref={dialogRef}
        className="confirm-dialog"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="global-confirm-title"
        aria-describedby="global-confirm-message"
      >
        <header>
          <div className={request.danger ? "confirm-dialog__icon confirm-dialog__icon--danger" : "confirm-dialog__icon"}>
            <AlertTriangle size={19} />
          </div>
          <h2 id="global-confirm-title">{request.title}</h2>
          <button className="icon-button" aria-label="关闭确认弹窗" onClick={() => settleConfirm(false)}><X size={18} /></button>
        </header>
        <p id="global-confirm-message" className="confirm-dialog__message">{request.message}</p>
        <footer>
          <button ref={cancelRef} className="button button--secondary" onClick={() => settleConfirm(false)}>{request.cancelLabel}</button>
          <button className={request.danger ? "button button--danger" : "button"} onClick={() => settleConfirm(true)}>{request.confirmLabel}</button>
        </footer>
      </section>
    </div>,
    document.body,
  );
}

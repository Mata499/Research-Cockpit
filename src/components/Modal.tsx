import { useId, type ReactNode } from "react";
import { X } from "lucide-react";
import { useDesktopDialogLayer } from "../hooks/useDesktopDialogLayer";

export function Modal({ open, title, onClose, children, footer, closeOnBackdrop = true }: { open: boolean; title: string; onClose: () => void; children: ReactNode; footer?: ReactNode; closeOnBackdrop?: boolean }) {
  const layerRef = useDesktopDialogLayer(open, onClose);
  const titleId = useId();
  if (!open) return null;
  return (
    <div
      ref={layerRef}
      className="overlay"
      data-desktop-dialog-layer="true"
      role="presentation"
      onMouseDown={(event) => closeOnBackdrop && event.currentTarget === event.target && onClose()}
    >
      <section className="modal" role="dialog" aria-modal="true" aria-labelledby={titleId}>
        <header>
          <h2 id={titleId}>{title}</h2>
          <button className="icon-button" data-tooltip="关闭" onClick={onClose} aria-label="关闭"><X size={18} /></button>
        </header>
        <div className="modal__body">{children}</div>
        {footer ? <footer>{footer}</footer> : null}
      </section>
    </div>
  );
}

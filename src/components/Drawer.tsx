import type { ReactNode } from "react";
import { X } from "lucide-react";
import { useDesktopDialogLayer } from "../hooks/useDesktopDialogLayer";

export function Drawer({ open, title, onClose, children, footer }: { open: boolean; title: string; onClose: () => void; children: ReactNode; footer?: ReactNode }) {
  const layerRef = useDesktopDialogLayer(open, onClose);
  if (!open) return null;
  return (
    <div
      ref={layerRef}
      className="drawer-layer"
      data-desktop-dialog-layer="true"
      role="presentation"
      onMouseDown={(event) => event.currentTarget === event.target && onClose()}
    >
      <aside className="drawer" role="dialog" aria-modal="true" aria-label={title}>
        <header>
          <h2>{title}</h2>
          <button className="icon-button" data-tooltip="关闭" onClick={onClose} aria-label="关闭"><X size={18} /></button>
        </header>
        <div className="drawer__body">{children}</div>
        {footer ? <footer>{footer}</footer> : null}
      </aside>
    </div>
  );
}

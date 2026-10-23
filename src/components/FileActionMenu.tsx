import type { ReactNode } from "react";
import { FloatingMenu } from "./FloatingMenu";

export interface FileActionMenuItem {
  id: string;
  label: string;
  icon: ReactNode;
  shortcut?: string;
  disabled?: boolean;
  danger?: boolean;
  dividerBefore?: boolean;
  onSelect: () => void | Promise<void>;
}

export function FileActionMenu({
  anchor,
  point = null,
  open,
  onClose,
  ariaLabel,
  items,
}: {
  anchor: HTMLElement | null;
  point?: { x: number; y: number } | null;
  open: boolean;
  onClose: () => void;
  ariaLabel: string;
  items: FileActionMenuItem[];
}) {
  return (
    <FloatingMenu
      anchor={anchor}
      point={point}
      open={open}
      onClose={onClose}
      className="file-more-menu file-action-menu"
      width={224}
      ariaLabel={ariaLabel}
    >
      {items.map((item) => (
        <button
          key={item.id}
          type="button"
          role="menuitem"
          className={`${item.danger ? "danger" : ""}${item.dividerBefore ? " file-action-menu__divider" : ""}`.trim()}
          disabled={item.disabled}
          onClick={() => {
            onClose();
            void item.onSelect();
          }}
        >
          {item.icon}
          <span>{item.label}</span>
          {item.shortcut ? <kbd>{item.shortcut}</kbd> : null}
        </button>
      ))}
    </FloatingMenu>
  );
}

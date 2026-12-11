import type { ReactNode } from "react";
import { ChevronRight, Folder, LoaderCircle, UploadCloud } from "lucide-react";
import { EmptyState } from "./EmptyState";
import { Modal } from "./Modal";
import { formatBytes } from "../lib/format";
import { formatBeijingDateTime } from "../lib/timezone";
import type { FileVersion } from "../types";

export interface BreadcrumbCrumb {
  id: string;
  name: string;
}

export function FileDropOverlay({
  active,
  className,
  title,
  subtitle,
  iconSize = 38,
}: {
  active: boolean;
  className: string;
  title: string;
  subtitle?: string;
  iconSize?: number;
}) {
  if (!active) return null;
  return (
    <div className={className} aria-hidden="true">
      <UploadCloud size={iconSize} />
      <strong>{title}</strong>
      {subtitle ? <small>{subtitle}</small> : null}
    </div>
  );
}

export function FileBreadcrumbs({
  rootLabel,
  crumbs,
  onSelectRoot,
  onSelectCrumb,
  className = "",
  ariaLabel,
  disabled = false,
  rootIcon,
}: {
  rootLabel: string;
  crumbs: BreadcrumbCrumb[];
  onSelectRoot: () => void;
  onSelectCrumb: (crumb: BreadcrumbCrumb, index: number) => void;
  className?: string;
  ariaLabel?: string;
  disabled?: boolean;
  rootIcon?: ReactNode;
}) {
  return (
    <div
      className={className ? `file-folder-breadcrumb ${className}` : "file-folder-breadcrumb"}
      aria-label={ariaLabel}
    >
      <button
        type="button"
        className={!crumbs.length ? "active" : ""}
        disabled={disabled}
        onClick={onSelectRoot}
      >
        {rootIcon ?? <Folder size={15} />}
        {rootLabel}
      </button>
      {crumbs.map((crumb, index) => (
        <span key={crumb.id}>
          <ChevronRight size={14} />
          <button
            type="button"
            className={index === crumbs.length - 1 ? "active" : ""}
            disabled={disabled}
            onClick={() => onSelectCrumb(crumb, index)}
          >
            {crumb.name}
          </button>
        </span>
      ))}
    </div>
  );
}

export function FileVersionHistoryModal({
  open,
  fileName,
  versions,
  busy,
  retentionNote = "仅保留最近 3 个版本。",
  onRestore,
  onClose,
}: {
  open: boolean;
  fileName: string | null;
  versions: FileVersion[];
  busy: boolean;
  retentionNote?: string;
  onRestore: (version: FileVersion) => void;
  onClose: () => void;
}) {
  return (
    <Modal
      open={open}
      title={fileName ? `${fileName} · 历史版本` : "历史版本"}
      onClose={() => {
        if (!busy) onClose();
      }}
    >
      <p className="version-retention-note">{retentionNote}</p>
      {busy && !versions.length ? (
        <div className="pane-loading">
          <LoaderCircle className="spin" size={20} />
          正在读取历史版本…
        </div>
      ) : null}
      {!busy && !versions.length ? <EmptyState title="暂无历史版本" /> : null}
      {versions.length ? (
        <div className="version-list">
          {versions.map((version) => (
            <article key={version.id}>
              <div>
                <strong>版本 {version.versionNo}</strong>
                <span>
                  {formatBeijingDateTime(version.createdAt)} · {formatBytes(version.sizeBytes)}
                </span>
                <code>{version.hash.slice(0, 18)}…</code>
              </div>
              <button
                type="button"
                className="button button--secondary"
                disabled={busy}
                onClick={() => onRestore(version)}
              >
                恢复此版本
              </button>
            </article>
          ))}
        </div>
      ) : null}
    </Modal>
  );
}

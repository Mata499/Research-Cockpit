import { useEffect, useState } from "react";
import { RotateCcw, Trash2 } from "lucide-react";
import { EmptyState } from "../components/EmptyState";
import { ErrorNotice } from "../components/ErrorNotice";
import { PageHeader } from "../components/PageHeader";
import { command } from "../lib/backend";
import { confirmPermanentDelete } from "../lib/confirm";
import { formatBeijingDateTime } from "../lib/timezone";
import type { TrashItem } from "../types";

export function TrashPage() {
  const [items, setItems] = useState<TrashItem[]>([]);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const load = async () => {
    try {
      setItems(await command<TrashItem[]>("trash_list"));
      setError("");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };
  useEffect(() => { void load(); }, []);
  const restore = async () => {
    if (busy || selected.size === 0) return;
    setBusy(true);
    try {
      await command("trash_restore_many", { ids: Array.from(selected) });
      setSelected(new Set());
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };
  const purge = async () => {
    if (busy || selected.size === 0) return;
    if (!(await confirmPermanentDelete(`将永久删除 ${selected.size} 项内容，且无法恢复。是否继续？`))) return;
    setBusy(true);
    try {
      await command("trash_purge_many", { ids: Array.from(selected) });
      setSelected(new Set());
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="page workspace-page trash-page">
      <PageHeader title="回收站" actions={<><button className="button button--secondary" disabled={busy || selected.size === 0} onClick={() => void restore()}><RotateCcw size={16} />批量恢复</button><button className="button button--danger" disabled={busy || selected.size === 0} onClick={() => void purge()}><Trash2 size={16} />永久删除</button></>} />
      {error ? <ErrorNotice message={error} onRetry={() => void load()} /> : null}
      <div className="workspace-scroll trash-scroll">
      {!error && items.length === 0 ? <EmptyState title="回收站为空" /> : <div className="table-wrap"><table><thead><tr><th><input type="checkbox" disabled={busy || items.length === 0} checked={items.length > 0 && selected.size === items.length} onChange={(event) => setSelected(event.target.checked ? new Set(items.map((item) => item.id)) : new Set())} /></th><th>名称</th><th>类型</th><th>原位置</th><th>删除时间</th><th>剩余时间</th></tr></thead><tbody>{items.map((item) => <tr key={item.id}><td><input type="checkbox" disabled={busy} checked={selected.has(item.id)} onChange={(event) => setSelected((current) => { const next = new Set(current); event.target.checked ? next.add(item.id) : next.delete(item.id); return next; })} /></td><td><strong>{item.title}</strong></td><td>{trashTypeLabel(item.entityType)}</td><td>{item.originalLocation}</td><td>{formatBeijingDateTime(item.deletedAt)}</td><td><span className={item.daysRemaining <= 3 ? "danger-text" : ""}>{item.daysRemaining} 天后自动删除</span></td></tr>)}</tbody></table></div>}
      </div>
    </div>
  );
}

function trashTypeLabel(value: string) {
  return ({ project: "科研项目", competition_project: "竞赛项目", competition_folder: "竞赛代码文件夹", competition_file: "竞赛文件", project_folder: "项目文件夹", personal_folder: "个人文件夹", personal_file: "个人文件", managed_file: "项目文件", literature: "PDF 文献", quick_capture: "快速记录" } as Record<string, string>)[value] ?? value;
}

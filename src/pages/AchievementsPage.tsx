import { useCallback, useEffect, useState } from "react";
import { Award, ExternalLink, Pencil, Trash2 } from "lucide-react";
import { Link, useSearchParams } from "react-router";
import { EmptyState } from "../components/EmptyState";
import { ErrorNotice } from "../components/ErrorNotice";
import { Modal } from "../components/Modal";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { TextEditor, TextView } from "../components/TextEditor";
import { command } from "../lib/backend";
import { confirmDelete } from "../lib/confirm";
import { formatBeijingDate } from "../lib/timezone";
import type { Achievement } from "../types";

interface AchievementForm {
  id: string;
  title: string;
  summary: string;
  details: string;
  completedAt: string;
}

const emptyForm: AchievementForm = {
  id: "",
  title: "",
  summary: "",
  details: "",
  completedAt: "",
};

export function AchievementsPage() {
  const [searchParams] = useSearchParams();
  const [items, setItems] = useState<Achievement[]>([]);
  const [expanded, setExpanded] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [editOpen, setEditOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [form, setForm] = useState<AchievementForm>(emptyForm);

  const load = useCallback(async () => {
    setLoading(true);
    setError("");
    try {
      const result = await command<Achievement[]>("achievements_list");
      setItems(result);
      const projectId = searchParams.get("project");
      if (projectId) {
        setExpanded(result.find((item) => item.projectId === projectId)?.id ?? null);
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setLoading(false);
    }
  }, [searchParams]);

  useEffect(() => {
    void load();
  }, [load]);

  const beginEdit = (item: Achievement) => {
    setForm({
      id: item.id,
      title: item.title,
      summary: item.summary,
      details: item.details,
      completedAt: item.completedAt.slice(0, 10),
    });
    setEditOpen(true);
  };

  const save = async () => {
    if (!form.id || !form.title.trim() || saving) return;
    setSaving(true);
    setError("");
    try {
      await command("achievement_update", {
        input: {
          id: form.id,
          title: form.title.trim(),
          summary: form.summary,
          details: form.details,
          completedAt: form.completedAt,
        },
      });
      setEditOpen(false);
      setForm(emptyForm);
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const remove = async (item: Achievement) => {
    if (!(await confirmDelete(`确定从成果墙删除“${item.title}”吗？原项目不会被删除。`))) return;
    setError("");
    try {
      await command("achievement_delete", { id: item.id });
      if (expanded === item.id) setExpanded(null);
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  return (
    <div className="page workspace-page achievements-page">
      <PageHeader
        title="成果墙"
      />
      {error ? <ErrorNotice message={error} onRetry={() => void load()} /> : null}
      <div className="workspace-scroll achievements-scroll">
      {loading ? (
        <Skeleton lines={10} />
      ) : items.length === 0 ? (
        <EmptyState title="暂无成果" />
      ) : (
        <div className="achievement-timeline">
          {items.map((item) => (
            <article
              key={item.id}
              className={expanded === item.id ? "expanded" : ""}
              onClick={() => setExpanded((current) => current === item.id ? null : item.id)}
            >
              <time>{formatBeijingDate(item.completedAt)}</time>
              <span className="achievement-node"><Award size={16} /></span>
              <div>
                <div className="achievement-heading">
                  <div>
                    <h2>{item.title}</h2>
                    {item.projectName ? <small>来源项目：{item.projectName}</small> : null}
                  </div>
                  <div className="achievement-actions" onClick={(event) => event.stopPropagation()}>
                    {item.projectId ? (
                      <Link
                        to={`/projects/${item.projectId}`}
                        className="icon-button"
                        data-tooltip="打开原项目"
                        aria-label="打开原项目"
                      >
                        <ExternalLink size={16} />
                      </Link>
                    ) : null}
                    <button
                      type="button"
                      className="icon-button"
                      data-tooltip="编辑成果"
                      aria-label="编辑成果"
                      onClick={() => beginEdit(item)}
                    >
                      <Pencil size={16} />
                    </button>
                    <button
                      type="button"
                      className="icon-button icon-button--danger"
                      data-tooltip="删除成果"
                      aria-label="删除成果"
                      onClick={() => void remove(item)}
                    >
                      <Trash2 size={16} />
                    </button>
                  </div>
                </div>
                <p>{item.summary || "暂无摘要"}</p>
                {expanded === item.id ? (
                  <section>
                    <h3>成果详情</h3>
                    {item.details.trim() ? <TextView source={item.details} /> : <p>暂无详情</p>}
                  </section>
                ) : null}
              </div>
            </article>
          ))}
        </div>
      )}
      </div>

      <Modal
        open={editOpen}
        title="编辑成果"
        onClose={() => {
          if (!saving) setEditOpen(false);
        }}
        footer={(
          <>
            <button
              type="button"
              className="button button--secondary"
              disabled={saving}
              onClick={() => setEditOpen(false)}
            >
              返回
            </button>
            <button
              type="button"
              className="button"
              disabled={saving || !form.title.trim() || !form.completedAt}
              onClick={() => void save()}
            >
              {saving ? "保存中…" : "保存成果"}
            </button>
          </>
        )}
      >
        <div className="form-grid">
          <label className="field field--full">
            <span>成果标题</span>
            <input
              value={form.title}
              onChange={(event) => setForm({ ...form, title: event.target.value })}
              autoFocus
            />
          </label>
          <label className="field">
            <span>完成日期</span>
            <input
              type="date"
              value={form.completedAt}
              onChange={(event) => setForm({ ...form, completedAt: event.target.value })}
            />
          </label>
          <div className="field field--full">
            <span>成果摘要</span>
            <TextEditor
              value={form.summary}
              onChange={(summary) => setForm({ ...form, summary })}
              placeholder="概括项目解决的问题和主要成果…"
              rows={5}
            />
          </div>
          <div className="field field--full">
            <span>成果详情</span>
            <TextEditor
              value={form.details}
              onChange={(details) => setForm({ ...form, details })}
              placeholder="记录论文、专利、软件、数据集、关键指标或后续计划…"
              rows={9}
            />
          </div>
        </div>
      </Modal>
    </div>
  );
}

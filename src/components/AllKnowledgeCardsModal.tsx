import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Edit3, LoaderCircle, Plus, Trash2 } from "lucide-react";
import { EmptyState } from "./EmptyState";
import { ErrorNotice } from "./ErrorNotice";
import { Modal } from "./Modal";
import { TextEditor, plainTextExcerpt } from "./TextEditor";
import { command } from "../lib/backend";
import { confirmDelete } from "../lib/confirm";
import { formatBeijingDate } from "../lib/timezone";
import type { CursorPage, KnowledgeCard, ProjectChoice } from "../types";

const ALL_KNOWLEDGE_CARDS_PAGE_SIZE = 120;

function splitTags(value: string): string[] {
  return Array.from(new Set(value.split(/[,，;；、\n]+/).map((item) => item.trim()).filter(Boolean)));
}

export function AllKnowledgeCardsModal({
  open,
  focusCardId,
  onClose,
}: {
  open: boolean;
  focusCardId?: string | null;
  onClose: () => void;
}) {
  const [data, setData] = useState<CursorPage<KnowledgeCard> | null>(null);
  const [focusedCard, setFocusedCard] = useState<KnowledgeCard | null>(null);
  const [projects, setProjects] = useState<ProjectChoice[]>([]);
  const [editing, setEditing] = useState<KnowledgeCard | "new" | null>(null);
  const [saving, setSaving] = useState(false);
  const [loadingCards, setLoadingCards] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState("");
  const [form, setForm] = useState({ title: "", summary: "", content: "", tags: "", projectIds: [] as string[] });
  const requestRef = useRef(0);

  const loadInitial = useCallback(async () => {
    const request = ++requestRef.current;
    setLoadingCards(true);
    setFocusedCard(null);
    setError("");
    try {
      const [cards, projectItems, focusResult] = await Promise.all([
        command<CursorPage<KnowledgeCard>>("knowledge_cards_list", {
          args: { offset: 0, limit: ALL_KNOWLEDGE_CARDS_PAGE_SIZE, query: null, tag: null, projectId: null, sourceLiteratureId: null },
        }),
        command<ProjectChoice[]>("project_choices"),
        focusCardId
          ? command<CursorPage<KnowledgeCard>>("knowledge_cards_list", {
              args: { offset: 0, limit: 1, query: null, tag: null, projectId: null, sourceLiteratureId: null, cardId: focusCardId },
            })
          : Promise.resolve(null),
      ]);
      if (request !== requestRef.current) return;
      setData(cards);
      setFocusedCard(focusResult?.items[0] ?? null);
      setProjects(projectItems);
    } catch (cause) {
      if (request === requestRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (request === requestRef.current) setLoadingCards(false);
    }
  }, [focusCardId]);

  const loadMoreCards = useCallback(async () => {
    if (!data || data.items.length >= data.total || loadingMore) return;
    const request = ++requestRef.current;
    setLoadingMore(true);
    setError("");
    try {
      const next = await command<CursorPage<KnowledgeCard>>("knowledge_cards_list", {
        args: {
          offset: data.items.length,
          limit: ALL_KNOWLEDGE_CARDS_PAGE_SIZE,
          query: null,
          tag: null,
          projectId: null,
          sourceLiteratureId: null,
        },
      });
      if (request !== requestRef.current) return;
      setData((current) => {
        if (!current) return next;
        const known = new Set(current.items.map((card) => card.id));
        return {
          ...current,
          items: [...current.items, ...next.items.filter((card) => !known.has(card.id))],
          total: next.total,
        };
      });
    } catch (cause) {
      if (request === requestRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (request === requestRef.current) setLoadingMore(false);
    }
  }, [data, loadingMore]);

  useEffect(() => {
    if (!open) {
      requestRef.current += 1;
      return;
    }
    void loadInitial();
    return () => { requestRef.current += 1; };
  }, [loadInitial, open]);

  const visibleCards = useMemo(() => {
    const items = data?.items ?? [];
    if (!focusedCard || items.some((card) => card.id === focusedCard.id)) return items;
    return [focusedCard, ...items];
  }, [data?.items, focusedCard]);

  useEffect(() => {
    if (!open || !focusCardId || !visibleCards.some((card) => card.id === focusCardId)) return;
    const frame = window.requestAnimationFrame(() => {
      globalThis.document
        .querySelector<HTMLElement>(`[data-knowledge-card-id="${CSS.escape(focusCardId)}"]`)
        ?.scrollIntoView({ block: "center", behavior: "smooth" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [focusCardId, open, visibleCards]);

  const beginCreate = () => {
    setEditing("new");
    setForm({ title: "", summary: "", content: "", tags: "", projectIds: [] });
  };

  const beginEdit = (card: KnowledgeCard) => {
    setEditing(card);
    setForm({
      title: card.title,
      summary: card.summary,
      content: card.content,
      tags: card.tags.join("，"),
      projectIds: card.projectIds,
    });
  };

  const save = async () => {
    if (!editing || !form.title.trim()) return;
    setSaving(true);
    setError("");
    try {
      if (editing === "new") {
        await command("knowledge_card_create", {
          input: {
            title: form.title.trim(),
            summary: form.summary,
            content: form.content,
            tags: splitTags(form.tags),
            sourceLiteratureId: null,
            projectIds: form.projectIds,
          },
        });
      } else {
        await command("knowledge_card_update", {
          input: {
            id: editing.id,
            title: form.title.trim(),
            summary: form.summary,
            content: form.content,
            tags: splitTags(form.tags),
            projectIds: form.projectIds,
          },
        });
      }
      setEditing(null);
      await loadInitial();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const remove = async (card: KnowledgeCard) => {
    if (!(await confirmDelete(`确定删除知识卡片“${card.title}”吗？`))) return;
    setSaving(true);
    try {
      await command("knowledge_card_delete", { id: card.id });
      await loadInitial();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const close = () => {
    if (saving) return;
    requestRef.current += 1;
    setEditing(null);
    onClose();
  };

  return (
    <Modal
      open={open}
      title={editing === "new" ? "新建独立知识卡片" : editing ? "编辑知识卡片" : "全部知识卡片"}
      onClose={close}
      footer={editing ? <div className="modal-actions"><button className="button button--secondary" disabled={saving} onClick={() => setEditing(null)}>返回列表</button><button className="button" disabled={saving || !form.title.trim()} onClick={() => void save()}>{saving ? "保存中…" : "保存卡片"}</button></div> : <div className="modal-actions"><button className="button button--secondary" onClick={close}>关闭</button><button className="button" onClick={beginCreate}><Plus size={15} />新建独立卡片</button></div>}
    >
      {error ? <ErrorNotice message={error} /> : null}
      {editing ? (
        <div className="form-grid">
          <label className="field field--full"><span>卡片标题</span><input value={form.title} onChange={(event) => setForm({ ...form, title: event.target.value })} /></label>
          <div className="field field--full"><span>核心摘要</span><TextEditor value={form.summary} onChange={(summary) => setForm({ ...form, summary })} rows={5} /></div>
          <div className="field field--full"><span>卡片正文</span><TextEditor value={form.content} onChange={(content) => setForm({ ...form, content })} rows={10} /></div>
          <label className="field field--full"><span>标签（逗号分隔）</span><input value={form.tags} onChange={(event) => setForm({ ...form, tags: event.target.value })} /></label>
          <ProjectChecklist projects={projects} selectedIds={form.projectIds} onChange={(projectIds) => setForm({ ...form, projectIds })} />
        </div>
      ) : loadingCards && !data ? (
        <p className="muted-block">正在读取知识卡片…</p>
      ) : visibleCards.length === 0 ? (
        <EmptyState title="暂无知识卡片" />
      ) : (
        <>
          <div className="all-knowledge-card-grid">
            {visibleCards.map((card) => (
              <article key={card.id} data-knowledge-card-id={card.id} className={card.id === focusCardId ? "search-context-focus" : undefined}>
                <header><strong>{card.title}</strong><span className="card-inline-actions"><small>{formatBeijingDate(card.updatedAt)}</small><button type="button" className="icon-button" data-tooltip="编辑卡片" aria-label="编辑卡片" onClick={() => beginEdit(card)}><Edit3 size={14} /></button><button type="button" className="icon-button danger" data-tooltip="删除卡片" aria-label="删除卡片" onClick={() => void remove(card)}><Trash2 size={14} /></button></span></header>
                <p>{plainTextExcerpt(card.summary) || "暂无核心摘要"}</p>
                {card.sourceTitle ? <small>来源：{card.sourceTitle}</small> : <small>独立卡片</small>}
                {card.projectIds.length ? <small>关联 {card.projectIds.length} 个项目</small> : null}
                {card.tags.length ? <div className="tag-row">{card.tags.map((tag) => <i key={tag}>{tag}</i>)}</div> : null}
              </article>
            ))}
          </div>
          {data && data.items.length < data.total ? (
            <div className="paged-list-footer">
              <span>已加载 {data.items.length} / {data.total}</span>
              <button className="button button--secondary button--small" disabled={loadingMore} onClick={() => void loadMoreCards()}>{loadingMore ? <LoaderCircle className="spin" size={14} /> : null}{loadingMore ? "加载中…" : "加载更多"}</button>
            </div>
          ) : null}
        </>
      )}
    </Modal>
  );
}

function ProjectChecklist({
  projects,
  selectedIds,
  onChange,
}: {
  projects: ProjectChoice[];
  selectedIds: string[];
  onChange: (ids: string[]) => void;
}) {
  return (
    <fieldset className="project-checklist field--full">
      <legend>关联科研项目</legend>
      {projects.length === 0 ? <p className="muted">暂无可关联的科研项目。</p> : projects.map((project) => (
        <label key={project.id}>
          <input
            type="checkbox"
            checked={selectedIds.includes(project.id)}
            onChange={(event) => onChange(event.target.checked ? [...selectedIds, project.id] : selectedIds.filter((id) => id !== project.id))}
          />
          <span><strong>{project.name}</strong><small>{project.status}</small></span>
        </label>
      ))}
    </fieldset>
  );
}

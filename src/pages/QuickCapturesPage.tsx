import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  BookOpenCheck,
  CheckCircle2,
  Clipboard,
  ClipboardList,
  Edit3,
  FlaskConical,
  Inbox,
  ListTodo,
  MoreHorizontal,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Trash2,
} from "lucide-react";
import { useSearchParams } from "react-router";
import { EmptyState } from "../components/EmptyState";
import { ErrorNotice } from "../components/ErrorNotice";
import { FileActionMenu, type FileActionMenuItem } from "../components/FileActionMenu";
import { InlineAutosaveField } from "../components/InlineAutosaveField";
import { TextEditor, plainTextExcerpt } from "../components/TextEditor";
import { Modal } from "../components/Modal";
import { PageHeader } from "../components/PageHeader";
import { quickCaptureCategories } from "../components/QuickCaptureDrawer";
import { TransientNotice } from "../components/TransientNotice";
import { command } from "../lib/backend";
import { confirmDelete, requestConfirm } from "../lib/confirm";
import { formatBeijingDateTime } from "../lib/timezone";
import { useUiStore } from "../store/ui";
import type { CursorPage, Importance, ProjectDetail, ProjectSummary, QuickCaptureItem } from "../types";

const categories = [
  ["all", "全部分类"],
  ...quickCaptureCategories,
] as const;

type StatusFilter = "pending" | "processed" | "all";

interface CaptureDraft {
  content: string;
  category: string;
}

type ConversionTarget = "task" | "experiment" | "knowledge_card";

interface ConversionDraft {
  projectId: string;
  stageId: string;
  importance: Importance;
  weight: number;
  title: string;
}

const initialConversionDraft: ConversionDraft = {
  projectId: "",
  stageId: "",
  importance: "normal",
  weight: 1,
  title: "",
};

export function QuickCapturesPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const setQuickCaptureOpen = useUiStore((state) => state.setQuickCaptureOpen);
  const [items, setItems] = useState<QuickCaptureItem[]>([]);
  const [total, setTotal] = useState(0);
  const [selectedId, setSelectedId] = useState(searchParams.get("capture") ?? "");
  const [query, setQuery] = useState("");
  const [category, setCategory] = useState("all");
  const [status, setStatus] = useState<StatusFilter>(searchParams.get("capture") ? "all" : "pending");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [editOpen, setEditOpen] = useState(false);
  const [draft, setDraft] = useState<CaptureDraft>({ content: "", category: "inspiration" });
  const [saving, setSaving] = useState(false);
  const [detailMenuAnchor, setDetailMenuAnchor] = useState<HTMLElement | null>(null);
  const [conversionTarget, setConversionTarget] = useState<ConversionTarget | null>(null);
  const [conversionDraft, setConversionDraft] = useState<ConversionDraft>(initialConversionDraft);
  const [conversionProjects, setConversionProjects] = useState<ProjectSummary[]>([]);
  const [conversionProject, setConversionProject] = useState<ProjectDetail | null>(null);
  const [conversionLoading, setConversionLoading] = useState(false);
  const [conversionSaving, setConversionSaving] = useState(false);
  // Read search params via ref so selectCapture() does not rebuild load()
  // and trigger a full list reload on every click.
  const searchParamsRef = useRef(searchParams);
  const loadRequestRef = useRef(0);
  const conversionRequestRef = useRef(0);
  useEffect(() => {
    searchParamsRef.current = searchParams;
  }, [searchParams]);

  const load = useCallback(async () => {
    const requestId = ++loadRequestRef.current;
    setLoading(true);
    setError("");
    try {
      const page = await command<CursorPage<QuickCaptureItem>>("quick_captures_list", {
        args: {
          query: query.trim() || null,
          category: category === "all" ? null : category,
          processed: status === "all" ? null : status === "processed",
          offset: 0,
          limit: 500,
        },
      });
      if (requestId !== loadRequestRef.current) return;
      setItems(page.items);
      setTotal(page.total);
      setSelectedId((current) => {
        if (current && page.items.some((item) => item.id === current)) return current;
        const requested = searchParamsRef.current.get("capture");
        if (requested && page.items.some((item) => item.id === requested)) return requested;
        return page.items[0]?.id ?? "";
      });
    } catch (cause) {
      if (requestId === loadRequestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (requestId === loadRequestRef.current) setLoading(false);
    }
  }, [category, query, status]);

  useEffect(() => {
    const timer = window.setTimeout(() => void load(), 160);
    return () => window.clearTimeout(timer);
  }, [load]);

  useEffect(() => {
    const handleChanged = () => void load();
    window.addEventListener("quick-capture-changed", handleChanged);
    return () => window.removeEventListener("quick-capture-changed", handleChanged);
  }, [load]);

  const selected = useMemo(
    () => items.find((item) => item.id === selectedId) ?? null,
    [items, selectedId],
  );

  const selectCapture = (id: string) => {
    setSelectedId(id);
    const next = new URLSearchParams(searchParams);
    next.set("capture", id);
    setSearchParams(next, { replace: true });
  };

  const openEdit = () => {
    if (!selected) return;
    setDraft({ content: selected.content, category: selected.category });
    setEditOpen(true);
  };

  const saveQuickCapture = async (content: string, category: string, closeModal = false) => {
    if (!selected || !content.trim()) return;
    setSaving(true);
    setError("");
    try {
      await command("quick_capture_update", {
        input: { id: selected.id, content: content.trim(), category },
      });
      if (closeModal) setEditOpen(false);
      setNotice("快速记录已保存");
      await load();
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      setError(message);
      throw new Error(message);
    } finally {
      setSaving(false);
    }
  };

  const saveEdit = async () => {
    try {
      await saveQuickCapture(draft.content, draft.category, true);
    } catch {
      // Error state is already recorded inside saveQuickCapture.
    }
  };

  const setProcessed = async (processed: boolean) => {
    if (!selected) return;
    setError("");
    try {
      await command("quick_capture_set_processed", { id: selected.id, processed });
      setNotice(processed ? "已标记为已处理" : "已恢复为未处理");
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const convertToTodo = async () => {
    if (!selected) return;
    const confirmed = await requestConfirm({
      title: "转换为 Todo",
      message: "将这条快速记录转换为 Todo，并把原记录标记为已处理？原始内容会继续保留。",
      confirmLabel: "确认转换",
    });
    if (!confirmed) return;
    setError("");
    try {
      await command<string>("quick_capture_convert_to_todo", { id: selected.id });
      setNotice("已转换为 Todo，原快速记录已标记为已处理");
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const loadConversionProject = async (projectId: string) => {
    const requestId = ++conversionRequestRef.current;
    setConversionDraft((current) => ({ ...current, projectId, stageId: "" }));
    setConversionProject(null);
    if (!projectId) {
      setConversionLoading(false);
      return;
    }
    setConversionLoading(true);
    try {
      const detail = await command<ProjectDetail>("project_get", { id: projectId });
      if (requestId !== conversionRequestRef.current) return;
      setConversionProject(detail);
      setConversionDraft((current) => ({
        ...current,
        projectId,
        stageId: current.stageId && detail.stages.some((stage) => stage.id === current.stageId)
          ? current.stageId
          : detail.stages[0]?.id ?? "",
      }));
    } catch (cause) {
      if (requestId === conversionRequestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (requestId === conversionRequestRef.current) setConversionLoading(false);
    }
  };

  const openConversion = async (target: ConversionTarget) => {
    if (!selected) return;
    const requestId = ++conversionRequestRef.current;
    setConversionTarget(target);
    setConversionDraft({ ...initialConversionDraft, title: captureTitle(selected.content) });
    setConversionProject(null);
    setConversionLoading(true);
    setError("");
    try {
      const page = await command<CursorPage<ProjectSummary>>("projects_list", {
        args: {
          offset: 0,
          limit: 500,
          query: null,
          status: null,
          blockedOnly: false,
          stage: null,
          priority: null,
          endBefore: null,
        },
      });
      if (requestId !== conversionRequestRef.current) return;
      setConversionProjects(page.items);
      if (target !== "knowledge_card" && page.items[0]) {
        const detail = await command<ProjectDetail>("project_get", { id: page.items[0].id });
        if (requestId !== conversionRequestRef.current) return;
        setConversionProject(detail);
        setConversionDraft((current) => ({
          ...current,
          projectId: detail.id,
          stageId: detail.stages[0]?.id ?? "",
        }));
      }
    } catch (cause) {
      if (requestId === conversionRequestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (requestId === conversionRequestRef.current) setConversionLoading(false);
    }
  };

  const closeConversion = () => {
    if (conversionSaving) return;
    conversionRequestRef.current += 1;
    setConversionTarget(null);
    setConversionProject(null);
    setConversionDraft(initialConversionDraft);
  };

  const saveConversion = async () => {
    if (!selected || !conversionTarget) return;
    if (conversionTarget === "task" && (!conversionDraft.projectId || !conversionDraft.stageId)) {
      setError("转换为项目任务时必须选择项目和所属阶段。");
      return;
    }
    if (conversionTarget === "experiment" && !conversionDraft.projectId) {
      setError("转换为实验记录时必须选择目标项目。");
      return;
    }
    setConversionSaving(true);
    setError("");
    try {
      if (conversionTarget === "task") {
        await command<string>("quick_capture_convert_to_task", {
          input: {
            id: selected.id,
            projectId: conversionDraft.projectId,
            stageId: conversionDraft.stageId,
            importance: conversionDraft.importance,
            weight: conversionDraft.weight,
          },
        });
      } else if (conversionTarget === "experiment") {
        await command<string>("quick_capture_convert_to_experiment", {
          input: {
            id: selected.id,
            projectId: conversionDraft.projectId,
            title: conversionDraft.title.trim() || null,
          },
        });
      } else {
        await command<string>("quick_capture_convert_to_knowledge_card", {
          input: {
            id: selected.id,
            title: conversionDraft.title.trim() || null,
            projectId: conversionDraft.projectId || null,
          },
        });
      }
      const label = conversionTarget === "task" ? "项目任务" : conversionTarget === "experiment" ? "实验记录" : "知识卡片";
      setConversionTarget(null);
      setConversionProject(null);
      setConversionDraft(initialConversionDraft);
      setNotice(`已转换为${label}，原快速记录已标记为已处理`);
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setConversionSaving(false);
    }
  };

  const deleteCapture = async () => {
    if (!selected) return;
    if (!(await confirmDelete("确定将这条快速记录移入回收站吗？记录会保留 10 天，可在回收站恢复。"))) return;
    setError("");
    try {
      await command("quick_capture_delete", { id: selected.id });
      setNotice("快速记录已移入回收站");
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const copyContent = async () => {
    if (!selected) return;
    try {
      await navigator.clipboard.writeText(selected.content);
      setNotice("内容已复制");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "复制失败，请手动选中复制");
    }
  };

  const closeEdit = async () => {
    const changed = selected && (draft.content !== selected.content || draft.category !== selected.category);
    if (changed) {
      const confirmed = await requestConfirm({
        title: "放弃修改？",
        message: "尚未保存修改，确定关闭？",
        confirmLabel: "放弃并关闭",
        cancelLabel: "继续编辑",
        danger: true,
      });
      if (!confirmed) return;
    }
    setEditOpen(false);
  };

  const detailMenuItems: FileActionMenuItem[] = [];
  if (selected && !selected.processed) {
    detailMenuItems.push(
      { id: "todo", label: "转为 Todo", icon: <ListTodo size={15} />, onSelect: () => void convertToTodo() },
      { id: "task", label: "转为项目任务", icon: <ClipboardList size={15} />, onSelect: () => void openConversion("task") },
      { id: "experiment", label: "转为实验记录", icon: <FlaskConical size={15} />, onSelect: () => void openConversion("experiment") },
      { id: "knowledge", label: "转为知识卡片", icon: <BookOpenCheck size={15} />, onSelect: () => void openConversion("knowledge_card") },
    );
  }
  if (selected) {
    detailMenuItems.push({
      id: "delete",
      label: "删除到回收站",
      icon: <Trash2 size={15} />,
      danger: true,
      dividerBefore: detailMenuItems.length > 0,
      onSelect: () => void deleteCapture(),
    });
  }

  return (
    <div className="page quick-captures-page workspace-page">
      <PageHeader
        title="快速记录"
        actions={(
          <>
            <button className="icon-button" data-tooltip="刷新" aria-label="刷新" onClick={() => void load()} disabled={loading}>
              <RefreshCw size={17} className={loading ? "spin" : ""} />
            </button>
            <button className="button" onClick={() => setQuickCaptureOpen(true)}>
              <Plus size={16} />新建记录
            </button>
          </>
        )}
      />

      {error ? <ErrorNotice message={error} onRetry={() => void load()} /> : null}
      <TransientNotice message={notice} tone="success" onClose={() => setNotice("")} />

      <section className="quick-capture-toolbar" aria-label="快速记录筛选">
        <label className="quick-capture-search">
          <Search size={16} />
          <input value={query} onChange={(event) => setQuery(event.target.value)} placeholder="搜索快速记录…" />
        </label>
        <select value={category} onChange={(event) => setCategory(event.target.value)} aria-label="分类筛选">
          {categories.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
        </select>
        <div className="quick-capture-status-tabs" role="tablist" aria-label="处理状态">
          <button className={status === "pending" ? "active" : ""} onClick={() => setStatus("pending")}>未处理</button>
          <button className={status === "processed" ? "active" : ""} onClick={() => setStatus("processed")}>已处理</button>
          <button className={status === "all" ? "active" : ""} onClick={() => setStatus("all")}>全部</button>
        </div>
        <span className="quick-capture-total">共 {total} 条</span>
      </section>

      <section className="quick-capture-workspace">
        <aside className="quick-capture-list" aria-label="快速记录列表">
          {loading && items.length === 0 ? <p className="muted quick-capture-loading">正在加载…</p> : null}
          {!loading && items.length === 0 ? (
            <EmptyState
              title="暂无快速记录"
              action={<button className="button" onClick={() => setQuickCaptureOpen(true)}><Plus size={16} />新建记录</button>}
            />
          ) : items.map((item) => (
            <button
              key={item.id}
              className={`quick-capture-list-item ${item.id === selectedId ? "active" : ""}`}
              onClick={() => selectCapture(item.id)}
            >
              <span className="quick-capture-list-item__top">
                <em>{categoryLabel(item.category)}</em>
                <time>{formatBeijingDateTime(item.updatedAt)}</time>
              </span>
              <strong>{captureTitle(item.content)}</strong>
              <p>{plainTextExcerpt(item.content, 130)}</p>
              <span className={item.processed ? "capture-state capture-state--processed" : "capture-state"}>
                {item.processed ? <CheckCircle2 size={13} /> : <Inbox size={13} />}
                {item.processed ? "已处理" : "未处理"}
              </span>
            </button>
          ))}
        </aside>

        <article className="quick-capture-detail">
          {!selected ? (
            <EmptyState title="选择一条快速记录" />
          ) : (
            <>
              <header className="quick-capture-detail__header">
                <div>
                  <div className="quick-capture-detail__meta">
                    <span>{categoryLabel(selected.category)}</span>
                    <span>{selected.processed ? "已处理" : "未处理"}</span>
                  </div>
                  <h2>{captureTitle(selected.content)}</h2>
                  <p>创建于 {formatBeijingDateTime(selected.createdAt)} · 更新于 {formatBeijingDateTime(selected.updatedAt)}</p>
                </div>
                <div className="quick-capture-detail__actions">
                  <button className="icon-button" data-tooltip="复制内容" aria-label="复制内容" onClick={() => void copyContent()}><Clipboard size={17} /></button>
                  <button className="icon-button" data-tooltip="编辑记录" aria-label="编辑记录" onClick={openEdit}><Edit3 size={17} /></button>
                  <button
                    className="icon-button"
                    data-tooltip={selected.processed ? "恢复为未处理" : "标记为已处理"}
                    aria-label={selected.processed ? "恢复为未处理" : "标记为已处理"}
                    onClick={() => void setProcessed(!selected.processed)}
                  >
                    {selected.processed ? <RotateCcw size={17} /> : <CheckCircle2 size={17} />}
                  </button>
                  <button
                    className="icon-button"
                    data-tooltip="更多操作"
                    aria-label="更多快速记录操作"
                    onClick={(event) => setDetailMenuAnchor(event.currentTarget)}
                  >
                    <MoreHorizontal size={17} />
                  </button>
                </div>
              </header>
              <div className="quick-capture-detail__content">
                <InlineAutosaveField
                  value={selected.content}
                  multiline
                  rows={15}
                  required
                  trimOnSave
                  disabled={saving}
                  ariaLabel="快速记录内容"
                  emptyText="暂无内容，点击此处开始编辑。"
                  placeholder="输入快速记录内容…"
                  className="quick-capture-inline-editor"
                  onSave={(value) => saveQuickCapture(value, selected.category)}
                />
              </div>
            </>
          )}
        </article>
      </section>

      <FileActionMenu
        anchor={detailMenuAnchor}
        open={Boolean(detailMenuAnchor && selected)}
        onClose={() => setDetailMenuAnchor(null)}
        ariaLabel="快速记录操作"
        items={detailMenuItems}
      />

      <Modal
        open={editOpen}
        title="编辑快速记录"
        onClose={() => void closeEdit()}
        footer={(
          <div className="modal-actions">
            <button className="button button--secondary" onClick={() => void closeEdit()}>取消</button>
            <button className="button" disabled={!draft.content.trim() || saving} onClick={() => void saveEdit()}>{saving ? "保存中…" : "保存修改"}</button>
          </div>
        )}
      >
        <div className="form-grid">
          <label className="field field--full">
            <span>分类</span>
            <select value={draft.category} onChange={(event) => setDraft((current) => ({ ...current, category: event.target.value }))}>
              {categories.slice(1).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
            </select>
          </label>
          <div className="field field--full">
            <span>记录内容</span>
            <TextEditor value={draft.content} onChange={(content) => setDraft((current) => ({ ...current, content }))} rows={15} autoFocus />
          </div>
        </div>
      </Modal>

      <Modal
        open={Boolean(conversionTarget)}
        title={conversionTarget === "task" ? "转为项目任务" : conversionTarget === "experiment" ? "转为实验记录" : "转为知识卡片"}
        onClose={closeConversion}
        footer={(
          <div className="modal-actions">
            <button className="button button--secondary" disabled={conversionSaving} onClick={closeConversion}>取消</button>
            <button
              className="button"
              disabled={conversionLoading || conversionSaving || (conversionTarget === "task" && (!conversionDraft.projectId || !conversionDraft.stageId)) || (conversionTarget === "experiment" && !conversionDraft.projectId)}
              onClick={() => void saveConversion()}
            >
              {conversionSaving ? "转换中…" : "确认转换"}
            </button>
          </div>
        )}
      >
        {conversionLoading ? <p className="muted">正在加载项目与阶段…</p> : (
          <div className="form-grid">
            {conversionTarget === "task" || conversionTarget === "experiment" ? (
              <label className="field field--full">
                <span>目标项目</span>
                <select value={conversionDraft.projectId} onChange={(event) => void loadConversionProject(event.target.value)}>
                  <option value="">请选择项目</option>
                  {conversionProjects.map((project) => <option key={project.id} value={project.id}>{project.name}</option>)}
                </select>
              </label>
            ) : (
              <label className="field field--full">
                <span>关联项目（选填）</span>
                <select value={conversionDraft.projectId} onChange={(event) => void loadConversionProject(event.target.value)}>
                  <option value="">不关联项目</option>
                  {conversionProjects.map((project) => <option key={project.id} value={project.id}>{project.name}</option>)}
                </select>
              </label>
            )}

            {conversionTarget === "task" ? (
              <>
                <label className="field field--full">
                  <span>所属阶段</span>
                  <select value={conversionDraft.stageId} onChange={(event) => setConversionDraft((current) => ({ ...current, stageId: event.target.value }))}>
                    <option value="">请选择阶段</option>
                    {conversionProject?.stages.map((stage) => <option key={stage.id} value={stage.id}>{stage.name}</option>)}
                  </select>
                </label>
                <label className="field">
                  <span>重要程度</span>
                  <select value={conversionDraft.importance} onChange={(event) => setConversionDraft((current) => ({ ...current, importance: event.target.value as Importance }))}>
                    <option value="low">低</option>
                    <option value="normal">普通</option>
                    <option value="high">高</option>
                    <option value="critical">紧急</option>
                  </select>
                </label>
                <label className="field">
                  <span>任务权重</span>
                  <input type="number" min={0.1} step={0.1} value={conversionDraft.weight} onChange={(event) => setConversionDraft((current) => ({ ...current, weight: Number(event.target.value) }))} />
                </label>
              </>
            ) : (
              <label className="field field--full">
                <span>{conversionTarget === "experiment" ? "实验名称" : "知识卡片标题"}</span>
                <input value={conversionDraft.title} onChange={(event) => setConversionDraft((current) => ({ ...current, title: event.target.value }))} placeholder="默认使用快速记录首行" />
              </label>
            )}
            <p className="field-help field--full">原记录会保留并标记为已处理。</p>
          </div>
        )}
      </Modal>

    </div>
  );
}

function categoryLabel(value: string) {
  return categories.find(([key]) => key === value)?.[1] ?? "其他";
}

function captureTitle(content: string) {
  const plain = plainTextExcerpt(content, 80);
  return plain || "未命名快速记录";
}

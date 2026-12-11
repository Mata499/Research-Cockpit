import { useEffect, useMemo, useRef, useState } from "react";
import { ListFilter, Pencil, Plus, Trash2 } from "lucide-react";
import { EmptyState } from "../../components/EmptyState";
import { ErrorNotice } from "../../components/ErrorNotice";
import { Modal } from "../../components/Modal";
import { StatusBadge } from "../../components/StatusBadge";
import { TextEditor, plainTextExcerpt } from "../../components/TextEditor";
import { confirmDelete, requestConfirm } from "../../lib/confirm";
import { isTaskStatus, projectWorkspace } from "../../lib/projectWorkspace";
import { formatBeijingDateTime } from "../../lib/timezone";
import type { CursorPage, Importance, ProjectDetail, TaskItem, TaskStatus } from "../../types";

export interface TasksTabProps {
  project: ProjectDetail;
  onChanged: () => Promise<void>;
  focusTaskId?: string;
}

interface TaskFormState {
  title: string;
  stageId: string;
  importance: Importance;
  description: string;
  weight: number;
}

const boardStatuses = ["not_started", "in_progress", "waiting", "blocked", "completed", "cancelled"] as const;
const pageSize = 200;

function importanceLabel(value: Importance) {
  return { low: "低", normal: "普通", high: "高", critical: "关键" }[value];
}

export function TasksTab({ project, onChanged, focusTaskId }: TasksTabProps) {
  const [loaded, setLoaded] = useState<{ projectId: string; data: CursorPage<TaskItem> } | null>(null);
  const data = loaded?.projectId === project.id ? loaded.data : null;
  const [view, setView] = useState<"table" | "board">("table");
  const [stageFilter, setStageFilter] = useState("all");
  const [taskEditorOpen, setTaskEditorOpen] = useState(false);
  const [editingTask, setEditingTask] = useState<TaskItem | null>(null);
  const [page, setPage] = useState(0);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const [taskActionId, setTaskActionId] = useState<string | null>(null);
  const loadRequestRef = useRef(0);
  const handledFocusRef = useRef(false);
  const skipNextLoadRef = useRef(false);
  const canEdit = project.status === "active" || project.status === "paused";
  const emptyTaskForm = (): TaskFormState => ({
    title: "",
    stageId: project.stages[0]?.id ?? "",
    importance: "normal",
    description: "",
    weight: 1,
  });
  const [form, setForm] = useState<TaskFormState>(emptyTaskForm);

  const load = async () => {
    const requestId = ++loadRequestRef.current;
    try {
      let result = await projectWorkspace.loadTasks(project.id, {
        page,
        pageSize,
        stageId: stageFilter === "all" ? null : stageFilter,
      });
      if (requestId !== loadRequestRef.current) return;
      if (focusTaskId && !handledFocusRef.current) {
        const currentResult = result;
        let targetPage = page;
        let targetFilter = stageFilter;
        if (!result.items.some((task) => task.id === focusTaskId)) {
          targetFilter = "all";
          for (targetPage = 0; ; targetPage += 1) {
            result = stageFilter === "all" && targetPage === page
              ? currentResult
              : await projectWorkspace.loadTasks(project.id, { page: targetPage, pageSize, stageId: null });
            if (requestId !== loadRequestRef.current) return;
            if (result.items.some((task) => task.id === focusTaskId)) break;
            if (!result.items.length || (targetPage + 1) * pageSize >= result.total) {
              setLoaded({ projectId: project.id, data: currentResult });
              handledFocusRef.current = true;
              setError("未找到要定位的任务，任务可能已删除或移至其他项目。");
              return;
            }
          }
        }
        handledFocusRef.current = true;
        if (targetPage !== page || targetFilter !== stageFilter) {
          skipNextLoadRef.current = true;
          setPage(targetPage);
          setStageFilter(targetFilter);
        }
      }
      setLoaded({ projectId: project.id, data: result });
      setError("");
    } catch (cause) {
      if (requestId !== loadRequestRef.current) return;
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  useEffect(() => {
    handledFocusRef.current = false;
  }, [project.id, focusTaskId]);

  useEffect(() => {
    if (skipNextLoadRef.current) {
      skipNextLoadRef.current = false;
      return;
    }
    void load();
    return () => { loadRequestRef.current += 1; };
  }, [project.id, page, stageFilter, focusTaskId]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (stageFilter !== "all" && stageFilter !== "__unassigned__" && !project.stages.some((stage) => stage.id === stageFilter)) {
      setStageFilter("all");
      setPage(0);
    }
    if (!form.stageId && project.stages[0]) setForm((current) => ({ ...current, stageId: project.stages[0].id }));
  }, [project.stages, form.stageId, stageFilter]);

  const openNewTask = () => {
    if (!canEdit || taskActionId) return;
    const preferredStageId = project.stages.some((stage) => stage.id === stageFilter)
      ? stageFilter
      : project.stages[0]?.id ?? "";
    setEditingTask(null);
    setForm({
      title: "",
      stageId: preferredStageId,
      importance: "normal",
      description: "",
      weight: 1,
    });
    setTaskEditorOpen(true);
  };

  const openEditTask = (task: TaskItem) => {
    if (!canEdit || taskActionId) return;
    setEditingTask(task);
    setForm({
      title: task.title,
      stageId: task.stageId ?? project.stages[0]?.id ?? "",
      importance: task.importance,
      description: task.description,
      weight: task.weight,
    });
    setTaskEditorOpen(true);
  };

  const taskFormDirty = Boolean(taskEditorOpen && (
    editingTask
      ? form.title !== editingTask.title
        || form.stageId !== (editingTask.stageId ?? "")
        || form.importance !== editingTask.importance
        || form.description !== editingTask.description
        || form.weight !== editingTask.weight
      : form.title.trim() || form.description.trim() || form.weight !== 1
  ));

  const closeTaskEditor = async () => {
    if (saving) return;
    if (taskFormDirty) {
      const confirmed = await requestConfirm({
        title: "放弃任务修改",
        message: "任务内容尚未保存，确定放弃修改吗？",
        confirmLabel: "放弃修改",
        danger: true,
      });
      if (!confirmed) return;
    }
    setTaskEditorOpen(false);
    setEditingTask(null);
  };

  const saveTask = async () => {
    if (!form.title.trim() || !form.stageId || form.weight <= 0 || !Number.isFinite(form.weight)) return;
    setSaving(true);
    setError("");
    try {
      await projectWorkspace.saveTask(project.id, editingTask?.id ?? null, form);
      setTaskEditorOpen(false);
      setEditingTask(null);
      setForm(emptyTaskForm());
      await load();
      await onChanged();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const removeTask = async (task: TaskItem) => {
    if (!canEdit || taskActionId) return;
    const confirmed = await confirmDelete(`确定永久删除任务“${task.title}”吗？项目、实验和文件不会被删除。`);
    if (!confirmed) return;
    setTaskActionId(task.id);
    try {
      await projectWorkspace.deleteTask(task.id);
      if (editingTask?.id === task.id) {
        setTaskEditorOpen(false);
        setEditingTask(null);
      }
      await load();
      await onChanged();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setTaskActionId(null);
    }
  };

  const setStatus = async (taskId: string, status: TaskStatus) => {
    if (!canEdit || taskActionId) return;
    setTaskActionId(taskId);
    try {
      await projectWorkspace.setTaskStatus(taskId, status);
      await load();
      await onChanged();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setTaskActionId(null);
    }
  };

  const setStatusFromSelect = (taskId: string, value: string) => {
    if (isTaskStatus(value)) void setStatus(taskId, value);
  };

  useEffect(() => {
    if (!focusTaskId || !data?.items.some((task) => task.id === focusTaskId)) return;
    const frame = window.requestAnimationFrame(() => {
      const target = globalThis.document.querySelector<HTMLElement>(`[data-task-id="${CSS.escape(focusTaskId)}"]`);
      target?.scrollIntoView({ block: "center", behavior: "smooth" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [data?.items, focusTaskId, view]);

  const grouped = useMemo(
    () => Object.fromEntries(
      boardStatuses.map((status) => [status, data?.items.filter((task) => task.status === status) ?? []]),
    ) as Record<(typeof boardStatuses)[number], TaskItem[]>,
    [data],
  );

  return (
    <div>
      {error ? <ErrorNotice message={error} onRetry={() => { handledFocusRef.current = false; void load(); }} /> : null}
      {!canEdit ? <p className="readonly-notice">项目已完成或取消。重新打开项目后才能修改任务和阶段。</p> : null}
      <div className="tab-toolbar">
        <div className="task-view-controls">
          <div className="segmented">
            <button className={view === "table" ? "active" : ""} onClick={() => setView("table")}>清单</button>
            <button className={view === "board" ? "active" : ""} onClick={() => setView("board")}>看板</button>
          </div>
          <label className="task-stage-filter">
            <ListFilter size={16} aria-hidden="true" />
            <span>阶段</span>
            <select
              aria-label="按项目阶段筛选任务"
              value={stageFilter}
              onChange={(event) => {
                setStageFilter(event.target.value);
                setPage(0);
              }}
            >
              <option value="all">全部阶段</option>
              {project.stages.map((stage) => (
                <option key={stage.id} value={stage.id}>
                  {stage.name} · {stage.taskCount} 项 · {Math.round(stage.progress)}%
                </option>
              ))}
              <option value="__unassigned__">未分配阶段</option>
            </select>
          </label>
          {stageFilter !== "all" ? (
            <button
              className="text-link task-stage-clear"
              type="button"
              onClick={() => {
                setStageFilter("all");
                setPage(0);
              }}
            >
              清除筛选
            </button>
          ) : null}
        </div>
        <button className="button" disabled={!canEdit || !project.stages.length || Boolean(taskActionId)} onClick={openNewTask}><Plus size={16} />新建任务</button>
      </div>
      {!data?.items.length ? (
        <EmptyState title={stageFilter === "all" ? "暂无任务" : "该阶段暂无任务"} />
      ) : view === "table" ? (
        <div className="table-wrap task-table-wrap">
          <table className="task-table">
            <thead><tr><th>任务名称</th><th>所属阶段</th><th>状态</th><th>重要程度</th><th>权重</th><th>更新时间</th><th aria-label="操作">操作</th></tr></thead>
            <tbody>
              {data.items.map((task) => (
                <tr key={task.id} data-task-id={task.id} className={task.id === focusTaskId ? "search-context-focus" : undefined}>
                  <td>
                    <button className="task-title-button" type="button" disabled={!canEdit || Boolean(taskActionId)} onClick={() => openEditTask(task)}>
                      <strong>{task.title}</strong>
                      {task.description.trim() ? <span>{plainTextExcerpt(task.description, 70)}</span> : null}
                    </button>
                  </td>
                  <td>{task.stageName ?? "未分配阶段"}</td>
                  <td>
                    <select className="status-select" disabled={!canEdit || Boolean(taskActionId)} value={task.status} onChange={(event) => setStatusFromSelect(task.id, event.target.value)}>
                      <option value="not_started">未开始</option>
                      <option value="in_progress">进行中</option>
                      <option value="waiting">等待反馈</option>
                      <option value="blocked">已阻塞</option>
                      <option value="completed">已完成</option>
                      <option value="cancelled">已取消</option>
                    </select>
                  </td>
                  <td>{importanceLabel(task.importance)}</td>
                  <td>{task.weight.toFixed(1)}</td>
                  <td>{formatBeijingDateTime(task.updatedAt)}</td>
                  <td>
                    <div className="row-actions task-row-actions">
                      <button className="icon-button" type="button" title="编辑任务" disabled={!canEdit || Boolean(taskActionId)} onClick={() => openEditTask(task)}><Pencil size={16} /></button>
                      <button className="icon-button icon-button--danger" type="button" title="删除任务" disabled={!canEdit || Boolean(taskActionId)} onClick={() => void removeTask(task)}><Trash2 size={16} /></button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="kanban task-kanban">
          {boardStatuses.map((status) => (
            <section key={status}>
              <header><StatusBadge status={status} /><span>{grouped[status].length}</span></header>
              {grouped[status].map((task) => (
                <article key={task.id} data-task-id={task.id} className={`task-kanban-card${task.id === focusTaskId ? " search-context-focus" : ""}`}>
                  <button className="task-kanban-main" type="button" disabled={!canEdit || Boolean(taskActionId)} onClick={() => openEditTask(task)}>
                    <strong>{task.title}</strong>
                    <p>{task.stageName ?? "未分配阶段"}</p>
                    <small>{importanceLabel(task.importance)} · 权重 {task.weight.toFixed(1)}</small>
                  </button>
                  <div className="task-kanban-actions">
                    <select aria-label={`修改${task.title}的状态`} disabled={!canEdit || Boolean(taskActionId)} value={task.status} onChange={(event) => setStatusFromSelect(task.id, event.target.value)}>
                      <option value="not_started">未开始</option>
                      <option value="in_progress">进行中</option>
                      <option value="waiting">等待反馈</option>
                      <option value="blocked">已阻塞</option>
                      <option value="completed">已完成</option>
                      <option value="cancelled">已取消</option>
                    </select>
                    <button className="icon-button icon-button--danger" type="button" title="删除任务" disabled={!canEdit || Boolean(taskActionId)} onClick={() => void removeTask(task)}><Trash2 size={15} /></button>
                  </div>
                </article>
              ))}
            </section>
          ))}
        </div>
      )}
      {data && data.total > pageSize ? (
        <div className="pagination">
          <button className="button button--secondary" disabled={page === 0} onClick={() => setPage((value) => Math.max(0, value - 1))}>上一页</button>
          <span>{page + 1} / {Math.ceil(data.total / pageSize)} · 共 {data.total} 条</span>
          <button className="button button--secondary" disabled={(page + 1) * pageSize >= data.total} onClick={() => setPage((value) => value + 1)}>下一页</button>
        </div>
      ) : null}
      <Modal
        open={taskEditorOpen}
        title={editingTask ? "编辑任务" : "新建任务"}
        onClose={() => void closeTaskEditor()}
        footer={(
          <>
            <button className="button button--secondary" type="button" disabled={saving} onClick={() => void closeTaskEditor()}>取消</button>
            <button className="button" disabled={saving || !form.title.trim() || !form.stageId || form.weight <= 0 || !Number.isFinite(form.weight)} onClick={() => void saveTask()}>
              {saving ? "保存中…" : editingTask ? "保存修改" : "保存任务"}
            </button>
          </>
        )}
      >
        <div className="form-grid">
          <label className="field field--full"><span>任务名称</span><input maxLength={200} value={form.title} onChange={(event) => setForm({ ...form, title: event.target.value })} autoFocus /></label>
          <label className="field"><span>所属阶段</span><select value={form.stageId} onChange={(event) => setForm({ ...form, stageId: event.target.value })}>{project.stages.map((stage) => <option key={stage.id} value={stage.id}>{stage.name}</option>)}</select></label>
          <label className="field"><span>重要程度</span><select value={form.importance} onChange={(event) => setForm({ ...form, importance: event.target.value as Importance })}><option value="low">低</option><option value="normal">普通</option><option value="high">高</option><option value="critical">关键</option></select></label>
          <label className="field"><span>权重</span><input type="number" min={0.1} step={0.1} value={form.weight} onChange={(event) => setForm({ ...form, weight: Number(event.target.value) })} /></label>
          <div className="field field--full"><span>说明</span><TextEditor value={form.description} onChange={(description) => setForm({ ...form, description })} placeholder="输入任务说明…" rows={7} /></div>
        </div>
      </Modal>
    </div>
  );
}

import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  ArrowDown,
  ArrowRight,
  ArrowUp,
  CalendarClock,
  Check,
  ChevronLeft,
  ChevronRight,
  FlaskConical,
  Pin,
  PinOff,
  Plus,
  RotateCcw,
  Settings2,
  Trash2,
} from "lucide-react";
import { Link } from "react-router";
import { Card } from "../components/Card";
import { ErrorNotice } from "../components/ErrorNotice";
import { Modal } from "../components/Modal";
import { ProgressBar } from "../components/ProgressBar";
import { Skeleton } from "../components/Skeleton";
import { StatusBadge } from "../components/StatusBadge";
import { useAsyncCommand } from "../hooks/useAsyncCommand";
import { command } from "../lib/backend";
import { confirmDelete } from "../lib/confirm";
import {
  BEIJING_TIME_ZONE,
  beijingDateLabel,
  beijingToday,
  daysUntilBeijing,
  formatBeijingDate,
  parseAppDateTime,
} from "../lib/timezone";
import type { CountdownItem, DailyFocusPlan, DashboardData, TaskItem, TodoItem } from "../types";

type TodoTab = "todo" | "done";

const TASK_IMPORTANCE_LABELS: Record<string, string> = {
  high: "高优先级",
  medium: "中优先级",
  low: "低优先级",
};

function completedDateLabel(value: string | null) {
  const date = parseAppDateTime(value);
  if (!date) return "完成时间未知";
  const weekday = new Intl.DateTimeFormat("zh-CN", {
    timeZone: BEIJING_TIME_ZONE,
    weekday: "long",
  }).format(date);
  return `${weekday} ${formatBeijingDate(date)}`;
}

function sortTodoItems(items: TodoItem[]) {
  return [...items].sort((left, right) => {
    if (left.completed !== right.completed) return Number(left.completed) - Number(right.completed);
    if (!left.completed) {
      if (left.pinned !== right.pinned) return Number(right.pinned) - Number(left.pinned);
      return left.createdAt.localeCompare(right.createdAt);
    }
    const completedOrder = (right.completedAt ?? "").localeCompare(left.completedAt ?? "");
    return completedOrder || right.createdAt.localeCompare(left.createdAt);
  });
}

export function DashboardPage() {
  const { data, loading, error, reload, setData } = useAsyncCommand(() => command<DashboardData>("dashboard_get"), []);
  const [todoTab, setTodoTab] = useState<TodoTab>("todo");
  const [newTodo, setNewTodo] = useState("");
  const [todoError, setTodoError] = useState("");
  const [todoBusy, setTodoBusy] = useState(false);
  const [focusOpen, setFocusOpen] = useState(false);
  const [focusPlan, setFocusPlan] = useState<DailyFocusPlan | null>(null);
  const [focusTaskIds, setFocusTaskIds] = useState<string[]>([]);
  const [focusBusy, setFocusBusy] = useState(false);
  const [focusError, setFocusError] = useState("");
  const [countdownsOpen, setCountdownsOpen] = useState(false);
  const [countdowns, setCountdowns] = useState<CountdownItem[]>([]);
  const [countdownForm, setCountdownForm] = useState({ id: "", title: "", targetDate: beijingToday() });
  const [countdownBusy, setCountdownBusy] = useState(false);
  const [countdownError, setCountdownError] = useState("");
  const [focusTaskBusyId, setFocusTaskBusyId] = useState<string | null>(null);
  const [focusActionError, setFocusActionError] = useState("");
  const projectCarouselRef = useRef<HTMLDivElement>(null);

  // QQ synchronization runs in the Rust background worker. Refresh the dashboard
  // when it finishes, and on window focus so manual sync on the Calendar page
  // cannot leave the Home schedule stale. Also roll the view over at midnight.
  useEffect(() => {
    let disposed=false;
    let unlisten:(()=>void)|undefined;
    void listen("calendar-background-sync-finished", () => {void reload();})
      .then((dispose)=>{if(disposed) dispose();else unlisten=dispose;})
      .catch((error)=>console.warn("无法订阅日历同步通知",error));
    const onFocus=()=>{void reload();};
    window.addEventListener("focus",onFocus);
    let today=beijingToday();
    const timer=window.setInterval(()=>{
      const next=beijingToday();
      if(next!==today){today=next;void reload();}
    },60_000);
    return ()=>{disposed=true;unlisten?.();window.removeEventListener("focus",onFocus);window.clearInterval(timer);};
  },[reload]);

  // The dashboard's schedule follows the QQ-only Calendar view.
  // Do not change dashboard_get or remove historical local calendar records.
  const qqCalendarEvents = useMemo(
    () => data?.events.filter((event) => event.source === "qq") ?? [],
    [data],
  );
  const todoItems = useMemo(
    () => data?.todos.filter((item) => !item.completed) ?? [],
    [data],
  );
  const doneGroups = useMemo(() => {
    const groups = new Map<string, TodoItem[]>();
    for (const item of data?.todos.filter((todo) => todo.completed) ?? []) {
      const label = completedDateLabel(item.completedAt);
      const current = groups.get(label) ?? [];
      current.push(item);
      groups.set(label, current);
    }
    return Array.from(groups.entries());
  }, [data]);

  const scrollProjects = (direction: -1 | 1) => {
    const carousel = projectCarouselRef.current;
    if (!carousel) return;
    carousel.scrollBy({
      left: direction * Math.max(carousel.clientWidth * 0.78, 280),
      behavior: "smooth",
    });
  };

  const updateTodo = (updated: TodoItem) => {
    setData((current) => current ? {
      ...current,
      todos: sortTodoItems(current.todos.map((item) => item.id === updated.id ? updated : item)),
    } : current);
  };

  const createTodo = async () => {
    const title = newTodo.trim();
    if (!title || todoBusy) return;
    setTodoBusy(true);
    setTodoError("");
    try {
      const created = await command<TodoItem>("todo_create", { input: { title, pinned: false } });
      setData((current) => current ? {
        ...current,
        todos: sortTodoItems([...current.todos, created]),
      } : current);
      setNewTodo("");
      setTodoTab("todo");
    } catch (cause) {
      setTodoError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setTodoBusy(false);
    }
  };

  const setCompleted = async (todo: TodoItem, completed: boolean) => {
    if (todoBusy) return;
    setTodoBusy(true);
    setTodoError("");
    try {
      if (todo.source === "qq") {
        const result = await command<{ todo: TodoItem; warning: string }>(
          "calendar_qq_todo_toggle", { id: todo.id, completed },
        );
        updateTodo(result.todo);
        if (result.warning) setTodoError(result.warning);
        // Refresh 'Today's Schedule' as its original QQ title also changed.
        void reload();
      } else {
        updateTodo(await command<TodoItem>("todo_toggle", { id: todo.id, completed }));
      }
    } catch (cause) {
      setTodoError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setTodoBusy(false);
    }
  };

  const setPinned = async (todo: TodoItem) => {
    if (todoBusy) return;
    setTodoError("");
    try {
      updateTodo(await command<TodoItem>("todo_set_pinned", { id: todo.id, pinned: !todo.pinned }));
    } catch (cause) {
      setTodoError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const openFocusManager = async () => {
    setFocusOpen(true);
    setFocusBusy(true);
    setFocusError("");
    try {
      const plan = await command<DailyFocusPlan>("daily_focus_get", { date: beijingToday() });
      setFocusPlan(plan);
      setFocusTaskIds(plan.tasks.map((task) => task.id));
    } catch (cause) {
      setFocusError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setFocusBusy(false);
    }
  };

  const focusTaskById = (id: string): TaskItem | undefined =>
    [...(focusPlan?.tasks ?? []), ...(focusPlan?.candidates ?? [])].find((task) => task.id === id);

  const toggleFocusTask = (taskId: string) => {
    setFocusTaskIds((current) => {
      if (current.includes(taskId)) return current.filter((id) => id !== taskId);
      if (current.length >= 3) {
        setFocusError("今日重点最多选择 3 个任务。");
        return current;
      }
      setFocusError("");
      return [...current, taskId];
    });
  };

  const moveFocusTask = (index: number, direction: -1 | 1) => {
    setFocusTaskIds((current) => {
      const target = index + direction;
      if (target < 0 || target >= current.length) return current;
      const next = [...current];
      [next[index], next[target]] = [next[target], next[index]];
      return next;
    });
  };

  const saveFocusPlan = async () => {
    setFocusBusy(true);
    setFocusError("");
    try {
      const plan = await command<DailyFocusPlan>("daily_focus_save", {
        input: { focusDate: beijingToday(), taskIds: focusTaskIds },
      });
      setFocusPlan(plan);
      setData((current) => current ? { ...current, focusTasks: plan.tasks } : current);
      setFocusOpen(false);
    } catch (cause) {
      setFocusError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setFocusBusy(false);
    }
  };

  const openCountdownManager = async () => {
    setCountdownsOpen(true);
    setCountdownError("");
    try {
      setCountdowns(await command<CountdownItem[]>("countdowns_list"));
    } catch (cause) {
      setCountdownError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const saveCountdown = async () => {
    if (!countdownForm.title.trim()) return;
    setCountdownBusy(true);
    setCountdownError("");
    try {
      if (countdownForm.id) {
        await command("countdown_update", { input: countdownForm });
      } else {
        await command("countdown_create", {
          input: { title: countdownForm.title, targetDate: countdownForm.targetDate },
        });
      }
      const items = await command<CountdownItem[]>("countdowns_list");
      setCountdowns(items);
      setData((current) => current ? { ...current, countdowns: items.filter((item) => item.targetDate >= beijingToday()).slice(0, 8) } : current);
      setCountdownForm({ id: "", title: "", targetDate: beijingToday() });
    } catch (cause) {
      setCountdownError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setCountdownBusy(false);
    }
  };

  const deleteCountdown = async (item: CountdownItem) => {
    if (!(await confirmDelete(`确定删除倒计时“${item.title}”吗？`))) return;
    try {
      await command("countdown_delete", { id: item.id });
      const items = countdowns.filter((current) => current.id !== item.id);
      setCountdowns(items);
      setData((current) => current ? { ...current, countdowns: current.countdowns.filter((currentItem) => currentItem.id !== item.id) } : current);
    } catch (cause) {
      setCountdownError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteTodo = async (todo: TodoItem) => {
    if (todoBusy) return;
    const prompt = todo.source === "qq"
      ? `确定从 GRC Todo List 移除 QQ 待办“${todo.title}”吗？QQ 服务器上的待办不会删除，今后也不会自动重新导入这条待办。`
      : todo.completed
      ? `确定彻底删除已完成事项“${todo.title}”吗？此操作无法恢复。`
      : `确定删除待办“${todo.title}”吗？此操作无法恢复。`;
    if (!(await confirmDelete(prompt))) return;
    setTodoError("");
    try {
      await command("todo_delete", { id: todo.id });
      setData((current) => current ? {
        ...current,
        todos: current.todos.filter((item) => item.id !== todo.id),
      } : current);
    } catch (cause) {
      setTodoError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const toggleFocusTaskDone = async (task: TaskItem) => {
    if (focusTaskBusyId) return;
    const nextStatus = task.status === "completed" ? "in_progress" : "completed";
    setFocusTaskBusyId(task.id);
    setFocusActionError("");
    try {
      await command("task_status_update", { id: task.id, status: nextStatus });
      setData((current) => current ? {
        ...current,
        focusTasks: current.focusTasks.map((item) => item.id === task.id ? { ...item, status: nextStatus } : item),
      } : current);
      void reload();
    } catch (cause) {
      setFocusActionError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setFocusTaskBusyId(null);
    }
  };

  if (loading && !data) return <div className="page workspace-page"><div className="workspace-scroll"><Skeleton lines={12} /></div></div>;
  if (error || !data) return <div className="page workspace-page"><ErrorNotice message={error ?? "首页数据为空"} onRetry={() => void reload()} /></div>;

  return (
    <div className="page dashboard workspace-page">
      <div className="workspace-scroll dashboard-workspace-scroll dashboard-workspace-v2">
        <section className="dashboard-top-row">
          <section className="welcome-strip dashboard-welcome-strip">
            <div><strong>{data.greeting}</strong><span>{beijingDateLabel()}</span></div>
            <blockquote title={`${data.quote.author} · ${data.quote.source}`}>{data.quote.text}</blockquote>
          </section>
          <Link className="dashboard-review-shortcut" to="/reviews">
            {data.review?.completedAt ? <Check size={18} /> : <CalendarClock size={18} />}
            <span>今日复盘</span>
            <small>{data.review?.completedAt ? "已完成" : "待完成"}</small>
          </Link>
        </section>

        <section className="dashboard-grid dashboard-grid--first dashboard-four-panels">
          <Card
            title="今日三件事"
            tone="blue"
            className="focus-card dashboard-primary-card"
            action={<button type="button" className="button button--ghost button--small" onClick={() => void openFocusManager()}>确认与调整</button>}
          >
            <div className="focus-list dashboard-card-scroll">
              {focusActionError ? <p className="todo-board-error" role="alert">{focusActionError}</p> : null}
              {data.focusTasks.length === 0 ? <p className="muted">暂无重点</p> : data.focusTasks.map((task, index) => {
                const completed = task.status === "completed";
                return (
                  <article key={task.id} className={completed ? "is-completed" : undefined}>
                    <button
                      type="button"
                      className={`focus-check${completed ? " is-completed" : ""}`}
                      disabled={focusTaskBusyId !== null}
                      data-tooltip={completed ? "标为进行中" : "标为已完成"}
                      aria-label={`${completed ? "标为进行中" : "标为已完成"}：${task.title}`}
                      onClick={() => void toggleFocusTaskDone(task)}
                    >
                      {completed ? <Check size={15} /> : <span className="focus-index">0{index + 1}</span>}
                    </button>
                    <Link
                      className="focus-task-link"
                      to={`/projects/${encodeURIComponent(task.projectId)}?tab=tasks&task=${encodeURIComponent(task.id)}`}
                    >
                      <strong>{task.title}</strong>
                      <p>{task.stageName ?? "未分配阶段"}{task.dueAt ? ` · ${task.dueAt.slice(0, 10)}` : ""}</p>
                    </Link>
                    <StatusBadge status={task.status} />
                  </article>
                );
              })}
            </div>
          </Card>

          <Card
            title="倒计时"
            tone="yellow"
            className="dashboard-primary-card dashboard-countdown-card"
            action={<button type="button" className="icon-button" data-tooltip="管理倒计时" aria-label="管理倒计时" onClick={() => void openCountdownManager()}><Settings2 size={17} /></button>}
          >
            <div className="dashboard-countdown-list dashboard-card-scroll">
              {data.countdowns.length === 0 ? <p className="muted">暂无倒计时</p> : data.countdowns.map((item) => (
                <article key={item.id}>
                  <span>{item.title}</span>
                  <div><strong>{daysUntilBeijing(item.targetDate)}</strong><em>天</em></div>
                  <small>{item.targetDate}</small>
                </article>
              ))}
            </div>
          </Card>

          <Card title="今日日程" tone="green" className="schedule-card dashboard-primary-card">
            <div className="compact-timeline dashboard-card-scroll">
              {qqCalendarEvents.length === 0 ? <p className="muted">暂无 QQ 日程</p> : qqCalendarEvents.map((event) => (
                <article key={event.id}><time>{event.allDay ? "全天" : event.startAt.slice(11, 16)}</time><span /><div><strong>{event.title}</strong><p>{event.source === "qq" ? `QQ 日历${event.location ? ` · ${event.location}` : ""}` : (event.location || event.eventType)}</p></div></article>
              ))}
            </div>
          </Card>

          <Card tone="plain" className="todo-card todo-board-card dashboard-primary-card dashboard-todo-card">
            <div className="todo-board-tabs" role="tablist" aria-label="Todo List 状态">
              <button
                type="button"
                role="tab"
                aria-selected={todoTab === "todo"}
                className={todoTab === "todo" ? "active" : ""}
                onClick={() => setTodoTab("todo")}
              >
                TODO <span>{todoItems.length}</span>
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={todoTab === "done"}
                className={todoTab === "done" ? "active" : ""}
                onClick={() => setTodoTab("done")}
              >
                Done <span>{data.todos.length - todoItems.length}</span>
              </button>
            </div>

            {todoTab === "todo" ? (
              <div className="todo-board-panel" role="tabpanel">
                <div className="todo-board-create">
                  <input
                    value={newTodo}
                    onChange={(event) => setNewTodo(event.target.value)}
                    onKeyDown={(event) => event.key === "Enter" && void createTodo()}
                    placeholder="添加待办事项"
                    aria-label="添加待办事项"
                  />
                  <button
                    type="button"
                    className="icon-button"
                    data-tooltip="添加待办"
                    aria-label="添加待办"
                    disabled={!newTodo.trim() || todoBusy}
                    onClick={() => void createTodo()}
                  ><Plus size={17} /></button>
                </div>
                <div className="todo-board-scroll">
                  {todoItems.length === 0 ? <p className="todo-board-empty">暂无待办</p> : (
                    <ul className="todo-board-list">
                      {todoItems.map((todo) => (
                        <li className={`todo-board-item ${todo.pinned ? "is-pinned" : ""}`} key={todo.id}>
                          <span className="todo-board-dot" aria-hidden="true" />
                          <span className="todo-board-title">{todo.title}{todo.source === "qq" ? (
                            <small className="todo-board-origin">QQ 日历{todo.dueAt ? ` · ${todo.dueAt.slice(0, 10)}${todo.dueAt.length >= 16 && todo.dueAt.slice(11, 16) !== "00:00" ? ` ${todo.dueAt.slice(11, 16)}` : ""}` : " · 无截止日期"}{todo.pendingSync ? " · 待 QQ 确认" : ""}</small>
                          ) : null}</span>
                          <div className="todo-board-actions">
                            <button type="button" className="todo-action todo-action--complete" data-tooltip={todo.source === "qq" ? "完成并同步到 QQ 日历" : "完成"} disabled={todoBusy} aria-label={`完成 ${todo.title}`} onClick={() => void setCompleted(todo, true)}><Check size={15} /></button>
                            <button type="button" className="todo-action todo-action--pin" data-tooltip={todo.pinned ? "取消置顶" : "置顶"} disabled={todoBusy} aria-label={`${todo.pinned ? "取消置顶" : "置顶"} ${todo.title}`} onClick={() => void setPinned(todo)}>{todo.pinned ? <PinOff size={15} /> : <Pin size={15} />}</button>
                            <button type="button" className="todo-action todo-action--delete" data-tooltip="删除" disabled={todoBusy} aria-label={`删除 ${todo.title}`} onClick={() => void deleteTodo(todo)}><Trash2 size={15} /></button>
                          </div>
                        </li>
                      ))}
                    </ul>
                  )}
                </div>
              </div>
            ) : (
              <div className="todo-board-panel" role="tabpanel">
                <div className="todo-board-scroll todo-board-scroll--done">
                  {doneGroups.length === 0 ? <p className="todo-board-empty">暂无已完成事项</p> : doneGroups.map(([label, items]) => (
                    <section className="todo-done-group" key={label}>
                      <h3>{label}</h3>
                      <ul className="todo-board-list">
                        {items.map((todo) => (
                          <li className="todo-board-item is-done" key={todo.id}>
                            <span className="todo-board-dot" aria-hidden="true" />
                            <span className="todo-board-title">{todo.title}{todo.source === "qq" ? (
                            <small className="todo-board-origin">QQ 日历{todo.dueAt ? ` · ${todo.dueAt.slice(0, 10)}${todo.dueAt.length >= 16 && todo.dueAt.slice(11, 16) !== "00:00" ? ` ${todo.dueAt.slice(11, 16)}` : ""}` : " · 无截止日期"}{todo.pendingSync ? " · 待 QQ 确认" : ""}</small>
                          ) : null}</span>
                            <div className="todo-board-actions">
                              <button type="button" className="todo-action todo-action--restore" data-tooltip={todo.source === "qq" ? "撤销完成并同步到 QQ 日历" : "回退到 Todo"} disabled={todoBusy} aria-label={`将 ${todo.title} 回退到 Todo`} onClick={() => void setCompleted(todo, false)}><RotateCcw size={15} /></button>
                              <button type="button" className="todo-action todo-action--delete" data-tooltip="彻底删除" disabled={todoBusy} aria-label={`彻底删除 ${todo.title}`} onClick={() => void deleteTodo(todo)}><Trash2 size={15} /></button>
                            </div>
                          </li>
                        ))}
                      </ul>
                    </section>
                  ))}
                </div>
              </div>
            )}
            {todoError ? <p className="todo-board-error" role="alert">{todoError}</p> : null}
          </Card>
        </section>

        <Card
          title="进行中的项目"
          className="dashboard-projects-card"
          action={data.projects.length > 1 ? <div className="arrow-actions"><button type="button" className="icon-button" data-tooltip="上一组项目" aria-label="上一组项目" onClick={() => scrollProjects(-1)}><ChevronLeft size={17} /></button><button type="button" className="icon-button" data-tooltip="下一组项目" aria-label="下一组项目" onClick={() => scrollProjects(1)}><ChevronRight size={17} /></button></div> : null}
        >
          <div ref={projectCarouselRef} className="project-carousel dashboard-project-carousel">
            {data.projects.length === 0 ? <p className="muted">暂无进行中的项目</p> : data.projects.map((project) => (
              <Link to={`/projects/${project.id}`} className="project-mini-card" key={project.id}>
                <div className="project-mini-card__top"><FlaskConical size={18} /><StatusBadge status={project.blockedCount > 0 ? "blocked" : project.status} /></div>
                <h3>{project.name}</h3>
                <p>{project.currentStage ?? "尚未开始阶段"}</p>
                <ProgressBar value={project.progress} />
                <dl><div><dt>最近截止</dt><dd>{project.nearestDeadline?.slice(0, 10) ?? "未设置"}</dd></div><div><dt>阻塞</dt><dd>{project.blockedCount} 项</dd></div></dl>
                <span className="project-next">查看项目 <ArrowRight size={14} /></span>
              </Link>
            ))}
          </div>
        </Card>
      </div>

      <Modal
        open={focusOpen}
        title="确认今日三件事"
        onClose={() => !focusBusy && setFocusOpen(false)}
        footer={<><button type="button" className="button button--secondary" disabled={focusBusy} onClick={() => setFocusOpen(false)}>取消</button><button type="button" className="button" disabled={focusBusy} onClick={() => void saveFocusPlan()}>{focusBusy ? "保存中…" : "保存重点"}</button></>}
      >
        <div className="focus-manager">
          <p className="muted">最多 3 个任务，可调整顺序。</p>
          {focusError ? <ErrorNotice message={focusError} /> : null}
          <section>
            <h3>已选择</h3>
            {focusTaskIds.length === 0 ? <p className="muted">今天暂不设置科研重点。</p> : focusTaskIds.map((taskId, index) => {
              const task = focusTaskById(taskId);
              if (!task) return null;
              return <article className="focus-choice focus-choice--selected" key={task.id}><span>{index + 1}</span><div><strong>{task.title}</strong><small>{task.stageName ?? "未分配阶段"}</small></div><button type="button" className="icon-button" disabled={index === 0} onClick={() => moveFocusTask(index, -1)} aria-label="上移"><ArrowUp size={15} /></button><button type="button" className="icon-button" disabled={index === focusTaskIds.length - 1} onClick={() => moveFocusTask(index, 1)} aria-label="下移"><ArrowDown size={15} /></button><button type="button" className="icon-button danger" onClick={() => toggleFocusTask(task.id)} aria-label="移除"><Trash2 size={15} /></button></article>;
            })}
          </section>
          <section>
            <h3>推荐任务</h3>
            <div className="focus-candidates">
              {(focusPlan?.candidates ?? []).map((task) => <button type="button" key={task.id} className={focusTaskIds.includes(task.id) ? "selected" : ""} onClick={() => toggleFocusTask(task.id)}><strong>{task.title}</strong><span>{task.stageName ?? "未分配阶段"} · {TASK_IMPORTANCE_LABELS[task.importance] ?? task.importance}</span></button>)}
              {!focusBusy && (focusPlan?.candidates.length ?? 0) === 0 ? <p className="muted">暂无可推荐的未完成任务。</p> : null}
            </div>
          </section>
        </div>
      </Modal>

      <Modal
        open={countdownsOpen}
        title="管理倒计时"
        onClose={() => !countdownBusy && setCountdownsOpen(false)}
        footer={<button type="button" className="button button--secondary" onClick={() => setCountdownsOpen(false)}>完成</button>}
      >
        <div className="countdown-manager">
          {countdownError ? <ErrorNotice message={countdownError} /> : null}
          <div className="countdown-form">
            <input value={countdownForm.title} onChange={(event) => setCountdownForm((current) => ({ ...current, title: event.target.value }))} placeholder="倒计时名称" />
            <input type="date" value={countdownForm.targetDate} onChange={(event) => setCountdownForm((current) => ({ ...current, targetDate: event.target.value }))} />
            <button type="button" className="button" disabled={countdownBusy || !countdownForm.title.trim()} onClick={() => void saveCountdown()}>{countdownForm.id ? "更新" : "添加"}</button>
          </div>
          <div className="countdown-list">
            {countdowns.map((item) => <article key={item.id}><div><strong>{item.title}</strong><span>{item.targetDate} · {daysUntilBeijing(item.targetDate)} 天</span></div><button type="button" className="button button--ghost button--small" onClick={() => setCountdownForm({ id: item.id, title: item.title, targetDate: item.targetDate })}>编辑</button><button type="button" className="icon-button danger" onClick={() => void deleteCountdown(item)} aria-label="删除倒计时"><Trash2 size={15} /></button></article>)}
          </div>
        </div>
      </Modal>
    </div>
  );
}

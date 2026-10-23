import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { CalendarDays, Edit3, Trash2, RefreshCw, Link2, ShieldCheck, ListChecks } from "lucide-react";
import { Drawer } from "../components/Drawer";
import { EmptyState } from "../components/EmptyState";
import { ErrorNotice } from "../components/ErrorNotice";
import { TextEditor, TextView } from "../components/TextEditor";
import { PageHeader } from "../components/PageHeader";
import { command } from "../lib/backend";
import { confirmDelete } from "../lib/confirm";
import { beijingToday } from "../lib/timezone";
import { formatQqEventTitle, parseQqEventTitle, type QqEventKind } from "../lib/qqTodoEmoji";
import type { CalendarEvent } from "../types";

const dateKey = (date: Date) => {
  const year = date.getUTCFullYear();
  const month = String(date.getUTCMonth() + 1).padStart(2, "0");
  const day = String(date.getUTCDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
};

const emptyForm = (date: string) => ({
  id: "",
  title: "",
  date,
  startTime: "09:00",
  endTime: "10:00",
  eventType: "research",
  reminderMinutes: 30,
  source: "qq" as "local" | "qq",
  kind: "event" as QqEventKind,
  accountId: "",
  calendarUrl: "",
  allDay: false,
  location: "",
  notes: "",
});

type EventForm = ReturnType<typeof emptyForm>;

interface QqAccount {
  id: string;
  email: string;
  lastSyncedAt: string | null;
  lastError: string;
  eventCount: number;
  autoSyncEnabled: boolean;
  todoSyncEnabled: boolean;
}

interface QqCollection {
  calendarUrl: string;
  displayName: string;
  enabled: boolean;
}

interface QqWriteResult {
  synced: boolean;
  warning: string;
}

interface QqSyncResult {
  imported: number;
  todoCount: number;
  skippedRecurring: number;
  calendarCount: number;
  diagnostic: string;
}


export function CalendarPage() {
  const [selectedDate, setSelectedDate] = useState(beijingToday());
  const [events, setEvents] = useState<CalendarEvent[]>([]);
  const [drawer, setDrawer] = useState(false);
  const [accounts, setAccounts] = useState<QqAccount[]>([]);
  const [accountDrawer, setAccountDrawer] = useState(false);
  const [qqEmail, setQqEmail] = useState("");
  const [qqAuthorizationCode, setQqAuthorizationCode] = useState("");
  const [editingCalendarAccount, setEditingCalendarAccount] = useState<QqAccount | null>(null);
  const [collections, setCollections] = useState<QqCollection[]>([]);
  const [selectedCollections, setSelectedCollections] = useState<string[]>([]);
  const [collectionsBusy, setCollectionsBusy] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [writeCollections, setWriteCollections] = useState<QqCollection[]>([]);
  const [writeCollectionsBusy, setWriteCollectionsBusy] = useState(false);
  const [syncNotice, setSyncNotice] = useState("");
  const [form, setForm] = useState<EventForm>(() => emptyForm(selectedDate));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const requestRef = useRef(0);

  const load = async (date = selectedDate) => {
    const requestId = ++requestRef.current;
    try {
      // QQ-only calendar view: keep legacy local records in SQLite, but do
      // not mix them into the calendar UI. Todo List is a separate feature.
      const remote = await command<CalendarEvent[]>("calendar_remote_events_list", { date });
      const result = remote.filter((event) => event.source === "qq")
        .sort((a, b) => a.startAt.localeCompare(b.startAt));
      if (requestId === requestRef.current) {
        setEvents(result);
        setError("");
      }
    } catch (cause) {
      if (requestId === requestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    }
  };

  const loadAccounts = async () => {
    const current = await command<QqAccount[]>("calendar_accounts_list");
    setAccounts(current);
  };

  useEffect(() => {
    void loadAccounts().catch((cause) => setError(String(cause)));
  }, []);

  useEffect(() => {
    let canceled = false;
    let unlisten: (() => void) | undefined;
    void listen("calendar-background-sync-finished", () => {
      void Promise.all([loadAccounts(), load(selectedDate)]).catch((cause) => setError(String(cause)));
    }).then((dispose) => {
      if (canceled) dispose(); else unlisten = dispose;
    }).catch((cause) => { if (!canceled) setError(String(cause)); });
    return () => { canceled = true; unlisten?.(); };
  }, [selectedDate]);

  useEffect(() => {
    setForm((current) => current.id ? current : { ...current, date: selectedDate });
    void load(selectedDate);
  }, [selectedDate]); // eslint-disable-line react-hooks/exhaustive-deps

  const fetchWriteCollections = async (accountId: string) => {
    setWriteCollections([]);
    if (!accountId) return;
    setWriteCollectionsBusy(true);
    try {
      const records = await command<QqCollection[]>("calendar_collections_list", { accountId });
      setWriteCollections(records.filter((item) => item.enabled));
      setForm((old) => old.accountId === accountId
        ? { ...old, calendarUrl: records.some((item) => item.enabled && item.calendarUrl === old.calendarUrl)
          ? old.calendarUrl : (records.find((item) => item.enabled)?.calendarUrl ?? "") }
        : old);
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setWriteCollectionsBusy(false); }
  };

  const chooseQqAccount = (accountId: string) => {
    setForm((old) => ({ ...old, source: "qq", accountId, calendarUrl: "" }));
    void fetchWriteCollections(accountId);
  };

  const chooseQqKind = (kind: QqEventKind) => {
    setForm((old) => ({
      ...old, kind,
      // EVminders-style tasks normally occupy an all-day date, but users may
      // still untick "all day" and schedule a precise time afterward.
      allDay: kind === "event" ? (old.id ? old.allDay : false) : true,
    }));
  };

  const loadCollections = async (account: QqAccount, refresh = true) => {
    setCollectionsBusy(true);
    setError("");
    try {
      const records = await command<QqCollection[]>(
        refresh ? "calendar_collections_refresh" : "calendar_collections_list",
        { accountId: account.id },
      );
      setCollections(records);
      setSelectedCollections(records.filter((item) => item.enabled).map((item) => item.calendarUrl));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setCollectionsBusy(false);
    }
  };

  const openCollections = (account: QqAccount) => {
    if (syncing || collectionsBusy) return;
    setEditingCalendarAccount(account);
    setCollections([]);
    setSelectedCollections([]);
    setAccountDrawer(true);
    void loadCollections(account);
  };

  const saveCollections = async () => {
    if (!editingCalendarAccount || syncing || collectionsBusy) return;
    setSyncing(true);
    setError("");
    try {
      await command<QqCollection[]>("calendar_collections_set_selected", {
        accountId: editingCalendarAccount.id, selectedUrls: selectedCollections,
      });
      setAccountDrawer(false);
      setEditingCalendarAccount(null);
      setSyncNotice(`已保存 ${selectedCollections.length} 个日历集合，正在同步…`);
      await load();
      if (selectedCollections.length > 0) {
        const result = await command<QqSyncResult>("calendar_account_sync", {
          accountId: editingCalendarAccount.id,
        });
        setSyncNotice(`已同步所选 ${result.calendarCount} 个集合，共 ${result.imported} 项日程${result.imported === 0 ? `；诊断：${result.diagnostic ?? "无"}` : ""}`);
      } else {
        setSyncNotice("已取消所有 QQ 日历集合的同步，本地科研日程不受影响");
      }
      await Promise.all([loadAccounts(), load()]);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSyncing(false);
    }
  };

  const connectQq = async () => {
    if (!qqEmail.trim() || !qqAuthorizationCode.trim() || syncing) return;
    setSyncing(true);
    setError("");
    try {
      const result = await command<QqSyncResult>("calendar_account_connect", {
        email: qqEmail.trim(), authorizationCode: qqAuthorizationCode.trim(),
      });
      setQqAuthorizationCode("");
      const updatedAccounts = await command<QqAccount[]>("calendar_accounts_list");
      setAccounts(updatedAccounts);
      const connected = updatedAccounts.find((account) => account.email === qqEmail.trim().toLowerCase());
      if (connected) {
        setEditingCalendarAccount(connected);
        setCollections([]);
        setSelectedCollections([]);
        await loadCollections(connected, false);
      } else {
        setAccountDrawer(false);
      }
      setSyncNotice(`已连接 QQ 日历，发现 ${result.calendarCount} 个集合；请勾选需要同步的集合`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally { setSyncing(false); }
  };

  const toggleAutoSync = async (account: QqAccount) => {
    if (syncing) return;
    setSyncing(true);
    setError("");
    try {
      await command("calendar_account_auto_sync_set", { accountId: account.id, enabled: !account.autoSyncEnabled });
      await loadAccounts();
      setSyncNotice(!account.autoSyncEnabled
        ? "已开启自动同步：应用运行期间每约 5 分钟检查一次 QQ 日历。"
        : "已关闭自动同步，仍可使用「立即同步」。");
    } catch (cause) {setError(cause instanceof Error ? cause.message : String(cause));}
    finally {setSyncing(false);}
  };

  const toggleTodoSync = async (account: QqAccount) => {
    if (syncing) return;
    setSyncing(true);
    setError("");
    try {
      const recognized = await command<number>("calendar_account_todo_sync_set", {
        accountId: account.id, enabled: !account.todoSyncEnabled,
      });
      await loadAccounts();
      setSyncNotice(account.todoSyncEnabled
        ? "已停止 QQ 待办导入；已导入的 Todo 项目保留，本地更改不会写回 QQ。"
        : `已开启 QQ 待办同步：识别到 ${recognized} 项（支持 VTODO 及 EVminders 的 ⭕/✔️/✅ 标记日程）；请返回首页查看 TODO/Done。${recognized === 0 ? "若已有标记事项，请先点击「立即同步」并确认日历集合已启用。" : ""}`);
    } catch (cause) {setError(cause instanceof Error ? cause.message : String(cause));}
    finally {setSyncing(false);}
  };

  const syncQq = async (accountId: string) => {
    if (syncing) return;
    setSyncing(true);
    setError("");
    try {
      const result = await command<QqSyncResult>("calendar_account_sync", { accountId });
      setSyncNotice(`同步完成：${result.imported} 项日程${accounts.find((item) => item.id === accountId)?.todoSyncEnabled ? `，已关联 ${result.todoCount} 项 QQ 待办` : "（待办同步未开启）"}${result.skippedRecurring ? `（${result.skippedRecurring} 个周期日程未展开）` : ""}${result.imported === 0 ? `；诊断：${result.diagnostic}` : ""}`);
      await Promise.all([loadAccounts(), load()]);
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setSyncing(false); }
  };

  const removeQq = async (account: QqAccount) => {
    if (syncing || !(await confirmDelete(`从 GRC 移除“${account.email}”日历及本地缓存？不会删除 QQ 服务器上的日程。`))) return;
    setSyncing(true);
    try {
      await command("calendar_account_delete", { accountId: account.id });
      await Promise.all([loadAccounts(), load()]);
      setSyncNotice("已移除 QQ 日历，本地手动创建的日程不受影响");
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setSyncing(false); }
  };

  const openEdit = (event: CalendarEvent) => {
    if (event.source === "qq" && !event.editable) return;
    const parsedTitle = event.source === "qq"
      ? parseQqEventTitle(event.title)
      : { kind: "event" as QqEventKind, title: event.title };
    setForm({
      id: event.id,
      title: parsedTitle.title,
      kind: parsedTitle.kind,
      date: event.startAt.slice(0, 10),
      startTime: event.allDay ? "09:00" : (event.startAt.slice(11, 16) || "09:00"),
      endTime: event.allDay ? "10:00" : (event.endAt?.slice(11, 16) ?? "10:00"),
      eventType: event.eventType,
      reminderMinutes: event.reminderMinutes ?? 30,
      location: event.location,
      notes: event.notes,
      source: event.source === "qq" ? "qq" : "local",
      accountId: event.accountId ?? "",
      calendarUrl: event.calendarUrl ?? "",
      allDay: event.allDay ?? false,
    });
    setWriteCollections([]);
    if (event.source === "qq" && event.accountId) void fetchWriteCollections(event.accountId);
    setDrawer(true);
    setError("");
  };

  const saveEvent = async () => {
    // Calendar events can only be edited here; all new events are created on the phone or QQ website.
    if (!form.id || !form.title.trim() || busy || writeCollectionsBusy || !form.date || (!form.allDay && form.endTime <= form.startTime)
      || (form.source === "qq" && !formatQqEventTitle(form.kind, form.title))
      || (form.source === "qq" && (!form.accountId || !form.calendarUrl))) return;
    const startAt = `${form.date}T${form.allDay ? "00:00" : form.startTime}:00`;
    const endAt = `${form.date}T${form.allDay ? "00:00" : form.endTime}:00`;
    setBusy(true);
    setError("");
    try {
      if (form.source === "qq") {
        const input = {
          accountId: form.accountId, calendarUrl: form.calendarUrl,
          title: formatQqEventTitle(form.kind, form.title), startAt,
          endAt: form.allDay ? null : endAt,
          location: form.location, notes: form.notes, allDay: form.allDay,
        };
        const result = await command<QqWriteResult>("calendar_remote_event_update", { id: form.id, input });
        setSyncNotice(result.synced
          ? (form.kind === "event" ? "QQ 日程已保存并同步" : "QQ 待办已保存并同步；已开启待办同步时会自动出现在 Todo List")
          : result.warning);
        await loadAccounts();
      } else {
        const input = {
          title: form.title, eventType: form.eventType,
          startAt, endAt, location: form.location,
          notes: form.notes, reminderMinutes: form.reminderMinutes,
        };
        await command("calendar_event_update", { input: { id: form.id, ...input } });
      }
      setDrawer(false);
      setSelectedDate(form.date);
      await load(form.date);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally { setBusy(false); }
  };

  const deleteEvent = async (event: CalendarEvent) => {
    if (event.source === "qq" && !event.editable) return;
    if (!(await confirmDelete(`确定删除日程“${event.title}”吗？${event.source === "qq" ? "该操作也会删除 QQ 服务器上的日程。" : ""}`))) return;
    setBusy(true);
    setError("");
    try {
      if (event.source === "qq") {
        const result = await command<QqWriteResult>("calendar_remote_event_delete", { id: event.id });
        setSyncNotice(result.synced ? "QQ 日程已删除并完成同步" : result.warning);
        await loadAccounts();
      } else {
        await command("calendar_event_delete", { id: event.id });
      }
      if (form.id === event.id) setDrawer(false);
      await load();
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setBusy(false); }
  };

  const monthDays = useMemo(() => {
    const base = new Date(`${selectedDate}T00:00:00Z`);
    const year = base.getUTCFullYear();
    const month = base.getUTCMonth();
    const first = new Date(Date.UTC(year, month, 1));
    const start = new Date(Date.UTC(year, month, 1 - ((first.getUTCDay() + 6) % 7)));
    return Array.from({ length: 42 }, (_, index) => {
      const day = new Date(start);
      day.setUTCDate(start.getUTCDate() + index);
      return day;
    });
  }, [selectedDate]);

  return (
    <div className="page workspace-page calendar-page">
      <PageHeader
        title="日历"
        actions={<>
          <button className="button button--secondary" disabled={syncing} onClick={() => { setError(""); setEditingCalendarAccount(null); setAccountDrawer(true); }}><Link2 size={16} />QQ 日历</button>
        </>}
      />
      {accounts.length > 0 ? (
        <div className="qq-calendar-bar">
          <ShieldCheck size={17} aria-hidden="true" />
          {accounts.map((account) => (
            <div className="qq-calendar-account" key={account.id}>
              <span><strong>{account.email}</strong> · {account.eventCount} 项缓存
                {account.lastSyncedAt ? ` · 上次同步 ${account.lastSyncedAt.slice(0, 16).replace("T", " ")}` : ""}</span>
              <button className="button button--secondary" disabled={syncing || collectionsBusy} onClick={() => void toggleAutoSync(account)}>{account.autoSyncEnabled ? "自动同步：开" : "自动同步：关"}</button>
              <button className="button button--secondary" disabled={syncing || collectionsBusy}
                title="QQ VTODO 及 ⭕/✔️/✅ 标记日程导入 Todo；在 Todo 点击完成或撤销可回写 QQ。不连接苹果提醒事项"
                onClick={() => void toggleTodoSync(account)}>
                <ListChecks size={14} />{account.todoSyncEnabled ? "同步待办：开" : "同步待办：关"}
              </button>
              <button className="button button--secondary" disabled={syncing || collectionsBusy} onClick={() => openCollections(account)}><ListChecks size={14} />选择日历集合</button>
              <button className="button button--secondary" disabled={syncing || collectionsBusy} onClick={() => void syncQq(account.id)}><RefreshCw size={14} />{syncing ? "同步中…" : "立即同步"}</button>
              {account.lastError ? <small title={account.lastError}>⚠ {account.lastError}</small> : null}
            </div>
          ))}
        </div>
      ) : null}
      {syncNotice ? <p role="status" className="qq-calendar-notice">{syncNotice}</p> : null}
      {error && !drawer && !accountDrawer ? <ErrorNotice message={error} onRetry={() => void load()} /> : null}
      <div className="calendar-layout">
        <aside className="mini-calendar">
          <header>
            <button data-tooltip="上个月" aria-label="上个月" onClick={() => {
              const date = new Date(`${selectedDate}T00:00:00Z`);
              date.setUTCDate(1);
              date.setUTCMonth(date.getUTCMonth() - 1);
              setSelectedDate(dateKey(date));
            }}>‹</button>
            <strong>{selectedDate.slice(0, 7)}</strong>
            <button data-tooltip="下个月" aria-label="下个月" onClick={() => {
              const date = new Date(`${selectedDate}T00:00:00Z`);
              date.setUTCDate(1);
              date.setUTCMonth(date.getUTCMonth() + 1);
              setSelectedDate(dateKey(date));
            }}>›</button>
          </header>
          <div className="week-labels">{"一二三四五六日".split("").map((item) => <span key={item}>{item}</span>)}</div>
          <div className="month-grid">
            {monthDays.map((day) => {
              const value = dateKey(day);
              return (
                <button
                  key={value}
                  className={`${value === selectedDate ? "active" : ""} ${value.slice(0, 7) !== selectedDate.slice(0, 7) ? "muted" : ""}`}
                  onClick={() => setSelectedDate(value)}
                >
                  {day.getUTCDate()}
                </button>
              );
            })}
          </div>
        </aside>
        <section className="day-agenda">
          <header className="day-agenda__header">
            <div><span>所选日期</span><strong>{selectedDate}</strong></div>
            <small>{events.length} 项日程</small>
          </header>
          <div className="day-timeline">
            {events.length === 0 ? (
              <EmptyState title="暂无日程" />
            ) : events.map((event) => (
              <article key={event.id}>
                <time>{event.allDay ? "全天" : event.startAt.slice(11, 16)}</time>
                <span className="timeline-dot" />
                <div>
                  <strong>{event.title}{event.source === "qq" ? <small className="qq-source-tag"> · QQ 日历</small> : null}</strong>
                  <p>{event.allDay ? "全天" : event.eventType}{event.location ? ` · ${event.location}` : ""}{event.endAt && !event.allDay ? ` · 至 ${event.endAt.slice(11, 16)}` : ""}</p>
                  {event.notes ? <TextView source={event.notes} className="text-view--compact" /> : null}
                </div>
                {event.source !== "qq" || event.editable ? <div className="agenda-actions">
                  <button type="button" className="icon-button" data-tooltip="编辑日程" aria-label="编辑日程" onClick={() => openEdit(event)}><Edit3 size={15} /></button>
                  <button type="button" className="icon-button danger" data-tooltip="删除日程" aria-label="删除日程" onClick={() => void deleteEvent(event)}><Trash2 size={15} /></button>
                </div> : <span className="qq-source-tag">周期/特殊日程只读</span>}
              </article>
            ))}
          </div>
        </section>
      </div>
      <Drawer
        open={accountDrawer}
        title={editingCalendarAccount ? `选择同步日历 · ${editingCalendarAccount.email}` : "连接 QQ 邮箱日历"}
        onClose={() => !syncing && !collectionsBusy && setAccountDrawer(false)}
        footer={<>
          <button className="button button--secondary" disabled={syncing || collectionsBusy} onClick={() => setAccountDrawer(false)}>取消</button>
          {editingCalendarAccount ? (
            <button className="button" disabled={syncing || collectionsBusy || collections.length === 0} onClick={() => void saveCollections()}>
              {syncing ? "保存和同步中…" : "保存并同步选中集合"}
            </button>
          ) : (
            <button className="button" disabled={syncing || !qqEmail.trim() || !qqAuthorizationCode.trim()} onClick={() => void connectQq()}>
              {syncing ? "正在连接…" : "连接并选择日历"}
            </button>
          )}
        </>}
      >
        {error ? <ErrorNotice message={error} /> : null}
        {editingCalendarAccount ? (
          <div className="qq-collection-picker">
            <p>只会读取勾选的 QQ 日历集合。关闭的集合不会请求日程，也不会显示在 GRC 日历中，不会删除 QQ 服务器上的数据。</p>
            {collectionsBusy ? <p role="status">正在从 QQ 读取日历集合名称…</p> : (
              <>
                <div className="qq-collection-picker__toolbar">
                  <span>已选择 {selectedCollections.length} / {collections.length} 个集合</span>
                  <button type="button" className="button button--secondary" disabled={syncing} onClick={() => setSelectedCollections(collections.map((item) => item.calendarUrl))}>全选</button>
                  <button type="button" className="button button--secondary" disabled={syncing} onClick={() => setSelectedCollections([])}>全不选</button>
                  <button type="button" className="button button--secondary" disabled={syncing} onClick={() => void loadCollections(editingCalendarAccount)}>刷新集合</button>
                </div>
                {collections.map((item) => (
                  <label className="qq-collection-item" key={item.calendarUrl}>
                    <input
                      type="checkbox"
                      checked={selectedCollections.includes(item.calendarUrl)}
                      disabled={syncing}
                      onChange={(event) => setSelectedCollections((current) => event.target.checked
                        ? [...current.filter((url) => url !== item.calendarUrl), item.calendarUrl]
                        : current.filter((url) => url !== item.calendarUrl))}
                    />
                    <span>{item.displayName}</span>
                  </label>
                ))}
                {collections.length === 0 ? <p>没有发现可供选择的日历集合，请点击“刷新集合”。</p> : null}
              </>
            )}
            <p>选择会保存在 GRC 本地数据库中；不需要重复输入 QQ 授权码。</p>
          </div>
        ) : (
          <>
            <p>在 QQ 邮箱网页版的「设置 → 账户 → POP3/IMAP/SMTP/Exchange/CardDAV/CalDAV 服务」启用 CalDAV，并生成客户端授权码。</p>
            <p>服务器固定为 <code>https://dav.qq.com</code>。授权码保存在 Windows 凭据管理器中，不写入 SQLite。</p>
            <div className="form-grid">
              <label className="field field--full"><span>QQ 邮箱地址</span><input type="email" autoComplete="username" value={qqEmail} placeholder="123456@qq.com" onChange={(e) => setQqEmail(e.target.value)} /></label>
              <label className="field field--full"><span>CalDAV 授权码（不是 QQ 登录密码）</span><input type="password" autoComplete="new-password" value={qqAuthorizationCode} onChange={(e) => setQqAuthorizationCode(e.target.value)} /></label>
            </div>
            <p>连接时仅发现集合，选择并保存后才读取日程；新建日程请在手机或 QQ 网页完成，GRC 负责同步显示。</p>
            {accounts.map((account) => <div className="qq-account-remove" key={account.id}><span>{account.email}</span><button className="button button--danger" disabled={syncing} onClick={() => void removeQq(account)}>移除账户</button></div>)}
          </>
        )}
      </Drawer>
      <Drawer
        open={drawer}
        title={form.source === "qq" ? "编辑 QQ 日历事项" : "编辑本地日程"}
        onClose={() => !busy && setDrawer(false)}
        footer={<>
          <button className="button button--secondary" disabled={busy} onClick={() => setDrawer(false)}>取消</button>
          {form.id ? <button className="button button--danger" disabled={busy} onClick={() => {
            const event = events.find((item) => item.id === form.id);
            if (event) void deleteEvent(event);
          }}>删除</button> : null}
          <button className="button" disabled={!form.title.trim() || !form.date || busy || writeCollectionsBusy
            || (form.source === "qq" && !formatQqEventTitle(form.kind, form.title))
            || (!form.allDay && form.endTime <= form.startTime)
            || (form.source === "qq" && (!form.accountId || !form.calendarUrl))}
            onClick={() => void saveEvent()}>
            {busy ? "正在保存…" : "保存修改"}
          </button>
        </>}
      >
        {error ? <ErrorNotice message={error} /> : null}
        <div className="qq-event-editor">
          {form.source === "qq" ? <section className="qq-event-destination" aria-label="保存位置">
            <div className="qq-event-destination__heading">
              <CalendarDays size={18} aria-hidden="true" />
              <div><strong>QQ 日历</strong><small>直接保存到 QQ，支持多设备同步</small></div>
            </div>
            {accounts.length === 0 ? <div className="qq-event-no-account">
              <p>尚未连接 QQ 日历，请先连接账户。</p>
              <button className="button button--secondary" type="button" onClick={() => {
                setDrawer(false);
                setEditingCalendarAccount(null);
                setAccountDrawer(true);
              }}>连接 QQ 日历</button>
            </div> : <div className="qq-event-destination__fields">
              {accounts.length > 1 ? <label className="field field--full">
                <span>QQ 账号</span>
                <select value={form.accountId} disabled={!!form.id} onChange={(event) => chooseQqAccount(event.target.value)}>
                  {accounts.map((account) => <option key={account.id} value={account.id}>{account.email}</option>)}
                </select>
              </label> : <p className="qq-event-current-account">{accounts.find((account) => account.id === form.accountId)?.email ?? accounts[0]?.email}</p>}
              <label className="field field--full"><span>日历集合</span>
                <select value={form.calendarUrl} disabled={!!form.id || writeCollectionsBusy} onChange={(event) => setForm((old) => ({ ...old, calendarUrl: event.target.value }))}>
                  <option value="">{writeCollectionsBusy ? "正在读取集合…" : "请选择日历集合"}</option>
                  {writeCollections.map((item) => <option key={item.calendarUrl} value={item.calendarUrl}>{item.displayName}</option>)}
                </select>
              </label>
              {!writeCollectionsBusy && !form.calendarUrl ? <small className="qq-event-destination__hint">请在「QQ 日历 → 选择日历集合」中启用至少一个集合</small> : null}
            </div>}
          </section> : <p className="qq-event-local-legacy">此项为以前创建的本地日程，修改后仍保存在本地。</p>}

          {form.source === "qq" ? <section className="qq-event-section" aria-label="事项类型">
            <div className="qq-event-section__title"><strong>事项类型</strong><small>待办将自动加入 GRC Todo List（需开启同步待办）</small></div>
            <div className="qq-event-kind-picker" role="group" aria-label="事项类型">
              <button type="button" className={`qq-event-kind ${form.kind === "event" ? "is-selected" : ""}`} aria-pressed={form.kind === "event"} onClick={() => chooseQqKind("event")}>
                <CalendarDays size={17} aria-hidden="true" /><span>普通日程</span>
              </button>
              <button type="button" className={`qq-event-kind ${form.kind === "todo" ? "is-selected" : ""}`} aria-pressed={form.kind === "todo"} onClick={() => chooseQqKind("todo")}>
                <span>⭕ 待办</span>
              </button>
              <button type="button" className={`qq-event-kind ${form.kind === "done" ? "is-selected" : ""}`} aria-pressed={form.kind === "done"} onClick={() => chooseQqKind("done")}>
                <span>✔️ 已完成</span>
              </button>
            </div>
          </section> : null}

          <section className="qq-event-section">
            <div className="form-grid qq-event-main-form">
              <label className="field field--full"><span>{form.kind === "event" ? "日程名称" : "待办名称"}</span>
                <input value={form.title} autoFocus placeholder={form.kind === "event" ? "例如：项目组会议" : "例如：完成建模设计"} maxLength={118}
                  onChange={(event) => setForm((old) => ({ ...old, title: event.target.value }))} />
              </label>
              {form.source === "qq" ? <div className="qq-event-preview field--full" aria-live="polite">
                <span>QQ 日历中显示</span><strong>{formatQqEventTitle(form.kind, form.title) || "（输入事项名称后预览）"}</strong>
              </div> : null}
              <label className="field field--full"><span>日期</span><input type="date" value={form.date} onChange={(event) => setForm((old) => ({ ...old, date: event.target.value }))} /></label>
              {form.source === "qq" ? <label className="qq-event-all-day field--full">
                <span><strong>全天</strong><small>待办默认全天，也可以设定具体时间</small></span>
                <input type="checkbox" checked={form.allDay} onChange={(event) => setForm((old) => ({ ...old, allDay: event.target.checked }))} />
              </label> : null}
              {!form.allDay ? <>
                <label className="field"><span>开始时间</span><input type="time" value={form.startTime} onChange={(event) => setForm((old) => ({ ...old, startTime: event.target.value }))} /></label>
                <label className="field"><span>结束时间</span><input type="time" value={form.endTime} onChange={(event) => setForm((old) => ({ ...old, endTime: event.target.value }))} /></label>
                {form.endTime <= form.startTime ? <small className="qq-event-time-error field--full">结束时间应晚于开始时间</small> : null}
              </> : null}
              {form.source === "local" ? <>
                <label className="field"><span>事项类型</span><select value={form.eventType} onChange={(event) => setForm((old) => ({ ...old, eventType: event.target.value }))}><option value="research">科研</option><option value="course">课程</option><option value="deadline">截止日期</option><option value="personal">个人</option></select></label>
                <label className="field"><span>提醒时间</span><select value={form.reminderMinutes} onChange={(event) => setForm((old) => ({ ...old, reminderMinutes: Number(event.target.value) }))}><option value={0}>准时提醒</option><option value={10}>提前 10 分钟</option><option value={30}>提前 30 分钟</option><option value={60}>提前 1 小时</option><option value={1440}>提前 1 天</option></select></label>
              </> : null}
            </div>
          </section>
          <details className="qq-event-more" key={form.id || "new"} open={Boolean(form.location || form.notes) || undefined}>
            <summary>更多信息 <small>地点、备注（选填）</small></summary>
            <div className="form-grid qq-event-more__body">
              <label className="field field--full"><span>地点</span><input value={form.location} placeholder="可不填" onChange={(event) => setForm((old) => ({ ...old, location: event.target.value }))} /></label>
              <div className="field field--full"><span>备注</span><TextEditor value={form.notes} onChange={(notes) => setForm((old) => ({ ...old, notes }))} placeholder="补充事项说明…" rows={3} /></div>
            </div>
          </details>
        </div>
      </Drawer>
    </div>
  );
}

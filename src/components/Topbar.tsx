import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { useLocation, useNavigate } from "react-router";
import {
  Bell,
  BookOpen,
  CheckCheck,
  FileText,
  FlaskConical,
  FolderOpen,
  ListTodo,
  LoaderCircle,
  Mail,
  Moon,
  NotebookPen,
  Plus,
  Search,
  StickyNote,
  Sun,
  Trophy,
  X,
} from "lucide-react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { command, inTauri } from "../lib/backend";
import {
  PDF_READER_TABS_CHANGED_EVENT,
  readPdfReaderTabs,
  removePdfReaderTab,
  type PdfReaderTabEntry,
} from "../lib/pdfReaderTabs";
import { formatBeijingDateTime } from "../lib/timezone";
import { useUiStore } from "../store/ui";
import type { NotificationItem, SearchEntityType, SearchResult } from "../types";
import { QuickCaptureDrawer } from "./QuickCaptureDrawer";

type SearchGroupDefinition = {
  key: string;
  label: string;
  types: SearchEntityType[];
};

const SEARCH_GROUPS: SearchGroupDefinition[] = [
  { key: "research", label: "科研项目与执行", types: ["project", "task", "experiment", "project_file"] },
  { key: "knowledge", label: "文献与知识", types: ["literature", "pdf_text", "pdf_annotation", "knowledge_card"] },
  { key: "files", label: "个人文件与竞赛", types: ["personal_file", "competition", "competition_file"] },
  { key: "inbox", label: "邮件与快速记录", types: ["mail_message", "quick_capture"] },
];

const SEARCH_TYPE_LABELS: Record<SearchEntityType, string> = {
  project: "科研项目",
  task: "任务",
  experiment: "实验记录",
  project_file: "项目文件",
  literature: "PDF 文献",
  pdf_text: "PDF 全文",
  pdf_annotation: "PDF 批注",
  knowledge_card: "知识卡片",
  personal_file: "个人文件",
  competition: "竞赛项目",
  competition_file: "竞赛文件",
  mail_message: "邮件",
  quick_capture: "快速记录",
};

function SearchResultIcon({ type }: { type: SearchEntityType }) {
  if (type === "project" || type === "experiment") return <FlaskConical size={16} />;
  if (type === "task") return <ListTodo size={16} />;
  if (type === "literature" || type === "pdf_text") return <BookOpen size={16} />;
  if (type === "pdf_annotation" || type === "knowledge_card") return <NotebookPen size={16} />;
  if (type === "competition" || type === "competition_file") return <Trophy size={16} />;
  if (type === "mail_message") return <Mail size={16} />;
  if (type === "quick_capture") return <StickyNote size={16} />;
  if (type === "project_file" || type === "personal_file") return <FolderOpen size={16} />;
  return <FileText size={16} />;
}

export function Topbar() {
  const navigate = useNavigate();
  const location = useLocation();
  const theme = useUiStore((state) => state.theme);
  const setTheme = useUiStore((state) => state.setTheme);
  const quickCaptureOpen = useUiStore((state) => state.quickCaptureOpen);
  const setQuickCaptureOpen = useUiStore((state) => state.setQuickCaptureOpen);
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<SearchResult[]>([]);
  const [notifications, setNotifications] = useState<NotificationItem[]>([]);
  const [notificationOpen, setNotificationOpen] = useState(false);
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState("");
  const [activeSearchIndex, setActiveSearchIndex] = useState(-1);
  const [pdfReaderTabs, setPdfReaderTabs] = useState<PdfReaderTabEntry[]>(readPdfReaderTabs);
  const timer = useRef<number | null>(null);
  const searchRequestRef = useRef(0);
  const searchWrapRef = useRef<HTMLDivElement | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const pdfTabStripRef = useRef<HTMLDivElement | null>(null);

  const pdfReaderLiteratureId = useMemo(() => {
    const match = location.pathname.match(/^\/knowledge\/([^/]+)\/read\/?$/);
    if (!match?.[1]) return null;
    try {
      return decodeURIComponent(match[1]);
    } catch {
      return match[1];
    }
  }, [location.pathname]);

  const pdfReaderReturnTarget = useMemo(() => {
    const state = location.state as { returnTo?: string; returnState?: unknown } | null;
    return {
      path: state?.returnTo || "/knowledge",
      state: state?.returnState,
      label: state?.returnTo?.startsWith("/projects/") ? "项目文件" : "文献库",
    };
  }, [location.state]);

  const loadNotifications = useCallback(async () => {
    if (!inTauri()) return;
    try {
      setNotifications(await command<NotificationItem[]>("notifications_list", { unreadFirst: true, limit: 50 }));
    } catch (error) {
      console.warn("Failed to load notifications", error);
    }
  }, []);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);

  useEffect(() => {
    const refreshTabs = () => setPdfReaderTabs(readPdfReaderTabs());
    refreshTabs();
    window.addEventListener(PDF_READER_TABS_CHANGED_EVENT, refreshTabs);
    const handleStorage = (event: StorageEvent) => {
      if (event.storageArea === localStorage) refreshTabs();
    };
    window.addEventListener("storage", handleStorage);
    return () => {
      window.removeEventListener(PDF_READER_TABS_CHANGED_EVENT, refreshTabs);
      window.removeEventListener("storage", handleStorage);
    };
  }, [pdfReaderLiteratureId]);

  useEffect(() => {
    if (!pdfReaderLiteratureId) return;
    const frame = window.requestAnimationFrame(() => {
      pdfTabStripRef.current
        ?.querySelector<HTMLElement>(".pdf-topbar-tab.is-active")
        ?.scrollIntoView({ block: "nearest", inline: "nearest" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [pdfReaderLiteratureId, pdfReaderTabs.length]);

  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.ctrlKey && event.key.toLowerCase() === "k") {
        event.preventDefault();
        searchInputRef.current?.focus();
        searchInputRef.current?.select();
      }
      if (event.ctrlKey && event.key.toLowerCase() === "n") {
        event.preventDefault();
        setQuickCaptureOpen(true);
      }
      if (event.key === "Escape") {
        setNotificationOpen(false);
        setResults([]);
        setActiveSearchIndex(-1);
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [setQuickCaptureOpen]);

  useEffect(() => {
    const refreshWhenVisible = () => {
      if (globalThis.document.visibilityState === "visible") void loadNotifications();
    };
    refreshWhenVisible();
    window.addEventListener("notifications:changed", refreshWhenVisible);
    globalThis.document.addEventListener("visibilitychange", refreshWhenVisible);
    const interval = window.setInterval(refreshWhenVisible, 60_000);
    return () => {
      window.removeEventListener("notifications:changed", refreshWhenVisible);
      globalThis.document.removeEventListener("visibilitychange", refreshWhenVisible);
      window.clearInterval(interval);
    };
  }, [loadNotifications]);

  useEffect(() => {
    if (notificationOpen) void loadNotifications();
  }, [loadNotifications, notificationOpen]);

  useEffect(() => {
    if (timer.current !== null) window.clearTimeout(timer.current);
    const normalized = query.trim();
    if (!normalized || !inTauri()) {
      searchRequestRef.current += 1;
      setResults([]);
      setSearching(false);
      setSearchError("");
      setActiveSearchIndex(-1);
      return;
    }
    const requestId = ++searchRequestRef.current;
    setSearching(true);
    setSearchError("");
    timer.current = window.setTimeout(() => {
      void command<SearchResult[]>("global_search", { query: normalized, limit: 64 })
        .then((items) => {
          if (requestId !== searchRequestRef.current) return;
          setResults(items);
          setActiveSearchIndex(items.length ? 0 : -1);
        })
        .catch((cause) => {
          if (requestId !== searchRequestRef.current) return;
          setResults([]);
          setActiveSearchIndex(-1);
          setSearchError(cause instanceof Error ? cause.message : String(cause));
        })
        .finally(() => {
          if (requestId === searchRequestRef.current) setSearching(false);
        });
    }, 180);
    return () => {
      if (timer.current !== null) window.clearTimeout(timer.current);
    };
  }, [query]);

  useEffect(() => {
    const closeOnPointerDown = (event: PointerEvent) => {
      if (searchWrapRef.current?.contains(event.target as Node)) return;
      setResults([]);
      setActiveSearchIndex(-1);
    };
    globalThis.document.addEventListener("pointerdown", closeOnPointerDown);
    return () => globalThis.document.removeEventListener("pointerdown", closeOnPointerDown);
  }, []);


  const hasUnread = useMemo(() => notifications.some((item) => !item.read), [notifications]);

  const groupedSearchResults = useMemo(() => SEARCH_GROUPS
    .map((group) => ({
      ...group,
      items: results.filter((item) => group.types.includes(item.entityType)).slice(0, 8),
    }))
    .filter((group) => group.items.length > 0), [results]);

  const visibleSearchResults = useMemo(
    () => groupedSearchResults.flatMap((group) => group.items),
    [groupedSearchResults],
  );

  useEffect(() => {
    if (!visibleSearchResults.length) {
      setActiveSearchIndex(-1);
      return;
    }
    setActiveSearchIndex((current) => Math.min(Math.max(0, current), visibleSearchResults.length - 1));
  }, [visibleSearchResults.length]);

  const openSearchResult = (item: SearchResult) => {
    setResults([]);
    setActiveSearchIndex(-1);
    const searched = query.trim();
    setQuery("");
    let target = item.actionPath;
    if (item.entityType === "pdf_text" && searched) {
      target += `${target.includes("?") ? "&" : "?"}search=${encodeURIComponent(searched)}`;
    }
    navigate(target);
  };

  const handleSearchKeyDown = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === "ArrowDown" && visibleSearchResults.length) {
      event.preventDefault();
      setActiveSearchIndex((current) => (current + 1 + visibleSearchResults.length) % visibleSearchResults.length);
      return;
    }
    if (event.key === "ArrowUp" && visibleSearchResults.length) {
      event.preventDefault();
      setActiveSearchIndex((current) => (current - 1 + visibleSearchResults.length) % visibleSearchResults.length);
      return;
    }
    if (event.key === "Enter" && activeSearchIndex >= 0) {
      const item = visibleSearchResults[activeSearchIndex];
      if (item) {
        event.preventDefault();
        openSearchResult(item);
      }
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      setResults([]);
      setActiveSearchIndex(-1);
      searchInputRef.current?.blur();
    }
  };

  const openNotification = async (item: NotificationItem) => {
    if (!item.read) {
      await command("notification_mark_read", { id: item.id }).catch(() => undefined);
      setNotifications((current) => current.map((entry) => entry.id === item.id ? { ...entry, read: true } : entry));
    }
    setNotificationOpen(false);
    if (item.actionPath) navigate(item.actionPath);
  };

  const markAllRead = async () => {
    try {
      await command("notifications_mark_all_read");
      setNotifications((current) => current.map((item) => ({ ...item, read: true })));
    } catch (cause) {
      console.warn("标记全部已读失败", cause);
    }
  };

  const openPdfReaderTab = (tab: PdfReaderTabEntry) => {
    if (tab.literatureId === pdfReaderLiteratureId) return;
    navigate(`/knowledge/${tab.literatureId}/read`, { state: location.state });
  };

  const closePdfReaderTab = (literatureId: string) => {
    const closingIndex = pdfReaderTabs.findIndex((tab) => tab.literatureId === literatureId);
    if (closingIndex < 0) return;
    const remaining = removePdfReaderTab(literatureId);
    setPdfReaderTabs(remaining);
    if (literatureId !== pdfReaderLiteratureId) return;
    const nextTab = remaining[Math.min(closingIndex, Math.max(0, remaining.length - 1))];
    if (nextTab) {
      navigate(`/knowledge/${nextTab.literatureId}/read`, {
        replace: true,
        state: location.state,
      });
      return;
    }
    navigate(pdfReaderReturnTarget.path, {
      replace: true,
      state: pdfReaderReturnTarget.state,
    });
  };

  const returnFromPdfReader = () => {
    navigate(pdfReaderReturnTarget.path, {
      replace: true,
      state: pdfReaderReturnTarget.state,
    });
  };

  const windowAction = async (action: "minimize" | "toggleMaximize" | "close") => {
    if (!inTauri()) return;
    try {
      const appWindow = getCurrentWindow();
      if (action === "minimize") await appWindow.minimize();
      if (action === "toggleMaximize") await appWindow.toggleMaximize();
      if (action === "close") await appWindow.close();
    } catch (cause) {
      console.warn("窗口操作失败", cause);
    }
  };

  return (
    <>
      <header className={`topbar${pdfReaderLiteratureId ? " topbar--pdf-reader" : ""}`} data-tauri-drag-region>
        {pdfReaderLiteratureId ? (
          <div className="topbar__pdf-tabs" data-tauri-drag-region="false">
            <button
              type="button"
              className="pdf-topbar-home"
              onClick={returnFromPdfReader}
              data-tooltip={`返回${pdfReaderReturnTarget.label}`}
              aria-label={`返回${pdfReaderReturnTarget.label}`}
            >
              <FolderOpen size={16} />
              <span>{pdfReaderReturnTarget.label}</span>
            </button>
            <div ref={pdfTabStripRef} className="pdf-topbar-tab-strip" role="tablist" aria-label="已打开的 PDF">
              {pdfReaderTabs.map((tab) => {
                const active = tab.literatureId === pdfReaderLiteratureId;
                const label = tab.title || tab.fileName;
                return (
                  <div key={tab.literatureId} className={`pdf-topbar-tab${active ? " is-active" : ""}`}>
                    <button
                      type="button"
                      className="pdf-topbar-tab__main"
                      role="tab"
                      aria-selected={active}
                      title={label}
                      onClick={() => openPdfReaderTab(tab)}
                      onAuxClick={(event) => {
                        if (event.button === 1) closePdfReaderTab(tab.literatureId);
                      }}
                    >
                      <FileText size={14} />
                      <span>{label}</span>
                    </button>
                    <button
                      type="button"
                      className="pdf-topbar-tab__close"
                      onClick={() => closePdfReaderTab(tab.literatureId)}
                      data-tooltip={`关闭 ${label}`}
                      aria-label={`关闭 ${label}`}
                    >
                      <X size={13} />
                    </button>
                  </div>
                );
              })}
            </div>
          </div>
        ) : (
          <div ref={searchWrapRef} className="topbar__search" data-tauri-drag-region="false">
          {searching ? <LoaderCircle className="spin" size={17} /> : <Search size={17} />}
          <input
            ref={searchInputRef}
            id="global-search"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={handleSearchKeyDown}
            placeholder="全局搜索…"
            autoComplete="off"
            aria-expanded={Boolean(query.trim())}
            aria-controls="global-search-results"
          />
          {query.trim() ? (
            <div id="global-search-results" className="search-results search-results--global" role="listbox" aria-label="全局搜索结果">
              <header className="search-results__header">
                <span>{searching ? "正在搜索…" : `${visibleSearchResults.length} 个匹配结果`}</span>
                <kbd>Ctrl K</kbd>
              </header>
              {searchError ? <p className="search-results__message search-results__message--error">搜索失败：{searchError}</p> : null}
              {!searching && !searchError && !visibleSearchResults.length ? (
                <p className="search-results__message">没有找到匹配内容。</p>
              ) : null}
              {groupedSearchResults.map((group) => (
                <section className="search-result-group" key={group.key}>
                  <header><strong>{group.label}</strong><span>{group.items.length}</span></header>
                  {group.items.map((item) => {
                    const flatIndex = visibleSearchResults.indexOf(item);
                    return (
                      <button
                        type="button"
                        role="option"
                        aria-selected={flatIndex === activeSearchIndex}
                        className={flatIndex === activeSearchIndex ? "active" : ""}
                        key={`${item.entityType}-${item.entityId}`}
                        onMouseEnter={() => setActiveSearchIndex(flatIndex)}
                        onClick={() => openSearchResult(item)}
                      >
                        <i className="search-result-icon"><SearchResultIcon type={item.entityType} /></i>
                        <span className="search-result-copy">
                          <span className="search-result-title-row"><strong>{item.title}</strong><em>{SEARCH_TYPE_LABELS[item.entityType]}</em></span>
                          <small>{item.subtitle}</small>
                          {item.snippet.trim() && item.snippet.trim() !== item.title.trim() ? <p>{item.snippet}</p> : null}
                        </span>
                      </button>
                    );
                  })}
                </section>
              ))}
            </div>
          ) : null}
          </div>
        )}
        <div className="topbar__tools" data-tauri-drag-region="false">
          {!pdfReaderLiteratureId ? (
            <button className="tool-button" onClick={() => setQuickCaptureOpen(true)}><Plus size={17} /><span>快速记录</span></button>
          ) : null}
          {!pdfReaderLiteratureId ? (
            <div className="notification-wrap">
              <button className="icon-button" data-tooltip="通知" onClick={() => setNotificationOpen((value) => !value)} aria-label="通知">
              <Bell size={18} />{hasUnread ? <i className="notification-dot" /> : null}
            </button>
            {notificationOpen ? (
              <div className="notification-panel">
                <div className="notification-panel__title"><span>通知</span><button type="button" className="icon-button" data-tooltip="全部标记为已读" aria-label="全部标记为已读" disabled={!hasUnread} onClick={() => void markAllRead()}><CheckCheck size={16} /></button></div>
                {notifications.length === 0 ? <p>暂无通知</p> : notifications.map((item) => (
                  <button type="button" key={item.id} className={`notification-entry ${item.read ? "" : "notification--unread"}`} onClick={() => void openNotification(item)}>
                    <strong>{item.title}</strong><span>{item.body}</span><time>{formatBeijingDateTime(item.createdAt)}</time>
                  </button>
                ))}
              </div>
            ) : null}
            </div>
          ) : null}
          <button className="icon-button" data-tooltip={theme === "light" ? "切换为深色模式" : "切换为浅色模式"} onClick={() => setTheme(theme === "light" ? "dark" : "light")} aria-label="切换主题">
            {theme === "light" ? <Moon size={18} /> : <Sun size={18} />}
          </button>
          <span className="window-divider" />
          <button className="window-button" data-tooltip="最小化" aria-label="最小化" onClick={() => void windowAction("minimize")}>—</button>
          <button className="window-button" data-tooltip="最大化或还原" aria-label="最大化或还原" onClick={() => void windowAction("toggleMaximize")}>□</button>
          <button className="window-button window-button--close" data-tooltip="关闭窗口" aria-label="关闭窗口" onClick={() => void windowAction("close")}>×</button>
        </div>
      </header>
      <QuickCaptureDrawer open={quickCaptureOpen} onClose={() => setQuickCaptureOpen(false)} />
    </>
  );
}

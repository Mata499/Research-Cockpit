import { convertFileSrc } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  Bookmark,
  Bug,
  CheckSquare2,
  ChevronLeft,
  ChevronRight,
  Copy,
  ExternalLink,
  FileDown,
  FileSearch,
  FolderOpen,
  Keyboard,
  FileText,
  Maximize2,
  Minimize2,
  Minus,
  MoreHorizontal,
  NotebookPen,
  NotebookTabs,
  Plus,
  RotateCw,
  Save,
  ScanText,
  Search,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { EmptyState } from "../components/EmptyState";
import { ErrorNotice } from "../components/ErrorNotice";
import { FileActionMenu } from "../components/FileActionMenu";
import { PageHeader } from "../components/PageHeader";
import { TransientNotice } from "../components/TransientNotice";
import type {
  PdfEditorAnnotationAction,
  PdfEditorExternalHighlightAction,
  PdfEditorSelection,
  PdfEditorWorkspaceHandle,
} from "../components/PdfEditorWorkspace";
import { PdfThumbnailNavigator } from "../components/PdfThumbnailNavigator";
import { confirmDelete } from "../lib/confirm";
import { rememberPdfReaderTab } from "../lib/pdfReaderTabs";
import { pdfWorkspace } from "../lib/pdfWorkspace";
import type {
  PdfAnnotation,
  PdfAutoOcrProgress,
  PdfBookmark,
  PdfOcrPageLayer,
  PdfReaderDocument,
  PdfReadingState,
  PdfSearchHit,
  PdfSearchProgress,
} from "../types";

type ReaderTab = "search" | "marks";
type ReadingMarkFilter = "all" | "bookmark" | PdfAnnotation["annotationType"];
type AnnotationColorFilter = "all" | "yellow" | "green" | "blue" | "pink";
type AnnotationSort = "page" | "recent" | "type" | "color";
type FitMode = PdfReadingState["fitMode"];
type ViewMode = PdfReadingState["viewMode"];

const SEARCH_RESULT_LIMIT = 200;
const MAX_OCR_PAGE_LAYER_CACHE = 24;
const MAX_BATCH_ANNOTATIONS = 500;
const AUTO_OCR_RETRY_BASE_MS = 2_500;
const AUTO_OCR_RETRY_MAX_MS = 30_000;
const PDF_DEBUG_ENABLED = import.meta.env.DEV;

type PdfDebugStats = {
  currentPage: number;
  renderRange: string;
  canvasCount: number;
  textLayerCount: number;
  annotationLayerCount: number;
  pendingRenderCount: number;
  thumbnailCacheSize: number;
  thumbnailPending: number;
  thumbnailRange: string;
  ocrCacheSize: number;
  ocrPending: number;
  workerStatus: string;
};

const LazyPdfEditorWorkspace = lazy(() => import("../components/PdfEditorWorkspace"));

const ANNOTATION_COLOR_FILTERS: Array<{ value: AnnotationColorFilter; label: string }> = [
  { value: "all", label: "全部颜色" },
  { value: "yellow", label: "黄色" },
  { value: "green", label: "绿色" },
  { value: "blue", label: "蓝色" },
  { value: "pink", label: "粉色" },
];

type NoteDraft = {
  id: string | null;
  pageNumber: number;
  selectedText: string;
  content: string;
  annotationType: PdfAnnotation["annotationType"];
  color: string;
  positionJson: string;
  bookmarked: boolean;
};

type SelectionMenuState = {
  x: number;
  y: number;
  pageNumber: number;
  selectedText: string;
  positionJson: string;
};

type AnnotationMenuState = {
  x: number;
  y: number;
  annotation: PdfAnnotation;
};

function bookmarkMatchesAnnotation(bookmark: PdfBookmark, annotation: PdfAnnotation) {
  if (bookmark.pageNumber !== annotation.pageNumber || !annotation.selectedText.trim()) return false;
  const excerpt = annotation.selectedText.replace(/\s+/g, " ").trim().slice(0, 80);
  return excerpt.length >= 8 && bookmark.label.includes(excerpt);
}

const defaultState = (literatureId: string, totalPages: number): PdfReadingState => ({
  literatureId,
  currentPage: 1,
  totalPages,
  zoom: 1,
  viewMode: "continuous",
  fitMode: "width",
  rotation: 0,
  scrollOffset: 0,
  readStatus: "reading",
  lastOpenedAt: null,
});

const PAGE_MARK_NOTE_PREFIX = "page-mark-note:";

function pageMarkNoteId(bookmarkId: string) {
  return `${PAGE_MARK_NOTE_PREFIX}${bookmarkId}`;
}

function isPageMarkNote(annotation: PdfAnnotation) {
  return annotation.id.startsWith(PAGE_MARK_NOTE_PREFIX);
}

function clampPage(value: number, totalPages: number) {
  return Math.max(1, Math.min(Math.max(1, totalPages), Math.round(value || 1)));
}

export function PdfReaderPage() {
  const { id = "" } = useParams();
  const navigate = useNavigate();
  const location = useLocation();
  const [searchParams] = useSearchParams();
  const pageRef = useRef<HTMLDivElement | null>(null);
  const editorRef = useRef<PdfEditorWorkspaceHandle | null>(null);
  const selectionMenuRef = useRef<HTMLDivElement | null>(null);
  const annotationMenuRef = useRef<HTMLDivElement | null>(null);
  const saveTimer = useRef<number | null>(null);
  const pendingSaveRef = useRef<PdfReadingState | null>(null);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const deepLinkHandledRef = useRef("");
  const mountedRef = useRef(true);
  const loadRequestRef = useRef(0);
  const sideRequestRef = useRef(0);
  const searchRequestRef = useRef(0);
  const activePdfTaskRef = useRef<string | null>(null);
  const autoOcrTaskRef = useRef<string | null>(null);
  const autoOcrStartedForRef = useRef("");
  const autoOcrRetryTimerRef = useRef<number | null>(null);
  const autoOcrRetryAttemptRef = useRef(0);
  const autoOcrLastProcessedRef = useRef(0);
  const externalDeletePendingRef = useRef(false);
  const pdfTaskStatusRef = useRef<PdfSearchProgress["status"] | null>(null);
  const ocrPageCacheRef = useRef(new Map<number, PdfOcrPageLayer | null>());
  const ocrPagePendingRef = useRef(new Map<number, Promise<PdfOcrPageLayer | null>>());
  const ocrCacheGenerationRef = useRef(0);
  const [documentInfo, setDocumentInfo] = useState<PdfReaderDocument | null>(null);
  const [reading, setReading] = useState<PdfReadingState | null>(null);
  const [bookmarks, setBookmarks] = useState<PdfBookmark[]>([]);
  const [annotations, setAnnotations] = useState<PdfAnnotation[]>([]);
  const [pdfSourceRevision, setPdfSourceRevision] = useState(0);
  const [tab, setTab] = useState<ReaderTab>(() => {
    const stored = localStorage.getItem("pdf-reader-side-tab");
    return stored === "search" ? "search" : "marks";
  });
  const [sideOpen, setSideOpen] = useState(() => {
    const storedOpen = localStorage.getItem("pdf-reader-side-open") === "true";
    return storedOpen && localStorage.getItem("pdf-reader-side-tab") !== "thumbnails";
  });
  const [thumbnailOpen, setThumbnailOpen] = useState(() => (
    localStorage.getItem("pdf-reader-thumbnail-open") === "true"
    || (
      localStorage.getItem("pdf-reader-side-open") === "true"
      && localStorage.getItem("pdf-reader-side-tab") === "thumbnails"
    )
  ));
  const [query, setQuery] = useState("");
  const [searchHits, setSearchHits] = useState<PdfSearchHit[]>([]);
  const [searching, setSearching] = useState(false);
  const [searchTaskId, setSearchTaskId] = useState<string | null>(null);
  const [searchProgress, setSearchProgress] = useState(0);
  const [searchMessage, setSearchMessage] = useState("");
  const [ocrIndexing, setOcrIndexing] = useState(false);
  const [autoOcrRunning, setAutoOcrRunning] = useState(false);
  const [autoOcrProgress, setAutoOcrProgress] = useState(0);
  const [autoOcrMessage, setAutoOcrMessage] = useState("");
  const [ocrLayerRevision, setOcrLayerRevision] = useState(0);
  const [selectionMenu, setSelectionMenu] = useState<SelectionMenuState | null>(null);
  const [annotationMenu, setAnnotationMenu] = useState<AnnotationMenuState | null>(null);
  const [selectionSaving, setSelectionSaving] = useState(false);
  const [annotationSaving, setAnnotationSaving] = useState(false);
  const [activeSearchPage, setActiveSearchPage] = useState<number | null>(null);
  const [searchedQuery, setSearchedQuery] = useState("");
  const [editorLoading, setEditorLoading] = useState(false);
  const [pageDraft, setPageDraft] = useState("1");
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [fullscreen, setFullscreen] = useState(false);
  const [noteDraft, setNoteDraft] = useState<NoteDraft | null>(null);
  const [markFilter, setMarkFilter] = useState<ReadingMarkFilter>("all");
  const [annotationColorFilter, setAnnotationColorFilter] = useState<AnnotationColorFilter>("all");
  const [annotationSort, setAnnotationSort] = useState<AnnotationSort>("page");
  const [activeAnnotationId, setActiveAnnotationId] = useState<string | null>(null);
  const [activeBookmarkId, setActiveBookmarkId] = useState<string | null>(null);
  const [selectedAnnotationIds, setSelectedAnnotationIds] = useState<string[]>([]);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [readerMenuAnchor, setReaderMenuAnchor] = useState<HTMLElement | null>(null);
  const [debugOpen, setDebugOpen] = useState(false);
  const [debugStats, setDebugStats] = useState<PdfDebugStats | null>(null);

  const loadSideData = useCallback(async (literatureId: string) => {
    const requestId = ++sideRequestRef.current;
    const { bookmarks: bookmarkItems, annotations: annotationItems } = await pdfWorkspace.loadMarks(literatureId);
    if (!mountedRef.current || requestId !== sideRequestRef.current) return;
    setBookmarks(bookmarkItems);
    setAnnotations(annotationItems);
    const existingIds = new Set(annotationItems.map((annotation) => annotation.id));
    setSelectedAnnotationIds((current) => current.filter((annotationId) => existingIds.has(annotationId)));
  }, []);

  const loadOcrPageLayer = useCallback(async (pageNumber: number) => {
    if (!id) return null;
    const literatureId = id;
    const generation = ocrCacheGenerationRef.current;
    const cached = ocrPageCacheRef.current.get(pageNumber);
    if (ocrPageCacheRef.current.has(pageNumber)) {
      ocrPageCacheRef.current.delete(pageNumber);
      ocrPageCacheRef.current.set(pageNumber, cached ?? null);
      return cached ?? null;
    }
    const pending = ocrPagePendingRef.current.get(pageNumber);
    if (pending) return pending;
    const request = pdfWorkspace.loadOcrPage(literatureId, pageNumber)
      .then((layer) => {
        if (ocrCacheGenerationRef.current !== generation) return null;
        ocrPageCacheRef.current.set(pageNumber, layer);
        while (ocrPageCacheRef.current.size > MAX_OCR_PAGE_LAYER_CACHE) {
          const oldest = ocrPageCacheRef.current.keys().next().value as number | undefined;
          if (oldest === undefined) break;
          ocrPageCacheRef.current.delete(oldest);
        }
        return layer;
      })
      .finally(() => {
        if (ocrCacheGenerationRef.current === generation) {
          ocrPagePendingRef.current.delete(pageNumber);
        }
      });
    ocrPagePendingRef.current.set(pageNumber, request);
    return request;
  }, [id]);

  useEffect(() => {
    ocrCacheGenerationRef.current += 1;
    ocrPageCacheRef.current.clear();
    ocrPagePendingRef.current.clear();
  }, [id, ocrLayerRevision]);

  useEffect(() => {
    deepLinkHandledRef.current = "";
  }, [id]);

  useEffect(() => {
    if (!documentInfo) return;
    rememberPdfReaderTab({
      literatureId: documentInfo.literatureId,
      title: documentInfo.title,
      fileName: documentInfo.fileName,
    });
  }, [documentInfo]);

  const load = useCallback(async () => {
    if (!id) return;
    const requestId = ++loadRequestRef.current;
    setLoading(true);
    setError("");
    try {
      const snapshot = await pdfWorkspace.open(id);
      const info = snapshot.document;
      const state = snapshot.readingState ?? defaultState(id, info.totalPages);
      if (!mountedRef.current || requestId !== loadRequestRef.current) return;
      const currentPage = clampPage(state.currentPage, info.totalPages);
      setDocumentInfo(info);
      setReading({
        ...state,
        totalPages: info.totalPages,
        currentPage,
      });
      setPageDraft(String(currentPage));
      setBookmarks(snapshot.bookmarks);
      setAnnotations(snapshot.annotations);
      const existingIds = new Set(snapshot.annotations.map((annotation) => annotation.id));
      setSelectedAnnotationIds((current) => current.filter((annotationId) => existingIds.has(annotationId)));
    } catch (cause) {
      if (mountedRef.current && requestId === loadRequestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (mountedRef.current && requestId === loadRequestRef.current) setLoading(false);
    }
  }, [id]);

  useEffect(() => {
    mountedRef.current = true;
    void load();
    return () => {
      mountedRef.current = false;
      loadRequestRef.current += 1;
      sideRequestRef.current += 1;
      searchRequestRef.current += 1;
    };
  }, [load]);

  useEffect(() => {
    localStorage.setItem("pdf-reader-side-open", String(sideOpen));
    localStorage.setItem("pdf-reader-side-tab", tab);
    if (sideOpen && tab === "search") {
      const frame = window.requestAnimationFrame(() => searchInputRef.current?.focus());
      return () => window.cancelAnimationFrame(frame);
    }
  }, [sideOpen, tab]);

  useEffect(() => {
    localStorage.setItem("pdf-reader-thumbnail-open", String(thumbnailOpen));
  }, [thumbnailOpen]);


  useEffect(() => {
    if (!PDF_DEBUG_ENABLED) return;
    const toggle = (event: KeyboardEvent) => {
      if (event.ctrlKey && event.shiftKey && event.key.toLowerCase() === "d") {
        event.preventDefault();
        setDebugOpen((current) => !current);
      }
    };
    globalThis.addEventListener("keydown", toggle);
    return () => globalThis.removeEventListener("keydown", toggle);
  }, []);

  useEffect(() => {
    if (!PDF_DEBUG_ENABLED || !debugOpen) {
      setDebugStats(null);
      return;
    }
    const update = () => {
      const root = pageRef.current;
      const editor = root?.querySelector<HTMLElement>(".pdf-editor-scroll");
      const thumbnail = root?.querySelector<HTMLElement>(".pdf-thumbnail-navigator");
      setDebugStats({
        currentPage: reading?.currentPage ?? 1,
        renderRange: editor?.dataset.renderRange ?? "-",
        canvasCount: root?.querySelectorAll(".pdf-editor-page canvas").length ?? 0,
        textLayerCount: root?.querySelectorAll(".pdf-editor-text-layer").length ?? 0,
        annotationLayerCount: root?.querySelectorAll(".pdf-editor-annotation-layer").length ?? 0,
        pendingRenderCount: root?.querySelectorAll(".pdf-editor-page-loading").length ?? 0,
        thumbnailCacheSize: Number(thumbnail?.dataset.thumbnailCacheSize ?? 0),
        thumbnailPending: Number(thumbnail?.dataset.thumbnailPending ?? 0),
        thumbnailRange: thumbnail?.dataset.thumbnailRange ?? "-",
        ocrCacheSize: ocrPageCacheRef.current.size,
        ocrPending: ocrPagePendingRef.current.size,
        workerStatus: editor?.dataset.workerStatus ?? (editorLoading ? "loading" : "idle"),
      });
    };
    update();
    const timer = globalThis.setInterval(update, 500);
    return () => globalThis.clearInterval(timer);
  }, [debugOpen, editorLoading, reading?.currentPage, thumbnailOpen]);

  useEffect(() => {
    const listener = () => setFullscreen(Boolean(globalThis.document.fullscreenElement));
    globalThis.document.addEventListener("fullscreenchange", listener);
    return () => globalThis.document.removeEventListener("fullscreenchange", listener);
  }, []);


  useEffect(() => {
    if (!selectionMenu && !annotationMenu) return;
    const close = () => {
      setSelectionMenu(null);
      setAnnotationMenu(null);
    };
    const closeOnPointer = (event: PointerEvent) => {
      const target = event.target as Node;
      if (selectionMenuRef.current?.contains(target) || annotationMenuRef.current?.contains(target)) return;
      close();
    };
    const closeOnEscape = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    globalThis.document.addEventListener("pointerdown", closeOnPointer);
    globalThis.document.addEventListener("keydown", closeOnEscape);
    globalThis.addEventListener("blur", close);
    return () => {
      globalThis.document.removeEventListener("pointerdown", closeOnPointer);
      globalThis.document.removeEventListener("keydown", closeOnEscape);
      globalThis.removeEventListener("blur", close);
    };
  }, [annotationMenu, selectionMenu]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<PdfSearchProgress>("pdf-search-progress", ({ payload }) => {
      if (disposed || payload.taskId !== activePdfTaskRef.current) return;
      pdfTaskStatusRef.current = payload.status;
      const total = Math.max(1, payload.totalPages);
      setSearchProgress(Math.max(0, Math.min(100, Math.round((payload.currentPage / total) * 100))));
      setSearchMessage(payload.message);
      if (payload.hits.length) {
        setSearchHits((current) => {
          const merged = new Map(current.map((hit) => [hit.pageNumber, hit]));
          for (const hit of payload.hits) merged.set(hit.pageNumber, hit);
          return Array.from(merged.values())
            .sort((left, right) => left.pageNumber - right.pageNumber)
            .slice(0, SEARCH_RESULT_LIMIT);
        });
      }
      if (payload.status !== "running") {
        setSearching(false);
        setOcrIndexing(false);
      }
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const readingCurrentPageRef = useRef<number | null>(null);
  readingCurrentPageRef.current = reading?.currentPage ?? null;

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<PdfAutoOcrProgress>("pdf-auto-ocr-progress", ({ payload }) => {
      if (disposed || payload.taskId !== autoOcrTaskRef.current) return;
      const total = Math.max(1, payload.totalPages);
      setAutoOcrProgress(
        Math.max(0, Math.min(100, Math.round((payload.processedPages / total) * 100))),
      );
      setAutoOcrMessage(payload.message);
      if (payload.pageSource === "ocr" && payload.pageNumber === readingCurrentPageRef.current) {
        setOcrLayerRevision((value) => value + 1);
      }
      if (payload.status !== "running") {
        setAutoOcrRunning(false);
      }
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    if (!id || !documentInfo?.ocrReady || reading?.literatureId !== id) return;
    if (autoOcrStartedForRef.current === id) return;
    let disposed = false;
    let completed = false;

    const clearRetryTimer = () => {
      if (autoOcrRetryTimerRef.current !== null) {
        window.clearTimeout(autoOcrRetryTimerRef.current);
        autoOcrRetryTimerRef.current = null;
      }
    };

    const retryDelay = () => Math.min(
      AUTO_OCR_RETRY_MAX_MS,
      AUTO_OCR_RETRY_BASE_MS * 2 ** Math.min(autoOcrRetryAttemptRef.current, 4),
    );

    const scheduleRetry = (message: string, delayOverride?: number) => {
      if (disposed || completed) return;
      clearRetryTimer();
      autoOcrStartedForRef.current = "";
      setAutoOcrRunning(false);
      const delay = delayOverride ?? retryDelay();
      autoOcrRetryAttemptRef.current += 1;
      setAutoOcrMessage(`${message} · ${Math.max(1, Math.ceil(delay / 1000))} 秒后自动重试`);
      autoOcrRetryTimerRef.current = window.setTimeout(() => {
        autoOcrRetryTimerRef.current = null;
        void runAutoOcr();
      }, delay);
    };

    const runAutoOcr = async () => {
      if (disposed || completed || autoOcrTaskRef.current) return;
      if (activePdfTaskRef.current) {
        scheduleRetry("自动 OCR 正在等待当前 PDF 任务完成", AUTO_OCR_RETRY_BASE_MS);
        return;
      }
      clearRetryTimer();
      autoOcrStartedForRef.current = id;
      const taskId = crypto.randomUUID();
      autoOcrTaskRef.current = taskId;
      setAutoOcrRunning(true);
      setAutoOcrMessage("正在自动检查页面文字层…");
      try {
        const summary = await pdfWorkspace.autoIndexOcr(id, taskId, reading.currentPage);
        if (disposed) return;
        const refreshed = await pdfWorkspace.refresh(id);
        if (disposed) return;
        setDocumentInfo(refreshed);
        setOcrLayerRevision((value) => value + 1);
        setAutoOcrProgress(
          Math.round((summary.processedPages / Math.max(1, summary.totalPages)) * 100),
        );

        if (summary.processedPages > autoOcrLastProcessedRef.current) {
          autoOcrLastProcessedRef.current = summary.processedPages;
          autoOcrRetryAttemptRef.current = 0;
        }
        if (summary.complete) {
          completed = true;
          clearRetryTimer();
          autoOcrRetryAttemptRef.current = 0;
          setAutoOcrMessage(
            summary.ocrPages > 0
              ? `自动文字层完成 · OCR 补全 ${summary.ocrPages} 页`
              : "自动文字层完成 · 全部页面使用原生文字",
          );
        } else {
          scheduleRetry(
            `自动文字层 ${summary.processedPages}/${summary.totalPages} 页 · ${summary.failedPages} 页待重试`,
          );
        }
      } catch (cause) {
        if (disposed) return;
        const message = cause instanceof Error ? cause.message : String(cause);
        if (message.includes("PDF 自动文字层正在运行")) {
          scheduleRetry("自动 OCR 队列繁忙，稍后继续", AUTO_OCR_RETRY_BASE_MS);
          return;
        }
        scheduleRetry(`自动 OCR 未完成：${message}`);
      } finally {
        if (autoOcrTaskRef.current === taskId) {
          autoOcrTaskRef.current = null;
          if (!disposed) setAutoOcrRunning(false);
        }
      }
    };

    const retryWhenVisible = () => {
      if (disposed || completed || document.visibilityState === "hidden" || autoOcrTaskRef.current) return;
      if (autoOcrStartedForRef.current === id && autoOcrRetryTimerRef.current === null) return;
      clearRetryTimer();
      autoOcrRetryAttemptRef.current = 0;
      void runAutoOcr();
    };

    void runAutoOcr();
    window.addEventListener("focus", retryWhenVisible);
    document.addEventListener("visibilitychange", retryWhenVisible);
    return () => {
      disposed = true;
      clearRetryTimer();
      window.removeEventListener("focus", retryWhenVisible);
      document.removeEventListener("visibilitychange", retryWhenVisible);
    };
  }, [documentInfo?.ocrReady, documentInfo?.literatureId, id, reading?.literatureId]);

  useEffect(() => () => {
    if (saveTimer.current !== null) {
      window.clearTimeout(saveTimer.current);
      saveTimer.current = null;
    }
    const pending = pendingSaveRef.current;
    pendingSaveRef.current = null;
    if (pending) void pdfWorkspace.saveReadingState(pending).catch(() => undefined);

    const taskId = activePdfTaskRef.current;
    if (taskId) void pdfWorkspace.cancelTask(taskId).catch(() => undefined);
    activePdfTaskRef.current = null;
    const autoOcrTaskId = autoOcrTaskRef.current;
    if (autoOcrTaskId) void pdfWorkspace.cancelTask(autoOcrTaskId).catch(() => undefined);
    // A superseded search/OCR task never reaches its own finally block, so reset
    // the flags here or the search box stays disabled for the next document.
    setSearching(false);
    setOcrIndexing(false);
    setSearchTaskId(null);
    setSearchProgress(0);
    setSearchMessage("");
    autoOcrTaskRef.current = null;
    autoOcrStartedForRef.current = "";
    if (autoOcrRetryTimerRef.current !== null) {
      window.clearTimeout(autoOcrRetryTimerRef.current);
      autoOcrRetryTimerRef.current = null;
    }
    autoOcrRetryAttemptRef.current = 0;
    autoOcrLastProcessedRef.current = 0;
    setAutoOcrRunning(false);
    setAutoOcrProgress(0);
    setAutoOcrMessage("");
    if (id) void pdfWorkspace.close(id).catch(() => undefined);
  }, [id]);

  const persistState = useCallback(async (next: PdfReadingState) => {
    await pdfWorkspace.saveReadingState(next);
  }, []);

  const updateReading = useCallback(
    (updater: (current: PdfReadingState) => PdfReadingState) => {
      setReading((current) => {
        if (!current) return current;
        const next = updater(current);
        pendingSaveRef.current = next;
        if (saveTimer.current !== null) window.clearTimeout(saveTimer.current);
        saveTimer.current = window.setTimeout(() => {
          pendingSaveRef.current = null;
          void persistState(next).catch((cause) => {
            if (mountedRef.current) {
              setError(cause instanceof Error ? cause.message : String(cause));
            }
          });
        }, 350);
        return next;
      });
    },
    [persistState],
  );

  useEffect(
    () => () => {
      if (saveTimer.current !== null) window.clearTimeout(saveTimer.current);
      // Flush the debounced reading state so the last position is never lost.
      const pending = pendingSaveRef.current;
      pendingSaveRef.current = null;
      if (pending) void persistState(pending).catch(() => undefined);
    },
    [persistState],
  );

  const viewerBaseUrl = useMemo(
    () => {
      if (!documentInfo) return "";
      const source = convertFileSrc(documentInfo.absolutePath);
      return `${source}${source.includes("?") ? "&" : "?"}revision=${pdfSourceRevision}`;
    },
    [documentInfo?.absolutePath, pdfSourceRevision],
  );


  useEffect(() => {
    if (reading) setPageDraft(String(reading.currentPage));
  }, [reading?.currentPage]);

  const regularAnnotations = useMemo(
    () => annotations.filter((annotation) => !isPageMarkNote(annotation)),
    [annotations],
  );

  const annotationById = useMemo(
    () => new Map(annotations.map((annotation) => [annotation.id, annotation])),
    [annotations],
  );

  const legacyPageNoteByBookmarkId = useMemo(() => {
    const result = new Map<string, PdfAnnotation>();
    for (const bookmark of bookmarks) {
      const note = annotationById.get(pageMarkNoteId(bookmark.id));
      if (note) result.set(bookmark.id, note);
    }
    return result;
  }, [annotationById, bookmarks]);

  const bookmarkRelations = useMemo(() => {
    const byAnnotationId = new Map<string, PdfBookmark>();
    const usedBookmarkIds = new Set<string>();
    const bookmarkByPage = new Map<number, PdfBookmark>();
    for (const bookmark of bookmarks) bookmarkByPage.set(bookmark.pageNumber, bookmark);
    for (const annotation of regularAnnotations) {
      if (annotation.bookmarked) continue;
      const bookmark = bookmarkByPage.get(annotation.pageNumber);
      if (!bookmark || usedBookmarkIds.has(bookmark.id) || !bookmarkMatchesAnnotation(bookmark, annotation)) continue;
      byAnnotationId.set(annotation.id, bookmark);
      usedBookmarkIds.add(bookmark.id);
    }
    return { byAnnotationId, usedBookmarkIds };
  }, [bookmarks, regularAnnotations]);

  const standaloneBookmarks = useMemo(
    () => bookmarks.filter((bookmark) => !bookmarkRelations.usedBookmarkIds.has(bookmark.id)),
    [bookmarkRelations.usedBookmarkIds, bookmarks],
  );

  const currentPageBookmark = reading
    ? standaloneBookmarks.find((bookmark) => bookmark.pageNumber === reading.currentPage) ?? null
    : null;
  const currentPageBookmarkAnnotation = reading
    ? regularAnnotations.find((annotation) => (
        annotation.pageNumber === reading.currentPage
        && (annotation.bookmarked || bookmarkRelations.byAnnotationId.has(annotation.id))
      )) ?? null
    : null;
  const currentBookmarked = Boolean(currentPageBookmark || currentPageBookmarkAnnotation);

  const filteredAnnotations = useMemo(() => {
    return regularAnnotations.filter((annotation) => {
      if (markFilter === "bookmark" && !annotation.bookmarked && !bookmarkRelations.byAnnotationId.has(annotation.id)) return false;
      if (markFilter !== "all" && markFilter !== "bookmark" && annotation.annotationType !== markFilter) return false;
      if (annotationColorFilter !== "all") {
        if (annotation.annotationType !== "highlight" || annotation.color !== annotationColorFilter) return false;
      }
      return true;
    });
  }, [annotationColorFilter, bookmarkRelations.byAnnotationId, markFilter, regularAnnotations]);

  const filteredBookmarks = useMemo(() => {
    if (annotationColorFilter !== "all") return [];
    if (markFilter !== "all" && markFilter !== "bookmark") return [];
    return standaloneBookmarks;
  }, [annotationColorFilter, markFilter, standaloneBookmarks]);

  const filteredMarks = useMemo(() => {
    const items = [
      ...filteredBookmarks.map((bookmark) => ({
        kind: "bookmark" as const,
        id: bookmark.id,
        pageNumber: bookmark.pageNumber,
        createdAt: bookmark.createdAt,
        updatedAt: legacyPageNoteByBookmarkId.get(bookmark.id)?.updatedAt ?? bookmark.createdAt,
        color: "",
        bookmark,
        legacyNote: legacyPageNoteByBookmarkId.get(bookmark.id) ?? null,
      })),
      ...filteredAnnotations.map((annotation) => {
        const relatedBookmark = bookmarkRelations.byAnnotationId.get(annotation.id) ?? null;
        return {
          kind: "annotation" as const,
          id: annotation.id,
          pageNumber: annotation.pageNumber,
          createdAt: annotation.createdAt,
          updatedAt: annotation.updatedAt,
          color: annotation.annotationType === "highlight" ? annotation.color : "",
          annotation,
          relatedBookmark,
          legacyNote: relatedBookmark
            ? legacyPageNoteByBookmarkId.get(relatedBookmark.id) ?? null
            : null,
        };
      }),
    ];
    return items.sort((left, right) => {
      if (annotationSort === "recent") {
        return right.updatedAt.localeCompare(left.updatedAt) || right.pageNumber - left.pageNumber;
      }
      if (annotationSort === "type") {
        const leftType = left.kind === "bookmark" ? "bookmark" : left.annotation.annotationType;
        const rightType = right.kind === "bookmark" ? "bookmark" : right.annotation.annotationType;
        return leftType.localeCompare(rightType) || left.pageNumber - right.pageNumber;
      }
      if (annotationSort === "color") {
        return left.color.localeCompare(right.color) || left.pageNumber - right.pageNumber;
      }
      return left.pageNumber - right.pageNumber || left.createdAt.localeCompare(right.createdAt);
    });
  }, [
    annotationSort,
    bookmarkRelations.byAnnotationId,
    filteredAnnotations,
    filteredBookmarks,
    legacyPageNoteByBookmarkId,
  ]);

  const selectedAnnotationSet = useMemo(
    () => new Set(selectedAnnotationIds),
    [selectedAnnotationIds],
  );

  const selectedAnnotations = useMemo(
    () => regularAnnotations.filter((annotation) => selectedAnnotationSet.has(annotation.id)),
    [regularAnnotations, selectedAnnotationSet],
  );

  const saveSelectedText = async (color = "yellow") => {
    if (!documentInfo || !selectionMenu || selectionSaving) return;
    setSelectionSaving(true);
    setError("");
    try {
      await pdfWorkspace.saveAnnotation({
        id: null,
        literatureId: documentInfo.literatureId,
        pageNumber: selectionMenu.pageNumber,
        annotationType: "highlight",
        selectedText: selectionMenu.selectedText,
        content: "",
        color,
        positionJson: selectionMenu.positionJson,
      });
      await loadSideData(documentInfo.literatureId);
      setSelectionMenu(null);
      globalThis.getSelection()?.removeAllRanges();
      setNotice("所选文字已高亮，并写入原始 PDF。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSelectionSaving(false);
    }
  };

  const returnFromReader = () => {
    const state = location.state as { returnTo?: string; returnState?: unknown } | null;
    if (state?.returnTo) {
      navigate(state.returnTo, { replace: true, state: state.returnState });
      return;
    }
    navigate("/knowledge", { replace: true });
  };

  const toggleSide = (nextTab: ReaderTab) => {
    if (sideOpen && tab === nextTab) {
      setSideOpen(false);
      return;
    }
    setTab(nextTab);
    setSideOpen(true);
  };

  const goToPage = useCallback((pageNumber: number) => {
    if (!reading) return;
    const nextPage = clampPage(pageNumber, reading.totalPages);
    setPageDraft(String(nextPage));
    updateReading((current) => ({
      ...current,
      currentPage: nextPage,
    }));
    editorRef.current?.scrollToPage(nextPage);
  }, [reading, updateReading]);

  const focusBookmark = useCallback((bookmark: PdfBookmark) => {
    setActiveBookmarkId(bookmark.id);
    setActiveAnnotationId(null);
    setActiveSearchPage(null);

    const relatedAnnotation = regularAnnotations.find(
      (annotation) => bookmarkRelations.byAnnotationId.get(annotation.id)?.id === bookmark.id,
    );
    if (relatedAnnotation && reading) {
      const nextPage = clampPage(bookmark.pageNumber, reading.totalPages);
      setPageDraft(String(nextPage));
      updateReading((current) => ({ ...current, currentPage: nextPage }));
      window.requestAnimationFrame(() => {
        editorRef.current?.focusAnnotation(relatedAnnotation.id, nextPage);
      });
      return;
    }

    goToPage(bookmark.pageNumber);
    window.requestAnimationFrame(() => editorRef.current?.focusPage(bookmark.pageNumber));
  }, [bookmarkRelations.byAnnotationId, goToPage, reading, regularAnnotations, updateReading]);

  const focusThumbnailPage = useCallback((pageNumber: number) => {
    setActiveBookmarkId(null);
    setActiveAnnotationId(null);
    setActiveSearchPage(null);
    goToPage(pageNumber);
    window.requestAnimationFrame(() => editorRef.current?.focusPage(pageNumber));
  }, [goToPage]);

  const renderThumbnail = useCallback(
    (pageNumber: number, width: number) => editorRef.current?.renderThumbnail(pageNumber, width) ?? Promise.resolve(null),
    [],
  );

  const focusAnnotation = useCallback((annotation: PdfAnnotation) => {
    if (!reading) return;
    setActiveAnnotationId(annotation.id);
    setActiveBookmarkId(null);
    setActiveSearchPage(null);
    const nextPage = clampPage(annotation.pageNumber, reading.totalPages);
    setPageDraft(String(nextPage));
    updateReading((current) => ({ ...current, currentPage: nextPage }));
    window.requestAnimationFrame(() => {
      editorRef.current?.focusAnnotation(annotation.id, nextPage);
    });
  }, [reading, updateReading]);

  const goToSearchHit = useCallback((hit: PdfSearchHit) => {
    setActiveBookmarkId(null);
    setActiveAnnotationId(null);
    setActiveSearchPage(hit.pageNumber);
    goToPage(hit.pageNumber);
  }, [goToPage]);

  const handleEditorPageChange = useCallback((pageNumber: number, scrollOffset: number) => {
    setReading((current) => {
      if (!current) return current;
      const nextPage = clampPage(pageNumber, current.totalPages);
      if (current.currentPage === nextPage && Math.abs(current.scrollOffset - scrollOffset) < 1) {
        return current;
      }
      const next = { ...current, currentPage: nextPage, scrollOffset };
      pendingSaveRef.current = next;
      if (saveTimer.current !== null) window.clearTimeout(saveTimer.current);
      saveTimer.current = window.setTimeout(() => {
        pendingSaveRef.current = null;
        void persistState(next).catch((cause) => {
          if (mountedRef.current) setError(cause instanceof Error ? cause.message : String(cause));
        });
      }, 350);
      return next;
    });
  }, [persistState]);

  const handleEditorSelection = useCallback((selection: PdfEditorSelection) => {
    setAnnotationMenu(null);
    setSelectionMenu({
      ...selection,
      x: Math.max(12, Math.min(selection.x, globalThis.innerWidth - 292)),
      y: Math.max(12, Math.min(selection.y, globalThis.innerHeight - 255)),
    });
  }, []);

  const handleEditorAnnotation = useCallback((action: PdfEditorAnnotationAction) => {
    setSelectionMenu(null);
    setAnnotationMenu({
      ...action,
      x: Math.max(12, Math.min(action.x, globalThis.innerWidth - 292)),
      y: Math.max(12, Math.min(action.y, globalThis.innerHeight - 285)),
    });
    globalThis.getSelection()?.removeAllRanges();
    // The annotation is already visible because the user clicked it in the PDF.
    // Re-focusing here would move the document and destroy the current reading position.
  }, []);

  const handleExternalHighlight = useCallback(async (action: PdfEditorExternalHighlightAction) => {
    if (!documentInfo || externalDeletePendingRef.current) return;
    if (!(await confirmDelete(
      `确定删除第 ${action.pageNumber} 页由福昕、Acrobat 或其他软件创建的高亮吗？原始 PDF 会被直接更新。`,
    ))) return;
    externalDeletePendingRef.current = true;
    setSaving(true);
    setError("");
    try {
      await pdfWorkspace.deleteExternalHighlight(
        documentInfo.literatureId,
        action.pageNumber,
        action.annotationId,
      );
      setPdfSourceRevision((current) => current + 1);
      setNotice("外部高亮已从原始 PDF 中删除。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      externalDeletePendingRef.current = false;
      setSaving(false);
    }
  }, [documentInfo]);

  const commitPageDraft = () => {
    const trimmed = pageDraft.trim();
    if (!trimmed) {
      setPageDraft(String(reading?.currentPage ?? 1));
      return;
    }
    const parsed = Number(trimmed);
    if (!Number.isFinite(parsed)) {
      setPageDraft(String(reading?.currentPage ?? 1));
      return;
    }
    goToPage(parsed);
  };

  const changeZoom = useCallback((delta: number) => {
    updateReading((current) => ({
      ...current,
      zoom: Math.max(0.25, Math.min(5, Number((current.zoom + delta).toFixed(2)))),
      fitMode: "custom",
    }));
  }, [updateReading]);

  const setFitMode = (fitMode: FitMode) => {
    updateReading((current) => ({ ...current, fitMode }));
  };

  const setViewMode = (viewMode: ViewMode) => {
    updateReading((current) => ({ ...current, viewMode }));
  };

  const rotate = () => {
    updateReading((current) => ({
      ...current,
      rotation: ((current.rotation + 90) % 360) as PdfReadingState["rotation"],
    }));
  };

  const cancelPdfTask = async () => {
    const taskId = activePdfTaskRef.current;
    if (!taskId) return;
    setSearchMessage("正在安全取消当前 PDF 任务…");
    try {
      await pdfWorkspace.cancelTask(taskId);
    } catch (cause) {
      if (mountedRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const searchPdf = async () => {
    const normalizedQuery = query.trim();
    if (!documentInfo || normalizedQuery.length < 2 || searching || ocrIndexing) return;
    if (!documentInfo.hasTextLayer && documentInfo.indexSource !== "ocr") {
      setNotice(
        autoOcrRunning
          ? "自动 OCR 正在后台建立页面文字层，请稍后再搜索。原 PDF 不会被修改。"
          : "扫描页尚未建立文字层；自动 OCR 会在打开 PDF 后补全，也可以手动重试。",
      );
      return;
    }
    const requestId = ++searchRequestRef.current;
    const taskId = crypto.randomUUID();
    activePdfTaskRef.current = taskId;
    pdfTaskStatusRef.current = "running";
    setSearchTaskId(taskId);
    setSearchHits([]);
    setActiveSearchPage(null);
    setSearchedQuery(normalizedQuery);
    setSearching(true);
    setSearchProgress(0);
    setSearchMessage(documentInfo.indexComplete ? "正在搜索已有索引…" : "正在按页建立搜索索引…");
    setError("");
    try {
      const hits = await pdfWorkspace.search(
        documentInfo.literatureId,
        normalizedQuery,
        SEARCH_RESULT_LIMIT,
        taskId,
      );
      if (!mountedRef.current || requestId !== searchRequestRef.current) return;
      setSearchHits(hits.slice(0, SEARCH_RESULT_LIMIT));
      const terminalStatus = pdfTaskStatusRef.current as PdfSearchProgress["status"] | null;
      if (terminalStatus === "cancelled") {
        setNotice("PDF 搜索已取消，已经完成的页面索引会继续保留。");
      } else if (!hits.length) {
        setNotice("没有找到匹配内容。");
      }
      const refreshed = await pdfWorkspace.refresh(documentInfo.literatureId);
      if (mountedRef.current && requestId === searchRequestRef.current) setDocumentInfo(refreshed);
    } catch (cause) {
      if (mountedRef.current && requestId === searchRequestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (requestId === searchRequestRef.current) {
        activePdfTaskRef.current = null;
        if (mountedRef.current) {
          setSearchTaskId(null);
          setSearching(false);
        }
      }
    }
  };

  const startOcrIndex = async () => {
    if (!documentInfo || searching || ocrIndexing || autoOcrRunning) return;
    const requestId = ++searchRequestRef.current;
    const taskId = crypto.randomUUID();
    activePdfTaskRef.current = taskId;
    pdfTaskStatusRef.current = "running";
    setSearchTaskId(taskId);
    setOcrIndexing(true);
    setSearchProgress(Math.round((documentInfo.indexedPages / Math.max(1, documentInfo.totalPages)) * 100));
    setSearchMessage("正在逐页建立 OCR 搜索索引…");
    setError("");
    try {
      await pdfWorkspace.indexOcr(documentInfo.literatureId, taskId);
      if (!mountedRef.current || requestId !== searchRequestRef.current) return;
      const terminalStatus = pdfTaskStatusRef.current as PdfSearchProgress["status"] | null;
      const refreshed = await pdfWorkspace.refresh(documentInfo.literatureId);
      if (!mountedRef.current || requestId !== searchRequestRef.current) return;
      setDocumentInfo(refreshed);
      setOcrLayerRevision((value) => value + 1);
      setNotice(
        terminalStatus === "cancelled"
          ? "OCR 已取消，已识别页面和进度均已保留。"
          : refreshed.indexComplete
            ? "OCR 搜索与页面坐标层已建立；扫描页现在可以在原位置选字、高亮和编辑标注。原 PDF 未被修改。"
            : `OCR 已索引 ${refreshed.indexedPages}/${refreshed.totalPages} 页，未识别页面可再次运行重试。`,
      );
    } catch (cause) {
      if (mountedRef.current && requestId === searchRequestRef.current) {
        try {
          const refreshed = await pdfWorkspace.refresh(documentInfo.literatureId);
          if (mountedRef.current && requestId === searchRequestRef.current) {
            setDocumentInfo(refreshed);
            setOcrLayerRevision((value) => value + 1);
          }
        } catch {
          // Preserve the original OCR error when refreshing partial progress also fails.
        }
        if (mountedRef.current && requestId === searchRequestRef.current) {
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      }
    } finally {
      if (requestId === searchRequestRef.current) {
        activePdfTaskRef.current = null;
        if (mountedRef.current) {
          setSearchTaskId(null);
          setOcrIndexing(false);
        }
      }
    }
  };

  const openNote = (annotation: PdfAnnotation, shouldFocus = true) => {
    if (shouldFocus) focusAnnotation(annotation);
    const relatedBookmark = bookmarkRelations.byAnnotationId.get(annotation.id) ?? null;
    const legacyNote = relatedBookmark
      ? legacyPageNoteByBookmarkId.get(relatedBookmark.id) ?? null
      : null;
    setNoteDraft({
      id: annotation.id,
      pageNumber: annotation.pageNumber,
      selectedText: annotation.selectedText,
      content: annotation.content || legacyNote?.content || "",
      annotationType: annotation.annotationType,
      color: annotation.color,
      positionJson: annotation.positionJson,
      bookmarked: annotation.bookmarked || Boolean(relatedBookmark),
    });
    setTab("marks");
    setSideOpen(true);
  };

  const toggleCurrentPageBookmark = async () => {
    if (!reading || !documentInfo || saving) return;
    const existing = currentPageBookmark;
    const boundAnnotation = currentPageBookmarkAnnotation;
    if (boundAnnotation) {
      openNote(boundAnnotation);
      setNotice("当前页书签已附着在这条标注上；请在“编辑标注”中修改书签状态。");
      return;
    }
    setSaving(true);
    setError("");
    try {
      if (existing) {
        await pdfWorkspace.deleteBookmark(existing.id);
        setNotice("当前页书签已移除。");
      } else {
        await pdfWorkspace.setBookmark(
          documentInfo.literatureId,
          reading.currentPage,
          `第 ${reading.currentPage} 页`,
        );
        setNotice("当前页已加入书签。");
      }
      await loadSideData(documentInfo.literatureId);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };



  const deleteStandaloneBookmark = async (bookmark: PdfBookmark) => {
    if (!(await confirmDelete("确定删除这个书签吗？"))) return;
    try {
      await pdfWorkspace.deleteBookmark(bookmark.id);
      if (documentInfo) await loadSideData(documentInfo.literatureId);
      setActiveBookmarkId((current) => current === bookmark.id ? null : current);
      setNotice("书签已删除。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  useEffect(() => {
    if (!reading) return;
    const key = `${id}?${searchParams.toString()}`;
    if (deepLinkHandledRef.current === key) return;

    const annotationId = searchParams.get("annotation");
    if (annotationId) {
      const annotation = annotations.find((item) => item.id === annotationId);
      if (!annotation) return;
      deepLinkHandledRef.current = key;
      if (isPageMarkNote(annotation)) {
        const bookmark = bookmarks.find((item) => pageMarkNoteId(item.id) === annotation.id);
        if (bookmark) {
          focusBookmark(bookmark);
          setTab("marks");
          setSideOpen(true);
          return;
        }
      }
      focusAnnotation(annotation);
      openNote(annotation, false);
      return;
    }

    const pageValue = Number(searchParams.get("page"));
    if (!Number.isFinite(pageValue) || pageValue < 1) {
      deepLinkHandledRef.current = key;
      return;
    }

    const pageNumber = clampPage(pageValue, reading.totalPages);
    deepLinkHandledRef.current = key;
    goToPage(pageNumber);

    const searchText = searchParams.get("search")?.trim() ?? "";
    if (searchText) {
      setQuery(searchText);
      setSearchedQuery(searchText);
      setSearchHits([{ pageNumber, snippet: searchText }]);
      setActiveSearchPage(pageNumber);
      setTab("search");
      setSideOpen(true);
    }
  }, [annotations, bookmarks, focusAnnotation, focusBookmark, goToPage, id, reading, searchParams]);

  const saveNote = async () => {
    if (!documentInfo || !noteDraft) return;
    if (!noteDraft.content.trim() && !noteDraft.selectedText.trim()) {
      setError("标注内容不能为空。");
      return;
    }
    setSaving(true);
    setError("");
    try {
      const relatedBookmark = noteDraft.id
        ? bookmarkRelations.byAnnotationId.get(noteDraft.id) ?? null
        : null;
      const savedAnnotationId = await pdfWorkspace.saveAnnotation({
        id: noteDraft.id,
        literatureId: documentInfo.literatureId,
        pageNumber: noteDraft.pageNumber,
        annotationType: noteDraft.annotationType,
        selectedText: noteDraft.selectedText,
        content: noteDraft.content,
        color: noteDraft.color,
        positionJson: noteDraft.positionJson,
        bookmarkState: noteDraft.bookmarked,
        bookmarkId: relatedBookmark?.id ?? null,
      });

      setNoteDraft(null);
      await loadSideData(documentInfo.literatureId);
      setActiveAnnotationId(savedAnnotationId);
      setNotice(noteDraft.annotationType === "highlight"
        ? "高亮已保存，并同步写入原始 PDF。"
        : "标注已保存。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const deleteNote = async (annotation: PdfAnnotation) => {
    const relatedBookmark = bookmarkRelations.byAnnotationId.get(annotation.id) ?? null;
    const message = annotation.annotationType === "highlight"
      ? "确定删除这条高亮吗？原始 PDF 中对应的高亮也会同步移除。"
      : annotation.bookmarked || relatedBookmark
        ? "确定删除这条标注吗？它的书签状态也会一起删除。"
        : "确定删除这条 PDF 批注吗？";
    if (!(await confirmDelete(message))) return;
    try {
      await pdfWorkspace.deleteAnnotation(annotation.id, relatedBookmark?.id);
      if (documentInfo) await loadSideData(documentInfo.literatureId);
      if (noteDraft?.id === annotation.id) setNoteDraft(null);
      setAnnotationMenu(null);
      setNotice(annotation.annotationType === "highlight"
        ? "高亮已删除，原始 PDF 也已同步更新。"
        : "PDF 批注已删除。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const updateHighlightColor = async (annotation: PdfAnnotation, color: string) => {
    if (!documentInfo || annotation.annotationType !== "highlight" || annotationSaving) return;
    setAnnotationSaving(true);
    setError("");
    try {
      await pdfWorkspace.saveAnnotation({
        id: annotation.id,
        literatureId: annotation.literatureId,
        pageNumber: annotation.pageNumber,
        annotationType: annotation.annotationType,
        selectedText: annotation.selectedText,
        content: annotation.content,
        color,
        positionJson: annotation.positionJson,
      });
      await loadSideData(documentInfo.literatureId);
      setAnnotationMenu(null);
      setNotice("高亮颜色已更新，并同步写入原始 PDF。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setAnnotationSaving(false);
    }
  };

  const createCard = async (annotation: PdfAnnotation) => {
    if (!documentInfo) return;
    setSaving(true);
    setError("");
    try {
      await pdfWorkspace.createKnowledgeCard({
        title: `${documentInfo.title} · 第 ${annotation.pageNumber} 页`,
        summary: annotation.selectedText || annotation.content,
        content: [
          annotation.selectedText ? `> ${annotation.selectedText}` : "",
          annotation.content,
          `来源页码：第 ${annotation.pageNumber} 页`,
        ]
          .filter(Boolean)
          .join("\n\n"),
        sourceLiteratureId: documentInfo.literatureId,
        tags: ["阅读摘录"],
        projectIds: [],
      });
      setNotice("已生成知识卡片。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const toggleAnnotationSelection = (annotationId: string) => {
    setSelectedAnnotationIds((current) => {
      if (current.includes(annotationId)) return current.filter((id) => id !== annotationId);
      if (current.length >= MAX_BATCH_ANNOTATIONS) {
        setNotice(`单次最多选择 ${MAX_BATCH_ANNOTATIONS} 条 PDF 批注。`);
        return current;
      }
      return [...current, annotationId];
    });
  };

  const selectFilteredAnnotations = () => {
    const ids = filteredAnnotations
      .slice(0, MAX_BATCH_ANNOTATIONS)
      .map((annotation) => annotation.id);
    setSelectedAnnotationIds(ids);
    if (filteredAnnotations.length > MAX_BATCH_ANNOTATIONS) {
      setNotice(`当前筛选超过 ${MAX_BATCH_ANNOTATIONS} 条，已选择前 ${MAX_BATCH_ANNOTATIONS} 条。`);
    }
  };

  const appendAnnotationsToLiteratureNote = async (items: PdfAnnotation[]) => {
    if (!documentInfo || !items.length || saving) return;
    setSaving(true);
    setError("");
    try {
      const count = await pdfWorkspace.appendAnnotations(
        documentInfo.literatureId,
        items.map((annotation) => annotation.id),
      );
      setNotice(`已将 ${count} 条批注追加到文献笔记。`);
      setAnnotationMenu(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const exportAnnotations = async (items: PdfAnnotation[]) => {
    if (!documentInfo || !items.length || saving) return;
    setSaving(true);
    setError("");
    try {
      const path = await pdfWorkspace.exportAnnotations(
        documentInfo.literatureId,
        items.map((annotation) => annotation.id),
      );
      setNotice(`已导出 ${items.length} 条 PDF 批注。`);
      await pdfWorkspace.revealPath(path);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const exportAnnotatedPdf = async (items: PdfAnnotation[]) => {
    if (!documentInfo || saving) return;
    const highlights = items.filter((annotation) => annotation.annotationType === "highlight");
    if (!highlights.length) {
      setNotice("只有带页面位置的高亮可以写入 PDF 副本。");
      return;
    }
    setSaving(true);
    setError("");
    try {
      const path = await pdfWorkspace.exportAnnotatedPdf(
        documentInfo.literatureId,
        highlights.map((annotation) => annotation.id),
      );
      setNotice(`已生成包含 ${highlights.length} 条标准高亮的 PDF 副本，原文献未修改。`);
      setAnnotationMenu(null);
      await pdfWorkspace.revealPath(path);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const syncExistingHighlightsToSource = async () => {
    if (!documentInfo || saving) return;
    setSaving(true);
    setError("");
    try {
      const count = await pdfWorkspace.syncHighlightsToSource(documentInfo.literatureId);
      setNotice(count
        ? `已将现有 ${count} 条高亮同步写入原始 PDF。`
        : "当前没有需要写入原始 PDF 的高亮。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const createCombinedCard = async (items: PdfAnnotation[]) => {
    if (!documentInfo || !items.length || saving) return;
    setSaving(true);
    setError("");
    try {
      const ordered = [...items].sort((left, right) => left.pageNumber - right.pageNumber);
      const content = ordered.map((annotation) => [
        `## 第 ${annotation.pageNumber} 页`,
        annotation.selectedText ? `> ${annotation.selectedText}` : "",
        annotation.content,
      ].filter(Boolean).join("\n\n")).join("\n\n---\n\n");
      const summary = ordered
        .map((annotation) => annotation.selectedText || annotation.content)
        .filter(Boolean)
        .join(" ")
        .slice(0, 800);
      await pdfWorkspace.createKnowledgeCard({
        title: `${documentInfo.title} · 阅读批注汇总`,
        summary,
        content,
        sourceLiteratureId: documentInfo.literatureId,
        tags: ["阅读摘录", "PDF批注"],
        projectIds: [],
      });
      setNotice(`已将 ${items.length} 条批注合并生成知识卡片。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const deleteSelectedAnnotations = async () => {
    if (!documentInfo || !selectedAnnotations.length || saving) return;
    const includesHighlights = selectedAnnotations.some(
      (annotation) => annotation.annotationType === "highlight",
    );
    const deleteMessage = includesHighlights
      ? `确定删除选中的 ${selectedAnnotations.length} 条 PDF 批注吗？原始 PDF 中对应的高亮也会同步移除。`
      : `确定删除选中的 ${selectedAnnotations.length} 条 PDF 批注吗？`;
    if (!(await confirmDelete(deleteMessage))) return;
    setSaving(true);
    setError("");
    try {
      const bookmarkIds = Array.from(new Set(
        selectedAnnotations
          .map((annotation) => bookmarkRelations.byAnnotationId.get(annotation.id)?.id)
          .filter((bookmarkId): bookmarkId is string => Boolean(bookmarkId)),
      ));
      const deleted = await pdfWorkspace.deleteAnnotations(
        documentInfo.literatureId,
        selectedAnnotations.map((annotation) => annotation.id),
        bookmarkIds,
      );
      setSelectedAnnotationIds([]);
      setNoteDraft(null);
      setAnnotationMenu(null);
      await loadSideData(documentInfo.literatureId);
      setNotice(includesHighlights
        ? `已删除 ${deleted} 条 PDF 批注，原始 PDF 中的高亮也已同步移除。`
        : `已删除 ${deleted} 条 PDF 批注。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const copyAnnotationQuote = async (annotation: PdfAnnotation) => {
    const text = [
      annotation.selectedText ? `“${annotation.selectedText}”` : "",
      annotation.content,
      `《${documentInfo?.title ?? "PDF"}》第 ${annotation.pageNumber} 页`,
    ].filter(Boolean).join("\n\n");
    try {
      await navigator.clipboard.writeText(text);
      setNotice("批注引用已复制到剪贴板。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const saveSelectionAsHighlightAndNote = async (color = "yellow") => {
    if (!documentInfo || !selectionMenu || selectionSaving) return;
    const selection = selectionMenu;
    setSelectionSaving(true);
    setError("");
    try {
      const id = await pdfWorkspace.saveAnnotation({
        id: null,
        literatureId: documentInfo.literatureId,
        pageNumber: selection.pageNumber,
        annotationType: "highlight",
        selectedText: selection.selectedText,
        content: "",
        color,
        positionJson: selection.positionJson,
      });
      await loadSideData(documentInfo.literatureId);
      setSelectionMenu(null);
      globalThis.getSelection()?.removeAllRanges();
      setNoteDraft({
        id,
        pageNumber: selection.pageNumber,
        selectedText: selection.selectedText,
        content: "",
        annotationType: "highlight",
        color,
        positionJson: selection.positionJson,
        bookmarked: false,
      });
      setTab("marks");
      setSideOpen(true);
      setNotice("标注已创建，并写入原始 PDF。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSelectionSaving(false);
    }
  };

  const toggleFullscreen = async () => {
    if (!pageRef.current) return;
    if (globalThis.document.fullscreenElement) {
      await globalThis.document.exitFullscreen();
    } else {
      await pageRef.current.requestFullscreen();
    }
  };

  const openExternal = async () => {
    if (!documentInfo) return;
    await pdfWorkspace.openPath(documentInfo.absolutePath);
  };

  const revealExternal = async () => {
    if (!documentInfo) return;
    await pdfWorkspace.revealPath(documentInfo.absolutePath);
  };

  const toggleBookmarkRef = useRef(toggleCurrentPageBookmark);
  toggleBookmarkRef.current = toggleCurrentPageBookmark;

  useEffect(() => {
    if (!reading) return;
    const focusSearchPanel = () => {
      setTab("search");
      setSideOpen(true);
      window.requestAnimationFrame(() => searchInputRef.current?.focus());
    };
    const handleFind = (event: Event) => {
      event.preventDefault();
      focusSearchPanel();
    };
    const handleShortcut = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable='true']")) return;
      if (shortcutsOpen) {
        if (event.key === "Escape" || event.key === "?") {
          event.preventDefault();
          setShortcutsOpen(false);
        }
        return;
      }

      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "f") {
        event.preventDefault();
        focusSearchPanel();
        return;
      }
      if (event.ctrlKey || event.metaKey || event.altKey) return;

      switch (event.key.toLowerCase()) {
        case "j":
          event.preventDefault();
          goToPage(reading.currentPage + 1);
          break;
        case "k":
          event.preventDefault();
          goToPage(reading.currentPage - 1);
          break;
        case "+":
        case "=":
          event.preventDefault();
          changeZoom(0.1);
          break;
        case "-":
          event.preventDefault();
          changeZoom(-0.1);
          break;
        case "w":
          event.preventDefault();
          setFitMode("width");
          break;
        case "p":
          event.preventDefault();
          setFitMode("page");
          break;
        case "r":
          event.preventDefault();
          rotate();
          break;
        case "b":
          event.preventDefault();
          void toggleBookmarkRef.current();
          break;
        case "n":
          event.preventDefault();
          setTab("marks");
          setSideOpen(true);
          break;
        case "t":
          event.preventDefault();
          setThumbnailOpen((current) => !current);
          break;
        case "f":
          event.preventDefault();
          void toggleFullscreen();
          break;
        case "?":
          event.preventDefault();
          setShortcutsOpen(true);
          break;
        default:
          break;
      }
    };
    globalThis.document.addEventListener("keydown", handleShortcut);
    window.addEventListener("app:find", handleFind);
    return () => {
      globalThis.document.removeEventListener("keydown", handleShortcut);
      window.removeEventListener("app:find", handleFind);
    };
  }, [changeZoom, reading, shortcutsOpen, sideOpen, tab]);

  if (loading) {
    return <div className="page pdf-reader-loading workspace-page">正在打开 PDF…</div>;
  }

  if (!documentInfo || !reading) {
    return (
      <div className="page workspace-page">
        <PageHeader title="PDF 阅读" back onBack={returnFromReader} />
        <ErrorNotice message={error || "无法加载 PDF。"} />
      </div>
    );
  }

  return (
    <div ref={pageRef} className="page pdf-reader-page workspace-page">
      <TransientNotice
        message={error || notice}
        tone={error ? "error" : "info"}
        onClose={() => { setError(""); setNotice(""); }}
      />

      {PDF_DEBUG_ENABLED && debugOpen && debugStats ? (
        <aside className="pdf-debug-monitor" aria-label="PDF Debug Monitor">
          <header><strong>PDF Debug</strong><button type="button" aria-label="关闭调试面板" onClick={() => setDebugOpen(false)}><X size={14} /></button></header>
          <dl>
            <div><dt>当前页</dt><dd>{debugStats.currentPage}</dd></div>
            <div><dt>渲染窗口</dt><dd>{debugStats.renderRange}</dd></div>
            <div><dt>Canvas</dt><dd>{debugStats.canvasCount}</dd></div>
            <div><dt>Text Layer</dt><dd>{debugStats.textLayerCount}</dd></div>
            <div><dt>Annotation</dt><dd>{debugStats.annotationLayerCount}</dd></div>
            <div><dt>Pending render</dt><dd>{debugStats.pendingRenderCount}</dd></div>
            <div><dt>缩略图缓存</dt><dd>{debugStats.thumbnailCacheSize} / pending {debugStats.thumbnailPending}</dd></div>
            <div><dt>缩略图窗口</dt><dd>{debugStats.thumbnailRange}</dd></div>
            <div><dt>OCR cache</dt><dd>{debugStats.ocrCacheSize} / pending {debugStats.ocrPending}</dd></div>
            <div><dt>PDF Worker</dt><dd>{debugStats.workerStatus}</dd></div>
          </dl>
          <small>仅开发模式显示；Release 构建默认隐藏。</small>
        </aside>
      ) : null}

      <div className="pdf-reader-toolbar" role="group" aria-label="PDF 阅读工具栏">
        <div className="pdf-reader-toolbar-group" role="group" aria-label="翻页">
          <button className="icon-button" onClick={returnFromReader} data-tooltip="返回" aria-label="返回">
            <ChevronLeft size={18} />
          </button>
          <span className="pdf-reader-toolbar-divider" />
          <button className="icon-button" disabled={reading.currentPage <= 1} onClick={() => goToPage(reading.currentPage - 1)} data-tooltip="上一页" aria-label="上一页">
            <ChevronLeft size={18} />
          </button>
          <label className="pdf-reader-page-input">
            <input
              type="number"
              aria-label="页码"
              min={1}
              max={Math.max(1, reading.totalPages)}
              value={pageDraft}
              onChange={(event) => setPageDraft(event.target.value)}
              onBlur={commitPageDraft}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  commitPageDraft();
                }
              }}
            />
            <span>/ {reading.totalPages || "?"}</span>
          </label>
          <button className="icon-button" disabled={reading.currentPage >= reading.totalPages} onClick={() => goToPage(reading.currentPage + 1)} data-tooltip="下一页" aria-label="下一页">
            <ChevronRight size={18} />
          </button>
        </div>
        <div className="pdf-reader-toolbar-group" role="group" aria-label="缩放">
          <button className="icon-button" onClick={() => changeZoom(-0.1)} data-tooltip="缩小" aria-label="缩小">
            <Minus size={17} />
          </button>
          <span className="pdf-reader-zoom-label">{Math.round(reading.zoom * 100)}%</span>
          <button className="icon-button" onClick={() => changeZoom(0.1)} data-tooltip="放大" aria-label="放大">
            <Plus size={17} />
          </button>
        </div>
        <div className="pdf-reader-toolbar-group" role="group" aria-label="搜索与阅读标记">
          <button
            className={`icon-button${currentBookmarked ? " active" : ""}`}
            onClick={() => void toggleCurrentPageBookmark()}
            data-tooltip={currentPageBookmarkAnnotation ? "编辑当前页关联标注" : currentBookmarked ? "移除当前页书签" : "添加当前页书签"}
            aria-label={currentPageBookmarkAnnotation ? "编辑当前页关联标注" : currentBookmarked ? "移除当前页书签" : "添加当前页书签"}
          >
            <Bookmark size={17} fill={currentBookmarked ? "currentColor" : "none"} />
          </button>
          <button className={`icon-button${sideOpen && tab === "search" ? " active" : ""}`} onClick={() => toggleSide("search")} data-tooltip={sideOpen && tab === "search" ? "收起搜索" : "展开搜索"} aria-label={sideOpen && tab === "search" ? "收起搜索" : "展开搜索"} aria-pressed={sideOpen && tab === "search"}>
            <Search size={17} />
          </button>
          <button className={`icon-button${thumbnailOpen ? " active" : ""}`} onClick={() => setThumbnailOpen((current) => !current)} data-tooltip={thumbnailOpen ? "收起左侧缩略图" : "展开左侧缩略图"} aria-label={thumbnailOpen ? "收起左侧缩略图" : "展开左侧缩略图"} aria-pressed={thumbnailOpen}>
            <FileText size={17} />
          </button>
          <button className={`icon-button${sideOpen && tab === "marks" ? " active" : ""}`} onClick={() => toggleSide("marks")} data-tooltip={sideOpen && tab === "marks" ? "收起标注" : "展开标注"} aria-label={sideOpen && tab === "marks" ? "收起标注" : "展开标注"} aria-pressed={sideOpen && tab === "marks"}>
            <NotebookTabs size={17} />
          </button>
        </div>
        <button className="button button--secondary button--small" aria-label="阅读设置与更多操作" aria-haspopup="menu" aria-expanded={readerMenuAnchor !== null} onClick={(event) => { const anchor = event.currentTarget; setReaderMenuAnchor((current) => current ? null : anchor); }}>
          <MoreHorizontal size={17} /> 更多
        </button>
        <span className="pdf-reader-file-state" title={autoOcrMessage || undefined}>
          {documentInfo.hasTextLayer
            ? documentInfo.indexComplete
              ? `全文索引完成 · ${documentInfo.totalPages} 页`
              : `可搜索文本 · 已索引 ${documentInfo.indexedPages}/${documentInfo.totalPages}`
            : documentInfo.indexSource === "ocr"
              ? `OCR 索引 ${documentInfo.indexedPages}/${documentInfo.totalPages}`
              : "扫描 PDF / 无文字层"}
          {autoOcrRunning
            ? ` · 自动 OCR ${autoOcrProgress}%`
            : autoOcrMessage.startsWith("自动文字层完成")
              ? " · 自动文字层 ✓"
              : autoOcrMessage.includes("待重试")
                  || autoOcrMessage.includes("自动重试")
                  || autoOcrMessage.startsWith("自动 OCR 未完成")
                ? " · 自动 OCR 待重试"
                : ""}
        </span>
      </div>

      <FileActionMenu
        anchor={readerMenuAnchor}
        open={readerMenuAnchor !== null}
        onClose={() => setReaderMenuAnchor(null)}
        ariaLabel="阅读设置与更多操作"
        items={[
          { id: "fit-width", label: `适合宽度${reading.fitMode === "width" ? "（当前）" : ""}`, icon: <Maximize2 size={16} />, shortcut: "W", onSelect: () => setFitMode("width") },
          { id: "fit-page", label: `适合页面${reading.fitMode === "page" ? "（当前）" : ""}`, icon: <FileText size={16} />, shortcut: "P", onSelect: () => setFitMode("page") },
          { id: "continuous", label: `连续阅读${reading.viewMode === "continuous" ? "（当前）" : ""}`, icon: <NotebookTabs size={16} />, onSelect: () => setViewMode("continuous") },
          { id: "single", label: `单页阅读${reading.viewMode === "single" ? "（当前）" : ""}`, icon: <FileText size={16} />, onSelect: () => setViewMode("single") },
          { id: "rotate", label: "旋转 90°", icon: <RotateCw size={16} />, shortcut: "R", dividerBefore: true, onSelect: rotate },
          { id: "fullscreen", label: fullscreen ? "退出全屏" : "全屏阅读", icon: fullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />, shortcut: "F", onSelect: toggleFullscreen },
          { id: "shortcuts", label: "阅读快捷键", icon: <Keyboard size={16} />, shortcut: "?", onSelect: () => setShortcutsOpen(true) },
          { id: "reveal", label: "打开 PDF 所在位置", icon: <FolderOpen size={16} />, dividerBefore: true, onSelect: revealExternal },
          { id: "external", label: "使用系统程序打开", icon: <ExternalLink size={16} />, onSelect: openExternal },
          ...(PDF_DEBUG_ENABLED ? [{ id: "debug", label: "PDF Debug Monitor", icon: <Bug size={16} />, shortcut: "Ctrl+Shift+D", onSelect: () => setDebugOpen((current) => !current) }] : []),
        ]}
      />

      <div className={`pdf-reader-workspace${sideOpen ? "" : " is-side-collapsed"}${thumbnailOpen ? " has-thumbnails" : ""}`}>
        {thumbnailOpen ? (
          <aside className="pdf-reader-thumbnail-side" aria-label="PDF 缩略图导航">
            <header>
              <strong>缩略图</strong>
              <button className="icon-button" onClick={() => setThumbnailOpen(false)} data-tooltip="收起缩略图" aria-label="收起缩略图">
                <X size={15} />
              </button>
            </header>
            <div className="pdf-reader-thumbnail-side__body">
              {editorLoading ? (
                <div className="pdf-thumbnail-loading">正在加载缩略图…</div>
              ) : (
                <PdfThumbnailNavigator
                  key={id}
                  totalPages={reading.totalPages}
                  currentPage={reading.currentPage}
                  rotation={reading.rotation}
                  renderThumbnail={renderThumbnail}
                  onSelect={focusThumbnailPage}
                />
              )}
            </div>
          </aside>
        ) : null}
        <section className="pdf-reader-canvas pdf-reader-editor-canvas" aria-label="PDF 页面">
          <Suspense fallback={<div className="pdf-editor-document-loading">正在加载 PDF…</div>}>
            <LazyPdfEditorWorkspace
              editorRef={editorRef}
              sourceUrl={viewerBaseUrl}
              totalPages={reading.totalPages}
              reading={reading}
              annotations={annotations}
              searchQuery={searchHits.length ? searchedQuery : ""}
              activeSearchPage={activeSearchPage}
              loadOcrPageLayer={loadOcrPageLayer}
              ocrLayerRevision={ocrLayerRevision}
              onPageChange={handleEditorPageChange}
              onSelectionContext={handleEditorSelection}
              onAnnotationContext={handleEditorAnnotation}
              onExternalHighlightContext={handleExternalHighlight}
              onZoomDelta={changeZoom}
              onLoadingChange={setEditorLoading}
              onError={setError}
            />
          </Suspense>
          {editorLoading ? <div className="pdf-reader-frame-loading">正在加载页面…</div> : null}
          {!documentInfo.hasTextLayer ? (
            <div className="pdf-editor-ocr-notice">
              {autoOcrRunning
                ? `扫描页 · 自动 OCR ${autoOcrProgress}%`
                : documentInfo.indexSource === "ocr"
                  ? "扫描页 · OCR 已启用"
                  : "扫描页 · 等待自动 OCR"}
            </div>
          ) : null}
        </section>

        {sideOpen ? <aside className="pdf-reader-side">
          <nav className="pdf-reader-tabs" aria-label="阅读辅助工具">
            <button className={tab === "search" ? "active" : ""} onClick={() => setTab("search")}><Search size={15} />搜索</button>
            <button className={tab === "marks" ? "active" : ""} onClick={() => setTab("marks")}><NotebookTabs size={15} />标注</button>
            <button className="pdf-reader-side-close" onClick={() => setSideOpen(false)} data-tooltip="收起侧栏" aria-label="收起侧栏"><X size={16} /></button>
          </nav>

          {tab === "search" ? (
            <div className="pdf-reader-panel">
              <div className="pdf-reader-search-box">
                <input
                  ref={searchInputRef}
                  value={query}
                  placeholder="搜索 PDF 文字…"
                  maxLength={256}
                  disabled={searching || ocrIndexing}
                  onChange={(event) => {
                    setQuery(event.target.value);
                    setSearchHits([]);
                    setSearchedQuery("");
                    setActiveSearchPage(null);
                  }}
                  onKeyDown={(event) => event.key === "Enter" && void searchPdf()}
                />
                <button
                  className="icon-button"
                  disabled={searching || ocrIndexing || query.trim().length < 2 || (!documentInfo.hasTextLayer && documentInfo.indexSource !== "ocr")}
                  onClick={() => void searchPdf()}
                  data-tooltip="搜索 PDF"
                  aria-label="搜索 PDF"
                >
                  <FileSearch size={17} />
                </button>
              </div>
              {!documentInfo.hasTextLayer ? (
                <div className="pdf-reader-warning pdf-reader-ocr-panel">
                  <div>
                    <strong>扫描 PDF / 无文字层</strong>
                    <span>
                      {autoOcrRunning
                        ? "正在自动建立 OCR，可继续阅读。"
                        : autoOcrMessage.includes("自动重试") || autoOcrMessage.includes("待重试")
                          ? autoOcrMessage
                          : "打开后会自动 OCR，也可手动重试。"}
                    </span>
                  </div>
                  {documentInfo.ocrReady ? (
                    <button
                      className="button button--small"
                      disabled={searching || ocrIndexing || autoOcrRunning}
                      onClick={() => void startOcrIndex()}
                    >
                      <ScanText size={15} />
                      {autoOcrRunning
                        ? "自动 OCR 中"
                        : documentInfo.indexSource === "ocr" && documentInfo.indexedPages > 0
                          ? "继续 OCR"
                          : "手动 OCR"}
                    </button>
                  ) : <span className="pdf-reader-ocr-unavailable">需要安装 pdftoppm 与 Tesseract。</span>}
                </div>
              ) : null}
              {(searching || ocrIndexing || searchMessage) ? (
                <div className="pdf-reader-task-progress" aria-live="polite">
                  <div><span>{searchMessage || "正在处理 PDF…"}</span><strong>{searchProgress}%</strong></div>
                  <div className="pdf-reader-task-track"><i style={{ width: `${searchProgress}%` }} /></div>
                  {(searching || ocrIndexing) && searchTaskId ? (
                    <button className="button button--secondary button--small" onClick={() => void cancelPdfTask()}>取消任务</button>
                  ) : null}
                </div>
              ) : null}
              <div className="pdf-reader-result-list">
                {searchHits.map((hit) => (
                  <button
                    key={hit.pageNumber}
                    className={activeSearchPage === hit.pageNumber ? "active" : ""}
                    onClick={() => goToSearchHit(hit)}
                  >
                    <strong>第 {hit.pageNumber} 页</strong>
                    <span>{hit.snippet}</span>
                  </button>
                ))}
                {!searching && query && !searchHits.length ? <p className="muted-block">暂无搜索结果。</p> : null}
              </div>
            </div>
          ) : null}

          {tab === "marks" ? (
            <div className="pdf-reader-panel pdf-reader-notes-panel pdf-reader-marks-panel">
              <div className="pdf-reader-mark-quick-actions">
                <button className="button" disabled={saving} onClick={() => void toggleCurrentPageBookmark()}>
                  <Bookmark size={15} fill={currentBookmarked ? "currentColor" : "none"} />
                  {currentPageBookmarkAnnotation ? "编辑当前页关联标注" : currentBookmarked ? "移除当前页书签" : "添加当前页书签"}
                </button>
              </div>

              <div className="pdf-reader-annotation-filters" aria-label="标注筛选">
                <label>
                  类型
                  <select
                    value={markFilter}
                    onChange={(event) => {
                      const next = event.target.value as ReadingMarkFilter;
                      setMarkFilter(next);
                      setSelectedAnnotationIds([]);
                      if (next !== "all" && next !== "highlight") setAnnotationColorFilter("all");
                    }}
                  >
                    <option value="all">全部标注</option>
                    <option value="bookmark">书签</option>
                    <option value="highlight">重点</option>
                    <option value="quote">摘录</option>
                    <option value="note">笔记</option>
                  </select>
                </label>
                <label>
                  颜色
                  <select
                    value={annotationColorFilter}
                    disabled={markFilter !== "all" && markFilter !== "highlight"}
                    onChange={(event) => {
                      setAnnotationColorFilter(event.target.value as AnnotationColorFilter);
                      setSelectedAnnotationIds([]);
                    }}
                  >
                    {ANNOTATION_COLOR_FILTERS.map((item) => <option key={item.value} value={item.value}>{item.label}</option>)}
                  </select>
                </label>
                <label>
                  排序
                  <select value={annotationSort} onChange={(event) => setAnnotationSort(event.target.value as AnnotationSort)}>
                    <option value="page">按页码</option>
                    <option value="recent">最近更新</option>
                    <option value="type">按类型</option>
                    <option value="color">按颜色</option>
                  </select>
                </label>
                <span>{filteredMarks.length} / {standaloneBookmarks.length + regularAnnotations.length}</span>
              </div>

              {filteredAnnotations.length ? (
                <div className="pdf-reader-annotation-batch-toolbar">
                  <button className="button button--secondary" disabled={!filteredAnnotations.length || saving} onClick={selectFilteredAnnotations}>
                    <CheckSquare2 size={15} />选择当前批注
                  </button>
                  <button
                    className="button button--secondary"
                    disabled={saving || !regularAnnotations.some((annotation) => annotation.annotationType === "highlight")}
                    onClick={() => void syncExistingHighlightsToSource()}
                  >
                    <Save size={15} />现有高亮写入原 PDF
                  </button>
                  <button
                    className="button button--secondary"
                    disabled={saving || !filteredAnnotations.some((annotation) => annotation.annotationType === "highlight")}
                    onClick={() => void exportAnnotatedPdf(filteredAnnotations)}
                  >
                    <FileDown size={15} />导出高亮 PDF
                  </button>
                  {selectedAnnotations.length ? (
                    <>
                      <span>已选 {selectedAnnotations.length} 条</span>
                      <button className="button button--secondary" disabled={saving} onClick={() => void appendAnnotationsToLiteratureNote(selectedAnnotations)}>
                        <NotebookTabs size={15} />加入文献笔记
                      </button>
                      <button className="button button--secondary" disabled={saving} onClick={() => void createCombinedCard(selectedAnnotations)}>
                        <Sparkles size={15} />合并知识卡片
                      </button>
                      <button className="button button--secondary" disabled={saving} onClick={() => void exportAnnotations(selectedAnnotations)}>
                        <FileDown size={15} />导出 Markdown
                      </button>
                      <button
                        className="button button--secondary"
                        disabled={saving || !selectedAnnotations.some((annotation) => annotation.annotationType === "highlight")}
                        onClick={() => void exportAnnotatedPdf(selectedAnnotations)}
                      >
                        <FileDown size={15} />所选高亮写入 PDF
                      </button>
                      <button className="button button--danger" disabled={saving} onClick={() => void deleteSelectedAnnotations()}>
                        <Trash2 size={15} />批量删除
                      </button>
                      <button className="button button--ghost" disabled={saving} onClick={() => setSelectedAnnotationIds([])}>清除选择</button>
                    </>
                  ) : null}
                </div>
              ) : null}

              {noteDraft ? (
                <div className="pdf-reader-note-editor">
                  <header><strong>编辑标注</strong><button className="icon-button" onClick={() => setNoteDraft(null)}><X size={15} /></button></header>
                  <div className="pdf-reader-mark-editor-meta">
                    <span>第 {noteDraft.pageNumber} 页</span>
                    <span>{noteDraft.annotationType === "highlight" ? "重点" : noteDraft.annotationType === "quote" ? "摘录" : "笔记"}</span>
                  </div>
                  {noteDraft.selectedText ? (
                    <div className="pdf-reader-mark-editor-source">{noteDraft.selectedText}</div>
                  ) : null}
                  <label>标注内容<textarea rows={6} value={noteDraft.content} onChange={(event) => setNoteDraft({ ...noteDraft, content: event.target.value })} placeholder="记录想法、方法或结论…" /></label>
                  <label className="checkbox-filter pdf-reader-mark-bookmark-toggle">
                    <input
                      type="checkbox"
                      checked={noteDraft.bookmarked}
                      onChange={(event) => setNoteDraft({ ...noteDraft, bookmarked: event.target.checked })}
                    />
                    设为书签
                  </label>
                  <button className="button" disabled={saving} onClick={() => void saveNote()}><Save size={16} />{saving ? "保存中…" : "保存标注"}</button>
                </div>
              ) : null}

              <div className="pdf-reader-note-list pdf-reader-mark-list">
                {filteredMarks.map((mark) => {
                  if (mark.kind === "bookmark") {
                    const { bookmark, legacyNote } = mark;
                    return (
                      <article
                        key={`bookmark:${bookmark.id}`}
                        className={activeBookmarkId === bookmark.id ? "active" : ""}
                        data-mark-kind="bookmark"
                      >
                        <header>
                          <button onClick={() => focusBookmark(bookmark)}>第 {bookmark.pageNumber} 页</button>
                          <span>书签</span>
                        </header>
                        <button className="pdf-reader-mark-bookmark" onClick={() => focusBookmark(bookmark)}>
                          <Bookmark size={16} fill="currentColor" />
                          <strong>{bookmark.label || `第 ${bookmark.pageNumber} 页`}</strong>
                        </button>
                        {legacyNote?.content ? (
                          <button className="pdf-reader-mark-note-jump is-page-note" onClick={() => focusBookmark(bookmark)}>
                            <NotebookPen size={14} />
                            <span>{legacyNote.content}</span>
                          </button>
                        ) : null}
                        <footer>
                          <button className="icon-button icon-button--danger" data-tooltip="删除书签" onClick={() => void deleteStandaloneBookmark(bookmark)}><Trash2 size={15} /></button>
                        </footer>
                      </article>
                    );
                  }

                  const annotation = mark.annotation;
                  const relatedBookmark = mark.relatedBookmark;
                  const displayNote = annotation.content || mark.legacyNote?.content || "";
                  const typeLabel = annotation.annotationType === "quote"
                    ? displayNote ? "摘录 · 笔记" : "摘录"
                    : annotation.annotationType === "highlight"
                      ? displayNote ? "重点 · 笔记" : "重点"
                      : "笔记";
                  return (
                    <article
                      key={`annotation:${annotation.id}`}
                      className={activeAnnotationId === annotation.id ? "active" : ""}
                      data-mark-kind={annotation.annotationType}
                      data-mark-color={annotation.annotationType === "highlight" ? annotation.color : undefined}
                    >
                      <header>
                        <label className="pdf-reader-annotation-select" data-tooltip="选择批注">
                          <input
                            type="checkbox"
                            checked={selectedAnnotationSet.has(annotation.id)}
                            onChange={() => toggleAnnotationSelection(annotation.id)}
                          />
                        </label>
                        <button onClick={() => focusAnnotation(annotation)}>第 {annotation.pageNumber} 页</button>
                        <span>{typeLabel}</span>
                        {annotation.bookmarked || relatedBookmark ? (
                          <span className="pdf-reader-mark-bookmark-state" title="这条标注已加入书签">
                            <Bookmark size={12} fill="currentColor" />
                          </span>
                        ) : null}
                      </header>
                      {annotation.selectedText ? (
                        <button className="pdf-reader-mark-text-jump" onClick={() => focusAnnotation(annotation)}>
                          {annotation.selectedText}
                        </button>
                      ) : null}
                      {displayNote ? (
                        <button className="pdf-reader-mark-note-jump" onClick={() => focusAnnotation(annotation)}>
                          <NotebookPen size={14} />
                          <span>{displayNote}</span>
                        </button>
                      ) : null}
                      <footer>
                        <button className="icon-button" data-tooltip="编辑标注" onClick={() => openNote(annotation)}><NotebookPen size={15} /></button>
                        <button className="icon-button" data-tooltip="复制引用" onClick={() => void copyAnnotationQuote({ ...annotation, content: displayNote })}><Copy size={15} /></button>
                        <button className="icon-button" data-tooltip="加入文献笔记" disabled={saving} onClick={() => void appendAnnotationsToLiteratureNote([annotation])}><NotebookTabs size={15} /></button>
                        <button className="icon-button" data-tooltip="生成知识卡片" disabled={saving} onClick={() => void createCard({ ...annotation, content: displayNote })}><Sparkles size={15} /></button>
                        {annotation.annotationType === "highlight" ? (
                          <button className="icon-button" data-tooltip="导出到 PDF 副本" disabled={saving} onClick={() => void exportAnnotatedPdf([annotation])}><FileDown size={15} /></button>
                        ) : null}
                        <button className="icon-button icon-button--danger" data-tooltip="删除" onClick={() => void deleteNote(annotation)}><Trash2 size={15} /></button>
                      </footer>
                    </article>
                  );
                })}
                {!filteredMarks.length && !noteDraft ? (
                  <EmptyState
                    title={standaloneBookmarks.length + regularAnnotations.length ? "暂无匹配标注" : "暂无标注"}
                  />
                ) : null}
              </div>
            </div>
          ) : null}
        </aside> : null}
      </div>

      {shortcutsOpen ? (
        <div className="pdf-reader-shortcut-backdrop" role="presentation" onMouseDown={() => setShortcutsOpen(false)}>
          <section className="pdf-reader-shortcut-dialog" role="dialog" aria-modal="true" aria-label="PDF 阅读快捷键" onMouseDown={(event) => event.stopPropagation()}>
            <header><strong>PDF 阅读快捷键</strong><button className="icon-button" onClick={() => setShortcutsOpen(false)} aria-label="关闭快捷键"><X size={16} /></button></header>
            <div className="pdf-reader-shortcut-grid">
              <kbd>Ctrl F</kbd><span>搜索 PDF</span>
              <kbd>J / K</kbd><span>下一页 / 上一页</span>
              <kbd>+ / -</kbd><span>放大 / 缩小</span>
              <kbd>W</kbd><span>适合宽度</span>
              <kbd>P</kbd><span>适合页面</span>
              <kbd>R</kbd><span>旋转 90°</span>
              <kbd>B</kbd><span>添加 / 移除当前页书签</span>
              <kbd>N</kbd><span>打开右侧标注面板</span>
              <kbd>T</kbd><span>打开/收起左侧缩略图</span>
              <kbd>F</kbd><span>全屏 / 退出全屏</span>
              <kbd>?</kbd><span>显示快捷键</span>
            </div>
          </section>
        </div>
      ) : null}

      {selectionMenu ? (
        <div
          ref={selectionMenuRef}
          className="pdf-selection-context-menu"
          style={{ left: selectionMenu.x, top: selectionMenu.y }}
          role="menu"
          aria-label="所选文字操作"
          onContextMenu={(event) => event.preventDefault()}
        >
          <header><strong>第 {selectionMenu.pageNumber} 页</strong><span>{selectionMenu.selectedText}</span></header>
          <div className="pdf-selection-color-actions" aria-label="选择标注颜色">
            {([
              ["yellow", "黄色"],
              ["green", "绿色"],
              ["blue", "蓝色"],
              ["pink", "粉色"],
            ] as const).map(([color, label]) => (
              <button
                key={color}
                type="button"
                data-color={color}
                disabled={selectionSaving}
                onClick={() => void saveSelectedText(color)}
                aria-label={`${label}高亮`}
                title={`${label}高亮`}
              />
            ))}
          </div>
          <button type="button" role="menuitem" disabled={selectionSaving} onClick={() => void saveSelectionAsHighlightAndNote()}>
            <NotebookPen size={15} />高亮并编辑标注
          </button>
        </div>
      ) : null}

      {annotationMenu ? (
        <div
          ref={annotationMenuRef}
          className="pdf-selection-context-menu pdf-annotation-context-menu"
          style={{ left: annotationMenu.x, top: annotationMenu.y }}
          role="menu"
          aria-label="高亮批注操作"
          onContextMenu={(event) => event.preventDefault()}
        >
          <header>
            <strong>第 {annotationMenu.annotation.pageNumber} 页 · 已有高亮</strong>
            <span>{annotationMenu.annotation.selectedText}</span>
          </header>
          <div className="pdf-selection-color-actions" aria-label="修改标注颜色">
            {([
              ["yellow", "黄色"],
              ["green", "绿色"],
              ["blue", "蓝色"],
              ["pink", "粉色"],
            ] as const).map(([color, label]) => (
              <button
                key={color}
                type="button"
                data-color={color}
                data-active={annotationMenu.annotation.color === color ? "true" : undefined}
                disabled={annotationSaving}
                onClick={() => void updateHighlightColor(annotationMenu.annotation, color)}
                aria-label={`改为${label}高亮`}
                title={`改为${label}高亮`}
              />
            ))}
          </div>
          <button
            type="button"
            role="menuitem"
            disabled={annotationSaving}
            onClick={() => {
              openNote(annotationMenu.annotation, false);
              setAnnotationMenu(null);
            }}
          >
            <NotebookPen size={15} />编辑标注
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={annotationSaving || saving}
            onClick={() => void appendAnnotationsToLiteratureNote([annotationMenu.annotation])}
          >
            <NotebookTabs size={15} />加入文献笔记
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={annotationSaving || saving}
            onClick={() => void createCard(annotationMenu.annotation)}
          >
            <Sparkles size={15} />生成知识卡片
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={annotationSaving}
            onClick={() => void copyAnnotationQuote(annotationMenu.annotation)}
          >
            <Copy size={15} />复制引用
          </button>
          <button
            type="button"
            role="menuitem"
            disabled={annotationSaving || saving}
            onClick={() => void exportAnnotatedPdf([annotationMenu.annotation])}
          >
            <FileDown size={15} />导出到 PDF 副本
          </button>
          <button
            type="button"
            role="menuitem"
            className="danger"
            disabled={annotationSaving}
            onClick={() => void deleteNote(annotationMenu.annotation)}
          >
            <Trash2 size={15} />删除标注
          </button>
        </div>
      ) : null}
    </div>
  );
}

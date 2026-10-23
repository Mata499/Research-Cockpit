import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import {
  AlertTriangle,
  BookOpen,
  CheckCircle2,
  ChevronDown,
  ChevronRight,
  Copy,
  Edit3,
  FileText,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  Globe2,
  Import,
  Library,
  Link2,
  LoaderCircle,
  MoreHorizontal,
  Plus,
  RefreshCw,
  Search,
  Trash2,
  UploadCloud,
} from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { useNavigate, useSearchParams } from "react-router";
import { EmptyState } from "../components/EmptyState";
import { FileActionMenu, type FileActionMenuItem } from "../components/FileActionMenu";
import { ErrorNotice } from "../components/ErrorNotice";
import { FloatingMenu } from "../components/FloatingMenu";
import { InlineAutosaveField } from "../components/InlineAutosaveField";
import { TextEditor, TextView, plainTextExcerpt } from "../components/TextEditor";
import { Modal } from "../components/Modal";
import { LiteratureRecognitionPreview } from "../components/LiteratureRecognitionPreview";
import { PageHeader } from "../components/PageHeader";
import { TransientNotice } from "../components/TransientNotice";
import { useFileKeyboardShortcuts } from "../hooks/useFileKeyboardShortcuts";
import { command, inTauri } from "../lib/backend";
import { confirmDelete } from "../lib/confirm";
import { selectDroppedPdfPaths, subscribePdfFileDrop, type PdfDropSource } from "../lib/pdfDrop";
import { enrichLiteratureDetectionsOnline, enrichLiteratureDetectionOnline, prepareLiteratureRecognitionRetry } from "../lib/literatureOnlineRecognition";
import { beijingNowIso, formatBeijingDate } from "../lib/timezone";
import type {
  CursorPage,
  DetectedAuthorField,
  DetectedListField,
  DetectedTextField,
  DetectedYearField,
  KnowledgeCard,
  LiteratureAnalysisResult,
  LiteratureDetection,
  LiteratureFolder,
  LiteratureFolderOverview,
  LiteratureAuthor,
  LiteratureItem,
  ProjectChoice,
} from "../types";

type LiteratureDocumentType = LiteratureItem["documentType"];
type LiteratureDetailTab = "abstract" | "note" | "cards";
type LiteratureContentKind = "abstract" | "note";

type LiteratureContentEditor = {
  literatureId: string;
  kind: LiteratureContentKind;
  value: string;
  originalValue: string;
};
type FolderSelection =
  | { kind: "all" }
  | { kind: "uncategorized" }
  | { kind: "folder"; id: string };

type LiteratureFields = {
  title: string;
  authors: LiteratureAuthor[];
  yearText: string;
  journal: string;
  doi: string;
  abstractText: string;
  keywordsText: string;
  documentType: LiteratureDocumentType;
  note: string;
  folderId: string | null;
};

type LiteratureDraft = LiteratureFields & {
  sourcePath: string;
  detection: LiteratureDetection;
  originalDetection: LiteratureDetection;
  saved: boolean;
};

type LiteratureEditForm = LiteratureFields & {
  id: string;
};

type FolderFormState = {
  mode: "create" | "edit";
  id: string | null;
  name: string;
  parentId: string | null;
};

type DragDropStatus = "initializing" | "ready" | "warning" | "error";

const emptyFolderOverview: LiteratureFolderOverview = {
  folders: [],
  totalCount: 0,
  uncategorizedCount: 0,
};

const knowledgeViewStateKey = "g-knowledge-view-state-v1";
const literatureOnlineVerificationKey = "g-literature-online-verification-v1";
const allKnowledgeCardsPageSize = 120;

type KnowledgeViewState = {
  selection: FolderSelection;
  expandedFolderIds: string[];
  query: string;
  sort: string;
  page: number;
  selectedLiteratureId: string | null;
};

const defaultKnowledgeViewState: KnowledgeViewState = {
  selection: { kind: "all" },
  expandedFolderIds: [],
  query: "",
  sort: "title",
  page: 0,
  selectedLiteratureId: null,
};

function readKnowledgeViewState(): KnowledgeViewState {
  try {
    const raw = sessionStorage.getItem(knowledgeViewStateKey);
    if (!raw) return defaultKnowledgeViewState;
    const parsed = JSON.parse(raw) as Partial<KnowledgeViewState>;
    const selection = parsed.selection;
    const validSelection = selection?.kind === "all" || selection?.kind === "uncategorized"
      || (selection?.kind === "folder" && typeof selection.id === "string");
    return {
      selection: validSelection ? selection as FolderSelection : defaultKnowledgeViewState.selection,
      expandedFolderIds: Array.isArray(parsed.expandedFolderIds)
        ? parsed.expandedFolderIds.filter((id): id is string => typeof id === "string")
        : [],
      query: typeof parsed.query === "string" ? parsed.query : "",
      sort: "title",
      page: typeof parsed.page === "number" && parsed.page >= 0 ? Math.floor(parsed.page) : 0,
      selectedLiteratureId: typeof parsed.selectedLiteratureId === "string" ? parsed.selectedLiteratureId : null,
    };
  } catch {
    return defaultKnowledgeViewState;
  }
}


function readOnlineVerificationPreference() {
  try {
    return localStorage.getItem(literatureOnlineVerificationKey) !== "off";
  } catch {
    return true;
  }
}

function writeOnlineVerificationPreference(enabled: boolean) {
  try {
    localStorage.setItem(literatureOnlineVerificationKey, enabled ? "on" : "off");
  } catch {
    // Local storage may be unavailable in restricted preview environments.
  }
}

function writeKnowledgeViewState(state: KnowledgeViewState) {
  try {
    sessionStorage.setItem(knowledgeViewStateKey, JSON.stringify(state));
  } catch {
    // Session storage may be unavailable in restricted preview environments.
  }
}

export function KnowledgePage() {
  const [searchParams] = useSearchParams();
  const requestedCardId = searchParams.get("card");
  const [allCardsOpen, setAllCardsOpen] = useState(Boolean(requestedCardId));

  useEffect(() => {
    if (requestedCardId) setAllCardsOpen(true);
  }, [requestedCardId]);

  return (
    <>
      <div className="page workspace-page knowledge-page">
        <PageHeader
          title="知识库"
          actions={<button className="button button--secondary" onClick={() => setAllCardsOpen(true)}><BookOpen size={16} />全部知识卡片</button>}
        />
        <LiteratureWorkspace />
      </div>
      <AllKnowledgeCardsModal open={allCardsOpen} focusCardId={requestedCardId} onClose={() => setAllCardsOpen(false)} />
    </>
  );
}

function LiteratureWorkspace() {
  const navigate = useNavigate();
  const restoredViewRef = useRef<KnowledgeViewState>(readKnowledgeViewState());
  const restoredView = restoredViewRef.current;
  const [folderOverview, setFolderOverview] = useState<LiteratureFolderOverview>(emptyFolderOverview);
  const [selection, setSelection] = useState<FolderSelection>(restoredView.selection);
  const [expandedFolders, setExpandedFolders] = useState<Set<string>>(() => new Set(restoredView.expandedFolderIds));
  const [data, setData] = useState<CursorPage<LiteratureItem> | null>(null);
  const [selected, setSelected] = useState<LiteratureItem | null>(null);
  const [cards, setCards] = useState<KnowledgeCard[]>([]);
  const [query, setQuery] = useState(restoredView.query);
  const [sort, setSort] = useState("title");
  const [page, setPage] = useState(restoredView.page);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [loading, setLoading] = useState(false);
  const [analyzing, setAnalyzing] = useState(false);
  const [onlineVerificationEnabled, setOnlineVerificationEnabled] = useState(readOnlineVerificationPreference);
  const [saving, setSaving] = useState(false);
  const [retryingRecognition, setRetryingRecognition] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [drafts, setDrafts] = useState<LiteratureDraft[]>([]);
  const [draftIndex, setDraftIndex] = useState(0);
  const [editForm, setEditForm] = useState<LiteratureEditForm | null>(null);
  const [folderForm, setFolderForm] = useState<FolderFormState | null>(null);
  const [deleteFolderTarget, setDeleteFolderTarget] = useState<LiteratureFolder | null>(null);
  const [deleteFolderStrategy, setDeleteFolderStrategy] = useState<"move_to_uncategorized" | "delete_literature">("move_to_uncategorized");
  const [moveTarget, setMoveTarget] = useState<LiteratureItem | null>(null);
  const [moveFolderId, setMoveFolderId] = useState<string | null>(null);
  const [cardModalOpen, setCardModalOpen] = useState(false);
  const [editingCard, setEditingCard] = useState<KnowledgeCard | null>(null);
  const [detailTab, setDetailTab] = useState<LiteratureDetailTab>("abstract");
  const [contentEditor, setContentEditor] = useState<LiteratureContentEditor | null>(null);
  const [projects, setProjects] = useState<ProjectChoice[]>([]);
  const [literatureProjectsOpen, setLiteratureProjectsOpen] = useState(false);
  const [linkedProjectIds, setLinkedProjectIds] = useState<string[]>([]);
  const [cardForm, setCardForm] = useState({ title: "", summary: "", content: "", tags: "", projectIds: [] as string[] });
  const literatureRequestRef = useRef(0);
  const cardsRequestRef = useRef(0);
  const preferredLiteratureIdRef = useRef<string | null>(restoredView.selectedLiteratureId);
  const analyzingRef = useRef(false);
  const draftsRef = useRef<LiteratureDraft[]>([]);
  const analyzePdfPathsRef = useRef<(paths: string[]) => Promise<void>>(() => Promise.resolve());
  const [folderMenu, setFolderMenu] = useState<{ folder: LiteratureFolder; anchor: HTMLElement } | null>(null);
  const [literatureMenu, setLiteratureMenu] = useState<{ item: LiteratureItem; anchor: HTMLElement } | null>(null);
  const [dragActive, setDragActive] = useState(false);
  const [dragDropStatus, setDragDropStatus] = useState<DragDropStatus>("initializing");
  const [dragDropMessage, setDragDropMessage] = useState("正在初始化 Windows 文件拖拽监听…");
  const pageSize = 100;
  const hasUnsavedContent = Boolean(contentEditor && contentEditor.value !== contentEditor.originalValue);

  const foldersByParent = useMemo(() => {
    const result = new Map<string | null, LiteratureFolder[]>();
    for (const folder of folderOverview.folders) {
      const items = result.get(folder.parentId) ?? [];
      items.push(folder);
      result.set(folder.parentId, items);
    }
    for (const items of result.values()) {
      items.sort((a, b) => a.name.localeCompare(b.name, "zh-CN", { numeric: true, sensitivity: "base" }));
    }
    return result;
  }, [folderOverview.folders]);

  const selectedFolder = selection.kind === "folder"
    ? folderOverview.folders.find((folder) => folder.id === selection.id) ?? null
    : null;

  const selectionLabel = selection.kind === "all"
    ? "全部文献"
    : selection.kind === "uncategorized"
      ? "未分类"
      : selectedFolder?.name ?? "文件夹";

  const defaultImportFolderId = selection.kind === "folder" ? selection.id : null;

  const closeFolderMenu = useCallback(() => setFolderMenu(null), []);

  const openFolderMenu = useCallback((event: ReactMouseEvent<HTMLElement>, folder: LiteratureFolder) => {
    event.preventDefault();
    event.stopPropagation();
    setFolderMenu({ folder, anchor: event.currentTarget });
  }, []);

  const closeLiteratureMenu = useCallback(() => setLiteratureMenu(null), []);

  const openLiteratureMenu = useCallback((event: ReactMouseEvent<HTMLElement>, item: LiteratureItem) => {
    event.preventDefault();
    event.stopPropagation();
    setSelected(item);
    setLiteratureMenu({ item, anchor: event.currentTarget });
  }, []);

  const loadFolders = useCallback(async () => {
    const result = await command<LiteratureFolderOverview>("literature_folders_list");
    setFolderOverview(result);
    setSelection((current) => {
      if (current.kind !== "folder") return current;
      return result.folders.some((folder) => folder.id === current.id)
        ? current
        : { kind: "uncategorized" };
    });
    return result;
  }, []);

  const loadLiterature = useCallback(async () => {
    const requestId = ++literatureRequestRef.current;
    setLoading(true);
    try {
      const result = await command<CursorPage<LiteratureItem>>("literature_list", {
        args: {
          offset: page * pageSize,
          limit: pageSize,
          query: query || null,
          readingStatus: null,
          year: null,
          tag: null,
          projectId: null,
          sort,
          folderMode: selection.kind,
          folderId: selection.kind === "folder" ? selection.id : null,
        },
      });
      if (requestId !== literatureRequestRef.current) return;
      setData(result);
      setSelected((current) => {
        const preferredId = preferredLiteratureIdRef.current ?? current?.id ?? null;
        const next = result.items.find((item) => item.id === preferredId) ?? result.items[0] ?? null;
        if (next?.id === preferredLiteratureIdRef.current || !result.items.length) {
          preferredLiteratureIdRef.current = null;
        }
        return next;
      });
      setError("");
    } catch (cause) {
      if (requestId === literatureRequestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (requestId === literatureRequestRef.current) setLoading(false);
    }
  }, [page, query, selection, sort]);

  const loadCards = useCallback(async (literatureId: string | null) => {
    const requestId = ++cardsRequestRef.current;
    if (!literatureId) {
      setCards([]);
      return;
    }
    try {
      const result = await command<CursorPage<KnowledgeCard>>("knowledge_cards_list", {
        args: {
          offset: 0,
          limit: 200,
          query: null,
          tag: null,
          projectId: null,
          sourceLiteratureId: literatureId,
        },
      });
      if (requestId !== cardsRequestRef.current) return;
      setCards(result.items);
    } catch (cause) {
      if (requestId !== cardsRequestRef.current) return;
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, []);

  const refreshAll = useCallback(async () => {
    if (hasUnsavedContent && !window.confirm("当前摘要或笔记尚未保存。刷新会放弃修改，确定继续吗？")) return;
    setContentEditor(null);
    setError("");
    try {
      await loadFolders();
      await loadLiterature();
      await loadCards(selected?.id ?? null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, [hasUnsavedContent, loadCards, loadFolders, loadLiterature, selected?.id]);

  useEffect(() => {
    void loadFolders().catch((cause) => setError(cause instanceof Error ? cause.message : String(cause)));
  }, [loadFolders]);

  useEffect(() => {
    const timer = window.setTimeout(() => void loadLiterature(), 160);
    return () => window.clearTimeout(timer);
  }, [loadLiterature]);

  useEffect(() => {
    void loadCards(selected?.id ?? null);
  }, [loadCards, selected?.id]);

  useEffect(() => {
    writeKnowledgeViewState({
      selection,
      expandedFolderIds: [...expandedFolders],
      query,
      sort,
      page,
      selectedLiteratureId: selected?.id ?? preferredLiteratureIdRef.current,
    });
  }, [expandedFolders, page, query, selected?.id, selection, sort]);

  useEffect(() => {
    void command<ProjectChoice[]>("project_choices")
      .then(setProjects)
      .catch((cause) => setError(cause instanceof Error ? cause.message : String(cause)));
  }, []);

  useEffect(() => {
    if (!hasUnsavedContent) return;
    const handleBeforeUnload = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", handleBeforeUnload);
    return () => window.removeEventListener("beforeunload", handleBeforeUnload);
  }, [hasUnsavedContent]);

  const confirmDiscardContent = useCallback(() => {
    if (!hasUnsavedContent) return true;
    return window.confirm("当前摘要或笔记尚未保存，确定放弃修改吗？");
  }, [hasUnsavedContent]);

  const closeContentEditor = useCallback((force = false) => {
    if (!force && !confirmDiscardContent()) return false;
    setContentEditor(null);
    return true;
  }, [confirmDiscardContent]);

  const selectLocation = (next: FolderSelection) => {
    if (!closeContentEditor()) return;
    literatureRequestRef.current += 1;
    setSelection(next);
    setPage(0);
    setData(null);
    setSelected(null);
  };

  const selectLiterature = (item: LiteratureItem) => {
    if (selected?.id === item.id) return;
    if (!closeContentEditor()) return;
    setSelected(item);
  };

  const switchDetailTab = (tab: LiteratureDetailTab) => {
    if (tab === detailTab) return;
    if (!closeContentEditor()) return;
    setDetailTab(tab);
  };

  const saveLiteratureContent = async (kind: LiteratureContentKind, value: string) => {
    if (!selected) return;
    setSaving(true);
    setError("");
    try {
      await command("literature_content_update", {
        input: { id: selected.id, field: kind, content: value },
      });
      const updatedAt = beijingNowIso();
      const nextAbstract = kind === "abstract" ? value : selected.abstractText;
      const nextNote = kind === "note" ? value : selected.note;
      setSelected({ ...selected, abstractText: nextAbstract, note: nextNote, updatedAt });
      setData((current) => current ? {
        ...current,
        items: current.items.map((item) => item.id === selected.id
          ? { ...item, abstractText: nextAbstract, note: nextNote, updatedAt }
          : item),
      } : current);
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      setError(message);
      throw new Error(message);
    } finally {
      setSaving(false);
    }
  };

  const toggleFolder = (id: string) => {
    setExpandedFolders((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const openCreateFolder = (parentId: string | null = null) => {
    setFolderForm({ mode: "create", id: null, name: "", parentId });
  };

  const openEditFolder = (folder: LiteratureFolder) => {
    setFolderForm({ mode: "edit", id: folder.id, name: folder.name, parentId: folder.parentId });
  };

  const saveFolder = async () => {
    if (!folderForm || !folderForm.name.trim()) return;
    setSaving(true);
    setError("");
    try {
      if (folderForm.mode === "create") {
        const id = await command<string>("literature_folder_create", {
          input: { name: folderForm.name.trim(), parentId: folderForm.parentId },
        });
        if (folderForm.parentId) {
          setExpandedFolders((current) => new Set(current).add(folderForm.parentId as string));
        }
        await loadFolders();
        selectLocation({ kind: "folder", id });
      } else if (folderForm.id) {
        await command("literature_folder_update", {
          input: {
            id: folderForm.id,
            name: folderForm.name.trim(),
            parentId: folderForm.parentId,
            position: null,
          },
        });
        await loadFolders();
      }
      setFolderForm(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const revealFolder = async (folder: LiteratureFolder) => {
    setError("");
    try {
      await command("literature_folder_reveal", { id: folder.id });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteFolder = async () => {
    if (!deleteFolderTarget) return;
    setDeleting(true);
    setError("");
    try {
      await command("literature_folder_delete", {
        input: { id: deleteFolderTarget.id, strategy: deleteFolderStrategy },
      });
      if (selection.kind === "folder" && isFolderWithin(selection.id, deleteFolderTarget.id, folderOverview.folders)) {
        selectLocation({ kind: "uncategorized" });
      }
      setDeleteFolderTarget(null);
      await loadFolders();
      await loadLiterature();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setDeleting(false);
    }
  };

  useEffect(() => {
    draftsRef.current = drafts;
  }, [drafts]);

  const analyzePdfPaths = useCallback(async (candidatePaths: string[]) => {
    setDragActive(false);

    const { pdfPaths, ignoredCount, duplicateCount } = selectDroppedPdfPaths(candidatePaths);
    if (!pdfPaths.length) {
      setError("没有检测到 PDF 文件；文件夹和其他类型文件不会导入。");
      return;
    }
    if (analyzingRef.current) {
      setError("上一批 PDF 正在识别，请等待完成后再导入。");
      return;
    }
    if (draftsRef.current.length > 0) {
      setError("请先保存或关闭当前 PDF 识别结果，再导入下一批文件。");
      return;
    }

    const notices: string[] = [];
    if (ignoredCount > 0) notices.push(`已忽略 ${ignoredCount} 个非 PDF 项。`);
    if (duplicateCount > 0) notices.push(`已去除 ${duplicateCount} 个重复 PDF。`);

    analyzingRef.current = true;
    setAnalyzing(true);
    setError(notices.join(" "));
    try {
      const results = await command<LiteratureAnalysisResult[]>("literature_analyze_pdfs", { paths: pdfPaths });
      const localDetections = results.flatMap((result) => result.detection ? [result.detection] : []);
      const detections = await enrichLiteratureDetectionsOnline(localDetections, onlineVerificationEnabled);
      const failures = results.filter((result) => result.error);
      if (failures.length > 0) {
        const details = failures
          .slice(0, 4)
          .map((result) => `${result.fileName}：${result.error}`)
          .join("；");
        const remainder = failures.length > 4 ? `；另有 ${failures.length - 4} 个 PDF 失败` : "";
        notices.push(`本批 ${failures.length} 个 PDF 未能识别，其他文件已继续处理。${details}${remainder}`);
      }
      if (!detections.length) {
        setError(notices.length
          ? notices.join(" ")
          : "没有可识别的 PDF 文件。请确认文件未损坏且当前账户可以访问这些路径。");
        return;
      }

      setError(notices.join(" "));
      const nextDrafts = detections.map((detection) => detectionToDraft(detection, defaultImportFolderId));
      draftsRef.current = nextDrafts;
      setDrafts(nextDrafts);
      setDraftIndex(0);
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      setError(`PDF 导入与识别失败：${message}`);
    } finally {
      analyzingRef.current = false;
      setAnalyzing(false);
      setDragActive(false);
    }
  }, [defaultImportFolderId, onlineVerificationEnabled]);

  useEffect(() => {
    analyzePdfPathsRef.current = analyzePdfPaths;
  }, [analyzePdfPaths]);

  const analyzePdfs = async () => {
    const paths = await open({ multiple: true, filters: [{ name: "PDF 文献", extensions: ["pdf"] }] });
    if (!paths) return;
    await analyzePdfPaths(Array.isArray(paths) ? paths : [paths]);
  };

  useEffect(() => {
    if (!inTauri()) {
      setDragDropStatus("error");
      setDragDropMessage("浏览器预览模式不提供本地文件路径，请使用 npm run tauri:dev。 ");
      return undefined;
    }

    let disposed = false;
    let stopListening: (() => void) | undefined;

    const initialize = async () => {
      try {
        const stop = await subscribePdfFileDrop({
          onActiveChange: (active) => {
            if (!disposed) setDragActive(active && !analyzingRef.current && draftsRef.current.length === 0);
          },
          onDrop: (paths, source: PdfDropSource) => {
            if (disposed) return;
            setDragActive(false);
            setDragDropStatus("ready");
            setDragDropMessage(
              `拖拽监听正常，最近一次文件由${source === "rust-bridge" ? "Rust 原生桥接" : "Tauri API"}接收。`,
            );
            void analyzePdfPathsRef.current(paths);
          },
          onReady: (sources) => {
            if (disposed) return;
            const labels = sources.map((source) => source === "rust-bridge" ? "Rust 原生桥接" : "Tauri API");
            setDragDropStatus("ready");
            setDragDropMessage(`拖拽监听已就绪：${labels.join(" + ")}。`);
          },
          onWarning: (message) => {
            if (disposed) return;
            setDragDropStatus("warning");
            setDragDropMessage(message);
          },
        });
        if (disposed) stop();
        else stopListening = stop;
      } catch (cause) {
        if (!disposed) {
          const message = cause instanceof Error ? cause.message : String(cause);
          setDragDropStatus("error");
          setDragDropMessage(`PDF 拖拽监听初始化失败：${message}`);
        }
      }
    };

    void initialize();

    return () => {
      disposed = true;
      setDragActive(false);
      stopListening?.();
    };
  }, []);

  const updateDraft = (patch: Partial<LiteratureDraft>) => {
    if (retryingRecognition || saving) return;
    setDrafts((current) => current.map((draft, index) => index === draftIndex && !draft.saved ? { ...draft, ...patch } : draft));
  };

  const retryOnlineRecognition = async () => {
    if (retryingRecognition || saving) return;
    const draft = drafts[draftIndex];
    if (!draft || draft.saved) return;
    setRetryingRecognition(true);
    setError("");
    try {
      parseYear(draft.yearText);
      const detection = await enrichLiteratureDetectionOnline(prepareLiteratureRecognitionRetry(draft.detection, draft));
      setDrafts((current) => current.map((item) => item.sourcePath === draft.sourcePath && !item.saved
        ? { ...detectionToDraft(detection, item.folderId), originalDetection: item.originalDetection, note: item.note } : item));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setRetryingRecognition(false);
    }
  };

  const saveDraft = async (index: number, reload = true) => {
    const draft = drafts[index];
    if (!draft || draft.saved) return;
    if (!draft.title.trim()) throw new Error(`“${draft.detection.fileName}”的论文题目不能为空。`);
    const confirmedDetection = prepareLiteratureRecognitionRetry(draft.detection, draft);
    await command<string>("literature_create", {
      input: {
        sourcePath: draft.sourcePath,
        title: draft.title.trim(),
        authors: authorNames(draft.authors),
        authorDetails: normalizeAuthorDetails(draft.authors),
        year: parseYear(draft.yearText),
        journal: draft.journal.trim(),
        doi: draft.doi.trim(),
        abstractText: draft.abstractText,
        keywords: splitStructuredList(draft.keywordsText),
        documentType: draft.documentType,
        note: draft.note,
        recognitionConfidence: confirmedDetection.overallConfidence,
        recognitionWarnings: confirmedDetection.warnings,
        recognitionMetadata: buildRecognitionMetadata(draft),
        folderId: draft.folderId,
      },
    });
    setDrafts((current) => current.map((item, itemIndex) => itemIndex === index ? { ...item, saved: true } : item));
    if (reload) {
      await loadFolders();
      await loadLiterature();
    }
  };

  const saveCurrentDraft = async () => {
    setSaving(true);
    setError("");
    try {
      await saveDraft(draftIndex);
      const next = drafts.findIndex((draft, index) => index > draftIndex && !draft.saved);
      if (next >= 0) setDraftIndex(next);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const saveAllDrafts = async () => {
    setSaving(true);
    setError("");
    try {
      for (let index = 0; index < drafts.length; index += 1) {
        if (!drafts[index].saved) await saveDraft(index, false);
      }
      await loadFolders();
      await loadLiterature();
      draftsRef.current = [];
      setDrafts([]);
      setDraftIndex(0);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const closeRecognition = () => {
    if (retryingRecognition || saving) return;
    const hasUnsaved = drafts.some((draft) => !draft.saved);
    if (hasUnsaved && !window.confirm("尚有未保存的识别结果。关闭后不会导入这些 PDF，确定关闭吗？")) return;
    draftsRef.current = [];
    setDrafts([]);
    setDraftIndex(0);
  };

  const openLiterature = (item: LiteratureItem) => {
    writeKnowledgeViewState({
      selection,
      expandedFolderIds: [...expandedFolders],
      query,
      sort,
      page,
      selectedLiteratureId: item.id,
    });
    navigate(`/knowledge/${item.id}/read`, { state: { returnTo: "/knowledge" } });
  };

  const revealLiterature = async (item: LiteratureItem) => {
    try {
      await command("literature_reveal", { id: item.id });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const copyLiteraturePath = async (item: LiteratureItem) => {
    try {
      const path = await command<string>("literature_prepare_open", { id: item.id });
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(path);
        setNotice("PDF 路径已复制。");
      } else {
        window.prompt("复制 PDF 路径", path);
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteLiterature = async (item: LiteratureItem) => {
    if (contentEditor?.literatureId === item.id && !closeContentEditor()) return;
    if (!(await confirmDelete(`确定将“${item.title}”移入回收站吗？\n\nPDF 文件、文献信息和关联关系会保留 10 天，可在回收站恢复。`))) return;
    setDeleting(true);
    setError("");
    try {
      await command("literature_delete", { id: item.id });
      setSelected(null);
      await loadFolders();
      await loadLiterature();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setDeleting(false);
    }
  };

  const beginEdit = (item: LiteratureItem) => {
    if (!closeContentEditor()) return;
    setEditForm({
      id: item.id,
      title: item.title,
      authors: ensureAuthorRows(item.authorDetails, item.authors),
      yearText: item.year?.toString() ?? "",
      journal: item.journal,
      doi: item.doi,
      abstractText: item.abstractText,
      keywordsText: item.keywords.join("，"),
      documentType: item.documentType,
      note: item.note,
      folderId: item.folderId,
    });
  };

  const saveEdit = async () => {
    if (!editForm) return;
    setSaving(true);
    setError("");
    try {
      await command("literature_update", {
        input: {
          id: editForm.id,
          title: editForm.title.trim(),
          authors: authorNames(editForm.authors),
          authorDetails: normalizeAuthorDetails(editForm.authors),
          year: parseYear(editForm.yearText),
          journal: editForm.journal.trim(),
          doi: editForm.doi.trim(),
          abstractText: editForm.abstractText,
          keywords: splitStructuredList(editForm.keywordsText),
          documentType: editForm.documentType,
          note: editForm.note,
          folderId: editForm.folderId,
        },
      });
      setEditForm(null);
      await loadFolders();
      await loadLiterature();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const openMoveModal = (item: LiteratureItem) => {
    setMoveTarget(item);
    setMoveFolderId(item.folderId);
  };

  const moveLiterature = async () => {
    if (!moveTarget) return;
    setSaving(true);
    setError("");
    try {
      await command("literature_move", {
        input: { id: moveTarget.id, folderId: moveFolderId },
      });
      setMoveTarget(null);
      await loadFolders();
      await loadLiterature();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  useFileKeyboardShortcuts({
    enabled: Boolean(selected) && !loading && !saving && !deleting && !analyzing,
    onOpen: selected ? () => openLiterature(selected) : undefined,
    onRename: selected ? () => beginEdit(selected) : undefined,
    onDelete: selected ? () => void deleteLiterature(selected) : undefined,
    onReveal: selected ? () => void revealLiterature(selected) : undefined,
    onEscape: literatureMenu ? closeLiteratureMenu : undefined,
  });

  const literatureMenuItem = literatureMenu?.item ?? null;
  const literatureActionItems: FileActionMenuItem[] = literatureMenuItem ? [
    { id: "open", label: "应用内阅读", icon: <BookOpen size={15} />, shortcut: "Enter", onSelect: () => openLiterature(literatureMenuItem) },
    { id: "reveal", label: "打开 PDF 所在文件夹", icon: <FolderOpen size={15} />, shortcut: "Alt+Enter", onSelect: () => revealLiterature(literatureMenuItem) },
    { id: "copy-path", label: "复制 PDF 路径", icon: <Copy size={15} />, onSelect: () => copyLiteraturePath(literatureMenuItem) },
    { id: "move", label: "移动到其他文件夹", icon: <FolderInput size={15} />, dividerBefore: true, onSelect: () => openMoveModal(literatureMenuItem) },
    { id: "edit", label: "编辑文献信息", icon: <Edit3 size={15} />, shortcut: "F2", onSelect: () => beginEdit(literatureMenuItem) },
    { id: "delete", label: "删除 PDF 文献", icon: <Trash2 size={15} />, shortcut: "Delete", danger: true, onSelect: () => deleteLiterature(literatureMenuItem) },
  ] : [];

  const openCreateCard = () => {
    setEditingCard(null);
    setCardForm({ title: "", summary: "", content: "", tags: "", projectIds: [] });
    setCardModalOpen(true);
  };

  const openEditCard = (card: KnowledgeCard) => {
    setEditingCard(card);
    setCardForm({
      title: card.title,
      summary: card.summary,
      content: card.content,
      tags: card.tags.join("，"),
      projectIds: card.projectIds,
    });
    setCardModalOpen(true);
  };

  const saveCard = async () => {
    if (!selected || !cardForm.title.trim()) return;
    setSaving(true);
    setError("");
    try {
      if (editingCard) {
        await command("knowledge_card_update", {
          input: {
            id: editingCard.id,
            title: cardForm.title.trim(),
            summary: cardForm.summary,
            content: cardForm.content,
            tags: splitStructuredList(cardForm.tags),
            projectIds: cardForm.projectIds,
          },
        });
      } else {
        await command("knowledge_card_create", {
          input: {
            title: cardForm.title.trim(),
            summary: cardForm.summary,
            content: cardForm.content,
            tags: splitStructuredList(cardForm.tags),
            sourceLiteratureId: selected.id,
            projectIds: cardForm.projectIds,
          },
        });
      }
      setCardForm({ title: "", summary: "", content: "", tags: "", projectIds: [] });
      setEditingCard(null);
      setCardModalOpen(false);
      await loadCards(selected.id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const deleteCard = async (card: KnowledgeCard) => {
    if (!(await confirmDelete(`确定删除知识卡片“${card.title}”吗？`))) return;
    setSaving(true);
    try {
      await command("knowledge_card_delete", { id: card.id });
      await loadCards(selected?.id ?? null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const openLiteratureProjects = async () => {
    if (!selected) return;
    setSaving(true);
    setError("");
    try {
      setLinkedProjectIds(await command<string[]>("literature_project_ids", { literatureId: selected.id }));
      setLiteratureProjectsOpen(true);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const saveLiteratureProjects = async () => {
    if (!selected) return;
    setSaving(true);
    setError("");
    try {
      await command("literature_projects_set", {
        input: { literatureId: selected.id, projectIds: linkedProjectIds },
      });
      setLiteratureProjectsOpen(false);
      await loadLiterature();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const activeDraft = drafts[draftIndex] ?? null;
  const folderFormExcludedIds = folderForm?.id
    ? new Set([folderForm.id, ...descendantFolderIds(folderForm.id, folderOverview.folders)])
    : new Set<string>();

  return (
    <>
      <TransientNotice message={notice} onClose={() => setNotice("")} tone="success" />
      {error ? <ErrorNotice message={error} /> : null}
      {dragDropStatus === "warning" || dragDropStatus === "error" ? (
        <div className={`pdf-drop-diagnostic pdf-drop-status-diagnostic pdf-drop-diagnostic--${dragDropStatus}`} role="status">
          <AlertTriangle size={17} />
          <div>
            <strong>{dragDropStatus === "error" ? "PDF 拖拽不可用" : "PDF 拖拽需要注意"}</strong>
            <span>{dragDropMessage}</span>
          </div>
        </div>
      ) : null}
      <div className="knowledge-workspace">
        <aside className="literature-folder-pane" aria-label="文献文件夹">
          <header className="folder-pane__header">
            <strong>文件夹</strong>
            <button className="icon-button" data-tooltip="新建一级文件夹" aria-label="新建一级文件夹" onClick={() => openCreateFolder(null)}>
              <FolderPlus size={17} />
            </button>
          </header>
          <nav className="literature-system-folders">
            <button className={selection.kind === "all" ? "active" : ""} onClick={() => selectLocation({ kind: "all" })}>
              <Library size={16} /><span>全部文献</span>
            </button>
            <button className={selection.kind === "uncategorized" ? "active" : ""} onClick={() => selectLocation({ kind: "uncategorized" })}>
              <FolderOpen size={16} /><span>未分类</span>
            </button>
          </nav>
          <div className="literature-folder-tree">
            {(foldersByParent.get(null) ?? []).map((folder) => (
              <FolderTreeNode
                key={folder.id}
                folder={folder}
                depth={0}
                selectedId={selection.kind === "folder" ? selection.id : null}
                expanded={expandedFolders}
                foldersByParent={foldersByParent}
                onSelect={(id) => selectLocation({ kind: "folder", id })}
                onToggle={toggleFolder}
                onContextMenu={openFolderMenu}
              />
            ))}
            {!folderOverview.folders.length ? (
              <div className="folder-tree-empty">
                <Folder size={25} />
                <span>暂无文件夹</span>
                <button className="button button--secondary" onClick={() => openCreateFolder(null)}>新建文件夹</button>
              </div>
            ) : null}
          </div>
          <FloatingMenu
            anchor={folderMenu?.anchor ?? null}
            open={Boolean(folderMenu)}
            onClose={closeFolderMenu}
            className="file-more-menu folder-context-menu"
            ariaLabel={folderMenu ? `${folderMenu.folder.name} 的文件夹操作` : "文件夹操作"}
          >
            {folderMenu ? (
              <>
                <button role="menuitem" onClick={() => { const target = folderMenu.folder; closeFolderMenu(); void revealFolder(target); }}><FolderOpen size={15} />打开文件夹位置</button>
                <button role="menuitem" onClick={() => { const target = folderMenu.folder; closeFolderMenu(); openCreateFolder(target.id); }}><FolderPlus size={15} />新建子文件夹</button>
                <button role="menuitem" onClick={() => { const target = folderMenu.folder; closeFolderMenu(); openEditFolder(target); }}><Edit3 size={15} />重命名或移动</button>
                <button role="menuitem" onClick={() => { const target = folderMenu.folder; closeFolderMenu(); setDeleteFolderStrategy("move_to_uncategorized"); setDeleteFolderTarget(target); }}><Trash2 size={15} />删除文件夹</button>
              </>
            ) : null}
          </FloatingMenu>
          <FileActionMenu
            anchor={literatureMenu?.anchor ?? null}
            open={Boolean(literatureMenu && literatureActionItems.length)}
            onClose={closeLiteratureMenu}
            ariaLabel={literatureMenuItem ? `${literatureMenuItem.title} 的文献操作` : "文献操作"}
            items={literatureActionItems}
          />
        </aside>

        <section
          className={dragActive ? "literature-list-pane is-dragging" : "literature-list-pane"}
        >
          {dragActive ? (
            <div className="literature-drop-overlay" aria-hidden="true">
              <div>
                <UploadCloud size={38} />
                <strong>松开导入 PDF</strong>
              </div>
            </div>
          ) : null}
          <header className="literature-list-header">
            <div>
              <strong>{selectionLabel}</strong>
              <small>{data?.total ?? 0} 篇 PDF</small>
            </div>
            <div className="literature-list-actions">
              <label
                className={onlineVerificationEnabled ? "literature-online-toggle is-enabled" : "literature-online-toggle"}
                title="开启后仅向 Crossref 发送 DOI；无 DOI 时才发送题目、最多两位作者、期刊和年份用于题录匹配。不会上传 PDF 原文件。"
              >
                <input
                  type="checkbox"
                  checked={onlineVerificationEnabled}
                  disabled={analyzing}
                  onChange={(event) => {
                    const enabled = event.target.checked;
                    setOnlineVerificationEnabled(enabled);
                    writeOnlineVerificationPreference(enabled);
                  }}
                />
                <Globe2 size={15} />
                <span>在线校验</span>
              </label>
              <button className="icon-button" data-tooltip="刷新当前文件夹" aria-label="刷新当前文件夹" disabled={loading} onClick={() => void refreshAll()}>
                <RefreshCw size={17} className={loading ? "spin" : ""} />
              </button>
              <button className="button" disabled={analyzing} onClick={() => void analyzePdfs()}>
                {analyzing ? <LoaderCircle className="spin" size={16} /> : <Import size={16} />}
                {analyzing ? "识别中…" : "导入 PDF"}
              </button>
            </div>
          </header>
          <div className="literature-search-row">
            <label className="search-field"><Search size={16} /><input value={query} onChange={(event) => { setPage(0); setQuery(event.target.value); }} placeholder="搜索题目、作者、期刊或 DOI" /></label>
            <select value={sort} onChange={(event) => { setPage(0); setSort(event.target.value); }} aria-label="文献排序">
              <option value="recent_import">最近导入</option>
              <option value="recent_update">最近修改</option>
              <option value="title">题目</option>
              <option value="year_desc">出版年份</option>
              <option value="author">第一作者</option>
            </select>
          </div>

          <div className="literature-list-scroll">
            {loading && !data ? <div className="pane-loading"><LoaderCircle className="spin" size={22} />正在加载文献…</div> : null}
            {!loading && data && data.items.length === 0 ? (
              <EmptyState
                title="暂无文献"
                action={<button className="button" onClick={() => void analyzePdfs()}><Import size={16} />导入并识别 PDF</button>}
              />
            ) : null}
            <div className="literature-item-list">
              {data?.items.map((item) => (
                <article
                  className={selected?.id === item.id ? "literature-item active" : "literature-item"}
                  key={item.id}
                  onContextMenu={(event) => openLiteratureMenu(event, item)}
                >
                  <button className="literature-item__main" onClick={() => selectLiterature(item)} onDoubleClick={() => openLiterature(item)}>
                    <FileText size={19} />
                    <span>
                      <strong>{item.title}</strong>
                      <small>{[item.firstAuthor || "作者待核对", item.year ?? "年份待核对"].join(" · ")}</small>
                      <small>{item.journal || documentTypeLabel(item.documentType)}{selection.kind === "all" ? ` · ${item.folderName ?? "未分类"}` : ""}</small>
                    </span>
                  </button>
                  <div className="literature-item__status">
                    <ReadingProgressBadge item={item} />
                    {item.recognitionConfidence < 0.6 ? <AlertTriangle size={15} aria-label="低置信度" /> : null}
                    <ConfidenceBadge value={item.recognitionConfidence} compact />
                  </div>
                  <div className="literature-item__actions">
                    <button className="icon-button" data-tooltip="应用内阅读 PDF" aria-label="应用内阅读 PDF" onClick={() => openLiterature(item)}><BookOpen size={15} /></button>
                    <button className="icon-button" data-tooltip="更多操作" aria-label={`${item.title} 的更多操作`} onClick={(event) => openLiteratureMenu(event, item)}><MoreHorizontal size={16} /></button>
                  </div>
                </article>
              ))}
            </div>
          </div>
          {data && data.total > pageSize ? (
            <div className="literature-pagination">
              <button className="button button--secondary" disabled={page === 0} onClick={() => setPage((value) => Math.max(0, value - 1))}>上一页</button>
              <span>{page + 1} / {Math.ceil(data.total / pageSize)}</span>
              <button className="button button--secondary" disabled={(page + 1) * pageSize >= data.total} onClick={() => setPage((value) => value + 1)}>下一页</button>
            </div>
          ) : null}
        </section>

        <aside className="literature-detail-pane">
          {!selected ? (
            <div className="literature-detail-empty">
              <EmptyState title="选择一篇文献" />
            </div>
          ) : (
            <>
              <div className="literature-detail-fixed">
                <header className="literature-detail-header">
                  <div className="literature-detail-toolbar">
                    <div className="detail-kicker"><span>{documentTypeLabel(selected.documentType)}</span><span>{selected.folderName ?? "未分类"}</span></div>
                    <div className="literature-detail-actions">
                      <button className="icon-button" data-tooltip="应用内阅读 PDF" aria-label="应用内阅读 PDF" onClick={() => openLiterature(selected)}><BookOpen size={17} /></button>
                      <button className="icon-button" data-tooltip="关联科研项目" aria-label="关联科研项目" onClick={() => void openLiteratureProjects()}><Link2 size={17} /></button>
                      <button className="icon-button" data-tooltip="更多操作" aria-label={`${selected.title} 的更多操作`} onClick={(event) => openLiteratureMenu(event, selected)}><MoreHorizontal size={18} /></button>
                    </div>
                  </div>
                  <h2 className="literature-detail-title">{selected.title}</h2>
                  <AuthorSummary authors={selected.authorDetails} legacyAuthors={selected.authors} />
                </header>

                <section className="literature-detail-section metadata-section">
                  <div className="section-title-row"><h3>文献信息</h3><ConfidenceBadge value={selected.recognitionConfidence} /></div>
                  <dl className="literature-metadata-grid">
                    <div className="metadata-span-2"><dt>作者</dt><dd>{authorNames(ensureAuthorRows(selected.authorDetails, selected.authors)).join("、") || "待核对"}</dd></div>
                    <div><dt>出版年份</dt><dd>{selected.year ?? "待核对"}</dd></div>
                    <div><dt>期刊 / 来源</dt><dd>{selected.journal || "待核对"}</dd></div>
                    <div><dt>DOI</dt><dd>{selected.doi || "待核对"}</dd></div>
                    <div><dt>所属文件夹</dt><dd>{selected.folderName ?? "未分类"}</dd></div>
                    <div><dt>导入时间</dt><dd>{formatBeijingDate(selected.importedAt)}</dd></div>
                    <div><dt>最近修改</dt><dd>{formatBeijingDate(selected.updatedAt)}</dd></div>
                    <div><dt>阅读状态</dt><dd><ReadingProgressBadge item={selected} /></dd></div>
                  </dl>
                  {selected.keywords.length ? <div className="detail-tags"><strong>关键词</strong><div className="tag-row">{selected.keywords.map((keyword) => <i key={keyword}>{keyword}</i>)}</div></div> : null}
                  {selected.tags.length ? <div className="detail-tags"><strong>标签</strong><div className="tag-row">{selected.tags.map((tag) => <i key={tag}>{tag}</i>)}</div></div> : null}
                  {selected.recognitionWarnings.length ? <WarningList warnings={selected.recognitionWarnings} /> : null}
                </section>
              </div>

              <div className="literature-detail-tabs" role="tablist" aria-label="文献内容">
                <button
                  id="literature-tab-abstract"
                  role="tab"
                  aria-selected={detailTab === "abstract"}
                  aria-controls="literature-panel-abstract"
                  className={detailTab === "abstract" ? "active" : ""}
                  onClick={() => switchDetailTab("abstract")}
                >摘要</button>
                <button
                  id="literature-tab-note"
                  role="tab"
                  aria-selected={detailTab === "note"}
                  aria-controls="literature-panel-note"
                  className={detailTab === "note" ? "active" : ""}
                  onClick={() => switchDetailTab("note")}
                >笔记</button>
                <button
                  id="literature-tab-cards"
                  role="tab"
                  aria-selected={detailTab === "cards"}
                  aria-controls="literature-panel-cards"
                  className={detailTab === "cards" ? "active" : ""}
                  onClick={() => switchDetailTab("cards")}
                >知识卡片<span>{cards.length}</span></button>
              </div>

              <div className="literature-detail-tab-content">
                {detailTab === "abstract" ? (
                  <section
                    id="literature-panel-abstract"
                    role="tabpanel"
                    aria-labelledby="literature-tab-abstract"
                    className="literature-detail-tab-panel"
                  >
                    <InlineAutosaveField
                      value={selected.abstractText}
                      multiline
                      rows={16}
                      ariaLabel="文献摘要"
                      emptyText="暂无摘要，点击此处开始编辑。"
                      className="literature-inline-content-editor"
                      onSave={(value) => saveLiteratureContent("abstract", value)}
                    />
                  </section>
                ) : null}

                {detailTab === "note" ? (
                  <section
                    id="literature-panel-note"
                    role="tabpanel"
                    aria-labelledby="literature-tab-note"
                    className="literature-detail-tab-panel"
                  >
                    <InlineAutosaveField
                      value={selected.note}
                      multiline
                      rows={18}
                      ariaLabel="文献阅读笔记"
                      emptyText="暂无阅读笔记，点击此处开始编辑。"
                      className="literature-inline-content-editor"
                      onSave={(value) => saveLiteratureContent("note", value)}
                    />
                  </section>
                ) : null}

                {detailTab === "cards" ? (
                  <section
                    id="literature-panel-cards"
                    role="tabpanel"
                    aria-labelledby="literature-tab-cards"
                    className="literature-detail-tab-panel"
                  >
                    <div className="literature-tab-toolbar">
                      <span>{cards.length} 张关联卡片</span>
                      <button className="button button--secondary button--small" onClick={openCreateCard}><Plus size={14} />新建卡片</button>
                    </div>
                    {!cards.length ? <p className="detail-empty-text">暂无知识卡片</p> : (
                      <div className="literature-card-stack">
                        {cards.map((card) => (
                          <article key={card.id}>
                            <header><strong>{card.title}</strong><span className="card-inline-actions"><small>{formatBeijingDate(card.updatedAt)}</small><button type="button" className="icon-button" data-tooltip="编辑卡片" aria-label="编辑卡片" onClick={() => openEditCard(card)}><Edit3 size={14} /></button><button type="button" className="icon-button danger" data-tooltip="删除卡片" aria-label="删除卡片" onClick={() => void deleteCard(card)}><Trash2 size={14} /></button></span></header>
                            {card.summary ? <TextView source={card.summary} className="text-view--compact" /> : null}
                            {card.content ? <details><summary>查看卡片正文</summary><TextView source={card.content} className="text-view--compact" /></details> : null}
                            {card.tags.length ? <div className="tag-row">{card.tags.map((tag) => <i key={tag}>{tag}</i>)}</div> : null}
                          </article>
                        ))}
                      </div>
                    )}
                  </section>
                ) : null}
              </div>
            </>
          )}
        </aside>
      </div>

      <Modal
        open={Boolean(folderForm)}
        title={folderForm?.mode === "edit" ? "编辑文件夹" : "新建文件夹"}
        onClose={() => setFolderForm(null)}
        footer={<div className="modal-actions"><button className="button button--secondary" onClick={() => setFolderForm(null)}>取消</button><button className="button" disabled={saving || !folderForm?.name.trim()} onClick={() => void saveFolder()}>{saving ? "保存中…" : "保存"}</button></div>}
      >
        {folderForm ? (
          <div className="form-grid">
            <label className="field field--full"><span>文件夹名称</span><input autoFocus value={folderForm.name} onChange={(event) => setFolderForm({ ...folderForm, name: event.target.value })} placeholder="例如：柔性传感器" /></label>
            <label className="field field--full"><span>上级文件夹</span><select value={folderForm.parentId ?? ""} onChange={(event) => setFolderForm({ ...folderForm, parentId: event.target.value || null })}><option value="">根目录</option><FolderOptions folders={folderOverview.folders} excludedIds={folderFormExcludedIds} /></select></label>
          </div>
        ) : null}
      </Modal>

      <Modal
        open={Boolean(deleteFolderTarget)}
        title="删除文件夹"
        onClose={() => setDeleteFolderTarget(null)}
        footer={<div className="modal-actions"><button className="button button--secondary" onClick={() => setDeleteFolderTarget(null)}>取消</button><button className="button button--danger" disabled={deleting} onClick={() => void deleteFolder()}>{deleting ? "处理中…" : "确认删除"}</button></div>}
      >
        {deleteFolderTarget ? (
          <div className="folder-delete-options">
            <p>将删除“{deleteFolderTarget.name}”及其所有子文件夹。</p>
            {deleteFolderTarget.totalCount > 0 ? (
              <>
                <label><input type="radio" checked={deleteFolderStrategy === "move_to_uncategorized"} onChange={() => setDeleteFolderStrategy("move_to_uncategorized")} /><span><strong>把其中 {deleteFolderTarget.totalCount} 篇文献移到“未分类”</strong><small>推荐，PDF 和文献信息不会被删除。</small></span></label>
                <label className="danger-choice"><input type="radio" checked={deleteFolderStrategy === "delete_literature"} onChange={() => setDeleteFolderStrategy("delete_literature")} /><span><strong>同时把其中的文献移入回收站</strong><small>PDF、文献信息和关联关系保留 10 天。</small></span></label>
              </>
            ) : null}
          </div>
        ) : null}
      </Modal>

      <Modal
        open={Boolean(moveTarget)}
        title="移动文献"
        onClose={() => setMoveTarget(null)}
        footer={<div className="modal-actions"><button className="button button--secondary" onClick={() => setMoveTarget(null)}>取消</button><button className="button" disabled={saving} onClick={() => void moveLiterature()}>{saving ? "移动中…" : "确认移动"}</button></div>}
      >
        {moveTarget ? (
          <div className="form-grid">
            <p className="field--full">“{moveTarget.title}”</p>
            <label className="field field--full"><span>目标文件夹</span><select value={moveFolderId ?? ""} onChange={(event) => setMoveFolderId(event.target.value || null)}><option value="">未分类</option><FolderOptions folders={folderOverview.folders} /></select></label>
          </div>
        ) : null}
      </Modal>

      <Modal
        open={Boolean(editForm)}
        title="编辑文献信息"
        onClose={() => setEditForm(null)}
        footer={<div className="modal-actions"><button className="button button--secondary" onClick={() => setEditForm(null)}>取消</button><button className="button" disabled={saving || !editForm?.title.trim()} onClick={() => void saveEdit()}>{saving ? "保存中…" : "保存修改"}</button></div>}
      >
        {editForm ? <LiteratureForm form={editForm} folders={folderOverview.folders} includeContent={false} onChange={(patch) => setEditForm({ ...editForm, ...patch })} /> : null}
      </Modal>

      <Modal
        open={cardModalOpen}
        title={editingCard ? "编辑知识卡片" : selected ? `基于“${selected.title}”新建知识卡片` : "新建知识卡片"}
        onClose={() => { setCardModalOpen(false); setEditingCard(null); }}
        footer={<div className="modal-actions"><button className="button button--secondary" onClick={() => { setCardModalOpen(false); setEditingCard(null); }}>取消</button><button className="button" disabled={saving || !cardForm.title.trim()} onClick={() => void saveCard()}>{saving ? "保存中…" : "保存卡片"}</button></div>}
      >
        <div className="form-grid">
          <label className="field field--full"><span>卡片标题</span><input value={cardForm.title} onChange={(event) => setCardForm({ ...cardForm, title: event.target.value })} /></label>
          <div className="field field--full"><span>核心摘要</span><TextEditor value={cardForm.summary} onChange={(summary) => setCardForm({ ...cardForm, summary })} rows={5} /></div>
          <div className="field field--full"><span>卡片正文</span><TextEditor value={cardForm.content} onChange={(content) => setCardForm({ ...cardForm, content })} rows={10} /></div>
          <label className="field field--full"><span>标签（逗号分隔）</span><input value={cardForm.tags} onChange={(event) => setCardForm({ ...cardForm, tags: event.target.value })} /></label>
          <ProjectChecklist projects={projects} selectedIds={cardForm.projectIds} onChange={(projectIds) => setCardForm({ ...cardForm, projectIds })} />
        </div>
      </Modal>

      <Modal
        open={literatureProjectsOpen}
        title="关联科研项目"
        onClose={() => !saving && setLiteratureProjectsOpen(false)}
        footer={<div className="modal-actions"><button className="button button--secondary" disabled={saving} onClick={() => setLiteratureProjectsOpen(false)}>取消</button><button className="button" disabled={saving} onClick={() => void saveLiteratureProjects()}>{saving ? "保存中…" : "保存关联"}</button></div>}
      >
        <ProjectChecklist projects={projects} selectedIds={linkedProjectIds} onChange={setLinkedProjectIds} />
      </Modal>

      <Modal
        open={drafts.length > 0}
        title="PDF 文献信息识别"
        onClose={closeRecognition}
        footer={activeDraft ? (
          <div className="literature-recognition__footer">
            <span>{drafts.filter((draft) => draft.saved).length} / {drafts.length} 已保存</span>
            <div><button className="button button--secondary" disabled={retryingRecognition || saving} onClick={closeRecognition}>关闭</button><button className="button button--secondary" disabled={retryingRecognition || saving || activeDraft.saved} onClick={() => void retryOnlineRecognition()}><RefreshCw size={16} />{retryingRecognition ? "校验中…" : "重新联网校验"}</button><button className="button button--secondary" disabled={retryingRecognition || saving || activeDraft.saved} onClick={() => void saveAllDrafts()}>保存全部</button><button className="button" disabled={retryingRecognition || saving || activeDraft.saved || !activeDraft.title.trim()} onClick={() => void saveCurrentDraft()}>{activeDraft.saved ? <><CheckCircle2 size={16} />已保存</> : saving ? "保存中…" : "保存当前"}</button></div>
          </div>
        ) : null}
      >
        {activeDraft ? (
          <div className="literature-recognition">
            <aside className="recognition-sidebar">
              <div className="recognition-sidebar__summary"><BookOpen size={21} /><span><strong>{drafts.length} 个 PDF</strong><small>待确认</small></span></div>
              <div className="recognition-file-list">
                {drafts.map((draft, index) => <button key={`${draft.sourcePath}-${index}`} className={draftIndex === index ? "active" : ""} onClick={() => setDraftIndex(index)}><span>{draft.detection.fileName}</span>{draft.saved ? <CheckCircle2 size={15} /> : <ConfidenceBadge value={draft.detection.overallConfidence} compact />}</button>)}
              </div>
              <ToolStatus detection={activeDraft.detection} />
            </aside>
            <LiteratureRecognitionPreview key={activeDraft.sourcePath} sourcePath={activeDraft.sourcePath} pageCount={activeDraft.detection.pageCount} />
            <section className={activeDraft.saved ? "recognition-form recognition-form--saved" : "recognition-form"}>
              <div className="recognition-overview"><div><strong>{activeDraft.detection.fileName}</strong><small>{activeDraft.detection.pageCount} 页 · {activeDraft.detection.scanLikely ? "疑似扫描版" : "检测到文字层"}</small></div><ConfidenceBadge value={activeDraft.detection.overallConfidence} /></div>
              {activeDraft.detection.warnings.length ? <WarningList warnings={activeDraft.detection.warnings} /> : null}
              <fieldset disabled={retryingRecognition || saving || activeDraft.saved} style={{ border: 0, padding: 0, margin: 0, minWidth: 0 }}>
                <LiteratureForm form={activeDraft} folders={folderOverview.folders} detection={activeDraft.detection} onChange={updateDraft} />
              </fieldset>
            </section>
          </div>
        ) : null}
      </Modal>
    </>
  );
}


export function AllKnowledgeCardsModal({ open, focusCardId, onClose }: { open: boolean; focusCardId?: string | null; onClose: () => void }) {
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
          args: { offset: 0, limit: allKnowledgeCardsPageSize, query: null, tag: null, projectId: null, sourceLiteratureId: null },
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
          limit: allKnowledgeCardsPageSize,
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
            tags: splitStructuredList(form.tags),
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
            tags: splitStructuredList(form.tags),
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

function ProjectChecklist({ projects, selectedIds, onChange }: { projects: ProjectChoice[]; selectedIds: string[]; onChange: (ids: string[]) => void }) {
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

function FolderTreeNode({
  folder,
  depth,
  selectedId,
  expanded,
  foldersByParent,
  onSelect,
  onToggle,
  onContextMenu,
}: {
  folder: LiteratureFolder;
  depth: number;
  selectedId: string | null;
  expanded: Set<string>;
  foldersByParent: Map<string | null, LiteratureFolder[]>;
  onSelect: (id: string) => void;
  onToggle: (id: string) => void;
  onContextMenu: (event: ReactMouseEvent<HTMLElement>, folder: LiteratureFolder) => void;
}) {
  const children = foldersByParent.get(folder.id) ?? [];
  const isExpanded = expanded.has(folder.id);
  return (
    <div className="folder-tree-node">
      <div
        className={selectedId === folder.id ? "folder-tree-row active" : "folder-tree-row"}
        style={{ paddingLeft: `${6 + depth * 15}px` }}
        onContextMenu={(event) => onContextMenu(event, folder)}
        title="右键打开文件夹操作"
      >
        {children.length ? <button className="folder-caret" data-tooltip={isExpanded ? "收起子文件夹" : "展开子文件夹"} aria-label={isExpanded ? "收起子文件夹" : "展开子文件夹"} onClick={() => onToggle(folder.id)}>{isExpanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />}</button> : <span className="folder-caret-spacer" />}
        <button className="folder-name-button" onClick={() => onSelect(folder.id)}><Folder size={15} /><span>{folder.name}</span></button>
      </div>
      {isExpanded ? children.map((child) => <FolderTreeNode key={child.id} folder={child} depth={depth + 1} selectedId={selectedId} expanded={expanded} foldersByParent={foldersByParent} onSelect={onSelect} onToggle={onToggle} onContextMenu={onContextMenu} />) : null}
    </div>
  );
}

function FolderOptions({ folders, excludedIds = new Set<string>() }: { folders: LiteratureFolder[]; excludedIds?: Set<string> }) {
  const byParent = new Map<string | null, LiteratureFolder[]>();
  for (const folder of folders) {
    if (excludedIds.has(folder.id)) continue;
    const items = byParent.get(folder.parentId) ?? [];
    items.push(folder);
    byParent.set(folder.parentId, items);
  }
  for (const items of byParent.values()) items.sort((a, b) => a.name.localeCompare(b.name, "zh-CN", { numeric: true, sensitivity: "base" }));
  const render = (parentId: string | null, depth: number): ReactNode[] => (byParent.get(parentId) ?? []).flatMap((folder) => [
    <option key={folder.id} value={folder.id}>{`${"　".repeat(depth)}${depth ? "└ " : ""}${folder.name}`}</option>,
    ...render(folder.id, depth + 1),
  ]);
  return <>{render(null, 0)}</>;
}

function LiteratureForm({
  form,
  folders,
  onChange,
  detection,
  includeContent = Boolean(detection),
}: {
  form: LiteratureFields;
  folders: LiteratureFolder[];
  onChange: (patch: Partial<LiteratureFields>) => void;
  detection?: LiteratureDetection;
  includeContent?: boolean;
}) {
  if (detection) detection = prepareLiteratureRecognitionRetry(detection, form);
  return (
    <div className={detection ? "form-grid recognition-fields" : "form-grid"}>
      <label className={detection ? fieldClass(detection.title.confidence, "field field--full") : "field field--full"}>{detection ? <FieldLabel label="论文题目" field={detection.title} /> : <span>论文题目</span>}<input value={form.title} onChange={(event) => onChange({ title: event.target.value })} /></label>
      <AuthorEditor
        authors={form.authors}
        detected={detection?.authorDetails}
        onChange={(authors) => onChange({ authors })}
      />
      <label className={detection ? fieldClass(detection.year.confidence, "field") : "field"}>{detection ? <FieldLabel label="出版年份" field={detection.year} /> : <span>出版年份</span>}<input inputMode="numeric" value={form.yearText} onChange={(event) => onChange({ yearText: event.target.value })} /></label>
      <label className={detection ? fieldClass(detection.documentType.confidence, "field") : "field"}>{detection ? <FieldLabel label="文献类型" field={detection.documentType} /> : <span>文献类型</span>}<select value={form.documentType} onChange={(event) => onChange({ documentType: event.target.value as LiteratureDocumentType })}>{documentTypeOptions()}</select></label>
      <label className="field field--full"><span>所属文件夹</span><select value={form.folderId ?? ""} onChange={(event) => onChange({ folderId: event.target.value || null })}><option value="">未分类</option><FolderOptions folders={folders} /></select></label>
      <label className={detection ? fieldClass(detection.journal.confidence, "field field--full") : "field field--full"}>{detection ? <FieldLabel label="期刊 / 会议 / 学位授予单位" field={detection.journal} /> : <span>期刊 / 会议 / 学位授予单位</span>}<input value={form.journal} onChange={(event) => onChange({ journal: event.target.value })} /></label>
      <label className={detection ? fieldClass(detection.doi.confidence, "field field--full") : "field field--full"}>{detection ? <FieldLabel label="DOI" field={detection.doi} /> : <span>DOI</span>}<input value={form.doi} onChange={(event) => onChange({ doi: event.target.value })} /></label>
      <label className={detection ? fieldClass(detection.keywords.confidence, "field field--full") : "field field--full"}>{detection ? <FieldLabel label="关键词（逗号分隔）" field={detection.keywords} /> : <span>关键词（逗号分隔）</span>}<input value={form.keywordsText} onChange={(event) => onChange({ keywordsText: event.target.value })} /></label>
      {includeContent ? (
        <div className={detection ? fieldClass(detection.abstractText.confidence, "field field--full") : "field field--full"}>{detection ? <FieldLabel label="摘要（纯文本）" field={detection.abstractText} /> : <span>摘要（纯文本）</span>}<TextEditor value={form.abstractText} onChange={(abstractText) => onChange({ abstractText })} rows={8} /></div>
      ) : null}
    </div>
  );
}

function AuthorEditor({
  authors,
  detected,
  onChange,
}: {
  authors: LiteratureAuthor[];
  detected?: DetectedAuthorField;
  onChange: (authors: LiteratureAuthor[]) => void;
}) {
  const rows = ensureAuthorRows(authors);
  const updateAuthor = (index: number, name: string) => {
    onChange(rows.map((author, itemIndex) => itemIndex === index
      ? { ...author, name, source: "人工确认" }
      : author));
  };
  const removeAuthor = async (index: number) => {
    const label = rows[index]?.name.trim() || `作者 ${index + 1}`;
    if (!(await confirmDelete(`确定删除“${label}”吗？保存文献信息后该作者将被移除。`))) return;
    const next = rows.filter((_, itemIndex) => itemIndex !== index);
    onChange(next.length ? next : [emptyAuthor()]);
  };
  return (
    <div className={detected ? fieldClass(detected.confidence, "field field--full author-editor-field") : "field field--full author-editor-field"}>
      {detected ? <FieldLabel label="作者" field={detected} /> : <span>作者</span>}
      <div className="author-editor">
        {rows.map((author, index) => (
          <div className="author-editor-row" key={index}>
            <span className="author-index">{index + 1}</span>
            <label><span>姓名</span><input value={author.name} onChange={(event) => updateAuthor(index, event.target.value)} placeholder="作者姓名" /></label>
            <button type="button" className="icon-button icon-button--danger" data-tooltip="删除作者" aria-label="删除作者" onClick={() => void removeAuthor(index)}><Trash2 size={15} /></button>
          </div>
        ))}
        <button type="button" className="button button--secondary button--small author-add-button" onClick={() => onChange([...rows, emptyAuthor()])}><Plus size={14} />添加作者</button>
      </div>
      <small className="form-help">保存完整作者顺序；详情页显示前三位。</small>
    </div>
  );
}

function AuthorSummary({ authors, legacyAuthors }: { authors: LiteratureAuthor[]; legacyAuthors: string[] }) {
  const normalized = ensureAuthorRows(authors, legacyAuthors).filter((author) => author.name.trim());
  if (!normalized.length) return <p className="literature-author-summary">作者待核对</p>;
  const visible = normalized.slice(0, 3);
  const remaining = normalized.length - visible.length;
  return (
    <div className="literature-author-summary" aria-label={`作者：${normalized.map((author) => author.name).join("、")}`}>
      {visible.map((author, index) => <span key={`${author.name}-${index}`}>{author.name}</span>)}
      {remaining > 0 ? <button type="button" data-tooltip={normalized.slice(3).map((author) => author.name).join("、")} aria-label={`查看其余 ${remaining} 位作者`}>+{remaining}</button> : null}
    </div>
  );
}

function FieldLabel({ label, field }: { label: string; field: DetectedTextField | DetectedListField | DetectedAuthorField | DetectedYearField }) {
  return <span className="recognition-field-label"><span>{label}</span><span><small>{field.source}</small>{field.source === "人工确认" ? <small>已修改</small> : <ConfidenceBadge value={field.confidence} compact />}</span></span>;
}


function ReadingProgressBadge({ item }: { item: LiteratureItem }) {
  const percent = Math.round(Math.max(0, Math.min(1, item.readingProgress || 0)) * 100);
  const label = item.readingStatus === "read"
    ? "已读"
    : item.readingStatus === "reading"
      ? `阅读中 ${percent}%`
      : "未读";
  return (
    <span className={`reading-progress-chip reading-progress-chip--${item.readingStatus}`}>
      {label}
    </span>
  );
}

function ConfidenceBadge({ value, compact = false }: { value: number; compact?: boolean }) {
  const percent = Math.round(Math.max(0, Math.min(1, value)) * 100);
  return <span title="这是识别规则的参考评分，不是字段正确率；请结合原文核对。" className={`confidence-chip confidence-chip--${confidenceClass(value)}${compact ? " confidence-chip--compact" : ""}`}>{compact ? `${percent}%` : `参考分 ${percent}% · ${confidenceLabel(value)}`}</span>;
}

function WarningList({ warnings }: { warnings: string[] }) {
  return <div className="recognition-warnings"><AlertTriangle size={17} /><div>{warnings.map((warning) => <p key={warning}>{warning}</p>)}</div></div>;
}

function ToolStatus({ detection }: { detection: LiteratureDetection }) {
  const { toolStatus } = detection;
  return (
    <div className="recognition-tools">
      <strong>本机识别工具</strong>
      <span className={toolStatus.pdftotextAvailable ? "ready" : "missing"}>文字/版面：{toolStatus.pdftotextAvailable ? "可用" : "基础模式"}</span>
      <span className={toolStatus.ocrReady ? "ready" : "missing"}>扫描版 OCR：{toolStatus.ocrReady ? "可用" : "未就绪"}</span>
      <span className={toolStatus.chineseOcrAvailable ? "ready" : "missing"}>中文 OCR：{toolStatus.chineseOcrAvailable ? "语言模型可用" : "缺少语言模型"}</span>
      {detection.onlineVerification ? (
        <span className={detection.onlineVerification.status === "matched" ? "ready" : "missing"}>
          在线权威校验：{onlineVerificationLabel(detection.onlineVerification.status)}
        </span>
      ) : null}
      {!toolStatus.ocrReady ? <small>无文字层 PDF 需 Poppler + Tesseract。</small> : !toolStatus.chineseOcrAvailable ? <small>中文 OCR 缺少 chi_sim。</small> : null}
      {detection.onlineVerification?.status === "matched" ? <small>Crossref 匹配度 {Math.round(detection.onlineVerification.matchScore * 100)}%；PDF 原文件未上传。</small> : null}
      {detection.onlineVerification?.notes.map((note) => <small key={note}>{note}</small>)}
      {detection.onlineVerification?.status !== "matched" && detection.onlineVerification?.canonicalTitle ? (
        <small>候选文献：{detection.onlineVerification.canonicalTitle}<br />候选 DOI：{detection.onlineVerification.canonicalDoi || "未提供"}</small>
      ) : null}
      <small>修正 DOI、题目或作者后，可点击“重新联网校验”。参考评分不代表识别准确率。</small>
    </div>
  );
}

function onlineVerificationLabel(status: NonNullable<LiteratureDetection["onlineVerification"]>["status"]) {
  return ({
    matched: "已匹配",
    "no-match": "未找到可信匹配",
    conflict: "发现冲突，未覆盖",
    unavailable: "网络不可用，已回退本地",
    skipped: "本次未执行在线检索",
  } as const)[status];
}

function detectionToDraft(detection: LiteratureDetection, folderId: string | null): LiteratureDraft {
  return {
    sourcePath: detection.sourcePath,
    title: detection.title.value,
    authors: ensureAuthorRows(detection.authorDetails.value, detection.authors.value),
    yearText: detection.year.value?.toString() ?? "",
    journal: detection.journal.value,
    doi: detection.doi.value,
    abstractText: detection.abstractText.value,
    keywordsText: detection.keywords.value.join("，"),
    documentType: normalizeDocumentType(detection.documentType.value),
    note: "",
    folderId,
    detection,
    originalDetection: detection,
    saved: false,
  };
}

function buildRecognitionMetadata(draft: LiteratureDraft) {
  const detection = prepareLiteratureRecognitionRetry(draft.detection, draft);
  const originalDetection = draft.originalDetection;
  const finalAuthors = normalizeAuthorDetails(draft.authors);
  const finalKeywords = splitStructuredList(draft.keywordsText);
  const correctedFields = [
    draft.title.trim() !== originalDetection.title.value.trim() ? "title" : "",
    JSON.stringify(finalAuthors) !== JSON.stringify(normalizeAuthorDetails(originalDetection.authorDetails.value)) ? "authors" : "",
    parseYear(draft.yearText) !== originalDetection.year.value ? "year" : "",
    draft.journal.trim() !== originalDetection.journal.value.trim() ? "journal" : "",
    draft.doi.trim() !== originalDetection.doi.value.trim() ? "doi" : "",
    draft.abstractText.trim() !== originalDetection.abstractText.value.trim() ? "abstract" : "",
    JSON.stringify(finalKeywords) !== JSON.stringify(originalDetection.keywords.value) ? "keywords" : "",
    draft.documentType !== normalizeDocumentType(originalDetection.documentType.value) ? "documentType" : "",
  ].filter((field) => {
    const key = field === "abstract" ? "abstractText" : field;
    return key && detection[key as "title" | "authors" | "year" | "journal" | "doi" | "abstractText" | "keywords" | "documentType"].source === "人工确认";
  });
  return JSON.stringify({
    recognition: {
      fileName: draft.detection.fileName,
      pageCount: draft.detection.pageCount,
      scanLikely: draft.detection.scanLikely,
      overallConfidence: detection.overallConfidence,
      title: detection.title,
      authors: detection.authors,
      authorDetails: detection.authorDetails,
      year: detection.year,
      journal: detection.journal,
      doi: detection.doi,
      abstractText: detection.abstractText,
      keywords: detection.keywords,
      documentType: detection.documentType,
      warnings: detection.warnings,
      toolStatus: draft.detection.toolStatus,
      onlineVerification: draft.detection.onlineVerification ?? null,
    },
    userConfirmed: true,
    originalRecognition: { ...originalDetection, sourcePath: undefined },
    confirmedAt: beijingNowIso(),
    correctedFields,
  });
}

function descendantFolderIds(rootId: string, folders: LiteratureFolder[]): string[] {
  const result: string[] = [];
  const stack = [rootId];
  while (stack.length) {
    const parent = stack.pop() as string;
    for (const folder of folders) {
      if (folder.parentId === parent) {
        result.push(folder.id);
        stack.push(folder.id);
      }
    }
  }
  return result;
}

function isFolderWithin(folderId: string, rootId: string, folders: LiteratureFolder[]) {
  return folderId === rootId || descendantFolderIds(rootId, folders).includes(folderId);
}

function emptyAuthor(): LiteratureAuthor {
  return {
    name: "",
    email: "",
    affiliation: "",
    isCorresponding: false,
    marker: "",
    confidence: 1,
    source: "人工录入",
  };
}

function ensureAuthorRows(details: LiteratureAuthor[], legacyAuthors: string[] = []): LiteratureAuthor[] {
  const normalized = normalizeAuthorDetails(details);
  if (normalized.length) return normalized;
  const legacy = legacyAuthors
    .map((name) => name.trim())
    .filter(Boolean)
    .map((name) => ({ ...emptyAuthor(), name, confidence: 0.5, source: "历史作者信息" }));
  return legacy.length ? legacy : [emptyAuthor()];
}

function normalizeAuthorDetails(authors: LiteratureAuthor[]): LiteratureAuthor[] {
  const result: LiteratureAuthor[] = [];
  for (const author of authors) {
    const name = author.name.trim();
    if (!name || result.some((item) => item.name.localeCompare(name, undefined, { sensitivity: "accent" }) === 0)) continue;
    result.push({
      name,
      email: author.email.trim(),
      affiliation: author.affiliation.trim(),
      isCorresponding: Boolean(author.isCorresponding),
      marker: author.marker.trim(),
      confidence: Math.max(0, Math.min(1, author.confidence ?? 1)),
      source: author.source.trim() || "人工录入",
    });
  }
  return result;
}

function authorNames(authors: LiteratureAuthor[]): string[] {
  return normalizeAuthorDetails(authors).map((author) => author.name);
}

function normalizeDocumentType(value: string): LiteratureDocumentType {
  return ["article", "thesis", "conference", "preprint", "other"].includes(value)
    ? value as LiteratureDocumentType
    : "other";
}

function parseYear(value: string): number | null {
  if (!value.trim()) return null;
  const year = Number(value);
  if (!Number.isInteger(year) || year < 1500 || year > 2100) throw new Error("出版年份应在 1500–2100 之间，或留空。");
  return year;
}

function splitStructuredList(value: string, preserveComma = false): string[] {
  const pattern = preserveComma ? /[\n;；、]+/ : /[,，;；、\n]+/;
  return Array.from(new Set(value.split(pattern).map((item) => item.trim()).filter(Boolean)));
}

function confidenceClass(value: number) {
  if (value >= 0.80) return "high";
  if (value >= 0.60) return "medium";
  return "low";
}

function confidenceLabel(value: number) {
  if (value >= 0.80) return "高";
  if (value >= 0.60) return "中";
  return "低";
}

function fieldClass(confidence: number, base: string) {
  return `${base} recognition-field recognition-field--${confidenceClass(confidence)}`;
}

function documentTypeLabel(value: LiteratureDocumentType) {
  return ({ article: "期刊论文", thesis: "学位论文", conference: "会议论文", preprint: "预印本", other: "其他" } as const)[value];
}

function documentTypeOptions() {
  return <><option value="article">期刊论文</option><option value="conference">会议论文</option><option value="thesis">学位论文</option><option value="preprint">预印本</option><option value="other">其他</option></>;
}

import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from "react";
import {
  Award,
  ChevronRight,
  Copy,
  File,
  FileText,
  Folder,
  FolderInput,
  FolderOpen,
  FolderPlus,
  History,
  Import,
  LoaderCircle,
  MoreHorizontal,
  Pencil,
  Plus,
  Trash2,
  UploadCloud,
} from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { useSearchParams } from "react-router";
import { EmptyState } from "../components/EmptyState";
import { FileActionMenu, type FileActionMenuItem } from "../components/FileActionMenu";
import { ErrorNotice } from "../components/ErrorNotice";
import { Modal } from "../components/Modal";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { TransientNotice } from "../components/TransientNotice";
import { useFileKeyboardShortcuts } from "../hooks/useFileKeyboardShortcuts";
import { command } from "../lib/backend";
import {
  archiveExtractNotice,
  extractArchiveToCurrentFolder,
  extractArchiveToSelectedFolder,
  isSupportedArchive,
} from "../lib/archiveExtraction";
import { requestConfirm } from "../lib/confirm";
import { NEW_FILE_TEMPLATES, type NewFileKind } from "../lib/newFileTemplates";
import { selectDroppedFilePaths, subscribeFileDrop } from "../lib/pdfDrop";
import { formatBeijingDateTime } from "../lib/timezone";
import type {
  CompetitionFileFolder,
  CompetitionFileItem,
  CompetitionFileRole,
  CompetitionFilesImportResult,
  CompetitionProject,
  FileVersion,
} from "../types";

type FolderCrumb = { id: string; name: string };

function buildCompetitionFolderCrumbs(folders: CompetitionFileFolder[], folderId: string | null) {
  if (!folderId) return [] as FolderCrumb[];
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const chain: FolderCrumb[] = [];
  const seen = new Set<string>();
  let cursor: string | null = folderId;
  while (cursor && !seen.has(cursor)) {
    seen.add(cursor);
    const folder = byId.get(cursor);
    if (!folder) break;
    chain.unshift({ id: folder.id, name: folder.name });
    cursor = folder.parentId;
  }
  return chain;
}
type RenameTarget = { kind: "folder" | "file" | "project"; id: string; name: string };
type MoveTarget = { kind: "folder" | "file"; id: string; name: string };
type BrowserTarget = MoveTarget;

const formatBytes = (value: number) => {
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
  if (value < 1024 * 1024 * 1024) return `${(value / 1024 / 1024).toFixed(1)} MB`;
  return `${(value / 1024 / 1024 / 1024).toFixed(2)} GB`;
};

function baseName(name: string) {
  const index = name.lastIndexOf(".");
  return index > 0 ? name.slice(0, index) : name;
}

function buildFolderLabels(folders: CompetitionFileFolder[]) {
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const labels = new Map<string, string>();
  const resolve = (folder: CompetitionFileFolder, visiting = new Set<string>()): string => {
    const cached = labels.get(folder.id);
    if (cached) return cached;
    if (visiting.has(folder.id)) return folder.name;
    visiting.add(folder.id);
    const parent = folder.parentId ? byId.get(folder.parentId) : undefined;
    const label = parent ? `${resolve(parent, visiting)} / ${folder.name}` : folder.name;
    labels.set(folder.id, label);
    return label;
  };
  folders.forEach((folder) => resolve(folder));
  return labels;
}

function folderDescendants(folders: CompetitionFileFolder[], rootId: string): Set<string> {
  const children = new Map<string, string[]>();
  for (const folder of folders) {
    if (!folder.parentId) continue;
    const ids = children.get(folder.parentId) ?? [];
    ids.push(folder.id);
    children.set(folder.parentId, ids);
  }
  const descendants = new Set<string>();
  const queue = [...(children.get(rootId) ?? [])];
  while (queue.length) {
    const id = queue.shift();
    if (!id || descendants.has(id)) continue;
    descendants.add(id);
    queue.push(...(children.get(id) ?? []));
  }
  return descendants;
}

export function CompetitionProjectsPage() {
  const [searchParams] = useSearchParams();
  const requestedCompetitionId = searchParams.get("competition");
  const requestedRole: CompetitionFileRole = searchParams.get("role") === "certificate" ? "certificate" : "code";
  const requestedFolderId = searchParams.get("folder");
  const requestedFileId = searchParams.get("file") ?? "";
  const deepLinkFolderAppliedRef = useRef(false);
  const [items, setItems] = useState<CompetitionProject[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(requestedCompetitionId);
  const [loading, setLoading] = useState(true);
  const [detailLoading, setDetailLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [dragActive, setDragActive] = useState(false);
  const [activeRole, setActiveRole] = useState<CompetitionFileRole>(requestedRole);
  const [folders, setFolders] = useState<CompetitionFileFolder[]>([]);
  const [allFolders, setAllFolders] = useState<CompetitionFileFolder[]>([]);
  const [files, setFiles] = useState<CompetitionFileItem[]>([]);
  const [crumbs, setCrumbs] = useState<FolderCrumb[]>([]);
  const [createOpen, setCreateOpen] = useState(false);
  const [createName, setCreateName] = useState("");
  const [folderOpen, setFolderOpen] = useState(false);
  const [folderName, setFolderName] = useState("");
  const [folderParentId, setFolderParentId] = useState<string | null>(null);
  const [renameTarget, setRenameTarget] = useState<RenameTarget | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [moveTarget, setMoveTarget] = useState<MoveTarget | null>(null);
  const [moveFolderId, setMoveFolderId] = useState("");
  const [historyFile, setHistoryFile] = useState<CompetitionFileItem | null>(null);
  const [versions, setVersions] = useState<FileVersion[]>([]);
  const [historyBusy, setHistoryBusy] = useState(false);
  const [selectedEntry, setSelectedEntry] = useState<BrowserTarget | null>(null);
  const [actionMenu, setActionMenu] = useState<{
    target: BrowserTarget;
    anchor: HTMLElement;
    point: { x: number; y: number } | null;
  } | null>(null);
  const [backgroundMenu, setBackgroundMenu] = useState<{ x: number; y: number } | null>(null);
  const [copyFile, setCopyFile] = useState<CompetitionFileItem | null>(null);
  const mountedRef = useRef(true);
  const requestRef = useRef(0);
  const lastAutoFileSyncAtRef = useRef(0);
  const selected = useMemo(() => items.find((item) => item.id === selectedId) ?? null, [items, selectedId]);
  const currentFolderId = activeRole === "code" ? crumbs.at(-1)?.id ?? null : null;
  const currentFolderRef = useRef<string | null>(null);
  const roleRef = useRef<CompetitionFileRole>("code");
  const selectedRef = useRef<string | null>(null);
  const folderLabels = useMemo(() => buildFolderLabels(allFolders), [allFolders]);
  const moveFolderOptions = useMemo(() => {
    if (moveTarget?.kind !== "folder") return allFolders;
    const excluded = folderDescendants(allFolders, moveTarget.id);
    excluded.add(moveTarget.id);
    return allFolders.filter((folder) => !excluded.has(folder.id));
  }, [allFolders, moveTarget]);
  const selectedFile = selectedEntry?.kind === "file"
    ? files.find((file) => file.id === selectedEntry.id) ?? null
    : null;
  const selectedFolder = selectedEntry?.kind === "folder"
    ? folders.find((folder) => folder.id === selectedEntry.id) ?? null
    : null;

  useEffect(() => {
    currentFolderRef.current = currentFolderId;
    setSelectedEntry(null);
    setActionMenu(null);
    setBackgroundMenu(null);
    setCopyFile(null);
  }, [currentFolderId]);
  useEffect(() => {
    roleRef.current = activeRole;
    setSelectedEntry(null);
    setActionMenu(null);
    setCopyFile(null);
  }, [activeRole]);
  useEffect(() => {
    selectedRef.current = selectedId;
    setSelectedEntry(null);
    setActionMenu(null);
    setCopyFile(null);
  }, [selectedId]);

  const loadProjects = useCallback(async (preferredId?: string) => {
    const requestId = ++requestRef.current;
    setLoading(true);
    setError("");
    try {
      const nextItems = await command<CompetitionProject[]>("competition_projects_all");
      if (!mountedRef.current || requestId !== requestRef.current) return;
      setItems(nextItems);
      setSelectedId((current) => {
        const target = preferredId ?? current;
        return nextItems.some((item) => item.id === target) ? target : nextItems[0]?.id ?? null;
      });
    } catch (cause) {
      if (mountedRef.current && requestId === requestRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (mountedRef.current && requestId === requestRef.current) setLoading(false);
    }
  }, []);

  const loadDetail = useCallback(async () => {
    const competitionId = selectedRef.current;
    if (!competitionId) {
      setFolders([]);
      setAllFolders([]);
      setFiles([]);
      return;
    }
    setDetailLoading(true);
    setError("");
    try {
      const role = roleRef.current;
      const folderId = role === "code" ? currentFolderRef.current : null;
      const requests: Promise<unknown>[] = [
        command<CompetitionFileItem[]>("competition_files_list", { competitionId, fileRole: role, folderId }),
      ];
      if (role === "code") {
        requests.push(command<CompetitionFileFolder[]>("competition_file_folders_list", { competitionId, parentId: folderId }));
        requests.push(command<CompetitionFileFolder[]>("competition_file_folders_all", { competitionId }));
      }
      const results = await Promise.all(requests);
      if (!mountedRef.current || competitionId !== selectedRef.current || role !== roleRef.current || folderId !== (role === "code" ? currentFolderRef.current : null)) return;
      setFiles(results[0] as CompetitionFileItem[]);
      setFolders(role === "code" ? results[1] as CompetitionFileFolder[] : []);
      setAllFolders(role === "code" ? results[2] as CompetitionFileFolder[] : []);
    } catch (cause) {
      if (mountedRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (mountedRef.current) setDetailLoading(false);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    void loadProjects(requestedCompetitionId ?? undefined);
    return () => {
      mountedRef.current = false;
      requestRef.current += 1;
    };
  }, [loadProjects, requestedCompetitionId]);

  useEffect(() => {
    if (requestedCompetitionId) setSelectedId(requestedCompetitionId);
    setActiveRole(requestedRole);
    deepLinkFolderAppliedRef.current = false;
  }, [requestedCompetitionId, requestedRole]);

  useEffect(() => {
    currentFolderRef.current = null;
    setCrumbs([]);
  }, [selectedId, activeRole]);

  useEffect(() => {
    void loadDetail();
  }, [loadDetail, selectedId, activeRole, currentFolderId]);

  useEffect(() => {
    if (!selectedId) return;
    let disposed = false;
    let syncing = false;
    lastAutoFileSyncAtRef.current = 0;
    const competitionId = selectedId;
    const syncFromDisk = async () => {
      const now = Date.now();
      if (disposed || syncing || now - lastAutoFileSyncAtRef.current < 2_000) return;
      syncing = true;
      lastAutoFileSyncAtRef.current = now;
      try {
        const changed = await command<number>("competition_workspace_sync", { competitionId });
        if (disposed || !mountedRef.current || competitionId !== selectedRef.current || changed <= 0) return;
        await loadDetail();
        if (!disposed && mountedRef.current && competitionId === selectedRef.current) {
          setNotice(`已自动发现并同步 ${changed} 项竞赛文件变更。`);
        }
      } catch (cause) {
        if (!disposed && mountedRef.current && competitionId === selectedRef.current) {
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      } finally {
        syncing = false;
      }
    };
    const handleWindowFocus = () => {
      void syncFromDisk();
    };
    const handleVisibilityChange = () => {
      if (document.visibilityState === "visible") void syncFromDisk();
    };
    window.addEventListener("focus", handleWindowFocus);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    void syncFromDisk();
    return () => {
      disposed = true;
      window.removeEventListener("focus", handleWindowFocus);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [loadDetail, selectedId]);

  useEffect(() => {
    if (activeRole !== "code" || !requestedFolderId || !allFolders.length || deepLinkFolderAppliedRef.current) return;
    const chain = buildCompetitionFolderCrumbs(allFolders, requestedFolderId);
    if (chain.at(-1)?.id !== requestedFolderId) return;
    deepLinkFolderAppliedRef.current = true;
    setCrumbs(chain);
  }, [activeRole, allFolders, requestedFolderId]);

  useEffect(() => {
    if (!requestedFileId) return;
    const file = files.find((item) => item.id === requestedFileId);
    if (!file) return;
    setSelectedEntry({ kind: "file", id: file.id, name: file.displayName });
    const frame = window.requestAnimationFrame(() => {
      globalThis.document
        .querySelector<HTMLElement>(`[data-competition-file-id="${CSS.escape(file.id)}"]`)
        ?.scrollIntoView({ block: "center", behavior: "smooth" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [files, requestedFileId]);


  const importPaths = useCallback(async (candidatePaths: string[]) => {
    const competitionId = selectedRef.current;
    if (!competitionId || busy) return;
    const selection = selectDroppedFilePaths(candidatePaths);
    if (!selection.paths.length) return;
    setBusy(true);
    setError("");
    try {
      const role = roleRef.current;
      const result = await command<CompetitionFilesImportResult>("competition_files_import", {
        input: {
          competitionId,
          fileRole: role,
          folderId: role === "code" ? currentFolderRef.current : null,
          paths: selection.paths,
        },
      });
      await Promise.all([loadDetail(), loadProjects(competitionId)]);
      const parts = [`成功导入 ${result.imported.length} 个文件`];
      if (result.importedFolderCount) parts.push(`${result.importedFolderCount} 个文件夹`);
      if (result.failures.length) parts.push(`${result.failures.length} 个失败`);
      if (selection.duplicateCount) parts.push(`忽略 ${selection.duplicateCount} 个重复路径`);
      setNotice(`${parts.join("，")}。`);
      if (result.failures.length) setError(result.failures.slice(0, 3).map((item) => `${item.path}：${item.error}`).join("\n"));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (mountedRef.current) {
        setBusy(false);
        setDragActive(false);
      }
    }
  }, [busy, loadDetail, loadProjects]);

  const chooseFiles = async () => {
    if (!selectedId) return;
    const selectedPaths = await open({
      multiple: true,
      directory: false,
      title: activeRole === "code" ? "上传代码文件" : "上传获奖证书",
    });
    if (!selectedPaths) return;
    await importPaths(Array.isArray(selectedPaths) ? selectedPaths : [selectedPaths]);
  };

  const chooseFolders = async () => {
    if (!selectedId || activeRole !== "code") return;
    const selectedPaths = await open({
      multiple: true,
      directory: true,
      title: "导入代码文件夹",
    });
    if (!selectedPaths) return;
    await importPaths(Array.isArray(selectedPaths) ? selectedPaths : [selectedPaths]);
  };

  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void subscribeFileDrop({
      onActiveChange: (active) => {
        if (!disposed && !busy && selectedRef.current) setDragActive(active);
      },
      onDrop: (paths) => {
        if (!disposed) {
          if (!selectedRef.current) {
            setError("请先创建并选择一个竞赛项目，再拖入文件或代码文件夹。");
            return;
          }
          void importPaths(paths);
        }
      },
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    }).catch((cause) => {
      if (!disposed) setError(`文件拖拽监听初始化失败：${cause instanceof Error ? cause.message : String(cause)}`);
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, [busy, importPaths]);

  const createCompetition = async () => {
    if (!createName.trim() || busy) return;
    setBusy(true);
    try {
      const id = await command<string>("competition_project_create", { input: { name: createName.trim() } });
      setCreateOpen(false);
      setCreateName("");
      await loadProjects(id);
      setNotice("竞赛项目已创建，可稍后添加代码或证书。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const createFolder = async () => {
    if (!selectedId || !folderName.trim()) return;
    try {
      await command("competition_file_folder_create", {
        input: { competitionId: selectedId, parentId: folderParentId, name: folderName.trim() },
      });
      setFolderOpen(false);
      setFolderName("");
      setFolderParentId(null);
      await loadDetail();
      setNotice("代码文件夹已创建。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const openCreateFolder = (parentId: string | null) => {
    setFolderParentId(parentId);
    setFolderName("");
    setFolderOpen(true);
  };

  const createBlankFile = async (fileKind: NewFileKind, folderId: string | null) => {
    if (!selectedId || activeRole !== "code") return;
    setError("");
    setNotice("");
    try {
      const created = await command<CompetitionFileItem>("competition_file_blank_create", {
        competitionId: selectedId,
        folderId,
        fileKind,
      });
      await loadDetail();
      await loadProjects(selectedId);
      const target: BrowserTarget = { kind: "file", id: created.id, name: created.displayName };
      setSelectedEntry(folderId === currentFolderRef.current ? target : null);
      setRenameTarget(target);
      setRenameValue(baseName(created.displayName));
      setNotice(`已创建“${created.displayName}”，可立即修改名称。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const openFile = async (file: CompetitionFileItem) => {
    try {
      const path = await command<string>("competition_file_absolute_path", { id: file.id });
      await command("open_external_path", { path });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const revealFolder = async (folder: CompetitionFileFolder) => {
    try {
      await command("competition_file_folder_reveal", { id: folder.id });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const copyFilePath = async (file: CompetitionFileItem) => {
    try {
      const path = await command<string>("competition_file_absolute_path", { id: file.id });
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(path);
        setNotice("文件路径已复制。");
      } else {
        window.prompt("复制文件路径", path);
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const enterFolder = (folder: CompetitionFileFolder) => {
    setCrumbs((items) => [...items, { id: folder.id, name: folder.name }]);
  };

  const beginRename = (target: BrowserTarget) => {
    setRenameTarget(target);
    setRenameValue(target.kind === "file" ? baseName(target.name) : target.name);
  };

  const beginMove = (target: MoveTarget, folderId: string | null) => {
    setMoveTarget(target);
    setMoveFolderId(folderId ?? "");
  };

  const closeActionMenu = () => setActionMenu(null);

  const openActionMenu = (event: ReactMouseEvent<HTMLElement>, target: BrowserTarget) => {
    event.preventDefault();
    event.stopPropagation();
    setSelectedEntry(target);
    setActionMenu({
      target,
      anchor: event.currentTarget,
      point: event.type === "contextmenu" ? { x: event.clientX, y: event.clientY } : null,
    });
    setBackgroundMenu(null);
  };

  const openBackgroundMenu = (event: ReactMouseEvent<HTMLElement>) => {
    if (activeRole !== "code") return;
    event.preventDefault();
    setActionMenu(null);
    setSelectedEntry(null);
    setBackgroundMenu({ x: event.clientX, y: event.clientY });
  };

  const openHistory = async (file: CompetitionFileItem) => {
    if (file.fileRole !== "code") return;
    setHistoryFile(file);
    setHistoryBusy(true);
    setError("");
    try {
      setVersions(await command<FileVersion[]>("competition_file_versions_list", { fileId: file.id }));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setHistoryFile(null);
    } finally {
      setHistoryBusy(false);
    }
  };

  const restoreVersion = async (version: FileVersion) => {
    if (!historyFile || historyBusy) return;
    const confirmed = await requestConfirm({
      title: "恢复代码历史版本",
      message: `确认将“${historyFile.displayName}”恢复到版本 ${version.versionNo} 吗？当前代码内容会先同步到历史版本中。`,
      confirmLabel: "恢复此版本",
    });
    if (!confirmed) return;
    setHistoryBusy(true);
    setError("");
    try {
      await command("competition_file_version_restore", { versionId: version.id });
      setVersions(await command<FileVersion[]>("competition_file_versions_list", { fileId: historyFile.id }));
      await loadDetail();
      setNotice(`“${historyFile.displayName}”已恢复到版本 ${version.versionNo}。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setHistoryBusy(false);
    }
  };

  const revealFile = async (file: CompetitionFileItem) => {
    try {
      const path = await command<string>("competition_file_absolute_path", { id: file.id });
      await command("reveal_external_path", { path });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const duplicateFile = async (file: CompetitionFileItem) => {
    if (busy) return;
    setBusy(true);
    setError("");
    try {
      const duplicated = await command<CompetitionFileItem>("competition_file_duplicate", { id: file.id });
      await Promise.all([loadDetail(), loadProjects(selectedRef.current ?? undefined)]);
      setNotice(`已创建文件副本“${duplicated.displayName}”。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (mountedRef.current) setBusy(false);
    }
  };

  const saveRename = async () => {
    if (!renameTarget || !renameValue.trim()) return;
    try {
      if (renameTarget.kind === "project") {
        await command("competition_project_update", { input: { id: renameTarget.id, name: renameValue.trim() } });
        await loadProjects(renameTarget.id);
      } else if (renameTarget.kind === "folder") {
        await command("competition_file_folder_rename", { input: { id: renameTarget.id, name: renameValue.trim() } });
      } else {
        await command("competition_file_rename", { input: { id: renameTarget.id, newBaseName: renameValue.trim() } });
      }
      setRenameTarget(null);
      await loadDetail();
      setNotice("名称已更新。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const saveMove = async () => {
    if (!moveTarget) return;
    const targetFolderId = moveFolderId || null;
    try {
      if (moveTarget.kind === "folder") {
        await command("competition_file_folder_move", { input: { id: moveTarget.id, targetParentId: targetFolderId } });
      } else {
        await command("competition_file_move", { input: { id: moveTarget.id, targetFolderId } });
      }
      setMoveTarget(null);
      await loadDetail();
      setNotice("位置已更新。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteProject = async () => {
    if (!selected) return;
    const confirmed = await requestConfirm({
      title: "删除竞赛项目",
      message: `确定删除“${selected.name}”吗？\n\n竞赛项目、代码目录和证书会一起进入回收站。`,
      confirmLabel: "移至回收站",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await command("competition_project_delete", { id: selected.id });
      await loadProjects();
      setNotice("竞赛项目已移至回收站。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteFolder = async (folder: CompetitionFileFolder) => {
    const confirmed = await requestConfirm({
      title: "删除代码文件夹",
      message: `确定删除“${folder.name}”吗？\n\n其子文件夹和代码文件会一起进入回收站。`,
      confirmLabel: "移至回收站",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await command("competition_file_folder_delete", { id: folder.id });
      await loadDetail();
      await loadProjects(selectedId ?? undefined);
      setNotice("代码文件夹已移至回收站。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteFile = async (file: CompetitionFileItem) => {
    const confirmed = await requestConfirm({
      title: "删除竞赛文件",
      message: `确定删除“${file.displayName}”吗？文件会进入回收站。`,
      confirmLabel: "移至回收站",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await command("competition_file_delete", { id: file.id });
      await loadDetail();
      await loadProjects(selectedId ?? undefined);
      setSelectedEntry(null);
      setNotice("文件已移至回收站。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  useFileKeyboardShortcuts({
    enabled: Boolean(selectedId) && !detailLoading && !busy,
    onOpen: selectedFile
      ? () => void openFile(selectedFile)
      : selectedFolder
        ? () => enterFolder(selectedFolder)
        : undefined,
    onRename: selectedEntry ? () => beginRename(selectedEntry) : undefined,
    onDelete: selectedFile
      ? () => void deleteFile(selectedFile)
      : selectedFolder
        ? () => void deleteFolder(selectedFolder)
        : undefined,
    onCopy: selectedFile ? () => {
      setCopyFile(selectedFile);
      setNotice(`已复制“${selectedFile.displayName}”，按 Ctrl+V 创建副本。`);
    } : undefined,
    onPaste: copyFile ? () => void duplicateFile(copyFile) : undefined,
    onReveal: selectedFile
      ? () => void revealFile(selectedFile)
      : selectedFolder
        ? () => void revealFolder(selectedFolder)
        : undefined,
    onEscape: () => {
      setActionMenu(null);
      setBackgroundMenu(null);
      setSelectedEntry(null);
    },
  });

  const menuTarget = actionMenu?.target ?? null;
  const menuFile = menuTarget?.kind === "file"
    ? files.find((file) => file.id === menuTarget.id) ?? null
    : null;
  const menuFolder = menuTarget?.kind === "folder"
    ? folders.find((folder) => folder.id === menuTarget.id) ?? null
    : null;
  const newFileMenuItems = (folderId: string | null): FileActionMenuItem[] => NEW_FILE_TEMPLATES.map((template) => ({
    id: `new-${template.kind}`,
    label: template.label,
    icon: template.kind === "text" ? <File size={15} /> : <FileText size={15} />,
    dividerBefore: template.kind === "docx" || template.kind === "readme",
    onSelect: () => createBlankFile(template.kind, folderId),
  }));

  const extractArchive = async (file: CompetitionFileItem, chooseDestination = false) => {
    setError("");
    setNotice("");
    try {
      const path = await command<string>("competition_file_absolute_path", { id: file.id });
      const report = chooseDestination
        ? await extractArchiveToSelectedFolder(path)
        : await extractArchiveToCurrentFolder(path);
      if (!report) return;
      const competitionId = selectedRef.current;
      if (competitionId) {
        await command<number>("competition_workspace_sync", { competitionId });
        await loadDetail();
      }
      setNotice(archiveExtractNotice(report));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const actionMenuItems: FileActionMenuItem[] = menuFile ? [
    { id: "open", label: "打开", icon: <File size={15} />, shortcut: "Enter", onSelect: () => openFile(menuFile) },
    { id: "reveal", label: "打开所在文件夹", icon: <FolderOpen size={15} />, shortcut: "Alt+Enter", onSelect: () => revealFile(menuFile) },
    { id: "copy-path", label: "复制路径", icon: <Copy size={15} />, onSelect: () => copyFilePath(menuFile) },
    ...(isSupportedArchive(menuFile.extension, menuFile.displayName)
      ? [
          { id: "extract-here", label: "解压到当前文件夹", icon: <FolderOpen size={15} />, dividerBefore: true, onSelect: () => extractArchive(menuFile) } as FileActionMenuItem,
          { id: "extract-to", label: "解压到…", icon: <FolderOpen size={15} />, onSelect: () => extractArchive(menuFile, true) } as FileActionMenuItem,
        ]
      : []),
    { id: "duplicate", label: "复制文件为副本", icon: <Copy size={15} />, onSelect: () => duplicateFile(menuFile) },
    ...(menuFile.fileRole === "code" ? [{ id: "history", label: "历史版本", icon: <History size={15} />, onSelect: () => openHistory(menuFile) } as FileActionMenuItem] : []),
    { id: "rename", label: "重命名", icon: <Pencil size={15} />, shortcut: "F2", dividerBefore: true, onSelect: () => beginRename({ kind: "file", id: menuFile.id, name: menuFile.displayName }) },
    ...(menuFile.fileRole === "code" ? [{ id: "move", label: "移动", icon: <FolderInput size={15} />, onSelect: () => beginMove({ kind: "file", id: menuFile.id, name: menuFile.displayName }, menuFile.folderId) } as FileActionMenuItem] : []),
    { id: "delete", label: "删除", icon: <Trash2 size={15} />, shortcut: "Delete", danger: true, onSelect: () => deleteFile(menuFile) },
  ] : menuFolder ? [
    { id: "new-folder", label: "新建子文件夹", icon: <FolderPlus size={15} />, onSelect: () => openCreateFolder(menuFolder.id) },
    ...newFileMenuItems(menuFolder.id),
    { id: "open", label: "打开", icon: <Folder size={15} />, shortcut: "Enter", onSelect: () => enterFolder(menuFolder) },
    { id: "reveal", label: "打开文件夹位置", icon: <FolderOpen size={15} />, shortcut: "Alt+Enter", dividerBefore: true, onSelect: () => revealFolder(menuFolder) },
    { id: "rename", label: "重命名", icon: <Pencil size={15} />, shortcut: "F2", dividerBefore: true, onSelect: () => beginRename({ kind: "folder", id: menuFolder.id, name: menuFolder.name }) },
    { id: "move", label: "移动", icon: <FolderInput size={15} />, onSelect: () => beginMove({ kind: "folder", id: menuFolder.id, name: menuFolder.name }, menuFolder.parentId) },
    { id: "delete", label: "删除", icon: <Trash2 size={15} />, shortcut: "Delete", danger: true, onSelect: () => deleteFolder(menuFolder) },
  ] : [];
  const backgroundMenuItems: FileActionMenuItem[] = activeRole === "code" ? [
    { id: "new-folder", label: "新建文件夹", icon: <FolderPlus size={15} />, onSelect: () => openCreateFolder(currentFolderId) },
    ...newFileMenuItems(currentFolderId),
  ] : [];

  const renderFiles = () => (
    <section className="personal-file-section competition-browser-files">
      <header><strong>文件</strong><span>{files.length} 个</span></header>
      {files.length ? (
        <div className="personal-file-list">
          {files.map((file) => {
            const target: BrowserTarget = { kind: "file", id: file.id, name: file.displayName };
            return (
              <article
                key={file.id}
                data-competition-file-id={file.id}
                className={`${selectedEntry?.kind === "file" && selectedEntry.id === file.id ? "selected" : ""}${file.id === requestedFileId ? " search-context-focus" : ""}`.trim()}
                onContextMenu={(event) => openActionMenu(event, target)}
              >
                <button
                  className="personal-file-main"
                  onClick={() => setSelectedEntry(target)}
                  onDoubleClick={() => void openFile(file)}
                >
                  {file.fileRole === "certificate" ? <Award size={18} /> : <File size={18} />}
                  <span>
                    <strong>{file.displayName}</strong>
                    <small>{formatBytes(file.sizeBytes)} · {formatBeijingDateTime(file.modifiedAt)}{file.fileRole === "code" ? ` · ${file.versionCount} 个历史版本` : ""}</small>
                  </span>
                  <ChevronRight size={16} />
                </button>
                <div className="file-row-actions file-row-more-only">
                  <button
                    className="icon-button"
                    data-tooltip="更多操作"
                    aria-label={`${file.displayName} 的更多操作`}
                    onClick={(event) => openActionMenu(event, target)}
                  >
                    <MoreHorizontal size={16} />
                  </button>
                </div>
              </article>
            );
          })}
        </div>
      ) : (
        <EmptyState
          title={activeRole === "code" ? "当前代码文件夹为空" : "暂无获奖证书"}
        />
      )}
    </section>
  );


  return (
    <div className="page workspace-page competition-page">
      <PageHeader title="竞赛项目" actions={<button className="button" onClick={() => setCreateOpen(true)}><Plus size={16} />新建竞赛项目</button>} />
      <TransientNotice message={notice} onClose={() => setNotice("")} tone="success" />
      {error ? <ErrorNotice message={error} onRetry={() => { void loadProjects(selectedId ?? undefined); void loadDetail(); }} /> : null}
      <section className={`competition-global-workspace${dragActive ? " is-dragging" : ""}`}>
        {dragActive ? <div className="competition-drop-overlay"><UploadCloud size={40} /><strong>{activeRole === "code" ? "松开导入代码" : "松开导入证书"}</strong></div> : null}
        <aside className="split-list competition-project-list">
          <div className="split-list__header"><div><h2>竞赛项目</h2><small>{items.length} 个</small></div><button className="icon-button" data-tooltip="新建竞赛项目" onClick={() => setCreateOpen(true)}><Plus size={17} /></button></div>
          <div className="split-list__scroll">
            {loading ? <Skeleton lines={7} /> : items.length ? items.map((item) => (
              <button key={item.id} className={`${item.id === selectedId ? "active" : ""}${item.id === requestedCompetitionId ? " search-context-focus" : ""}`.trim()} onClick={() => setSelectedId(item.id)}>
                <strong>{item.name}</strong>
                <span>{item.codeFileCount} 个代码文件 · {item.certificateFileCount} 份证书</span>
              </button>
            )) : <EmptyState title="暂无竞赛项目" />}
          </div>
        </aside>
        <section className="split-detail competition-project-detail">
          {selected ? <>
            <div className="competition-project-detail__chrome">
              <div className="detail-heading competition-project-heading">
                <div><h2>{selected.name}</h2><span>创建于 {formatBeijingDateTime(selected.createdAt)}</span></div>
                <div className="detail-heading__actions"><button className="button button--secondary" onClick={() => { setRenameTarget({ kind: "project", id: selected.id, name: selected.name }); setRenameValue(selected.name); }}><Pencil size={16} />重命名</button><button className="button button--danger" onClick={() => void deleteProject()}><Trash2 size={16} />删除</button></div>
              </div>
              <div className="competition-role-tabs">
                <button className={activeRole === "code" ? "active" : ""} onClick={() => setActiveRole("code")}>代码文件</button>
                <button className={activeRole === "certificate" ? "active" : ""} onClick={() => setActiveRole("certificate")}>获奖证书</button>
              </div>
              <div className="competition-browser-toolbar">
                {activeRole === "code" ? <button className="button button--secondary" onClick={() => openCreateFolder(currentFolderId)}><FolderPlus size={16} />新建文件夹</button> : null}
                {activeRole === "code" ? <button className="button button--secondary" disabled={busy} onClick={() => void chooseFolders()}><Import size={16} />导入文件夹</button> : null}
                <button className="button" disabled={busy} onClick={() => void chooseFiles()}>{busy ? <LoaderCircle className="spin" size={16} /> : <Import size={16} />}{busy ? "导入中…" : activeRole === "code" ? "上传代码" : "上传证书"}</button>
              </div>
              {activeRole === "code" ? (
                <div className="file-folder-breadcrumb competition-code-breadcrumb">
                  <button className={!crumbs.length ? "active" : ""} onClick={() => setCrumbs([])}><Folder size={15} />代码根目录</button>
                  {crumbs.map((crumb, index) => <span key={crumb.id}><ChevronRight size={14} /><button className={index === crumbs.length - 1 ? "active" : ""} onClick={() => setCrumbs((items) => items.slice(0, index + 1))}>{crumb.name}</button></span>)}
                </div>
              ) : null}
            </div>
            <div className="competition-project-detail__scroll" onContextMenu={openBackgroundMenu}>
              {activeRole === "code" ? <>
                {detailLoading ? <div className="pane-loading"><LoaderCircle className="spin" size={20} />正在加载代码目录…</div> : null}
                {!detailLoading && folders.length ? (
                  <section className="file-folder-section">
                    <header><strong>文件夹</strong><span>{folders.length} 个</span></header>
                    <div className="file-folder-grid">
                      {folders.map((folder) => {
                        const target: BrowserTarget = { kind: "folder", id: folder.id, name: folder.name };
                        return (
                          <article
                            key={folder.id}
                            className={selectedEntry?.kind === "folder" && selectedEntry.id === folder.id ? "selected" : ""}
                            onContextMenu={(event) => openActionMenu(event, target)}
                          >
                            <button
                              className="file-folder-main"
                              onClick={() => setSelectedEntry(target)}
                              onDoubleClick={() => enterFolder(folder)}
                            >
                              <Folder size={20} />
                              <span><strong>{folder.name}</strong><small>{folder.directFileCount} 个文件 · {folder.childCount} 个子文件夹</small></span>
                              <ChevronRight size={17} />
                            </button>
                            <div className="file-row-actions file-row-more-only">
                              <button
                                className="icon-button"
                                data-tooltip="更多操作"
                                aria-label={`${folder.name} 的更多操作`}
                                onClick={(event) => openActionMenu(event, target)}
                              >
                                <MoreHorizontal size={16} />
                              </button>
                            </div>
                          </article>
                        );
                      })}
                    </div>
                  </section>
                ) : null}
                {!detailLoading ? renderFiles() : null}
              </> : detailLoading ? <div className="pane-loading"><LoaderCircle className="spin" size={20} />正在加载证书…</div> : renderFiles()}
            </div>
          </> : loading ? <Skeleton lines={8} /> : <EmptyState title="选择竞赛项目" />}
        </section>
      </section>

      <FileActionMenu
        anchor={actionMenu?.anchor ?? null}
        point={actionMenu?.point ?? null}
        open={Boolean(actionMenu && actionMenuItems.length)}
        onClose={closeActionMenu}
        ariaLabel={menuTarget ? `${menuTarget.name} 的文件操作` : "文件操作"}
        items={actionMenuItems}
      />
      <FileActionMenu
        anchor={null}
        point={backgroundMenu}
        open={Boolean(backgroundMenu && backgroundMenuItems.length)}
        onClose={() => setBackgroundMenu(null)}
        ariaLabel="新建竞赛代码文件或文件夹"
        items={backgroundMenuItems}
      />

      <Modal open={createOpen} title="新建竞赛项目" onClose={() => { if (!busy) setCreateOpen(false); }} footer={<><button className="button button--secondary" onClick={() => setCreateOpen(false)}>取消</button><button className="button" disabled={busy || !createName.trim()} onClick={() => void createCompetition()}>{busy ? "创建中…" : "创建竞赛项目"}</button></>}>
        <label className="field"><span>竞赛项目名称</span><input maxLength={160} value={createName} autoFocus onChange={(event) => setCreateName(event.target.value)} /></label>
      </Modal>
      <Modal open={folderOpen} title="新建代码文件夹" onClose={() => { setFolderOpen(false); setFolderParentId(null); }} footer={<button className="button" disabled={!folderName.trim()} onClick={() => void createFolder()}>创建文件夹</button>}><label className="field"><span>文件夹名称</span><input value={folderName} maxLength={96} autoFocus onChange={(event) => setFolderName(event.target.value)} /></label></Modal>
      <Modal open={Boolean(renameTarget)} title="重命名" onClose={() => setRenameTarget(null)} footer={<button className="button" disabled={!renameValue.trim()} onClick={() => void saveRename()}>保存</button>}><label className="field"><span>新名称</span><input value={renameValue} maxLength={160} autoFocus onChange={(event) => setRenameValue(event.target.value)} /></label></Modal>
      <Modal open={Boolean(moveTarget)} title={moveTarget ? `移动“${moveTarget.name}”` : "移动"} onClose={() => setMoveTarget(null)} footer={<button className="button" onClick={() => void saveMove()}>移动</button>}><label className="field"><span>目标代码文件夹</span><select value={moveFolderId} onChange={(event) => setMoveFolderId(event.target.value)}><option value="">代码根目录</option>{moveFolderOptions.map((folder) => <option key={folder.id} value={folder.id}>{folderLabels.get(folder.id) ?? folder.name}</option>)}</select></label></Modal>
      <Modal open={Boolean(historyFile)} title={historyFile ? `${historyFile.displayName} · 历史版本` : "历史版本"} onClose={() => { if (!historyBusy) setHistoryFile(null); }}>
        <p className="version-retention-note">代码文件保留最近 3 个版本。</p>
        {historyBusy && !versions.length ? <div className="pane-loading"><LoaderCircle className="spin" size={20} />正在读取历史版本…</div> : null}
        {!historyBusy && !versions.length ? <EmptyState title="暂无历史版本" /> : null}
        {versions.length ? <div className="version-list">{versions.map((version) => <article key={version.id}><div><strong>版本 {version.versionNo}</strong><span>{formatBeijingDateTime(version.createdAt)} · {formatBytes(version.sizeBytes)}</span><code>{version.hash.slice(0, 18)}…</code></div><button className="button button--secondary" disabled={historyBusy} onClick={() => void restoreVersion(version)}>恢复此版本</button></article>)}</div> : null}
      </Modal>
    </div>
  );
}

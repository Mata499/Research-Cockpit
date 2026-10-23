import { useCallback, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent } from "react";
import {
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
import type { FileVersion, PersonalFileFolder, PersonalFileItem, PersonalFilesImportResult } from "../types";

interface FolderCrumb {
  id: string;
  name: string;
}

type RenameTarget = { kind: "folder"; id: string; name: string } | { kind: "file"; id: string; name: string };
type MoveTarget = { kind: "folder"; id: string; name: string } | { kind: "file"; id: string; name: string };

function buildFolderCrumbs(folders: PersonalFileFolder[], folderId: string | null) {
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

function folderLabels(folders: PersonalFileFolder[]) {
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const labels = new Map<string, string>();
  const resolve = (folder: PersonalFileFolder, visiting = new Set<string>()): string => {
    const existing = labels.get(folder.id);
    if (existing) return existing;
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

function folderDescendants(folders: PersonalFileFolder[], rootId: string): Set<string> {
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

export function PersonalFilesPage() {
  const [searchParams] = useSearchParams();
  const requestedFileId = searchParams.get("file") ?? "";
  const requestedFolderId = searchParams.get("folder");
  const deepLinkFolderAppliedRef = useRef(false);
  const [folders, setFolders] = useState<PersonalFileFolder[]>([]);
  const [allFolders, setAllFolders] = useState<PersonalFileFolder[]>([]);
  const [files, setFiles] = useState<PersonalFileItem[]>([]);
  const [crumbs, setCrumbs] = useState<FolderCrumb[]>([]);
  const [loading, setLoading] = useState(true);
  const [importing, setImporting] = useState(false);
  const [dragActive, setDragActive] = useState(false);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [folderOpen, setFolderOpen] = useState(false);
  const [folderName, setFolderName] = useState("");
  const [folderParentId, setFolderParentId] = useState<string | null>(null);
  const [renameTarget, setRenameTarget] = useState<RenameTarget | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const [moveTarget, setMoveTarget] = useState<MoveTarget | null>(null);
  const [moveFolderId, setMoveFolderId] = useState<string>("");
  const [historyFile, setHistoryFile] = useState<PersonalFileItem | null>(null);
  const [versions, setVersions] = useState<FileVersion[]>([]);
  const [historyBusy, setHistoryBusy] = useState(false);
  const [selectedEntry, setSelectedEntry] = useState<RenameTarget | null>(null);
  const [actionMenu, setActionMenu] = useState<{
    target: RenameTarget;
    anchor: HTMLElement;
    point: { x: number; y: number } | null;
  } | null>(null);
  const [backgroundMenu, setBackgroundMenu] = useState<{ x: number; y: number } | null>(null);
  const [copyFile, setCopyFile] = useState<PersonalFileItem | null>(null);
  const requestRef = useRef(0);
  const mountedRef = useRef(true);
  const lastAutoFileSyncAtRef = useRef(0);
  const currentFolderId = crumbs.at(-1)?.id ?? null;
  const currentFolderRef = useRef<string | null>(null);
  const labels = useMemo(() => folderLabels(allFolders), [allFolders]);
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

  const load = useCallback(async () => {
    const requestId = ++requestRef.current;
    setLoading(true);
    setError("");
    try {
      const folderId = currentFolderRef.current;
      const [nextFolders, nextFiles, everyFolder] = await Promise.all([
        command<PersonalFileFolder[]>("personal_file_folders_list", { parentId: folderId }),
        command<PersonalFileItem[]>("personal_files_list", { folderId }),
        command<PersonalFileFolder[]>("personal_file_folders_all"),
      ]);
      if (!mountedRef.current || requestId !== requestRef.current) return;
      setFolders(nextFolders);
      setFiles(nextFiles);
      setAllFolders(everyFolder);
    } catch (cause) {
      if (mountedRef.current && requestId === requestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (mountedRef.current && requestId === requestRef.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    void load();
    return () => {
      mountedRef.current = false;
      requestRef.current += 1;
    };
  }, [load, currentFolderId]);

  useEffect(() => {
    let disposed = false;
    let syncing = false;
    lastAutoFileSyncAtRef.current = 0;
    const syncFromDisk = async () => {
      const now = Date.now();
      if (disposed || syncing || now - lastAutoFileSyncAtRef.current < 2_000) return;
      syncing = true;
      lastAutoFileSyncAtRef.current = now;
      try {
        const changed = await command<number>("personal_workspace_sync");
        if (disposed || !mountedRef.current || changed <= 0) return;
        await load();
        if (!disposed && mountedRef.current) {
          setNotice(`已自动发现并同步 ${changed} 项个人文件变更。`);
        }
      } catch (cause) {
        if (!disposed && mountedRef.current) {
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
  }, [load]);

  useEffect(() => {
    if (deepLinkFolderAppliedRef.current || !allFolders.length) return;
    deepLinkFolderAppliedRef.current = true;
    const targetCrumbs = buildFolderCrumbs(allFolders, requestedFolderId);
    if (requestedFolderId && targetCrumbs.at(-1)?.id !== requestedFolderId) return;
    if (requestedFolderId) setCrumbs(targetCrumbs);
  }, [allFolders, requestedFolderId]);

  useEffect(() => {
    if (!requestedFileId) return;
    const file = files.find((item) => item.id === requestedFileId);
    if (!file) return;
    setSelectedEntry({ kind: "file", id: file.id, name: file.displayName });
    const frame = window.requestAnimationFrame(() => {
      globalThis.document
        .querySelector<HTMLElement>(`[data-personal-file-id="${CSS.escape(file.id)}"]`)
        ?.scrollIntoView({ block: "center", behavior: "smooth" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [files, requestedFileId]);


  const importPaths = useCallback(async (candidatePaths: string[]) => {
    const selection = selectDroppedFilePaths(candidatePaths);
    if (!selection.paths.length || importing) return;
    setImporting(true);
    setError("");
    setNotice("");
    try {
      const result = await command<PersonalFilesImportResult>("personal_files_import", {
        input: { folderId: currentFolderRef.current, paths: selection.paths },
      });
      await load();
      const parts = [`成功导入 ${result.imported.length} 个文件`];
      if (result.importedFolderCount) parts.push(`${result.importedFolderCount} 个文件夹`);
      if (result.failures.length) parts.push(`${result.failures.length} 个失败`);
      if (selection.duplicateCount) parts.push(`忽略 ${selection.duplicateCount} 个重复路径`);
      setNotice(`${parts.join("，")}。`);
      if (result.failures.length) {
        setError(result.failures.slice(0, 3).map((item) => `${item.path}：${item.error}`).join("\n"));
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (mountedRef.current) {
        setImporting(false);
        setDragActive(false);
      }
    }
  }, [importing, load]);

  const importFromDialog = async () => {
    const selected = await open({ multiple: true, directory: false, title: "导入个人文件" });
    if (!selected) return;
    await importPaths(Array.isArray(selected) ? selected : [selected]);
  };

  const importFoldersFromDialog = async () => {
    const selected = await open({ multiple: true, directory: true, title: "导入个人文件夹" });
    if (!selected) return;
    await importPaths(Array.isArray(selected) ? selected : [selected]);
  };

  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void subscribeFileDrop({
      onActiveChange: (active) => {
        if (!disposed && !importing) setDragActive(active);
      },
      onDrop: (paths) => {
        if (!disposed) void importPaths(paths);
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
  }, [importPaths, importing]);

  const createFolder = async () => {
    if (!folderName.trim()) return;
    setError("");
    try {
      await command("personal_file_folder_create", {
        input: { parentId: folderParentId, name: folderName.trim() },
      });
      setFolderOpen(false);
      setFolderName("");
      setFolderParentId(null);
      await load();
      setNotice("文件夹已创建。");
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
    setError("");
    setNotice("");
    try {
      const created = await command<PersonalFileItem>("personal_file_blank_create", {
        folderId,
        fileKind,
      });
      await load();
      const target: RenameTarget = { kind: "file", id: created.id, name: created.displayName };
      setSelectedEntry(folderId === currentFolderRef.current ? target : null);
      setRenameTarget(target);
      setRenameValue(baseName(created.displayName));
      setNotice(`已创建“${created.displayName}”，可立即修改名称。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const openFile = async (file: PersonalFileItem) => {
    try {
      const path = await command<string>("personal_file_absolute_path", { id: file.id });
      await command("open_external_path", { path });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const revealFile = async (file: PersonalFileItem) => {
    try {
      const path = await command<string>("personal_file_absolute_path", { id: file.id });
      await command("reveal_external_path", { path });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const revealFolder = async (folder: PersonalFileFolder) => {
    try {
      await command("personal_file_folder_reveal", { id: folder.id });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const extractArchive = async (file: PersonalFileItem, chooseDestination = false) => {
    setError("");
    setNotice("");
    try {
      const path = await command<string>("personal_file_absolute_path", { id: file.id });
      const report = chooseDestination
        ? await extractArchiveToSelectedFolder(path)
        : await extractArchiveToCurrentFolder(path);
      if (!report) return;
      await command<number>("personal_workspace_sync");
      await load();
      setNotice(archiveExtractNotice(report));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const copyFilePath = async (file: PersonalFileItem) => {
    try {
      const path = await command<string>("personal_file_absolute_path", { id: file.id });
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

  const enterFolder = (folder: PersonalFileFolder) => {
    setCrumbs((items) => [...items, { id: folder.id, name: folder.name }]);
  };

  const beginRename = (target: RenameTarget) => {
    setRenameTarget(target);
    setRenameValue(target.kind === "file" ? baseName(target.name) : target.name);
  };

  const beginMove = (target: MoveTarget, folderId: string | null) => {
    setMoveTarget(target);
    setMoveFolderId(folderId ?? "");
  };

  const closeActionMenu = () => setActionMenu(null);

  const openActionMenu = (event: ReactMouseEvent<HTMLElement>, target: RenameTarget) => {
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
    event.preventDefault();
    setActionMenu(null);
    setSelectedEntry(null);
    setBackgroundMenu({ x: event.clientX, y: event.clientY });
  };

  const openHistory = async (file: PersonalFileItem) => {
    setHistoryFile(file);
    setHistoryBusy(true);
    setError("");
    try {
      setVersions(await command<FileVersion[]>("personal_file_versions_list", { fileId: file.id }));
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
      title: "恢复历史版本",
      message: `确认将“${historyFile.displayName}”恢复到版本 ${version.versionNo} 吗？当前内容会先同步到历史版本中。`,
      confirmLabel: "恢复此版本",
    });
    if (!confirmed) return;
    setHistoryBusy(true);
    setError("");
    try {
      await command("personal_file_version_restore", { versionId: version.id });
      setVersions(await command<FileVersion[]>("personal_file_versions_list", { fileId: historyFile.id }));
      await load();
      setNotice(`“${historyFile.displayName}”已恢复到版本 ${version.versionNo}。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setHistoryBusy(false);
    }
  };

  const duplicateFile = async (file: PersonalFileItem) => {
    if (importing) return;
    setImporting(true);
    setError("");
    try {
      const duplicated = await command<PersonalFileItem>("personal_file_duplicate", { id: file.id });
      await load();
      setNotice(`已创建文件副本“${duplicated.displayName}”。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (mountedRef.current) setImporting(false);
    }
  };

  const saveRename = async () => {
    if (!renameTarget || !renameValue.trim()) return;
    try {
      if (renameTarget.kind === "folder") {
        await command("personal_file_folder_rename", { input: { id: renameTarget.id, name: renameValue.trim() } });
      } else {
        await command("personal_file_rename", { input: { id: renameTarget.id, newBaseName: renameValue.trim() } });
      }
      setRenameTarget(null);
      await load();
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
        await command("personal_file_folder_move", { input: { id: moveTarget.id, targetParentId: targetFolderId } });
      } else {
        await command("personal_file_move", { input: { id: moveTarget.id, targetFolderId } });
      }
      setMoveTarget(null);
      await load();
      setNotice("位置已更新。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteFolder = async (folder: PersonalFileFolder) => {
    const confirmed = await requestConfirm({
      title: "删除个人文件夹",
      message: `确定删除“${folder.name}”吗？\n\n文件夹、子文件夹和其中的文件会进入回收站，可在保留期内恢复。`,
      confirmLabel: "移至回收站",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await command("personal_file_folder_delete", { id: folder.id });
      await load();
      setNotice("文件夹已移至回收站。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteFile = async (file: PersonalFileItem) => {
    const confirmed = await requestConfirm({
      title: "删除个人文件",
      message: `确定删除“${file.displayName}”吗？文件会进入回收站。`,
      confirmLabel: "移至回收站",
      danger: true,
    });
    if (!confirmed) return;
    try {
      await command("personal_file_delete", { id: file.id });
      await load();
      setSelectedEntry(null);
      setNotice("文件已移至回收站。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  useFileKeyboardShortcuts({
    enabled: !loading && !importing,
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
    onCopy: selectedFile ? () => { setCopyFile(selectedFile); setNotice(`已复制“${selectedFile.displayName}”，按 Ctrl+V 创建副本。`); } : undefined,
    onPaste: copyFile ? () => void duplicateFile(copyFile) : undefined,
    onReveal: selectedFile
      ? () => void revealFile(selectedFile)
      : selectedFolder
        ? () => void revealFolder(selectedFolder)
        : undefined,
    onEscape: () => { setActionMenu(null); setBackgroundMenu(null); setSelectedEntry(null); },
  });

  const menuTarget = actionMenu?.target ?? null;
  const menuFile = menuTarget?.kind === "file" ? files.find((file) => file.id === menuTarget.id) ?? null : null;
  const menuFolder = menuTarget?.kind === "folder" ? folders.find((folder) => folder.id === menuTarget.id) ?? null : null;
  const newFileMenuItems = (folderId: string | null): FileActionMenuItem[] => NEW_FILE_TEMPLATES.map((template) => ({
    id: `new-${template.kind}`,
    label: template.label,
    icon: template.kind === "text" ? <File size={15} /> : <FileText size={15} />,
    dividerBefore: template.kind === "docx" || template.kind === "readme",
    onSelect: () => createBlankFile(template.kind, folderId),
  }));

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
    { id: "history", label: "历史版本", icon: <History size={15} />, onSelect: () => openHistory(menuFile) },
    { id: "rename", label: "重命名", icon: <Pencil size={15} />, shortcut: "F2", dividerBefore: true, onSelect: () => beginRename({ kind: "file", id: menuFile.id, name: menuFile.displayName }) },
    { id: "move", label: "移动", icon: <FolderInput size={15} />, onSelect: () => beginMove({ kind: "file", id: menuFile.id, name: menuFile.displayName }, menuFile.folderId) },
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
  const backgroundMenuItems: FileActionMenuItem[] = [
    { id: "new-folder", label: "新建文件夹", icon: <FolderPlus size={15} />, onSelect: () => openCreateFolder(currentFolderId) },
    ...newFileMenuItems(currentFolderId),
  ];

  return (
    <div className="page workspace-page personal-files-page">
      <PageHeader
        title="个人文件"
        actions={(
          <>
            <button className="button button--secondary" onClick={() => openCreateFolder(currentFolderId)}><FolderPlus size={16} />新建文件夹</button>
            <button className="button button--secondary" disabled={importing} onClick={() => void importFoldersFromDialog()}><Import size={16} />导入文件夹</button>
            <button className="button" disabled={importing} onClick={() => void importFromDialog()}>
              {importing ? <LoaderCircle className="spin" size={16} /> : <Import size={16} />}
              {importing ? "导入中…" : "上传文件"}
            </button>
          </>
        )}
      />
      <TransientNotice message={notice} onClose={() => setNotice("")} tone="success" />
      {error ? <ErrorNotice message={error} onRetry={() => void load()} /> : null}
      <section className={`personal-files-workspace${dragActive ? " is-dragging" : ""}`}>
        {dragActive ? (
          <div className="personal-files-drop-overlay" aria-hidden="true">
            <UploadCloud size={40} />
            <strong>松开导入文件</strong>
          </div>
        ) : null}
        <div className="file-folder-breadcrumb personal-files-breadcrumb">
          <button className={!crumbs.length ? "active" : ""} onClick={() => setCrumbs([])}><Folder size={15} />个人文件</button>
          {crumbs.map((crumb, index) => (
            <span key={crumb.id}>
              <ChevronRight size={14} />
              <button className={index === crumbs.length - 1 ? "active" : ""} onClick={() => setCrumbs((items) => items.slice(0, index + 1))}>{crumb.name}</button>
            </span>
          ))}
        </div>
        <div className="personal-files-scroll" onContextMenu={openBackgroundMenu}>
          {loading ? <div className="pane-loading"><LoaderCircle className="spin" size={22} />正在加载个人文件…</div> : null}
          {!loading && folders.length ? (
            <section className="file-folder-section">
              <header><strong>文件夹</strong><span>{folders.length} 个</span></header>
              <div className="file-folder-grid">
                {folders.map((folder) => {
                  const target: RenameTarget = { kind: "folder", id: folder.id, name: folder.name };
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
                        <button className="icon-button" data-tooltip="更多操作" aria-label={`${folder.name} 的更多操作`} onClick={(event) => openActionMenu(event, target)}><MoreHorizontal size={16} /></button>
                      </div>
                    </article>
                  );
                })}
              </div>
            </section>
          ) : null}
          {!loading && files.length ? (
            <section className="personal-file-section">
              <header><strong>文件</strong><span>{files.length} 个</span></header>
              <div className="personal-file-list">
                {files.map((file) => {
                  const target: RenameTarget = { kind: "file", id: file.id, name: file.displayName };
                  return (
                    <article
                      key={file.id}
                      data-personal-file-id={file.id}
                      className={`${selectedEntry?.kind === "file" && selectedEntry.id === file.id ? "selected" : ""}${file.id === requestedFileId ? " search-context-focus" : ""}`.trim()}
                      onContextMenu={(event) => openActionMenu(event, target)}
                    >
                      <button
                        className="personal-file-main"
                        onClick={() => setSelectedEntry(target)}
                        onDoubleClick={() => void openFile(file)}
                      >
                        <File size={18} />
                        <span><strong>{file.displayName}</strong><small>{formatBytes(file.sizeBytes)} · {file.versionCount} 个历史版本</small></span>
                        <ChevronRight size={16} />
                      </button>
                      <div className="file-row-actions file-row-more-only">
                        <button className="icon-button" data-tooltip="更多操作" aria-label={`${file.displayName} 的更多操作`} onClick={(event) => openActionMenu(event, target)}><MoreHorizontal size={16} /></button>
                      </div>
                    </article>
                  );
                })}
              </div>
            </section>
          ) : null}
          {!loading && !folders.length && !files.length ? (
            <EmptyState title="当前文件夹为空" action={<button className="button" onClick={() => void importFromDialog()}><Import size={16} />上传文件</button>} />
          ) : null}
        </div>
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
        open={Boolean(backgroundMenu)}
        onClose={() => setBackgroundMenu(null)}
        ariaLabel="新建文件或文件夹"
        items={backgroundMenuItems}
      />
      <Modal open={folderOpen} title="新建文件夹" onClose={() => { setFolderOpen(false); setFolderParentId(null); }} footer={<button className="button" disabled={!folderName.trim()} onClick={() => void createFolder()}>创建文件夹</button>}>
        <label className="field"><span>文件夹名称</span><input value={folderName} maxLength={96} autoFocus onChange={(event) => setFolderName(event.target.value)} /></label>
      </Modal>
      <Modal open={Boolean(renameTarget)} title="重命名" onClose={() => setRenameTarget(null)} footer={<button className="button" disabled={!renameValue.trim()} onClick={() => void saveRename()}>保存</button>}>
        <label className="field"><span>新名称</span><input value={renameValue} maxLength={160} autoFocus onChange={(event) => setRenameValue(event.target.value)} /></label>
      </Modal>
      <Modal open={Boolean(moveTarget)} title={moveTarget ? `移动“${moveTarget.name}”` : "移动"} onClose={() => setMoveTarget(null)} footer={<button className="button" onClick={() => void saveMove()}>移动</button>}>
        <label className="field"><span>目标文件夹</span><select value={moveFolderId} onChange={(event) => setMoveFolderId(event.target.value)}><option value="">个人文件根目录</option>{moveFolderOptions.map((folder) => <option key={folder.id} value={folder.id}>{labels.get(folder.id) ?? folder.name}</option>)}</select></label>
      </Modal>
      <Modal open={Boolean(historyFile)} title={historyFile ? `${historyFile.displayName} · 历史版本` : "历史版本"} onClose={() => { if (!historyBusy) setHistoryFile(null); }}>
        <p className="version-retention-note">仅保留最近 3 个版本。</p>
        {historyBusy && !versions.length ? <div className="pane-loading"><LoaderCircle className="spin" size={20} />正在读取历史版本…</div> : null}
        {!historyBusy && !versions.length ? <EmptyState title="暂无历史版本" /> : null}
        {versions.length ? <div className="version-list">{versions.map((version) => <article key={version.id}><div><strong>版本 {version.versionNo}</strong><span>{formatBeijingDateTime(version.createdAt)} · {formatBytes(version.sizeBytes)}</span><code>{version.hash.slice(0, 18)}…</code></div><button className="button button--secondary" disabled={historyBusy} onClick={() => void restoreVersion(version)}>恢复此版本</button></article>)}</div> : null}
      </Modal>
    </div>
  );
}

import { open } from "@tauri-apps/plugin-dialog";
import { command } from "./backend";

export interface ArchiveExtractReport {
  destinationPath: string;
  fileCount: number;
  directoryCount: number;
  renamedConflicts: number;
}

const SUPPORTED_ARCHIVE_EXTENSIONS = new Set(["zip", "7z", "rar"]);

export function isSupportedArchive(extension: string | null | undefined, displayName = "") {
  const normalized = extension?.trim().replace(/^\./, "").toLowerCase();
  if (normalized) return SUPPORTED_ARCHIVE_EXTENSIONS.has(normalized);
  return /\.(zip|7z|rar)$/i.test(displayName.trim());
}

function normalizedPath(path: string) {
  return path.trim().replace(/[\\/]+$/, "");
}

function parentDirectoryOfPath(path: string) {
  const normalized = normalizedPath(path);
  const index = Math.max(normalized.lastIndexOf("\\"), normalized.lastIndexOf("/"));
  if (index < 0) throw new Error("无法确定压缩文件所在文件夹");
  if (index === 2 && /^[A-Za-z]:/.test(normalized)) return normalized.slice(0, 3);
  const parent = normalized.slice(0, index);
  if (!parent) throw new Error("无法确定压缩文件所在文件夹");
  return parent;
}

function archiveStemOfPath(path: string) {
  const normalized = normalizedPath(path);
  const index = Math.max(normalized.lastIndexOf("\\"), normalized.lastIndexOf("/"));
  const fileName = normalized.slice(index + 1).trim();
  const stem = fileName.replace(/\.(zip|7z|rar)$/i, "").trim();
  if (!stem) throw new Error("无法根据压缩包名称创建解压文件夹");
  return stem;
}

function joinPath(parent: string, child: string) {
  const separator = parent.includes("\\") ? "\\" : "/";
  return `${parent.replace(/[\\/]+$/, "")}${separator}${child}`;
}

export function defaultArchiveExtractionDirectory(archivePath: string) {
  return joinPath(parentDirectoryOfPath(archivePath), archiveStemOfPath(archivePath));
}

export async function extractArchiveToCurrentFolder(archivePath: string) {
  return command<ArchiveExtractReport>("archive_extract", {
    input: {
      archivePath,
      destinationDir: defaultArchiveExtractionDirectory(archivePath),
    },
  });
}

export async function extractArchiveToSelectedFolder(archivePath: string) {
  const selected = await open({
    directory: true,
    multiple: false,
    title: "选择解压位置",
  });
  if (!selected || Array.isArray(selected)) return null;
  return command<ArchiveExtractReport>("archive_extract", {
    input: {
      archivePath,
      destinationDir: selected,
    },
  });
}

export function archiveExtractNotice(report: ArchiveExtractReport) {
  const conflicts = report.renamedConflicts > 0
    ? `；${report.renamedConflicts} 个同名文件已自动保留两者`
    : "";
  return `解压完成：${report.fileCount} 个文件、${report.directoryCount} 个文件夹${conflicts}。`;
}

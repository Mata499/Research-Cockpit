import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";

export type FileDropSource = "rust-bridge" | "tauri-api";
export type PdfDropSource = FileDropSource;
export type NativeFileDropPhase = "enter" | "over" | "drop" | "leave";

export interface NativeFileDropPayload {
  phase: NativeFileDropPhase;
  paths: string[];
}

export interface PdfDropSelection {
  pdfPaths: string[];
  ignoredCount: number;
  duplicateCount: number;
}

export interface FileDropSubscriptionHandlers {
  onActiveChange(active: boolean): void;
  onDrop(paths: string[], source: FileDropSource): void;
  onReady?(sources: FileDropSource[]): void;
  onWarning?(message: string): void;
}

export type PdfDropSubscriptionHandlers = FileDropSubscriptionHandlers;

const NATIVE_DROP_EVENT = "app-file-drop";
const DUPLICATE_EVENT_WINDOW_MS = 1_500;

function normalizeCandidatePath(value: string): string {
  let path = value.trim().replace(/^['"]|['"]$/g, "");
  if (/^file:\/\//i.test(path)) {
    try {
      path = decodeURIComponent(new URL(path).pathname);
      if (/^\/[a-zA-Z]:\//.test(path)) path = path.slice(1);
    } catch {
      // Keep the original path. The Rust backend will provide the final validation error.
    }
  }
  return path.replaceAll("/", "\\");
}

function pathIdentity(value: string): string {
  return normalizeCandidatePath(value).replace(/\\+$/g, "").toLocaleLowerCase("en-US");
}

function isPdfPath(value: string): boolean {
  return /\.pdf$/i.test(normalizeCandidatePath(value));
}

export interface FileDropSelection {
  paths: string[];
  duplicateCount: number;
}

export function selectDroppedFilePaths(candidatePaths: readonly string[]): FileDropSelection {
  const paths: string[] = [];
  const seen = new Set<string>();
  let duplicateCount = 0;
  for (const raw of candidatePaths) {
    if (typeof raw !== "string") continue;
    const normalized = normalizeCandidatePath(raw);
    if (!normalized) continue;
    const identity = pathIdentity(normalized);
    if (seen.has(identity)) {
      duplicateCount += 1;
      continue;
    }
    seen.add(identity);
    paths.push(normalized);
  }
  return { paths, duplicateCount };
}

export function selectDroppedPdfPaths(candidatePaths: readonly string[]): PdfDropSelection {
  const pdfPaths: string[] = [];
  const seen = new Set<string>();
  let ignoredCount = 0;
  let duplicateCount = 0;

  for (const raw of candidatePaths) {
    if (typeof raw !== "string") {
      ignoredCount += 1;
      continue;
    }
    const normalized = normalizeCandidatePath(raw);
    if (!normalized || !isPdfPath(normalized)) {
      ignoredCount += 1;
      continue;
    }
    const identity = pathIdentity(normalized);
    if (seen.has(identity)) {
      duplicateCount += 1;
      continue;
    }
    seen.add(identity);
    pdfPaths.push(normalized);
  }

  return { pdfPaths, ignoredCount, duplicateCount };
}

function eventSignature(paths: readonly string[]): string {
  return paths.map(pathIdentity).filter(Boolean).sort().join("\n");
}

export async function subscribeFileDrop(
  handlers: FileDropSubscriptionHandlers,
): Promise<UnlistenFn> {
  const unlisteners: UnlistenFn[] = [];
  const sources: FileDropSource[] = [];
  const warnings: string[] = [];
  let disposed = false;
  let lastDropSignature = "";
  let lastDropAt = 0;

  const dispatch = (payload: NativeFileDropPayload, source: FileDropSource) => {
    if (disposed) return;
    if (payload.phase === "enter" || payload.phase === "over") {
      handlers.onActiveChange(true);
      return;
    }
    if (payload.phase === "leave") {
      handlers.onActiveChange(false);
      return;
    }

    handlers.onActiveChange(false);
    const paths = Array.isArray(payload.paths) ? payload.paths.filter((path): path is string => typeof path === "string") : [];
    const signature = eventSignature(paths);
    const now = Date.now();
    if (signature && signature === lastDropSignature && now - lastDropAt < DUPLICATE_EVENT_WINDOW_MS) {
      return;
    }
    lastDropSignature = signature;
    lastDropAt = now;
    handlers.onDrop(paths, source);
  };

  try {
    const unlisten = await listen<NativeFileDropPayload>(NATIVE_DROP_EVENT, (event) => {
      dispatch(event.payload, "rust-bridge");
    });
    unlisteners.push(unlisten);
    sources.push("rust-bridge");
  } catch (cause) {
    warnings.push(`Rust 拖拽桥接监听失败：${cause instanceof Error ? cause.message : String(cause)}`);
  }

  try {
    const unlisten = await getCurrentWebview().onDragDropEvent((event) => {
      const payload = event.payload;
      if (payload.type === "drop") {
        dispatch({ phase: "drop", paths: payload.paths }, "tauri-api");
      } else if (payload.type === "enter") {
        dispatch({ phase: "enter", paths: payload.paths }, "tauri-api");
      } else if (payload.type === "over") {
        dispatch({ phase: "over", paths: [] }, "tauri-api");
      } else {
        dispatch({ phase: "leave", paths: [] }, "tauri-api");
      }
    });
    unlisteners.push(unlisten);
    sources.push("tauri-api");
  } catch (cause) {
    warnings.push(`Tauri 拖拽 API 监听失败：${cause instanceof Error ? cause.message : String(cause)}`);
  }

  if (!unlisteners.length) {
    throw new Error(warnings.join("；") || "无法初始化文件拖拽监听。请改用页面中的上传或导入按钮。");
  }

  handlers.onReady?.(sources);
  if (warnings.length) handlers.onWarning?.(warnings.join("；"));

  return () => {
    if (disposed) return;
    disposed = true;
    handlers.onActiveChange(false);
    for (const unlisten of unlisteners.splice(0)) {
      try {
        unlisten();
      } catch {
        // Listener cleanup is best-effort during route changes or app shutdown.
      }
    }
  };
}

export async function subscribePdfFileDrop(
  handlers: PdfDropSubscriptionHandlers,
): Promise<UnlistenFn> {
  return subscribeFileDrop(handlers);
}

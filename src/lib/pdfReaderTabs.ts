export type PdfReaderTabEntry = {
  literatureId: string;
  title: string;
  fileName: string;
};

export const PDF_READER_TABS_CHANGED_EVENT = "pdf-reader-tabs-changed";
const PDF_READER_TABS_STORAGE_KEY = "pdf-reader-open-tabs-v1";
const MAX_PDF_READER_TABS = 18;

function storageAvailable() {
  return typeof localStorage !== "undefined";
}

function sanitizeTab(value: unknown): PdfReaderTabEntry | null {
  if (!value || typeof value !== "object") return null;
  const candidate = value as Partial<PdfReaderTabEntry>;
  const literatureId = candidate.literatureId?.trim();
  if (!literatureId) return null;
  const fileName = candidate.fileName?.trim() || "document.pdf";
  return {
    literatureId,
    title: candidate.title?.trim() || fileName || "PDF 文献",
    fileName,
  };
}

function broadcastPdfReaderTabsChanged() {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new Event(PDF_READER_TABS_CHANGED_EVENT));
}

export function readPdfReaderTabs(): PdfReaderTabEntry[] {
  if (!storageAvailable()) return [];
  try {
    const raw = localStorage.getItem(PDF_READER_TABS_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    const seen = new Set<string>();
    const tabs: PdfReaderTabEntry[] = [];
    for (const item of parsed) {
      const tab = sanitizeTab(item);
      if (!tab || seen.has(tab.literatureId)) continue;
      seen.add(tab.literatureId);
      tabs.push(tab);
    }
    return tabs.slice(-MAX_PDF_READER_TABS);
  } catch {
    return [];
  }
}

function writePdfReaderTabs(tabs: PdfReaderTabEntry[]) {
  if (storageAvailable()) {
    try {
      localStorage.setItem(PDF_READER_TABS_STORAGE_KEY, JSON.stringify(tabs));
    } catch {
      // Tab persistence is best-effort. Reading must continue when storage is unavailable.
    }
  }
  broadcastPdfReaderTabsChanged();
}

export function rememberPdfReaderTab(entry: PdfReaderTabEntry): PdfReaderTabEntry[] {
  const tab = sanitizeTab(entry);
  if (!tab) return readPdfReaderTabs();
  const current = readPdfReaderTabs();
  const existingIndex = current.findIndex((item) => item.literatureId === tab.literatureId);
  const next = existingIndex >= 0
    ? current.map((item, index) => index === existingIndex ? tab : item)
    : [...current, tab].slice(-MAX_PDF_READER_TABS);
  writePdfReaderTabs(next);
  return next;
}

export function removePdfReaderTab(literatureId: string): PdfReaderTabEntry[] {
  const next = readPdfReaderTabs().filter((item) => item.literatureId !== literatureId);
  writePdfReaderTabs(next);
  return next;
}

import {
  AnnotationLayer,
  AnnotationMode,
  AnnotationType,
  GlobalWorkerOptions,
  TextLayer,
  getDocument,
  type PDFDocumentLoadingTask,
  type PDFDocumentProxy,
  type PDFPageProxy,
  type PageViewport,
  type RenderTask,
} from "pdfjs-dist";
import pdfWorkerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { SimpleLinkService } from "pdfjs-dist/web/pdf_viewer.mjs";
import "pdfjs-dist/web/pdf_viewer.css";
import {
  forwardRef,
  memo,
  useCallback,
  useEffect,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
  type MouseEvent as ReactMouseEvent,
  type Ref,
} from "react";
import {
  normalizeViewportHighlightRects,
  parsePdfMarkGeometry,
  serializePdfMarkGeometry,
} from "../lib/pdfMarkGeometry";
import type { PdfAnnotation, PdfOcrPageLayer, PdfOcrWord, PdfReadingState } from "../types";

GlobalWorkerOptions.workerSrc = pdfWorkerUrl;

const PAGE_GAP = 20;
const PAGE_MARGIN = 24;
const MIN_SCALE = 0.25;
const MAX_SCALE = 5;
const RENDER_OVERSCAN_PAGES = 2;
const MAX_CANVAS_PIXEL_RATIO = 2;
const MAX_CANVAS_PIXELS = 16_000_000;
const MAX_CONCURRENT_PAGE_RENDERS = 2;
const EMPTY_ANNOTATIONS: PdfAnnotation[] = [];
const MANAGED_PDF_ANNOTATION_AUTHOR = "Research Cockpit";

export type PdfEditorSelection = {
  x: number;
  y: number;
  pageNumber: number;
  selectedText: string;
  positionJson: string;
};

export type PdfEditorAnnotationAction = {
  x: number;
  y: number;
  annotation: PdfAnnotation;
};

export type PdfEditorExternalHighlightAction = {
  pageNumber: number;
  annotationId: string;
};

export type PdfEditorWorkspaceHandle = {
  scrollToPage: (pageNumber: number, behavior?: ScrollBehavior) => void;
  focusPage: (pageNumber: number, behavior?: ScrollBehavior) => void;
  focusAnnotation: (annotationId: string, pageNumber: number, behavior?: ScrollBehavior) => void;
  renderThumbnail: (pageNumber: number, maxWidth?: number) => Promise<string | null>;
};

export type PdfEditorWorkspaceProps = {
  sourceUrl: string;
  totalPages: number;
  reading: PdfReadingState;
  annotations: PdfAnnotation[];
  searchQuery?: string;
  activeSearchPage?: number | null;
  onPageChange: (pageNumber: number, scrollOffset: number) => void;
  onSelectionContext: (selection: PdfEditorSelection) => void;
  onAnnotationContext: (action: PdfEditorAnnotationAction) => void;
  onExternalHighlightContext: (action: PdfEditorExternalHighlightAction) => void;
  onZoomDelta?: (delta: number) => void;
  loadOcrPageLayer?: (pageNumber: number) => Promise<PdfOcrPageLayer | null>;
  ocrLayerRevision?: number;
  onLoadingChange?: (loading: boolean) => void;
  onError: (message: string) => void;
};

type HighlightRect = {
  key: string;
  left: number;
  top: number;
  width: number;
  height: number;
  color: string;
  kind: "annotation" | "search";
  annotationId?: string;
  active?: boolean;
};

type PageMetrics = {
  width: number;
  height: number;
};

type ScrollAnchor = {
  pageNumber: number;
  pageRatio: number;
  viewportY: number;
  expiresAt: number;
};

function clamp(value: number, min: number, max: number) {
  return Math.max(min, Math.min(max, value));
}

function isRenderingCancelled(error: unknown) {
  if (!(error instanceof Error)) return false;
  return error.name === "RenderingCancelledException"
    || error.name === "AbortError"
    || /cancel|abort/i.test(error.message);
}

function boundedCanvasRatio(viewport: PageViewport, preferred: number) {
  const area = Math.max(1, viewport.width * viewport.height);
  const budgetRatio = Math.sqrt(MAX_CANVAS_PIXELS / area);
  return clamp(Math.min(preferred, budgetRatio), 0.1, MAX_CANVAS_PIXEL_RATIO);
}

type RenderQueueItem = {
  signal: AbortSignal;
  resolve: (release: () => void) => void;
  reject: (reason: DOMException) => void;
  onAbort: () => void;
};

class PdfPageRenderScheduler {
  private active = 0;
  private readonly queue: RenderQueueItem[] = [];

  acquire(signal: AbortSignal): Promise<() => void> {
    if (signal.aborted) {
      return Promise.reject(new DOMException("PDF page render aborted", "AbortError"));
    }
    return new Promise((resolve, reject) => {
      const item: RenderQueueItem = {
        signal,
        resolve,
        reject,
        onAbort: () => undefined,
      };
      item.onAbort = () => {
        const index = this.queue.indexOf(item);
        if (index >= 0) this.queue.splice(index, 1);
        reject(new DOMException("PDF page render aborted", "AbortError"));
      };
      signal.addEventListener("abort", item.onAbort, { once: true });
      this.queue.push(item);
      this.drain();
    });
  }

  private drain() {
    while (this.active < MAX_CONCURRENT_PAGE_RENDERS && this.queue.length) {
      const item = this.queue.shift();
      if (!item) return;
      item.signal.removeEventListener("abort", item.onAbort);
      if (item.signal.aborted) {
        item.reject(new DOMException("PDF page render aborted", "AbortError"));
        continue;
      }
      this.active += 1;
      let released = false;
      item.resolve(() => {
        if (released) return;
        released = true;
        this.active = Math.max(0, this.active - 1);
        this.drain();
      });
    }
  }
}

const PAGE_RENDER_SCHEDULER = new PdfPageRenderScheduler();

function parseStoredGeometry(annotation: PdfAnnotation) {
  if (annotation.annotationType !== "highlight") return null;
  return parsePdfMarkGeometry(annotation.positionJson, annotation.pageNumber);
}

function viewportRectsFromGeometry(
  annotation: PdfAnnotation,
  viewport: PageViewport,
): HighlightRect[] {
  const geometry = parseStoredGeometry(annotation);
  if (!geometry) return [];
  const viewportRects = geometry.rects.map((rect) => {
    const first = viewport.convertToViewportPoint(rect.x1, rect.y1);
    const second = viewport.convertToViewportPoint(rect.x2, rect.y2);
    return {
      left: Math.min(first[0], second[0]),
      top: Math.min(first[1], second[1]),
      right: Math.max(first[0], second[0]),
      bottom: Math.max(first[1], second[1]),
    };
  });
  const displayRects = geometry.source.endsWith("-v2")
    ? viewportRects
    : normalizeViewportHighlightRects(viewportRects, {
        pageWidth: viewport.width,
        pageHeight: viewport.height,
        source: geometry.source.startsWith("ocr-") ? "ocr" : "native",
      });
  return displayRects.map((rect, index) => {
    return {
      key: `${annotation.id}:${index}`,
      left: rect.left,
      top: rect.top,
      width: Math.max(1, rect.right - rect.left),
      height: Math.max(1, rect.bottom - rect.top),
      color: annotation.color,
      kind: "annotation",
      annotationId: annotation.id,
    };
  });
}

function textNodesUnder(root: HTMLElement) {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const nodes: Text[] = [];
  let current = walker.nextNode();
  while (current) {
    nodes.push(current as Text);
    current = walker.nextNode();
  }
  return nodes;
}

function legacyHighlightRects(
  annotation: PdfAnnotation,
  textLayer: HTMLElement,
  pageRect: DOMRect,
): HighlightRect[] {
  if (annotation.annotationType !== "highlight" || !annotation.selectedText.trim()) return [];
  let source = "";
  try {
    source = (JSON.parse(annotation.positionJson) as { source?: string }).source ?? "";
  } catch {
    return [];
  }
  if (source !== "page-text") return [];

  const nodes = textNodesUnder(textLayer);
  const fullText = nodes.map((node) => node.data).join("");
  const target = annotation.selectedText.trim();
  const start = fullText.indexOf(target);
  if (start < 0) return [];
  const end = start + target.length;

  let cursor = 0;
  let startNode: Text | null = null;
  let endNode: Text | null = null;
  let startOffset = 0;
  let endOffset = 0;
  for (const node of nodes) {
    const next = cursor + node.data.length;
    if (!startNode && start >= cursor && start <= next) {
      startNode = node;
      startOffset = clamp(start - cursor, 0, node.data.length);
    }
    if (end >= cursor && end <= next) {
      endNode = node;
      endOffset = clamp(end - cursor, 0, node.data.length);
      break;
    }
    cursor = next;
  }
  if (!startNode || !endNode) return [];

  const range = document.createRange();
  range.setStart(startNode, startOffset);
  range.setEnd(endNode, endOffset);
  return Array.from(range.getClientRects())
    .filter((rect) => rect.width > 0.5 && rect.height > 0.5)
    .map((rect, index) => ({
      key: `${annotation.id}:legacy:${index}`,
      left: rect.left - pageRect.left,
      top: rect.top - pageRect.top,
      width: rect.width,
      height: rect.height,
      color: annotation.color,
      kind: "annotation",
      annotationId: annotation.id,
    }));
}

function textRangeForOffsets(nodes: Text[], start: number, end: number) {
  let cursor = 0;
  let startNode: Text | null = null;
  let endNode: Text | null = null;
  let startOffset = 0;
  let endOffset = 0;
  for (const node of nodes) {
    const next = cursor + node.data.length;
    if (!startNode && start >= cursor && start <= next) {
      startNode = node;
      startOffset = clamp(start - cursor, 0, node.data.length);
    }
    if (end >= cursor && end <= next) {
      endNode = node;
      endOffset = clamp(end - cursor, 0, node.data.length);
      break;
    }
    cursor = next;
  }
  if (!startNode || !endNode) return null;
  const range = document.createRange();
  range.setStart(startNode, startOffset);
  range.setEnd(endNode, endOffset);
  return range;
}

function searchHighlightRects(
  query: string,
  textLayer: HTMLElement,
  pageRect: DOMRect,
  active: boolean,
): HighlightRect[] {
  const normalizedQuery = query.replace(/\s+/g, " ").trim().toLocaleLowerCase();
  if (normalizedQuery.length < 2) return [];
  const nodes = textNodesUnder(textLayer);
  const fullText = nodes.map((node) => node.data).join("");
  const haystack = fullText.toLocaleLowerCase();
  const rects: HighlightRect[] = [];
  let cursor = 0;
  let matchIndex = 0;
  while (cursor < haystack.length && matchIndex < 50) {
    const start = haystack.indexOf(normalizedQuery, cursor);
    if (start < 0) break;
    const range = textRangeForOffsets(nodes, start, start + normalizedQuery.length);
    if (range) {
      for (const rect of Array.from(range.getClientRects())) {
        if (rect.width <= 0.5 || rect.height <= 0.5) continue;
        rects.push({
          key: `search:${matchIndex}:${rects.length}`,
          left: rect.left - pageRect.left,
          top: rect.top - pageRect.top,
          width: rect.width,
          height: rect.height,
          color: "search",
          kind: "search",
          active,
        });
      }
    }
    matchIndex += 1;
    cursor = start + Math.max(1, normalizedQuery.length);
  }
  return rects;
}

type OcrWordViewportRect = {
  index: number;
  word: PdfOcrWord;
  left: number;
  top: number;
  width: number;
  height: number;
};

function ocrWordViewportRect(
  word: PdfOcrWord,
  viewport: PageViewport,
  rotation: PdfReadingState["rotation"],
): Omit<OcrWordViewportRect, "index" | "word"> {
  const x = clamp(word.left, 0, 1);
  const y = clamp(word.top, 0, 1);
  const width = clamp(word.width, 0, 1);
  const height = clamp(word.height, 0, 1);
  if (rotation === 90) {
    return {
      left: (1 - y - height) * viewport.width,
      top: x * viewport.height,
      width: height * viewport.width,
      height: width * viewport.height,
    };
  }
  if (rotation === 180) {
    return {
      left: (1 - x - width) * viewport.width,
      top: (1 - y - height) * viewport.height,
      width: width * viewport.width,
      height: height * viewport.height,
    };
  }
  if (rotation === 270) {
    return {
      left: y * viewport.width,
      top: (1 - x - width) * viewport.height,
      width: height * viewport.width,
      height: width * viewport.height,
    };
  }
  return {
    left: x * viewport.width,
    top: y * viewport.height,
    width: width * viewport.width,
    height: height * viewport.height,
  };
}

function isCjkCharacter(character: string | undefined) {
  if (!character) return false;
  const code = character.codePointAt(0) ?? 0;
  return (
    (code >= 0x3400 && code <= 0x4dbf)
    || (code >= 0x4e00 && code <= 0x9fff)
    || (code >= 0xf900 && code <= 0xfaff)
    || (code >= 0x3040 && code <= 0x30ff)
    || (code >= 0xac00 && code <= 0xd7af)
  );
}

function ocrWordsNeedSpace(previous: string, current: string) {
  const previousLast = Array.from(previous).at(-1);
  const currentFirst = Array.from(current)[0];
  if (isCjkCharacter(previousLast) && isCjkCharacter(currentFirst)) return false;
  if (currentFirst && ",.;:!?%)]}，。；：！？、）》】".includes(currentFirst)) return false;
  if (previousLast && "([{（【《".includes(previousLast)) return false;
  return true;
}

function ocrSearchHighlightRects(
  query: string,
  words: OcrWordViewportRect[],
  active: boolean,
): HighlightRect[] {
  const needle = query.replace(/\s+/g, " ").trim().toLocaleLowerCase();
  if (needle.length < 2 || !words.length) return [];
  let text = "";
  const offsets: Array<{ start: number; end: number; word: OcrWordViewportRect }> = [];
  let previous = "";
  for (const item of words) {
    if (text && ocrWordsNeedSpace(previous, item.word.text)) text += " ";
    const start = text.length;
    text += item.word.text;
    offsets.push({ start, end: text.length, word: item });
    previous = item.word.text;
  }
  const haystack = text.toLocaleLowerCase();
  const rects: HighlightRect[] = [];
  let cursor = 0;
  let match = 0;
  while (cursor < haystack.length && match < 50) {
    const start = haystack.indexOf(needle, cursor);
    if (start < 0) break;
    const end = start + needle.length;
    for (const item of offsets) {
      if (item.end <= start || item.start >= end) continue;
      rects.push({
        key: `ocr-search:${match}:${item.word.index}`,
        left: item.word.left,
        top: item.word.top,
        width: Math.max(1, item.word.width),
        height: Math.max(1, item.word.height),
        color: "search",
        kind: "search",
        active,
      });
    }
    cursor = start + Math.max(1, needle.length);
    match += 1;
  }
  return rects;
}

function calculateScale(
  viewport: PageViewport,
  fitMode: PdfReadingState["fitMode"],
  zoom: number,
  containerWidth: number,
  containerHeight: number,
) {
  const usableWidth = Math.max(280, containerWidth - PAGE_MARGIN * 2);
  const usableHeight = Math.max(320, containerHeight - PAGE_MARGIN * 2);
  if (fitMode === "width") {
    return clamp(usableWidth / viewport.width, MIN_SCALE, MAX_SCALE);
  }
  if (fitMode === "page") {
    return clamp(
      Math.min(usableWidth / viewport.width, usableHeight / viewport.height),
      MIN_SCALE,
      MAX_SCALE,
    );
  }
  return clamp(zoom, MIN_SCALE, MAX_SCALE);
}

function buildOffsets(heights: number[]) {
  const offsets = new Array<number>(heights.length + 1).fill(0);
  for (let index = 0; index < heights.length; index += 1) {
    offsets[index + 1] = offsets[index] + heights[index] + PAGE_GAP;
  }
  return offsets;
}

function pageAtOffset(offsets: number[], y: number, pageCount: number) {
  if (pageCount <= 1) return 1;
  let low = 0;
  let high = pageCount - 1;
  while (low <= high) {
    const mid = Math.floor((low + high) / 2);
    if (offsets[mid] <= y && y < offsets[mid + 1]) return mid + 1;
    if (offsets[mid] > y) high = mid - 1;
    else low = mid + 1;
  }
  return clamp(low + 1, 1, pageCount);
}

function PdfEditorPage({
  pdfDocument,
  linkService,
  pageNumber,
  fitMode,
  zoom,
  rotation,
  containerWidth,
  containerHeight,
  annotations,
  searchQuery,
  activeSearchPage,
  focusedAnnotationId,
  focusedPageNumber,
  onMetrics,
  onSelectionContext,
  onAnnotationContext,
  onExternalHighlightContext,
  loadOcrPageLayer,
  ocrLayerRevision,
  onError,
}: {
  pdfDocument: PDFDocumentProxy;
  linkService: SimpleLinkService;
  pageNumber: number;
  fitMode: PdfReadingState["fitMode"];
  zoom: number;
  rotation: PdfReadingState["rotation"];
  containerWidth: number;
  containerHeight: number;
  annotations: PdfAnnotation[];
  searchQuery: string;
  activeSearchPage: number | null;
  focusedAnnotationId: string | null;
  focusedPageNumber: number | null;
  onMetrics: (pageNumber: number, metrics: PageMetrics) => void;
  onSelectionContext: (selection: PdfEditorSelection) => void;
  onAnnotationContext: (action: PdfEditorAnnotationAction) => void;
  onExternalHighlightContext: (action: PdfEditorExternalHighlightAction) => void;
  loadOcrPageLayer?: (pageNumber: number) => Promise<PdfOcrPageLayer | null>;
  ocrLayerRevision: number;
  onError: (message: string) => void;
}) {
  const pageShellRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const textLayerRef = useRef<HTMLDivElement | null>(null);
  const ocrLayerRef = useRef<HTMLDivElement | null>(null);
  const annotationLayerRef = useRef<HTMLDivElement | null>(null);
  const renderTaskRef = useRef<RenderTask | null>(null);
  const textLayerTaskRef = useRef<TextLayer | null>(null);
  const annotationLayerTaskRef = useRef<AnnotationLayer | null>(null);
  const pageProxyRef = useRef<PDFPageProxy | null>(null);
  const viewportRef = useRef<PageViewport | null>(null);
  const [viewport, setViewport] = useState<PageViewport | null>(null);
  const [hasNativeText, setHasNativeText] = useState<boolean | null>(null);
  const [ocrLayer, setOcrLayer] = useState<PdfOcrPageLayer | null>(null);
  const [legacyRects, setLegacyRects] = useState<HighlightRect[]>([]);
  const [searchRects, setSearchRects] = useState<HighlightRect[]>([]);
  const [rendering, setRendering] = useState(true);

  useEffect(() => {
    let disposed = false;
    const renderAbort = new AbortController();
    setRendering(true);
    setHasNativeText(null);
    setOcrLayer(null);
    setLegacyRects([]);

    const renderPage = async () => {
      const page = await pdfDocument.getPage(pageNumber);
      if (disposed || renderAbort.signal.aborted) {
        page.cleanup();
        return;
      }
      pageProxyRef.current = page;
      const baseViewport = page.getViewport({ scale: 1, rotation });
      const scale = calculateScale(baseViewport, fitMode, zoom, containerWidth, containerHeight);
      const nextViewport = page.getViewport({ scale, rotation });
      viewportRef.current = nextViewport;
      setViewport(nextViewport);
      onMetrics(pageNumber, { width: nextViewport.width, height: nextViewport.height });

      const pageShell = pageShellRef.current;
      const canvas = canvasRef.current;
      const textLayerContainer = textLayerRef.current;
      const annotationLayerContainer = annotationLayerRef.current;
      if (!pageShell || !canvas || !textLayerContainer || !annotationLayerContainer || disposed) return;

      pageShell.style.setProperty("--scale-factor", String(nextViewport.scale));
      pageShell.style.setProperty("--total-scale-factor", String(nextViewport.scale));

      const preferredRatio = Math.min(globalThis.devicePixelRatio || 1, MAX_CANVAS_PIXEL_RATIO);
      const ratio = boundedCanvasRatio(nextViewport, preferredRatio);
      canvas.width = Math.max(1, Math.floor(nextViewport.width * ratio));
      canvas.height = Math.max(1, Math.floor(nextViewport.height * ratio));
      canvas.style.width = `${nextViewport.width}px`;
      canvas.style.height = `${nextViewport.height}px`;

      const releaseRenderPermit = await PAGE_RENDER_SCHEDULER.acquire(renderAbort.signal);
      try {
        if (disposed || renderAbort.signal.aborted) return;
        renderTaskRef.current?.cancel();
        const renderTask = page.render({
          canvas,
          viewport: nextViewport,
          transform: ratio === 1 ? undefined : [ratio, 0, 0, ratio, 0, 0],
          annotationMode: AnnotationMode.ENABLE_FORMS,
        });
        renderTaskRef.current = renderTask;

        textLayerTaskRef.current?.cancel();
        textLayerContainer.replaceChildren();
        textLayerContainer.style.width = `${nextViewport.width}px`;
        textLayerContainer.style.height = `${nextViewport.height}px`;
        const textContent = await page.getTextContent({ includeMarkedContent: true });
        if (disposed) return;
        setHasNativeText(textContent.items.some((item) => "str" in item && item.str.trim().length > 0));
        const textLayer = new TextLayer({
          textContentSource: textContent,
          container: textLayerContainer,
          viewport: nextViewport,
        });
        textLayerTaskRef.current = textLayer;

        annotationLayerTaskRef.current?.destroy();
        annotationLayerContainer.replaceChildren();
        annotationLayerContainer.style.width = `${nextViewport.width}px`;
        annotationLayerContainer.style.height = `${nextViewport.height}px`;
        const annotationViewport = nextViewport.clone({ dontFlip: true });
        const pdfAnnotations = (await page.getAnnotations({ intent: "display" })).filter(
          (annotation) => annotation.titleObj?.str !== MANAGED_PDF_ANNOTATION_AUTHOR,
        );
        if (disposed) return;
        const annotationLayer = new AnnotationLayer({
          div: annotationLayerContainer,
          page,
          viewport: annotationViewport,
          linkService,
          annotationStorage: pdfDocument.annotationStorage,
          accessibilityManager: null,
          annotationCanvasMap: new Map(),
          annotationEditorUIManager: null,
          structTreeLayer: null,
          commentManager: null,
        });
        annotationLayerTaskRef.current = annotationLayer;

        const textLayerRendering = textLayer.render().then(() => {
          if (disposed || renderAbort.signal.aborted) return;
          const endOfContent = document.createElement("div");
          endOfContent.className = "endOfContent";
          textLayerContainer.append(endOfContent);

          const beginSelection = () => textLayerContainer.classList.add("selecting");
          const endSelection = () => textLayerContainer.classList.remove("selecting");
          textLayerContainer.addEventListener("mousedown", beginSelection, { signal: renderAbort.signal });
          document.addEventListener("pointerup", endSelection, { signal: renderAbort.signal });
          globalThis.addEventListener("blur", endSelection, { signal: renderAbort.signal });
        });

        const auxiliaryLayers = Promise.allSettled([
          textLayerRendering,
          annotationLayer.render({
            viewport: annotationViewport,
            div: annotationLayerContainer,
            annotations: pdfAnnotations,
            page,
            linkService,
            annotationStorage: pdfDocument.annotationStorage,
            renderForms: true,
          }),
        ]);
        await renderTask.promise;
        const auxiliaryResults = await auxiliaryLayers;
        if (disposed) return;
        for (const result of auxiliaryResults) {
          if (result.status === "rejected" && !isRenderingCancelled(result.reason)) {
            console.warn("PDF auxiliary layer rendering failed", result.reason);
          }
        }
        const externalHighlightIds = new Set(
          pdfAnnotations
            .filter((annotation) => annotation.annotationType === AnnotationType.HIGHLIGHT)
            .map((annotation) => String(annotation.id)),
        );
        for (const element of annotationLayerContainer.querySelectorAll<HTMLElement>(
          "[data-annotation-id]",
        )) {
          const annotationId = element.dataset.annotationId ?? "";
          if (!externalHighlightIds.has(annotationId)) continue;
          element.dataset.externalHighlight = "true";
          element.title = "右键删除此 PDF 外部高亮";
          element.addEventListener("contextmenu", (event) => {
            event.preventDefault();
            event.stopPropagation();
            onExternalHighlightContext({ pageNumber, annotationId });
          }, { signal: renderAbort.signal });
        }

        setRendering(false);
      } finally {
        releaseRenderPermit();
      }
    };

    void renderPage().catch((error: unknown) => {
      if (disposed || isRenderingCancelled(error)) return;
      setRendering(false);
      onError(error instanceof Error ? error.message : String(error));
    });

    return () => {
      disposed = true;
      renderAbort.abort();
      const renderTask = renderTaskRef.current;
      const page = pageProxyRef.current;
      renderTask?.cancel();
      renderTaskRef.current = null;
      textLayerTaskRef.current?.cancel();
      textLayerTaskRef.current = null;
      annotationLayerTaskRef.current?.destroy();
      annotationLayerTaskRef.current = null;
      const canvas = canvasRef.current;
      if (canvas) {
        const context = canvas.getContext("2d");
        context?.clearRect(0, 0, canvas.width, canvas.height);
        canvas.width = 0;
        canvas.height = 0;
      }
      textLayerRef.current?.replaceChildren();
      ocrLayerRef.current?.replaceChildren();
      annotationLayerRef.current?.replaceChildren();
      if (page) {
        if (renderTask) {
          void renderTask.promise
            .catch(() => undefined)
            .finally(() => page.cleanup());
        } else {
          page.cleanup();
        }
      }
      pageProxyRef.current = null;
      viewportRef.current = null;
    };
  }, [
    containerHeight,
    containerWidth,
    linkService,
    onExternalHighlightContext,
    onError,
    onMetrics,
    pageNumber,
    pdfDocument,
    fitMode,
    rotation,
    zoom,
  ]);

  useEffect(() => {
    let disposed = false;
    if (hasNativeText !== false || !loadOcrPageLayer) {
      setOcrLayer(null);
      return () => {
        disposed = true;
      };
    }
    void loadOcrPageLayer(pageNumber)
      .then((layer) => {
        if (!disposed) setOcrLayer(layer);
      })
      .catch((error: unknown) => {
        if (!disposed) onError(error instanceof Error ? error.message : String(error));
      });
    return () => {
      disposed = true;
    };
  }, [hasNativeText, loadOcrPageLayer, ocrLayerRevision, onError, pageNumber]);

  const ocrWordRects = useMemo(() => {
    if (!viewport || !ocrLayer) return [];
    return ocrLayer.words.map((word, index) => ({
      index,
      word,
      ...ocrWordViewportRect(word, viewport, rotation),
    }));
  }, [ocrLayer, rotation, viewport]);

  useEffect(() => {
    const textLayer = textLayerRef.current;
    const pageShell = pageShellRef.current;
    if (!textLayer || !pageShell || rendering) {
      if (!annotations.some((annotation) => annotation.positionJson.includes('"source":"page-text"'))) {
        setLegacyRects([]);
      }
      setSearchRects([]);
      return;
    }
    const pageRect = pageShell.getBoundingClientRect();
    setLegacyRects(
      annotations.flatMap((annotation) => legacyHighlightRects(annotation, textLayer, pageRect)),
    );
    setSearchRects(
      hasNativeText === false && ocrWordRects.length
        ? ocrSearchHighlightRects(searchQuery, ocrWordRects, activeSearchPage === pageNumber)
        : searchHighlightRects(searchQuery, textLayer, pageRect, activeSearchPage === pageNumber),
    );
  }, [
    activeSearchPage,
    annotations,
    hasNativeText,
    ocrWordRects,
    pageNumber,
    rendering,
    searchQuery,
    viewport,
  ]);

  const annotationRects = useMemo(() => {
    if (!viewport) return legacyRects;
    const geometry = annotations.flatMap((annotation) =>
      viewportRectsFromGeometry(annotation, viewport),
    );
    return [...geometry, ...legacyRects];
  }, [annotations, legacyRects, viewport]);

  const highlightRects = useMemo(
    () => [...annotationRects, ...searchRects],
    [annotationRects, searchRects],
  );

  const annotationAnchors = useMemo(() => {
    if (!viewport) return [];
    return annotations.flatMap((annotation) => {
      const geometry = parsePdfMarkGeometry(annotation.positionJson, annotation.pageNumber);
      const rect = geometry?.rects[0];
      if (!rect) return [];
      const first = viewport.convertToViewportPoint(rect.x1, rect.y1);
      const second = viewport.convertToViewportPoint(rect.x2, rect.y2);
      return [{
        annotationId: annotation.id,
        left: Math.min(first[0], second[0]),
        top: Math.min(first[1], second[1]),
      }];
    });
  }, [annotations, viewport]);

  const annotationAtPoint = (clientX: number, clientY: number) => {
    const pageShell = pageShellRef.current;
    if (!pageShell) return null;
    const pageRect = pageShell.getBoundingClientRect();
    const localX = clientX - pageRect.left;
    const localY = clientY - pageRect.top;
    const hit = [...annotationRects]
      .reverse()
      .find((rect) =>
        rect.annotationId
        && localX >= rect.left - 2
        && localX <= rect.left + rect.width + 2
        && localY >= rect.top - 2
        && localY <= rect.top + rect.height + 2,
      );
    if (!hit?.annotationId) return null;
    return annotations.find((annotation) => annotation.id === hit.annotationId) ?? null;
  };

  const emitSelectionContext = (clientX: number, clientY: number) => {
    const pageShell = pageShellRef.current;
    const textLayer = textLayerRef.current;
    const ocrTextLayer = ocrLayerRef.current;
    const currentViewport = viewportRef.current;
    const selection = globalThis.getSelection();
    if (pageShell && textLayer && currentViewport && selection && !selection.isCollapsed && selection.rangeCount > 0) {
      const range = selection.getRangeAt(0);
      const common = range.commonAncestorContainer.nodeType === Node.TEXT_NODE
        ? range.commonAncestorContainer.parentNode
        : range.commonAncestorContainer;
      const selectedText = selection.toString().replace(/\s+/g, " ").trim();
      if (common && selectedText && textLayer.contains(common)) {
        const pageRect = pageShell.getBoundingClientRect();
        const viewportRects = normalizeViewportHighlightRects(
          Array.from(range.getClientRects())
            .filter((rect) => rect.width > 0.5 && rect.height > 0.5)
            .map((rect) => ({
              left: rect.left - pageRect.left,
              top: rect.top - pageRect.top,
              right: rect.right - pageRect.left,
              bottom: rect.bottom - pageRect.top,
            })),
          {
            pageWidth: currentViewport.width,
            pageHeight: currentViewport.height,
            source: "native",
          },
        );
        const rects = viewportRects.map((rect) => {
          const first = currentViewport.convertToPdfPoint(rect.left, rect.top);
          const second = currentViewport.convertToPdfPoint(rect.right, rect.bottom);
          return { x1: first[0], y1: first[1], x2: second[0], y2: second[1] };
        });
        if (rects.length) {
          onSelectionContext({
            x: clientX,
            y: clientY,
            pageNumber,
            selectedText,
            positionJson: serializePdfMarkGeometry("pdf-text-layer-v2", pageNumber, rects),
          });
          return true;
        }
      }
      if (common && selectedText && ocrTextLayer?.contains(common)) {
        const selectedIndexes = Array.from(ocrTextLayer.querySelectorAll<HTMLElement>("[data-ocr-word-index]"))
          .filter((element) => {
            try {
              return range.intersectsNode(element);
            } catch {
              return false;
            }
          })
          .map((element) => Number(element.dataset.ocrWordIndex))
          .filter(Number.isFinite);
        const viewportRects = normalizeViewportHighlightRects(
          ocrWordRects
            .filter((item) => selectedIndexes.includes(item.index))
            .map((item) => ({
              left: item.left,
              top: item.top,
              right: item.left + item.width,
              bottom: item.top + item.height,
            })),
          {
            pageWidth: currentViewport.width,
            pageHeight: currentViewport.height,
            source: "ocr",
          },
        );
        const rects = viewportRects.map((rect) => {
          const first = currentViewport.convertToPdfPoint(rect.left, rect.top);
          const second = currentViewport.convertToPdfPoint(rect.right, rect.bottom);
          return { x1: first[0], y1: first[1], x2: second[0], y2: second[1] };
        });
        if (rects.length) {
          onSelectionContext({
            x: clientX,
            y: clientY,
            pageNumber,
            selectedText,
            positionJson: serializePdfMarkGeometry("ocr-word-layer-v2", pageNumber, rects),
          });
          return true;
        }
      }
    }
    return false;
  };

  const handleMouseUp = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (event.button !== 0 || annotationLayerRef.current?.contains(event.target as Node)) return;
    if (emitSelectionContext(event.clientX, event.clientY)) event.stopPropagation();
  };

  const handleContextMenu = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (emitSelectionContext(event.clientX, event.clientY)) {
      event.preventDefault();
      event.stopPropagation();
      return;
    }

    const annotation = annotationAtPoint(event.clientX, event.clientY);
    if (!annotation) return;
    event.preventDefault();
    event.stopPropagation();
    onAnnotationContext({ x: event.clientX, y: event.clientY, annotation });
  };

  const handlePageClick = (event: ReactMouseEvent<HTMLDivElement>) => {
    if (annotationLayerRef.current?.contains(event.target as Node)) return;
    const selection = globalThis.getSelection();
    if (selection && !selection.isCollapsed) return;
    const annotation = annotationAtPoint(event.clientX, event.clientY);
    if (!annotation) return;
    onAnnotationContext({ x: event.clientX, y: event.clientY, annotation });
  };

  const width = viewport?.width ?? Math.max(300, containerWidth - PAGE_MARGIN * 2);
  const height = viewport?.height ?? Math.max(420, containerHeight - PAGE_MARGIN * 2);

  return (
    <article
      ref={pageShellRef}
      className="pdf-editor-page"
      data-page-number={pageNumber}
      data-page-focused={focusedPageNumber === pageNumber ? "true" : undefined}
      style={{ width, height }}
      onMouseUp={handleMouseUp}
      onContextMenu={handleContextMenu}
      onClick={handlePageClick}
    >
      <canvas ref={canvasRef} className="pdf-editor-canvas" aria-label={`PDF 第 ${pageNumber} 页`} />
      <div className="pdf-editor-highlight-layer" aria-hidden="true">
        {highlightRects.map((rect) => (
          <span
            key={rect.key}
            data-color={rect.color}
            data-kind={rect.kind}
            data-focused={rect.annotationId === focusedAnnotationId ? "true" : undefined}
            data-active={rect.active ? "true" : undefined}
            data-annotation-id={rect.annotationId}
            style={{ left: rect.left, top: rect.top, width: rect.width, height: rect.height }}
          />
        ))}
        {annotationAnchors.map((anchor) => (
          <i
            key={`anchor:${anchor.annotationId}`}
            data-annotation-anchor-id={anchor.annotationId}
            style={{
              position: "absolute",
              left: anchor.left,
              top: anchor.top,
              width: 1,
              height: 1,
              opacity: 0,
              pointerEvents: "none",
            }}
          />
        ))}
      </div>
      <div ref={textLayerRef} className="pdf-editor-text-layer textLayer" />
      <div ref={ocrLayerRef} className="pdf-editor-ocr-text-layer" data-ready={ocrLayer?.words.length ? "true" : undefined}>
        {hasNativeText === false ? ocrWordRects.map((item) => (
          <span
            key={`ocr:${pageNumber}:${item.index}`}
            data-ocr-word-index={item.index}
            data-confidence={Math.round(item.word.confidence)}
            style={{
              left: item.left,
              top: item.top,
              width: Math.max(1, item.width),
              height: Math.max(1, item.height),
              fontSize: Math.max(2, item.height * 0.82),
              lineHeight: `${Math.max(2, item.height)}px`,
            }}
          >
            {item.word.text}{" "}
          </span>
        )) : null}
      </div>
      <div ref={annotationLayerRef} className="pdf-editor-annotation-layer annotationLayer" />
      <span className="pdf-editor-page-number">{pageNumber}</span>
      {rendering ? <div className="pdf-editor-page-loading">正在渲染第 {pageNumber} 页…</div> : null}
    </article>
  );
}

const PdfEditorPageMemo = memo(PdfEditorPage);

export const PdfEditorWorkspace = forwardRef<PdfEditorWorkspaceHandle, PdfEditorWorkspaceProps>(
  function PdfEditorWorkspace(
    {
      sourceUrl,
      totalPages,
      reading,
      annotations,
      searchQuery = "",
      activeSearchPage = null,
      onPageChange,
      onSelectionContext,
      onAnnotationContext,
      onExternalHighlightContext,
      onZoomDelta,
      loadOcrPageLayer,
      ocrLayerRevision = 0,
      onLoadingChange,
      onError,
    },
    ref,
  ) {
    const scrollRef = useRef<HTMLDivElement | null>(null);
    const loadingTaskRef = useRef<PDFDocumentLoadingTask | null>(null);
    const pdfDocumentRef = useRef<PDFDocumentProxy | null>(null);
    const restoredScrollRef = useRef(false);
    const previousViewModeRef = useRef(reading.viewMode);
    const scrollFrameRef = useRef<number | null>(null);
    const pageReportTimerRef = useRef<number | null>(null);
    const focusTimerRef = useRef<number | null>(null);
    const pageFocusTimerRef = useRef<number | null>(null);
    const annotationScrollTimerRef = useRef<number | null>(null);
    const wheelZoomLockRef = useRef(0);
    const anchorProgrammaticUntilRef = useRef(0);
    const lastReportedPageRef = useRef<number | null>(null);
    const pendingAnchorRef = useRef<ScrollAnchor | null>(null);
    const metricsAnchorFrameRef = useRef(0);
    const [focusedAnnotationId, setFocusedAnnotationId] = useState<string | null>(null);
    const [focusedPageNumber, setFocusedPageNumber] = useState<number | null>(null);
    const [pdfDocument, setPdfDocument] = useState<PDFDocumentProxy | null>(null);
    const [linkService, setLinkService] = useState<SimpleLinkService | null>(null);
    const [containerSize, setContainerSize] = useState({ width: 900, height: 700 });
    const [firstPageRatio, setFirstPageRatio] = useState(792 / 1120);
    const [pageHeights, setPageHeights] = useState<number[]>(() =>
      new Array(Math.max(1, totalPages)).fill(1000),
    );
    const [scrollTop, setScrollTop] = useState(0);
    const [documentVisible, setDocumentVisible] = useState(
      () => globalThis.document.visibilityState !== "hidden",
    );
    const pageHeightsRef = useRef(pageHeights);
    const containerSizeRef = useRef(containerSize);

    const captureScrollAnchor = useCallback((viewportY?: number): ScrollAnchor | null => {
      const element = scrollRef.current;
      if (!element || reading.viewMode === "single") return null;
      const heights = pageHeightsRef.current;
      if (!heights.length) return null;
      const offsets = buildOffsets(heights);
      const anchorViewportY = clamp(
        viewportY ?? element.clientHeight * 0.32,
        0,
        Math.max(0, element.clientHeight),
      );
      const documentY = element.scrollTop + anchorViewportY;
      const pageNumber = pageAtOffset(offsets, documentY, heights.length);
      const pageHeight = Math.max(1, heights[pageNumber - 1] ?? 1);
      const pageStart = offsets[pageNumber - 1] ?? 0;
      return {
        pageNumber,
        pageRatio: clamp((documentY - pageStart) / pageHeight, 0, 1),
        viewportY: anchorViewportY,
        expiresAt: performance.now() + 900,
      };
    }, [reading.viewMode]);

    const restorePendingAnchor = useCallback(() => {
      const anchor = pendingAnchorRef.current;
      const element = scrollRef.current;
      if (!anchor || !element || reading.viewMode === "single") return;
      if (performance.now() > anchor.expiresAt) {
        pendingAnchorRef.current = null;
        return;
      }
      const heights = pageHeightsRef.current;
      if (!heights.length) return;
      const page = clamp(anchor.pageNumber, 1, heights.length);
      const offsets = buildOffsets(heights);
      const pageHeight = Math.max(1, heights[page - 1] ?? 1);
      const rawTop = (offsets[page - 1] ?? 0) + pageHeight * anchor.pageRatio - anchor.viewportY;
      const maxTop = Math.max(0, element.scrollHeight - element.clientHeight);
      const targetTop = clamp(rawTop, 0, maxTop);
      anchorProgrammaticUntilRef.current = performance.now() + 100;
      element.scrollTop = targetTop;
      setScrollTop(targetTop);
    }, [reading.viewMode]);

    useEffect(() => {
      const updateVisibility = () => setDocumentVisible(globalThis.document.visibilityState !== "hidden");
      globalThis.document.addEventListener("visibilitychange", updateVisibility);
      return () => globalThis.document.removeEventListener("visibilitychange", updateVisibility);
    }, []);

    useEffect(() => {
      const element = scrollRef.current;
      if (!element) return;
      const update = () => {
        const next = {
          width: Math.max(320, element.clientWidth),
          height: Math.max(360, element.clientHeight),
        };
        const previous = containerSizeRef.current;
        if (Math.abs(previous.width - next.width) < 1 && Math.abs(previous.height - next.height) < 1) return;
        if (pdfDocument && restoredScrollRef.current) {
          const existingAnchor = pendingAnchorRef.current;
          if (!existingAnchor || performance.now() > existingAnchor.expiresAt) {
            pendingAnchorRef.current = captureScrollAnchor();
          } else {
            existingAnchor.expiresAt = performance.now() + 900;
          }
        }
        containerSizeRef.current = next;
        setContainerSize(next);
      };
      // During a window drag ResizeObserver fires every frame; debounce so the
      // whole page-render pipeline only re-runs once resizing settles.
      let resizeTimer = 0;
      const scheduleUpdate = () => {
        if (resizeTimer) window.clearTimeout(resizeTimer);
        resizeTimer = window.setTimeout(update, 100);
      };
      update();
      const observer = new ResizeObserver(scheduleUpdate);
      observer.observe(element);
      return () => {
        if (resizeTimer) window.clearTimeout(resizeTimer);
        observer.disconnect();
      };
    }, [captureScrollAnchor, pdfDocument]);

    useEffect(() => {
      let disposed = false;
      restoredScrollRef.current = false;
      lastReportedPageRef.current = null;
      if (pageReportTimerRef.current !== null) {
        window.clearTimeout(pageReportTimerRef.current);
        pageReportTimerRef.current = null;
      }
      onLoadingChange?.(true);
      setPdfDocument(null);
      setLinkService(null);

      const task = getDocument({
        url: sourceUrl,
        enableXfa: true,
        useSystemFonts: true,
        disableAutoFetch: false,
      });
      loadingTaskRef.current = task;

      void task.promise
        .then(async (documentProxy: PDFDocumentProxy) => {
          if (disposed) return;
          pdfDocumentRef.current = documentProxy;
          const service = new SimpleLinkService();
          service.setDocument(documentProxy);
          const firstPage = await documentProxy.getPage(1);
          const base = firstPage.getViewport({ scale: 1, rotation: 0 });
          firstPage.cleanup();
          if (disposed) return;
          setFirstPageRatio(base.width / Math.max(1, base.height));
          setPdfDocument(documentProxy);
          setLinkService(service);
          onLoadingChange?.(false);
        })
        .catch((error: unknown) => {
          if (disposed) return;
          onLoadingChange?.(false);
          onError(error instanceof Error ? error.message : String(error));
        });

      return () => {
        disposed = true;
        const currentTask = loadingTaskRef.current;
        loadingTaskRef.current = null;
        pdfDocumentRef.current = null;
        if (currentTask) void currentTask.destroy().catch(() => undefined);
        TextLayer.cleanup();
      };
    }, [onError, onLoadingChange, sourceUrl]);

    const estimatedPageHeight = useMemo(() => {
      const width = Math.max(300, containerSize.width - PAGE_MARGIN * 2);
      const rotatedRatio = reading.rotation === 90 || reading.rotation === 270
        ? 1 / Math.max(0.1, firstPageRatio)
        : firstPageRatio;
      const naturalHeight = width / Math.max(0.1, rotatedRatio);
      if (reading.fitMode === "page") {
        return Math.min(naturalHeight, Math.max(320, containerSize.height - PAGE_MARGIN * 2));
      }
      if (reading.fitMode === "custom") {
        const baseWidth = 612 * reading.zoom;
        return baseWidth / Math.max(0.1, rotatedRatio);
      }
      return naturalHeight;
    }, [containerSize.height, containerSize.width, firstPageRatio, reading.fitMode, reading.rotation, reading.zoom]);

    const layoutSignatureRef = useRef("");
    useEffect(() => {
      const count = Math.max(1, pdfDocument?.numPages ?? totalPages);
      const signature = `${pdfDocument ? "doc" : "none"}:${reading.fitMode}:${reading.rotation}:${reading.zoom}:${estimatedPageHeight.toFixed(1)}`;
      const layoutChanged = layoutSignatureRef.current !== signature;
      layoutSignatureRef.current = signature;
      if (layoutChanged) {
        if (pdfDocument && restoredScrollRef.current) {
          const existingAnchor = pendingAnchorRef.current;
          if (!existingAnchor || performance.now() > existingAnchor.expiresAt) {
            pendingAnchorRef.current = captureScrollAnchor();
          } else {
            existingAnchor.expiresAt = performance.now() + 900;
          }
        }
        const next = new Array(count).fill(estimatedPageHeight);
        pageHeightsRef.current = next;
        setPageHeights(next);
        return;
      }
      const current = pageHeightsRef.current;
      if (current.length === count) return;
      const next = new Array(count).fill(estimatedPageHeight);
      for (let index = 0; index < Math.min(current.length, next.length); index += 1) {
        const previous = current[index];
        if (Number.isFinite(previous) && previous > 0) next[index] = previous;
      }
      pageHeightsRef.current = next;
      setPageHeights(next);
    }, [captureScrollAnchor, estimatedPageHeight, pdfDocument, reading.fitMode, reading.rotation, reading.zoom, totalPages]);

    const offsets = useMemo(() => buildOffsets(pageHeights), [pageHeights]);

    useEffect(() => {
      if (!pendingAnchorRef.current) return;
      let second = 0;
      const first = window.requestAnimationFrame(() => {
        restorePendingAnchor();
        second = window.requestAnimationFrame(restorePendingAnchor);
      });
      return () => {
        window.cancelAnimationFrame(first);
        if (second) window.cancelAnimationFrame(second);
      };
    }, [offsets, restorePendingAnchor]);

    const pageCount = Math.max(1, pdfDocument?.numPages ?? totalPages);
    const currentVisiblePage = useMemo(() => {
      if (reading.viewMode === "single") return clamp(reading.currentPage, 1, pageCount);
      return pageAtOffset(offsets, scrollTop + containerSize.height * 0.36, pageCount);
    }, [containerSize.height, offsets, pageCount, reading.currentPage, reading.viewMode, scrollTop]);

    const renderRange = useMemo(() => {
      if (reading.viewMode === "single") {
        const current = clamp(reading.currentPage, 1, pageCount);
        return { start: current, end: current };
      }
      const topPage = pageAtOffset(offsets, scrollTop, pageCount);
      const bottomPage = pageAtOffset(offsets, scrollTop + containerSize.height, pageCount);
      return {
        start: Math.max(1, topPage - RENDER_OVERSCAN_PAGES),
        end: Math.min(pageCount, bottomPage + RENDER_OVERSCAN_PAGES),
      };
    }, [containerSize.height, offsets, pageCount, reading.currentPage, reading.viewMode, scrollTop]);

    useEffect(() => {
      if (!pdfDocument || restoredScrollRef.current || !scrollRef.current) return;
      restoredScrollRef.current = true;
      previousViewModeRef.current = reading.viewMode;
      const targetPage = clamp(reading.currentPage, 1, pageCount);
      const targetOffset = reading.viewMode === "single"
        ? 0
        : reading.scrollOffset > 0
          ? reading.scrollOffset
          : offsets[targetPage - 1] ?? 0;
      scrollRef.current.scrollTop = targetOffset;
      setScrollTop(targetOffset);
    }, [offsets, pageCount, pdfDocument, reading.currentPage, reading.scrollOffset, reading.viewMode]);

    useEffect(() => {
      const element = scrollRef.current;
      if (!pdfDocument || !element || previousViewModeRef.current === reading.viewMode) return;
      previousViewModeRef.current = reading.viewMode;
      const targetOffset = reading.viewMode === "single"
        ? 0
        : offsets[clamp(reading.currentPage, 1, pageCount) - 1] ?? 0;
      element.scrollTop = targetOffset;
      setScrollTop(targetOffset);
    }, [offsets, pageCount, pdfDocument, reading.currentPage, reading.viewMode]);

    useEffect(() => {
      if (!pdfDocument) return;
      const pageChanged = lastReportedPageRef.current !== currentVisiblePage;
      if (pageChanged) {
        lastReportedPageRef.current = currentVisiblePage;
        if (pageReportTimerRef.current !== null) {
          window.clearTimeout(pageReportTimerRef.current);
          pageReportTimerRef.current = null;
        }
        onPageChange(currentVisiblePage, scrollTop);
        return;
      }
      if (pageReportTimerRef.current !== null) return;
      pageReportTimerRef.current = window.setTimeout(() => {
        pageReportTimerRef.current = null;
        onPageChange(currentVisiblePage, scrollRef.current?.scrollTop ?? scrollTop);
      }, 180);
    }, [currentVisiblePage, onPageChange, pdfDocument, scrollTop]);

    const scrollToPage = useCallback((pageNumber: number, behavior: ScrollBehavior = "smooth") => {
      const element = scrollRef.current;
      if (!element) return;
      if (reading.viewMode === "single") {
        element.scrollTo({ top: 0, behavior });
        return;
      }
      const page = clamp(pageNumber, 1, pageCount);
      element.scrollTo({ top: offsets[page - 1] ?? 0, behavior });
    }, [offsets, pageCount, reading.viewMode]);

    const focusPage = useCallback((
      pageNumber: number,
      behavior: ScrollBehavior = "smooth",
    ) => {
      if (pageFocusTimerRef.current !== null) window.clearTimeout(pageFocusTimerRef.current);
      const page = clamp(pageNumber, 1, pageCount);
      setFocusedPageNumber(page);
      scrollToPage(page, behavior);
      pageFocusTimerRef.current = window.setTimeout(() => {
        pageFocusTimerRef.current = null;
        setFocusedPageNumber((current) => current === page ? null : current);
      }, 1800);
    }, [pageCount, scrollToPage]);

    const scrollToRenderedAnnotation = useCallback((
      annotationId: string,
      pageNumber: number,
      behavior: ScrollBehavior,
    ) => {
      const element = scrollRef.current;
      if (!element) return false;
      const pageElement = element.querySelector<HTMLElement>(
        `[data-page-number="${clamp(pageNumber, 1, pageCount)}"]`,
      );
      if (!pageElement) return false;
      const target = Array.from(
        pageElement.querySelectorAll<HTMLElement>("[data-annotation-id], [data-annotation-anchor-id]"),
      ).find((candidate) => (
        candidate.dataset.annotationId === annotationId
        || candidate.dataset.annotationAnchorId === annotationId
      ));
      if (!target) return false;
      const scrollerRect = element.getBoundingClientRect();
      const targetRect = target.getBoundingClientRect();
      const desiredTop = element.scrollTop
        + targetRect.top
        - scrollerRect.top
        - element.clientHeight * 0.32;
      const maxTop = Math.max(0, element.scrollHeight - element.clientHeight);
      element.scrollTo({ top: clamp(desiredTop, 0, maxTop), behavior });
      return true;
    }, [pageCount]);

    const focusAnnotation = useCallback((
      annotationId: string,
      pageNumber: number,
      behavior: ScrollBehavior = "smooth",
    ) => {
      if (focusTimerRef.current !== null) window.clearTimeout(focusTimerRef.current);
      if (annotationScrollTimerRef.current !== null) window.clearTimeout(annotationScrollTimerRef.current);
      const page = clamp(pageNumber, 1, pageCount);
      setFocusedAnnotationId(annotationId);
      setFocusedPageNumber(page);

      if (!scrollToRenderedAnnotation(annotationId, page, behavior)) {
        scrollToPage(page, "auto");
        let attempts = 0;
        const retry = () => {
          annotationScrollTimerRef.current = null;
          attempts += 1;
          if (scrollToRenderedAnnotation(annotationId, page, attempts <= 2 ? "auto" : behavior)) return;
          if (attempts < 40) {
            annotationScrollTimerRef.current = window.setTimeout(retry, 50);
          }
        };
        annotationScrollTimerRef.current = window.setTimeout(retry, 0);
      }

      if (pageFocusTimerRef.current !== null) window.clearTimeout(pageFocusTimerRef.current);
      pageFocusTimerRef.current = window.setTimeout(() => {
        pageFocusTimerRef.current = null;
        setFocusedPageNumber((current) => current === page ? null : current);
      }, 1800);
      focusTimerRef.current = window.setTimeout(() => {
        focusTimerRef.current = null;
        setFocusedAnnotationId((current) => current === annotationId ? null : current);
      }, 2200);
    }, [pageCount, scrollToPage, scrollToRenderedAnnotation]);

    const renderThumbnail = useCallback(async (pageNumber: number, maxWidth = 132) => {
      const documentProxy = pdfDocumentRef.current;
      if (!documentProxy) return null;
      const page = await documentProxy.getPage(clamp(pageNumber, 1, documentProxy.numPages));
      const baseViewport = page.getViewport({ scale: 1, rotation: reading.rotation });
      const thumbnailScale = clamp(maxWidth / Math.max(1, baseViewport.width), 0.05, 0.5);
      const thumbnailViewport = page.getViewport({ scale: thumbnailScale, rotation: reading.rotation });
      const canvas = globalThis.document.createElement("canvas");
      const ratio = Math.min(globalThis.devicePixelRatio || 1, 1.5);
      canvas.width = Math.max(1, Math.floor(thumbnailViewport.width * ratio));
      canvas.height = Math.max(1, Math.floor(thumbnailViewport.height * ratio));
      const renderTask = page.render({
        canvas,
        viewport: thumbnailViewport,
        transform: ratio === 1 ? undefined : [ratio, 0, 0, ratio, 0, 0],
      });
      try {
        await renderTask.promise;
        return canvas.toDataURL("image/jpeg", 0.78);
      } finally {
        const context = canvas.getContext("2d");
        context?.clearRect(0, 0, canvas.width, canvas.height);
        canvas.width = 0;
        canvas.height = 0;
        page.cleanup();
      }
    }, [reading.rotation]);

    useImperativeHandle(
      ref,
      () => ({ scrollToPage, focusPage, focusAnnotation, renderThumbnail }),
      [focusAnnotation, focusPage, renderThumbnail, scrollToPage],
    );

    useEffect(() => {
      const element = scrollRef.current;
      if (!element || !onZoomDelta) return;
      const handleWheelZoom = (event: WheelEvent) => {
        if (!(event.ctrlKey || event.metaKey) || event.deltaY === 0) return;
        event.preventDefault();
        const now = performance.now();
        if (now < wheelZoomLockRef.current) return;
        wheelZoomLockRef.current = now + 55;
        const rect = element.getBoundingClientRect();
        pendingAnchorRef.current = captureScrollAnchor(event.clientY - rect.top);
        onZoomDelta(event.deltaY < 0 ? 0.1 : -0.1);
      };
      element.addEventListener("wheel", handleWheelZoom, { passive: false });
      return () => element.removeEventListener("wheel", handleWheelZoom);
    }, [captureScrollAnchor, onZoomDelta]);

    const handleScroll = () => {
      const element = scrollRef.current;
      if (!element) return;
      if (scrollFrameRef.current !== null) return;
      scrollFrameRef.current = window.requestAnimationFrame(() => {
        scrollFrameRef.current = null;
        if (
          pendingAnchorRef.current
          && performance.now() > anchorProgrammaticUntilRef.current
        ) {
          pendingAnchorRef.current = null;
        }
        setScrollTop(element.scrollTop);
      });
    };

    useEffect(() => () => {
      if (scrollFrameRef.current !== null) window.cancelAnimationFrame(scrollFrameRef.current);
      if (metricsAnchorFrameRef.current) window.cancelAnimationFrame(metricsAnchorFrameRef.current);
      if (pageReportTimerRef.current !== null) window.clearTimeout(pageReportTimerRef.current);
      if (focusTimerRef.current !== null) window.clearTimeout(focusTimerRef.current);
      if (pageFocusTimerRef.current !== null) window.clearTimeout(pageFocusTimerRef.current);
      if (annotationScrollTimerRef.current !== null) window.clearTimeout(annotationScrollTimerRef.current);
    }, []);

    const updatePageMetrics = useCallback((pageNumber: number, metrics: PageMetrics) => {
      const current = pageHeightsRef.current;
      const index = pageNumber - 1;
      if (index < 0 || index >= current.length) return;
      const previousHeight = current[index];
      if (Math.abs(previousHeight - metrics.height) < 0.5) return;

      const element = scrollRef.current;
      const previousOffsets = buildOffsets(current);
      const pageBottomBefore = (previousOffsets[index] ?? 0) + previousHeight + PAGE_GAP;
      const delta = metrics.height - previousHeight;
      const next = [...current];
      next[index] = metrics.height;
      pageHeightsRef.current = next;
      setPageHeights(next);

      const pendingAnchor = pendingAnchorRef.current;
      if (pendingAnchor && performance.now() <= pendingAnchor.expiresAt) {
        if (metricsAnchorFrameRef.current) window.cancelAnimationFrame(metricsAnchorFrameRef.current);
        metricsAnchorFrameRef.current = window.requestAnimationFrame(() => {
          metricsAnchorFrameRef.current = 0;
          restorePendingAnchor();
        });
        return;
      }
      if (element && pageBottomBefore <= element.scrollTop + 1 && Math.abs(delta) >= 0.5) {
        const targetTop = Math.max(0, element.scrollTop + delta);
        element.scrollTop = targetTop;
          setScrollTop(targetTop);
      }
    }, [restorePendingAnchor]);

    // Group annotations once per change instead of filtering the whole list
    // for every visible page on every scroll frame.
    const annotationsByPage = useMemo(() => {
      const grouped = new Map<number, PdfAnnotation[]>();
      for (const annotation of annotations) {
        const list = grouped.get(annotation.pageNumber);
        if (list) list.push(annotation);
        else grouped.set(annotation.pageNumber, [annotation]);
      }
      return grouped;
    }, [annotations]);

    const pages = [];
    if (pdfDocument && linkService && documentVisible) {
      for (let pageNumber = renderRange.start; pageNumber <= renderRange.end; pageNumber += 1) {
        pages.push(
          <PdfEditorPageMemo
            key={`${pageNumber}:${reading.fitMode}:${reading.zoom}:${reading.rotation}`}
            pdfDocument={pdfDocument}
            linkService={linkService}
            pageNumber={pageNumber}
            fitMode={reading.fitMode}
            zoom={reading.zoom}
            rotation={reading.rotation}
            containerWidth={containerSize.width}
            containerHeight={containerSize.height}
            annotations={annotationsByPage.get(pageNumber) ?? EMPTY_ANNOTATIONS}
            searchQuery={searchQuery}
            activeSearchPage={activeSearchPage}
            focusedAnnotationId={focusedAnnotationId}
            focusedPageNumber={focusedPageNumber}
            onMetrics={updatePageMetrics}
            onSelectionContext={onSelectionContext}
            onAnnotationContext={onAnnotationContext}
            onExternalHighlightContext={onExternalHighlightContext}
            loadOcrPageLayer={loadOcrPageLayer}
            ocrLayerRevision={ocrLayerRevision}
            onError={onError}
          />,
        );
      }
    }

    const totalHeight = offsets[pageCount] ?? 0;
    const activePageHeight = pageHeights[clamp(reading.currentPage - 1, 0, pageHeights.length - 1)] ?? 1000;
    const topSpacer = !documentVisible || reading.viewMode === "single"
      ? 0
      : offsets[renderRange.start - 1] ?? 0;
    const renderedBottom = reading.viewMode === "single" ? 0 : offsets[renderRange.end] ?? 0;
    const bottomSpacer = !documentVisible
      ? reading.viewMode === "single" ? activePageHeight : totalHeight
      : reading.viewMode === "single"
        ? 0
        : Math.max(0, totalHeight - renderedBottom);

    return (
      <div
        ref={scrollRef}
        className={`pdf-editor-scroll${reading.viewMode === "single" ? " is-single-page" : ""}`}
        onScroll={handleScroll}
        data-current-page={currentVisiblePage}
        data-render-range={`${renderRange.start}-${renderRange.end}`}
        data-worker-status={pdfDocument ? "ready" : "loading"}
        data-render-suspended={!documentVisible ? "true" : undefined}
      >
        {!pdfDocument ? <div className="pdf-editor-document-loading">正在启动 PDF.js 渲染器…</div> : null}
        {pdfDocument ? (
          <div className="pdf-editor-pages" style={{ paddingTop: topSpacer, paddingBottom: bottomSpacer }}>
            {pages}
          </div>
        ) : null}
      </div>
    );
  },
);


type PdfEditorWorkspaceEntryProps = PdfEditorWorkspaceProps & {
  editorRef: Ref<PdfEditorWorkspaceHandle>;
};

export default function PdfEditorWorkspaceEntry({
  editorRef,
  ...props
}: PdfEditorWorkspaceEntryProps) {
  return <PdfEditorWorkspace ref={editorRef} {...props} />;
}

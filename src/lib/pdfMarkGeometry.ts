export type PdfMarkGeometrySource =
  | "pdf-text-layer-v1"
  | "ocr-word-layer-v1"
  | "pdf-text-layer-v2"
  | "ocr-word-layer-v2";

export type PdfPointRect = {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
};

export type PdfMarkGeometry = {
  source: PdfMarkGeometrySource;
  pageNumber: number;
  rects: PdfPointRect[];
};

const MAX_RECTS_PER_MARK = 256;

export type ViewportHighlightRect = {
  left: number;
  top: number;
  right: number;
  bottom: number;
};

export type HighlightRectNormalization = {
  pageWidth: number;
  pageHeight: number;
  source: "native" | "ocr";
};

function isSource(value: unknown): value is PdfMarkGeometrySource {
  return value === "pdf-text-layer-v1"
    || value === "ocr-word-layer-v1"
    || value === "pdf-text-layer-v2"
    || value === "ocr-word-layer-v2";
}

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value));

function verticalOverlap(left: ViewportHighlightRect, right: ViewportHighlightRect) {
  return Math.max(0, Math.min(left.bottom, right.bottom) - Math.max(left.top, right.top));
}

function containsRect(outer: ViewportHighlightRect, inner: ViewportHighlightRect) {
  const epsilon = 0.75;
  return outer.left <= inner.left + epsilon
    && outer.top <= inner.top + epsilon
    && outer.right >= inner.right - epsilon
    && outer.bottom >= inner.bottom - epsilon;
}

/**
 * Converts noisy DOM/OCR selection boxes into stable, PDF-style line segments.
 * Rectangles are clipped, deduplicated, grouped by visual line, and only merged
 * across normal word spacing. Large column gaps remain separate highlights.
 */
export function normalizeViewportHighlightRects(
  values: ViewportHighlightRect[],
  options: HighlightRectNormalization,
) {
  const pageWidth = Math.max(1, options.pageWidth);
  const pageHeight = Math.max(1, options.pageHeight);
  const clipped = values.flatMap((value) => {
    if (![value.left, value.top, value.right, value.bottom].every(Number.isFinite)) return [];
    const left = clamp(Math.min(value.left, value.right), 0, pageWidth);
    const right = clamp(Math.max(value.left, value.right), 0, pageWidth);
    const top = clamp(Math.min(value.top, value.bottom), 0, pageHeight);
    const bottom = clamp(Math.max(value.top, value.bottom), 0, pageHeight);
    if (right - left <= 0.5 || bottom - top <= 0.5) return [];
    return [{ left, top, right, bottom }];
  });

  const unique = clipped.filter((candidate, index) => !clipped.some((other, otherIndex) => (
    otherIndex !== index
    && containsRect(other, candidate)
    && (
      (other.right - other.left) * (other.bottom - other.top)
      > (candidate.right - candidate.left) * (candidate.bottom - candidate.top)
      || otherIndex < index
    )
  )));

  unique.sort((left, right) => (
    (left.top + left.bottom) / 2 - (right.top + right.bottom) / 2
    || left.left - right.left
  ));

  const lines: ViewportHighlightRect[][] = [];
  for (const rect of unique) {
    const rectHeight = rect.bottom - rect.top;
    const line = lines.find((items) => {
      const reference = items[0];
      const referenceHeight = reference.bottom - reference.top;
      return verticalOverlap(reference, rect) >= Math.min(referenceHeight, rectHeight) * 0.55;
    });
    if (line) line.push(rect);
    else lines.push([rect]);
  }

  const merged = lines.flatMap((line) => {
    line.sort((left, right) => left.left - right.left);
    const result: ViewportHighlightRect[] = [];
    for (const rect of line) {
      const previous = result.at(-1);
      if (!previous) {
        result.push({ ...rect });
        continue;
      }
      const commonHeight = Math.min(previous.bottom - previous.top, rect.bottom - rect.top);
      const maxGap = Math.max(1.5, commonHeight * (options.source === "ocr" ? 0.7 : 0.3));
      if (rect.left - previous.right <= maxGap) {
        previous.right = Math.max(previous.right, rect.right);
        previous.top = Math.min(previous.top, rect.top);
        previous.bottom = Math.max(previous.bottom, rect.bottom);
      } else {
        result.push({ ...rect });
      }
    }
    return result;
  });

  return merged
    .map((rect) => {
      const height = rect.bottom - rect.top;
      const inset = Math.min(1.5, height * 0.08);
      return { ...rect, top: rect.top + inset, bottom: rect.bottom - inset };
    })
    .filter((rect) => rect.right - rect.left > 0.5 && rect.bottom - rect.top > 0.5)
    .slice(0, MAX_RECTS_PER_MARK);
}

function parseRect(value: unknown): PdfPointRect | null {
  if (!value || typeof value !== "object") return null;
  const rect = value as Partial<PdfPointRect>;
  if (![rect.x1, rect.y1, rect.x2, rect.y2].every(Number.isFinite)) return null;
  return {
    x1: rect.x1 as number,
    y1: rect.y1 as number,
    x2: rect.x2 as number,
    y2: rect.y2 as number,
  };
}

function validPageNumber(value: unknown) {
  const pageNumber = Number(value);
  return Number.isInteger(pageNumber) && pageNumber > 0 ? pageNumber : null;
}

export function parsePdfMarkGeometry(
  positionJson: string,
  fallbackPageNumber: number,
): PdfMarkGeometry | null {
  try {
    const parsed = JSON.parse(positionJson) as Partial<PdfMarkGeometry>;
    if (!isSource(parsed.source) || !Array.isArray(parsed.rects)) return null;
    const rects = parsed.rects
      .slice(0, MAX_RECTS_PER_MARK)
      .map(parseRect)
      .filter((rect): rect is PdfPointRect => rect !== null);
    if (!rects.length) return null;
    return {
      source: parsed.source,
      // An annotation belongs to its database page. Do not let stale or edited
      // JSON move its visible geometry onto a different page.
      pageNumber: validPageNumber(fallbackPageNumber)
        ?? validPageNumber(parsed.pageNumber)
        ?? 1,
      rects,
    };
  } catch {
    return null;
  }
}

export function serializePdfMarkGeometry(
  source: PdfMarkGeometrySource,
  pageNumber: number,
  rects: PdfPointRect[],
) {
  const geometry = parsePdfMarkGeometry(
    JSON.stringify({ source, pageNumber, rects }),
    pageNumber,
  );
  if (!geometry) throw new Error("无法保存空白或无效的 PDF 高亮区域。");
  return JSON.stringify(geometry);
}

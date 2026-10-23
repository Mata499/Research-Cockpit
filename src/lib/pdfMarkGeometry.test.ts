import { describe, expect, it } from "vitest";
import {
  normalizeViewportHighlightRects,
  parsePdfMarkGeometry,
  serializePdfMarkGeometry,
} from "./pdfMarkGeometry";

describe("PDF mark geometry", () => {
  it("round-trips native text selections", () => {
    const encoded = serializePdfMarkGeometry("pdf-text-layer-v2", 3, [
      { x1: 10, y1: 20, x2: 80, y2: 32 },
    ]);

    expect(parsePdfMarkGeometry(encoded, 3)).toEqual({
      source: "pdf-text-layer-v2",
      pageNumber: 3,
      rects: [{ x1: 10, y1: 20, x2: 80, y2: 32 }],
    });
  });

  it("keeps an annotation on its authoritative database page", () => {
    const encoded = JSON.stringify({
      source: "ocr-word-layer-v1",
      pageNumber: 99,
      rects: [{ x1: 1, y1: 2, x2: 3, y2: 4 }],
    });

    expect(parsePdfMarkGeometry(encoded, 7)?.pageNumber).toBe(7);
  });

  it.each([
    "",
    "not-json",
    JSON.stringify({ source: "page-text", pageNumber: 1, rects: [] }),
    JSON.stringify({ source: "pdf-text-layer-v1", pageNumber: 1, rects: [] }),
    JSON.stringify({
      source: "pdf-text-layer-v1",
      pageNumber: 1,
      rects: [{ x1: 1, y1: "bad", x2: 3, y2: 4 }],
    }),
  ])("rejects malformed versioned geometry: %s", (value) => {
    expect(parsePdfMarkGeometry(value, 1)).toBeNull();
  });

  it("bounds pathological rectangle arrays", () => {
    const rects = Array.from({ length: 300 }, (_, index) => ({
      x1: index,
      y1: 0,
      x2: index + 1,
      y2: 1,
    }));
    const parsed = parsePdfMarkGeometry(JSON.stringify({
      source: "pdf-text-layer-v1",
      pageNumber: 1,
      rects,
    }), 1);

    expect(parsed?.rects).toHaveLength(256);
  });

  it("merges adjacent fragments on the same visual line", () => {
    const result = normalizeViewportHighlightRects([
      { left: 10, top: 20, right: 40, bottom: 32 },
      { left: 42, top: 20.5, right: 70, bottom: 32.5 },
      { left: 10, top: 40, right: 50, bottom: 52 },
    ], { pageWidth: 100, pageHeight: 100, source: "native" });

    expect(result).toHaveLength(2);
    expect(result[0]).toMatchObject({ left: 10, right: 70 });
    expect(result[1]).toMatchObject({ left: 10, right: 50 });
  });

  it("does not bridge a large blank or column gap", () => {
    const result = normalizeViewportHighlightRects([
      { left: 10, top: 20, right: 50, bottom: 32 },
      { left: 150, top: 20, right: 190, bottom: 32 },
    ], { pageWidth: 200, pageHeight: 100, source: "ocr" });

    expect(result).toHaveLength(2);
  });

  it("clips page overflow and removes contained duplicate fragments", () => {
    const result = normalizeViewportHighlightRects([
      { left: -20, top: 8, right: 80, bottom: 24 },
      { left: 10, top: 10, right: 70, bottom: 22 },
      { left: 95, top: 8, right: 130, bottom: 24 },
    ], { pageWidth: 100, pageHeight: 100, source: "native" });

    expect(result).toHaveLength(2);
    expect(result[0].left).toBe(0);
    expect(result[0].right).toBe(80);
    expect(result[1].right).toBe(100);
  });
});

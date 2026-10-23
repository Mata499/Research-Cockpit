import { describe, expect, it } from "vitest";
import { selectDroppedFilePaths, selectDroppedPdfPaths } from "./pdfDrop";

describe("PDF drop path selection", () => {
  it("keeps PDF files and ignores other entries", () => {
    expect(selectDroppedPdfPaths([
      "D:\\papers\\one.pdf",
      "D:\\papers\\notes.docx",
      "D:\\papers\\TWO.PDF",
    ])).toEqual({
      pdfPaths: ["D:\\papers\\one.pdf", "D:\\papers\\TWO.PDF"],
      ignoredCount: 1,
      duplicateCount: 0,
    });
  });

  it("deduplicates Windows paths case-insensitively", () => {
    expect(selectDroppedPdfPaths([
      "D:\\Papers\\paper.pdf",
      "d:/papers/PAPER.PDF",
    ])).toEqual({
      pdfPaths: ["D:\\Papers\\paper.pdf"],
      ignoredCount: 0,
      duplicateCount: 1,
    });
  });

  it("normalizes file URLs", () => {
    expect(selectDroppedPdfPaths(["file:///D:/papers/test%20paper.pdf"]).pdfPaths)
      .toEqual(["D:\\papers\\test paper.pdf"]);
  });
});


describe("generic file drop path selection", () => {
  it("keeps multiple file types while deduplicating paths", () => {
    expect(selectDroppedFilePaths([
      "D:\\files\\code.zip",
      "D:/files/report.docx",
      "d:/FILES/CODE.ZIP",
    ])).toEqual({
      paths: ["D:\\files\\code.zip", "D:\\files\\report.docx"],
      duplicateCount: 1,
    });
  });
});

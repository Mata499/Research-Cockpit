import { describe, expect, it } from "vitest";
import type { CommandAdapter, CommandArguments } from "./backend";
import { createPdfWorkspace } from "./pdfWorkspace";

function recordingAdapter(results: unknown[]) {
  const calls: Array<{ name: string; args?: CommandArguments }> = [];
  const adapter: CommandAdapter = {
    async invoke<T>(name: string, args?: CommandArguments): Promise<T> {
      calls.push({ name, args });
      const result = results.shift();
      if (result instanceof Error) throw result;
      return result as T;
    },
  };
  return { adapter, calls };
}

describe("PDF workspace", () => {
  it("opens a document as one consistent reader snapshot", async () => {
    const document = { literatureId: "lit-1", totalPages: 12 };
    const bookmarks = [{ id: "bookmark-1" }];
    const annotations = [{ id: "annotation-1" }];
    const { adapter, calls } = recordingAdapter([
      document,
      new Error("no saved state"),
      bookmarks,
      annotations,
    ]);

    const snapshot = await createPdfWorkspace(adapter).open("lit-1");

    expect(snapshot).toEqual({ document, readingState: null, bookmarks, annotations });
    expect(calls.map((call) => call.name)).toEqual([
      "pdf_reader_prepare",
      "pdf_reading_state_get",
      "pdf_bookmarks_list",
      "pdf_annotations_list",
    ]);
  });

  it("normalizes search text at the backend boundary", async () => {
    const { adapter, calls } = recordingAdapter([[]]);
    const workspace = createPdfWorkspace(adapter);

    await workspace.search("lit-1", "  neural networks  ", 200, "task-1");

    expect(calls[0]).toEqual({
      name: "pdf_text_search",
      args: {
        input: {
          literatureId: "lit-1",
          query: "neural networks",
          limit: 200,
          taskId: "task-1",
        },
      },
    });
  });

  it("keeps annotation export separate from revealing its result", async () => {
    const { adapter, calls } = recordingAdapter(["D:/exports/marks.md", undefined]);
    const workspace = createPdfWorkspace(adapter);

    const path = await workspace.exportAnnotations("lit-1", ["a-1", "a-2"]);
    await workspace.revealPath(path);

    expect(calls).toEqual([
      {
        name: "pdf_annotations_export_markdown",
        args: { input: { literatureId: "lit-1", annotationIds: ["a-1", "a-2"] } },
      },
      { name: "reveal_external_path", args: { path: "D:/exports/marks.md" } },
    ]);
  });

  it("exports portable PDF annotations through the dedicated backend command", async () => {
    const { adapter, calls } = recordingAdapter(["D:/exports/annotated.pdf"]);
    const workspace = createPdfWorkspace(adapter);

    expect(await workspace.exportAnnotatedPdf("lit-1", ["highlight-1"])).toBe(
      "D:/exports/annotated.pdf",
    );
    expect(calls).toEqual([{
      name: "pdf_annotations_export_pdf",
      args: { input: { literatureId: "lit-1", annotationIds: ["highlight-1"] } },
    }]);
  });

  it("syncs existing highlights into the original PDF through an explicit command", async () => {
    const { adapter, calls } = recordingAdapter([3]);
    const workspace = createPdfWorkspace(adapter);

    expect(await workspace.syncHighlightsToSource("lit-1")).toBe(3);
    expect(calls).toEqual([{
      name: "pdf_annotations_sync_to_source",
      args: { literatureId: "lit-1" },
    }]);
  });

  it("deletes a standard highlight created by another PDF editor", async () => {
    const { adapter, calls } = recordingAdapter([undefined]);
    const workspace = createPdfWorkspace(adapter);

    await workspace.deleteExternalHighlight("lit-1", 4, "27R");
    expect(calls).toEqual([{
      name: "pdf_external_highlight_delete",
      args: { literatureId: "lit-1", pageNumber: 4, annotationId: "27R" },
    }]);
  });
});

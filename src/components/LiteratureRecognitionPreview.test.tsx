import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LiteratureRecognitionPreview } from "./LiteratureRecognitionPreview";
import { command } from "../lib/backend";

vi.mock("../lib/backend", () => ({ command: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => `asset://${path}` }));

describe("literature import preview", () => {
  beforeEach(() => { vi.mocked(command).mockReset(); });

  it("switches pages within the analysis range and releases old previews", async () => {
    vi.mocked(command).mockImplementation(async (name, args) => name === "literature_preview_page"
      ? { id: `page-${args?.pageNumber}`, path: `page-${args?.pageNumber}.png` } : undefined);
    const view = render(<LiteratureRecognitionPreview sourcePath="paper.pdf" pageCount={20} />);
    await screen.findByAltText("PDF 第 1 页原文");
    expect(screen.getAllByRole("option")).toHaveLength(5);
    fireEvent.change(screen.getByLabelText("原文预览页码"), { target: { value: "2" } });
    await screen.findByAltText("PDF 第 2 页原文");
    expect(command).toHaveBeenCalledWith("literature_preview_release", { id: "page-1" });
    view.unmount();
    expect(command).toHaveBeenCalledWith("literature_preview_release", { id: "page-2" });
  });

  it("releases a preview that finishes after the dialog has closed", async () => {
    let finish: (value: { id: string; path: string }) => void = () => undefined;
    vi.mocked(command).mockImplementation((name) => name === "literature_preview_page"
      ? new Promise((resolve) => { finish = resolve; }) : Promise.resolve(undefined));
    const view = render(<LiteratureRecognitionPreview sourcePath="paper.pdf" pageCount={1} />);
    view.unmount();
    await act(async () => { finish({ id: "late-preview", path: "late.png" }); });
    await waitFor(() => expect(command).toHaveBeenCalledWith("literature_preview_release", { id: "late-preview" }));
  });
});

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { command } from "../lib/backend";
import { ZoteroKnowledgePage } from "./ZoteroKnowledgePage";

vi.mock("../lib/backend", () => ({ command: vi.fn() }));
vi.mock("./KnowledgePage", () => ({
  AllKnowledgeCardsModal: ({ focusCardId, onClose }: { focusCardId?: string; onClose: () => void }) => (
    <div role="dialog" aria-label="全部知识卡片"><span>{focusCardId || "卡片列表"}</span><button onClick={onClose}>关闭卡片</button></div>
  ),
}));

function CurrentQuery() {
  return <output aria-label="当前查询">{useLocation().search}</output>;
}

describe("knowledge card entry in the Zotero library", () => {
  beforeEach(() => {
    vi.mocked(command).mockReset();
    vi.mocked(command).mockResolvedValue({ connected: true, serverId: "test", syncedAt: null, collections: [], items: [] });
  });

  it("opens the card manager from the library header", async () => {
    render(<MemoryRouter><ZoteroKnowledgePage /></MemoryRouter>);
    fireEvent.click(screen.getByRole("button", { name: "全部知识卡片" }));
    expect(await screen.findByRole("dialog", { name: "全部知识卡片" })).toHaveTextContent("卡片列表");
  });

  it("opens a search result's card and clears only its query parameter on close", async () => {
    render(<MemoryRouter initialEntries={["/knowledge?card=outside-first-page&keep=yes"]}><ZoteroKnowledgePage /><CurrentQuery /></MemoryRouter>);
    expect(await screen.findByRole("dialog", { name: "全部知识卡片" })).toHaveTextContent("outside-first-page");
    fireEvent.click(screen.getByRole("button", { name: "关闭卡片" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(screen.getByLabelText("当前查询")).toHaveTextContent("?keep=yes");
  });

  it("keeps the search and selected paper when returning from compact details", async () => {
    const snapshot = {
      connected: true, serverId: "test", syncedAt: null, collections: [],
      items: ["Alpha", "Beta"].map((title) => ({
        key: title, title, itemType: "journalArticle", parentKey: null, authors: ["Author"],
        date: "2026", publication: "Journal", doi: "", abstractText: `${title} abstract`,
        url: "", tags: [], collectionKeys: [], contentType: "",
      })),
    };
    vi.mocked(command).mockImplementation(async (name) => name === "zotero_cached" || name === "zotero_refresh" ? snapshot : []);
    render(<MemoryRouter><ZoteroKnowledgePage /></MemoryRouter>);
    await screen.findByRole("button", { name: /Beta Author/ });
    fireEvent.change(screen.getByRole("textbox", { name: "搜索文献" }), { target: { value: "Beta" } });
    fireEvent.click(screen.getByRole("button", { name: /Beta Author/ }));
    expect(screen.getByRole("button", { name: "文献详情" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("heading", { name: "Beta" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "文献列表" }));
    expect(screen.getByRole("textbox", { name: "搜索文献" })).toHaveValue("Beta");
    expect(screen.getByRole("button", { name: /Beta Author/ })).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByRole("button", { name: /Alpha Author/ })).not.toBeInTheDocument();
    fireEvent.change(screen.getByRole("textbox", { name: "搜索文献" }), { target: { value: "missing" } });
    expect(screen.getByRole("button", { name: "文献详情" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "文献列表" })).toHaveAttribute("aria-pressed", "true");
  });
});

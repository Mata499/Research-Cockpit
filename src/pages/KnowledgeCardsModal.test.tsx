import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { command } from "../lib/backend";
import type { KnowledgeCard } from "../types";
import { AllKnowledgeCardsModal } from "../components/AllKnowledgeCardsModal";

vi.mock("../lib/backend", () => ({ command: vi.fn(), inTauri: () => false }));
vi.mock("../lib/confirm", () => ({ confirmDelete: vi.fn(async () => true) }));

const card = (id: string, title: string): KnowledgeCard => ({ id, title, summary: "核心摘要", content: "卡片全文", tags: [], sourceLiteratureId: null, sourceTitle: null, projectCount: 0, projectIds: [], updatedAt: "2026-10-18T10:00:00+08:00" });

describe("knowledge card management", () => {
  beforeEach(() => {
    vi.mocked(command).mockReset();
    vi.stubGlobal("CSS", { escape: (value: string) => value });
    if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
    vi.spyOn(HTMLElement.prototype, "scrollIntoView").mockImplementation(() => {});
  });
  afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

  it("loads and edits a searched card outside the first page", async () => {
    vi.mocked(command).mockImplementation(async (name, args) => {
      if (name === "project_choices") return [];
      const focused = (args?.args as { cardId?: string } | undefined)?.cardId;
      return { items: [card(focused ? "target" : "first", focused ? "搜索命中的卡片" : "第一页卡片")], total: 240, offset: 0, limit: 120 };
    });
    render(<AllKnowledgeCardsModal open focusCardId="target" onClose={() => {}} />);
    const title = await screen.findByText("搜索命中的卡片");
    fireEvent.click(within(title.closest("article")!).getByRole("button", { name: "编辑卡片" }));
    expect(screen.getByLabelText("卡片标题")).toHaveValue("搜索命中的卡片");
    expect(screen.getAllByLabelText("纯文本编辑器")[1]).toHaveValue("卡片全文");
  });

  it("creates, edits and deletes an independent card through existing commands", async () => {
    let cards: KnowledgeCard[] = [];
    vi.mocked(command).mockImplementation(async (name, args) => {
      if (name === "project_choices") return [];
      if (name === "knowledge_cards_list") return { items: cards, total: cards.length, offset: 0, limit: 120 };
      if (name === "knowledge_card_create" || name === "knowledge_card_update") {
        const input = args?.input as { title: string; summary: string; content: string; tags: string[]; projectIds: string[] };
        cards = [{ ...card("created", input.title), ...input }];
        return "created";
      }
      if (name === "knowledge_card_delete") cards = [];
      return undefined;
    });
    render(<AllKnowledgeCardsModal open onClose={() => {}} />);
    await screen.findByText("暂无知识卡片");
    fireEvent.click(screen.getByRole("button", { name: "新建独立卡片" }));
    fireEvent.change(screen.getByLabelText("卡片标题"), { target: { value: "新卡片" } });
    fireEvent.change(screen.getAllByLabelText("纯文本编辑器")[1], { target: { value: "保存的正文" } });
    fireEvent.click(screen.getByRole("button", { name: "保存卡片" }));
    await screen.findByText("新卡片");
    expect(command).toHaveBeenCalledWith("knowledge_card_create", expect.objectContaining({ input: expect.objectContaining({ title: "新卡片", content: "保存的正文", sourceLiteratureId: null }) }));
    fireEvent.click(screen.getByRole("button", { name: "编辑卡片" }));
    fireEvent.change(screen.getByLabelText("卡片标题"), { target: { value: "修改后的卡片" } });
    fireEvent.click(screen.getByRole("button", { name: "保存卡片" }));
    await screen.findByText("修改后的卡片");
    expect(command).toHaveBeenCalledWith("knowledge_card_update", expect.objectContaining({ input: expect.objectContaining({ id: "created", title: "修改后的卡片" }) }));
    fireEvent.click(screen.getByRole("button", { name: "删除卡片" }));
    await waitFor(() => expect(screen.queryByText("修改后的卡片")).not.toBeInTheDocument());
    expect(command).toHaveBeenCalledWith("knowledge_card_delete", { id: "created" });
  });
});

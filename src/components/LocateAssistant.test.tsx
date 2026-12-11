import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { command, inTauri } from "../lib/backend";
import type { LocateResult, SearchResult } from "../types";
import { LocateAssistant } from "./LocateAssistant";

vi.mock("../lib/backend", () => ({ command: vi.fn(), inTauri: vi.fn(() => true) }));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, resolve, reject };
}

const item = (id: string): SearchResult => ({
  entityType: "personal_file", entityId: id, title: id, subtitle: "个人文件", snippet: "", actionPath: `/personal-files?file=${id}`, score: 0,
});
const location = (id: string): LocateResult => ({
  found: true, kind: "personal_file", title: id, whereParts: ["个人文件", `目录-${id}`], actionPath: `/personal-files?file=${id}`, diskPath: `D:\\data\\${id}.pdf`, relativePath: `${id}.pdf`,
});
const tick = async () => { await act(async () => {}); };
const search = (query: string) => {
  fireEvent.change(screen.getByRole("textbox", { name: "定位关键词或问题" }), { target: { value: query } });
  fireEvent.click(screen.getByRole("button", { name: "搜索位置" }));
};
const mount = () => render(<LocateAssistant onClose={vi.fn()} onNavigate={vi.fn()} />);
const isBusy = () => expect(screen.getByRole("dialog")).toHaveAttribute("aria-busy", "true");

beforeEach(() => {
  vi.mocked(command).mockReset();
  vi.mocked(inTauri).mockReturnValue(true);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("LocateAssistant", () => {
  it("falls back from a fixed natural-language question, then locates the sole match", async () => {
    vi.mocked(command)
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([item("实验数据")])
      .mockResolvedValueOnce(location("实验数据"));
    mount();
    expect(screen.getByRole("textbox", { name: "定位关键词或问题" })).toHaveFocus();
    search("我的实验数据文件在哪");
    await tick();
    expect(command).toHaveBeenNthCalledWith(1, "global_search", { query: "我的实验数据文件在哪", limit: 30 });
    expect(command).toHaveBeenNthCalledWith(2, "global_search", { query: "实验数据文件", limit: 30 });
    expect(command).toHaveBeenNthCalledWith(3, "global_search", { query: "实验数据", limit: 30 });
    expect(screen.getByText(location("实验数据").diskPath!)).toBeInTheDocument();
  });

  it("keeps a matching exact filename ahead of simplified question variants", async () => {
    vi.mocked(command).mockResolvedValueOnce([item("我的实验数据文件在哪")]).mockResolvedValueOnce(location("exact"));
    mount();
    search("我的实验数据文件在哪");
    await tick();
    expect(command).toHaveBeenCalledTimes(2);
    expect(screen.getByText(location("exact").diskPath!)).toBeInTheDocument();
  });

  it("ignores an older search response, keeps the newer request busy, and shows every candidate", async () => {
    const oldSearch = deferred<SearchResult[]>();
    const newSearch = deferred<SearchResult[]>();
    vi.mocked(command).mockReturnValueOnce(oldSearch.promise).mockReturnValueOnce(newSearch.promise);
    mount();
    search("old");
    search("new");
    await act(async () => oldSearch.resolve([item("stale")]));
    isBusy();
    expect(command).toHaveBeenCalledTimes(2);
    expect(screen.queryByText("stale")).not.toBeInTheDocument();
    const candidates = Array.from({ length: 30 }, (_, index) => item(`候选-${index + 1}`));
    candidates[29] = { ...candidates[29], entityType: "mail_message" };
    await act(async () => newSearch.resolve(candidates));
    expect(screen.getAllByRole("listitem")).toHaveLength(30);
    expect(screen.getByRole("button", { name: /候选-30/ })).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toHaveAttribute("aria-busy", "false");
  });

  it("does not publish an obsolete error or finish the newer request", async () => {
    const oldSearch = deferred<SearchResult[]>();
    const newSearch = deferred<SearchResult[]>();
    vi.mocked(command).mockReturnValueOnce(oldSearch.promise).mockReturnValueOnce(newSearch.promise);
    mount();
    search("old");
    search("new");
    await act(async () => oldSearch.reject(new Error("stale failure")));
    expect(screen.queryByText("stale failure")).not.toBeInTheDocument();
    isBusy();
    await act(async () => newSearch.resolve([]));
    expect(screen.getByText("没有匹配的条目，换个关键词试试。")).toBeInTheDocument();
  });

  it("lets the newest candidate selection win even when the previous location arrives last", async () => {
    const first = deferred<LocateResult>();
    const second = deferred<LocateResult>();
    vi.mocked(command).mockResolvedValueOnce([item("A"), item("B")]).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    mount();
    search("file");
    await tick();
    fireEvent.click(screen.getByRole("button", { name: /A/ }));
    fireEvent.click(screen.getByRole("button", { name: /B/ }));
    await act(async () => second.resolve(location("B")));
    expect(screen.getByText(location("B").diskPath!)).toBeInTheDocument();
    await act(async () => first.resolve(location("A")));
    expect(screen.queryByText(location("A").diskPath!)).not.toBeInTheDocument();
    expect(screen.getByText(location("B").diskPath!)).toBeInTheDocument();
  });

  it("clearing input invalidates a pending automatic location and resets busy immediately", async () => {
    const pending = deferred<LocateResult>();
    vi.mocked(command).mockResolvedValueOnce([item("A")]).mockReturnValueOnce(pending.promise);
    mount();
    search("file");
    await tick();
    isBusy();
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "" } });
    expect(screen.getByRole("dialog")).toHaveAttribute("aria-busy", "false");
    await act(async () => pending.resolve(location("A")));
    expect(screen.queryByText(location("A").diskPath!)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "我的实验数据文件在哪" })).toBeInTheDocument();
  });

  it("unmounting prevents late searches from starting location or fallback requests", async () => {
    const pending = deferred<SearchResult[]>();
    vi.mocked(command).mockReturnValueOnce(pending.promise);
    const view = mount();
    search("我的数据在哪");
    view.unmount();
    await act(async () => pending.resolve([item("late")]));
    expect(command).toHaveBeenCalledTimes(1);
  });

  it("restarts the copy feedback timer and clears it on unmount", async () => {
    vi.useFakeTimers();
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    vi.mocked(command).mockResolvedValueOnce([item("A")]).mockResolvedValueOnce(location("A"));
    const view = mount();
    search("file");
    await tick();
    fireEvent.click(screen.getByRole("button", { name: "复制路径" }));
    await tick();
    expect(screen.getByRole("button", { name: "已复制" })).toBeInTheDocument();
    act(() => { vi.advanceTimersByTime(1000); });
    fireEvent.click(screen.getByRole("button", { name: "已复制" }));
    await tick();
    act(() => { vi.advanceTimersByTime(600); });
    expect(screen.getByRole("button", { name: "已复制" })).toBeInTheDocument();
    expect(writeText).toHaveBeenCalledWith(location("A").diskPath);
    view.unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("ignores clipboard completion when input has changed", async () => {
    vi.useFakeTimers();
    const pending = deferred<void>();
    vi.stubGlobal("navigator", { clipboard: { writeText: () => pending.promise } });
    vi.mocked(command).mockResolvedValueOnce([item("A")]).mockResolvedValueOnce(location("A"));
    mount();
    search("file");
    await tick();
    fireEvent.click(screen.getByRole("button", { name: "复制路径" }));
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "different" } });
    const timeout = vi.spyOn(window, "setTimeout");
    await act(async () => pending.resolve());
    expect(screen.queryByRole("button", { name: "已复制" })).not.toBeInTheDocument();
    expect(timeout).not.toHaveBeenCalledWith(expect.any(Function), 1600);
  });

  it("disables all local search entry points in browser preview", () => {
    vi.mocked(inTauri).mockReturnValue(false);
    mount();
    expect(screen.getByRole("button", { name: "搜索位置" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "我的实验数据文件在哪" })).toBeDisabled();
    expect(command).not.toHaveBeenCalled();
  });
});

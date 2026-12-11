import { describe, expect, it, vi } from "vitest";
import { buildQuickCommands, filterQuickCommands } from "./commandPalette";

function makeCommands() {
  return buildQuickCommands({
    theme: "light",
    sidebarPinned: false,
    navigate: vi.fn(),
    openQuickCapture: vi.fn(),
    openLocateAssistant: vi.fn(),
    toggleTheme: vi.fn(),
    toggleSidebarPinned: vi.fn(),
  });
}

describe("commandPalette", () => {
  it("returns curated featured commands when query is empty", () => {
    const commands = makeCommands();
    const featured = filterQuickCommands(commands, "");
    expect(featured.length).toBeGreaterThanOrEqual(8);
    expect(featured.every((item) => item.featured)).toBe(true);
    expect(featured.some((item) => item.id === "action-quick-capture")).toBe(true);
    expect(featured.some((item) => item.id === "nav-knowledge")).toBe(true);
  });

  it("matches Chinese and English keywords including multi-token queries", () => {
    const commands = makeCommands();
    expect(filterQuickCommands(commands, "zotero")[0]?.id).toBe("nav-knowledge");
    expect(filterQuickCommands(commands, "深色 模式")[0]?.id).toBe("action-theme");
    expect(filterQuickCommands(commands, "这东西在哪")[0]?.id).toBe("action-locate");
    expect(filterQuickCommands(commands, "回收站")[0]?.id).toBe("nav-trash");
  });

  it("caps filtered results and returns empty list for unmatched queries", () => {
    const commands = makeCommands();
    expect(filterQuickCommands(commands, "前往").length).toBeLessThanOrEqual(6);
    expect(filterQuickCommands(commands, "definitely-not-a-command-xyz")).toEqual([]);
  });
});

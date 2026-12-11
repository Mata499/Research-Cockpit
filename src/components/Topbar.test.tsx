import { fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useUiStore } from "../store/ui";
import { Topbar } from "./Topbar";

vi.mock("../lib/backend", () => ({
  command: vi.fn().mockResolvedValue([]),
  inTauri: () => false,
}));

vi.mock("./QuickCaptureDrawer", () => ({
  QuickCaptureDrawer: ({ open }: { open: boolean }) => (open ? <div role="dialog" aria-label="快速记录抽屉" /> : null),
}));

vi.mock("./LocateAssistant", () => ({
  LocateAssistant: ({ onClose }: { onClose: () => void }) => (
    <div role="dialog" aria-label="定位助手"><button onClick={onClose}>关闭</button></div>
  ),
}));

function RouteProbe() {
  return <output aria-label="当前路由">{useLocation().pathname}</output>;
}

describe("Topbar Ctrl+K command palette", () => {
  beforeEach(() => {
    useUiStore.setState({ theme: "light", sidebarPinned: false, quickCaptureOpen: false });
  });

  it("opens quick commands on Ctrl+K and navigates via keyboard Enter", () => {
    render(
      <MemoryRouter initialEntries={["/"]}>
        <Topbar />
        <RouteProbe />
      </MemoryRouter>,
    );

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(screen.getByRole("listbox", { name: "全局搜索与命令面板" })).toBeInTheDocument();

    const input = screen.getByPlaceholderText("搜索内容或输入命令…");
    fireEvent.change(input, { target: { value: "zotero" } });
    expect(screen.getByRole("option", { name: /前往：Zotero 知识库/ })).toBeInTheDocument();

    fireEvent.keyDown(input, { key: "Enter" });
    expect(screen.getByLabelText("当前路由")).toHaveTextContent("/knowledge");
  });

  it("toggles theme through the command palette", () => {
    render(
      <MemoryRouter initialEntries={["/"]}>
        <Topbar />
      </MemoryRouter>,
    );

    const input = screen.getByPlaceholderText("搜索内容或输入命令…");
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "深色" } });
    fireEvent.click(screen.getByRole("option", { name: /切换为深色模式/ }));
    expect(useUiStore.getState().theme).toBe("dark");
  });
});

import { act, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router";
import { beforeEach, describe, expect, it } from "vitest";
import { useUiStore } from "../store/ui";
import { Sidebar } from "./Sidebar";

function CurrentPage() {
  return <output aria-label="当前页面">{useLocation().pathname}</output>;
}

function renderSidebar() {
  const { container } = render(<MemoryRouter><Sidebar /><CurrentPage /></MemoryRouter>);
  return container.querySelector("aside")!;
}

describe("sidebar collapse after navigation", () => {
  beforeEach(() => useUiStore.setState({ sidebarPinned: false }));

  it("collapses on selection without removing link focus and reopens on a new pointer entry", () => {
    const sidebar = renderSidebar();
    const link = screen.getByRole("link", { name: "邮件管家" });
    act(() => link.focus());
    fireEvent.click(link);
    expect(screen.getByLabelText("当前页面")).toHaveTextContent("/mail");
    expect(sidebar).toHaveClass("app-sidebar--dismissed");
    expect(link).toHaveFocus();
    fireEvent.pointerLeave(sidebar);
    expect(sidebar).toHaveClass("app-sidebar--dismissed");
    fireEvent.pointerEnter(sidebar);
    expect(sidebar).not.toHaveClass("app-sidebar--dismissed");
  });

  it("allows keyboard focus on the next navigation item to reopen the sidebar", () => {
    const sidebar = renderSidebar();
    fireEvent.click(screen.getByRole("link", { name: "邮件管家" }));
    expect(sidebar).toHaveClass("app-sidebar--dismissed");
    act(() => screen.getByRole("link", { name: "科研项目" }).focus());
    expect(sidebar).not.toHaveClass("app-sidebar--dismissed");
  });

  it("keeps pinned navigation expanded and collapses when unpinned", () => {
    const sidebar = renderSidebar();
    fireEvent.click(screen.getByRole("button", { name: "固定侧栏" }));
    fireEvent.click(screen.getByRole("link", { name: "设置" }));
    expect(sidebar).toHaveClass("app-sidebar--pinned");
    expect(sidebar).not.toHaveClass("app-sidebar--dismissed");
    fireEvent.click(screen.getByRole("button", { name: "取消固定侧栏" }));
    expect(sidebar).not.toHaveClass("app-sidebar--pinned");
    expect(sidebar).toHaveClass("app-sidebar--dismissed");
  });

  it("leaves modified clicks available for opening a separate tab", () => {
    const sidebar = renderSidebar();
    document.addEventListener("click", (event) => event.preventDefault(), { once: true });
    fireEvent.click(screen.getByRole("link", { name: "邮件管家" }), { ctrlKey: true });
    expect(sidebar).not.toHaveClass("app-sidebar--dismissed");
    expect(screen.getByLabelText("当前页面")).toHaveTextContent("/");
  });
});

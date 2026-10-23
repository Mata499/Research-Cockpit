import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { command } from "../lib/backend";
import { ProjectZoteroPanel, ZoteroProjectAssociations } from "./ZoteroProjectLinks";

vi.mock("../lib/backend", () => ({ command: vi.fn() }));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}

const projects = [{ id: "p1", name: "项目一" }, { id: "p2", name: "项目二" }];

describe("Zotero project request ownership", () => {
  beforeEach(() => { vi.mocked(command).mockReset(); });

  it.each(["success", "failure"])("ignores a previous paper's late %s", async (outcome) => {
    const old = deferred<typeof projects>();
    vi.mocked(command).mockImplementation(async (name, args) => {
      if (name === "zotero_projects_list") return projects;
      if (name === "zotero_linked_projects") return args?.itemKey === "AAAABBBB" ? old.promise : [projects[1]];
      return undefined;
    });
    const view = render(<MemoryRouter><ZoteroProjectAssociations itemKey="AAAABBBB" /></MemoryRouter>);
    await waitFor(() => expect(command).toHaveBeenCalledWith("zotero_linked_projects", { itemKey: "AAAABBBB" }));
    view.rerender(<MemoryRouter><ZoteroProjectAssociations itemKey="CCCCDDDD" /></MemoryRouter>);
    expect(await screen.findByRole("checkbox", { name: "项目二" })).toBeChecked();
    await act(async () => {
      if (outcome === "success") old.resolve([projects[0]]);
      else old.reject(new Error("old paper request failed"));
    });
    expect(screen.getByRole("checkbox", { name: "项目二" })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: "项目一" })).not.toBeChecked();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("does not let a previous paper's mutation refresh or unlock the current paper", async () => {
    const first = deferred<void>();
    const second = deferred<void>();
    let secondLinked = false;
    vi.mocked(command).mockImplementation(async (name, args) => {
      if (name === "zotero_projects_list") return projects;
      if (name === "zotero_linked_projects") return args?.itemKey === "CCCCDDDD" && secondLinked ? [projects[1]] : [];
      if (name === "zotero_project_link") {
        if (args?.itemKey === "AAAABBBB") return first.promise;
        await second.promise;
        secondLinked = true;
      }
      return undefined;
    });
    const view = render(<MemoryRouter><ZoteroProjectAssociations itemKey="AAAABBBB" /></MemoryRouter>);
    fireEvent.click(await screen.findByRole("checkbox", { name: "项目一" }));
    view.rerender(<MemoryRouter><ZoteroProjectAssociations itemKey="CCCCDDDD" /></MemoryRouter>);
    fireEvent.click(await screen.findByRole("checkbox", { name: "项目二" }));
    await act(async () => { first.resolve(); });
    expect(screen.getByRole("checkbox", { name: "项目二" })).toBeDisabled();
    const oldReads = vi.mocked(command).mock.calls.filter(([name, args]) => name === "zotero_linked_projects" && args?.itemKey === "AAAABBBB");
    expect(oldReads).toHaveLength(1);
    await act(async () => { second.resolve(); });
    await waitFor(() => expect(screen.getByRole("checkbox", { name: "项目二" })).toBeChecked());
    expect(screen.getByRole("checkbox", { name: "项目二" })).toBeEnabled();
  });

  it("does not show the previous project's linked papers after a route change", async () => {
    const old = deferred<unknown[]>();
    const paper = (key: string, title: string) => ({ key, title, authors: "Author", date: "2026", collectionKeys: [], pdfKey: null, presentInCache: true });
    vi.mocked(command).mockImplementation(async (name, args) => {
      if (name === "zotero_cached") return { items: [], syncedAt: null };
      if (name === "zotero_project_items") return args?.projectId === "p1" ? old.promise : [paper("CCCCDDDD", "当前项目文献")];
      return undefined;
    });
    const view = render(<MemoryRouter><ProjectZoteroPanel projectId="p1" /></MemoryRouter>);
    await waitFor(() => expect(command).toHaveBeenCalledWith("zotero_project_items", { projectId: "p1" }));
    view.rerender(<MemoryRouter><ProjectZoteroPanel projectId="p2" /></MemoryRouter>);
    await screen.findByText("当前项目文献");
    await act(async () => { old.resolve([paper("AAAABBBB", "旧项目文献")]); });
    expect(screen.getByText("当前项目文献")).toBeInTheDocument();
    expect(screen.queryByText("旧项目文献")).not.toBeInTheDocument();
  });
});

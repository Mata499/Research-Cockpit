import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { projectWorkspace } from "../../lib/projectWorkspace";
import type { CursorPage, ProjectDetail, TaskItem } from "../../types";
import { TasksTab } from "./TasksTab";

const project: ProjectDetail = {
  id: "project-1", name: "项目一", status: "active", currentStage: null, progress: 0,
  plannedEndDate: null, nearestDeadline: null, blockedCount: 0, priority: 1, pinned: false,
  description: "", updatedAt: "2026-11-26T10:00:00+08:00", goal: "", startDate: null,
  createdAt: "2026-11-26T10:00:00+08:00", achievementId: null,
  stages: [
    { id: "stage-1", projectId: "project-1", name: "准备", weight: 1, position: 0, progress: 0, taskCount: 200 },
    { id: "stage-2", projectId: "project-1", name: "实验", weight: 1, position: 1, progress: 0, taskCount: 1 },
  ],
  counts: { tasks: 201, experiments: 0, literature: 0, files: 0 },
};

const task = (id: string, overrides: Partial<TaskItem> = {}): TaskItem => ({
  id, projectId: project.id, parentId: null, stageId: "stage-1", stageName: "准备",
  title: `任务 ${id}`, description: "", status: "not_started", importance: "normal",
  dueAt: null, estimatedMinutes: null, weight: 1, progress: 0, dependencyBlocked: false,
  createdAt: "2026-11-26T10:00:00+08:00", updatedAt: "2026-11-26T10:00:00+08:00",
  ...overrides,
});
const firstPage = Array.from({ length: 200 }, (_, index) => task(String(index + 1)));
const target = task("201", { stageId: "stage-2", stageName: "实验" });
const pageOf = (items: TaskItem[], total = items.length, offset = 0): CursorPage<TaskItem> => ({ items, total, offset, limit: 200 });
const onChanged = async () => {};

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((done, fail) => { resolve = done; reject = fail; });
  return { promise, resolve, reject };
}

function focusedRow() {
  return screen.getByText("任务 201").closest("tr")!;
}

describe("TasksTab task deep links", () => {
  beforeEach(() => {
    vi.stubGlobal("CSS", { escape: (value: string) => value });
    if (!HTMLElement.prototype.scrollIntoView) HTMLElement.prototype.scrollIntoView = () => {};
    vi.spyOn(HTMLElement.prototype, "scrollIntoView").mockImplementation(() => {});
  });
  afterEach(() => { vi.restoreAllMocks(); vi.unstubAllGlobals(); });

  it("reveals and scrolls to task 201 in a read-only project", async () => {
    vi.spyOn(projectWorkspace, "loadTasks").mockImplementation(async (_projectId, query) => (
      query.page === 0 ? pageOf(firstPage, 201) : pageOf([target], 201, 200)
    ));
    render(<TasksTab project={{ ...project, status: "completed" }} onChanged={onChanged} focusTaskId="201" />);

    expect((await screen.findByText("任务 201")).closest("button")).toBeDisabled();
    expect(focusedRow()).toHaveClass("search-context-focus");
    expect(screen.getByText("2 / 2 · 共 201 条")).toBeInTheDocument();
    await waitFor(() => expect(HTMLElement.prototype.scrollIntoView).toHaveBeenCalled());
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("上一页"));
    expect(await screen.findByText("任务 1")).toBeInTheDocument();
    expect(screen.queryByText("任务 201")).not.toBeInTheDocument();
  });

  it("clears an excluding stage filter and does not keep forcing the focused page", async () => {
    vi.spyOn(projectWorkspace, "loadTasks").mockImplementation(async (_projectId, query) => (
      query.stageId === "stage-1" ? pageOf([task("1")]) : pageOf([task("1"), target])
    ));
    const view = render(<TasksTab project={project} onChanged={onChanged} />);
    await screen.findByText("任务 1");
    await act(async () => { fireEvent.change(screen.getByLabelText("按项目阶段筛选任务"), { target: { value: "stage-1" } }); });
    expect(screen.getByLabelText("按项目阶段筛选任务")).toHaveValue("stage-1");

    view.rerender(<TasksTab project={project} onChanged={onChanged} focusTaskId="201" />);
    await screen.findByText("任务 201");
    expect(screen.getByLabelText("按项目阶段筛选任务")).toHaveValue("all");
    expect(focusedRow()).toHaveClass("search-context-focus");
    await waitFor(() => expect(HTMLElement.prototype.scrollIntoView).toHaveBeenCalled());

    await act(async () => { fireEvent.change(screen.getByLabelText("按项目阶段筛选任务"), { target: { value: "stage-1" } }); });
    expect(await screen.findByText("任务 1")).toBeInTheDocument();
    view.rerender(<TasksTab project={{ ...project }} onChanged={onChanged} focusTaskId="201" />);
    expect(screen.getByLabelText("按项目阶段筛选任务")).toHaveValue("stage-1");
    expect(screen.queryByText("任务 201")).not.toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it.each([
    ["task", "success"], ["task", "failure"], ["project", "success"], ["project", "failure"],
  ])("ignores a late %s lookup's %s after switching destinations", async (destination, outcome) => {
    const old = deferred<CursorPage<TaskItem>>();
    const currentProject = destination === "project" ? { ...project, id: "project-2" } : project;
    const currentTask = task("current", { projectId: currentProject.id, title: "当前目标任务" });
    let switched = false;
    const loadTasks = vi.spyOn(projectWorkspace, "loadTasks").mockImplementation(async (_projectId, query) => {
      if (switched) return pageOf([currentTask]);
      return query.page === 0 ? pageOf(firstPage, 201) : old.promise;
    });
    const view = render(<TasksTab project={project} onChanged={onChanged} focusTaskId="201" />);
    await waitFor(() => expect(loadTasks).toHaveBeenCalledWith(project.id, { page: 1, pageSize: 200, stageId: null }));

    switched = true;
    view.rerender(<TasksTab project={currentProject} onChanged={onChanged} focusTaskId="current" />);
    await screen.findByText("当前目标任务");
    await act(async () => {
      if (outcome === "success") old.resolve(pageOf([target], 201, 200));
      else old.reject(new Error("旧定位请求失败"));
    });
    expect(screen.getByText("当前目标任务").closest("tr")).toHaveClass("search-context-focus");
    expect(screen.queryByText("任务 201")).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.queryByText("2 / 2 · 共 201 条")).not.toBeInTheDocument();
  });

  it("does not scan or scroll when no task is requested", async () => {
    const loadTasks = vi.spyOn(projectWorkspace, "loadTasks").mockResolvedValue(pageOf(firstPage, 201));
    render(<TasksTab project={project} onChanged={onChanged} />);
    await screen.findByText("任务 1");
    expect(loadTasks).toHaveBeenCalledTimes(1);
    expect(HTMLElement.prototype.scrollIntoView).not.toHaveBeenCalled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("lets the user retry a missing deep link without losing the current page", async () => {
    let restored = false;
    vi.spyOn(projectWorkspace, "loadTasks").mockImplementation(async (_projectId, query) => (
      query.page === 0 ? pageOf(firstPage, 201) : pageOf(restored ? [target] : [], 201, 200)
    ));
    render(<TasksTab project={project} onChanged={onChanged} focusTaskId="201" />);
    expect(await screen.findByRole("alert")).toHaveTextContent("未找到要定位的任务");
    expect(screen.getByText("任务 1")).toBeInTheDocument();
    expect(screen.getByText("1 / 2 · 共 201 条")).toBeInTheDocument();
    expect(HTMLElement.prototype.scrollIntoView).not.toHaveBeenCalled();

    restored = true;
    fireEvent.click(screen.getByText("重试"));
    expect(await screen.findByText("任务 201")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("hides the previous project's focused task while the next project loads", async () => {
    const next = deferred<CursorPage<TaskItem>>();
    vi.spyOn(projectWorkspace, "loadTasks").mockImplementation(async (projectId) => (
      projectId === project.id ? pageOf([task("1")]) : next.promise
    ));
    const view = render(<TasksTab project={project} onChanged={onChanged} focusTaskId="1" />);
    await screen.findByText("任务 1");

    view.rerender(<TasksTab project={{ ...project, id: "project-2" }} onChanged={onChanged} focusTaskId="201" />);
    expect(screen.queryByText("任务 1")).not.toBeInTheDocument();
    await act(async () => { next.resolve(pageOf([task("201", { projectId: "project-2" })])); });
    expect(await screen.findByText("任务 201")).toBeInTheDocument();
    expect(focusedRow()).toHaveClass("search-context-focus");
  });
});

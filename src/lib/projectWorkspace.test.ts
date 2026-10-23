import { describe, expect, it } from "vitest";
import type { CommandAdapter, CommandArguments } from "./backend";
import { createProjectWorkspace, isTaskStatus, lifecycleActionFor } from "./projectWorkspace";

interface RecordedCall {
  name: string;
  args?: CommandArguments;
}

function recordingAdapter(results: unknown[] = []) {
  const calls: RecordedCall[] = [];
  const adapter: CommandAdapter = {
    async invoke<T>(name: string, args?: CommandArguments): Promise<T> {
      calls.push({ name, args });
      return results.shift() as T;
    },
  };
  return { adapter, calls };
}

describe("project workspace", () => {
  it("describes every project lifecycle transition in one place", () => {
    expect(lifecycleActionFor("active")?.target).toBe("paused");
    expect(lifecycleActionFor("paused")?.target).toBe("active");
    expect(lifecycleActionFor("completed")?.title).toBe("重新打开项目");
    expect(lifecycleActionFor("cancelled")?.confirmLabel).toBe("恢复项目");
    expect(isTaskStatus("completed")).toBe(true);
    expect(isTaskStatus("unknown")).toBe(false);
  });

  it("normalizes project edits and completion dates before invoking Rust", async () => {
    const { adapter, calls } = recordingAdapter([undefined, "achievement-1"]);
    const workspace = createProjectWorkspace(adapter);

    await workspace.updateProject("project-1", {
      name: "  Research  ",
      description: "description",
      priority: 5,
      plannedEndDate: "   ",
    });
    const achievementId = await workspace.completeProject("project-1", {
      createAchievement: true,
      title: "  Result  ",
      summary: "summary",
      details: "details",
      completedAt: "2026-09-27",
    });

    expect(calls).toEqual([
      {
        name: "project_update",
        args: {
          input: {
            id: "project-1",
            name: "Research",
            description: "description",
            priority: 5,
            plannedEndDate: null,
          },
        },
      },
      {
        name: "project_complete",
        args: {
          input: {
            id: "project-1",
            createAchievement: true,
            achievementTitle: "Result",
            summary: "summary",
            details: "details",
            completedAt: "2026-09-27",
          },
        },
      },
    ]);
    expect(achievementId).toBe("achievement-1");
  });

  it("owns task pagination and filter serialization", async () => {
    const { adapter, calls } = recordingAdapter([{ items: [], total: 0, offset: 400, limit: 200 }]);
    const workspace = createProjectWorkspace(adapter);

    await workspace.loadTasks("project-1", {
      page: 2,
      pageSize: 200,
      stageId: "stage-1",
    });

    expect(calls).toEqual([{
      name: "tasks_list",
      args: {
        args: {
          projectId: "project-1",
          offset: 400,
          limit: 200,
          status: null,
          stageId: "stage-1",
          query: null,
        },
      },
    }]);
  });

  it("selects create or update while keeping one task-saving interface", async () => {
    const { adapter, calls } = recordingAdapter(["task-1", undefined]);
    const workspace = createProjectWorkspace(adapter);
    const draft = {
      title: "  Read paper  ",
      stageId: "stage-1",
      importance: "high" as const,
      description: "notes",
      weight: 2,
    };

    expect(await workspace.saveTask("project-1", null, draft)).toBe("task-1");
    expect(await workspace.saveTask("project-1", "task-1", draft)).toBeNull();

    expect(calls[0]).toEqual({
      name: "task_create",
      args: {
        input: {
          projectId: "project-1",
          title: "Read paper",
          stageId: "stage-1",
          importance: "high",
          description: "notes",
          weight: 2,
        },
      },
    });
    expect(calls[1]).toEqual({
      name: "task_update",
      args: {
        input: {
          id: "task-1",
          title: "Read paper",
          stageId: "stage-1",
          importance: "high",
          description: "notes",
          weight: 2,
        },
      },
    });
  });
});

import { describe, expect, it } from "vitest";
import type { CommandAdapter, CommandArguments } from "./backend";
import { createProjectExperiments } from "./projectExperiments";

function recordingAdapter(results: unknown[]) {
  const calls: Array<{ name: string; args?: CommandArguments }> = [];
  const adapter: CommandAdapter = {
    async invoke<T>(name: string, args?: CommandArguments): Promise<T> {
      calls.push({ name, args });
      return results.shift() as T;
    },
  };
  return { adapter, calls };
}

describe("project experiments", () => {
  it("imports files and attaches their generated ids as one workflow", async () => {
    const files = [{ id: "file-1" }, { id: "file-2" }];
    const { adapter, calls } = recordingAdapter([files, undefined]);
    const experiments = createProjectExperiments(adapter);

    expect(await experiments.importAttachments(
      "project-1",
      "experiment-1",
      ["a.pdf", "b.csv"],
      "keep_both",
    )).toBe(files);

    expect(calls).toEqual([
      {
        name: "managed_files_import",
        args: {
          input: {
            projectId: "project-1",
            category: "experiment_data",
            folderId: null,
            paths: ["a.pdf", "b.csv"],
            conflictMode: "keep_both",
          },
        },
      },
      {
        name: "experiment_files_attach",
        args: { input: { experimentId: "experiment-1", fileIds: ["file-1", "file-2"] } },
      },
    ]);
  });

  it("normalizes an experiment draft before creation", async () => {
    const { adapter, calls } = recordingAdapter(["experiment-1"]);
    const experiments = createProjectExperiments(adapter);

    const id = await experiments.createExperiment(
      "project-1",
      { title: "  Trial  ", contentText: "steps" },
    );

    expect(id).toBe("experiment-1");
    expect(calls[0]).toEqual({
      name: "experiment_create",
      args: { input: { projectId: "project-1", title: "Trial", contentText: "steps" } },
    });
    expect(calls).toHaveLength(1);
  });

  it("resolves and opens a managed attachment path internally", async () => {
    const { adapter, calls } = recordingAdapter(["D:/data/result.csv", undefined]);
    const experiments = createProjectExperiments(adapter);

    await experiments.openAttachment("file-1");

    expect(calls).toEqual([
      { name: "managed_file_prepare_open", args: { id: "file-1" } },
      { name: "open_external_path", args: { path: "D:/data/result.csv" } },
    ]);
  });
});

import { describe, expect, it } from "vitest";
import type { CommandAdapter, CommandArguments } from "./backend";
import { createProjectFiles } from "./projectFiles";

function recordingAdapter(results: unknown[]) {
  const calls: Array<{ name: string; args?: CommandArguments }> = [];
  const adapter: CommandAdapter = {
    async invoke<T>(name: string, args?: CommandArguments): Promise<T> {
      calls.push({ name, args });
      const result = results.shift();
      if (result instanceof Error) throw result;
      return result as T;
    },
  };
  return { adapter, calls };
}

const emptyPage = {
  items: [],
  total: 0,
  offset: 0,
  limit: 50,
  hasMore: false,
};

describe("project files", () => {
  it("loads the literature directory as one consistent snapshot", async () => {
    const linked = [{ id: "literature-1" }];
    const literatureFolders = [{ id: "folder-1" }];
    const { adapter, calls } = recordingAdapter([emptyPage, linked, { folders: literatureFolders }]);
    const files = createProjectFiles(adapter);

    const snapshot = await files.loadDirectory("project-1", "literature", "ignored", 50);

    expect(snapshot).toEqual({
      page: emptyPage,
      folders: [],
      literatureFolders,
      linkedLiterature: linked,
    });
    expect(calls).toEqual([
      {
        name: "managed_files_folder_page",
        args: { projectId: "project-1", category: "literature", folderId: null, offset: 0, limit: 50 },
      },
      { name: "project_literature_list", args: { projectId: "project-1" } },
      { name: "literature_folders_list", args: undefined },
    ]);
  });

  it("loads managed files and their folder tree together", async () => {
    const folders = [{ id: "folder-1" }];
    const { adapter, calls } = recordingAdapter([emptyPage, folders]);
    const files = createProjectFiles(adapter);

    const snapshot = await files.loadDirectory("project-1", "data", "folder-1", 50);

    expect(snapshot.folders).toBe(folders);
    expect(snapshot.literatureFolders).toEqual([]);
    expect(calls[0].args).toEqual({
      projectId: "project-1",
      category: "data",
      folderId: "folder-1",
      offset: 0,
      limit: 50,
    });
    expect(calls[1]).toEqual({
      name: "project_file_folders_list",
      args: { projectId: "project-1", category: "data" },
    });
  });

  it("restores a version and returns the refreshed version history", async () => {
    const versions = [{ id: "version-2" }];
    const { adapter, calls } = recordingAdapter([undefined, versions]);
    const files = createProjectFiles(adapter);

    expect(await files.restoreVersion("file-1", "version-1")).toBe(versions);
    expect(calls).toEqual([
      { name: "file_version_restore", args: { versionId: "version-1" } },
      { name: "file_versions_list", args: { fileId: "file-1" } },
    ]);
  });

  it("falls back to legacy folder deletion only when the trash command is unavailable", async () => {
    const { adapter, calls } = recordingAdapter([
      new Error("command project_file_folder_trash not found"),
      undefined,
    ]);
    const files = createProjectFiles(adapter);

    await files.trashFolder("folder-1");

    expect(calls).toEqual([
      { name: "project_file_folder_trash", args: { id: "folder-1" } },
      { name: "project_file_folder_delete", args: { id: "folder-1" } },
    ]);
  });

  it("resolves paths internally when opening or revealing files", async () => {
    const { adapter, calls } = recordingAdapter([
      "D:/data/open.pdf",
      undefined,
      "D:/data/reveal.pdf",
      undefined,
    ]);
    const files = createProjectFiles(adapter);

    await files.openFile("file-open");
    await files.revealFile("file-reveal");

    expect(calls).toEqual([
      { name: "managed_file_prepare_open", args: { id: "file-open" } },
      { name: "open_external_path", args: { path: "D:/data/open.pdf" } },
      { name: "managed_file_absolute_path", args: { id: "file-reveal" } },
      { name: "reveal_external_path", args: { path: "D:/data/reveal.pdf" } },
    ]);
  });
});

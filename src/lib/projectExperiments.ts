import { tauriCommandAdapter, type CommandAdapter } from "./backend";
import type { ExperimentItem, ManagedFile } from "../types";

export type FileConflictMode = "replace" | "keep_both";

export interface ExperimentDraft {
  title: string;
  contentText: string;
}

export interface ProjectExperiments {
  loadExperiments(projectId: string): Promise<ExperimentItem[]>;
  loadAttachments(experimentId: string): Promise<ManagedFile[]>;
  findAttachmentConflicts(projectId: string, paths: string[]): Promise<string[]>;
  createExperiment(projectId: string, draft: ExperimentDraft): Promise<string>;
  updateExperiment(id: string, draft: ExperimentDraft): Promise<void>;
  importAttachments(
    projectId: string,
    experimentId: string,
    paths: string[],
    conflictMode: FileConflictMode,
  ): Promise<ManagedFile[]>;
  openAttachment(fileId: string): Promise<void>;
  unlinkAttachment(experimentId: string, fileId: string): Promise<void>;
}

export function createProjectExperiments(commands: CommandAdapter): ProjectExperiments {
  const importAttachments: ProjectExperiments["importAttachments"] = async (
    projectId,
    experimentId,
    paths,
    conflictMode,
  ) => {
    if (!paths.length) return [];
    const imported = await commands.invoke<ManagedFile[]>("managed_files_import", {
      input: {
        projectId,
        category: "experiment_data",
        folderId: null,
        paths,
        conflictMode,
      },
    });
    if (imported.length) {
      await commands.invoke<void>("experiment_files_attach", {
        input: { experimentId, fileIds: imported.map((file) => file.id) },
      });
    }
    return imported;
  };

  return {
    loadExperiments: (projectId) => commands.invoke<ExperimentItem[]>("experiments_list", { projectId }),

    loadAttachments: (experimentId) => commands.invoke<ManagedFile[]>("experiment_files_list", {
      experimentId,
    }),

    findAttachmentConflicts: (projectId, paths) => commands.invoke<string[]>(
      "managed_files_find_conflicts",
      { projectId, category: "experiment_data", folderId: null, paths },
    ),

    createExperiment: (projectId, draft) => commands.invoke<string>("experiment_create", {
        input: {
          projectId,
          title: draft.title.trim(),
          contentText: draft.contentText,
        },
      }),

    updateExperiment: (id, draft) => commands.invoke<void>("experiment_update", {
      input: { id, title: draft.title.trim(), contentText: draft.contentText },
    }),

    importAttachments,

    openAttachment: async (fileId) => {
      const path = await commands.invoke<string>("managed_file_prepare_open", { id: fileId });
      await commands.invoke<void>("open_external_path", { path });
    },

    unlinkAttachment: (experimentId, fileId) => commands.invoke<void>("experiment_file_unlink", {
      experimentId,
      fileId,
    }),
  };
}

export const projectExperiments = createProjectExperiments(tauriCommandAdapter);

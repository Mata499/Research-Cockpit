import { tauriCommandAdapter, type CommandAdapter } from "./backend";
import type { NewFileKind } from "./newFileTemplates";
import type {
  FileVersion,
  LiteratureFolder,
  ManagedFile,
  ManagedFilePage,
  ProjectFileCategory,
  ProjectFileFolder,
  ProjectLiteratureFile,
} from "../types";

export type FileConflictMode = "replace" | "keep_both";

export interface DirectorySnapshot {
  page: ManagedFilePage;
  folders: ProjectFileFolder[];
  literatureFolders: LiteratureFolder[];
  linkedLiterature: ProjectLiteratureFile[];
}

export interface ImportFilesInput {
  projectId: string;
  category: string;
  folderId: string | null;
  paths: string[];
  conflictMode: FileConflictMode;
  taskId: string;
}

export interface MoveFileInput {
  id: string;
  targetCategory: string;
  targetFolderId: string | null;
  keepBoth: boolean;
}

export interface ProjectFiles {
  loadCategories(projectId: string): Promise<ProjectFileCategory[]>;
  saveCategory(projectId: string, categoryKey: string | null, name: string): Promise<ProjectFileCategory>;
  deleteCategory(projectId: string, categoryKey: string): Promise<number>;
  loadDirectory(
    projectId: string,
    category: string,
    folderId: string | null,
    limit: number,
  ): Promise<DirectorySnapshot>;
  loadPage(
    projectId: string,
    category: string,
    folderId: string | null,
    offset: number,
    limit: number,
  ): Promise<ManagedFilePage>;
  syncProject(projectId: string): Promise<number>;
  findImportConflicts(
    projectId: string,
    category: string,
    folderId: string | null,
    paths: string[],
  ): Promise<string[]>;
  importFiles(input: ImportFilesInput): Promise<ManagedFile[]>;
  cancelTask(taskId: string): Promise<boolean>;
  openFile(fileId: string): Promise<void>;
  revealLiterature(literatureId: string): Promise<void>;
  unlinkLiterature(projectId: string, literatureId: string): Promise<void>;
  loadVersions(fileId: string): Promise<FileVersion[]>;
  restoreVersion(fileId: string, versionId: string): Promise<FileVersion[]>;
  renameFile(fileId: string, newBaseName: string): Promise<ManagedFile>;
  saveFolder(
    projectId: string,
    category: string,
    folderId: string | null,
    parentId: string | null,
    name: string,
  ): Promise<ProjectFileFolder>;
  createBlankFile(
    projectId: string,
    category: string,
    folderId: string | null,
    fileKind: NewFileKind,
  ): Promise<ManagedFile>;
  revealFolder(folderId: string, literature: boolean): Promise<void>;
  trashFolder(folderId: string): Promise<void>;
  loadFolders(projectId: string, category: string): Promise<ProjectFileFolder[]>;
  moveFile(input: MoveFileInput): Promise<ManagedFile>;
  duplicateFile(fileId: string): Promise<ManagedFile>;
  deleteFile(fileId: string): Promise<void>;
  getFilePath(fileId: string): Promise<string>;
  revealFile(fileId: string): Promise<void>;
  openProjectFolder(projectId: string): Promise<void>;
}

const normalizePageSize = (value: number) => Math.max(1, Math.trunc(value));

export function createProjectFiles(commands: CommandAdapter): ProjectFiles {
  const loadPage: ProjectFiles["loadPage"] = (
    projectId,
    category,
    folderId,
    offset,
    limit,
  ) => commands.invoke<ManagedFilePage>("managed_files_folder_page", {
    projectId,
    category,
    folderId: category === "literature" ? null : folderId,
    offset: Math.max(0, Math.trunc(offset)),
    limit: normalizePageSize(limit),
  });

  const getFilePath = (fileId: string) => commands.invoke<string>("managed_file_absolute_path", {
    id: fileId,
  });

  return {
    loadCategories: (projectId) => commands.invoke<ProjectFileCategory[]>(
      "project_file_categories_list",
      { projectId },
    ),

    saveCategory: (projectId, categoryKey, name) => categoryKey
      ? commands.invoke<ProjectFileCategory>("project_file_category_rename", {
          input: { projectId, categoryKey, name: name.trim() },
        })
      : commands.invoke<ProjectFileCategory>("project_file_category_create", {
          input: { projectId, name: name.trim() },
        }),

    deleteCategory: (projectId, categoryKey) => commands.invoke<number>(
      "project_file_category_delete",
      { projectId, categoryKey },
    ),

    loadDirectory: async (projectId, category, folderId, limit) => {
      const pagePromise = loadPage(projectId, category, folderId, 0, limit);
      if (category === "literature") {
        const [page, linkedLiterature, overview] = await Promise.all([
          pagePromise,
          commands.invoke<ProjectLiteratureFile[]>("project_literature_list", { projectId }),
          commands.invoke<{ folders: LiteratureFolder[] }>("literature_folders_list"),
        ]);
        return { page, folders: [], literatureFolders: overview.folders, linkedLiterature };
      }
      const [page, folders] = await Promise.all([
        pagePromise,
        commands.invoke<ProjectFileFolder[]>("project_file_folders_list", { projectId, category }),
      ]);
      return { page, folders, literatureFolders: [], linkedLiterature: [] };
    },

    loadPage,

    syncProject: (projectId) => commands.invoke<number>("managed_files_sync", {
      projectId,
      forceHash: false,
    }),

    findImportConflicts: (projectId, category, folderId, paths) => commands.invoke<string[]>(
      "managed_files_find_conflicts",
      { projectId, category, folderId, paths },
    ),

    importFiles: (input) => commands.invoke<ManagedFile[]>("managed_files_import", { input }),

    cancelTask: (taskId) => commands.invoke<boolean>("long_task_cancel", { taskId }),

    openFile: async (fileId) => {
      const path = await commands.invoke<string>("managed_file_prepare_open", { id: fileId });
      await commands.invoke<void>("open_external_path", { path });
    },

    revealLiterature: (literatureId) => commands.invoke<void>("literature_reveal", {
      id: literatureId,
    }),

    unlinkLiterature: (projectId, literatureId) => commands.invoke<void>(
      "literature_project_unlink",
      { literatureId, projectId },
    ),

    loadVersions: (fileId) => commands.invoke<FileVersion[]>("file_versions_list", { fileId }),

    restoreVersion: async (fileId, versionId) => {
      await commands.invoke<void>("file_version_restore", { versionId });
      return commands.invoke<FileVersion[]>("file_versions_list", { fileId });
    },

    renameFile: (fileId, newBaseName) => commands.invoke<ManagedFile>("managed_file_rename", {
      input: { id: fileId, newBaseName: newBaseName.trim() },
    }),

    saveFolder: (projectId, category, folderId, parentId, name) => folderId
      ? commands.invoke<ProjectFileFolder>("project_file_folder_rename", {
          id: folderId,
          name: name.trim(),
        })
      : commands.invoke<ProjectFileFolder>("project_file_folder_create", {
          projectId,
          category,
          parentId,
          name: name.trim(),
        }),

    createBlankFile: (projectId, category, folderId, fileKind) => commands.invoke<ManagedFile>(
      "managed_file_blank_create",
      { projectId, category, folderId, fileKind },
    ),

    revealFolder: (folderId, literature) => commands.invoke<void>(
      literature ? "literature_folder_reveal" : "project_file_folder_reveal",
      { id: folderId },
    ),

    trashFolder: async (folderId) => {
      try {
        await commands.invoke<void>("project_file_folder_trash", { id: folderId });
      } catch (cause) {
        const message = cause instanceof Error ? cause.message : String(cause);
        const unsupported = /command.*project_file_folder_trash.*(?:not found|unknown)|(?:not found|unknown).*project_file_folder_trash/i.test(message);
        if (!unsupported) throw cause;
        await commands.invoke<void>("project_file_folder_delete", { id: folderId });
      }
    },

    loadFolders: (projectId, category) => commands.invoke<ProjectFileFolder[]>(
      "project_file_folders_list",
      { projectId, category },
    ),

    moveFile: (input) => commands.invoke<ManagedFile>("managed_file_move", { input }),

    duplicateFile: (fileId) => commands.invoke<ManagedFile>("managed_file_duplicate", { id: fileId }),

    deleteFile: (fileId) => commands.invoke<void>("managed_file_delete", { id: fileId }),

    getFilePath,

    revealFile: async (fileId) => {
      const path = await getFilePath(fileId);
      await commands.invoke<void>("reveal_external_path", { path });
    },

    openProjectFolder: async (projectId) => {
      const path = await commands.invoke<string>("project_storage_root", { projectId });
      await commands.invoke<void>("open_external_path", { path });
    },
  };
}

export const projectFiles = createProjectFiles(tauriCommandAdapter);

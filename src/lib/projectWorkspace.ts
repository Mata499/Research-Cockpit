import { tauriCommandAdapter, type CommandAdapter } from "./backend";
import type {
  CursorPage,
  ExperimentItem,
  Importance,
  ManagedFile,
  ProjectDetail,
  ProjectStagesSaveInput,
  ProjectStatus,
  TaskItem,
  TaskStatus,
} from "../types";

export interface ProjectOverview {
  tasks: TaskItem[];
  experiments: ExperimentItem[];
  files: ManagedFile[];
}

export interface ProjectEdit {
  name: string;
  description: string;
  priority: number;
  plannedEndDate: string;
}

export interface ProjectCompletion {
  createAchievement: boolean;
  title: string;
  summary: string;
  details: string;
  completedAt: string;
}

export interface TaskPageQuery {
  page: number;
  pageSize: number;
  stageId: string | null;
}

export interface TaskDraft {
  title: string;
  stageId: string;
  importance: Importance;
  description: string;
  weight: number;
}

export interface LifecycleAction {
  target: Exclude<ProjectStatus, "completed">;
  title: string;
  description: string;
  confirmLabel: string;
}

export interface ProjectWorkspace {
  loadProject(id: string): Promise<ProjectDetail>;
  updateProject(id: string, edit: ProjectEdit): Promise<void>;
  changeProjectStatus(id: string, status: Exclude<ProjectStatus, "completed">): Promise<void>;
  completeProject(id: string, completion: ProjectCompletion): Promise<string | null>;
  deleteProject(id: string): Promise<void>;
  loadOverview(projectId: string): Promise<ProjectOverview>;
  saveStages(input: ProjectStagesSaveInput): Promise<void>;
  loadTasks(projectId: string, query: TaskPageQuery): Promise<CursorPage<TaskItem>>;
  saveTask(projectId: string, taskId: string | null, draft: TaskDraft): Promise<string | null>;
  deleteTask(id: string): Promise<void>;
  setTaskStatus(id: string, status: TaskStatus): Promise<void>;
}

const optionalDate = (value: string) => value.trim() || null;

const TASK_STATUSES: readonly TaskStatus[] = [
  "not_started",
  "in_progress",
  "waiting",
  "blocked",
  "completed",
  "cancelled",
];

export function isTaskStatus(value: string): value is TaskStatus {
  return TASK_STATUSES.includes(value as TaskStatus);
}

export function lifecycleActionFor(status: ProjectStatus): LifecycleAction | null {
  if (status === "active") {
    return {
      target: "paused",
      title: "暂停项目",
      description: "暂停后项目资料会完整保留，之后可以随时恢复推进。",
      confirmLabel: "确认暂停",
    };
  }
  if (status === "paused") {
    return {
      target: "active",
      title: "恢复项目",
      description: "恢复后项目重新进入进行中状态，并按现有任务重新计算进度。",
      confirmLabel: "恢复推进",
    };
  }
  if (status === "completed") {
    return {
      target: "active",
      title: "重新打开项目",
      description: "重新打开不会删除已收录成果，项目进度会按当前任务重新计算。",
      confirmLabel: "重新打开",
    };
  }
  return {
    target: "active",
    title: "恢复已取消项目",
    description: "恢复后项目重新进入进行中状态，原有任务、实验和文件保持不变。",
    confirmLabel: "恢复项目",
  };
}

export function createProjectWorkspace(commands: CommandAdapter): ProjectWorkspace {
  return {
    loadProject: (id) => commands.invoke<ProjectDetail>("project_get", { id }),

    updateProject: (id, edit) => commands.invoke<void>("project_update", {
      input: {
        id,
        name: edit.name.trim(),
        description: edit.description,
        priority: edit.priority,
        plannedEndDate: optionalDate(edit.plannedEndDate),
      },
    }),

    changeProjectStatus: (id, status) => commands.invoke<void>("project_set_status", {
      input: { id, status },
    }),

    completeProject: (id, completion) => commands.invoke<string | null>("project_complete", {
      input: {
        id,
        createAchievement: completion.createAchievement,
        achievementTitle: completion.title.trim(),
        summary: completion.summary,
        details: completion.details,
        completedAt: optionalDate(completion.completedAt),
      },
    }),

    deleteProject: (id) => commands.invoke<void>("project_delete", { id }),

    loadOverview: (projectId) => commands.invoke<ProjectOverview>("project_overview", { projectId }),

    saveStages: (input) => commands.invoke<void>("project_stages_save", { input }),

    loadTasks: (projectId, query) => commands.invoke<CursorPage<TaskItem>>("tasks_list", {
      args: {
        projectId,
        offset: Math.max(0, Math.trunc(query.page)) * Math.max(1, Math.trunc(query.pageSize)),
        limit: Math.max(1, Math.trunc(query.pageSize)),
        status: null,
        stageId: query.stageId,
        query: null,
      },
    }),

    saveTask: async (projectId, taskId, draft) => {
      const input = {
        title: draft.title.trim(),
        stageId: draft.stageId,
        importance: draft.importance,
        description: draft.description,
        weight: draft.weight,
      };
      if (taskId) {
        await commands.invoke<void>("task_update", { input: { id: taskId, ...input } });
        return null;
      }
      return commands.invoke<string>("task_create", { input: { projectId, ...input } });
    },

    deleteTask: (id) => commands.invoke<void>("task_delete", { id }),

    setTaskStatus: (id, status) => commands.invoke<void>("task_set_status", { id, status }),
  };
}

export const projectWorkspace = createProjectWorkspace(tauriCommandAdapter);

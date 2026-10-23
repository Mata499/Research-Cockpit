import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Award,
  CheckCircle2,
  ChevronRight,
  Copy,
  BookOpen,
  FilePlus2,
  FileText,
  Folder,
  FolderOpen,
  FolderPlus,
  Info,
  ListChecks,
  MoreHorizontal,
  MoveRight,
  Paperclip,
  PauseCircle,
  Pencil,
  PlayCircle,
  Plus,
  RefreshCw,
  RotateCcw,
  Trash2,
  Unlink,
  Upload,
  UploadCloud,
  X,
  XCircle,
} from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { EmptyState } from "../components/EmptyState";
import { FileActionMenu, type FileActionMenuItem } from "../components/FileActionMenu";
import { ErrorNotice } from "../components/ErrorNotice";
import { InlineAutosaveField } from "../components/InlineAutosaveField";
import { TextEditor, plainTextExcerpt } from "../components/TextEditor";
import { Modal } from "../components/Modal";
import { PageHeader } from "../components/PageHeader";
import { ProgressBar } from "../components/ProgressBar";
import { Skeleton } from "../components/Skeleton";
import { StatusBadge } from "../components/StatusBadge";
import { TransientNotice } from "../components/TransientNotice";
import { useFileKeyboardShortcuts } from "../hooks/useFileKeyboardShortcuts";
import { OverviewTab } from "./project-detail/OverviewTab";
import { TasksTab } from "./project-detail/TasksTab";
import {
  lifecycleActionFor,
  projectWorkspace,
  type LifecycleAction,
} from "../lib/projectWorkspace";
import { projectExperiments } from "../lib/projectExperiments";
import { projectFiles } from "../lib/projectFiles";
import { ProjectZoteroPanel } from "./ZoteroProjectLinks";
import {
  archiveExtractNotice,
  extractArchiveToCurrentFolder,
  extractArchiveToSelectedFolder,
  isSupportedArchive,
} from "../lib/archiveExtraction";
import { confirmDelete, requestConfirm } from "../lib/confirm";
import { NEW_FILE_TEMPLATES, type NewFileKind } from "../lib/newFileTemplates";
import { selectDroppedFilePaths, subscribeFileDrop } from "../lib/pdfDrop";
import { beijingToday, formatBeijingDateTime } from "../lib/timezone";
import type {
  ExperimentItem,
  FileVersion,
  ManagedFile,
  ManagedFileListItem,
  LiteratureFolder,
  LongTaskProgress,
  ProjectFileCategory,
  ProjectFileFolder,
  ProjectLiteratureFile,
  ProjectDetail,
} from "../types";

const tabs = ["overview", "tasks", "experiments", "files"] as const;
type Tab = (typeof tabs)[number];
const labels: Record<Tab, string> = {
  overview: "概览",
  tasks: "任务",
  experiments: "实验",
  files: "文件",
};


export function ProjectDetailPage() {
  const { id = "" } = useParams();
  const navigate = useNavigate();
  const location = useLocation();
  const [searchParams] = useSearchParams();
  const requestedTab = searchParams.get("tab");
  const requestedTaskId = searchParams.get("task") ?? undefined;
  const requestedExperimentId = searchParams.get("experiment") ?? undefined;
  const requestedFileId = searchParams.get("file") ?? undefined;
  const requestedFileCategory = searchParams.get("category") ?? undefined;
  const requestedFolderId = searchParams.get("folder") || null;
  const [project, setProject] = useState<ProjectDetail | null>(null);
  const [loading, setLoading] = useState(true);
  const projectLoadRef = useRef(0);
  const [error, setError] = useState("");
  const [tab, setTab] = useState<Tab>(() => {
    if (requestedTab && tabs.includes(requestedTab as Tab)) return requestedTab as Tab;
    const state = location.state as { projectTab?: Tab } | null;
    return state?.projectTab && tabs.includes(state.projectTab) ? state.projectTab : "overview";
  });
  const [experimentDirty, setExperimentDirty] = useState(false);
  const [projectEditOpen, setProjectEditOpen] = useState(false);
  const [projectSaving, setProjectSaving] = useState(false);
  const [projectDeleteOpen, setProjectDeleteOpen] = useState(false);
  const [projectDeleting, setProjectDeleting] = useState(false);
  const [projectDeleteError, setProjectDeleteError] = useState("");
  const [projectMenuAnchor, setProjectMenuAnchor] = useState<HTMLElement | null>(null);
  const [projectForm, setProjectForm] = useState({
    name: "",
    description: "",
    priority: 3,
    plannedEndDate: "",
  });
  const [lifecycleAction, setLifecycleAction] = useState<LifecycleAction | null>(null);
  const [statusSaving, setStatusSaving] = useState(false);
  const [statusError, setStatusError] = useState("");
  const [completeOpen, setCompleteOpen] = useState(false);
  const [completeSaving, setCompleteSaving] = useState(false);
  const [completeError, setCompleteError] = useState("");
  const [completeForm, setCompleteForm] = useState({
    createAchievement: true,
    title: "",
    summary: "",
    details: "",
    completedAt: beijingToday(),
  });

  const projectEditDirty = Boolean(
    project
    && projectEditOpen
    && (
      projectForm.name !== project.name
      || projectForm.description !== project.description
      || projectForm.priority !== project.priority
      || projectForm.plannedEndDate !== (project.plannedEndDate?.slice(0, 10) ?? "")
    ),
  );

  const load = async () => {
    const requestId = ++projectLoadRef.current;
    setLoading(true);
    setError("");
    try {
      const detail = await projectWorkspace.loadProject(id);
      // Route id can change without unmounting; drop stale responses.
      if (requestId !== projectLoadRef.current) return;
      setProject(detail);
    } catch (cause) {
      if (requestId !== projectLoadRef.current) return;
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (requestId === projectLoadRef.current) setLoading(false);
    }
  };

  useEffect(() => {
    void load();
  }, [id]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (requestedTab && tabs.includes(requestedTab as Tab)) {
      setTab(requestedTab as Tab);
    }
  }, [requestedTab]);

  const confirmDiscardExperiment = () => (
    !experimentDirty || window.confirm("当前实验记录尚未保存，确定放弃修改并离开吗？")
  );

  const beginProjectEdit = () => {
    if (!project) return;
    if (experimentDirty) {
      window.alert("请先保存或取消当前实验记录的修改，再编辑项目。");
      return;
    }
    setProjectForm({
      name: project.name,
      description: project.description,
      priority: project.priority,
      plannedEndDate: project.plannedEndDate?.slice(0, 10) ?? "",
    });
    setProjectEditOpen(true);
  };

  const closeProjectEdit = () => {
    if (projectSaving) return;
    if (projectEditDirty && !window.confirm("项目信息尚未保存，确定放弃修改吗？")) return;
    setProjectEditOpen(false);
  };

  const saveProject = async () => {
    if (!project || !projectForm.name.trim()) return;
    setProjectSaving(true);
    setError("");
    try {
      await projectWorkspace.updateProject(project.id, projectForm);
      setProjectEditOpen(false);
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setProjectSaving(false);
    }
  };

  const openLifecycleAction = (action: LifecycleAction) => {
    if (!confirmDiscardExperiment()) return;
    setStatusError("");
    setLifecycleAction(action);
  };

  const applyLifecycleStatus = async () => {
    if (!project || !lifecycleAction || statusSaving) return;
    setStatusSaving(true);
    setStatusError("");
    try {
      await projectWorkspace.changeProjectStatus(project.id, lifecycleAction.target);
      setLifecycleAction(null);
      await load();
    } catch (cause) {
      setStatusError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setStatusSaving(false);
    }
  };

  const openCompleteProject = () => {
    if (!project || !confirmDiscardExperiment()) return;
    setCompleteError("");
    setCompleteForm({
      createAchievement: true,
      title: project.name,
      summary: plainTextExcerpt(project.description, 180),
      details: "",
      completedAt: beijingToday(),
    });
    setCompleteOpen(true);
  };

  const completeProject = async () => {
    if (!project || completeSaving) return;
    if (completeForm.createAchievement && !completeForm.title.trim()) {
      setCompleteError("成果标题不能为空。");
      return;
    }
    setCompleteSaving(true);
    setCompleteError("");
    try {
      await projectWorkspace.completeProject(project.id, completeForm);
      setCompleteOpen(false);
      await load();
    } catch (cause) {
      setCompleteError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setCompleteSaving(false);
    }
  };

  const requestProjectDelete = () => {
    if (!project || !confirmDiscardExperiment()) return;
    setProjectDeleteError("");
    setProjectDeleteOpen(true);
  };

  const removeProject = async () => {
    if (!project || projectDeleting) return;
    setProjectDeleting(true);
    setProjectDeleteError("");
    try {
      await projectWorkspace.deleteProject(project.id);
      setProjectDeleteOpen(false);
      navigate("/projects");
    } catch (cause) {
      setProjectDeleteError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setProjectDeleting(false);
    }
  };

  const changeTab = (next: Tab) => {
    if (next === tab || !confirmDiscardExperiment()) return;
    setTab(next);
  };

  if (loading) return <div className="page workspace-page"><div className="workspace-scroll"><Skeleton lines={14} /></div></div>;
  if (error || !project) {
    return <div className="page workspace-page"><ErrorNotice message={error || "项目不存在"} onRetry={() => void load()} /></div>;
  }

  const projectMenuItems: FileActionMenuItem[] = [
    { id: "edit", label: "编辑项目", icon: <Pencil size={15} />, onSelect: beginProjectEdit },
  ];
  if (project.status === "active") {
    projectMenuItems.push({
      id: "pause",
      label: "暂停项目",
      icon: <PauseCircle size={15} />,
      disabled: statusSaving,
      onSelect: () => openLifecycleAction(lifecycleActionFor(project.status)!),
    });
  }
  if (project.status === "active" || project.status === "paused") {
    projectMenuItems.push({
      id: "cancel",
      label: "取消项目",
      icon: <XCircle size={15} />,
      disabled: statusSaving,
      onSelect: () => openLifecycleAction({
        target: "cancelled",
        title: "取消项目",
        description: "取消不会删除项目资料。之后仍可恢复项目，或将项目移入回收站。",
        confirmLabel: "确认取消",
      }),
    });
  }
  projectMenuItems.push({
    id: "delete",
    label: "删除项目",
    icon: <Trash2 size={15} />,
    danger: true,
    dividerBefore: true,
    disabled: projectDeleting,
    onSelect: requestProjectDelete,
  });

  return (
    <div className="page project-detail-page workspace-page">
      <PageHeader
        breadcrumbs={["科研项目", project.name]}
        back
        onBack={() => {
          if (confirmDiscardExperiment()) navigate(-1);
        }}
        actions={(
          <div className="project-lifecycle-actions">
            {project.status === "paused" ? (
              <button
                className="button button--secondary"
                disabled={statusSaving}
                onClick={() => openLifecycleAction(lifecycleActionFor(project.status)!)}
              >
                <PlayCircle size={16} />恢复
              </button>
            ) : null}
            {project.status === "completed" ? (
              <button
                className="button button--secondary"
                disabled={statusSaving}
                onClick={() => openLifecycleAction(lifecycleActionFor(project.status)!)}
              >
                <RotateCcw size={16} />重新打开
              </button>
            ) : null}
            {project.status === "cancelled" ? (
              <button
                className="button button--secondary"
                disabled={statusSaving}
                onClick={() => openLifecycleAction(lifecycleActionFor(project.status)!)}
              >
                <RotateCcw size={16} />恢复项目
              </button>
            ) : null}
            {project.status === "active" || project.status === "paused" ? (
              <button className="button" disabled={completeSaving} onClick={openCompleteProject}>
                <CheckCircle2 size={16} />完成项目
              </button>
            ) : null}
            {project.status === "completed" && !project.achievementId ? (
              <button className="button" disabled={completeSaving} onClick={openCompleteProject}>
                <Award size={16} />收录成果
              </button>
            ) : null}
            {project.status === "completed" && project.achievementId ? (
              <button className="button" onClick={() => navigate(`/achievements?project=${project.id}`)}>
                <Award size={16} />查看成果
              </button>
            ) : null}
            <button
              type="button"
              className="icon-button"
              data-tooltip="更多项目操作"
              aria-label="更多项目操作"
              onClick={(event) => setProjectMenuAnchor(event.currentTarget)}
            >
              <MoreHorizontal size={17} />
            </button>
          </div>
        )}
      />
      <FileActionMenu
        anchor={projectMenuAnchor}
        open={Boolean(projectMenuAnchor)}
        onClose={() => setProjectMenuAnchor(null)}
        ariaLabel="项目操作"
        items={projectMenuItems}
      />
      <section className="project-lifecycle-strip" aria-label="项目状态摘要">
        <div>
          <StatusBadge status={project.status} />
          <span>总体进度 {Math.round(project.progress)}%</span>
        </div>
        <div>
          <span>开始：{project.startDate?.slice(0, 10) ?? "未记录"}</span>
          <span>计划结束：{project.plannedEndDate?.slice(0, 10) ?? "未设置"}</span>
          {project.achievementId ? <span>已收录成果</span> : null}
        </div>
      </section>
      <section className="project-content project-content--full">
        <nav className="project-tabs">
          {tabs.map((item) => (
            <button key={item} className={tab === item ? "active" : ""} onClick={() => changeTab(item)}>
              {labels[item]}
            </button>
          ))}
        </nav>
        <div className={`project-tab-scroll project-tab-scroll--${tab}`}>
          {tab === "overview" ? <OverviewTab project={project} onNavigate={setTab} onChanged={load} /> : null}
          {tab === "tasks" ? <TasksTab project={project} onChanged={load} focusTaskId={requestedTaskId} /> : null}
          {tab === "experiments" ? <ExperimentsTab projectId={project.id} onDirtyChange={setExperimentDirty} preferredId={requestedExperimentId} /> : null}
          {tab === "files" ? <FilesTab projectId={project.id} focusFileId={requestedFileId} initialCategory={requestedFileCategory} initialFolderId={requestedFolderId} /> : null}
        </div>
      </section>
      <Modal
        open={Boolean(lifecycleAction)}
        title={lifecycleAction?.title ?? "修改项目状态"}
        onClose={() => {
          if (!statusSaving) setLifecycleAction(null);
        }}
        footer={(
          <>
            <button
              type="button"
              className="button button--secondary"
              disabled={statusSaving}
              onClick={() => setLifecycleAction(null)}
            >
              返回
            </button>
            <button
              type="button"
              className={lifecycleAction?.target === "cancelled" ? "button button--danger" : "button"}
              disabled={statusSaving}
              onClick={() => void applyLifecycleStatus()}
            >
              {statusSaving ? "处理中…" : lifecycleAction?.confirmLabel}
            </button>
          </>
        )}
      >
        <div className="project-lifecycle-confirm">
          <p>{lifecycleAction?.description}</p>
          <p className="muted">任务、实验、竞赛项目、文献关联和项目文件不会被删除。</p>
          {statusError ? <p className="inline-error" role="alert">{statusError}</p> : null}
        </div>
      </Modal>

      <Modal
        open={completeOpen}
        title={project.status === "completed" ? "收录项目成果" : "完成科研项目"}
        onClose={() => {
          if (!completeSaving) setCompleteOpen(false);
        }}
        footer={(
          <>
            <button
              type="button"
              className="button button--secondary"
              disabled={completeSaving}
              onClick={() => setCompleteOpen(false)}
            >
              返回
            </button>
            <button
              type="button"
              className="button"
              disabled={completeSaving || (completeForm.createAchievement && !completeForm.title.trim())}
              onClick={() => void completeProject()}
            >
              <CheckCircle2 size={16} />
              {completeSaving
                ? "处理中…"
                : project.status === "completed"
                  ? "确认收录成果"
                  : "确认完成项目"}
            </button>
          </>
        )}
      >
        <div className="form-grid project-complete-form">
          {project.status !== "completed" ? (
            <div className="project-complete-intro field--full">
              <strong>完成后项目仍可查看，也可以重新打开继续研究。</strong>
              <label className="checkbox-filter">
                <input
                  type="checkbox"
                  checked={completeForm.createAchievement}
                  onChange={(event) => setCompleteForm({
                    ...completeForm,
                    createAchievement: event.target.checked,
                  })}
                />
                同时收录到成果墙
              </label>
            </div>
          ) : (
            <p className="field-help field--full">该项目已经完成。本次操作只会新增成果墙记录，不改变项目资料。</p>
          )}
          {completeForm.createAchievement ? (
            <>
              <label className="field field--full">
                <span>成果标题</span>
                <input
                  value={completeForm.title}
                  onChange={(event) => setCompleteForm({ ...completeForm, title: event.target.value })}
                  autoFocus
                />
              </label>
              <label className="field">
                <span>完成日期</span>
                <input
                  type="date"
                  value={completeForm.completedAt}
                  onChange={(event) => setCompleteForm({ ...completeForm, completedAt: event.target.value })}
                />
              </label>
              <div className="field field--full">
                <span>成果摘要</span>
                <TextEditor
                  value={completeForm.summary}
                  onChange={(summary) => setCompleteForm({ ...completeForm, summary })}
                  placeholder="用一两段话概括项目解决了什么问题、取得了什么结果…"
                  rows={5}
                />
              </div>
              <div className="field field--full">
                <span>成果详情</span>
                <TextEditor
                  value={completeForm.details}
                  onChange={(details) => setCompleteForm({ ...completeForm, details })}
                  placeholder="可记录论文、专利、软件、数据集、关键指标或后续计划…"
                  rows={8}
                />
              </div>
            </>
          ) : (
            <p className="field-help field--full">本次只将项目标记为已完成，不生成成果墙记录。</p>
          )}
          {completeError ? <p className="inline-error field--full" role="alert">{completeError}</p> : null}
        </div>
      </Modal>

      <Modal
        open={projectDeleteOpen}
        title="确认删除项目"
        onClose={() => {
          if (!projectDeleting) setProjectDeleteOpen(false);
        }}
        footer={(
          <>
            <button
              type="button"
              className="button button--secondary"
              disabled={projectDeleting}
              onClick={() => setProjectDeleteOpen(false)}
            >
              取消
            </button>
            <button
              type="button"
              className="button button--danger"
              disabled={projectDeleting}
              onClick={() => void removeProject()}
            >
              <Trash2 size={16} />
              {projectDeleting ? "正在删除…" : "确认删除项目"}
            </button>
          </>
        )}
      >
        <div className="project-delete-confirm">
          <p>确定删除项目“<strong>{project?.name}</strong>”吗？</p>
          <p className="muted">项目、任务、实验记录、竞赛项目与关联文件将进入回收站并保留 10 天，期间可以恢复。</p>
          {projectDeleteError ? <p className="inline-error" role="alert">{projectDeleteError}</p> : null}
        </div>
      </Modal>

      <Modal
        open={projectEditOpen}
        title="编辑项目信息"
        onClose={closeProjectEdit}
        footer={(
          <button
            className="button"
            disabled={projectSaving || !projectForm.name.trim()}
            onClick={() => void saveProject()}
          >
            {projectSaving ? "保存中…" : "保存项目"}
          </button>
        )}
      >
        <div className="form-grid">
          <label className="field field--full">
            <span>项目名称</span>
            <input
              value={projectForm.name}
              onChange={(event) => setProjectForm({ ...projectForm, name: event.target.value })}
              autoFocus
            />
          </label>
          <div className="field field--full">
            <span>项目简介</span>
            <TextEditor
              value={projectForm.description}
              onChange={(description) => setProjectForm({ ...projectForm, description })}
              placeholder="输入项目简介…"
              rows={8}
            />
          </div>
          <label className="field">
            <span>项目优先级</span>
            <select
              value={projectForm.priority}
              onChange={(event) => setProjectForm({ ...projectForm, priority: Number(event.target.value) })}
            >
              <option value={1}>低</option>
              <option value={3}>中</option>
              <option value={5}>高</option>
            </select>
          </label>
          <label className="field">
            <span>计划结束日期（选填）</span>
            <input
              type="date"
              value={projectForm.plannedEndDate}
              onChange={(event) => setProjectForm({ ...projectForm, plannedEndDate: event.target.value })}
            />
          </label>
        </div>
      </Modal>
    </div>
  );
}

function ExperimentsTab({
  projectId,
  onDirtyChange,
  preferredId,
}: {
  projectId: string;
  onDirtyChange: (dirty: boolean) => void;
  preferredId?: string;
}) {
  const [items, setItems] = useState<ExperimentItem[]>([]);
  const [selected, setSelected] = useState<ExperimentItem | null>(null);
  const [attachments, setAttachments] = useState<ManagedFile[]>([]);
  const [newOpen, setNewOpen] = useState(false);
  const [newTitle, setNewTitle] = useState("");
  const [newContent, setNewContent] = useState("");
  const [newPaths, setNewPaths] = useState<string[]>([]);
  const [editing, setEditing] = useState(false);
  const [draftTitle, setDraftTitle] = useState("");
  const [draftContent, setDraftContent] = useState("");
  const [busy, setBusy] = useState(false);
  const [dragActive, setDragActive] = useState(false);
  const [error, setError] = useState("");
  const attachmentsRequestRef = useRef(0);

  const dirty = Boolean(
    editing
    && selected
    && (draftTitle !== selected.title || draftContent !== selected.contentText),
  );

  const load = async (preferredId?: string) => {
    const result = await projectExperiments.loadExperiments(projectId);
    setItems(result);
    setSelected((current) => result.find((item) => item.id === (preferredId ?? current?.id)) ?? result[0] ?? null);
  };

  const loadAttachments = async (experimentId: string) => {
    const requestId = ++attachmentsRequestRef.current;
    const result = await projectExperiments.loadAttachments(experimentId);
    // Dropped when a newer selection already issued its own request.
    if (requestId !== attachmentsRequestRef.current) return;
    setAttachments(result);
  };

  useEffect(() => {
    void load(preferredId).catch((cause) => setError(cause instanceof Error ? cause.message : String(cause)));
  }, [projectId, preferredId]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!selected) {
      attachmentsRequestRef.current += 1;
      setAttachments([]);
      return;
    }
    setDraftTitle(selected.title);
    setDraftContent(selected.contentText);
    setEditing(false);
    void loadAttachments(selected.id).catch((cause) => setError(cause instanceof Error ? cause.message : String(cause)));
  }, [selected?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    const warn = (event: BeforeUnloadEvent) => {
      if (!dirty) return;
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  useEffect(() => {
    onDirtyChange(dirty);
    return () => onDirtyChange(false);
  }, [dirty, onDirtyChange]);

  const chooseFiles = async (setter: (paths: string[]) => void) => {
    const paths = await open({ multiple: true, directory: false, title: "选择实验相关文件" });
    if (!paths) return;
    setter(Array.isArray(paths) ? paths : [paths]);
  };

  const resolveConflictMode = async (paths: string[]) => {
    const conflicts = await projectExperiments.findAttachmentConflicts(projectId, paths);
    if (!conflicts.length) return "replace" as const;
    const preview = conflicts.slice(0, 5).join("\n");
    if (window.confirm(`检测到同名实验文件：\n${preview}\n\n点击“确定”替换原文件；点击“取消”选择保留两份。`)) return "replace" as const;
    if (window.confirm("是否自动重命名新文件并保留两份？\n点击“取消”将终止本次上传。")) return "keep_both" as const;
    return "cancel" as const;
  };

  const importAndAttach = async (experimentId: string, paths: string[]) => {
    if (!paths.length) return;
    const conflictMode = await resolveConflictMode(paths);
    if (conflictMode === "cancel") return;
    await projectExperiments.importAttachments(projectId, experimentId, paths, conflictMode);
  };

  const create = async () => {
    setBusy(true);
    setError("");
    try {
      const experimentId = await projectExperiments.createExperiment(projectId, {
        title: newTitle,
        contentText: newContent,
      });
      await importAndAttach(experimentId, newPaths);
      setNewOpen(false);
      setNewTitle("");
      setNewContent("");
      setNewPaths([]);
      await load(experimentId);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const saveExperimentFields = async (title: string, contentText: string) => {
    if (!selected) return;
    const normalizedTitle = title.trim();
    if (!normalizedTitle) throw new Error("实验标题不能为空。");
    setBusy(true);
    setError("");
    try {
      await projectExperiments.updateExperiment(selected.id, {
        title: normalizedTitle,
        contentText,
      });
      await load(selected.id);
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      setError(message);
      throw new Error(message);
    } finally {
      setBusy(false);
    }
  };

  const selectExperiment = (item: ExperimentItem) => {
    if (dirty && !window.confirm("当前实验记录尚未保存，确定放弃修改并切换吗？")) return;
    setSelected(item);
  };

  const uploadToSelected = async () => {
    if (!selected) return;
    const paths = await open({ multiple: true, directory: false, title: "上传实验相关文件" });
    if (!paths) return;
    const selectedPaths = Array.isArray(paths) ? paths : [paths];
    setBusy(true);
    setError("");
    try {
      await importAndAttach(selected.id, selectedPaths);
      await loadAttachments(selected.id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void subscribeFileDrop({
      onActiveChange: (active) => {
        if (!disposed && (newOpen || selected) && !busy) setDragActive(active);
      },
      onDrop: (paths) => {
        if (disposed || busy || (!newOpen && !selected)) return;
        const selection = selectDroppedFilePaths(paths);
        if (!selection.paths.length) return;
        setDragActive(false);
        if (newOpen) {
          setNewPaths((current) => selectDroppedFilePaths([...current, ...selection.paths]).paths);
          return;
        }
        if (!selected) return;
        setBusy(true);
        setError("");
        void importAndAttach(selected.id, selection.paths)
          .then(() => loadAttachments(selected.id))
          .catch((cause) => setError(cause instanceof Error ? cause.message : String(cause)))
          .finally(() => { if (!disposed) setBusy(false); });
      },
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    }).catch((cause) => {
      if (!disposed) setError(`文件拖拽监听初始化失败：${cause instanceof Error ? cause.message : String(cause)}`);
    });
    return () => {
      disposed = true;
      stop?.();
      setDragActive(false);
    };
  }, [busy, newOpen, selected?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const openAttachment = async (file: ManagedFile) => {
    setBusy(true);
    try {
      await projectExperiments.openAttachment(file.id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const unlinkAttachment = async (file: ManagedFile) => {
    if (!selected || !window.confirm(`从当前实验中移除“${file.displayName}”的关联吗？文件仍会保留在项目的“实验数据”分类中。`)) return;
    setBusy(true);
    try {
      await projectExperiments.unlinkAttachment(selected.id, file.id);
      await loadAttachments(selected.id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const closeNewExperiment = () => {
    if (busy) return;
    const hasDraft = newTitle.trim() || newContent.trim() || newPaths.length > 0;
    if (hasDraft && !window.confirm("新实验记录尚未创建，确定放弃当前内容吗？")) return;
    setNewOpen(false);
    setNewTitle("");
    setNewContent("");
    setNewPaths([]);
  };

  return (
    <div>
      {error ? <ErrorNotice message={error} /> : null}
      <div className="split-view experiment-view">
        <aside className="split-list">
          <div className="split-list__header"><h2>实验记录</h2><button className="icon-button" data-tooltip="新建实验" onClick={() => setNewOpen(true)} aria-label="新建实验"><Plus size={17} /></button></div>
          <div className="split-list__scroll">
            {items.map((item) => (
              <button key={item.id} className={`${selected?.id === item.id ? "active" : ""}${item.id === preferredId ? " search-context-focus" : ""}`.trim()} onClick={() => selectExperiment(item)}>
                <strong>{item.title}</strong><span>{item.experimentDate ?? "未设置日期"}</span>
              </button>
            ))}
          </div>
        </aside>
        <section className={`split-detail experiment-drop-target${dragActive ? " is-dragging" : ""}`}>
          {dragActive ? <div className="experiment-drop-overlay"><UploadCloud size={36} /><strong>松开鼠标，批量添加实验相关文件</strong></div> : null}
          {selected ? (
            <>
              <div className="detail-heading experiment-detail-heading">
                <div className="experiment-inline-title">
                  <InlineAutosaveField
                    value={selected.title}
                    required
                    disabled={busy}
                    ariaLabel="实验标题"
                    emptyText="未命名实验"
                    inputClassName="experiment-title-input"
                    displayClassName="experiment-title-display"
                    onSave={(value) => saveExperimentFields(value, selected.contentText)}
                  />
                  <span>{selected.experimentDate}</span>
                </div>
                <span className="inline-edit-hint">点击标题或正文直接编辑</span>
              </div>
              <InlineAutosaveField
                value={selected.contentText}
                multiline
                rows={18}
                disabled={busy}
                ariaLabel="实验记录正文"
                emptyText="暂无实验记录，点击此处开始填写。"
                placeholder="输入实验过程、现象、结果与下一步…"
                className="experiment-inline-content"
                displayClassName="experiment-text-surface"
                onSave={(value) => saveExperimentFields(selected.title, value)}
              />
              <section className="experiment-files-panel">
                <header>
                  <div><h3>相关文件</h3></div>
                  <button className="button button--secondary" disabled={busy} onClick={() => void uploadToSelected()}><Upload size={16} />上传文件</button>
                </header>
                {!attachments.length ? <EmptyState title="暂无相关文件" /> : (
                  <div className="experiment-file-list">
                    {attachments.map((file) => (
                      <article key={file.id}>
                        <button className="experiment-file-main" onClick={() => void openAttachment(file)}>
                          <Paperclip size={16} /><span><strong>{file.displayName}</strong><small>{formatBytes(file.sizeBytes)} · {formatBeijingDateTime(file.modifiedAt)}</small></span>
                        </button>
                        <button className="icon-button danger" data-tooltip="移除文件关联" onClick={() => void unlinkAttachment(file)} aria-label="移除文件关联"><Unlink size={16} /></button>
                      </article>
                    ))}
                  </div>
                )}
              </section>
            </>
          ) : <EmptyState title="暂无实验" />}
        </section>
      </div>
      <Modal
        open={newOpen}
        title="新建实验记录"
        onClose={closeNewExperiment}
        footer={<button className="button" disabled={busy || !newTitle.trim()} onClick={() => void create()}>{busy ? "创建中…" : "创建实验"}</button>}
      >
        <div className="form-grid">
          <label className="field field--full"><span>实验名称</span><input value={newTitle} onChange={(event) => setNewTitle(event.target.value)} autoFocus /></label>
          <div className="field field--full"><span>实验记录</span><TextEditor value={newContent} onChange={setNewContent} placeholder="输入实验内容，可创建后继续编辑…" rows={10} /></div>
          <div className="field field--full">
            <span>相关文件（选填）</span>
            <button type="button" className="button button--secondary file-picker-button" onClick={() => void chooseFiles(setNewPaths)}><FilePlus2 size={16} />选择文件</button>
            {newPaths.length ? (
              <div className="pending-file-list">
                {newPaths.map((path) => <span key={path}>{fileNameFromPath(path)}<button type="button" data-tooltip="移除待上传文件" aria-label={`移除 ${fileNameFromPath(path)}`} onClick={() => setNewPaths((items) => items.filter((item) => item !== path))}><X size={13} /></button></span>)}
              </div>
            ) : null}
          </div>
        </div>
      </Modal>
    </div>
  );
}


const FILE_PAGE_SIZE = 50;

function FilesTab({
  projectId,
  focusFileId,
  initialCategory,
  initialFolderId,
}: {
  projectId: string;
  focusFileId?: string;
  initialCategory?: string;
  initialFolderId?: string | null;
}) {
  const navigate = useNavigate();
  const [categories, setCategories] = useState<ProjectFileCategory[]>([{
    projectId,
    categoryKey: "literature",
    displayName: "文献资料",
    isSystem: true,
    fileCount: 0,
    folderCount: 0,
    createdAt: "",
    updatedAt: "",
  }]);
  const [category, setCategory] = useState<string>(initialCategory || "literature");
  const categoryRef = useRef(category);
  const [currentFolderId, setCurrentFolderId] = useState<string | null>(initialFolderId ?? null);
  const currentFolderRef = useRef<string | null>(initialFolderId ?? null);
  const requestIdRef = useRef(0);
  const mountedRef = useRef(true);
  const lastAutoFileSyncAtRef = useRef(0);
  const importTaskIdRef = useRef<string | null>(null);
  const importStatusRef = useRef<LongTaskProgress["status"] | null>(null);
  const filesRef = useRef<ManagedFileListItem[]>([]);
  const [folders, setFolders] = useState<ProjectFileFolder[]>([]);
  const [literatureFolders, setLiteratureFolders] = useState<LiteratureFolder[]>([]);
  const [files, setFiles] = useState<ManagedFileListItem[]>([]);
  const [fileTotal, setFileTotal] = useState(0);
  const [hasMoreFiles, setHasMoreFiles] = useState(false);
  const [selected, setSelected] = useState<ManagedFileListItem | null>(null);
  const [linkedLiterature, setLinkedLiterature] = useState<ProjectLiteratureFile[]>([]);
  const [versions, setVersions] = useState<FileVersion[]>([]);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [renameOpen, setRenameOpen] = useState(false);
  const [renameFile, setRenameFile] = useState<ManagedFileListItem | null>(null);
  const [renameBaseName, setRenameBaseName] = useState("");
  const [folderEditorOpen, setFolderEditorOpen] = useState(false);
  const [folderEditorMode, setFolderEditorMode] = useState<"create" | "rename">("create");
  const [editingFolder, setEditingFolder] = useState<ProjectFileFolder | null>(null);
  const [folderName, setFolderName] = useState("");
  const [folderCreateParentId, setFolderCreateParentId] = useState<string | null>(null);
  const [moveOpen, setMoveOpen] = useState(false);
  const [moveFile, setMoveFile] = useState<ManagedFileListItem | null>(null);
  const [moveCategory, setMoveCategory] = useState<string>("literature");
  const [moveFolderId, setMoveFolderId] = useState<string | null>(null);
  const [moveFolders, setMoveFolders] = useState<ProjectFileFolder[]>([]);
  const [moreFileId, setMoreFileId] = useState<string | null>(null);
  const [folderMenu, setFolderMenu] = useState<{
    folder: ProjectFileFolder | LiteratureFolder;
    isLiterature: boolean;
    anchor: HTMLElement;
    point: { x: number; y: number } | null;
  } | null>(null);
  const [backgroundMenu, setBackgroundMenu] = useState<{ x: number; y: number } | null>(null);
  const [moreMenuAnchor, setMoreMenuAnchor] = useState<HTMLElement | null>(null);
  const [moreMenuPoint, setMoreMenuPoint] = useState<{ x: number; y: number } | null>(null);
  const [copyFile, setCopyFile] = useState<ManagedFileListItem | null>(null);
  const [categoryEditorOpen, setCategoryEditorOpen] = useState(false);
  const [categoryEditorMode, setCategoryEditorMode] = useState<"create" | "rename">("create");
  const [editingCategory, setEditingCategory] = useState<ProjectFileCategory | null>(null);
  const [categoryDraftName, setCategoryDraftName] = useState("");
  const [busy, setBusy] = useState(false);
  const [importing, setImporting] = useState(false);
  const [dragActive, setDragActive] = useState(false);
  const [importTaskId, setImportTaskId] = useState<string | null>(null);
  const [importProgress, setImportProgress] = useState(0);
  const [importMessage, setImportMessage] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const [loadingFiles, setLoadingFiles] = useState(false);
  const [loadingMoreFiles, setLoadingMoreFiles] = useState(false);
  const [notice, setNotice] = useState("");
  const [error, setError] = useState("");

  const locked = busy || importing || refreshing;
  const categoryName = (value: string) => categories.find((item) => item.categoryKey === value)?.displayName
    ?? (value === "literature" ? "文献资料" : value);
  const visibleLiteratureFolders = useMemo(
    () => filterLiteratureFoldersForProject(literatureFolders, linkedLiterature),
    [literatureFolders, linkedLiterature],
  );
  const activeFolderSource = category === "literature" ? visibleLiteratureFolders : folders;
  const childFolders = useMemo(
    () => activeFolderSource
      .filter((folder) => folder.parentId === currentFolderId)
      .sort((left, right) => left.name.localeCompare(right.name, "zh-CN", { numeric: true, sensitivity: "base" })),
    [activeFolderSource, currentFolderId],
  );
  const folderChain = useMemo(
    () => category === "literature"
      ? buildFolderChain(currentFolderId, visibleLiteratureFolders)
      : buildFolderChain(currentFolderId, folders),
    [category, currentFolderId, visibleLiteratureFolders, folders],
  );
  const literatureCounts = useMemo(
    () => buildLiteratureProjectFolderCounts(literatureFolders, linkedLiterature),
    [literatureFolders, linkedLiterature],
  );
  const visibleLinkedLiterature = useMemo(
    () => linkedLiterature
      .filter((item) => item.folderId === currentFolderId)
      .sort((left, right) => left.title.localeCompare(right.title, "zh-CN", { numeric: true, sensitivity: "base" })),
    [linkedLiterature, currentFolderId],
  );
  const visibleManagedFiles = category === "literature" && currentFolderId !== null ? [] : files;

  useEffect(() => {
    if (category !== "literature" || currentFolderId === null) return;
    if (visibleLiteratureFolders.some((folder) => folder.id === currentFolderId)) return;
    currentFolderRef.current = null;
    setCurrentFolderId(null);
  }, [category, currentFolderId, visibleLiteratureFolders]);

  const moreFile = useMemo(
    () => files.find((file) => file.id === moreFileId) ?? null,
    [files, moreFileId],
  );

  const closeMoreMenu = useCallback(() => {
    setMoreFileId(null);
    setMoreMenuAnchor(null);
    setMoreMenuPoint(null);
  }, []);

  const closeFolderMenu = useCallback(() => setFolderMenu(null), []);

  const openFolderMenu = (event: React.MouseEvent<HTMLElement>, folder: ProjectFileFolder | LiteratureFolder, isLiterature: boolean) => {
    event.preventDefault();
    event.stopPropagation();
    setBackgroundMenu(null);
    setFolderMenu({
      folder,
      isLiterature,
      anchor: event.currentTarget,
      point: event.type === "contextmenu" ? { x: event.clientX, y: event.clientY } : null,
    });
  };

  const openBackgroundMenu = (event: React.MouseEvent<HTMLElement>) => {
    if (category === "literature") return;
    event.preventDefault();
    setFolderMenu(null);
    closeMoreMenu();
    setBackgroundMenu({ x: event.clientX, y: event.clientY });
  };

  const loadCategories = useCallback(async () => {
    try {
      const next = await projectFiles.loadCategories(projectId);
      if (!mountedRef.current) return;
      setCategories(next);
      const activeExists = next.some((item) => item.categoryKey === categoryRef.current);
      if (!activeExists) {
        categoryRef.current = "literature";
        currentFolderRef.current = null;
        setCategory("literature");
        setCurrentFolderId(null);
      }
    } catch (cause) {
      if (mountedRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, [projectId]);

  const openCreateCategory = () => {
    setEditingCategory(null);
    setCategoryEditorMode("create");
    setCategoryDraftName("");
    setCategoryEditorOpen(true);
  };

  const openRenameCategory = (item: ProjectFileCategory) => {
    if (item.isSystem) return;
    setEditingCategory(item);
    setCategoryEditorMode("rename");
    setCategoryDraftName(item.displayName);
    setCategoryEditorOpen(true);
  };

  const saveCategory = async () => {
    const name = categoryDraftName.trim();
    if (!name || locked) return;
    setBusy(true);
    setError("");
    try {
      if (categoryEditorMode === "create") {
        const created = await projectFiles.saveCategory(projectId, null, name);
        await loadCategories();
        setCategoryEditorOpen(false);
        categoryRef.current = created.categoryKey;
        currentFolderRef.current = null;
        setCategory(created.categoryKey);
        setCurrentFolderId(null);
        setNotice(`已创建分类“${created.displayName}”。`);
      } else if (editingCategory) {
        const updated = await projectFiles.saveCategory(
          projectId,
          editingCategory.categoryKey,
          name,
        );
        await loadCategories();
        setCategoryEditorOpen(false);
        setEditingCategory(null);
        setNotice(`分类已重命名为“${updated.displayName}”。`);
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const deleteCategory = async (item: ProjectFileCategory) => {
    if (item.isSystem || locked) return;
    const confirmed = await requestConfirm({
      title: "删除文件分类",
      message: `确定删除分类“${item.displayName}”吗？\n\n该分类中的 ${item.fileCount} 个文件会同步移入回收站，分类下的文件夹也会删除。回收站中的文件仍可在保留期内恢复。`,
      confirmLabel: "删除分类及文件",
      danger: true,
    });
    if (!confirmed) return;
    setBusy(true);
    setError("");
    try {
      const deleted = await projectFiles.deleteCategory(projectId, item.categoryKey);
      if (categoryRef.current === item.categoryKey) {
        categoryRef.current = "literature";
        currentFolderRef.current = null;
        setCategory("literature");
        setCurrentFolderId(null);
        filesRef.current = [];
        setFiles([]);
        setSelected(null);
      }
      await loadCategories();
      setNotice(`分类“${item.displayName}”已删除，${deleted} 个文件已移入回收站。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const openMoreMenu = (event: React.MouseEvent<HTMLElement>, fileId: string) => {
    event.preventDefault();
    event.stopPropagation();
    setBackgroundMenu(null);
    const file = filesRef.current.find((item) => item.id === fileId);
    if (file) setSelected(file);
    setMoreMenuAnchor(event.currentTarget);
    setMoreMenuPoint(event.type === "contextmenu" ? { x: event.clientX, y: event.clientY } : null);
    setMoreFileId(fileId);
  };

  const toggleMoreMenu = (event: React.MouseEvent<HTMLElement>, fileId: string) => {
    event.stopPropagation();
    if (moreFileId === fileId) {
      closeMoreMenu();
      return;
    }
    openMoreMenu(event, fileId);
  };

  const load = async (
    targetCategory = categoryRef.current,
    preferredId?: string,
    targetFolderId = currentFolderRef.current,
  ) => {
    const requestId = ++requestIdRef.current;
    setLoadingFiles(true);
    setLoadingMoreFiles(false);
    try {
      const snapshot = await projectFiles.loadDirectory(
        projectId,
        targetCategory,
        targetFolderId,
        FILE_PAGE_SIZE,
      );
      if (
        requestId !== requestIdRef.current
        || categoryRef.current !== targetCategory
        || (targetCategory !== "literature" && currentFolderRef.current !== targetFolderId)
      ) return;
      filesRef.current = snapshot.page.items;
      setFiles(snapshot.page.items);
      setFileTotal(snapshot.page.total);
      setHasMoreFiles(snapshot.page.hasMore);
      setFolders(snapshot.folders);
      setLiteratureFolders(snapshot.literatureFolders);
      setLinkedLiterature(snapshot.linkedLiterature);
      setSelected((current) => (
        snapshot.page.items.find((file) => file.id === (preferredId ?? current?.id))
        ?? snapshot.page.items[0]
        ?? null
      ));
    } catch (cause) {
      if (requestId === requestIdRef.current && categoryRef.current === targetCategory) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (requestId === requestIdRef.current && categoryRef.current === targetCategory) {
        setLoadingFiles(false);
      }
    }
  };

  const loadMoreFiles = async () => {
    if (locked || loadingFiles || loadingMoreFiles || !hasMoreFiles) return;
    const requestId = ++requestIdRef.current;
    const targetCategory = categoryRef.current;
    const targetFolderId = currentFolderRef.current;
    const offset = filesRef.current.length;
    setLoadingMoreFiles(true);
    setError("");
    try {
      const page = await projectFiles.loadPage(
        projectId,
        targetCategory,
        targetFolderId,
        offset,
        FILE_PAGE_SIZE,
      );
      if (
        requestId !== requestIdRef.current
        || categoryRef.current !== targetCategory
        || currentFolderRef.current !== targetFolderId
      ) return;
      const knownIds = new Set(filesRef.current.map((file) => file.id));
      const nextFiles = [
        ...filesRef.current,
        ...page.items.filter((file) => !knownIds.has(file.id)),
      ];
      filesRef.current = nextFiles;
      setFiles(nextFiles);
      setFileTotal(page.total);
      setHasMoreFiles(page.hasMore);
    } catch (cause) {
      if (requestId === requestIdRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (requestId === requestIdRef.current) setLoadingMoreFiles(false);
    }
  };

  useEffect(() => {
    if (
      !focusFileId
      || files.some((file) => file.id === focusFileId)
      || !hasMoreFiles
      || loadingFiles
      || loadingMoreFiles
    ) return;
    void loadMoreFiles();
  }, [files, focusFileId, hasMoreFiles, loadingFiles, loadingMoreFiles]); // eslint-disable-line react-hooks/exhaustive-deps

  const selectCategory = (nextCategory: string) => {
    if (locked || nextCategory === categoryRef.current) return;
    requestIdRef.current += 1;
    categoryRef.current = nextCategory;
    currentFolderRef.current = null;
    setCategory(nextCategory);
    setCurrentFolderId(null);
    setFolders([]);
    setLiteratureFolders([]);
    filesRef.current = [];
    setFiles([]);
    setFileTotal(0);
    setHasMoreFiles(false);
    setLoadingMoreFiles(false);
    setLinkedLiterature([]);
    setSelected(null);
    closeMoreMenu();
    setBackgroundMenu(null);
    setNotice("");
    setError("");
  };

  const openFolder = (folderId: string | null) => {
    if (locked || folderId === currentFolderRef.current) return;
    requestIdRef.current += 1;
    currentFolderRef.current = folderId;
    setCurrentFolderId(folderId);
    filesRef.current = [];
    setFiles([]);
    setFileTotal(0);
    setHasMoreFiles(false);
    setLoadingMoreFiles(false);
    setSelected(null);
    closeMoreMenu();
    setBackgroundMenu(null);
    setNotice("");
    setError("");
  };

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<LongTaskProgress>("long-task-progress", ({ payload }) => {
      if (payload.taskId !== importTaskIdRef.current) return;
      importStatusRef.current = payload.status;
      const progress = payload.total > 0 ? (payload.current / payload.total) * 100 : 0;
      setImportProgress(progress);
      setImportMessage(payload.message);
    }).then((cleanup) => {
      if (disposed) cleanup();
      else unlisten = cleanup;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    void loadCategories();
  }, [loadCategories]);

  useEffect(() => {
    let disposed = false;
    let syncing = false;
    lastAutoFileSyncAtRef.current = 0;
    const syncFromDisk = async () => {
      const now = Date.now();
      if (disposed || syncing || now - lastAutoFileSyncAtRef.current < 2_000) return;
      syncing = true;
      lastAutoFileSyncAtRef.current = now;
      try {
        const changed = await projectFiles.syncProject(projectId);
        if (disposed || !mountedRef.current || changed <= 0) return;
        await loadCategories();
        if (disposed || !mountedRef.current) return;
        await load(categoryRef.current, undefined, currentFolderRef.current);
        if (!disposed && mountedRef.current) {
          setNotice(`已自动发现并同步 ${changed} 项外部文件变更。`);
        }
      } catch (cause) {
        if (!disposed && mountedRef.current) {
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      } finally {
        syncing = false;
      }
    };
    const handleWindowFocus = () => {
      void syncFromDisk();
    };
    const handleVisibilityChange = () => {
      if (document.visibilityState === "visible") void syncFromDisk();
    };
    window.addEventListener("focus", handleWindowFocus);
    document.addEventListener("visibilitychange", handleVisibilityChange);
    void syncFromDisk();
    return () => {
      disposed = true;
      window.removeEventListener("focus", handleWindowFocus);
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    };
  }, [projectId, loadCategories]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    categoryRef.current = category;
    currentFolderRef.current = currentFolderId;
    setCopyFile(null);
    closeMoreMenu();
    closeFolderMenu();
    void load(category, focusFileId, currentFolderId);
  }, [projectId, category, currentFolderId, focusFileId]); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!initialCategory) return;
    categoryRef.current = initialCategory;
    currentFolderRef.current = initialFolderId ?? null;
    setCategory(initialCategory);
    setCurrentFolderId(initialFolderId ?? null);
  }, [initialCategory, initialFolderId]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      requestIdRef.current += 1;
      const taskId = importTaskIdRef.current;
      if (taskId) void projectFiles.cancelTask(taskId);
    };
  }, []);

  useEffect(() => () => {
    requestIdRef.current += 1;
  }, []);

  const refreshFiles = async () => {
    if (locked) return;
    const targetCategory = categoryRef.current;
    const targetFolderId = currentFolderRef.current;
    setRefreshing(true);
    setError("");
    setNotice("");
    try {
      const changed = await projectFiles.syncProject(projectId);
      await load(targetCategory, undefined, targetFolderId);
      setNotice(
        changed > 0
          ? `刷新完成：同步 ${changed} 项外部文件变更。`
          : "刷新完成，文件列表已是最新状态。",
      );
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setRefreshing(false);
    }
  };

  const importFilePaths = useCallback(async (candidatePaths: string[]) => {
    if (locked || categoryRef.current === "literature") return;
    const selection = selectDroppedFilePaths(candidatePaths);
    const filePaths = selection.paths;
    if (!filePaths.length) return;
    const targetCategory = categoryRef.current;
    const targetFolderId = currentFolderRef.current;
    setImporting(true);
    setError("");
    setNotice("");
    try {
      const destination = folderChain.length
        ? `${categoryName(targetCategory)} / ${folderChain.map((folder) => folder.name).join(" / ")}`
        : categoryName(targetCategory);
      const conflicts = await projectFiles.findImportConflicts(
        projectId,
        targetCategory,
        targetFolderId,
        filePaths,
      );
      let conflictMode: "replace" | "keep_both" | "cancel" = "replace";
      if (conflicts.length) {
        const preview = conflicts.slice(0, 5).join("\n");
        const suffix = conflicts.length > 5 ? `\n等 ${conflicts.length} 个同名文件` : "";
        if (window.confirm(`检测到同名文件：\n${preview}${suffix}\n\n点击“确定”替换原文件；点击“取消”选择保留两份。`)) {
          conflictMode = "replace";
        } else if (window.confirm("是否自动重命名新文件并保留两份？\n点击“取消”将终止本次导入。")) {
          conflictMode = "keep_both";
        } else {
          conflictMode = "cancel";
        }
      }
      if (conflictMode === "cancel") return;
      const taskId = crypto.randomUUID();
      importTaskIdRef.current = taskId;
      importStatusRef.current = "running";
      setImportTaskId(taskId);
      setImportProgress(0);
      setImportMessage("正在启动文件导入任务…");
      const imported = await projectFiles.importFiles({
        projectId,
        category: targetCategory,
        folderId: targetFolderId,
        paths: filePaths,
        conflictMode,
        taskId,
      });
      const terminalStatus = importStatusRef.current as LongTaskProgress["status"] | null;
      const wasCancelled = terminalStatus === "cancelled";
      if (!mountedRef.current) return;
      await load(targetCategory, imported[0]?.id, targetFolderId);
      if (!mountedRef.current) return;
      const duplicateNote = selection.duplicateCount ? `，忽略 ${selection.duplicateCount} 个重复路径` : "";
      setNotice(wasCancelled
        ? `导入已取消，已安全完成 ${imported.length} 个文件${duplicateNote}。`
        : `已将 ${imported.length} 个文件导入到“${destination}”${duplicateNote}。`);
    } catch (cause) {
      if (mountedRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      importTaskIdRef.current = null;
      importStatusRef.current = null;
      if (mountedRef.current) {
        setImporting(false);
        setDragActive(false);
        setImportTaskId(null);
        setImportProgress(0);
        setImportMessage("");
      }
    }
  }, [folderChain, locked, projectId]); // eslint-disable-line react-hooks/exhaustive-deps

  const importFiles = async () => {
    if (locked || categoryRef.current === "literature") return;
    const destination = folderChain.length
      ? `${categoryName(categoryRef.current)} / ${folderChain.map((folder) => folder.name).join(" / ")}`
      : categoryName(categoryRef.current);
    const paths = await open({ multiple: true, directory: false, title: `导入到“${destination}”` });
    if (!paths) return;
    await importFilePaths(Array.isArray(paths) ? paths : [paths]);
  };

  useEffect(() => {
    if (category === "literature") {
      setDragActive(false);
      return undefined;
    }
    let disposed = false;
    let stop: (() => void) | undefined;
    void subscribeFileDrop({
      onActiveChange: (active) => {
        if (!disposed && !locked) setDragActive(active);
      },
      onDrop: (paths) => {
        if (!disposed) void importFilePaths(paths);
      },
    }).then((unlisten) => {
      if (disposed) unlisten();
      else stop = unlisten;
    }).catch((cause) => {
      if (!disposed) setError(`文件拖拽监听初始化失败：${cause instanceof Error ? cause.message : String(cause)}`);
    });
    return () => {
      disposed = true;
      stop?.();
      setDragActive(false);
    };
  }, [category, importFilePaths, locked]);

  const cancelImport = async () => {
    const taskId = importTaskIdRef.current;
    if (!taskId) return;
    try {
      const accepted = await projectFiles.cancelTask(taskId);
      setImportMessage(accepted
        ? "正在安全取消；当前文件提交或回滚完成后停止…"
        : "任务已经结束，无需取消。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const openFile = async (file: ManagedFileListItem) => {
    setBusy(true);
    setError("");
    try {
      await projectFiles.openFile(file.id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const openLinkedLiterature = (literature: ProjectLiteratureFile) => {
    navigate(`/knowledge/${literature.id}/read`, {
      state: {
        returnTo: `/projects/${projectId}`,
        returnState: { projectTab: "files" },
      },
    });
  };

  const revealLinkedLiterature = async (literature: ProjectLiteratureFile) => {
    setBusy(true);
    setError("");
    try {
      await projectFiles.revealLiterature(literature.id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const unlinkLiterature = async (literature: ProjectLiteratureFile) => {
    const confirmed = await requestConfirm({
      title: "取消文献关联",
      message: `确定取消“${literature.title}”与当前项目的关联吗？

文献和 PDF 仍会保留在知识库中。`,
      confirmLabel: "取消关联",
      danger: false,
    });
    if (!confirmed) return;
    setBusy(true);
    setError("");
    try {
      await projectFiles.unlinkLiterature(projectId, literature.id);
      await load("literature", undefined, currentFolderRef.current);
      setNotice(`已取消“${literature.title}”与当前项目的关联。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const showHistory = async (file = selected) => {
    if (!file) return;
    setBusy(true);
    setError("");
    setSelected(file);
    closeMoreMenu();
    try {
      setVersions(await projectFiles.loadVersions(file.id));
      setHistoryOpen(true);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const restoreVersion = async (version: FileVersion) => {
    if (!selected || !window.confirm(`确认将“${selected.displayName}”恢复到版本 ${version.versionNo} 吗？\n当前文件会先保存为一个历史版本。`)) return;
    setBusy(true);
    setError("");
    try {
      setVersions(await projectFiles.restoreVersion(selected.id, version.id));
      await load(categoryRef.current, selected.id, currentFolderRef.current);
      setNotice(`“${selected.displayName}”已恢复到版本 ${version.versionNo}。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const beginRename = (file: ManagedFileListItem) => {
    setSelected(file);
    closeMoreMenu();
    setRenameFile(file);
    setRenameBaseName(fileBaseName(file));
    setRenameOpen(true);
  };

  const renameManagedFile = async () => {
    if (!renameFile || !renameBaseName.trim()) return;
    setBusy(true);
    setError("");
    try {
      const updated = await projectFiles.renameFile(renameFile.id, renameBaseName);
      setRenameOpen(false);
      setRenameFile(null);
      await load(categoryRef.current, updated.id, currentFolderRef.current);
      setNotice(`文件已重命名为“${updated.displayName}”。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const openCreateFolder = (parentId: string | null = currentFolderRef.current) => {
    if (category === "literature") return;
    setEditingFolder(null);
    setFolderEditorMode("create");
    setFolderCreateParentId(parentId);
    setFolderName("");
    setFolderEditorOpen(true);
  };

  const openRenameFolder = (folder: ProjectFileFolder) => {
    setEditingFolder(folder);
    setFolderEditorMode("rename");
    setFolderName(folder.name);
    setFolderEditorOpen(true);
  };

  const saveFolder = async () => {
    if (!folderName.trim() || categoryRef.current === "literature") return;
    setBusy(true);
    setError("");
    try {
      if (folderEditorMode === "create") {
        const created = await projectFiles.saveFolder(
          projectId,
          categoryRef.current,
          null,
          folderCreateParentId,
          folderName,
        );
        setNotice(`已创建文件夹“${created.name}”。`);
      } else if (editingFolder) {
        const updated = await projectFiles.saveFolder(
          projectId,
          categoryRef.current,
          editingFolder.id,
          editingFolder.parentId,
          folderName,
        );
        setNotice(`文件夹已重命名为“${updated.name}”。`);
      }
      setFolderEditorOpen(false);
      setEditingFolder(null);
      setFolderCreateParentId(null);
      setFolderName("");
      await load(categoryRef.current, undefined, currentFolderRef.current);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const createBlankFile = async (fileKind: NewFileKind, folderId: string | null) => {
    if (categoryRef.current === "literature") return;
    setBusy(true);
    setError("");
    try {
      const created = await projectFiles.createBlankFile(
        projectId,
        categoryRef.current,
        folderId,
        fileKind,
      );
      await load(categoryRef.current, folderId === currentFolderRef.current ? created.id : undefined, currentFolderRef.current);
      const renameItem: ManagedFileListItem = {
        id: created.id,
        category: created.category,
        folderId: created.folderId,
        displayName: created.displayName,
        extension: created.extension,
        sizeBytes: created.sizeBytes,
        versionCount: created.versionCount,
        modifiedAt: created.modifiedAt,
      };
      setSelected(renameItem);
      setRenameFile(renameItem);
      setRenameBaseName(fileBaseName(renameItem));
      setRenameOpen(true);
      setNotice(`已创建“${created.displayName}”，可立即修改名称。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const revealProjectFolder = async (folderId: string, literatureFolder: boolean) => {
    setError("");
    try {
      await projectFiles.revealFolder(folderId, literatureFolder);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const deleteFolder = async (folder: ProjectFileFolder) => {
    const counts = [
      folder.totalFileCount > 0 ? `${folder.totalFileCount} 个文件` : "",
      folder.childCount > 0 ? `${folder.childCount} 个直属子文件夹` : "",
    ].filter(Boolean).join("、");
    const scopeDescription = counts ? `

当前记录包含 ${counts}。` : "";
    const confirmed = await requestConfirm({
      title: "移至回收站",
      message: `确定将文件夹“${folder.name}”及其中的全部内容移至回收站吗？${scopeDescription}

文件夹结构、受管文件、历史版本和关联关系会保留 10 天，可从回收站整体恢复。文件夹中未登记到应用的本地内容也会一并移动。`,
      confirmLabel: "移至回收站",
      danger: true,
    });
    if (!confirmed) return;
    setBusy(true);
    setError("");
    try {
      await projectFiles.trashFolder(folder.id);
      await load(categoryRef.current, undefined, currentFolderRef.current);
      setNotice(`文件夹“${folder.name}”已移至回收站。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const loadMoveFolders = async (targetCategory: string) => {
    if (targetCategory === "literature") {
      setMoveFolders([]);
      setMoveFolderId(null);
      return;
    }
    try {
      const result = await projectFiles.loadFolders(projectId, targetCategory);
      setMoveFolders(result);
    } catch (cause) {
      setMoveFolders([]);
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const beginMove = (file: ManagedFileListItem) => {
    setSelected(file);
    closeMoreMenu();
    setMoveFile(file);
    setMoveCategory(file.category);
    setMoveFolderId(file.folderId);
    setMoveOpen(true);
    void loadMoveFolders(file.category);
  };

  const moveManagedFile = async () => {
    if (
      !moveFile
      || (moveCategory === moveFile.category && moveFolderId === moveFile.folderId)
    ) return;
    setBusy(true);
    setError("");
    try {
      let updated: ManagedFile;
      try {
        updated = await projectFiles.moveFile({
          id: moveFile.id,
          targetCategory: moveCategory,
          targetFolderId: moveCategory === "literature" ? null : moveFolderId,
          keepBoth: false,
        });
      } catch (cause) {
        const message = cause instanceof Error ? cause.message : String(cause);
        if (!message.includes("已存在同名文件") || !window.confirm(`${message}\n\n是否自动重命名并保留两份？`)) {
          throw cause;
        }
        updated = await projectFiles.moveFile({
          id: moveFile.id,
          targetCategory: moveCategory,
          targetFolderId: moveCategory === "literature" ? null : moveFolderId,
          keepBoth: true,
        });
      }
      setMoveOpen(false);
      setMoveFile(null);
      await load(categoryRef.current, undefined, currentFolderRef.current);
      const folderLabel = updated.folderId
        ? projectFolderPathLabel(updated.folderId, moveFolders)
        : "分类根目录";
      setNotice(`“${updated.displayName}”已移动到“${categoryName(updated.category)} / ${folderLabel}”。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const duplicateManagedFile = async (file: ManagedFileListItem) => {
    closeMoreMenu();
    setBusy(true);
    setError("");
    try {
      const duplicated = await projectFiles.duplicateFile(file.id);
      await load(categoryRef.current, duplicated.id, currentFolderRef.current);
      setNotice(`已创建文件副本“${duplicated.displayName}”。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const deleteManagedFile = async (file: ManagedFileListItem) => {
    closeMoreMenu();
    if (!(await confirmDelete(`确定将“${file.displayName}”移入回收站吗？\n\n文件、历史版本和实验关联会保留 10 天。`))) return;
    setBusy(true);
    setError("");
    try {
      await projectFiles.deleteFile(file.id);
      await load(categoryRef.current, undefined, currentFolderRef.current);
      setSelected(null);
      setNotice(`“${file.displayName}”已移入回收站。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const copyFilePath = async (file: ManagedFileListItem) => {
    closeMoreMenu();
    try {
      const path = await projectFiles.getFilePath(file.id);
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(path);
        setNotice("文件路径已复制。");
      } else {
        window.prompt("复制文件路径", path);
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const openContainingFolder = async (file: ManagedFileListItem) => {
    closeMoreMenu();
    setBusy(true);
    try {
      await projectFiles.revealFile(file.id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const openProjectFolder = async () => {
    setBusy(true);
    setError("");
    try {
      await projectFiles.openProjectFolder(projectId);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const showFileInfo = (file: ManagedFileListItem) => {
    setSelected(file);
    closeMoreMenu();
  };

  const rowAction = (event: React.MouseEvent, action: () => void) => {
    event.stopPropagation();
    action();
  };

  useFileKeyboardShortcuts({
    enabled: Boolean(selected) && category !== "literature" && !locked,
    onOpen: selected ? () => void openFile(selected) : undefined,
    onRename: selected ? () => beginRename(selected) : undefined,
    onDelete: selected ? () => void deleteManagedFile(selected) : undefined,
    onCopy: selected ? () => {
      setCopyFile(selected);
      setNotice(`已复制“${selected.displayName}”，按 Ctrl+V 创建副本。`);
    } : undefined,
    onPaste: copyFile ? () => void duplicateManagedFile(copyFile) : undefined,
    onReveal: selected ? () => void openContainingFolder(selected) : undefined,
    onEscape: moreFile ? closeMoreMenu : undefined,
  });

  const extractManagedArchive = async (file: ManagedFileListItem, chooseDestination = false) => {
    setError("");
    setNotice("");
    try {
      const path = await projectFiles.getFilePath(file.id);
      const report = chooseDestination
        ? await extractArchiveToSelectedFolder(path)
        : await extractArchiveToCurrentFolder(path);
      if (!report) return;
      await projectFiles.syncProject(projectId);
      await load(categoryRef.current, undefined, currentFolderRef.current);
      setNotice(archiveExtractNotice(report));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const managedFileMenuItems: FileActionMenuItem[] = moreFile ? [
    { id: "open", label: "打开", icon: <FolderOpen size={15} />, shortcut: "Enter", onSelect: () => openFile(moreFile) },
    { id: "reveal", label: "打开所在文件夹", icon: <FolderOpen size={15} />, shortcut: "Alt+Enter", onSelect: () => openContainingFolder(moreFile) },
    { id: "copy-path", label: "复制路径", icon: <Copy size={15} />, onSelect: () => copyFilePath(moreFile) },
    ...(isSupportedArchive(moreFile.extension, moreFile.displayName)
      ? [
          { id: "extract-here", label: "解压到当前文件夹", icon: <FolderOpen size={15} />, dividerBefore: true, onSelect: () => extractManagedArchive(moreFile) } as FileActionMenuItem,
          { id: "extract-to", label: "解压到…", icon: <FolderOpen size={15} />, onSelect: () => extractManagedArchive(moreFile, true) } as FileActionMenuItem,
        ]
      : []),
    { id: "duplicate", label: "复制文件为副本", icon: <Copy size={15} />, onSelect: () => duplicateManagedFile(moreFile) },
    { id: "history", label: "历史版本", icon: <ListChecks size={15} />, onSelect: () => showHistory(moreFile) },
    { id: "rename", label: "重命名", icon: <Pencil size={15} />, shortcut: "F2", dividerBefore: true, onSelect: () => beginRename(moreFile) },
    { id: "move", label: "移动", icon: <MoveRight size={15} />, onSelect: () => beginMove(moreFile) },
    { id: "info", label: "查看文件信息", icon: <Info size={15} />, onSelect: () => showFileInfo(moreFile) },
    { id: "refresh", label: "同步并刷新", icon: <RefreshCw size={15} />, onSelect: () => refreshFiles() },
    { id: "delete", label: "删除", icon: <Trash2 size={15} />, shortcut: "Delete", danger: true, dividerBefore: true, onSelect: () => deleteManagedFile(moreFile) },
  ] : [];

  const newFileMenuItems = (folderId: string | null): FileActionMenuItem[] => NEW_FILE_TEMPLATES.map((template) => ({
    id: `new-${template.kind}`,
    label: template.label,
    icon: template.kind === "text" ? <FilePlus2 size={15} /> : <FileText size={15} />,
    dividerBefore: template.kind === "docx" || template.kind === "readme",
    onSelect: () => createBlankFile(template.kind, folderId),
  }));

  const folderMenuItems: FileActionMenuItem[] = folderMenu ? [
    ...(!folderMenu.isLiterature ? [
      { id: "new-folder", label: "新建子文件夹", icon: <FolderPlus size={15} />, onSelect: () => openCreateFolder(folderMenu.folder.id) } as FileActionMenuItem,
      ...newFileMenuItems(folderMenu.folder.id),
    ] : []),
    { id: "open", label: "打开", icon: <Folder size={15} />, shortcut: "Enter", onSelect: () => openFolder(folderMenu.folder.id) },
    { id: "reveal", label: "打开文件夹位置", icon: <FolderOpen size={15} />, shortcut: "Alt+Enter", dividerBefore: !folderMenu.isLiterature, onSelect: () => revealProjectFolder(folderMenu.folder.id, folderMenu.isLiterature) },
    ...(!folderMenu.isLiterature ? [
      { id: "rename", label: "重命名", icon: <Pencil size={15} />, shortcut: "F2", dividerBefore: true, onSelect: () => openRenameFolder(folderMenu.folder as ProjectFileFolder) } as FileActionMenuItem,
      { id: "delete", label: "删除到回收站", icon: <Trash2 size={15} />, shortcut: "Delete", danger: true, onSelect: () => deleteFolder(folderMenu.folder as ProjectFileFolder) } as FileActionMenuItem,
    ] : []),
  ] : [];
  const backgroundMenuItems: FileActionMenuItem[] = category === "literature" ? [] : [
    { id: "new-folder", label: "新建文件夹", icon: <FolderPlus size={15} />, onSelect: () => openCreateFolder(currentFolderId) },
    ...newFileMenuItems(currentFolderId),
  ];

  const hasVisibleContent = childFolders.length > 0
    || visibleManagedFiles.length > 0
    || (category === "literature" && visibleLinkedLiterature.length > 0);

  useEffect(() => {
    if (!focusFileId || !files.some((file) => file.id === focusFileId)) return;
    const frame = window.requestAnimationFrame(() => {
      const target = globalThis.document.querySelector<HTMLElement>(`tr[data-file-id="${CSS.escape(focusFileId)}"]`);
      target?.scrollIntoView({ block: "center", behavior: "smooth" });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [files, focusFileId]);

  return (
    <div>
      <TransientNotice
        message={error || notice}
        tone={error ? "error" : "success"}
        onClose={() => { setError(""); setNotice(""); }}
      />
      <div className="file-manager">
        <aside className="folder-tree">
          <div className="file-category-heading">
            <h2>项目文件</h2>
            <button
              type="button"
              className="file-category-add"
              data-tooltip="新增文件分类"
              aria-label="新增文件分类"
              disabled={locked}
              onClick={openCreateCategory}
            >
              <Plus size={16} />
            </button>
          </div>
          <div className="file-category-scroll">
            <div className="file-category-list">
              {categories.map((item) => (
                <div
                  key={item.categoryKey}
                  className={`file-category-row${category === item.categoryKey ? " active" : ""}${item.isSystem ? " is-system" : ""}`}
                >
                  <button
                    type="button"
                    className="file-category-select"
                    disabled={locked}
                    onClick={() => selectCategory(item.categoryKey)}
                  >
                    <span>{item.displayName}</span>
                    {item.isSystem ? <small>固定</small> : null}
                  </button>
                  {!item.isSystem ? (
                    <div className="file-category-actions">
                      <button
                        type="button"
                        data-tooltip="重命名分类"
                        aria-label={`重命名分类 ${item.displayName}`}
                        disabled={locked}
                        onClick={() => openRenameCategory(item)}
                      >
                        <Pencil size={14} />
                      </button>
                      <button
                        type="button"
                        className="danger"
                        data-tooltip="删除分类及其中全部文件"
                        aria-label={`删除分类 ${item.displayName}`}
                        disabled={locked}
                        onClick={() => void deleteCategory(item)}
                      >
                        <Trash2 size={14} />
                      </button>
                    </div>
                  ) : null}
                </div>
              ))}
            </div>
          </div>
        </aside>
        <section className={`file-list${dragActive ? " is-dragging" : ""}`}>
          {dragActive ? (
            <div className="project-file-drop-overlay" aria-hidden="true">
              <UploadCloud size={38} />
              <strong>松开鼠标，批量导入到当前文件夹</strong>
              <small>文献请在知识库导入。</small>
            </div>
          ) : null}
          <div className="file-folder-breadcrumb" aria-label="当前文件夹路径">
            <button
              type="button"
              className={!currentFolderId ? "active" : ""}
              disabled={locked}
              onClick={() => openFolder(null)}
            >
              <FolderOpen size={15} />
              {categoryName(category)}
            </button>
            {folderChain.map((folder) => (
              <span key={folder.id}>
                <ChevronRight size={14} />
                <button
                  type="button"
                  className={folder.id === currentFolderId ? "active" : ""}
                  disabled={locked}
                  onClick={() => openFolder(folder.id)}
                >
                  {folder.name}
                </button>
              </span>
            ))}
          </div>
          <div className="tab-toolbar file-toolbar">
            <span aria-hidden="true" />
            <div className="file-toolbar__actions">
              <button
                className="button button--secondary"
                data-tooltip="打开当前项目的本地文件根目录"
                aria-label="打开项目文件夹"
                disabled={locked}
                onClick={() => void openProjectFolder()}
              >
                <FolderOpen size={16} />打开项目文件夹
              </button>
              <button
                className="button button--secondary"
                data-tooltip="重新扫描文件记录、同步外部修改并刷新"
                aria-label="刷新文件列表"
                disabled={locked}
                onClick={() => void refreshFiles()}
              >
                <RefreshCw size={16} className={refreshing ? "spin" : ""} />{refreshing ? "刷新中…" : "刷新"}
              </button>
              {category === "literature" ? (
                <button className="button" disabled={locked} onClick={() => navigate("/knowledge")}>
                  <BookOpen size={16} />前往知识库管理
                </button>
              ) : (
                <>
                  <button className="button button--secondary" disabled={locked} onClick={() => openCreateFolder(currentFolderId)}>
                    <FolderPlus size={16} />新建文件夹
                  </button>
                  <button className="button" disabled={locked} onClick={() => void importFiles()}>
                    <FilePlus2 size={16} />{importing ? "导入中…" : "导入文件"}
                  </button>
                </>
              )}
            </div>
          </div>

          {category === "literature" && currentFolderId === null && <ProjectZoteroPanel projectId={projectId} />}
          <div className="project-file-list-scroll" onContextMenu={openBackgroundMenu}>
          {importing && importTaskId ? (
            <div className="file-task-progress" role="status" aria-live="polite">
              <div>
                <ProgressBar value={importProgress} label="文件导入" />
                <p>{importMessage || "正在处理文件…"}</p>
              </div>
              <button className="button button--secondary" onClick={() => void cancelImport()}>
                <XCircle size={16} />取消导入
              </button>
            </div>
          ) : null}

          {category === "literature" ? (
            <p className="file-folder-hint">
              文献目录来自知识库，仅显示当前项目关联 PDF。
            </p>
          ) : null}

          {loadingFiles ? <Skeleton lines={7} /> : !hasVisibleContent ? (
            <EmptyState
              title={category === "literature" ? "当前文件夹暂无项目文献" : "当前文件夹为空"}
            />
          ) : (
            <>
              {childFolders.length ? (
                <section className="file-folder-section" aria-label="子文件夹">
                  <header>
                    <strong>{category === "literature" ? "知识库文件夹" : "文件夹"}</strong>
                    <span>{childFolders.length} 个</span>
                  </header>
                  <div className="file-folder-grid">
                    {childFolders.map((folder) => {
                      const projectFolder = category === "literature" ? null : folder as ProjectFileFolder;
                      const countText = category === "literature"
                        ? `${literatureCounts.get(folder.id) ?? 0} 篇项目文献`
                        : `${projectFolder?.totalFileCount ?? 0} 个文件${projectFolder?.childCount ? ` · ${projectFolder.childCount} 个子文件夹` : ""}`;
                      return (
                        <article
                          key={folder.id}
                          onDoubleClick={() => openFolder(folder.id)}
                          onContextMenu={(event) => openFolderMenu(event, folder, category === "literature")}
                        >
                          <button
                            type="button"
                            className="file-folder-main"
                            disabled={locked}
                            onClick={() => openFolder(folder.id)}
                          >
                            <Folder size={22} />
                            <span><strong>{folder.name}</strong><small>{countText}</small></span>
                            <ChevronRight size={17} />
                          </button>
                          <div className="file-folder-actions">
                            <button
                              type="button"
                              className="file-action-button"
                              data-tooltip="更多操作"
                              aria-label={`${folder.name} 的更多操作`}
                              disabled={locked}
                              onClick={(event) => openFolderMenu(event, folder, category === "literature")}
                            >
                              <MoreHorizontal size={16} />
                            </button>
                          </div>
                        </article>
                      );
                    })}
                  </div>
                </section>
              ) : null}

              {category === "literature" && visibleLinkedLiterature.length ? (
                <section className="linked-literature-section" aria-label="知识库关联文献">
                  <header>
                    <div>
                      <strong>当前文件夹的关联文献</strong>
                    </div>
                    <span>{visibleLinkedLiterature.length} 篇</span>
                  </header>
                  <div className="table-wrap file-table-wrap">
                    <table className="file-table linked-literature-table">
                      <thead><tr><th>文献</th><th>状态</th><th className="file-actions-heading">操作</th></tr></thead>
                      <tbody>
                        {visibleLinkedLiterature.map((literature) => {
                          const metadata = [
                            literature.firstAuthor,
                            literature.year?.toString() ?? "",
                            literature.journal,
                          ].filter(Boolean).join(" · ");
                          return (
                            <tr key={literature.id} onDoubleClick={() => literature.fileAvailable && openLinkedLiterature(literature)}>
                              <td>
                                <strong>{literature.title}</strong>
                                <small>{metadata || "文献信息待完善"}</small>
                              </td>
                              <td><span className={literature.fileAvailable ? "linked-literature-status is-ready" : "linked-literature-status"}>{literature.fileAvailable ? "PDF 可用" : "缺少 PDF"}</span></td>
                              <td className="file-actions-cell">
                                <div className="file-row-actions">
                                  <button className="file-action-button" data-tooltip="应用内阅读 PDF" aria-label={`阅读 ${literature.title}`} disabled={locked || !literature.fileAvailable} onClick={() => openLinkedLiterature(literature)}><BookOpen size={16} /></button>
                                  <button className="file-action-button" data-tooltip="打开 PDF 所在文件夹" aria-label={`定位 ${literature.title}`} disabled={locked || !literature.fileAvailable} onClick={() => void revealLinkedLiterature(literature)}><FolderOpen size={16} /></button>
                                  <button className="file-action-button file-action-button--danger" data-tooltip="取消项目关联" aria-label={`取消关联 ${literature.title}`} disabled={locked} onClick={() => void unlinkLiterature(literature)}><Unlink size={16} /></button>
                                </div>
                              </td>
                            </tr>
                          );
                        })}
                      </tbody>
                    </table>
                  </div>
                </section>
              ) : null}

              {visibleManagedFiles.length ? (
                <section className={category === "literature" ? "managed-file-section" : undefined}>
                  {category === "literature" ? (
                    <header className="managed-file-section__header">
                      <div>
                        <strong>历史项目内导入文件</strong>
                      </div>
                      <span>已加载 {visibleManagedFiles.length}/{fileTotal} 个</span>
                    </header>
                  ) : null}
                  <div className="table-wrap file-table-wrap">
                    <table className="file-table">
                      <thead><tr><th>文件名</th><th>版本</th><th className="file-actions-heading">操作</th></tr></thead>
                      <tbody>
                        {visibleManagedFiles.map((file) => (
                          <tr
                            key={file.id}
                            data-file-id={file.id}
                            className={`${selected?.id === file.id ? "selected" : ""}${file.id === focusFileId ? " search-context-focus" : ""}`.trim()}
                            onClick={() => setSelected(file)}
                            onContextMenu={(event) => openMoreMenu(event, file.id)}
                            onDoubleClick={(event) => {
                              if ((event.target as HTMLElement).closest("button")) return;
                              void openFile(file);
                            }}
                          >
                            <td><strong>{file.displayName}</strong></td>
                            <td>{file.versionCount}</td>
                            <td className="file-actions-cell">
                              <div className="file-row-actions">
                                <button className="file-action-button" data-tooltip="打开文件" aria-label={`打开 ${file.displayName}`} disabled={locked} onClick={(event) => rowAction(event, () => void openFile(file))}><FolderOpen size={16} /></button>
                                <div className="file-more-wrap">
                                  <button
                                    className="file-action-button"
                                    data-tooltip="更多操作"
                                    aria-label={`${file.displayName} 的更多操作`}
                                    aria-haspopup="menu"
                                    aria-expanded={moreFileId === file.id}
                                    disabled={locked}
                                    onClick={(event) => toggleMoreMenu(event, file.id)}
                                  >
                                    <MoreHorizontal size={17} />
                                  </button>
                                </div>
                              </div>
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                  {hasMoreFiles ? (
                    <div className="tab-toolbar">
                      <span>已加载 {visibleManagedFiles.length}/{fileTotal} 个文件</span>
                      <button
                        type="button"
                        className="button button--secondary"
                        disabled={locked || loadingMoreFiles}
                        onClick={() => void loadMoreFiles()}
                      >
                        {loadingMoreFiles ? "加载中…" : `继续加载 ${Math.min(FILE_PAGE_SIZE, fileTotal - visibleManagedFiles.length)} 个`}
                      </button>
                    </div>
                  ) : null}
                </section>
              ) : null}
            </>
          )}
          </div>
          <FileActionMenu
            anchor={moreMenuAnchor}
            point={moreMenuPoint}
            open={Boolean(moreFile)}
            onClose={closeMoreMenu}
            ariaLabel={moreFile ? `${moreFile.displayName} 的文件操作` : "文件操作"}
            items={managedFileMenuItems}
          />
          <FileActionMenu
            anchor={folderMenu?.anchor ?? null}
            point={folderMenu?.point ?? null}
            open={Boolean(folderMenu)}
            onClose={closeFolderMenu}
            ariaLabel={folderMenu ? `${folderMenu.folder.name} 的文件夹操作` : "文件夹操作"}
            items={folderMenuItems}
          />
          <FileActionMenu
            anchor={null}
            point={backgroundMenu}
            open={Boolean(backgroundMenu && backgroundMenuItems.length)}
            onClose={() => setBackgroundMenu(null)}
            ariaLabel="新建项目文件或文件夹"
            items={backgroundMenuItems}
          />
        </section>
        <aside className="file-detail">
          {selected ? (
            <>
              <h2>{selected.displayName}</h2>
              <dl>
                <div><dt>文件大小</dt><dd>{formatBytes(selected.sizeBytes)}</dd></div>
                <div><dt>修改时间</dt><dd>{formatBeijingDateTime(selected.modifiedAt)}</dd></div>
                <div><dt>版本数量</dt><dd>{selected.versionCount}</dd></div>
              </dl>
              <div className="file-detail__actions">
                <button className="button" disabled={locked} onClick={() => void openFile(selected)}>打开文件</button>
                <button className="button button--secondary" disabled={locked} onClick={() => beginRename(selected)}><Pencil size={16} />重命名</button>
                <button className="button button--secondary" disabled={locked} onClick={() => beginMove(selected)}><MoveRight size={16} />移动位置</button>
                <button className="button button--secondary" disabled={locked} onClick={() => void duplicateManagedFile(selected)}><Copy size={16} />复制为副本</button>
                <button className="button button--secondary" disabled={locked} onClick={() => void showHistory(selected)}><ListChecks size={16} />历史版本</button>
                <button className="button button--danger" disabled={locked} onClick={() => void deleteManagedFile(selected)}><Trash2 size={16} />删除到回收站</button>
              </div>
            </>
          ) : <EmptyState title="选择文件" />}
        </aside>
      </div>

      <Modal open={historyOpen} title={selected ? `${selected.displayName} · 历史版本` : "历史版本"} onClose={() => !busy && setHistoryOpen(false)}>
        <p className="version-retention-note">仅保留最近 3 个版本。</p>
        {!versions.length ? <EmptyState title="暂无历史版本" /> : <div className="version-list">{versions.map((version) => <article key={version.id}><div><strong>版本 {version.versionNo}</strong><span>{formatBeijingDateTime(version.createdAt)} · {formatBytes(version.sizeBytes)}</span><code>{version.hash.slice(0, 18)}…</code></div><button className="button button--secondary" disabled={busy} onClick={() => void restoreVersion(version)}>恢复此版本</button></article>)}</div>}
      </Modal>

      <Modal
        open={renameOpen}
        title={renameFile ? `重命名 · ${renameFile.displayName}` : "重命名文件"}
        onClose={() => !busy && setRenameOpen(false)}
        footer={<button className="button" disabled={busy || !renameBaseName.trim()} onClick={() => void renameManagedFile()}>{busy ? "保存中…" : "保存名称"}</button>}
      >
        <label className="field">
          <span>文件名称</span>
          <div className="rename-file-input">
            <input value={renameBaseName} onChange={(event) => setRenameBaseName(event.target.value)} autoFocus />
            {renameFile?.extension ? <span>.{renameFile.extension}</span> : null}
          </div>
          <small>扩展名保持不变。文件名不能包含 &lt; &gt; : &quot; / \ | ? *。</small>
        </label>
      </Modal>

      <Modal
        open={categoryEditorOpen}
        title={categoryEditorMode === "create" ? "新增文件分类" : `重命名分类 · ${editingCategory?.displayName ?? ""}`}
        onClose={() => !busy && setCategoryEditorOpen(false)}
        footer={(
          <button
            className="button"
            disabled={busy || !categoryDraftName.trim()}
            onClick={() => void saveCategory()}
          >
            {busy ? "保存中…" : categoryEditorMode === "create" ? "创建分类" : "保存名称"}
          </button>
        )}
      >
        <label className="field">
          <span>分类名称</span>
          <input
            value={categoryDraftName}
            maxLength={96}
            onChange={(event) => setCategoryDraftName(event.target.value)}
            autoFocus
          />
          <small>“文献资料”为系统固定分类，始终置顶且不可重命名或删除。</small>
        </label>
      </Modal>

      <Modal
        open={folderEditorOpen}
        title={folderEditorMode === "create" ? "新建文件夹" : `重命名 · ${editingFolder?.name ?? ""}`}
        onClose={() => {
          if (!busy) {
            setFolderEditorOpen(false);
            setFolderCreateParentId(null);
          }
        }}
        footer={<button className="button" disabled={busy || !folderName.trim()} onClick={() => void saveFolder()}>{busy ? "保存中…" : folderEditorMode === "create" ? "创建文件夹" : "保存名称"}</button>}
      >
        <label className="field">
          <span>文件夹名称</span>
          <input value={folderName} maxLength={96} onChange={(event) => setFolderName(event.target.value)} autoFocus />
          <small>支持中文名称；不能包含 &lt; &gt; : &quot; / \ | ? *，也不能使用 Windows 保留名称。</small>
        </label>
      </Modal>

      <Modal
        open={moveOpen}
        title={moveFile ? `移动 · ${moveFile.displayName}` : "移动文件"}
        onClose={() => !busy && setMoveOpen(false)}
        footer={(
          <button
            className="button"
            disabled={busy || !moveFile || (moveCategory === moveFile.category && moveFolderId === moveFile.folderId)}
            onClick={() => void moveManagedFile()}
          >
            {busy ? "移动中…" : "确认移动"}
          </button>
        )}
      >
        <div className="form-grid">
          <label className="field">
            <span>目标分类</span>
            <select
              value={moveCategory}
              onChange={(event) => {
                const next = event.target.value;
                setMoveCategory(next);
                setMoveFolderId(null);
                void loadMoveFolders(next);
              }}
            >
              {categories.map((item) => (
                <option
                  key={item.categoryKey}
                  value={item.categoryKey}
                  disabled={item.categoryKey === "literature" && moveFile?.category !== "literature"}
                >
                  {item.displayName}
                </option>
              ))}
            </select>
          </label>
          <label className="field">
            <span>目标文件夹</span>
            <select
              value={moveFolderId ?? ""}
              disabled={moveCategory === "literature"}
              onChange={(event) => setMoveFolderId(event.target.value || null)}
            >
              <option value="">分类根目录</option>
              {flattenProjectFolderOptions(moveFolders).map(({ folder, depth }) => (
                <option key={folder.id} value={folder.id}>
                  {"　".repeat(depth)}{folder.name}
                </option>
              ))}
            </select>
            {moveCategory === "literature" ? <small>文献使用知识库目录。</small> : null}
          </label>
        </div>
      </Modal>
    </div>
  );
}

function buildFolderChain<T extends { id: string; name: string; parentId: string | null }>(
  folderId: string | null,
  folders: T[],
): T[] {
  if (!folderId) return [];
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const chain: T[] = [];
  const visited = new Set<string>();
  let cursor: string | null = folderId;
  while (cursor && !visited.has(cursor)) {
    visited.add(cursor);
    const folder = byId.get(cursor);
    if (!folder) break;
    chain.unshift(folder);
    cursor = folder.parentId;
  }
  return chain;
}

function flattenProjectFolderOptions(folders: ProjectFileFolder[]) {
  const children = new Map<string | null, ProjectFileFolder[]>();
  for (const folder of folders) {
    const list = children.get(folder.parentId) ?? [];
    list.push(folder);
    children.set(folder.parentId, list);
  }
  for (const list of children.values()) {
    list.sort((left, right) => left.name.localeCompare(right.name, "zh-CN", { numeric: true, sensitivity: "base" }));
  }
  const output: Array<{ folder: ProjectFileFolder; depth: number }> = [];
  const visit = (parentId: string | null, depth: number, visited: Set<string>) => {
    for (const folder of children.get(parentId) ?? []) {
      if (visited.has(folder.id)) continue;
      const nextVisited = new Set(visited);
      nextVisited.add(folder.id);
      output.push({ folder, depth });
      visit(folder.id, depth + 1, nextVisited);
    }
  };
  visit(null, 0, new Set());
  return output;
}

function projectFolderPathLabel(folderId: string, folders: ProjectFileFolder[]) {
  const chain = buildFolderChain(folderId, folders);
  return chain.length ? chain.map((folder) => folder.name).join(" / ") : "分类根目录";
}

function filterLiteratureFoldersForProject(
  folders: LiteratureFolder[],
  items: ProjectLiteratureFile[],
) {
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const visibleIds = new Set<string>();

  for (const item of items) {
    let cursor = item.folderId;
    const visited = new Set<string>();
    while (cursor && !visited.has(cursor)) {
      visited.add(cursor);
      const folder = byId.get(cursor);
      if (!folder) break;
      visibleIds.add(folder.id);
      cursor = folder.parentId;
    }
  }

  return folders.filter((folder) => visibleIds.has(folder.id));
}

function buildLiteratureProjectFolderCounts(
  folders: LiteratureFolder[],
  items: ProjectLiteratureFile[],
) {
  const direct = new Map<string, number>();
  for (const item of items) {
    if (!item.folderId) continue;
    direct.set(item.folderId, (direct.get(item.folderId) ?? 0) + 1);
  }
  const children = new Map<string, string[]>();
  for (const folder of folders) {
    if (!folder.parentId) continue;
    const list = children.get(folder.parentId) ?? [];
    list.push(folder.id);
    children.set(folder.parentId, list);
  }
  const memo = new Map<string, number>();
  const count = (id: string, visiting: Set<string>): number => {
    const cached = memo.get(id);
    if (cached !== undefined) return cached;
    if (visiting.has(id)) return direct.get(id) ?? 0;
    const next = new Set(visiting);
    next.add(id);
    const total = (direct.get(id) ?? 0)
      + (children.get(id) ?? []).reduce((sum, childId) => sum + count(childId, next), 0);
    memo.set(id, total);
    return total;
  };
  for (const folder of folders) count(folder.id, new Set());
  return memo;
}

function fileBaseName(file: Pick<ManagedFile, "displayName" | "extension">) {
  if (!file.extension) return file.displayName;
  const suffix = `.${file.extension}`;
  return file.displayName.toLowerCase().endsWith(suffix.toLowerCase())
    ? file.displayName.slice(0, -suffix.length)
    : file.displayName;
}

function fileNameFromPath(path: string) {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}


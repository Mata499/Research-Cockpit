import { useEffect, useRef, useState } from "react";
import {
  Award,
  CheckCircle2,
  MoreHorizontal,
  PauseCircle,
  Pencil,
  PlayCircle,
  RotateCcw,
  Trash2,
  XCircle,
} from "lucide-react";
import { useLocation, useNavigate, useParams, useSearchParams } from "react-router";
import { ErrorNotice } from "../components/ErrorNotice";
import { FileActionMenu, type FileActionMenuItem } from "../components/FileActionMenu";
import { Modal } from "../components/Modal";
import { PageHeader } from "../components/PageHeader";
import { Skeleton } from "../components/Skeleton";
import { StatusBadge } from "../components/StatusBadge";
import { TextEditor, plainTextExcerpt } from "../components/TextEditor";
import { requestConfirm } from "../lib/confirm";
import {
  lifecycleActionFor,
  projectWorkspace,
  type LifecycleAction,
} from "../lib/projectWorkspace";
import { beijingToday } from "../lib/timezone";
import type { ProjectDetail } from "../types";
import { ExperimentsTab } from "./project-detail/ExperimentsTab";
import { FilesTab } from "./project-detail/FilesTab";
import { OverviewTab } from "./project-detail/OverviewTab";
import { TasksTab } from "./project-detail/TasksTab";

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

  const beginProjectEdit = () => {
    if (!project) return;
    setProjectForm({
      name: project.name,
      description: project.description,
      priority: project.priority,
      plannedEndDate: project.plannedEndDate?.slice(0, 10) ?? "",
    });
    setProjectEditOpen(true);
  };

  const closeProjectEdit = async () => {
    if (projectSaving) return;
    if (projectEditDirty) {
      const confirmed = await requestConfirm({
        title: "放弃修改？",
        message: "项目信息尚未保存，确定放弃修改吗？",
        confirmLabel: "放弃修改",
        cancelLabel: "继续编辑",
        danger: true,
      });
      if (!confirmed) return;
    }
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
    if (!project) return;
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
    if (!project) return;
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
    if (next === tab) return;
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
        onBack={() => navigate(-1)}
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
          {tab === "experiments" ? <ExperimentsTab projectId={project.id} preferredId={requestedExperimentId} /> : null}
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
        onClose={() => void closeProjectEdit()}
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

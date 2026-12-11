import { useEffect, useMemo, useState } from "react";
import { ChevronDown, ChevronUp, Plus, Settings2, Trash2 } from "lucide-react";
import { useNavigate } from "react-router";
import { ErrorNotice } from "../../components/ErrorNotice";
import { Modal } from "../../components/Modal";
import { ProgressBar } from "../../components/ProgressBar";
import { StatusBadge } from "../../components/StatusBadge";
import { TextView, plainTextExcerpt } from "../../components/TextEditor";
import { command } from "../../lib/backend";
import { confirmDelete, requestConfirm } from "../../lib/confirm";
import { projectWorkspace, type ProjectOverview } from "../../lib/projectWorkspace";
import { formatBeijingDateTime } from "../../lib/timezone";
import type {
  ProjectDetail,
  ProjectStageMigrationInput,
  ProjectStagesSaveInput,
} from "../../types";

type OverviewDestination = "tasks" | "experiments" | "files";

export interface OverviewTabProps {
  project: ProjectDetail;
  onNavigate: (destination: OverviewDestination) => void;
  onChanged: () => Promise<void>;
}

interface StageDraft {
  id: string | null;
  key: string;
  name: string;
  weight: number;
  taskCount: number;
}

const makeStageKey = () => `stage-${globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random()}`}`;

interface LinkedZoteroSummary {
  key: string;
  title: string;
  authors: string;
  date: string;
}

export function OverviewTab({ project, onNavigate, onChanged }: OverviewTabProps) {
  const navigate = useNavigate();
  const [summary, setSummary] = useState<ProjectOverview | null>(null);
  const [linkedZotero, setLinkedZotero] = useState<LinkedZoteroSummary[]>([]);
  const [error, setError] = useState("");
  const [stageManagerOpen, setStageManagerOpen] = useState(false);
  const [stageDrafts, setStageDrafts] = useState<StageDraft[]>([]);
  const [stageMigrations, setStageMigrations] = useState<ProjectStageMigrationInput[]>([]);
  const [stageSaving, setStageSaving] = useState(false);
  const [stageError, setStageError] = useState("");
  const [pendingStageDelete, setPendingStageDelete] = useState<{
    stage: StageDraft;
    targetKey: string;
  } | null>(null);
  const canManageStages = project.status === "active" || project.status === "paused";

  useEffect(() => {
    let cancelled = false;
    setError("");
    void projectWorkspace.loadOverview(project.id)
      .then((value) => {
        if (!cancelled) setSummary(value);
      })
      .catch((cause) => {
        if (!cancelled) setError(cause instanceof Error ? cause.message : String(cause));
      });
    void command<LinkedZoteroSummary[]>("zotero_project_items", { projectId: project.id })
      .then((items) => {
        if (!cancelled && Array.isArray(items)) setLinkedZotero(items);
      })
      .catch(() => {
        if (!cancelled) setLinkedZotero([]);
      });
    return () => { cancelled = true; };
  }, [project.id]);

  const openStageManager = () => {
    setStageDrafts(project.stages.map((stage) => ({
      id: stage.id,
      key: stage.id,
      name: stage.name,
      weight: stage.weight,
      taskCount: stage.taskCount,
    })));
    setStageMigrations([]);
    setStageError("");
    setPendingStageDelete(null);
    setStageManagerOpen(true);
  };

  const stageManagerDirty = useMemo(() => {
    if (!stageManagerOpen || stageDrafts.length !== project.stages.length) return stageManagerOpen;
    return stageDrafts.some((draft, index) => {
      const original = project.stages[index];
      return !original
        || draft.id !== original.id
        || draft.name !== original.name
        || Math.abs(draft.weight - original.weight) > 0.0001;
    });
  }, [project.stages, stageDrafts, stageManagerOpen]);

  const closeStageManager = async () => {
    if (stageSaving) return;
    if (stageManagerDirty) {
      const confirmed = await requestConfirm({
        title: "放弃阶段修改",
        message: "项目阶段尚未保存，确定放弃本次修改吗？",
        confirmLabel: "放弃修改",
        danger: true,
      });
      if (!confirmed) return;
    }
    setStageManagerOpen(false);
    setPendingStageDelete(null);
  };

  const moveStage = (index: number, direction: -1 | 1) => {
    const target = index + direction;
    if (target < 0 || target >= stageDrafts.length) return;
    setStageDrafts((current) => {
      const next = [...current];
      [next[index], next[target]] = [next[target], next[index]];
      return next;
    });
  };

  const removeStageDraft = (stage: StageDraft) => {
    setStageDrafts((current) => current.filter((item) => item.key !== stage.key));
  };

  const requestStageDelete = async (stage: StageDraft) => {
    setStageError("");
    if (stageDrafts.length <= 1) {
      setStageError("项目至少需要保留一个阶段。");
      return;
    }
    if (stageMigrations.some((migration) => migration.toStageKey === stage.key)) {
      setStageError("该阶段已被用作其他任务的迁移目标，请先删除或调整相关迁移计划。");
      return;
    }
    if (stage.id && stage.taskCount > 0) {
      const fallback = stageDrafts.find((item) => item.key !== stage.key);
      setPendingStageDelete({ stage, targetKey: fallback?.key ?? "" });
      return;
    }
    const confirmed = await confirmDelete(`确定删除阶段“${stage.name || "未命名阶段"}”吗？`);
    if (confirmed) removeStageDraft(stage);
  };

  const confirmStageDelete = () => {
    const pendingDelete = pendingStageDelete;
    const fromStageId = pendingDelete?.stage.id;
    const toStageKey = pendingDelete?.targetKey.trim();

    if (!pendingDelete || !fromStageId || !toStageKey) return;
    if (pendingDelete.stage.key === toStageKey) {
      setStageError("任务不能迁移到即将删除的阶段。");
      return;
    }
    if (!stageDrafts.some((stage) => stage.key === toStageKey)) {
      setStageError("任务迁移目标已经不存在，请重新选择。");
      return;
    }

    setStageMigrations((current) => [
      ...current.filter((item) => item.fromStageId !== fromStageId),
      { fromStageId, toStageKey },
    ]);
    removeStageDraft(pendingDelete.stage);
    setPendingStageDelete(null);
  };

  const saveStages = async () => {
    const names = stageDrafts.map((stage) => stage.name.trim());
    if (!stageDrafts.length) {
      setStageError("项目至少需要保留一个阶段。");
      return;
    }
    if (names.some((name) => !name)) {
      setStageError("阶段名称不能为空。");
      return;
    }
    if (new Set(names.map((name) => name.toLocaleLowerCase())).size !== names.length) {
      setStageError("同一项目中的阶段名称不能重复。");
      return;
    }
    if (stageDrafts.some((stage) => !Number.isFinite(stage.weight) || stage.weight <= 0)) {
      setStageError("阶段权重必须是大于 0 的有效数字。");
      return;
    }

    setStageSaving(true);
    setStageError("");
    try {
      const input: ProjectStagesSaveInput = {
        projectId: project.id,
        stages: stageDrafts.map((stage) => ({
          id: stage.id,
          key: stage.key,
          name: stage.name.trim(),
          weight: stage.weight,
        })),
        migrations: stageMigrations,
      };
      await projectWorkspace.saveStages(input);
      setStageManagerOpen(false);
      setPendingStageDelete(null);
      await onChanged();
    } catch (cause) {
      setStageError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setStageSaving(false);
    }
  };

  const rawWeightTotal = stageDrafts.reduce(
    (sum, stage) => sum + (Number.isFinite(stage.weight) ? stage.weight : 0),
    0,
  );

  return (
    <div className="project-overview-tab">
      {error ? <ErrorNotice message={error} /> : null}
      <section className="paper-panel span-2 project-overview-description">
        <header><h2>项目简介</h2></header>
        {project.description.trim() ? <TextView source={project.description} /> : <p className="muted-text">暂无项目简介</p>}
      </section>
      <section className="paper-panel span-2">
        <header className="stage-progress-header">
          <div>
            <h2>阶段进度</h2>
            <span>{project.stages.length} 个阶段 · 按任务状态自动计算</span>
          </div>
          <button
            className="button button--secondary"
            type="button"
            disabled={!canManageStages}
            title={canManageStages ? "管理项目阶段" : "请先重新打开或恢复项目"}
            onClick={openStageManager}
          >
            <Settings2 size={16} />管理阶段
          </button>
        </header>
        <div className="stage-progress-list">
          {project.stages.map((stage) => (
            <div key={stage.id}>
              <ProgressBar value={stage.progress} label={`${stage.position + 1}. ${stage.name}`} />
              <span>权重 {stage.weight.toFixed(1)}% · {stage.taskCount} 项任务</span>
            </div>
          ))}
        </div>
      </section>
      <section className="paper-panel">
        <header><h2>近期任务</h2><button className="text-link" onClick={() => onNavigate("tasks")}>查看全部</button></header>
        {summary?.tasks.length ? summary.tasks.map((task) => (
          <article className="summary-row" key={task.id}>
            <div><strong>{task.title}</strong><span>{task.stageName ?? "未分配阶段"}</span></div>
            <StatusBadge status={task.status} />
          </article>
        )) : <p className="muted-text">暂无任务。</p>}
      </section>
      <section className="paper-panel">
        <header><h2>实验摘要</h2><button className="text-link" onClick={() => onNavigate("experiments")}>进入实验</button></header>
        {summary?.experiments.length ? summary.experiments.map((item) => (
          <article className="summary-block" key={item.id}>
            <strong>{item.title}</strong>
            <span>{item.experimentDate ?? "未设置日期"}</span>
            <p>{plainTextExcerpt(item.contentText) || "暂无实验记录"}</p>
          </article>
        )) : <p className="muted-text">暂无实验记录。</p>}
      </section>
      <section className="paper-panel">
        <header><h2>最新文件</h2><button className="text-link" onClick={() => onNavigate("files")}>查看文件</button></header>
        {summary?.files.length ? summary.files.map((file) => (
          <article className="summary-row" key={file.id}>
            <div><strong>{file.displayName}</strong><span>{formatBeijingDateTime(file.modifiedAt)}</span></div>
            <span>{file.extension || "文件"}</span>
          </article>
        )) : <p className="muted-text">暂无项目文件。</p>}
      </section>
      <section className="paper-panel">
        <header><h2>关联 Zotero 文献</h2><button className="text-link" onClick={() => onNavigate("files")}>管理文献</button></header>
        {linkedZotero.length ? linkedZotero.slice(0, 6).map((item) => (
          <button
            type="button"
            className="summary-row summary-row--link"
            key={item.key}
            onClick={() => navigate(`/knowledge?item=${encodeURIComponent(item.key)}`)}
          >
            <div>
              <strong>{item.title || "未命名条目"}</strong>
              <span>{[item.authors, item.date].filter(Boolean).join(" · ") || "Zotero 文献"}</span>
            </div>
            <span>详情 →</span>
          </button>
        )) : <p className="muted-text">暂未关联 Zotero 文献。</p>}
      </section>

      <Modal
        open={stageManagerOpen}
        title="管理项目阶段"
        onClose={() => void closeStageManager()}
        footer={(
          <>
            <button className="button button--secondary" type="button" disabled={stageSaving} onClick={() => void closeStageManager()}>取消</button>
            <button className="button" type="button" disabled={stageSaving || !stageDrafts.length} onClick={() => void saveStages()}>
              {stageSaving ? "保存中…" : "保存阶段"}
            </button>
          </>
        )}
      >
        <div className="stage-manager">
          <div className="stage-manager-intro">
            <p>阶段权重保存时自动归一化为 100%。</p>
            <strong>当前输入总权重：{rawWeightTotal.toFixed(1)}</strong>
          </div>
          <div className="stage-manager-list">
            {stageDrafts.map((stage, index) => (
              <div className="stage-manager-row" key={stage.key}>
                <span className="stage-manager-index">{index + 1}</span>
                <label className="field stage-manager-name">
                  <span>阶段名称</span>
                  <input
                    value={stage.name}
                    maxLength={120}
                    onChange={(event) => setStageDrafts((current) => current.map((item) => (
                      item.key === stage.key ? { ...item, name: event.target.value } : item
                    )))}
                  />
                </label>
                <label className="field stage-manager-weight">
                  <span>相对权重</span>
                  <input
                    type="number"
                    min={0.1}
                    step={0.1}
                    value={stage.weight}
                    onChange={(event) => setStageDrafts((current) => current.map((item) => (
                      item.key === stage.key ? { ...item, weight: Number(event.target.value) } : item
                    )))}
                  />
                </label>
                <div className="stage-manager-meta">
                  <span>{stage.taskCount} 项任务</span>
                  <span>{stage.id ? "已有阶段" : "新增阶段"}</span>
                </div>
                <div className="stage-manager-actions">
                  <button className="icon-button" type="button" title="上移" disabled={index === 0} onClick={() => moveStage(index, -1)}><ChevronUp size={16} /></button>
                  <button className="icon-button" type="button" title="下移" disabled={index === stageDrafts.length - 1} onClick={() => moveStage(index, 1)}><ChevronDown size={16} /></button>
                  <button className="icon-button icon-button--danger" type="button" title="删除阶段" onClick={() => void requestStageDelete(stage)}><Trash2 size={16} /></button>
                </div>
              </div>
            ))}
          </div>
          <button
            className="button button--secondary stage-manager-add"
            type="button"
            onClick={() => setStageDrafts((current) => [
              ...current,
              { id: null, key: makeStageKey(), name: "", weight: 1, taskCount: 0 },
            ])}
          >
            <Plus size={16} />新增阶段
          </button>
          {stageMigrations.length ? (
            <div className="stage-migration-summary">
              <strong>保存时将执行的任务迁移</strong>
              {stageMigrations.map((migration) => {
                const source = project.stages.find((stage) => stage.id === migration.fromStageId);
                return (
                  <label className="stage-migration-row" key={migration.fromStageId}>
                    <span>{source?.name ?? "已删除阶段"}</span>
                    <span aria-hidden="true">→</span>
                    <select
                      aria-label={`调整${source?.name ?? "已删除阶段"}的任务迁移目标`}
                      value={migration.toStageKey}
                      onChange={(event) => setStageMigrations((current) => current.map((item) => (
                        item.fromStageId === migration.fromStageId
                          ? { ...item, toStageKey: event.target.value }
                          : item
                      )))}
                    >
                      {stageDrafts.map((stage) => (
                        <option key={stage.key} value={stage.key}>{stage.name || "未命名阶段"}</option>
                      ))}
                    </select>
                  </label>
                );
              })}
            </div>
          ) : null}
          {stageError ? <p className="inline-error" role="alert">{stageError}</p> : null}
        </div>
      </Modal>

      <Modal
        open={Boolean(pendingStageDelete)}
        title="迁移阶段中的任务"
        onClose={() => setPendingStageDelete(null)}
        footer={(
          <>
            <button className="button button--secondary" type="button" onClick={() => setPendingStageDelete(null)}>取消</button>
            <button className="button button--danger" type="button" disabled={!pendingStageDelete?.targetKey} onClick={confirmStageDelete}>迁移并删除阶段</button>
          </>
        )}
      >
        <div className="stage-delete-migration">
          <p>阶段“<strong>{pendingStageDelete?.stage.name}</strong>”中有 {pendingStageDelete?.stage.taskCount ?? 0} 项任务。删除前必须选择迁移目标。</p>
          <label className="field">
            <span>任务迁移到</span>
            <select
              value={pendingStageDelete?.targetKey ?? ""}
              onChange={(event) => setPendingStageDelete((current) => current ? { ...current, targetKey: event.target.value } : current)}
            >
              {stageDrafts.filter((stage) => stage.key !== pendingStageDelete?.stage.key).map((stage) => (
                <option key={stage.key} value={stage.key}>{stage.name || "未命名阶段"}</option>
              ))}
            </select>
          </label>
          <p className="field-help">仅更新任务所属阶段。</p>
        </div>
      </Modal>
    </div>
  );
}

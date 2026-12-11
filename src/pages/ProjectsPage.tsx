import { useEffect, useRef, useState } from "react";
import { Grid2X2, List, Plus, Search } from "lucide-react";
import { Link } from "react-router";
import { EmptyState } from "../components/EmptyState";
import { ErrorNotice } from "../components/ErrorNotice";
import { TextEditor, plainTextExcerpt } from "../components/TextEditor";
import { Modal } from "../components/Modal";
import { PageHeader } from "../components/PageHeader";
import { ProgressBar } from "../components/ProgressBar";
import { Skeleton } from "../components/Skeleton";
import { StatusBadge } from "../components/StatusBadge";
import { command } from "../lib/backend";
import { confirmDelete } from "../lib/confirm";
import type { CursorPage, ProjectSummary } from "../types";

interface ProjectForm {
  name: string;
  description: string;
  priority: number;
  plannedEndDate: string;
}

const initialForm: ProjectForm = {
  name: "",
  description: "",
  priority: 3,
  plannedEndDate: "",
};

interface StageDraft {
  id: string;
  name: string;
  weight: string;
}

let stageDraftSequence = 0;

const stageDraft = (name: string, weight: number): StageDraft => {
  stageDraftSequence += 1;
  return {
    id: `stage-draft-${stageDraftSequence}`,
    name,
    weight: String(weight),
  };
};

const defaultStages = (): StageDraft[] => [
  stageDraft("文献调研", 25),
  stageDraft("方案设计", 25),
  stageDraft("实验数据采集与处理", 25),
  stageDraft("成果文件", 25),
];

export function ProjectsPage() {
  const [data, setData] = useState<CursorPage<ProjectSummary> | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [view, setView] = useState<"grid" | "list">("grid");
  const [query, setQuery] = useState("");
  const [status, setStatus] = useState("");
  const [blockedOnly, setBlockedOnly] = useState(false);
  const [page, setPage] = useState(0);
  const [open, setOpen] = useState(false);
  const [step, setStep] = useState(1);
  const [form, setForm] = useState<ProjectForm>(initialForm);
  const [stages, setStages] = useState<StageDraft[]>(defaultStages);
  const [saving, setSaving] = useState(false);
  const [createError, setCreateError] = useState("");
  const loadRequestRef = useRef(0);
  const mountedRef = useRef(true);

  const load = async () => {
    if (!mountedRef.current) return;
    const requestId = ++loadRequestRef.current;
    setLoading(true);
    setError("");
    try {
      const result = await command<CursorPage<ProjectSummary>>("projects_list", {
        args: {
          offset: page * 24,
          limit: 24,
          query: query.trim() || null,
          status: status || null,
          blockedOnly,
          stage: null,
          priority: null,
          endBefore: null,
        },
      });
      if (mountedRef.current && requestId === loadRequestRef.current) {
        setData(result);
      }
    } catch (cause) {
      if (mountedRef.current && requestId === loadRequestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (mountedRef.current && requestId === loadRequestRef.current) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      loadRequestRef.current += 1;
    };
  }, []);

  useEffect(() => {
    loadRequestRef.current += 1;
    const timer = window.setTimeout(() => void load(), 180);
    return () => window.clearTimeout(timer);
  }, [page, query, status, blockedOnly]); // eslint-disable-line react-hooks/exhaustive-deps

  const closeCreate = () => {
    if (saving) return;
    setOpen(false);
    setStep(1);
    setForm(initialForm);
    setStages(defaultStages());
    setCreateError("");
  };

  const create = async () => {
    const namedStages = stages.filter((stage) => stage.name.trim().length > 0);
    if (!namedStages.length) {
      setCreateError("请至少保留一个项目阶段。");
      return;
    }
    const validStages = namedStages.map((stage, position) => ({
      name: stage.name.trim(),
      weight: Number.parseFloat(stage.weight),
      position,
    }));
    if (validStages.some((stage) => !Number.isFinite(stage.weight) || stage.weight < 0.1)) {
      setCreateError("阶段权重必须是大于或等于 0.1 的数字。");
      return;
    }

    setSaving(true);
    setCreateError("");
    try {
      await command("project_create", {
        input: {
          name: form.name.trim(),
          description: form.description,
          priority: form.priority,
          plannedEndDate: form.plannedEndDate || null,
          stages: validStages,
        },
      });
      if (!mountedRef.current) return;
      setOpen(false);
      setStep(1);
      setForm(initialForm);
      setStages(defaultStages());
      await load();
    } catch (cause) {
      if (mountedRef.current) {
        setCreateError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (mountedRef.current) setSaving(false);
    }
  };

  return (
    <div className="page workspace-page projects-page">
      <PageHeader
        title="科研项目"
        actions={(
          <button className="button" onClick={() => setOpen(true)}>
            <Plus size={16} />新建项目
          </button>
        )}
      />
      {error ? <ErrorNotice message={error} onRetry={() => void load()} /> : null}
      <div className="toolbar-row">
        <label className="filter-search">
          <Search size={16} />
          <input
            value={query}
            onChange={(event) => {
              setPage(0);
              setQuery(event.target.value);
            }}
            placeholder="搜索项目"
          />
        </label>
        <select
          value={status}
          onChange={(event) => {
            setPage(0);
            setStatus(event.target.value);
          }}
        >
          <option value="">全部状态</option>
          <option value="active">进行中</option>
          <option value="paused">已暂停</option>
          <option value="completed">已完成</option>
          <option value="cancelled">已取消</option>
        </select>
        <label className="checkbox-filter">
          <input
            type="checkbox"
            checked={blockedOnly}
            onChange={(event) => {
              setPage(0);
              setBlockedOnly(event.target.checked);
            }}
          />
          仅看阻塞
        </label>
        <div className="segmented">
          <button className={view === "grid" ? "active" : ""} data-tooltip="卡片视图" onClick={() => setView("grid")} aria-label="卡片视图">
            <Grid2X2 size={16} />
          </button>
          <button className={view === "list" ? "active" : ""} data-tooltip="列表视图" onClick={() => setView("list")} aria-label="列表视图">
            <List size={16} />
          </button>
        </div>
      </div>

      <div className="workspace-scroll projects-results-scroll">
      {loading ? (
        <Skeleton lines={10} />
      ) : !data?.items.length ? (
        <EmptyState
          title="暂无科研项目"
          action={<button className="button" onClick={() => setOpen(true)}>新建项目</button>}
        />
      ) : (
        <>
          <div className={view === "grid" ? "project-grid" : "project-list"}>
            {data.items.map((project) => (
              <Link to={`/projects/${project.id}`} className="project-card" key={project.id}>
                <div className="project-card__heading">
                  <div>
                    <h2>{project.name}</h2>
                    <p>{plainTextExcerpt(project.description) || "暂无项目简介"}</p>
                  </div>
                  <StatusBadge status={project.status === "active" && project.blockedCount > 0 ? "blocked" : project.status} />
                </div>
                <div className="project-card__meta">
                  <span>当前阶段：{project.currentStage ?? "未开始"}</span>
                  <span>计划结束：{project.plannedEndDate?.slice(0, 10) ?? "未设置"}</span>
                  <span>最近截止：{project.nearestDeadline?.slice(0, 10) ?? "未设置"}</span>
                  <span>阻塞任务：{project.blockedCount}</span>
                </div>
                <ProgressBar value={project.progress} label="总体进度" />
              </Link>
            ))}
          </div>
          {data.total > 24 ? (
            <div className="pagination">
              <button className="button button--secondary" disabled={page === 0} onClick={() => setPage((value) => value - 1)}>上一页</button>
              <span>{page + 1} / {Math.max(1, Math.ceil(data.total / 24))}</span>
              <button className="button button--secondary" disabled={(page + 1) * 24 >= data.total} onClick={() => setPage((value) => value + 1)}>下一页</button>
            </div>
          ) : null}
        </>
      )}
      </div>

      <Modal
        open={open}
        title={step === 1 ? "新建科研项目 · 基本信息" : "新建科研项目 · 阶段与权重"}
        onClose={closeCreate}
        footer={(
          <div className="modal-actions">
            {step === 2 ? <button className="button button--secondary" onClick={() => setStep(1)}>上一步</button> : null}
            <button
              className="button"
              disabled={saving || !form.name.trim()}
              onClick={() => step === 1 ? setStep(2) : void create()}
            >
              {saving ? "创建中…" : step === 1 ? "下一步" : "创建项目"}
            </button>
          </div>
        )}
      >
        {createError ? <ErrorNotice message={createError} /> : null}
        {step === 1 ? (
          <div className="form-grid">
            <label className="field field--full">
              <span>项目名称</span>
              <input value={form.name} onChange={(event) => setForm({ ...form, name: event.target.value })} autoFocus />
            </label>
            <div className="field field--full">
              <span>项目简介</span>
              <TextEditor
                value={form.description}
                onChange={(description) => setForm({ ...form, description })}
                placeholder="输入项目背景、用途或预期成果…"
                rows={7}
              />
            </div>
            <label className="field">
              <span>项目优先级</span>
              <select value={form.priority} onChange={(event) => setForm({ ...form, priority: Number(event.target.value) })}>
                <option value={1}>低</option>
                <option value={3}>中</option>
                <option value={5}>高</option>
              </select>
            </label>
            <label className="field">
              <span>计划结束日期（选填）</span>
              <input type="date" value={form.plannedEndDate} onChange={(event) => setForm({ ...form, plannedEndDate: event.target.value })} />
            </label>
          </div>
        ) : (
          <div className="stage-editor">
            <p>权重总和不为 100% 时，系统会自动按比例归一化。</p>
            {stages.map((stage, index) => (
              <div key={stage.id}>
                <input
                  value={stage.name}
                  onChange={(event) => setStages((items) => items.map((item) => item.id === stage.id ? { ...item, name: event.target.value } : item))}
                />
                <input
                  type="number"
                  min={0.1}
                  step={0.1}
                  value={stage.weight}
                  onChange={(event) => setStages((items) => items.map((item) => item.id === stage.id ? { ...item, weight: event.target.value } : item))}
                />
                <span>%</span>
                <button type="button" className="text-button danger" onClick={() => void (async () => {
                  if (!(await confirmDelete(`确定删除阶段“${stage.name || `阶段 ${index + 1}`}”吗？`))) return;
                  setStages((items) => items.filter((item) => item.id !== stage.id));
                })()}>删除</button>
              </div>
            ))}
            <button type="button" className="button button--secondary" onClick={() => setStages((items) => [...items, stageDraft("新阶段", 5)])}>添加阶段</button>
          </div>
        )}
      </Modal>
    </div>
  );
}

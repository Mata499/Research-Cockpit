import { useEffect, useRef, useState } from "react";
import { FilePlus2, Paperclip, Plus, Unlink, Upload, X } from "lucide-react";
import { open } from "@tauri-apps/plugin-dialog";
import { EmptyState } from "../../components/EmptyState";
import { ErrorNotice } from "../../components/ErrorNotice";
import { FileDropOverlay } from "../../components/FileBrowserParts";
import { InlineAutosaveField } from "../../components/InlineAutosaveField";
import { Modal } from "../../components/Modal";
import { TextEditor } from "../../components/TextEditor";
import { useFileDropZone } from "../../hooks/useFileDropZone";
import { requestConfirm } from "../../lib/confirm";
import { formatBytes } from "../../lib/format";
import { selectDroppedFilePaths } from "../../lib/pdfDrop";
import { projectExperiments } from "../../lib/projectExperiments";
import { formatBeijingDateTime } from "../../lib/timezone";
import type { ExperimentItem, ManagedFile } from "../../types";

function fileNameFromPath(path: string) {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

export function ExperimentsTab({
  projectId,
  preferredId,
}: {
  projectId: string;
  preferredId?: string;
}) {
  const [items, setItems] = useState<ExperimentItem[]>([]);
  const [selected, setSelected] = useState<ExperimentItem | null>(null);
  const [attachments, setAttachments] = useState<ManagedFile[]>([]);
  const [newOpen, setNewOpen] = useState(false);
  const [newTitle, setNewTitle] = useState("");
  const [newContent, setNewContent] = useState("");
  const [newPaths, setNewPaths] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const attachmentsRequestRef = useRef(0);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const load = async (targetPreferredId?: string) => {
    const result = await projectExperiments.loadExperiments(projectId);
    setItems(result);
    setSelected((current) => result.find((item) => item.id === (targetPreferredId ?? current?.id)) ?? result[0] ?? null);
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
    void loadAttachments(selected.id).catch((cause) => setError(cause instanceof Error ? cause.message : String(cause)));
  }, [selected?.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const chooseFiles = async (setter: (paths: string[]) => void) => {
    const paths = await open({ multiple: true, directory: false, title: "选择实验相关文件" });
    if (!paths) return;
    setter(Array.isArray(paths) ? paths : [paths]);
  };

  const resolveConflictMode = async (paths: string[]) => {
    const conflicts = await projectExperiments.findAttachmentConflicts(projectId, paths);
    if (!conflicts.length) return "replace" as const;
    const preview = conflicts.slice(0, 5).join("\n");
    const replace = await requestConfirm({
      title: "检测到同名实验文件",
      message: `${preview}\n\n替换原文件，还是改为保留两份？`,
      confirmLabel: "替换原文件",
      cancelLabel: "保留两份 / 取消",
    });
    if (replace) return "replace" as const;
    const keepBoth = await requestConfirm({
      title: "保留两份同名文件",
      message: "是否自动重命名新文件并保留两份？取消将终止本次上传。",
      confirmLabel: "自动重命名并保留",
      cancelLabel: "终止上传",
    });
    if (keepBoth) return "keep_both" as const;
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

  const [dragActive] = useFileDropZone({
    canActivate: (newOpen || Boolean(selected)) && !busy,
    onDrop: (paths) => {
      if (busy || (!newOpen && !selected)) return;
      const selection = selectDroppedFilePaths(paths);
      if (!selection.paths.length) return;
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
        .finally(() => {
          if (mountedRef.current) setBusy(false);
        });
    },
    onError: setError,
  });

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
    if (!selected) return;
    const confirmed = await requestConfirm({
      title: "移除实验附件关联",
      message: `从当前实验中移除“${file.displayName}”的关联吗？文件仍会保留在项目的“实验数据”分类中。`,
      confirmLabel: "移除关联",
      danger: true,
    });
    if (!confirmed) return;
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

  const closeNewExperiment = async () => {
    if (busy) return;
    const hasDraft = newTitle.trim() || newContent.trim() || newPaths.length > 0;
    if (hasDraft) {
      const confirmed = await requestConfirm({
        title: "放弃新建实验？",
        message: "新实验记录尚未创建，确定放弃当前内容吗？",
        confirmLabel: "放弃并关闭",
        cancelLabel: "继续编辑",
        danger: true,
      });
      if (!confirmed) return;
    }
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
          <div className="split-list__header">
            <h2>实验记录</h2>
            <button className="icon-button" data-tooltip="新建实验" onClick={() => setNewOpen(true)} aria-label="新建实验">
              <Plus size={17} />
            </button>
          </div>
          <div className="split-list__scroll">
            {items.map((item) => (
              <button
                key={item.id}
                className={`${selected?.id === item.id ? "active" : ""}${item.id === preferredId ? " search-context-focus" : ""}`.trim()}
                onClick={() => selectExperiment(item)}
              >
                <strong>{item.title}</strong>
                <span>{item.experimentDate ?? "未设置日期"}</span>
              </button>
            ))}
          </div>
        </aside>
        <section className={`split-detail experiment-drop-target${dragActive ? " is-dragging" : ""}`}>
          <FileDropOverlay
            active={dragActive}
            className="experiment-drop-overlay"
            title="松开鼠标，批量添加实验相关文件"
            iconSize={36}
          />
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
                  <button className="button button--secondary" disabled={busy} onClick={() => void uploadToSelected()}>
                    <Upload size={16} />上传文件
                  </button>
                </header>
                {!attachments.length ? <EmptyState title="暂无相关文件" /> : (
                  <div className="experiment-file-list">
                    {attachments.map((file) => (
                      <article key={file.id}>
                        <button className="experiment-file-main" onClick={() => void openAttachment(file)}>
                          <Paperclip size={16} />
                          <span>
                            <strong>{file.displayName}</strong>
                            <small>{formatBytes(file.sizeBytes)} · {formatBeijingDateTime(file.modifiedAt)}</small>
                          </span>
                        </button>
                        <button
                          className="icon-button danger"
                          data-tooltip="移除文件关联"
                          onClick={() => void unlinkAttachment(file)}
                          aria-label="移除文件关联"
                        >
                          <Unlink size={16} />
                        </button>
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
        onClose={() => void closeNewExperiment()}
        footer={<button className="button" disabled={busy || !newTitle.trim()} onClick={() => void create()}>{busy ? "创建中…" : "创建实验"}</button>}
      >
        <div className="form-grid">
          <label className="field field--full">
            <span>实验名称</span>
            <input value={newTitle} onChange={(event) => setNewTitle(event.target.value)} autoFocus />
          </label>
          <div className="field field--full">
            <span>实验记录</span>
            <TextEditor value={newContent} onChange={setNewContent} placeholder="输入实验内容，可创建后继续编辑…" rows={10} />
          </div>
          <div className="field field--full">
            <span>相关文件（选填）</span>
            <button type="button" className="button button--secondary file-picker-button" onClick={() => void chooseFiles(setNewPaths)}>
              <FilePlus2 size={16} />选择文件
            </button>
            {newPaths.length ? (
              <div className="pending-file-list">
                {newPaths.map((path) => (
                  <span key={path}>
                    {fileNameFromPath(path)}
                    <button
                      type="button"
                      data-tooltip="移除待上传文件"
                      aria-label={`移除 ${fileNameFromPath(path)}`}
                      onClick={() => setNewPaths((current) => current.filter((item) => item !== path))}
                    >
                      <X size={13} />
                    </button>
                  </span>
                ))}
              </div>
            ) : null}
          </div>
        </div>
      </Modal>
    </div>
  );
}

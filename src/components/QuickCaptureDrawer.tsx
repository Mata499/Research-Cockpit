import { useCallback, useState } from "react";
import { command } from "../lib/backend";
import { requestConfirm } from "../lib/confirm";
import { Drawer } from "./Drawer";
import { TextEditor } from "./TextEditor";

export const quickCaptureCategories = [
  ["inspiration", "临时灵感"],
  ["advisor", "导师交办"],
  ["literature", "待读文献"],
  ["experiment", "实验想法"],
  ["code", "代码问题"],
] as const;

export function QuickCaptureDrawer({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [content, setContent] = useState("");
  const [category, setCategory] = useState<(typeof quickCaptureCategories)[number][0]>("inspiration");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  const requestClose = useCallback(async () => {
    if (saving) return;
    if (content.trim()) {
      const confirmed = await requestConfirm({
        title: "放弃快速记录？",
        message: "当前快速记录尚未保存，关闭后本次输入将丢失。",
        confirmLabel: "放弃并关闭",
        cancelLabel: "继续编辑",
        danger: true,
      });
      if (!confirmed) return;
    }
    // The confirm dialog says the draft will be discarded, so actually discard it.
    setContent("");
    setCategory("inspiration");
    setError("");
    onClose();
  }, [content, onClose, saving]);

  const save = async () => {
    if (!content.trim()) return;
    setSaving(true);
    setError("");
    try {
      await command("quick_capture_create", { input: { content: content.trim(), category } });
      setContent("");
      setCategory("inspiration");
      window.dispatchEvent(new CustomEvent("quick-capture-changed"));
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Drawer
      open={open}
      title="快速记录"
      onClose={() => void requestClose()}
      footer={(
        <div className="modal-actions">
          <button className="button button--secondary" disabled={saving} onClick={() => void requestClose()}>取消</button>
          <button className="button" disabled={!content.trim() || saving} onClick={() => void save()}>{saving ? "保存中…" : "保存记录"}</button>
        </div>
      )}
    >
      {error ? <div className="error-notice" role="alert"><div><strong>保存失败</strong><p>{error}</p></div></div> : null}
      <div className="field field--full">
        <span>先把想法写下来</span>
        <TextEditor
          value={content}
          onChange={setContent}
          placeholder="输入此刻的想法、问题或待办…"
          rows={12}
          autoFocus
        />
      </div>
      <label className="field field--full">
        <span>分类</span>
        <select value={category} onChange={(event) => setCategory(event.target.value as typeof category)}>
          {quickCaptureCategories.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
        </select>
      </label>
    </Drawer>
  );
}

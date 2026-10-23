import {
  useEffect,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
} from "react";
import { TextView } from "./TextEditor";

interface InlineAutosaveFieldProps {
  value: string;
  onSave: (value: string) => Promise<void> | void;
  multiline?: boolean;
  rows?: number;
  placeholder?: string;
  emptyText?: string;
  ariaLabel?: string;
  className?: string;
  displayClassName?: string;
  inputClassName?: string;
  disabled?: boolean;
  required?: boolean;
  trimOnSave?: boolean;
}

export function InlineAutosaveField({
  value,
  onSave,
  multiline = false,
  rows = 8,
  placeholder = "点击开始编辑…",
  emptyText = "暂无内容，点击开始编辑。",
  ariaLabel = "可直接编辑的文本",
  className = "",
  displayClassName = "",
  inputClassName = "",
  disabled = false,
  required = false,
  trimOnSave = !multiline,
}: InlineAutosaveFieldProps) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(value);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const inputRef = useRef<HTMLInputElement | HTMLTextAreaElement | null>(null);

  useEffect(() => {
    if (!editing && !saving) setDraft(value);
  }, [editing, saving, value]);

  useEffect(() => {
    if (!editing) return;
    const frame = window.requestAnimationFrame(() => {
      const input = inputRef.current;
      input?.focus();
      if (input instanceof HTMLInputElement) input.select();
      else if (input instanceof HTMLTextAreaElement) {
        const end = input.value.length;
        input.setSelectionRange(end, end);
      }
    });
    return () => window.cancelAnimationFrame(frame);
  }, [editing]);

  const beginEdit = () => {
    if (disabled || saving) return;
    setDraft(value);
    setError("");
    setEditing(true);
  };

  const cancelEdit = () => {
    if (saving) return;
    setDraft(value);
    setError("");
    setEditing(false);
  };

  const commit = async () => {
    if (saving) return;
    const nextValue = trimOnSave ? draft.trim() : draft;
    if (required && !nextValue.trim()) {
      setError("内容不能为空。");
      window.requestAnimationFrame(() => inputRef.current?.focus());
      return;
    }
    if (nextValue === value) {
      setError("");
      setEditing(false);
      return;
    }

    setSaving(true);
    setError("");
    try {
      await onSave(nextValue);
      setDraft(nextValue);
      setEditing(false);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : "保存失败，请重试。");
      window.requestAnimationFrame(() => inputRef.current?.focus());
    } finally {
      setSaving(false);
    }
  };

  const handleBlur = (event: FocusEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    const nextTarget = event.relatedTarget;
    if (nextTarget instanceof Node && event.currentTarget.parentElement?.contains(nextTarget)) return;
    void commit();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      cancelEdit();
      return;
    }

    if (multiline) {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
        event.preventDefault();
        event.stopPropagation();
        void commit();
      }
      return;
    }

    if (event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      void commit();
    }
  };

  const rootClass = `inline-autosave-field${editing ? " is-editing" : ""}${saving ? " is-saving" : ""}${error ? " has-error" : ""}${className ? ` ${className}` : ""}`;

  return (
    <div className={rootClass} data-inline-autosave="true">
      {editing ? (
        multiline ? (
          <textarea
            ref={(node) => { inputRef.current = node; }}
            className={inputClassName}
            value={draft}
            rows={rows}
            placeholder={placeholder}
            aria-label={ariaLabel}
            disabled={saving}
            spellCheck
            onChange={(event) => setDraft(event.target.value)}
            onBlur={handleBlur}
            onKeyDown={handleKeyDown}
          />
        ) : (
          <input
            ref={(node) => { inputRef.current = node; }}
            className={inputClassName}
            value={draft}
            placeholder={placeholder}
            aria-label={ariaLabel}
            disabled={saving}
            onChange={(event) => setDraft(event.target.value)}
            onBlur={handleBlur}
            onKeyDown={handleKeyDown}
          />
        )
      ) : (
        <button
          type="button"
          className={`inline-autosave-field__display${displayClassName ? ` ${displayClassName}` : ""}`}
          disabled={disabled}
          onClick={beginEdit}
          aria-label={`${ariaLabel}，点击编辑`}
        >
          {multiline ? (
            <TextView source={value} emptyText={emptyText} />
          ) : (
            <span className={value.trim() ? "" : "text-empty"}>{value.trim() || emptyText}</span>
          )}
        </button>
      )}
      {editing ? (
        <div className="inline-autosave-field__status" aria-live="polite">
          {error ? <span className="inline-autosave-field__error">{error}</span> : <span>{saving ? "保存中…" : multiline ? "Ctrl+S 保存 · 点击外部自动保存 · Esc 取消" : "Enter 保存 · 点击外部自动保存 · Esc 取消"}</span>}
        </div>
      ) : null}
    </div>
  );
}

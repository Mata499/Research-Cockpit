export type EditableTarget = HTMLInputElement | HTMLTextAreaElement | HTMLElement;
export type EditableAction = "undo" | "redo" | "cut" | "copy" | "paste" | "selectAll";
export type DesktopShortcutAction = "block" | "save" | "find" | null;

const TEXT_INPUT_TYPES = new Set(["text", "search", "tel", "url", "password", "email"]);

function supportsSelectionRange(target: HTMLInputElement | HTMLTextAreaElement): boolean {
  if (target instanceof HTMLTextAreaElement) return true;
  return target.type.toLowerCase() !== "email";
}

function eventElement(target: EventTarget | null): Element | null {
  if (target instanceof Element) return target;
  if (target instanceof Node) return target.parentElement;
  return null;
}

export function findEditableTarget(target: EventTarget | null): EditableTarget | null {
  const element = eventElement(target);
  if (!element) return null;
  const candidate = element.closest("input, textarea, [contenteditable]:not([contenteditable='false'])");
  if (!candidate) return null;

  if (candidate instanceof HTMLInputElement) {
    return TEXT_INPUT_TYPES.has(candidate.type.toLowerCase()) ? candidate : null;
  }
  if (candidate instanceof HTMLTextAreaElement) return candidate;
  if (candidate instanceof HTMLElement) return candidate;
  return null;
}

export function isTextControl(target: EditableTarget): target is HTMLInputElement | HTMLTextAreaElement {
  return target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement;
}

export function isEditableWritable(target: EditableTarget): boolean {
  if (isTextControl(target)) return !target.disabled && !target.readOnly;
  return target.getAttribute("contenteditable") !== "false";
}

export function editableSelectionText(target: EditableTarget): string {
  if (isTextControl(target)) {
    if (target instanceof HTMLInputElement && target.type.toLowerCase() === "password") return "";
    if (!supportsSelectionRange(target)) {
      const selection = window.getSelection();
      return selection && !selection.isCollapsed ? selection.toString() : "";
    }
    const start = target.selectionStart ?? 0;
    const end = target.selectionEnd ?? start;
    return start < end ? target.value.slice(start, end) : "";
  }

  const selection = window.getSelection();
  if (!selection || selection.isCollapsed || !target.contains(selection.anchorNode)) return "";
  return selection.toString();
}

export function selectAllEditable(target: EditableTarget): void {
  target.focus();
  if (isTextControl(target)) {
    if (supportsSelectionRange(target)) {
      target.setSelectionRange(0, target.value.length);
    } else {
      target.select();
    }
    return;
  }

  const selection = window.getSelection();
  if (!selection) return;
  const range = document.createRange();
  range.selectNodeContents(target);
  selection.removeAllRanges();
  selection.addRange(range);
}

function setNativeControlValue(target: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const prototype = target instanceof HTMLTextAreaElement
    ? HTMLTextAreaElement.prototype
    : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(prototype, "value")?.set;
  if (setter) setter.call(target, value);
  else target.value = value;
}

export function replaceEditableSelection(target: EditableTarget, text: string, inputType = "insertText"): boolean {
  if (!isEditableWritable(target)) return false;
  target.focus();

  if (isTextControl(target)) {
    if (!supportsSelectionRange(target)) {
      if (execCommandSafely("insertText", text)) return true;
      setNativeControlValue(target, text);
      const inputEvent = typeof InputEvent === "function"
        ? new InputEvent("input", { bubbles: true, inputType, data: text })
        : new Event("input", { bubbles: true });
      target.dispatchEvent(inputEvent);
      return true;
    }
    const start = target.selectionStart ?? target.value.length;
    const end = target.selectionEnd ?? start;
    const nextValue = `${target.value.slice(0, start)}${text}${target.value.slice(end)}`;
    const caret = start + text.length;
    setNativeControlValue(target, nextValue);
    target.setSelectionRange(caret, caret);
    const inputEvent = typeof InputEvent === "function"
      ? new InputEvent("input", { bubbles: true, inputType, data: text })
      : new Event("input", { bubbles: true });
    target.dispatchEvent(inputEvent);
    return true;
  }

  return execCommandSafely("insertText", text);
}

export function deleteEditableSelection(target: EditableTarget): boolean {
  if (!isEditableWritable(target) || !editableSelectionText(target)) return false;
  if (isTextControl(target)) return replaceEditableSelection(target, "", "deleteByCut");
  target.focus();
  return execCommandSafely("delete");
}

export function selectedDocumentText(): string {
  const selection = window.getSelection();
  return selection && !selection.isCollapsed ? selection.toString() : "";
}

export function getDesktopShortcutAction(event: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey">): DesktopShortcutAction {
  const key = event.key.toLowerCase();
  const commandKey = event.ctrlKey || event.metaKey;

  if (event.key === "F5" || event.key === "F12") return "block";
  if (event.altKey && (event.key === "ArrowLeft" || event.key === "ArrowRight")) return "block";
  if (!commandKey) return null;

  if (key === "s") return "save";
  if (key === "f") return "find";
  if (key === "r" || key === "u" || key === "l" || key === "p" || key === "o") return "block";
  if (key === "+" || key === "=" || key === "-" || key === "0") return "block";
  if (event.shiftKey && (key === "i" || key === "j" || key === "c" || key === "delete")) return "block";
  return null;
}

function execCommandSafely(command: string, value?: string): boolean {
  try {
    return typeof document.execCommand === "function"
      ? document.execCommand(command, false, value)
      : false;
  } catch {
    return false;
  }
}

async function writeClipboard(text: string): Promise<boolean> {
  if (!text) return false;
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return execCommandSafely("copy");
  }
}

async function readClipboard(): Promise<string | null> {
  try {
    return await navigator.clipboard.readText();
  } catch {
    return null;
  }
}

export async function performEditableAction(action: EditableAction, target: EditableTarget): Promise<{ ok: boolean; message?: string }> {
  if (!target.isConnected) return { ok: false, message: "编辑区域已经关闭。" };
  target.focus();

  if (action === "selectAll") {
    selectAllEditable(target);
    return { ok: true };
  }

  if (action === "undo" || action === "redo") {
    if (!isEditableWritable(target)) return { ok: false };
    const ok = execCommandSafely(action);
    return ok ? { ok: true } : { ok: false, message: `当前编辑器不支持${action === "undo" ? "撤销" : "重做"}。` };
  }

  const selectedText = editableSelectionText(target);
  if (action === "copy") {
    const ok = await writeClipboard(selectedText);
    return ok ? { ok: true } : { ok: false, message: "没有可复制的文字。" };
  }

  if (action === "cut") {
    if (!isEditableWritable(target) || !selectedText) return { ok: false, message: "没有可剪切的文字。" };
    const copied = await writeClipboard(selectedText);
    if (!copied) return { ok: false, message: "无法写入系统剪贴板。" };
    const deleted = deleteEditableSelection(target);
    return deleted ? { ok: true } : { ok: false, message: "当前编辑器不支持剪切。" };
  }

  if (!isEditableWritable(target)) return { ok: false, message: "当前内容为只读状态。" };
  const clipboardText = await readClipboard();
  if (clipboardText === null) {
    const pasted = execCommandSafely("paste");
    return pasted
      ? { ok: true }
      : { ok: false, message: "系统未允许读取剪贴板，请使用 Ctrl+V 粘贴。" };
  }
  const pasted = replaceEditableSelection(target, clipboardText, "insertFromPaste");
  return pasted ? { ok: true } : { ok: false, message: "当前编辑器不支持粘贴。" };
}

export async function copyDocumentSelection(): Promise<boolean> {
  return writeClipboard(selectedDocumentText());
}

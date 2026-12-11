import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import {
  AlignCenter,
  AlignLeft,
  AlignRight,
  Bold,
  IndentDecrease,
  IndentIncrease,
  Italic,
  List,
  ListOrdered,
  RemoveFormatting,
  Underline,
} from "lucide-react";

interface MailRichTextEditorProps {
  initialHtml: string;
  initialText: string;
  disabled?: boolean;
  onChange: (value: { html: string; text: string }) => void;
}

interface ToolbarState {
  bold: boolean;
  italic: boolean;
  underline: boolean;
  unorderedList: boolean;
  orderedList: boolean;
  align: "left" | "center" | "right";
  firstLineIndent: boolean;
  leftIndentEm: number | null;
}

const EMPTY_TOOLBAR_STATE: ToolbarState = {
  bold: false,
  italic: false,
  underline: false,
  unorderedList: false,
  orderedList: false,
  align: "left",
  firstLineIndent: false,
  leftIndentEm: 0,
};

const PARAGRAPH_SELECTOR = "p,div,li";
const INDENT_STEP_EM = 2;
const MAX_LEFT_INDENT_EM = 12;

function escapeHtml(value: string) {
  return value
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

function plainTextToComposeHtml(value: string) {
  if (!value) return "";
  return escapeHtml(value).replace(/\r\n?|\n/g, "<br>");
}

function safeEmValue(value: string) {
  const match = value.trim().match(/^(-?\d+(?:\.\d+)?)em$/i);
  if (!match) return "";
  const parsed = Number(match[1]);
  if (!Number.isFinite(parsed) || Math.abs(parsed) > MAX_LEFT_INDENT_EM) return "";
  return `${parsed}em`;
}

const ALLOWED_COMPOSE_TAGS = new Set([
  "P", "DIV", "BR", "B", "STRONG", "I", "EM", "U", "S", "STRIKE", "SPAN",
  "UL", "OL", "LI", "HR", "A", "IMG",
  "H1", "H2", "H3", "H4",
  "TABLE", "THEAD", "TBODY", "TFOOT", "TR", "TD", "TH", "CAPTION",
  "PRE", "CODE",
]);

const DROPPED_COMPOSE_TAGS = new Set([
  "SCRIPT", "STYLE", "NOSCRIPT", "IFRAME", "OBJECT", "EMBED", "SVG", "HEAD", "META", "LINK",
]);

const SAFE_LINK_SCHEME = /^(https?:\/\/|mailto:)/i;
const SAFE_IMAGE_SOURCE = /^(data:image\/(?:png|jpeg|jpg|gif|webp);base64,|cid:|https?:\/\/)/i;
const TABLE_SPAN = /^[1-9][0-9]?$/;

function sanitizeComposeHtml(value: string) {
  if (!value.trim()) return "";
  const documentValue = new DOMParser().parseFromString(value, "text/html");

  const cleanNode = (node: Element) => {
    if (DROPPED_COMPOSE_TAGS.has(node.tagName)) {
      node.remove();
      return;
    }

    Array.from(node.children).forEach((child) => cleanNode(child));

    if (node.tagName === "BLOCKQUOTE") {
      const replacement = documentValue.createElement("div");
      replacement.style.marginLeft = safeEmValue((node as HTMLElement).style.marginLeft) || `${INDENT_STEP_EM}em`;
      while (node.firstChild) replacement.appendChild(node.firstChild);
      node.replaceWith(replacement);
      cleanNode(replacement);
      return;
    }

    if (!ALLOWED_COMPOSE_TAGS.has(node.tagName)) {
      node.replaceWith(...Array.from(node.childNodes));
      return;
    }

    const element = node as HTMLElement;
    // 先取出需要保留的属性，随后统一清空，避免 on* 事件处理器或未知属性混进草稿。
    const href = (element.getAttribute("href") ?? "").trim();
    const src = (element.getAttribute("src") ?? "").trim();
    const alt = element.getAttribute("alt") ?? "";
    const colspan = (element.getAttribute("colspan") ?? "").trim();
    const rowspan = (element.getAttribute("rowspan") ?? "").trim();
    const textAlign = element.style.textAlign;
    const textIndent = safeEmValue(element.style.textIndent);
    const marginLeft = safeEmValue(element.style.marginLeft);
    const marginRight = safeEmValue(element.style.marginRight);

    // Hotfix H: Hotfix F migrated old blockquote indentation to margin-left:2em.
    // If the same paragraph also carries the Word first-line preset, the result
    // visually looks like a whole-paragraph indent. Treat the exact legacy
    // 2em + 2em combination as the first-line preset and drop the stale left indent.
    let normalizedMarginLeft = marginLeft;
    if (textIndent === `${INDENT_STEP_EM}em` && marginLeft === `${INDENT_STEP_EM}em`) {
      normalizedMarginLeft = "";
    }

    Array.from(node.attributes).forEach((attribute) => node.removeAttribute(attribute.name));
    if (["left", "center", "right", "justify"].includes(textAlign)) element.style.textAlign = textAlign;
    if (textIndent) element.style.textIndent = textIndent;
    if (normalizedMarginLeft) element.style.marginLeft = normalizedMarginLeft;
    if (marginRight) element.style.marginRight = marginRight;

    if (node.tagName === "A") {
      // 链接只保留文字与安全协议，其余 scheme（javascript:/data: 等）一律降级为纯文本。
      if (!SAFE_LINK_SCHEME.test(href)) {
        node.replaceWith(...Array.from(node.childNodes));
        return;
      }
      element.setAttribute("href", href);
      element.setAttribute("rel", "noreferrer noopener");
      return;
    }

    if (node.tagName === "IMG") {
      // 内联图片来自粘贴（data:）或邮件内嵌（cid:），远程图片保留但不再重写协议。
      if (!SAFE_IMAGE_SOURCE.test(src)) {
        node.remove();
        return;
      }
      element.setAttribute("src", src);
      if (alt) element.setAttribute("alt", alt.slice(0, 200));
      return;
    }

    if (node.tagName === "TD" || node.tagName === "TH") {
      if (TABLE_SPAN.test(colspan)) element.setAttribute("colspan", colspan);
      if (TABLE_SPAN.test(rowspan)) element.setAttribute("rowspan", rowspan);
    }
  };

  Array.from(documentValue.body.children).forEach((child) => cleanNode(child));
  return documentValue.body.innerHTML;
}

function isSelectionInside(element: HTMLElement | null) {
  if (!element) return false;
  const selection = window.getSelection();
  if (!selection?.rangeCount) return false;
  const anchor = selection.anchorNode;
  return Boolean(anchor && (anchor === element || element.contains(anchor)));
}

function closestParagraph(node: Node | null, editor: HTMLElement) {
  let current: Node | null = node;
  if (current?.nodeType === Node.TEXT_NODE) current = current.parentNode;
  while (current instanceof HTMLElement && current !== editor) {
    if (current.matches(PARAGRAPH_SELECTOR)) return current;
    current = current.parentElement;
  }
  return null;
}

function selectedParagraphs(editor: HTMLElement) {
  const selection = window.getSelection();
  if (!selection?.rangeCount || !isSelectionInside(editor)) return [] as HTMLElement[];
  const range = selection.getRangeAt(0);
  const paragraphs = new Set<HTMLElement>();

  const anchorParagraph = closestParagraph(selection.anchorNode, editor);
  if (anchorParagraph) paragraphs.add(anchorParagraph);

  if (!range.collapsed) {
    const walker = document.createTreeWalker(editor, NodeFilter.SHOW_TEXT);
    let node = walker.nextNode();
    while (node) {
      try {
        if (range.intersectsNode(node)) {
          const paragraph = closestParagraph(node, editor);
          if (paragraph) paragraphs.add(paragraph);
        }
      } catch {
        // Ignore detached/transient nodes while contentEditable normalizes the DOM.
      }
      node = walker.nextNode();
    }
  }

  return Array.from(paragraphs);
}

function ensureSelectedParagraphs(editor: HTMLElement) {
  let paragraphs = selectedParagraphs(editor);
  if (paragraphs.length) return paragraphs;
  document.execCommand("formatBlock", false, "p");
  paragraphs = selectedParagraphs(editor);
  return paragraphs;
}

function emNumber(value: string) {
  const safe = safeEmValue(value);
  if (!safe) return 0;
  return Number(safe.slice(0, -2)) || 0;
}

export function MailRichTextEditor({ initialHtml, initialText, disabled = false, onChange }: MailRichTextEditorProps) {
  const editorRef = useRef<HTMLDivElement | null>(null);
  const [toolbar, setToolbar] = useState<ToolbarState>(EMPTY_TOOLBAR_STATE);

  const refreshToolbar = useCallback(() => {
    const editor = editorRef.current;
    if (!editor || !isSelectionInside(editor)) return;
    try {
      const align: ToolbarState["align"] = document.queryCommandState("justifyCenter")
        ? "center"
        : document.queryCommandState("justifyRight")
          ? "right"
          : "left";
      const paragraphs = selectedParagraphs(editor);
      const leftIndents = paragraphs.map((item) => emNumber(item.style.marginLeft));
      const firstLeftIndent = leftIndents[0] ?? 0;
      const leftIndentEm =
        leftIndents.length === 0 || leftIndents.every((value) => value === firstLeftIndent) ? firstLeftIndent : null;
      setToolbar({
        bold: document.queryCommandState("bold"),
        italic: document.queryCommandState("italic"),
        underline: document.queryCommandState("underline"),
        unorderedList: document.queryCommandState("insertUnorderedList"),
        orderedList: document.queryCommandState("insertOrderedList"),
        align,
        firstLineIndent: paragraphs.length > 0 && paragraphs.every((item) => item.style.textIndent === `${INDENT_STEP_EM}em`),
        leftIndentEm,
      });
    } catch {
      setToolbar(EMPTY_TOOLBAR_STATE);
    }
  }, []);

  const emitChange = useCallback(() => {
    const editor = editorRef.current;
    if (!editor) return;
    // Sanitize the serialized output without reassigning editor.innerHTML during typing,
    // which would reset the contentEditable caret to the start of the editor.
    const html = sanitizeComposeHtml(editor.innerHTML);
    onChange({ html, text: editor.innerText.replace(/\u00a0/g, " ") });
    refreshToolbar();
  }, [onChange, refreshToolbar]);

  useEffect(() => {
    const editor = editorRef.current;
    if (!editor) return;
    const safe = sanitizeComposeHtml(initialHtml) || plainTextToComposeHtml(initialText);
    editor.innerHTML = safe;
    if (safe !== initialHtml && initialHtml.trim()) {
      onChange({ html: safe, text: editor.innerText.replace(/\u00a0/g, " ") });
    }
  }, []);

  useEffect(() => {
    const handleSelection = () => refreshToolbar();
    document.addEventListener("selectionchange", handleSelection);
    return () => document.removeEventListener("selectionchange", handleSelection);
  }, [refreshToolbar]);

  const runCommand = (command: string) => {
    if (disabled) return;
    editorRef.current?.focus();
    document.execCommand(command, false);
    emitChange();
  };

  const adjustParagraphIndent = (deltaEm: number) => {
    if (disabled) return;
    const editor = editorRef.current;
    if (!editor) return;
    editor.focus();
    const paragraphs = ensureSelectedParagraphs(editor);
    paragraphs.forEach((paragraph) => {
      const next = Math.max(0, Math.min(MAX_LEFT_INDENT_EM, emNumber(paragraph.style.marginLeft) + deltaEm));
      paragraph.style.marginLeft = next > 0 ? `${next}em` : "";
    });
    emitChange();
  };

  const toggleFirstLineIndent = () => {
    if (disabled) return;
    const editor = editorRef.current;
    if (!editor) return;
    editor.focus();
    const paragraphs = ensureSelectedParagraphs(editor);

    const allFirstLine = paragraphs.length > 0 && paragraphs.every(
      (paragraph) => paragraph.style.textIndent === `${INDENT_STEP_EM}em`,
    );
    const anyLeftIndent = paragraphs.some((paragraph) => emNumber(paragraph.style.marginLeft) > 0);

    // Word-style preset semantics:
    // - If a paragraph is already "first line 2" but still has an old/explicit
    //   left indent, normalize it to "first line 2, left 0".
    // - If it is already exactly that preset, a second click cancels first-line indent.
    // - Otherwise enable first-line 2 and reset left indent so the visual result
    //   cannot be mistaken for whole-paragraph indentation.
    const shouldEnable = !allFirstLine || anyLeftIndent;
    paragraphs.forEach((paragraph) => {
      paragraph.style.textIndent = shouldEnable ? `${INDENT_STEP_EM}em` : "";
      if (shouldEnable) paragraph.style.marginLeft = "";
    });
    emitChange();
  };

  const clearParagraphIndent = () => {
    if (disabled) return;
    const editor = editorRef.current;
    if (!editor) return;
    editor.focus();
    const paragraphs = ensureSelectedParagraphs(editor);
    paragraphs.forEach((paragraph) => {
      paragraph.style.textIndent = "";
      paragraph.style.marginLeft = "";
      paragraph.style.marginRight = "";
    });
    emitChange();
  };

  const toolbarButton = (label: string, command: string, icon: ReactNode, active = false) => (
    <button
      type="button"
      className={`mail-compose-format-button${active ? " active" : ""}`}
      aria-label={label}
      data-tooltip={label}
      disabled={disabled}
      onMouseDown={(event) => event.preventDefault()}
      onClick={() => runCommand(command)}
    >
      {icon}
    </button>
  );

  return (
    <div className="mail-compose-editor-shell">
      <div className="mail-compose-format-toolbar" role="toolbar" aria-label="邮件正文格式">
        <div className="mail-compose-format-group">
          {toolbarButton("粗体", "bold", <Bold size={15} />, toolbar.bold)}
          {toolbarButton("斜体", "italic", <Italic size={15} />, toolbar.italic)}
          {toolbarButton("下划线", "underline", <Underline size={15} />, toolbar.underline)}
        </div>
        <div className="mail-compose-format-group">
          {toolbarButton("项目符号", "insertUnorderedList", <List size={15} />, toolbar.unorderedList)}
          {toolbarButton("编号列表", "insertOrderedList", <ListOrdered size={15} />, toolbar.orderedList)}
          <button
            type="button"
            className="mail-compose-format-button"
            aria-label="减少段落左缩进"
            data-tooltip="减少段落左缩进（2 字符）"
            disabled={disabled}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => adjustParagraphIndent(-INDENT_STEP_EM)}
          >
            <IndentDecrease size={15} />
          </button>
          <button
            type="button"
            className="mail-compose-format-button"
            aria-label="增加段落左缩进"
            data-tooltip="增加段落左缩进（2 字符）"
            disabled={disabled}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => adjustParagraphIndent(INDENT_STEP_EM)}
          >
            <IndentIncrease size={15} />
          </button>
          <button
            type="button"
            className={`mail-compose-format-button mail-compose-format-button--wide${toolbar.firstLineIndent ? " active" : ""}`}
            aria-label="首行缩进 2 字符"
            data-tooltip="Word 首行缩进 2 字符；会先把段落左缩进归零"
            disabled={disabled}
            onMouseDown={(event) => event.preventDefault()}
            onClick={toggleFirstLineIndent}
          >
            首行 2
          </button>
          <button
            type="button"
            className="mail-compose-format-button mail-compose-format-button--wide"
            aria-label="清除段落缩进"
            data-tooltip="清除首行、左侧和右侧段落缩进"
            disabled={disabled}
            onMouseDown={(event) => event.preventDefault()}
            onClick={clearParagraphIndent}
          >
            缩进 0
          </button>
        </div>
        <div className="mail-compose-format-group">
          {toolbarButton("左对齐", "justifyLeft", <AlignLeft size={15} />, toolbar.align === "left")}
          {toolbarButton("居中", "justifyCenter", <AlignCenter size={15} />, toolbar.align === "center")}
          {toolbarButton("右对齐", "justifyRight", <AlignRight size={15} />, toolbar.align === "right")}
        </div>
        <div className="mail-compose-format-group">
          {toolbarButton("清除字符格式", "removeFormat", <RemoveFormatting size={15} />)}
        </div>
        <span className="mail-compose-indent-status">
          段落：首行 {toolbar.firstLineIndent ? "2" : "0"} · 左{" "}
          {toolbar.leftIndentEm === null ? "多值" : toolbar.leftIndentEm}
          <span className="mail-compose-indent-status__hint"> · Tab / Shift+Tab 调整左缩进</span>
        </span>
      </div>
      <div
        ref={editorRef}
        className="mail-compose-rich-body"
        contentEditable={!disabled}
        suppressContentEditableWarning
        role="textbox"
        aria-multiline="true"
        data-placeholder="写邮件…"
        onInput={emitChange}
        onKeyDown={(event) => {
          if (event.key !== "Tab") return;
          event.preventDefault();
          adjustParagraphIndent(event.shiftKey ? -INDENT_STEP_EM : INDENT_STEP_EM);
        }}
        onPaste={(event) => {
          event.preventDefault();
          const text = event.clipboardData.getData("text/plain");
          document.execCommand("insertText", false, text);
          emitChange();
        }}
        onDrop={(event) => {
          if (!event.dataTransfer.types.includes("text/plain")) return;
          event.preventDefault();
          editorRef.current?.focus();
          document.execCommand("insertText", false, event.dataTransfer.getData("text/plain"));
          emitChange();
        }}
        onKeyUp={refreshToolbar}
        onMouseUp={refreshToolbar}
      />
    </div>
  );
}

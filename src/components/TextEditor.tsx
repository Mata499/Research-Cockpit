interface TextEditorProps {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  rows?: number;
  autoFocus?: boolean;
  className?: string;
  ariaLabel?: string;
}

export function TextEditor({
  value,
  onChange,
  placeholder = "输入纯文本内容…",
  rows = 8,
  autoFocus = false,
  className = "",
  ariaLabel = "纯文本编辑器",
}: TextEditorProps) {
  return (
    <div className={`text-editor ${className}`.trim()}>
      <textarea
        value={value}
        rows={rows}
        autoFocus={autoFocus}
        placeholder={placeholder}
        aria-label={ariaLabel}
        spellCheck
        onChange={(event) => onChange(event.target.value)}
      />
    </div>
  );
}

export function TextView({
  source,
  emptyText = "",
  className = "",
}: {
  source: string;
  emptyText?: string;
  className?: string;
}) {
  if (!source.trim()) {
    return emptyText ? <p className={`text-empty ${className}`.trim()}>{emptyText}</p> : null;
  }
  return <div className={`text-view ${className}`.trim()}>{source}</div>;
}

export function plainTextExcerpt(source: string, maxLength = 180) {
  const plain = source
    .replace(/\r\n?/g, "\n")
    .split(/\s+/)
    .filter(Boolean)
    .join(" ")
    .trim();
  return plain.length > maxLength ? `${plain.slice(0, maxLength).trimEnd()}…` : plain;
}

import { AlertCircle, CheckCircle2, ChevronDown, ChevronUp, Info, TriangleAlert, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";

type TransientNoticeTone = "info" | "success" | "warning" | "error";

type TransientNoticeProps = {
  message: string;
  onClose: () => void;
  tone?: TransientNoticeTone;
  duration?: number;
};

const icons: Record<TransientNoticeTone, ReactNode> = {
  info: <Info size={18} />,
  success: <CheckCircle2 size={18} />,
  warning: <TriangleAlert size={18} />,
  error: <AlertCircle size={18} />,
};

function summarizeError(message: string) {
  const normalized = message.trim();
  if (!normalized) return { summary: "", details: "" };
  const firstLine = normalized.split(/\r?\n/, 1)[0]?.trim() ?? normalized;
  const shouldCollapse = normalized.includes("\n") || normalized.length > 180;
  if (!shouldCollapse) return { summary: normalized, details: "" };
  const summary = firstLine.length > 150 ? `${firstLine.slice(0, 147)}…` : firstLine;
  return { summary: summary || "操作失败，请查看详细信息。", details: normalized };
}

export function TransientNotice({
  message,
  onClose,
  tone = "info",
  duration,
}: TransientNoticeProps) {
  const onCloseRef = useRef(onClose);
  const [detailsOpen, setDetailsOpen] = useState(false);
  onCloseRef.current = onClose;

  const errorPresentation = useMemo(
    () => (tone === "error" ? summarizeError(message) : { summary: message, details: "" }),
    [message, tone],
  );
  const effectiveDuration = duration ?? (tone === "error" ? 8000 : 5000);

  useEffect(() => {
    setDetailsOpen(false);
  }, [message, tone]);

  useEffect(() => {
    if (!message || effectiveDuration <= 0 || detailsOpen) return;
    const timer = window.setTimeout(() => onCloseRef.current(), effectiveDuration);
    return () => window.clearTimeout(timer);
  }, [detailsOpen, effectiveDuration, message]);

  if (!message) return null;

  return createPortal(
    <div
      className={`transient-notice transient-notice--${tone}${detailsOpen ? " is-details-open" : ""}`}
      role={tone === "error" ? "alert" : "status"}
      aria-live={tone === "error" ? "assertive" : "polite"}
    >
      <span className="transient-notice__icon" aria-hidden="true">{icons[tone]}</span>
      <div className="transient-notice__content">
        <span className="transient-notice__message">{errorPresentation.summary}</span>
        {errorPresentation.details ? (
          <>
            <button
              className="transient-notice__details-toggle"
              type="button"
              onClick={() => setDetailsOpen((current) => !current)}
              aria-expanded={detailsOpen}
            >
              {detailsOpen ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
              {detailsOpen ? "收起详情" : "查看详情"}
            </button>
            {detailsOpen ? (
              <pre className="transient-notice__details">{errorPresentation.details}</pre>
            ) : null}
          </>
        ) : null}
      </div>
      <button className="transient-notice__close" type="button" onClick={onClose} aria-label="关闭通知">
        <X size={16} />
      </button>
    </div>,
    document.body,
  );
}

import { AlertTriangle, ClipboardCopy } from "lucide-react";
import { useState } from "react";
import { Modal } from "./Modal";

type CriticalErrorModalProps = {
  open: boolean;
  title: string;
  message: string;
  advice: string;
  onClose: () => void;
};

export function CriticalErrorModal({
  open,
  title,
  message,
  advice,
  onClose,
}: CriticalErrorModalProps) {
  const [copied, setCopied] = useState(false);

  const copyDetails = async () => {
    const text = `${title}\n\n${message}\n\n处理建议：${advice}`;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      setCopied(false);
    }
  };

  return (
    <Modal
      open={open}
      title={title}
      onClose={onClose}
      closeOnBackdrop={false}
      footer={(
        <>
          <button className="button button--secondary" type="button" onClick={() => void copyDetails()}>
            <ClipboardCopy size={15} />
            {copied ? "已复制" : "复制错误信息"}
          </button>
          <button className="button" type="button" onClick={onClose}>我知道了</button>
        </>
      )}
    >
      <div className="critical-error-content" role="alert">
        <AlertTriangle size={30} aria-hidden="true" />
        <div>
          <strong>操作没有完成</strong>
          <pre>{message}</pre>
          <section>
            <strong>处理建议</strong>
            <p>{advice}</p>
          </section>
        </div>
      </div>
    </Modal>
  );
}

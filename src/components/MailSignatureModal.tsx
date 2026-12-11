import { useEffect, useState } from "react";
import { Save } from "lucide-react";
import { Modal } from "./Modal";
import { MailRichTextEditor } from "./MailRichTextEditor";
import { command } from "../lib/backend";
import type { MailAccount, MailComposeSignature } from "../types";

interface MailSignatureModalProps {
  open: boolean;
  account: MailAccount | null;
  onClose: () => void;
}

function emptySignature(accountId = ""): MailComposeSignature {
  return {
    accountId,
    bodyText: "",
    bodyHtml: "",
    includeNew: true,
    includeReply: true,
    includeForward: true,
  };
}

export function MailSignatureModal({ open, account, onClose }: MailSignatureModalProps) {
  const [signature, setSignature] = useState<MailComposeSignature>(emptySignature());
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");

  const [retryCount, setRetryCount] = useState(0);

  useEffect(() => {
    if (!open || !account) return;
    let cancelled = false;
    setLoading(true);
    setError("");
    void command<MailComposeSignature>("mail_compose_signature_get", { accountId: account.id })
      .then((value) => {
        if (!cancelled) setSignature(value);
      })
      .catch((cause) => {
        if (!cancelled) setError(cause instanceof Error ? cause.message : String(cause));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => { cancelled = true; };
  }, [account?.id, open, retryCount]);

  const ready = Boolean(account && !loading && !error && signature.accountId === account.id);

  const save = async () => {
    if (!account || saving || !ready) return;
    setSaving(true);
    setError("");
    try {
      const saved = await command<MailComposeSignature>("mail_compose_signature_save", { signature });
      setSignature(saved);
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Modal
      open={open && Boolean(account)}
      title={account ? `${account.displayName} · 邮件签名` : "邮件签名"}
      onClose={onClose}
      footer={<div className="modal-actions"><button className="button button--secondary" onClick={onClose}>取消</button><button className="button" disabled={!ready || saving} onClick={() => void save()}><Save size={15} />{saving ? "正在保存…" : "保存签名"}</button></div>}
    >
      {account ? <div className="mail-signature-settings">
        <p className="muted-block">签名按发件邮箱独立保存。新建邮件、回复和转发可以分别决定是否自动插入。</p>
        {loading ? <p className="muted-block">正在读取签名…</p> : error && signature.accountId !== account.id ? (
          <div className="mail-compose-warning">
            <span>{error}</span>
            <button type="button" className="button button--secondary button--small" onClick={() => setRetryCount((value) => value + 1)}>重试</button>
          </div>
        ) : signature.accountId !== account.id ? <p className="muted-block">正在读取签名…</p> : <>
          <MailRichTextEditor
            key={account.id}
            initialHtml={signature.bodyHtml}
            initialText={signature.bodyText}
            disabled={saving}
            onChange={(value) => setSignature((current) => ({ ...current, bodyText: value.text, bodyHtml: value.html }))}
          />
          <div className="mail-signature-options">
            <label><input type="checkbox" checked={signature.includeNew} onChange={(event) => setSignature((current) => ({ ...current, includeNew: event.target.checked }))} />新邮件自动插入</label>
            <label><input type="checkbox" checked={signature.includeReply} onChange={(event) => setSignature((current) => ({ ...current, includeReply: event.target.checked }))} />回复 / 回复全部自动插入</label>
            <label><input type="checkbox" checked={signature.includeForward} onChange={(event) => setSignature((current) => ({ ...current, includeForward: event.target.checked }))} />转发自动插入</label>
          </div>
        </>}
        {error && signature.accountId === account.id ? <div className="mail-compose-warning">{error}</div> : null}
      </div> : null}
    </Modal>
  );
}

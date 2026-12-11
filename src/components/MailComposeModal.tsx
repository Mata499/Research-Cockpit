import { useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Paperclip, Send, Trash2, X } from "lucide-react";
import { Modal } from "./Modal";
import { MailRichTextEditor } from "./MailRichTextEditor";
import { command } from "../lib/backend";
import { confirmDelete, requestConfirm } from "../lib/confirm";
import { subscribeFileDrop } from "../lib/pdfDrop";
import type { MailAccount, MailComposeDraft, MailContactSuggestion, MailSendResult } from "../types";

interface MailComposeModalProps {
  open: boolean;
  draft: MailComposeDraft | null;
  accounts: MailAccount[];
  onDraftChange: (draft: MailComposeDraft | null) => void;
  onClose: () => void;
  onSent: (result: MailSendResult) => void;
  onDeleted: (draftId: string) => void;
}

function splitRecipients(value: string) {
  return value.split(/[,;，；\n]+/).map((item) => item.trim()).filter(Boolean);
}

function activeRecipientToken(value: string) {
  const parts = value.split(/[,;，；\n]+/);
  return (parts.at(-1) ?? "").trim();
}

function validEmail(value: string) {
  const address = value.trim().replace(/^.*<([^>]+)>.*$/, "$1");
  return /^[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+$/.test(address);
}

function appendRecipient(value: string, email: string) {
  const parts = value.split(/([,;，；\n]+)/);
  let lastValueIndex = -1;
  for (let index = parts.length - 1; index >= 0; index -= 1) {
    if (!/^[,;，；\n]+$/.test(parts[index])) { lastValueIndex = index; break; }
  }
  if (lastValueIndex >= 0 && parts[lastValueIndex].trim()) parts[lastValueIndex] = email;
  else parts.push(email);
  return `${parts.join("").replace(/[,;，；\s]+$/, "")}, `;
}

function draftModeLabel(mode: MailComposeDraft["mode"]) {
  if (mode === "reply") return "回复邮件";
  if (mode === "reply_all") return "回复全部";
  if (mode === "forward") return "转发邮件";
  return "写邮件";
}

export function MailComposeModal({ open: modalOpen, draft, accounts, onDraftChange, onClose, onSent, onDeleted }: MailComposeModalProps) {
  const [accountId, setAccountId] = useState("");
  const [toText, setToText] = useState("");
  const [ccText, setCcText] = useState("");
  const [bccText, setBccText] = useState("");
  const [subject, setSubject] = useState("");
  const [bodyText, setBodyText] = useState("");
  const [bodyHtml, setBodyHtml] = useState("");
  // 富文本编辑器只在挂载时读取 initialHtml，所以必须等草稿正文真正灌进 state
  // 之后再挂载它，否则回复/转发会显示空正文（并让第一次输入覆盖掉引用与签名）。
  const [hydratedDraftId, setHydratedDraftId] = useState<string | null>(null);
  const [showCcBcc, setShowCcBcc] = useState(false);
  const [saving, setSaving] = useState(false);
  const [sending, setSending] = useState(false);
  const [attachmentBusy, setAttachmentBusy] = useState(false);
  const [dragActive, setDragActive] = useState(false);
  const [error, setError] = useState("");
  const [savedSnapshot, setSavedSnapshot] = useState("");
  const [recipientSuggestions, setRecipientSuggestions] = useState<MailContactSuggestion[]>([]);
  const [recipientTarget, setRecipientTarget] = useState<"to" | "cc" | "bcc" | null>(null);
  const saveTimer = useRef<number | null>(null);
  const saveInFlight = useRef<Promise<MailComposeDraft | null> | null>(null);
  const savedSnapshotRef = useRef("");
  const attachmentBusyRef = useRef(false);
  const suggestionsRequestRef = useRef(0);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (saveTimer.current !== null) window.clearTimeout(saveTimer.current);
    };
  }, []);

  useEffect(() => {
    attachmentBusyRef.current = attachmentBusy;
  }, [attachmentBusy]);

  const snapshot = useMemo(() => JSON.stringify({ accountId, toText, ccText, bccText, subject, bodyText, bodyHtml }), [accountId, bccText, bodyHtml, bodyText, ccText, subject, toText]);

  useEffect(() => {
    if (!draft) {
      setHydratedDraftId(null);
      return;
    }
    const nextAccountId = draft.accountId;
    const nextTo = draft.to.join(", ");
    const nextCc = draft.cc.join(", ");
    const nextBcc = draft.bcc.join(", ");
    setAccountId(nextAccountId);
    setToText(nextTo);
    setCcText(nextCc);
    setBccText(nextBcc);
    setSubject(draft.subject);
    setBodyText(draft.bodyText);
    setBodyHtml(draft.bodyHtml);
    setShowCcBcc(Boolean(nextCc || nextBcc));
    setError(draft.lastError || "");
    const nextSnapshot = JSON.stringify({ accountId: nextAccountId, toText: nextTo, ccText: nextCc, bccText: nextBcc, subject: draft.subject, bodyText: draft.bodyText, bodyHtml: draft.bodyHtml });
    savedSnapshotRef.current = nextSnapshot;
    setSavedSnapshot(nextSnapshot);
    setHydratedDraftId(draft.id);
  }, [draft?.id]);

  useEffect(() => {
    if (!modalOpen || !recipientTarget) {
      suggestionsRequestRef.current += 1;
      setRecipientSuggestions([]);
      return;
    }
    const value = recipientTarget === "to" ? toText : recipientTarget === "cc" ? ccText : bccText;
    const token = activeRecipientToken(value);
    if (!token) {
      suggestionsRequestRef.current += 1;
      setRecipientSuggestions([]);
      return;
    }
    const requestId = ++suggestionsRequestRef.current;
    const timer = window.setTimeout(() => {
      void command<MailContactSuggestion[]>("mail_contact_suggestions", { query: token, limit: 6 })
        .then((items) => {
          if (requestId === suggestionsRequestRef.current) setRecipientSuggestions(items);
        })
        .catch(() => {
          if (requestId === suggestionsRequestRef.current) setRecipientSuggestions([]);
        });
    }, 140);
    return () => {
      suggestionsRequestRef.current += 1;
      window.clearTimeout(timer);
    };
  }, [bccText, ccText, modalOpen, recipientTarget, toText]);

  const chooseRecipient = (email: string) => {
    if (recipientTarget === "to") setToText((value) => appendRecipient(value, email));
    if (recipientTarget === "cc") setCcText((value) => appendRecipient(value, email));
    if (recipientTarget === "bcc") setBccText((value) => appendRecipient(value, email));
    setRecipientSuggestions([]);
  };

  const saveDraft = async () => {
    if (!draft) return null;
    if (saveInFlight.current) {
      try { await saveInFlight.current; } catch { /* retry the latest editor state below */ }
    }

    const currentSnapshot = JSON.stringify({ accountId, toText, ccText, bccText, subject, bodyText, bodyHtml });
    if (currentSnapshot === savedSnapshotRef.current) return draft;

    const task = (async () => {
      if (mounted.current) setSaving(true);
      try {
        const saved = await command<MailComposeDraft>("mail_compose_draft_save", {
          input: {
            id: draft.id,
            accountId,
            to: splitRecipients(toText),
            cc: splitRecipients(ccText),
            bcc: splitRecipients(bccText),
            subject,
            bodyText,
            bodyHtml,
          },
        });
        if (mounted.current) {
          savedSnapshotRef.current = currentSnapshot;
          setSavedSnapshot(currentSnapshot);
          setError("");
          onDraftChange(saved);
        }
        return saved;
      } catch (cause) {
        if (mounted.current) setError(cause instanceof Error ? cause.message : String(cause));
        throw cause;
      } finally {
        if (mounted.current) setSaving(false);
      }
    })();

    saveInFlight.current = task;
    try {
      return await task;
    } finally {
      if (saveInFlight.current === task) saveInFlight.current = null;
    }
  };

  useEffect(() => {
    if (!modalOpen || !draft || snapshot === savedSnapshot || sending) return;
    if (saveTimer.current !== null) window.clearTimeout(saveTimer.current);
    saveTimer.current = window.setTimeout(() => {
      saveTimer.current = null;
      void saveDraft().catch(() => undefined);
    }, 450);
    return () => {
      if (saveTimer.current !== null) {
        window.clearTimeout(saveTimer.current);
        saveTimer.current = null;
      }
    };
  }, [draft?.id, modalOpen, savedSnapshot, sending, snapshot]);

  const closeComposer = async () => {
    if (sending) return;
    if (saveTimer.current !== null) {
      window.clearTimeout(saveTimer.current);
      saveTimer.current = null;
    }
    try { await saveDraft(); } catch { return; }
    onClose();
  };

  const addAttachmentPaths = async (paths: string[]) => {
    if (!draft || attachmentBusyRef.current || sending || !paths.length) return;
    attachmentBusyRef.current = true;
    setAttachmentBusy(true); setError("");
    try {
      const next = await command<MailComposeDraft>("mail_compose_attachment_add", { draftId: draft.id, paths });
      if (mounted.current) onDraftChange(next);
    } catch (cause) {
      if (mounted.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      attachmentBusyRef.current = false;
      if (mounted.current) setAttachmentBusy(false);
    }
  };

  const addAttachmentPathsRef = useRef(addAttachmentPaths);
  addAttachmentPathsRef.current = addAttachmentPaths;

  const addAttachments = async () => {
    if (!draft || attachmentBusyRef.current) return;
    const selected = await open({ multiple: true, directory: false, title: "添加邮件附件" });
    const paths = Array.isArray(selected) ? selected : selected ? [selected] : [];
    await addAttachmentPaths(paths);
  };

  useEffect(() => {
    if (!modalOpen || !draft || sending) return;
    let disposed = false;
    let unsubscribe: (() => void) | null = null;
    void subscribeFileDrop({
      onActiveChange: (active) => { if (!disposed) setDragActive(active); },
      onDrop: (paths) => { if (!disposed) void addAttachmentPathsRef.current(paths); },
    }).then((value) => {
      if (disposed) value();
      else unsubscribe = value;
    }).catch(() => undefined);
    return () => {
      disposed = true;
      setDragActive(false);
      unsubscribe?.();
    };
  }, [draft?.id, modalOpen, sending]);

  const removeAttachment = async (id: string) => {
    if (!draft || attachmentBusy) return;
    setAttachmentBusy(true); setError("");
    try {
      await command("mail_compose_attachment_remove", { id });
      const next = await command<MailComposeDraft>("mail_compose_draft_get", { id: draft.id });
      onDraftChange(next);
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setAttachmentBusy(false); }
  };

  const discardDraft = async () => {
    if (!draft || sending) return;
    const confirmed = await confirmDelete("放弃这封草稿？草稿正文和已添加的附件都会从本地删除。");
    if (!confirmed) return;
    try {
      await command("mail_compose_draft_delete", { id: draft.id });
      onDeleted(draft.id);
      onDraftChange(null);
      onClose();
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
  };

  const sendDraft = async () => {
    if (!draft || sending) return;
    const recipients = [...splitRecipients(toText), ...splitRecipients(ccText), ...splitRecipients(bccText)];
    const invalid = recipients.filter((item) => !validEmail(item));
    if (invalid.length) {
      setError(`邮箱地址格式无效：${invalid.slice(0, 3).join("、")}`);
      return;
    }
    const unique = new Set(recipients.map((item) => item.toLowerCase()));
    const warnings: string[] = [];
    if (!subject.trim()) warnings.push("主题为空");
    if (!bodyText.trim()) warnings.push("正文为空");
    if (unique.size < recipients.length) warnings.push("To / CC / BCC 中存在重复收件人");
    if (unique.size >= 10) warnings.push(`将发送给 ${unique.size} 个收件人`);
    if (/(见附件|附件中|附件如下|attached|attachment)/i.test(bodyText) && draft.attachments.length === 0) warnings.push("正文提到了附件，但当前没有添加附件");
    if (warnings.length) {
      const confirmed = await requestConfirm({
        title: "发送前检查",
        message: `${warnings.join("；")}。仍然发送吗？`,
        confirmLabel: "仍然发送",
      });
      if (!confirmed) return;
    }
    setSending(true); setError("");
    try {
      if (saveTimer.current !== null) {
        window.clearTimeout(saveTimer.current);
        saveTimer.current = null;
      }
      await saveDraft();
      const result = await command<MailSendResult>("mail_compose_send", { id: draft.id });
      onSent(result);
      onDraftChange(null);
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      try {
        const next = await command<MailComposeDraft>("mail_compose_draft_get", { id: draft.id });
        onDraftChange(next);
      } catch { /* keep current editor content */ }
    } finally { setSending(false); }
  };

  const selectedAccount = accounts.find((item) => item.id === accountId) ?? null;
  const hasRecipients = splitRecipients(toText).length + splitRecipients(ccText).length + splitRecipients(bccText).length > 0;

  return (
    <Modal
      open={modalOpen && Boolean(draft)}
      title={draft ? draftModeLabel(draft.mode) : "写邮件"}
      onClose={() => void closeComposer()}
      footer={<div className="mail-compose-footer">
        <div className="mail-compose-save-state">{error ? <span className="error-text">{error}</span> : saving ? "正在保存草稿…" : snapshot === savedSnapshot ? "已自动保存到本地草稿" : "有未保存更改，稍后自动保存"}</div>
        <div className="modal-actions">
          <button className="button button--secondary" disabled={sending} onClick={() => void discardDraft()}><Trash2 size={15} />放弃</button>
          <button className="button" disabled={sending || !hasRecipients || !selectedAccount?.smtpHost} onClick={() => void sendDraft()}>{sending ? "正在发送…" : <><Send size={15} />发送</>}</button>
        </div>
      </div>}
    >
      {draft ? <div className="mail-compose-form">
        <div className="mail-compose-row"><label>发件人</label><select value={accountId} disabled={sending} onChange={(event) => setAccountId(event.target.value)}>{accounts.filter((item) => item.enabled).map((account) => <option key={account.id} value={account.id}>{account.displayName} · {account.email}</option>)}</select></div>
        <div className="mail-compose-row"><label>收件人</label><input value={toText} disabled={sending} onFocus={() => setRecipientTarget("to")} onChange={(event) => { setToText(event.target.value); setRecipientTarget("to"); }} placeholder="name@example.com；多个地址用逗号分隔" /><button className="mail-compose-inline-action" type="button" onClick={() => setShowCcBcc((value) => !value)}>{showCcBcc ? "隐藏抄送" : "抄送 / 密送"}</button></div>
        {showCcBcc ? <><div className="mail-compose-row"><label>抄送</label><input value={ccText} disabled={sending} onFocus={() => setRecipientTarget("cc")} onChange={(event) => { setCcText(event.target.value); setRecipientTarget("cc"); }} /></div><div className="mail-compose-row"><label>密送</label><input value={bccText} disabled={sending} onFocus={() => setRecipientTarget("bcc")} onChange={(event) => { setBccText(event.target.value); setRecipientTarget("bcc"); }} /></div></> : null}
        {recipientSuggestions.length ? <div className="mail-compose-contact-suggestions">{recipientSuggestions.map((item) => <button type="button" key={item.email} onMouseDown={(event) => event.preventDefault()} onClick={() => chooseRecipient(item.email)}><span><strong>{item.name || item.email}</strong>{item.name ? <small>{item.email}</small> : null}</span><small>历史往来 {item.frequency} 次</small></button>)}</div> : null}
        <div className="mail-compose-row"><label>主题</label><input value={subject} disabled={sending} onChange={(event) => setSubject(event.target.value)} placeholder="邮件主题" /></div>
        {hydratedDraftId === draft.id ? <MailRichTextEditor
          key={draft.id}
          initialHtml={bodyHtml}
          initialText={bodyText}
          disabled={sending}
          onChange={(value) => {
            setBodyText(value.text);
            setBodyHtml(value.html);
          }}
        /> : <div className="mail-compose-editor-placeholder" aria-hidden="true" />}
        <div className={`mail-compose-attachments${dragActive ? " drag-active" : ""}`}>
          <div className="mail-compose-attachments-head"><strong>{dragActive ? "松开即可添加附件" : "附件"}</strong><button className="button button--secondary button--small" disabled={sending || attachmentBusy} onClick={() => void addAttachments()}><Paperclip size={14} />添加附件</button></div>
          {draft.attachments.length ? <div className="mail-compose-attachment-list">{draft.attachments.map((attachment) => <div key={attachment.id}><span><strong>{attachment.displayName}</strong><small>{(attachment.sizeBytes / 1024).toFixed(1)} KB · {attachment.mimeType}</small></span><button className="icon-button" disabled={sending || attachmentBusy} data-tooltip="移除附件" onClick={() => void removeAttachment(attachment.id)}><X size={14} /></button></div>)}</div> : <p>暂无附件。单个附件最多 25 MB，附件总大小最多 35 MB。</p>}
        </div>
        {selectedAccount && !selectedAccount.smtpHost ? <div className="mail-compose-warning">这个账号尚未配置 SMTP。请先编辑邮箱账号并填写 SMTP 服务器。</div> : null}
      </div> : null}
    </Modal>
  );
}

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  AlertTriangle,
  Archive,
  CheckCircle2,
  ChevronDown,
  ChevronUp,
  CircleOff,
  Download,
  Edit3,
  FileText,
  Folder,
  FolderOpen,
  Inbox,
  KeyRound,
  LoaderCircle,
  Mail,
  MailOpen,
  MoreHorizontal,
  Paperclip,
  Plus,
  RefreshCw,
  Reply,
  ReplyAll,
  Search,
  Send,
  Forward,
  Server,
  Settings2,
  SlidersHorizontal,
  ShieldAlert,
  ShieldCheck,
  Star,
  Trash2,
  X,
} from "lucide-react";
import { EmptyState } from "../components/EmptyState";
import { FileActionMenu, type FileActionMenuItem } from "../components/FileActionMenu";
import { Modal } from "../components/Modal";
import { MailComposeModal } from "../components/MailComposeModal";
import { MailSignatureModal } from "../components/MailSignatureModal";
import { PageHeader } from "../components/PageHeader";
import { TransientNotice } from "../components/TransientNotice";
import { command } from "../lib/backend";
import { confirmDelete, requestConfirm } from "../lib/confirm";
import { riskyAttachmentExtension } from "../lib/riskyAttachments";
import { formatBeijingDateTime } from "../lib/timezone";
import { mailHtmlDocument, mailHtmlHasRemoteImages } from "../lib/mailHtml";
import { useUiStore } from "../store/ui";
import type {
  CursorPage,
  MailAccount,
  MailAccountSummary,
  MailAttachmentPersonalFileSaveResult,
  MailAuthType,
  MailComposeDraft,
  MailSendResult,
  MailConnectionTestResult,
  MailFolder,
  MailMessageDetail,
  MailThreadDetail,
  MailThreadSummary,
  MailOAuthAuthorizeResult,
  MailProvider,
  MailRuntimeSettings,
  MailSecurity,
  MailSyncResult,
  PersonalFileFolder,
} from "../types";

const PAGE_SIZE = 80;

interface ProviderPreset {
  label: string;
  host: string;
  port: number;
  security: MailSecurity;
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: MailSecurity;
  oauthRequired?: boolean;
  hint: string;
}

const providerPresets: Record<MailProvider, ProviderPreset> = {
  custom: { label: "自定义 IMAP / SMTP", host: "", port: 993, security: "tls", smtpHost: "", smtpPort: 465, smtpSecurity: "tls", hint: "填写 IMAP 与 SMTP 参数；两者共用同一份安全凭据。" },
  gmail: { label: "Gmail / Google Workspace", host: "imap.gmail.com", port: 993, security: "tls", smtpHost: "smtp.gmail.com", smtpPort: 465, smtpSecurity: "tls", hint: "客户端专用密码或 Google OAuth；发送使用 Gmail SMTP。" },
  outlook: { label: "Outlook / Microsoft 365", host: "outlook.office365.com", port: 993, security: "tls", smtpHost: "smtp.office365.com", smtpPort: 587, smtpSecurity: "starttls", oauthRequired: true, hint: "OAuth2 · 同时授权 IMAP 与 SMTP.Send。" },
  qq: { label: "QQ 邮箱", host: "imap.qq.com", port: 993, security: "tls", smtpHost: "smtp.qq.com", smtpPort: 465, smtpSecurity: "tls", hint: "启用 IMAP/SMTP，并使用同一客户端授权码。" },
  "163": { label: "网易 163 邮箱", host: "imap.163.com", port: 993, security: "tls", smtpHost: "smtp.163.com", smtpPort: 465, smtpSecurity: "tls", hint: "启用 IMAP/SMTP，并使用同一客户端授权码。" },
};

interface AccountDraft {
  id: string | null;
  displayName: string;
  email: string;
  provider: MailProvider;
  authType: MailAuthType;
  imapHost: string;
  imapPort: number;
  security: MailSecurity;
  username: string;
  smtpHost: string;
  smtpPort: number;
  smtpSecurity: MailSecurity;
  smtpUsername: string;
  password: string;
  oauthClientId: string;
  oauthClientSecret: string;
  oauthTenant: string;
  enabled: boolean;
}

function emptyDraft(): AccountDraft {
  return { id: null, displayName: "", email: "", provider: "custom", authType: "password", imapHost: "", imapPort: 993, security: "tls", username: "", smtpHost: "", smtpPort: 465, smtpSecurity: "tls", smtpUsername: "", password: "", oauthClientId: "", oauthClientSecret: "", oauthTenant: "common", enabled: true };
}

function accountToDraft(account: MailAccount): AccountDraft {
  return { id: account.id, displayName: account.displayName, email: account.email, provider: account.provider, authType: account.authType, imapHost: account.imapHost, imapPort: account.imapPort, security: account.security, username: account.username, smtpHost: account.smtpHost, smtpPort: account.smtpPort, smtpSecurity: account.smtpSecurity, smtpUsername: account.smtpUsername, password: "", oauthClientId: account.oauthClientId, oauthClientSecret: "", oauthTenant: account.oauthTenant || "common", enabled: account.enabled };
}

function providerUsesEmail(provider: MailProvider) {
  return provider !== "custom";
}

function personalFolderLabels(folders: PersonalFileFolder[]) {
  const byId = new Map(folders.map((folder) => [folder.id, folder]));
  const labels = new Map<string, string>();
  const resolve = (folder: PersonalFileFolder, visiting = new Set<string>()): string => {
    const existing = labels.get(folder.id);
    if (existing) return existing;
    if (visiting.has(folder.id)) return folder.name;
    visiting.add(folder.id);
    const parent = folder.parentId ? byId.get(folder.parentId) : undefined;
    const label = parent ? `${resolve(parent, visiting)} / ${folder.name}` : folder.name;
    labels.set(folder.id, label);
    return label;
  };
  folders.forEach((folder) => resolve(folder));
  return labels;
}

function statusLabel(account: MailAccount) {
  if (!account.enabled) return "已停用";
  if (account.syncStatus === "syncing") return `同步中 ${account.syncProgress}%`;
  if (account.syncStatus === "error") return "同步失败";
  if (account.lastTestStatus === "ok") return "连接正常";
  if (account.lastTestStatus === "error") return "连接失败";
  return "尚未测试";
}

function statusIcon(account: MailAccount) {
  if (!account.enabled) return <CircleOff size={14} />;
  if (account.syncStatus === "syncing") return <LoaderCircle className="spin" size={14} />;
  if (account.syncStatus === "error" || account.lastTestStatus === "error") return <AlertTriangle size={14} />;
  if (account.lastTestStatus === "ok") return <CheckCircle2 size={14} />;
  return <Server size={14} />;
}

const MAIL_SYSTEM_FOLDER_ORDER = ["inbox", "starred", "sent", "drafts", "archive", "all", "junk", "trash"] as const;

const MAIL_SYSTEM_FOLDER_LABELS: Record<string, string> = {
  inbox: "收件箱",
  starred: "已加星标",
  sent: "已发送",
  drafts: "草稿",
  archive: "归档",
  all: "所有邮件",
  junk: "垃圾邮件",
  trash: "废纸篓",
};

interface MailHtmlFrameProps {
  html: string;
  theme: "light" | "dark";
  allowRemoteImages: boolean;
  title: string;
}

function createMailFrameToken() {
  const bytes = new Uint32Array(4);
  crypto.getRandomValues(bytes);
  return `grc_${Array.from(bytes, (value) => value.toString(36)).join("_")}`;
}

function MailHtmlFrame({ html, theme, allowRemoteImages, title }: MailHtmlFrameProps) {
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const resizeObserverRef = useRef<ResizeObserver | null>(null);
  const frameCleanupRef = useRef<(() => void) | null>(null);
  const tokenRef = useRef("");
  const [frameHeight, setFrameHeight] = useState(300);
  if (!tokenRef.current) tokenRef.current = createMailFrameToken();
  const resizeToken = tokenRef.current;
  const srcDoc = useMemo(
    () => mailHtmlDocument(html, theme, allowRemoteImages, resizeToken),
    [allowRemoteImages, html, resizeToken, theme],
  );

  const clearFrameMeasurement = useCallback(() => {
    resizeObserverRef.current?.disconnect();
    resizeObserverRef.current = null;
    frameCleanupRef.current?.();
    frameCleanupRef.current = null;
  }, []);

  const measureFrameHeight = useCallback(() => {
    const frame = frameRef.current;
    if (!frame) return;
    try {
      const document = frame.contentDocument;
      if (!document?.documentElement || !document.body) return;
      const root = document.documentElement;
      const body = document.body;
      const measuredHeight = Math.max(
        root.scrollHeight,
        root.offsetHeight,
        root.getBoundingClientRect().height,
        body.scrollHeight,
        body.offsetHeight,
        body.getBoundingClientRect().height,
      );
      if (!Number.isFinite(measuredHeight) || measuredHeight <= 0) return;
      const nextHeight = Math.min(Math.max(Math.ceil(measuredHeight), 180), 200_000);
      setFrameHeight((current) => (current === nextHeight ? current : nextHeight));
    } catch {
      // A sandbox/origin regression should not break the mail reader. The
      // iframe keeps its safe fallback height and the next load can retry.
    }
  }, []);

  const handleFrameLoad = useCallback(() => {
    clearFrameMeasurement();
    const frame = frameRef.current;
    if (!frame) return;

    let document: Document | null = null;
    try {
      document = frame.contentDocument;
    } catch {
      return;
    }
    if (!document?.documentElement || !document.body) return;

    const measure = () => measureFrameHeight();
    measure();

    if (typeof ResizeObserver !== "undefined") {
      const observer = new ResizeObserver(measure);
      observer.observe(document.documentElement);
      observer.observe(document.body);
      resizeObserverRef.current = observer;
    }

    document.addEventListener("load", measure, true);

    // 邮件正文里的链接交给系统浏览器打开：iframe 不再需要 allow-popups
    // （尤其不需要 allow-popups-to-escape-sandbox，那会让点开的窗口脱离沙箱）。
    // 注意事件目标来自 iframe 自己的 realm，不能用父文档的 Element 构造函数判断。
    const openExternalLink = (event: MouseEvent) => {
      const target = event.target as Element | null;
      if (!target || typeof target.closest !== "function") return;
      const anchor = target.closest("a[href]");
      if (!anchor) return;
      const href = anchor.getAttribute("href") ?? "";
      event.preventDefault();
      event.stopPropagation();
      if (!/^https?:\/\//i.test(href)) return;
      void openUrl(href).catch(() => undefined);
    };
    document.addEventListener("click", openExternalLink, true);

    const firstFrame = window.requestAnimationFrame(measure);
    let nestedFrame: number | null = null;
    const secondFrame = window.requestAnimationFrame(() => {
      nestedFrame = window.requestAnimationFrame(measure);
    });
    const settleTimer = window.setTimeout(measure, 120);
    const lateTimer = window.setTimeout(measure, 600);
    void document.fonts?.ready.then(measure).catch(() => undefined);

    frameCleanupRef.current = () => {
      document?.removeEventListener("load", measure, true);
      document?.removeEventListener("click", openExternalLink, true);
      window.cancelAnimationFrame(firstFrame);
      window.cancelAnimationFrame(secondFrame);
      if (nestedFrame !== null) window.cancelAnimationFrame(nestedFrame);
      window.clearTimeout(settleTimer);
      window.clearTimeout(lateTimer);
    };
  }, [clearFrameMeasurement, measureFrameHeight]);

  useEffect(() => {
    setFrameHeight(300);
    clearFrameMeasurement();
  }, [clearFrameMeasurement, srcDoc]);

  useEffect(() => () => clearFrameMeasurement(), [clearFrameMeasurement]);

  return (
    <iframe
      ref={frameRef}
      className="mail-html-frame mail-thread-message-frame"
      title={title}
      sandbox="allow-same-origin"
      scrolling="no"
      style={{ height: `${frameHeight}px`, maxHeight: "none" }}
      srcDoc={srcDoc}
      onLoad={handleFrameLoad}
    />
  );
}

function cleanMailFolderName(name: string) {
  let value = name.trim();
  value = value.replace(/^\[(?:Gmail|Google Mail)\](?:[/.]|$)/i, "");
  const lower = value.toLowerCase();
  if (lower === "inbox") return "收件箱";
  if (["sent", "sent messages", "sent mail"].includes(lower) || value === "已发邮件") return "已发送";
  if (["draft", "drafts"].includes(lower)) return "草稿";
  if (["archive", "archives"].includes(lower) || value === "归档") return "归档";
  if (["trash", "deleted", "deleted messages", "deleted items"].includes(lower) || ["已删除", "已删除邮件", "垃圾箱", "回收站"].includes(value)) return "废纸篓";
  if (["junk", "spam", "junk email"].includes(lower)) return "垃圾邮件";
  if (["all mail", "all"].includes(lower)) return "所有邮件";
  if (["starred", "flagged"].includes(lower)) return "已加星标";
  return value || name;
}

function folderPresentation(folder: MailFolder) {
  if (folder.specialUse && MAIL_SYSTEM_FOLDER_LABELS[folder.specialUse]) {
    return { label: MAIL_SYSTEM_FOLDER_LABELS[folder.specialUse], depth: 0, title: folder.remoteName };
  }
  const withoutNamespace = folder.displayName.trim().replace(/^\[(?:Gmail|Google Mail)\](?:[/.]|$)/i, "");
  const delimiter = folder.delimiter && folder.delimiter !== "NIL" ? folder.delimiter : "/";
  const escapedDelimiter = delimiter.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const parts = withoutNamespace.split(new RegExp(`${escapedDelimiter}|/`)).map((item) => item.trim()).filter(Boolean);
  const label = cleanMailFolderName(parts.at(-1) || withoutNamespace || folder.displayName);
  return { label, depth: Math.min(Math.max(parts.length - 1, 0), 2), title: cleanMailFolderName(withoutNamespace || folder.displayName) };
}

function folderPreference(folder: MailFolder, provider: MailProvider | undefined) {
  let score = folder.selectable ? 1000 : 0;
  if (folder.specialUse === "inbox" && folder.remoteName.toLowerCase() === "inbox") score += 200;
  if (provider === "gmail" && /^\[(?:Gmail|Google Mail)\][/.]/i.test(folder.remoteName)) score += 120;
  score += Math.min(Math.max(folder.messageCount, 0), 50);
  score += Math.min(Math.max(folder.unreadCount, 0), 20);
  return score;
}

function organizeMailFolders(folders: MailFolder[], provider: MailProvider | undefined) {
  const systemByType = new Map<string, MailFolder>();
  const custom: MailFolder[] = [];
  for (const folder of folders) {
    if (!folder.selectable) continue;
    if (MAIL_SYSTEM_FOLDER_ORDER.includes(folder.specialUse as (typeof MAIL_SYSTEM_FOLDER_ORDER)[number])) {
      const current = systemByType.get(folder.specialUse);
      if (!current || folderPreference(folder, provider) > folderPreference(current, provider)) {
        systemByType.set(folder.specialUse, folder);
      }
    } else {
      custom.push(folder);
    }
  }
  const system = MAIL_SYSTEM_FOLDER_ORDER.flatMap((specialUse) => {
    const folder = systemByType.get(specialUse);
    return folder ? [folder] : [];
  });
  custom.sort((left, right) => folderPresentation(left).title.localeCompare(folderPresentation(right).title, "zh-CN", { numeric: true, sensitivity: "base" }));
  return { system, custom };
}

function MailFolderGlyph({ specialUse }: { specialUse: string }) {
  if (specialUse === "inbox") return <Inbox size={15} />;
  if (specialUse === "starred") return <Star size={15} />;
  if (specialUse === "sent") return <Send size={15} />;
  if (specialUse === "drafts") return <FileText size={15} />;
  if (specialUse === "archive" || specialUse === "all") return <Archive size={15} />;
  if (specialUse === "junk") return <ShieldAlert size={15} />;
  if (specialUse === "trash") return <Trash2 size={15} />;
  return <Folder size={15} />;
}

type UnifiedMailView = "inbox" | "unread" | "starred" | "sent" | "drafts" | "archive" | "trash";

const UNIFIED_MAIL_VIEW_LABELS: Record<UnifiedMailView, string> = {
  inbox: "统一收件箱",
  unread: "未读",
  starred: "星标",
  sent: "已发送",
  drafts: "草稿",
  archive: "已归档",
  trash: "废纸篓",
};


type MailAdvancedTriState = "any" | "yes" | "no";
type MailAdvancedReadState = "any" | "unread" | "read";
type MailAdvancedStarState = "any" | "starred" | "unstarred";

interface MailAdvancedSearchDraft {
  keywords: string;
  from: string;
  to: string;
  subject: string;
  attachment: string;
  after: string;
  before: string;
  hasAttachment: MailAdvancedTriState;
  readState: MailAdvancedReadState;
  starState: MailAdvancedStarState;
}

const emptyMailAdvancedSearch = (): MailAdvancedSearchDraft => ({
  keywords: "",
  from: "",
  to: "",
  subject: "",
  attachment: "",
  after: "",
  before: "",
  hasAttachment: "any",
  readState: "any",
  starState: "any",
});

function splitMailSearchTokens(query: string) {
  const tokens: string[] = [];
  let current = "";
  let quoted = false;
  let escaped = false;
  for (const character of query) {
    if (escaped) {
      current += character;
      escaped = false;
      continue;
    }
    if (character === "\\" && quoted) {
      escaped = true;
      continue;
    }
    if (character === '"') {
      quoted = !quoted;
      continue;
    }
    if (/\s/.test(character) && !quoted) {
      if (current.trim()) tokens.push(current.trim());
      current = "";
      continue;
    }
    current += character;
  }
  if (escaped) current += "\\";
  if (current.trim()) tokens.push(current.trim());
  return tokens;
}

function quoteMailSearchValue(value: string) {
  const trimmed = value.trim();
  if (!trimmed) return "";
  if (!/\s/.test(trimmed)) return trimmed;
  return `"${trimmed.replaceAll("\\", "\\\\").replaceAll('"', '\\"')}"`;
}

function parseMailAdvancedSearch(query: string): MailAdvancedSearchDraft {
  const next = emptyMailAdvancedSearch();
  const free: string[] = [];
  for (const token of splitMailSearchTokens(query)) {
    const separator = token.indexOf(":");
    if (separator <= 0) {
      free.push(token);
      continue;
    }
    const key = token.slice(0, separator).toLowerCase();
    const value = token.slice(separator + 1).trim();
    if (!value) {
      free.push(token);
      continue;
    }
    if (key === "from") next.from = value;
    else if (key === "to") next.to = value;
    else if (key === "subject") next.subject = value;
    else if (key === "attachment" || key === "filename") next.attachment = value;
    else if (key === "after") next.after = value;
    else if (key === "before") next.before = value;
    else if (key === "has" && ["attachment", "attachments"].includes(value.toLowerCase())) next.hasAttachment = "yes";
    else if (key === "has" && ["noattachment", "no-attachment", "none"].includes(value.toLowerCase())) next.hasAttachment = "no";
    else if (key === "is" && value.toLowerCase() === "unread") next.readState = "unread";
    else if (key === "is" && value.toLowerCase() === "read") next.readState = "read";
    else if (key === "is" && value.toLowerCase() === "starred") next.starState = "starred";
    else if (key === "is" && value.toLowerCase() === "unstarred") next.starState = "unstarred";
    else free.push(token);
  }
  next.keywords = free.join(" ");
  return next;
}

function buildMailAdvancedSearch(filters: MailAdvancedSearchDraft) {
  const tokens = splitMailSearchTokens(filters.keywords);
  const add = (key: string, value: string) => {
    const quoted = quoteMailSearchValue(value);
    if (quoted) tokens.push(`${key}:${quoted}`);
  };
  add("from", filters.from);
  add("to", filters.to);
  add("subject", filters.subject);
  add("attachment", filters.attachment);
  if (filters.after) tokens.push(`after:${filters.after}`);
  if (filters.before) tokens.push(`before:${filters.before}`);
  if (filters.hasAttachment === "yes") tokens.push("has:attachment");
  if (filters.hasAttachment === "no") tokens.push("has:noattachment");
  if (filters.readState !== "any") tokens.push(`is:${filters.readState}`);
  if (filters.starState !== "any") tokens.push(`is:${filters.starState}`);
  return tokens.join(" ");
}

function mailSearchHighlightTerms(query: string) {
  const terms: string[] = [];
  for (const token of splitMailSearchTokens(query)) {
    const separator = token.indexOf(":");
    if (separator <= 0) {
      terms.push(token);
      continue;
    }
    const key = token.slice(0, separator).toLowerCase();
    const value = token.slice(separator + 1).trim();
    if (["from", "to", "cc", "subject", "attachment", "filename"].includes(key) && value) terms.push(value);
  }
  return [...new Set(terms.map((item) => item.trim()).filter(Boolean))].slice(0, 12);
}

function HighlightedMailText({ text, terms }: { text: string; terms: string[] }) {
  if (!text || terms.length === 0) return <>{text}</>;
  const escaped = [...terms]
    .sort((left, right) => right.length - left.length)
    .map((term) => term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (!escaped.length) return <>{text}</>;
  const pattern = new RegExp(`(${escaped.join("|")})`, "gi");
  const normalized = new Set(terms.map((term) => term.toLocaleLowerCase()));
  return <>{text.split(pattern).map((part, index) => normalized.has(part.toLocaleLowerCase()) ? <mark key={`${part}-${index}`} className="mail-search-highlight">{part}</mark> : part)}</>;
}

export function MailManagerPage() {
  const theme = useUiStore((state) => state.theme);
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const requestedMessageId = searchParams.get("message");
  const [summary, setSummary] = useState<MailAccountSummary | null>(null);
  const [accounts, setAccounts] = useState<MailAccount[]>([]);
  const [folders, setFolders] = useState<MailFolder[]>([]);
  const [threads, setThreads] = useState<MailThreadSummary[]>([]);
  const [composeDrafts, setComposeDrafts] = useState<MailComposeDraft[]>([]);
  const [composeDraft, setComposeDraft] = useState<MailComposeDraft | null>(null);
  const [composeOpen, setComposeOpen] = useState(false);
  const [signatureAccount, setSignatureAccount] = useState<MailAccount | null>(null);
  const [threadDetail, setThreadDetail] = useState<MailThreadDetail | null>(null);
  const [expandedThreadMessageIds, setExpandedThreadMessageIds] = useState<Set<string>>(() => new Set());
  const [remoteImageMessageIds, setRemoteImageMessageIds] = useState<Set<string>>(() => new Set());
  const [threadAction, setThreadAction] = useState<"read" | "star" | "archive" | "trash" | "restore" | "delete" | null>(null);
  const [detail, setDetail] = useState<MailMessageDetail | null>(null);
  const [messageTotal, setMessageTotal] = useState(0);
  const [selectedAccountId, setSelectedAccountId] = useState<string | null>(null);
  const [selectedFolderId, setSelectedFolderId] = useState<string | null>(null);
  const [selectedUnifiedView, setSelectedUnifiedView] = useState<UnifiedMailView | null>("inbox");
  const [selectedThreadId, setSelectedThreadId] = useState<string | null>(null);
  const [selectedMessageId, setSelectedMessageId] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [advancedSearchOpen, setAdvancedSearchOpen] = useState(false);
  const [advancedSearch, setAdvancedSearch] = useState<MailAdvancedSearchDraft>(emptyMailAdvancedSearch);
  const [recentSearches, setRecentSearches] = useState<string[]>(() => {
    try {
      const stored = window.localStorage.getItem("grc.mail.recentSearches.v1");
      const parsed = stored ? JSON.parse(stored) : [];
      return Array.isArray(parsed) ? parsed.filter((item): item is string => typeof item === "string").slice(0, 8) : [];
    } catch { return []; }
  });
  const [unreadOnly, setUnreadOnly] = useState(false);
  const [starredOnly, setStarredOnly] = useState(false);
  const [loading, setLoading] = useState(true);
  const [messageLoading, setMessageLoading] = useState(false);
  const [messageLoadingMore, setMessageLoadingMore] = useState(false);
  const [activeSyncTask, setActiveSyncTask] = useState<{ accountId: string; taskId: string } | null>(null);
  const [syncingAll, setSyncingAll] = useState(false);
  const [refreshEpoch, setRefreshEpoch] = useState(0);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [accountOpen, setAccountOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [accountMenu, setAccountMenu] = useState<{ account: MailAccount; anchor: HTMLElement } | null>(null);
  const [headerMenuAnchor, setHeaderMenuAnchor] = useState<HTMLElement | null>(null);
  const [draft, setDraft] = useState<AccountDraft>(emptyDraft);
  const [settings, setSettings] = useState<MailRuntimeSettings | null>(null);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [testResult, setTestResult] = useState<MailConnectionTestResult | null>(null);
  const [testError, setTestError] = useState("");
  const [personalSaveAttachment, setPersonalSaveAttachment] = useState<{ id: string; name: string } | null>(null);
  const [personalFolders, setPersonalFolders] = useState<PersonalFileFolder[]>([]);
  const [personalFolderId, setPersonalFolderId] = useState("");
  const [personalFolderLoading, setPersonalFolderLoading] = useState(false);
  const [personalSaving, setPersonalSaving] = useState(false);
  const [messageAction, setMessageAction] = useState<"read" | "star" | "archive" | "trash" | "restore" | "delete" | null>(null);
  const foundationRequest = useRef(0);
  const folderRequest = useRef(0);
  const messageRequest = useRef(0);
  const detailRequest = useRef(0);
  const detailPaneRef = useRef<HTMLDivElement | null>(null);
  const aliveRef = useRef(true);
  const activeSyncTaskRef = useRef<{ accountId: string; taskId: string } | null>(null);

  const personalFolderLabelMap = useMemo(() => personalFolderLabels(personalFolders), [personalFolders]);
  const personalFolderOptions = useMemo(() => [...personalFolders].sort((left, right) => {
    const leftLabel = personalFolderLabelMap.get(left.id) ?? left.name;
    const rightLabel = personalFolderLabelMap.get(right.id) ?? right.name;
    return leftLabel.localeCompare(rightLabel, "zh-CN", { numeric: true, sensitivity: "base" });
  }), [personalFolders, personalFolderLabelMap]);

  const selectedAccount = useMemo(() => accounts.find((item) => item.id === selectedAccountId) ?? null, [accounts, selectedAccountId]);
  const organizedFolders = useMemo(() => organizeMailFolders(folders, selectedAccount?.provider), [folders, selectedAccount?.provider]);
  const serverAllMailFolder = organizedFolders.system.find((folder) => folder.specialUse === "all") ?? null;
  const unifiedFolderSpecialUse = selectedAccountId === null && selectedUnifiedView && !(["unread", "starred"] as UnifiedMailView[]).includes(selectedUnifiedView)
    ? selectedUnifiedView
    : null;
  const effectiveUnreadOnly = unreadOnly || (selectedAccountId === null && selectedUnifiedView === "unread");
  const effectiveStarredOnly = starredOnly || (selectedAccountId === null && selectedUnifiedView === "starred");
  const isLocalDraftView = selectedAccountId === null && selectedUnifiedView === "drafts";
  const searchHighlightTerms = useMemo(() => mailSearchHighlightTerms(query), [query]);
  const filteredComposeDrafts = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return composeDrafts;
    return composeDrafts.filter((item) => `${item.subject} ${item.to.join(" ")} ${item.cc.join(" ")} ${item.bodyText}`.toLowerCase().includes(needle));
  }, [composeDrafts, query]);
  const detailScrollKey = detail && threadDetail ? `${detail.message.accountId}:${threadDetail.threadKey}` : "";

  useEffect(() => {
    if (detailScrollKey) detailPaneRef.current?.scrollTo({ top: 0, behavior: "auto" });
  }, [detailScrollKey]);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      const activeTask = activeSyncTaskRef.current;
      if (activeTask) {
        void command<boolean>("long_task_cancel", { taskId: activeTask.taskId }).catch(() => undefined);
      }
      foundationRequest.current += 1;
      folderRequest.current += 1;
      messageRequest.current += 1;
      detailRequest.current += 1;
    };
  }, []);

  useEffect(() => {
    activeSyncTaskRef.current = activeSyncTask;
  }, [activeSyncTask]);

  useEffect(() => {
    if (selectedAccountId === null && selectedUnifiedView === null) setSelectedUnifiedView("inbox");
  }, [selectedAccountId, selectedUnifiedView]);

  useEffect(() => {
    if (!selectedFolderId) return;
    const visibleFolders = [...organizedFolders.system, ...organizedFolders.custom];
    if (visibleFolders.some((folder) => folder.id === selectedFolderId)) return;
    const hiddenSelection = folders.find((folder) => folder.id === selectedFolderId);
    const replacement = hiddenSelection?.specialUse
      ? organizedFolders.system.find((folder) => folder.specialUse === hiddenSelection.specialUse)
      : organizedFolders.system.find((folder) => folder.specialUse === "inbox");
    setSelectedFolderId(replacement?.id ?? organizedFolders.system.find((folder) => folder.specialUse === "inbox")?.id ?? null);
  }, [folders, organizedFolders.custom, organizedFolders.system, selectedFolderId]);

  const loadFoundation = useCallback(async () => {
    const request = ++foundationRequest.current;
    setLoading(true);
    try {
      const [nextSummary, nextAccounts, nextSettings] = await Promise.all([
        command<MailAccountSummary>("mail_accounts_summary"),
        command<MailAccount[]>("mail_accounts_list"),
        command<MailRuntimeSettings>("mail_settings_get"),
      ]);
      if (!aliveRef.current || request !== foundationRequest.current) return;
      setSummary(nextSummary);
      setAccounts(nextAccounts);
      setSettings(nextSettings);
      setSelectedAccountId((current) => current && nextAccounts.some((item) => item.id === current) ? current : null);
    } catch (cause) {
      if (aliveRef.current && request === foundationRequest.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      if (aliveRef.current && request === foundationRequest.current) setLoading(false);
    }
  }, []);

  const loadFolders = useCallback(async (accountId: string | null) => {
    const request = ++folderRequest.current;
    if (!accountId) {
      if (aliveRef.current) {
        setFolders([]);
        setSelectedFolderId(null);
      }
      return;
    }
    try {
      const next = await command<MailFolder[]>("mail_folders_list", { accountId });
      if (!aliveRef.current || request !== folderRequest.current) return;
      setFolders(next);
      setSelectedFolderId((current) => current && next.some((item) => item.id === current) ? current : next.find((item) => item.specialUse === "inbox")?.id ?? null);
    } catch (cause) {
      if (aliveRef.current && request === folderRequest.current) setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, []);

  const loadMessages = useCallback(async (offset = 0) => {
    const request = ++messageRequest.current;
    if (offset === 0) { setMessageLoading(true); setMessageLoadingMore(false); }
    else setMessageLoadingMore(true);
    try {
      if (selectedAccountId === null && selectedUnifiedView === "drafts") {
        const drafts = await command<MailComposeDraft[]>("mail_compose_drafts_list", { accountId: null });
        if (!aliveRef.current || request !== messageRequest.current) return;
        setComposeDrafts(drafts);
        setThreads([]);
        setSelectedThreadId(null);
        setThreadDetail(null);
        setExpandedThreadMessageIds(new Set());
        setDetail(null);
        setSelectedMessageId(null);
        setMessageTotal(drafts.length);
        return;
      }
      setComposeDrafts([]);
      const result = await command<CursorPage<MailThreadSummary>>("mail_threads_list", {
        args: {
          accountId: selectedAccountId,
          folderId: selectedFolderId,
          folderSpecialUse: unifiedFolderSpecialUse,
          query,
          unreadOnly: effectiveUnreadOnly,
          starredOnly: effectiveStarredOnly,
          offset,
          limit: PAGE_SIZE,
        },
      });
      if (!aliveRef.current || request !== messageRequest.current) return;
      if (offset === 0) {
        setThreads(result.items);
        setSelectedThreadId((current) => requestedMessageId || (current && result.items.some((item) => item.id === current) ? current : result.items[0]?.id ?? null));
      } else {
        setThreads((current) => {
          const known = new Set(current.map((item) => `${item.accountId}\u001f${item.threadKey}`));
          return [...current, ...result.items.filter((item) => !known.has(`${item.accountId}\u001f${item.threadKey}`))];
        });
      }
      setMessageTotal(result.total);
    } catch (cause) {
      if (aliveRef.current && request === messageRequest.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (aliveRef.current && request === messageRequest.current) {
        if (offset === 0) setMessageLoading(false);
        else setMessageLoadingMore(false);
      }
    }
  }, [effectiveStarredOnly, effectiveUnreadOnly, query, requestedMessageId, selectedAccountId, selectedFolderId, unifiedFolderSpecialUse]);

  const selectThreadMessage = useCallback((next: MailMessageDetail, threadKey: string) => {
    const messageId = next.message.id;
    setSelectedMessageId(messageId);
    setExpandedThreadMessageIds((current) => {
      if (current.has(messageId)) return current;
      const nextIds = new Set(current);
      nextIds.add(messageId);
      return nextIds;
    });
    if (next.message.isRead) {
      setDetail(next);
      return;
    }

    // Opening an unread message should feel instantaneous. Update the local UI first;
    // the command already persists the desired state locally before attempting IMAP.
    setDetail({ ...next, message: { ...next.message, isRead: true } });
    setThreadDetail((current) => {
      if (!current || current.threadKey !== threadKey) return current;
      const messages = current.messages.map((item) => item.message.id === messageId ? { ...item, message: { ...item.message, isRead: true } } : item);
      return { ...current, messages, unreadCount: messages.filter((item) => !item.message.isRead).length };
    });
    setThreads((items) => items.map((item) => {
      if (item.threadKey !== threadKey || item.accountId !== next.message.accountId) return item;
      const unreadCount = Math.max(0, item.unreadCount - 1);
      return { ...item, unreadCount, isRead: unreadCount === 0 };
    }));

    void command<boolean>("mail_message_set_read", { input: { id: messageId, value: true } })
      .catch((cause) => {
        if (aliveRef.current) setNotice(`邮件已在本地标为已读；后台队列提交失败：${cause instanceof Error ? cause.message : String(cause)}`);
      });
  }, []);

  const loadThread = useCallback(async (threadId: string | null) => {
    const request = ++detailRequest.current;
    if (!threadId) {
      if (aliveRef.current) {
        setThreadDetail(null);
        setDetail(null);
        setSelectedMessageId(null);
      }
      return;
    }
    try {
      const next = await command<MailThreadDetail>("mail_thread_get", { id: threadId });
      if (!aliveRef.current || request !== detailRequest.current) return;
      setThreadDetail(next);
      const requested = requestedMessageId ? next.messages.find((item) => item.message.id === requestedMessageId) : undefined;
      const selected = next.messages.find((item) => item.message.id === threadId);
      const latest = next.messages.at(-1) ?? null;
      const active = requested ?? selected ?? latest;
      setExpandedThreadMessageIds(new Set(active ? [active.message.id] : []));
      if (active) selectThreadMessage(active, next.threadKey);
      else {
        setSelectedMessageId(null);
        setDetail(null);
      }
    } catch (cause) {
      if (aliveRef.current && request === detailRequest.current) setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, [requestedMessageId, selectThreadMessage]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    void listen("mail-background-sync-finished", () => {
      if (!disposed) setRefreshEpoch((current) => current + 1);
    }).then((dispose) => {
      if (disposed) dispose();
      else unlisten = dispose;
    }).catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => { void loadFoundation(); }, [loadFoundation, refreshEpoch]);
  useEffect(() => { void loadFolders(selectedAccountId); }, [loadFolders, refreshEpoch, selectedAccountId]);
  useEffect(() => {
    const timer = window.setTimeout(() => void loadMessages(0), 220);
    return () => window.clearTimeout(timer);
  }, [loadMessages, refreshEpoch]);
  useEffect(() => { void loadThread(selectedThreadId); }, [loadThread, selectedThreadId]);

  const threadAttachments = useMemo(() => threadDetail?.messages.flatMap((message) =>
    message.attachments.map((attachment) => ({ message, attachment })),
  ) ?? [], [threadDetail]);

  const threadAllRead = Boolean(threadDetail && threadDetail.unreadCount === 0);
  const threadAllStarred = Boolean(threadDetail?.messages.length && threadDetail.messages.every((item) => item.message.isStarred));
  const threadHasTrashMessages = Boolean(threadDetail?.messages.some((item) => item.message.folderSpecialUse === "trash"));
  const threadHasArchivableMessages = Boolean(threadDetail?.messages.some((item) => !["sent", "drafts", "archive", "all", "trash"].includes(item.message.folderSpecialUse)));
  const threadHasTrashableMessages = Boolean(threadDetail?.messages.some((item) => !["trash", "drafts"].includes(item.message.folderSpecialUse)));

  const rememberMailSearch = useCallback((value: string) => {
    const trimmed = value.trim();
    if (!trimmed) return;
    setRecentSearches((current) => {
      const next = [trimmed, ...current.filter((item) => item !== trimmed)].slice(0, 8);
      try { window.localStorage.setItem("grc.mail.recentSearches.v1", JSON.stringify(next)); } catch { /* storage is optional */ }
      return next;
    });
  }, []);

  const openAdvancedSearch = () => {
    setAdvancedSearch(parseMailAdvancedSearch(query));
    setAdvancedSearchOpen((current) => !current);
  };

  const applyAdvancedSearch = () => {
    const next = buildMailAdvancedSearch(advancedSearch);
    setQuery(next);
    rememberMailSearch(next);
    setAdvancedSearchOpen(false);
  };

  const clearMailSearch = () => {
    setQuery("");
    setAdvancedSearch(emptyMailAdvancedSearch());
    setAdvancedSearchOpen(false);
  };

  const refreshAll = () => setRefreshEpoch((current) => current + 1);

  const selectUnifiedView = (view: UnifiedMailView) => {
    setSelectedUnifiedView(view);
    setSelectedAccountId(null);
    setSelectedFolderId(null);
    setUnreadOnly(false);
    setStarredOnly(false);
  };

  const selectAccount = (accountId: string) => {
    setSelectedUnifiedView(null);
    setSelectedAccountId(accountId);
  };

  const payload = () => ({
    id: draft.id, displayName: draft.displayName, email: draft.email, provider: draft.provider,
    authType: draft.authType, imapHost: draft.imapHost, imapPort: Number(draft.imapPort),
    security: draft.security, username: providerUsesEmail(draft.provider) ? draft.email.trim() : draft.username.trim(),
    smtpHost: draft.smtpHost, smtpPort: Number(draft.smtpPort), smtpSecurity: draft.smtpSecurity,
    smtpUsername: providerUsesEmail(draft.provider) ? draft.email.trim() : draft.smtpUsername.trim(),
    password: draft.password || null, oauthClientId: draft.oauthClientId || null,
    oauthClientSecret: draft.oauthClientSecret || null, oauthTenant: draft.oauthTenant || "common", enabled: draft.enabled,
  });

  const connectionPayload = () => ({ ...payload(), accountId: draft.id });

  const openCreate = () => { setDraft(emptyDraft()); setTestResult(null); setTestError(""); setAccountOpen(true); };
  const openEdit = (account: MailAccount) => { setDraft(accountToDraft(account)); setTestResult(null); setTestError(""); setAccountOpen(true); };
  const applyProvider = (provider: MailProvider) => {
    const preset = providerPresets[provider];
    setDraft((current) => ({ ...current, provider, authType: preset.oauthRequired ? "oauth2" : current.authType, imapHost: preset.host, imapPort: preset.port, security: preset.security, username: providerUsesEmail(provider) ? current.email : current.username, smtpHost: preset.smtpHost, smtpPort: preset.smtpPort, smtpSecurity: preset.smtpSecurity, smtpUsername: providerUsesEmail(provider) ? current.email : current.smtpUsername }));
  };

  const testConnection = async () => {
    setTesting(true); setTestError(""); setTestResult(null);
    try { setTestResult(await command<MailConnectionTestResult>("mail_account_test", { input: connectionPayload() })); }
    catch (cause) { setTestError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setTesting(false); }
  };

  const saveAccount = async () => {
    setSaving(true); setTestError("");
    try {
      const id = await command<string>("mail_account_save", { input: payload() });
      setSelectedUnifiedView(null); setSelectedAccountId(id); setAccountOpen(false); await loadFoundation();
      setNotice("邮箱账号已保存。可点击同步按钮拉取邮件。");
    } catch (cause) { setTestError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setSaving(false); }
  };

  const authorizeOAuth = async () => {
    setSaving(true); setTestError("");
    try {
      const result = await command<MailOAuthAuthorizeResult>("mail_account_oauth_authorize", { input: payload() });
      setSelectedUnifiedView(null); setSelectedAccountId(result.accountId); setAccountOpen(false); await loadFoundation();
      setNotice("OAuth2 授权成功，账号已保存。");
    } catch (cause) { setTestError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setSaving(false); }
  };

  const syncAccount = async (accountId: string, history = false) => {
    const taskId = crypto.randomUUID();
    setActiveSyncTask({ accountId, taskId }); setError(""); setNotice("");
    try {
      const result = await command<MailSyncResult>("mail_account_sync", { input: { accountId, history, taskId } });
      if (!aliveRef.current) return;
      setNotice(`同步完成：新增 ${result.messagesAdded} 封，更新 ${result.messagesUpdated} 封${result.warning ? `；${result.warning}` : ""}`);
      setRefreshEpoch((current) => current + 1);
    } catch (cause) {
      if (!aliveRef.current) return;
      const message = cause instanceof Error ? cause.message : String(cause);
      if (message.includes("已取消")) setNotice("邮箱同步已取消。");
      else setError(message);
    } finally {
      if (aliveRef.current) {
        setActiveSyncTask((current) => current?.taskId === taskId ? null : current);
      }
    }
  };

  const cancelSync = async () => {
    if (!activeSyncTask) return;
    try {
      const accepted = await command<boolean>("long_task_cancel", { taskId: activeSyncTask.taskId });
      if (aliveRef.current) setNotice(accepted ? "正在取消邮箱同步…" : "同步任务已经结束。");
    } catch (cause) {
      if (aliveRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const syncAll = async () => {
    setSyncingAll(true); setError(""); setNotice("");
    try {
      const results = await command<MailSyncResult[]>("mail_sync_all");
      if (!aliveRef.current) return;
      const added = results.reduce((total, item) => total + item.messagesAdded, 0);
      const updated = results.reduce((total, item) => total + item.messagesUpdated, 0);
      const warnings = results.map((item) => item.warning).filter(Boolean);
      setNotice(`全部账号同步完成：新增 ${added} 封，更新 ${updated} 封${warnings.length ? `；${warnings.join("；")}` : ""}`);
      setRefreshEpoch((current) => current + 1);
    } catch (cause) {
      if (aliveRef.current) setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (aliveRef.current) setSyncingAll(false);
    }
  };

  const deleteAccount = async (account: MailAccount) => {
    if (!await confirmDelete(`删除邮箱账号“${account.displayName}”？本地邮件缓存会删除，但服务器邮件不会删除。`)) return;
    try { await command("mail_account_delete", { id: account.id }); setSelectedUnifiedView("inbox"); setSelectedAccountId(null); await loadFoundation(); }
    catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
  };

  const toggleAccount = async (account: MailAccount) => {
    setError("");
    try {
      await command("mail_account_set_enabled", { input: { id: account.id, enabled: !account.enabled } });
      await loadFoundation();
      setNotice(`${account.displayName} 已${account.enabled ? "停用" : "启用"}。`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const toggleRead = async () => {
    if (!detail || messageAction) return;
    const previousValue = detail.message.isRead;
    const value = !previousValue;
    const messageId = detail.message.id;
    const threadKey = threadDetail?.threadKey;
    const accountId = detail.message.accountId;
    setMessageAction("read");
    setError("");
    setNotice(value ? "已标为已读；已加入后台同步队列。" : "已标为未读；已加入后台同步队列。");

    // Optimistic UI: reflect the local state immediately instead of waiting for a
    // fresh PowerShell/IMAP connection to complete.
    setDetail((current) => current?.message.id === messageId ? { ...current, message: { ...current.message, isRead: value } } : current);
    if (threadKey) {
      setThreadDetail((current) => {
        if (!current || current.threadKey !== threadKey) return current;
        const messages = current.messages.map((item) => item.message.id === messageId ? { ...item, message: { ...item.message, isRead: value } } : item);
        return { ...current, messages, unreadCount: messages.filter((item) => !item.message.isRead).length };
      });
      setThreads((items) => items.map((item) => {
        if (item.threadKey !== threadKey || item.accountId !== accountId || previousValue === value) return item;
        const unreadCount = Math.max(0, item.unreadCount + (value ? -1 : 1));
        return { ...item, unreadCount, isRead: unreadCount === 0 };
      }));
    }

    try {
      await command<boolean>("mail_message_set_read", { input: { id: messageId, value } });
      setNotice(value ? "已标为已读；服务器正在后台同步。" : "已标为未读；服务器正在后台同步。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setRefreshEpoch((current) => current + 1);
    } finally {
      setMessageAction(null);
    }
  };

  const toggleStar = async () => {
    if (!detail || messageAction) return;
    const value = !detail.message.isStarred;
    const messageId = detail.message.id;
    const threadKey = threadDetail?.threadKey;
    const accountId = detail.message.accountId;
    const otherStarred = threadDetail?.messages.some((item) => item.message.id !== messageId && item.message.isStarred) ?? false;
    setMessageAction("star");
    setError("");
    setNotice(value ? "已添加星标；已加入后台同步队列。" : "已取消星标；已加入后台同步队列。");

    setDetail((current) => current?.message.id === messageId ? { ...current, message: { ...current.message, isStarred: value } } : current);
    if (threadKey) {
      setThreadDetail((current) => current?.threadKey === threadKey ? { ...current, messages: current.messages.map((item) => item.message.id === messageId ? { ...item, message: { ...item.message, isStarred: value } } : item) } : current);
      setThreads((items) => items.map((item) => item.threadKey === threadKey && item.accountId === accountId ? { ...item, isStarred: value || otherStarred } : item));
    }

    try {
      await command<boolean>("mail_message_set_starred", { input: { id: messageId, value } });
      setNotice(value ? "已添加星标；服务器正在后台同步。" : "已取消星标；服务器正在后台同步。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setRefreshEpoch((current) => current + 1);
    } finally {
      setMessageAction(null);
    }
  };

  const moveCurrentMessage = async (destination: "archive" | "trash" | "inbox") => {
    if (!detail || messageAction) return;
    const action = destination === "archive" ? "archive" : destination === "trash" ? "trash" : "restore";
    setMessageAction(action);
    setError("");
    try {
      await command("mail_message_move", { input: { id: detail.message.id, destination } });
      setNotice(destination === "archive" ? "当前邮件已加入后台归档队列。" : destination === "trash" ? "当前邮件已加入后台废纸篓队列。" : "当前邮件已加入后台恢复队列。");
      setDetail(null);
      setThreadDetail(null);
      setExpandedThreadMessageIds(new Set());
      setSelectedMessageId(null);
      setSelectedThreadId(null);
      setRefreshEpoch((current) => current + 1);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setMessageAction(null);
    }
  };

  const deleteCurrentMessagePermanently = async () => {
    if (!detail || messageAction) return;
    if (!await confirmDelete(`永久删除当前邮件“${detail.message.subject || "(无主题)"}”？服务器删除后无法在本应用中撤销。`)) return;
    setMessageAction("delete");
    setError("");
    try {
      await command("mail_message_delete_permanently", { id: detail.message.id });
      setNotice("当前邮件已加入后台永久删除队列。");
      setDetail(null);
      setThreadDetail(null);
      setExpandedThreadMessageIds(new Set());
      setSelectedMessageId(null);
      setSelectedThreadId(null);
      setRefreshEpoch((current) => current + 1);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setMessageAction(null);
    }
  };

  const toggleThreadMessageExpanded = (item: MailMessageDetail) => {
    const messageId = item.message.id;
    const isExpanded = expandedThreadMessageIds.has(messageId);
    if (isExpanded) {
      setExpandedThreadMessageIds((current) => {
        const next = new Set(current);
        next.delete(messageId);
        return next;
      });
      return;
    }
    setExpandedThreadMessageIds((current) => new Set(current).add(messageId));
    if (threadDetail) selectThreadMessage(item, threadDetail.threadKey);
  };

  const expandAllThreadMessages = () => {
    if (!threadDetail) return;
    setExpandedThreadMessageIds(new Set(threadDetail.messages.map((item) => item.message.id)));
  };

  const collapseAllThreadMessages = () => {
    if (!threadDetail) return;
    const keep = selectedMessageId ?? threadDetail.messages.at(-1)?.message.id;
    setExpandedThreadMessageIds(new Set(keep ? [keep] : []));
  };

  const setWholeThreadRead = async (value: boolean) => {
    if (!threadDetail || threadAction) return;
    const targets = threadDetail.messages.filter((item) => item.message.isRead !== value);
    if (!targets.length) return;
    setThreadAction("read");
    setError("");
    const targetIds = new Set(targets.map((item) => item.message.id));
    setThreadDetail((current) => current ? {
      ...current,
      unreadCount: value ? 0 : current.messages.length,
      messages: current.messages.map((item) => targetIds.has(item.message.id) ? { ...item, message: { ...item.message, isRead: value } } : item),
    } : current);
    setDetail((current) => current && targetIds.has(current.message.id) ? { ...current, message: { ...current.message, isRead: value } } : current);
    const accountId = targets[0]?.message.accountId;
    const threadKey = threadDetail.threadKey;
    setThreads((items) => items.map((item) => item.accountId === accountId && item.threadKey === threadKey ? {
      ...item,
      unreadCount: value ? 0 : threadDetail.messages.length,
      isRead: value,
    } : item));
    try {
      const results = await Promise.allSettled(targets.map((item) => command<boolean>("mail_message_set_read", { input: { id: item.message.id, value } })));
      const failed = results.filter((result) => result.status === "rejected");
      if (failed.length) throw new Error(`${failed.length} 封邮件未能加入后台已读同步队列。`);
      setNotice(value ? "整个会话已标为已读；服务器正在后台同步。" : "整个会话已标为未读；服务器正在后台同步。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setRefreshEpoch((current) => current + 1);
    } finally {
      setThreadAction(null);
    }
  };

  const setWholeThreadStarred = async (value: boolean) => {
    if (!threadDetail || threadAction) return;
    const targets = threadDetail.messages.filter((item) => item.message.isStarred !== value);
    if (!targets.length) return;
    setThreadAction("star");
    setError("");
    const targetIds = new Set(targets.map((item) => item.message.id));
    setThreadDetail((current) => current ? {
      ...current,
      messages: current.messages.map((item) => targetIds.has(item.message.id) ? { ...item, message: { ...item.message, isStarred: value } } : item),
    } : current);
    setDetail((current) => current && targetIds.has(current.message.id) ? { ...current, message: { ...current.message, isStarred: value } } : current);
    const accountId = targets[0]?.message.accountId;
    const threadKey = threadDetail.threadKey;
    setThreads((items) => items.map((item) => item.accountId === accountId && item.threadKey === threadKey ? { ...item, isStarred: value } : item));
    try {
      const results = await Promise.allSettled(targets.map((item) => command<boolean>("mail_message_set_starred", { input: { id: item.message.id, value } })));
      const failed = results.filter((result) => result.status === "rejected");
      if (failed.length) throw new Error(`${failed.length} 封邮件未能加入后台星标同步队列。`);
      setNotice(value ? "整个会话已添加星标；服务器正在后台同步。" : "整个会话已取消星标；服务器正在后台同步。");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setRefreshEpoch((current) => current + 1);
    } finally {
      setThreadAction(null);
    }
  };

  const moveWholeThread = async (destination: "archive" | "trash" | "inbox") => {
    if (!threadDetail || threadAction) return;
    const targets = threadDetail.messages.filter((item) => {
      const special = item.message.folderSpecialUse;
      if (destination === "archive") return !["sent", "drafts", "archive", "all", "trash"].includes(special);
      if (destination === "trash") return special !== "trash" && special !== "drafts";
      return special === "trash";
    });
    if (!targets.length) {
      setNotice(destination === "archive" ? "这个会话没有需要归档的邮件。" : destination === "trash" ? "这个会话已经没有可移入废纸篓的邮件。" : "这个会话没有需要恢复的废纸篓邮件。");
      return;
    }
    const action = destination === "archive" ? "archive" : destination === "trash" ? "trash" : "restore";
    setThreadAction(action);
    setError("");
    try {
      const results = await Promise.allSettled(targets.map((item) => command("mail_message_move", { input: { id: item.message.id, destination } })));
      const failed = results.filter((result) => result.status === "rejected");
      if (failed.length) throw new Error(`${failed.length} 封邮件未能加入后台移动队列。`);
      setNotice(destination === "archive" ? `已将会话中的 ${targets.length} 封邮件加入后台归档队列。` : destination === "trash" ? `已将会话中的 ${targets.length} 封邮件加入后台废纸篓队列。` : `已将 ${targets.length} 封废纸篓邮件加入后台恢复队列。`);
      setDetail(null);
      setThreadDetail(null);
      setExpandedThreadMessageIds(new Set());
      setSelectedMessageId(null);
      setSelectedThreadId(null);
      setRefreshEpoch((current) => current + 1);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setRefreshEpoch((current) => current + 1);
    } finally {
      setThreadAction(null);
    }
  };

  const deleteWholeThreadPermanently = async () => {
    if (!threadDetail || threadAction) return;
    const targets = threadDetail.messages.filter((item) => item.message.folderSpecialUse === "trash");
    if (!targets.length) return;
    if (!await confirmDelete(`永久删除这个会话中废纸篓里的 ${targets.length} 封邮件？服务器删除后无法在本应用中撤销。`)) return;
    setThreadAction("delete");
    setError("");
    try {
      const results = await Promise.allSettled(targets.map((item) => command("mail_message_delete_permanently", { id: item.message.id })));
      const failed = results.filter((result) => result.status === "rejected");
      if (failed.length) throw new Error(`${failed.length} 封邮件未能加入后台永久删除队列。`);
      setNotice(`已将 ${targets.length} 封邮件加入后台永久删除队列。`);
      setDetail(null);
      setThreadDetail(null);
      setExpandedThreadMessageIds(new Set());
      setSelectedMessageId(null);
      setSelectedThreadId(null);
      setRefreshEpoch((current) => current + 1);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      setRefreshEpoch((current) => current + 1);
    } finally {
      setThreadAction(null);
    }
  };

  const startCompose = async (mode: "new" | "reply" | "reply_all" | "forward", existingDraftId?: string, sourceDetail?: MailMessageDetail) => {
    setError("");
    const source = sourceDetail ?? detail;
    try {
      let next = existingDraftId
        ? await command<MailComposeDraft>("mail_compose_draft_get", { id: existingDraftId })
        : await command<MailComposeDraft>("mail_compose_draft_create", {
          input: {
            accountId: mode === "new" ? (selectedAccountId ?? accounts.find((item) => item.enabled)?.id ?? null) : null,
            mode,
            sourceMessageId: mode === "new" ? null : source?.message.id ?? null,
          },
        });
      if (!existingDraftId && mode === "forward" && detail?.attachments.length) {
        const paths: string[] = [];
        let failed = 0;
        for (const attachment of detail.attachments) {
          try {
            paths.push(await command<string>("mail_attachment_download", { id: attachment.id }));
          } catch {
            failed += 1;
          }
        }
        if (paths.length) {
          next = await command<MailComposeDraft>("mail_compose_attachment_add", { draftId: next.id, paths });
        }
        if (failed) setNotice(`转发邮件已带入 ${paths.length} 个原附件，另有 ${failed} 个附件暂时无法读取，可稍后手动添加。`);
      }
      setComposeDraft(next);
      setComposeOpen(true);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const handleComposeSent = (result: MailSendResult) => {
    setComposeDrafts((items) => items.filter((item) => item.id !== result.draftId));
    setNotice(result.warning ? `邮件已发送；${result.warning}` : "邮件已发送。正在同步已发送邮件…");
    void syncAccount(result.accountId).catch(() => undefined);
  };

  const attachmentAction = async (id: string, action: "download" | "open" | "reveal", displayName = "") => {
    try {
      if (action === "download") await command<string>("mail_attachment_download", { id });
      if (action === "open") {
        const risky = riskyAttachmentExtension(displayName);
        if (risky) {
          const confirmed = await requestConfirm({
            title: "打开可执行附件？",
            message: `“${displayName}”是 .${risky} 可执行文件。邮件附件可能携带恶意程序，且下载下来的文件不受系统保护，只在确认发件人可信时才打开。`,
            confirmLabel: "仍然打开",
            danger: true,
          });
          if (!confirmed) return;
        }
        await command("mail_attachment_open", { id, allowRisky: Boolean(risky) });
      }
      if (action === "reveal") await command("mail_attachment_reveal", { id });
      if (selectedThreadId) await loadThread(selectedThreadId);
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
  };

  const openPersonalAttachmentSave = async (id: string, name: string) => {
    setPersonalSaveAttachment({ id, name });
    setPersonalFolderId("");
    setPersonalFolderLoading(true);
    setError("");
    try {
      const folders = await command<PersonalFileFolder[]>("personal_file_folders_all");
      setPersonalFolders(folders);
    } catch (cause) {
      setPersonalSaveAttachment(null);
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setPersonalFolderLoading(false);
    }
  };

  const saveAttachmentToPersonalFiles = async () => {
    if (!personalSaveAttachment || personalSaving) return;
    setPersonalSaving(true);
    setError("");
    try {
      const result = await command<MailAttachmentPersonalFileSaveResult>("mail_attachment_save_to_personal_files", {
        id: personalSaveAttachment.id,
        folderId: personalFolderId || null,
      });
      const target = personalFolderId
        ? personalFolderLabelMap.get(personalFolderId) ?? "所选文件夹"
        : "个人文件根目录";
      setPersonalSaveAttachment(null);
      setNotice(result.alreadySaved
        ? `附件“${personalSaveAttachment.name}”已存在于个人文件中。`
        : `附件“${personalSaveAttachment.name}”已保存到${target}。`);
      if (selectedThreadId) await loadThread(selectedThreadId);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setPersonalSaving(false);
    }
  };

  const saveSettings = async () => {
    if (!settings) return;
    const nextSettings = settings;
    try { await command("mail_settings_save", { input: nextSettings }); setSettings(nextSettings); setSettingsOpen(false); setNotice("邮件同步、通知与隐私设置已保存。"); }
    catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
  };

  const providerHint = providerPresets[draft.provider];
  const formReady = Boolean(draft.displayName.trim() && draft.email.trim() && draft.imapHost.trim() && draft.imapPort && draft.smtpHost.trim() && draft.smtpPort && (providerUsesEmail(draft.provider) ? draft.email.trim() : draft.username.trim()) && (providerUsesEmail(draft.provider) ? draft.email.trim() : draft.smtpUsername.trim()));
  const passwordReady = formReady && Boolean(draft.id || draft.password.trim());
  const oauthReady = formReady && draft.oauthClientId.trim() && (draft.provider === "gmail" || draft.provider === "outlook");
  const accountMenuItems: FileActionMenuItem[] = accountMenu ? [
    { id: "edit", label: "编辑账号", icon: <Edit3 size={15} />, onSelect: () => openEdit(accountMenu.account) },
    { id: "toggle", label: accountMenu.account.enabled ? "停用账号" : "启用账号", icon: <CircleOff size={15} />, onSelect: () => void toggleAccount(accountMenu.account) },
    { id: "delete", label: "删除账号", icon: <Trash2 size={15} />, danger: true, dividerBefore: true, onSelect: () => void deleteAccount(accountMenu.account) },
  ] : [];
  const headerMenuItems: FileActionMenuItem[] = [
    { id: "settings", label: "同步与通知设置", icon: <Settings2 size={15} />, onSelect: () => setSettingsOpen(true) },
    { id: "refresh", label: "刷新本地邮件", icon: <RefreshCw size={15} />, disabled: loading, onSelect: refreshAll },
  ];

  return (
    <main className="page mail-v2-page workspace-page">
      <PageHeader title="邮件管家" actions={<>
        <button className="button" disabled={!accounts.some((item) => item.enabled)} onClick={() => void startCompose("new")}><Send size={16} />写邮件</button>
        <button className="button button--secondary" disabled={syncingAll || Boolean(activeSyncTask) || accounts.length === 0} onClick={() => void syncAll()}>{syncingAll ? <LoaderCircle className="spin" size={16} /> : <RefreshCw size={16} />}同步全部</button>
        <button className="button" onClick={openCreate}><Plus size={16} />添加邮箱</button>
        <button className="icon-button" data-tooltip="更多操作" aria-label="更多邮件操作" onClick={(event) => setHeaderMenuAnchor(event.currentTarget)}><MoreHorizontal size={17} /></button>
      </>} />

      <TransientNotice
        message={error || notice}
        tone={error ? "error" : "success"}
        onClose={() => { setError(""); setNotice(""); }}
      />

      <section className="mail-v2-workspace">
        <aside className="mail-v2-account-pane">
          <div className="mail-v2-pane-title"><strong>邮箱</strong><span>{accounts.length}</span></div>
          <div className="mail-v2-account-scroll">
          {accounts.length === 0 ? <EmptyState title="尚未添加邮箱" action={<button className="button button--small" onClick={openCreate}><Plus size={14} />添加邮箱</button>} /> :
            <div className="mail-v2-account-list">
              <div className="mail-v2-smart-views">
                <div className="mail-v2-section-label"><span>统一视图</span></div>
                <button className={`mail-v2-unified-inbox ${selectedAccountId === null && selectedUnifiedView === "inbox" ? "active" : ""}`} onClick={() => selectUnifiedView("inbox")}><Inbox size={17} /><span>统一收件箱</span><em>{summary?.inboxUnreadThreads ?? 0}</em></button>
                <button className={`mail-v2-unified-inbox ${selectedAccountId === null && selectedUnifiedView === "unread" ? "active" : ""}`} onClick={() => selectUnifiedView("unread")}><MailOpen size={17} /><span>未读</span><em>{summary?.unreadThreads ?? 0}</em></button>
                <button className={`mail-v2-unified-inbox ${selectedAccountId === null && selectedUnifiedView === "starred" ? "active" : ""}`} onClick={() => selectUnifiedView("starred")}><Star size={17} /><span>星标</span></button>
                <button className={`mail-v2-unified-inbox ${selectedAccountId === null && selectedUnifiedView === "sent" ? "active" : ""}`} onClick={() => selectUnifiedView("sent")}><Send size={17} /><span>已发送</span></button>
                <button className={`mail-v2-unified-inbox ${selectedAccountId === null && selectedUnifiedView === "drafts" ? "active" : ""}`} onClick={() => selectUnifiedView("drafts")}><FileText size={17} /><span>草稿</span></button>
                <button className={`mail-v2-unified-inbox ${selectedAccountId === null && selectedUnifiedView === "archive" ? "active" : ""}`} onClick={() => selectUnifiedView("archive")}><Archive size={17} /><span>已归档</span></button>
                <button className={`mail-v2-unified-inbox ${selectedAccountId === null && selectedUnifiedView === "trash" ? "active" : ""}`} onClick={() => selectUnifiedView("trash")}><Trash2 size={17} /><span>废纸篓</span></button>
              </div>
              <div className="mail-v2-account-subtitle">邮箱账号</div>
              {accounts.map((account) => <div key={account.id} className={`mail-v2-account ${selectedAccountId === account.id ? "active" : ""}`}>
                <button className="mail-v2-account-main" onClick={() => selectAccount(account.id)}><span className={`mail-v2-account-status mail-v2-account-status--${account.syncStatus}`} data-tooltip={statusLabel(account)}>{statusIcon(account)}</span><span><strong>{account.displayName}</strong><small>{account.email}</small></span></button>
                <div className="mail-v2-account-actions">
                  {activeSyncTask?.accountId === account.id ? <button className="icon-button danger" data-tooltip="取消同步" onClick={() => void cancelSync()}><X size={14} /></button> : <button className="icon-button" data-tooltip="同步此账号" disabled={syncingAll || Boolean(activeSyncTask)} onClick={() => void syncAccount(account.id)}><RefreshCw size={14} /></button>}
                  <button className="icon-button" data-tooltip="更多操作" aria-label={`${account.displayName} 的更多操作`} onClick={(event) => setAccountMenu({ account, anchor: event.currentTarget })}><MoreHorizontal size={15} /></button>
                </div>
              </div>)}
            </div>}
          {selectedAccount ? <div className="mail-v2-folder-section">
            <div className="mail-v2-section-label"><span>系统文件夹</span><button className="icon-button" data-tooltip="同步更多历史" aria-label="同步更多历史" disabled={syncingAll || Boolean(activeSyncTask)} onClick={() => void syncAccount(selectedAccount.id, true)}><RefreshCw size={13} /></button></div>
            {!serverAllMailFolder ? <button className={!selectedFolderId ? "active" : ""} onClick={() => setSelectedFolderId(null)}><Archive size={15} /><span>全部邮件</span></button> : null}
            {organizedFolders.system.map((folder) => {
              const presentation = folderPresentation(folder);
              return <button key={folder.id} className={selectedFolderId === folder.id ? "active" : ""} title={folder.remoteName} onClick={() => setSelectedFolderId(folder.id)}><MailFolderGlyph specialUse={folder.specialUse} /><span>{presentation.label}</span>{folder.unreadCount > 0 ? <em>{folder.unreadCount}</em> : null}</button>;
            })}
            {organizedFolders.custom.length ? <div className="mail-v2-folder-subtitle">自定义文件夹</div> : null}
            {organizedFolders.custom.map((folder) => {
              const presentation = folderPresentation(folder);
              return <button key={folder.id} className={`${selectedFolderId === folder.id ? "active" : ""} mail-v2-folder-depth-${presentation.depth}`} title={presentation.title} onClick={() => setSelectedFolderId(folder.id)}><MailFolderGlyph specialUse={folder.specialUse} /><span>{presentation.label}</span>{folder.unreadCount > 0 ? <em>{folder.unreadCount}</em> : null}</button>;
            })}
            {organizedFolders.system.length === 0 && organizedFolders.custom.length === 0 ? <p>暂无文件夹</p> : null}
          </div> : null}
          </div>
        </aside>

        <section className="mail-v2-list-pane">
          <div className="mail-v2-list-toolbar">
            <label><Search size={16} /><input value={query} onChange={(event) => setQuery(event.target.value)} onKeyDown={(event) => { if (event.key === "Enter") rememberMailSearch(query); }} placeholder={isLocalDraftView ? "搜索本地草稿" : "搜索邮件：关键词 / from: / subject: / after:"} />{query ? <button type="button" className="mail-v2-search-clear" aria-label="清除搜索" data-tooltip="清除搜索" onClick={(event) => { event.preventDefault(); clearMailSearch(); }}><X size={13} /></button> : null}</label>
            {!isLocalDraftView ? <><button className={advancedSearchOpen ? "active" : ""} onClick={openAdvancedSearch}><SlidersHorizontal size={15} />筛选</button><button className={effectiveUnreadOnly ? "active" : ""} onClick={() => selectedAccountId === null && selectedUnifiedView === "unread" ? selectUnifiedView("inbox") : setUnreadOnly((value) => !value)}><MailOpen size={15} />未读</button><button className={effectiveStarredOnly ? "active" : ""} onClick={() => selectedAccountId === null && selectedUnifiedView === "starred" ? selectUnifiedView("inbox") : setStarredOnly((value) => !value)}><Star size={15} />星标</button></> : null}
            <span className="mail-v2-list-count">{isLocalDraftView ? `${composeDrafts.length} 封草稿` : `${messageTotal} 个会话`}</span>
          </div>
          {advancedSearchOpen && !isLocalDraftView ? <div className="mail-advanced-search">
            <div className="mail-advanced-search-grid">
              <label><span>关键词</span><input value={advancedSearch.keywords} onChange={(event) => setAdvancedSearch((current) => ({ ...current, keywords: event.target.value }))} placeholder="正文、附件名、任意关键词" /></label>
              <label><span>发件人</span><input value={advancedSearch.from} onChange={(event) => setAdvancedSearch((current) => ({ ...current, from: event.target.value }))} placeholder="姓名或邮箱" /></label>
              <label><span>收件人</span><input value={advancedSearch.to} onChange={(event) => setAdvancedSearch((current) => ({ ...current, to: event.target.value }))} placeholder="姓名或邮箱" /></label>
              <label><span>主题</span><input value={advancedSearch.subject} onChange={(event) => setAdvancedSearch((current) => ({ ...current, subject: event.target.value }))} placeholder="主题包含" /></label>
              <label><span>附件名</span><input value={advancedSearch.attachment} onChange={(event) => setAdvancedSearch((current) => ({ ...current, attachment: event.target.value }))} placeholder="例如 .pdf / proposal" /></label>
              <label><span>附件</span><select value={advancedSearch.hasAttachment} onChange={(event) => setAdvancedSearch((current) => ({ ...current, hasAttachment: event.target.value as MailAdvancedTriState }))}><option value="any">不限</option><option value="yes">有附件</option><option value="no">无附件</option></select></label>
              <label><span>起始日期</span><input type="date" value={advancedSearch.after} onChange={(event) => setAdvancedSearch((current) => ({ ...current, after: event.target.value }))} /></label>
              <label><span>结束日期</span><input type="date" value={advancedSearch.before} onChange={(event) => setAdvancedSearch((current) => ({ ...current, before: event.target.value }))} /></label>
              <label><span>阅读状态</span><select value={advancedSearch.readState} onChange={(event) => setAdvancedSearch((current) => ({ ...current, readState: event.target.value as MailAdvancedReadState }))}><option value="any">不限</option><option value="unread">未读</option><option value="read">已读</option></select></label>
              <label><span>星标状态</span><select value={advancedSearch.starState} onChange={(event) => setAdvancedSearch((current) => ({ ...current, starState: event.target.value as MailAdvancedStarState }))}><option value="any">不限</option><option value="starred">已星标</option><option value="unstarred">未星标</option></select></label>
            </div>
            <div className="mail-advanced-search-help"><code>from:</code><code>to:</code><code>subject:</code><code>attachment:</code><code>has:attachment</code><code>is:unread</code><code>is:starred</code><code>after:YYYY-MM-DD</code><code>before:YYYY-MM-DD</code></div>
            {recentSearches.length ? <div className="mail-recent-searches"><span>最近搜索</span><div>{recentSearches.map((item) => <button key={item} title={item} onClick={() => { setQuery(item); setAdvancedSearch(parseMailAdvancedSearch(item)); setAdvancedSearchOpen(false); }}>{item}</button>)}</div></div> : null}
            <footer><button className="button button--secondary button--small" onClick={clearMailSearch}>清空</button><button className="button button--primary button--small" onClick={applyAdvancedSearch}><Search size={14} />应用筛选</button></footer>
          </div> : null}
          {messageLoading ? <p className="muted-block">{isLocalDraftView ? "正在读取本地草稿…" : "正在整理本地邮件会话…"}</p> : null}
          {isLocalDraftView ? <>
            {!messageLoading && filteredComposeDrafts.length === 0 ? <EmptyState title={composeDrafts.length ? "没有匹配的草稿" : "暂无本地草稿"} action={<button className="button button--small" onClick={() => void startCompose("new")}><Send size={14} />写邮件</button>} /> : <div className="mail-v2-message-list mail-compose-draft-list">
              {filteredComposeDrafts.map((draftItem) => <button key={draftItem.id} className={draftItem.sendState === "failed" ? "compose-failed" : ""} onClick={() => void startCompose("new", draftItem.id)}><div><strong>{draftItem.accountName}</strong><time>{formatBeijingDateTime(draftItem.updatedAt)}</time></div><h3>{draftItem.subject || "(无主题草稿)"}{draftItem.attachmentCount > 0 ? <span className="mail-thread-count">{draftItem.attachmentCount} 附件</span> : null}</h3><p>{draftItem.to.length ? `收件人：${draftItem.to.join(", ")}` : "尚未填写收件人"}</p>{draftItem.sendState === "failed" ? <small className="mail-thread-meta">上次发送失败 · 点击继续编辑</small> : <small className="mail-thread-meta">已自动保存</small>}</button>)}
            </div>}
          </> : <>
            {!messageLoading && threads.length === 0 ? <EmptyState title={accounts.length === 0 ? "请先添加邮箱" : selectedAccountId === null && selectedUnifiedView ? `${UNIFIED_MAIL_VIEW_LABELS[selectedUnifiedView]}暂无邮件` : "暂无本地邮件"} /> :
              <div className="mail-v2-message-list">
                {threads.map((thread) => {
                  const active = selectedThreadId === thread.id || (threadDetail?.threadKey === thread.threadKey && detail?.message.accountId === thread.accountId);
                  return <button key={`${thread.accountId}:${thread.threadKey}`} className={`${active ? "active" : ""} ${thread.isRead ? "" : "unread"}`} onClick={() => { setSelectedThreadId(thread.id); if (searchParams.has("message")) { const next = new URLSearchParams(searchParams); next.delete("message"); setSearchParams(next, { replace: true }); } }}><div><strong><HighlightedMailText text={thread.senderName || thread.senderEmail || "未知发件人"} terms={searchHighlightTerms} /></strong><time>{thread.receivedAt ? formatBeijingDateTime(thread.receivedAt) : ""}</time></div><h3>{thread.isStarred ? <Star size={13} fill="currentColor" /> : null}<HighlightedMailText text={thread.subject || "(无主题)"} terms={searchHighlightTerms} />{thread.messageCount > 1 ? <span className="mail-thread-count">{thread.messageCount} 封</span> : null}</h3><p><HighlightedMailText text={thread.preview} terms={searchHighlightTerms} /></p>{thread.attachmentCount > 0 || thread.unreadCount > 0 ? <small className="mail-thread-meta">{thread.unreadCount > 0 ? `${thread.unreadCount} 未读` : ""}{thread.unreadCount > 0 && thread.attachmentCount > 0 ? " · " : ""}{thread.attachmentCount > 0 ? `${thread.attachmentCount} 附件` : ""}</small> : null}</button>;
                })}
                {!messageLoading && threads.length < messageTotal ? <div className="mail-v2-load-more"><span>已加载 {threads.length} / {messageTotal}</span><button className="button button--secondary button--small" disabled={messageLoadingMore} onClick={() => void loadMessages(threads.length)}>{messageLoadingMore ? <LoaderCircle className="spin" size={14} /> : null}{messageLoadingMore ? "加载中…" : "加载更多"}</button></div> : null}
              </div>}
          </>}
        </section>

        <section className="mail-v2-detail-pane">
          {detail && threadDetail ? <div ref={detailPaneRef} className="mail-conversation-scroll">
            <div className="mail-conversation-summary">
              <div className="mail-conversation-header">
                <div className="mail-conversation-title">
                <span>会话 · {threadDetail.messageCount} 封 · {threadDetail.unreadCount > 0 ? `${threadDetail.unreadCount} 封未读` : "全部已读"}</span>
                <h2>{detail.message.subject || "(无主题)"}</h2>
                <p>{[...new Set(threadDetail.messages.map((item) => item.message.senderName || item.message.senderEmail).filter(Boolean))].slice(0, 5).join(" · ")}{threadDetail.messages.length > 5 ? " · …" : ""}</p>
              </div>
                <div className="mail-conversation-expand-actions">
                  <button className="button button--secondary button--small" onClick={expandAllThreadMessages}><ChevronDown size={15} />展开全部</button>
                  <button className="button button--secondary button--small" onClick={collapseAllThreadMessages}><ChevronUp size={15} />收起历史</button>
                </div>
              </div>

              <div className="mail-conversation-action-toolbar" aria-label="会话操作工具栏">
              <div className="mail-message-action-group">
                <button className="button button--secondary button--small" disabled={Boolean(threadAction)} onClick={() => void setWholeThreadRead(!threadAllRead)}>{threadAction === "read" ? <LoaderCircle className="spin" size={15} /> : <MailOpen size={15} />}{threadAllRead ? "全部标为未读" : "全部标为已读"}</button>
                <button className={`button button--secondary button--small ${threadAllStarred ? "active" : ""}`} disabled={Boolean(threadAction)} onClick={() => void setWholeThreadStarred(!threadAllStarred)}>{threadAction === "star" ? <LoaderCircle className="spin" size={15} /> : <Star size={15} fill={threadAllStarred ? "currentColor" : "none"} />}{threadAllStarred ? "取消全部星标" : "整个会话星标"}</button>
              </div>
              <div className="mail-message-action-group">
                {detail.message.folderSpecialUse === "trash" ? <>
                  {threadHasTrashMessages ? <button className="button button--secondary button--small" disabled={Boolean(threadAction)} onClick={() => void moveWholeThread("inbox")}>{threadAction === "restore" ? <LoaderCircle className="spin" size={15} /> : <Inbox size={15} />}恢复会话</button> : null}
                  {threadHasTrashMessages ? <button className="button button--danger button--small" disabled={Boolean(threadAction)} onClick={() => void deleteWholeThreadPermanently()}>{threadAction === "delete" ? <LoaderCircle className="spin" size={15} /> : <Trash2 size={15} />}永久删除会话</button> : null}
                </> : <>
                  {threadHasArchivableMessages ? <button className="button button--secondary button--small" disabled={Boolean(threadAction)} onClick={() => void moveWholeThread("archive")}>{threadAction === "archive" ? <LoaderCircle className="spin" size={15} /> : <Archive size={15} />}归档会话</button> : null}
                  {threadHasTrashableMessages ? <button className="button button--secondary button--small" disabled={Boolean(threadAction)} onClick={() => void moveWholeThread("trash")}>{threadAction === "trash" ? <LoaderCircle className="spin" size={15} /> : <Trash2 size={15} />}会话移到废纸篓</button> : null}
                </>}
                </div>
              </div>
            </div>

            <div className="mail-current-message-toolbar" aria-label="当前邮件操作">
              <span><strong>当前邮件</strong> · {detail.message.senderName || detail.message.senderEmail || "未知发件人"} · {detail.message.receivedAt ? formatBeijingDateTime(detail.message.receivedAt) : ""}</span>
              <div className="mail-message-action-group">
                <button className="button button--secondary button--small" disabled={Boolean(messageAction && messageAction !== "read" && messageAction !== "star") || !detail.message.senderEmail} onClick={() => void startCompose("reply")}><Reply size={15} />回复</button>
                <button className="button button--secondary button--small" disabled={Boolean(messageAction && messageAction !== "read" && messageAction !== "star") || !detail.message.senderEmail} onClick={() => void startCompose("reply_all")}><ReplyAll size={15} />回复全部</button>
                <button className="button button--secondary button--small" disabled={Boolean(messageAction && messageAction !== "read" && messageAction !== "star")} onClick={() => void startCompose("forward")}><Forward size={15} />转发</button>
                <button className="button button--secondary button--small" disabled={Boolean(messageAction)} onClick={() => void toggleRead()}>{messageAction === "read" ? <LoaderCircle className="spin" size={15} /> : <MailOpen size={15} />}{detail.message.isRead ? "标为未读" : "标为已读"}</button>
                <button className={`button button--secondary button--small ${detail.message.isStarred ? "active" : ""}`} disabled={Boolean(messageAction)} onClick={() => void toggleStar()}>{messageAction === "star" ? <LoaderCircle className="spin" size={15} /> : <Star size={15} fill={detail.message.isStarred ? "currentColor" : "none"} />}{detail.message.isStarred ? "取消星标" : "星标"}</button>
                {detail.message.folderSpecialUse === "trash" ? <>
                  <button className="button button--secondary button--small" disabled={Boolean(messageAction)} onClick={() => void moveCurrentMessage("inbox")}>{messageAction === "restore" ? <LoaderCircle className="spin" size={15} /> : <Inbox size={15} />}恢复当前邮件</button>
                  <button className="button button--danger button--small" disabled={Boolean(messageAction)} onClick={() => void deleteCurrentMessagePermanently()}>{messageAction === "delete" ? <LoaderCircle className="spin" size={15} /> : <Trash2 size={15} />}永久删除当前邮件</button>
                </> : <>
                  {!["sent", "drafts", "archive", "all"].includes(detail.message.folderSpecialUse) ? <button className="button button--secondary button--small" disabled={Boolean(messageAction)} onClick={() => void moveCurrentMessage("archive")}>{messageAction === "archive" ? <LoaderCircle className="spin" size={15} /> : <Archive size={15} />}归档当前邮件</button> : null}
                  <button className="button button--secondary button--small" disabled={Boolean(messageAction)} onClick={() => void moveCurrentMessage("trash")}>{messageAction === "trash" ? <LoaderCircle className="spin" size={15} /> : <Trash2 size={15} />}当前邮件到废纸篓</button>
                </>}
              </div>
            </div>

            {threadAttachments.length > 0 ? <details className="mail-thread-attachment-summary">
              <summary><Paperclip size={15} /><strong>会话附件</strong><span>{threadAttachments.length} 个</span></summary>
              <div className="mail-thread-attachment-grid">
                {threadAttachments.map(({ message, attachment }) => <div key={attachment.id} className="mail-thread-attachment-item">
                  <span><strong>{attachment.displayName}</strong><small>{message.message.senderName || message.message.senderEmail || "未知发件人"} · {(attachment.sizeBytes / 1024).toFixed(1)} KB{attachment.personalFileId ? " · 已保存到个人文件" : ""}</small></span>
                  <div>
                    <button className="icon-button" data-tooltip="下载到本地" onClick={() => void attachmentAction(attachment.id, "download")}><Download size={15} /></button>
                    {attachment.personalFileId ? <button className="icon-button" data-tooltip="在个人文件中查看" onClick={() => navigate(`/personal-files?file=${encodeURIComponent(attachment.personalFileId ?? "")}`)}><CheckCircle2 size={15} /></button> : <button className="icon-button" data-tooltip="保存到个人文件" onClick={() => void openPersonalAttachmentSave(attachment.id, attachment.displayName)}><Folder size={15} /></button>}
                    <button className="icon-button" data-tooltip="打开附件" onClick={() => void attachmentAction(attachment.id, "open", attachment.displayName)}><MailOpen size={15} /></button>
                  </div>
                </div>)}
              </div>
            </details> : null}

            <div className="mail-conversation-timeline">
              {threadDetail.messages.map((item, index) => {
                const expanded = expandedThreadMessageIds.has(item.message.id);
                const active = selectedMessageId === item.message.id;
                return <article key={item.message.id} className={`mail-thread-message-card ${active ? "active" : ""} ${item.message.isRead ? "" : "unread"}`}>
                  <button className="mail-thread-message-header" onClick={() => toggleThreadMessageExpanded(item)} aria-expanded={expanded}>
                    <span className="mail-thread-message-chevron">{expanded ? <ChevronUp size={16} /> : <ChevronDown size={16} />}</span>
                    <span className="mail-thread-message-sender"><strong>{item.message.senderName || item.message.senderEmail || "未知发件人"}</strong>{item.message.senderName && item.message.senderEmail ? <small>&lt;{item.message.senderEmail}&gt;</small> : null}</span>
                    <span className="mail-thread-message-preview">{expanded ? cleanMailFolderName(item.message.folderName) : item.message.preview || "邮件正文为空"}</span>
                    <span className="mail-thread-message-status">{item.message.isStarred ? <Star size={13} fill="currentColor" /> : null}{!item.message.isRead ? <i>未读</i> : null}<time>{item.message.receivedAt ? formatBeijingDateTime(item.message.receivedAt) : ""}</time></span>
                  </button>
                  {expanded ? <div className="mail-thread-message-content" style={{ maxHeight: "none", overflow: "visible" }}>
                    <div className="mail-thread-message-meta">
                      <details className="mail-v2-recipients"><summary><span>收件人</span><strong>{item.recipients.join(", ") || "—"}</strong></summary><div>{item.cc.length ? <><span>抄送</span><strong>{item.cc.join(", ")}</strong></> : <span>无抄送</span>}</div></details>
                      <div className="mail-thread-message-inline-actions">
                        {!active ? <button className="button button--secondary button--small" onClick={() => selectThreadMessage(item, threadDetail.threadKey)}>设为当前邮件</button> : <span>当前邮件</span>}
                        <button className="button button--secondary button--small" disabled={!item.message.senderEmail} onClick={() => void startCompose("reply", undefined, item)}><Reply size={14} />回复</button>
                        <button className="button button--secondary button--small" disabled={!item.message.senderEmail} onClick={() => void startCompose("reply_all", undefined, item)}><ReplyAll size={14} />回复全部</button>
                        <button className="button button--secondary button--small" onClick={() => void startCompose("forward", undefined, item)}><Forward size={14} />转发</button>
                      </div>
                    </div>
                    {item.attachments.length ? <div className="mail-attachment-list mail-thread-message-attachments">{item.attachments.map((attachment) => <div key={attachment.id}><span><strong>{attachment.displayName}</strong><small>{attachment.mimeType} · {(attachment.sizeBytes / 1024).toFixed(1)} KB{attachment.personalFileId ? " · 已保存到个人文件" : ""}</small></span><button className="icon-button" data-tooltip="下载到本地" onClick={() => void attachmentAction(attachment.id, "download")}><Download size={15} /></button>{attachment.personalFileId ? <button className="icon-button" data-tooltip="在个人文件中查看" onClick={() => navigate(`/personal-files?file=${encodeURIComponent(attachment.personalFileId ?? "")}`)}><CheckCircle2 size={15} /></button> : <button className="icon-button" data-tooltip="保存到个人文件" onClick={() => void openPersonalAttachmentSave(attachment.id, attachment.displayName)}><Folder size={15} /></button>}<button className="icon-button" data-tooltip="打开附件" onClick={() => void attachmentAction(attachment.id, "open", attachment.displayName)}><MailOpen size={15} /></button><button className="icon-button" data-tooltip="打开所在文件夹" onClick={() => void attachmentAction(attachment.id, "reveal")}><FolderOpen size={15} /></button></div>)}</div> : null}
                    {item.htmlBody ? <>
                      {mailHtmlHasRemoteImages(item.htmlBody) && !settings?.allowRemoteImages && !remoteImageMessageIds.has(item.message.id) ? <div className="mail-remote-image-notice"><span><ShieldCheck size={14} />为保护隐私，远程图片已阻止。</span><button className="button button--secondary button--small" onClick={() => setRemoteImageMessageIds((current) => new Set(current).add(item.message.id))}>显示此邮件图片</button></div> : null}
                      <MailHtmlFrame html={item.htmlBody} theme={theme} allowRemoteImages={settings?.allowRemoteImages === true || remoteImageMessageIds.has(item.message.id)} title={`邮件正文 ${index + 1}`} />
                    </> : <article className="mail-v2-body mail-thread-message-text-body" style={{ maxHeight: "none", overflow: "visible" }}>{item.textBody || "邮件正文为空。"}</article>}
                  </div> : null}
                </article>;
              })}
            </div>
          </div> : selectedAccount ? <div className="mail-v2-account-detail"><div className={`mail-v2-connection-card mail-v2-connection-card--${selectedAccount.syncStatus}`}>{statusIcon(selectedAccount)}<div><strong>{statusLabel(selectedAccount)}</strong><span>{selectedAccount.lastSyncError || selectedAccount.lastError || `${selectedAccount.imapHost}:${selectedAccount.imapPort}`}</span></div></div><h2>{selectedAccount.displayName}</h2><dl><dt>邮箱地址</dt><dd>{selectedAccount.email}</dd><dt>认证方式</dt><dd>{selectedAccount.authType === "oauth2" ? "OAuth2" : "密码 / 授权码"}</dd><dt>SMTP</dt><dd>{selectedAccount.smtpHost ? `${selectedAccount.smtpHost}:${selectedAccount.smtpPort}` : "尚未配置"}</dd><dt>凭据状态</dt><dd>{selectedAccount.hasSecret ? "已保存到 Windows 凭据管理器" : "缺少凭据"}</dd><dt>最近同步</dt><dd>{selectedAccount.lastSyncedAt ? formatBeijingDateTime(selectedAccount.lastSyncedAt) : "尚未同步"}</dd></dl><div className="mail-account-detail-actions"><button className="button" disabled={syncingAll || Boolean(activeSyncTask)} onClick={() => void syncAccount(selectedAccount.id)}><RefreshCw size={16} />立即同步</button><button className="button button--secondary" onClick={() => setSignatureAccount(selectedAccount)}><Edit3 size={16} />邮件签名</button></div></div> : <EmptyState title={isLocalDraftView ? "选择草稿继续编辑" : accounts.length ? "统一收件箱" : "邮件阅读区"} />}
        </section>
      </section>

      <FileActionMenu anchor={headerMenuAnchor} open={Boolean(headerMenuAnchor)} onClose={() => setHeaderMenuAnchor(null)} ariaLabel="邮件操作" items={headerMenuItems} />
      <FileActionMenu anchor={accountMenu?.anchor ?? null} open={Boolean(accountMenu)} onClose={() => setAccountMenu(null)} ariaLabel="邮箱账号操作" items={accountMenuItems} />

      <Modal open={accountOpen} title={draft.id ? "编辑邮箱账号" : "添加邮箱账号"} onClose={() => !saving && !testing && setAccountOpen(false)} footer={<div className="modal-actions"><button className="button button--secondary" disabled={saving || testing} onClick={() => setAccountOpen(false)}>取消</button>{draft.authType === "oauth2" ? <button className="button" disabled={!oauthReady || saving} onClick={() => void authorizeOAuth()}>{saving ? "等待浏览器授权…" : "浏览器授权并保存"}</button> : <><button className="button button--secondary" disabled={!passwordReady || testing || saving} onClick={() => void testConnection()}>{testing ? "连接测试中…" : "测试连接"}</button><button className="button" disabled={!passwordReady || testing || saving} onClick={() => void saveAccount()}>{saving ? "验证并保存中…" : "验证并保存"}</button></>}</div>}>
        <div className="mail-v2-account-form"><div className="mail-v2-provider-grid">{(Object.entries(providerPresets) as [MailProvider, ProviderPreset][]).map(([key, preset]) => <button key={key} type="button" className={draft.provider === key ? "active" : ""} onClick={() => applyProvider(key)}><Mail size={17} /><span><strong>{preset.label}</strong><small>{preset.host || "手动配置"}</small></span></button>)}</div><div className="mail-v2-provider-hint"><ShieldCheck size={17} /><span>{providerHint.hint}</span></div>
          <div className="form-grid form-grid--two"><label>账号名称<input value={draft.displayName} onChange={(event) => setDraft((current) => ({ ...current, displayName: event.target.value }))} /></label><label>邮箱地址<input type="email" value={draft.email} onChange={(event) => { const email = event.target.value; setDraft((current) => ({ ...current, email, username: providerUsesEmail(current.provider) ? email : current.username, smtpUsername: providerUsesEmail(current.provider) ? email : current.smtpUsername })); }} /></label><label>IMAP 服务器<input value={draft.imapHost} onChange={(event) => setDraft((current) => ({ ...current, imapHost: event.target.value }))} /></label><label>端口<input type="number" min={1} max={65535} value={draft.imapPort} onChange={(event) => setDraft((current) => ({ ...current, imapPort: Number(event.target.value) }))} /></label><label>IMAP 加密<select value={draft.security} onChange={(event) => setDraft((current) => ({ ...current, security: event.target.value as MailSecurity }))}><option value="tls">SSL/TLS</option><option value="starttls">STARTTLS</option></select></label><label>SMTP 服务器<input value={draft.smtpHost} onChange={(event) => setDraft((current) => ({ ...current, smtpHost: event.target.value }))} /></label><label>SMTP 端口<input type="number" min={1} max={65535} value={draft.smtpPort} onChange={(event) => setDraft((current) => ({ ...current, smtpPort: Number(event.target.value) }))} /></label><label>SMTP 加密<select value={draft.smtpSecurity} onChange={(event) => setDraft((current) => ({ ...current, smtpSecurity: event.target.value as MailSecurity }))}><option value="tls">SSL/TLS</option><option value="starttls">STARTTLS</option></select></label><label>认证方式<select value={draft.authType} onChange={(event) => setDraft((current) => ({ ...current, authType: event.target.value as MailAuthType }))}><option value="password">密码 / 客户端授权码</option><option value="oauth2" disabled={!(["gmail", "outlook"] as MailProvider[]).includes(draft.provider)}>OAuth2</option></select></label><label>IMAP 登录用户名<input value={providerUsesEmail(draft.provider) ? draft.email : draft.username} readOnly={providerUsesEmail(draft.provider)} onChange={(event) => setDraft((current) => ({ ...current, username: event.target.value }))} />{providerUsesEmail(draft.provider) ? <small>该服务商固定使用完整邮箱地址登录。</small> : null}</label>{draft.provider === "custom" ? <label>SMTP 登录用户名<input value={draft.smtpUsername} onChange={(event) => setDraft((current) => ({ ...current, smtpUsername: event.target.value }))} /><small>当前版本 IMAP 与 SMTP 共用同一安全凭据。</small></label> : null}{draft.authType === "password" ? <label>{draft.id ? "更新密码或授权码（可留空）" : "密码或客户端授权码"}<input type="password" autoComplete="new-password" value={draft.password} onChange={(event) => setDraft((current) => ({ ...current, password: event.target.value }))} /></label> : <><label>OAuth 客户端 ID<input value={draft.oauthClientId} onChange={(event) => setDraft((current) => ({ ...current, oauthClientId: event.target.value }))} placeholder="桌面/公共客户端 ID" /></label>{draft.provider === "gmail" ? <label>OAuth 客户端密钥<input type="password" autoComplete="new-password" value={draft.oauthClientSecret} onChange={(event) => setDraft((current) => ({ ...current, oauthClientSecret: event.target.value }))} placeholder={draft.id ? "留空则沿用已保存密钥" : "Google Desktop Client Secret"} /></label> : null}{draft.provider === "outlook" ? <label>Microsoft 租户<input value={draft.oauthTenant} onChange={(event) => setDraft((current) => ({ ...current, oauthTenant: event.target.value }))} placeholder="common" /></label> : null}</>}</div>
          <label className="mail-v2-enabled"><input type="checkbox" checked={draft.enabled} onChange={(event) => setDraft((current) => ({ ...current, enabled: event.target.checked }))} />启用此邮箱账号</label>{testResult ? <div className="mail-v2-test-result success"><CheckCircle2 size={18} /><div><strong>连接和身份验证成功</strong><span>{testResult.elapsedMs} ms · {testResult.capabilities.slice(0, 8).join(" · ")}</span></div></div> : null}{testError ? <div className="mail-v2-test-result error"><AlertTriangle size={18} /><div><strong>操作失败</strong><span>{testError}</span></div></div> : null}<div className="mail-v2-credential-note"><KeyRound size={17} /><span>凭据仅保存到 Windows 凭据管理器。</span></div></div>
      </Modal>

      <Modal open={Boolean(personalSaveAttachment)} title="保存附件到个人文件" onClose={() => !personalSaving && setPersonalSaveAttachment(null)} footer={<div className="modal-actions"><button className="button button--secondary" disabled={personalSaving} onClick={() => setPersonalSaveAttachment(null)}>取消</button><button className="button" disabled={personalFolderLoading || personalSaving || !personalSaveAttachment} onClick={() => void saveAttachmentToPersonalFiles()}>{personalSaving ? "正在保存…" : "保存到个人文件"}</button></div>}>
        <div className="form-grid">
          <label>附件<input value={personalSaveAttachment?.name ?? ""} readOnly /></label>
          <label>保存位置<select value={personalFolderId} disabled={personalFolderLoading || personalSaving} onChange={(event) => setPersonalFolderId(event.target.value)}><option value="">个人文件根目录</option>{personalFolderOptions.map((folder) => <option key={folder.id} value={folder.id}>{personalFolderLabelMap.get(folder.id) ?? folder.name}</option>)}</select>{personalFolderLoading ? <small>正在读取个人文件目录…</small> : <small>附件会通过个人文件受管导入流程复制，不会移动或删除邮件缓存。</small>}</label>
        </div>
      </Modal>

      <MailSignatureModal open={Boolean(signatureAccount)} account={signatureAccount} onClose={() => setSignatureAccount(null)} />
      <MailComposeModal open={composeOpen} draft={composeDraft} accounts={accounts} onDraftChange={setComposeDraft} onClose={() => setComposeOpen(false)} onSent={handleComposeSent} onDeleted={(draftId) => { setComposeDrafts((items) => items.filter((item) => item.id !== draftId)); setRefreshEpoch((current) => current + 1); }} />

      <Modal open={settingsOpen} title="邮件同步与通知设置" onClose={() => setSettingsOpen(false)} footer={<div className="modal-actions"><button className="button button--secondary" onClick={() => setSettingsOpen(false)}>取消</button><button className="button" onClick={() => void saveSettings()}>保存</button></div>}>
        {settings ? <div className="mail-settings-form">
          <section className="mail-settings-section">
            <h3>后台同步</h3>
            <label className="mail-settings-check"><input type="checkbox" checked={settings.backgroundSyncEnabled} onChange={(event) => setSettings({ ...settings, backgroundSyncEnabled: event.target.checked })} /><span><strong>启用后台定时同步</strong><small>应用运行期间按设定间隔检查新邮件。</small></span></label>
            <div className="mail-settings-grid"><label>同步间隔（分钟）<input type="number" min={1} max={1440} value={settings.syncIntervalMinutes} onChange={(event) => setSettings({ ...settings, syncIntervalMinutes: Number(event.target.value) })} /></label><label>首次/增量每文件夹最多同步<input type="number" min={1} max={1000} value={settings.initialSyncLimit} onChange={(event) => setSettings({ ...settings, initialSyncLimit: Number(event.target.value) })} /></label><label>手动“同步更多历史”数量<input type="number" min={1} max={1000} value={settings.historySyncLimit} onChange={(event) => setSettings({ ...settings, historySyncLimit: Number(event.target.value) })} /></label></div>
          </section>
          <section className="mail-settings-section">
            <h3>新邮件通知</h3>
            <label className="mail-settings-check"><input type="checkbox" checked={settings.notifyNewMessages} onChange={(event) => setSettings({ ...settings, notifyNewMessages: event.target.checked })} /><span><strong>启用新邮件通知</strong><small>写入应用内通知，并在允许时发送 Windows 桌面通知。</small></span></label>
            <div className={`mail-settings-notification-options ${settings.notifyNewMessages ? "" : "is-disabled"}`}>
              <label className="mail-settings-check"><input type="checkbox" disabled={!settings.notifyNewMessages} checked={settings.notifyInboxOnly} onChange={(event) => setSettings({ ...settings, notifyInboxOnly: event.target.checked })} /><span><strong>仅通知收件箱</strong><small>关闭后也会考虑自定义邮件文件夹，但仍排除已发送、草稿、垃圾邮件和废纸篓。</small></span></label>
              <label className="mail-settings-check"><input type="checkbox" disabled={!settings.notifyNewMessages} checked={settings.notifyUnreadOnly} onChange={(event) => setSettings({ ...settings, notifyUnreadOnly: event.target.checked })} /><span><strong>仅通知未读邮件</strong><small>避免已被其他客户端读过的邮件再次弹出。</small></span></label>
              <div className="mail-settings-quiet-row">
                <label className="mail-settings-check"><input type="checkbox" disabled={!settings.notifyNewMessages} checked={settings.notificationQuietHoursEnabled} onChange={(event) => setSettings({ ...settings, notificationQuietHoursEnabled: event.target.checked })} /><span><strong>启用静默时段</strong><small>静默时段内不弹 Windows 通知；应用内通知仍会保留。</small></span></label>
                <div className="mail-settings-time-range"><label>开始<input type="time" disabled={!settings.notifyNewMessages || !settings.notificationQuietHoursEnabled} value={settings.notificationQuietHoursStart} onChange={(event) => setSettings({ ...settings, notificationQuietHoursStart: event.target.value })} /></label><span>至</span><label>结束<input type="time" disabled={!settings.notifyNewMessages || !settings.notificationQuietHoursEnabled} value={settings.notificationQuietHoursEnd} onChange={(event) => setSettings({ ...settings, notificationQuietHoursEnd: event.target.value })} /></label></div>
              </div>
              <div className="mail-settings-account-notifications"><strong>按邮箱账号通知</strong><small>新账号默认开启；停用账号本身不会执行后台同步。</small>{accounts.length ? <div className="mail-settings-account-list">{accounts.map((account) => { const disabled = settings.notificationDisabledAccountIds.includes(account.id); return <label key={account.id} className="mail-settings-account-row"><input type="checkbox" disabled={!settings.notifyNewMessages} checked={!disabled} onChange={(event) => { const nextDisabled = event.target.checked ? settings.notificationDisabledAccountIds.filter((id) => id !== account.id) : [...settings.notificationDisabledAccountIds, account.id]; setSettings({ ...settings, notificationDisabledAccountIds: nextDisabled }); }} /><span><strong>{account.displayName}</strong><small>{account.email}</small></span></label>; })}</div> : <small>尚未配置邮箱账号。</small>}</div>
            </div>
          </section>
          <section className="mail-settings-section">
            <h3>隐私与外部内容</h3>
            <label className="mail-settings-check"><input type="checkbox" checked={settings.allowRemoteImages} onChange={(event) => setSettings({ ...settings, allowRemoteImages: event.target.checked })} /><span><strong>默认显示邮件远程图片</strong><small>关闭时不会自动请求邮件中的外部图片，可在单封邮件中临时显示，以降低打开追踪风险。</small></span></label>
          </section>
        </div> : null}
      </Modal>
    </main>
  );
}

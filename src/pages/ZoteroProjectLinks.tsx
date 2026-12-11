import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { BookOpen, Check, Copy, ExternalLink, Link2, Search, Unlink } from "lucide-react";
import { useNavigate } from "react-router";
import { command } from "../lib/backend";
import { formatZoteroCitation } from "../lib/citation";
import { readableZoteroItem } from "../lib/zotero";
import "./ZoteroProjectLinks.css";

export type ZoteroProject = { id: string; name: string };
type CachedItem = {
  key: string; itemType: string; parentKey: string | null; title: string; authors: string[];
  date: string; publication?: string; doi?: string; url?: string; collectionKeys: string[]; contentType: string;
};
type ZoteroSnapshot = { items: CachedItem[]; syncedAt: string | null };
type ProjectItem = {
  key: string; title: string; authors: string; date: string; collectionKeys: string[];
  pdfKey: string | null; presentInCache: boolean;
};

/** Knowledge detail: manage a selected paper's relation to GRC projects. */
export function ZoteroProjectAssociations({ itemKey, onChanged }: { itemKey: string; onChanged?: () => void }) {
  const navigate = useNavigate();
  const [projects, setProjects] = useState<ZoteroProject[]>([]);
  const [linked, setLinked] = useState<ZoteroProject[]>([]);
  const [pending, setPending] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const scopeRef = useRef({ active: false, request: 0, pending: false });
  const refresh = useCallback(async () => {
    const scope = scopeRef.current;
    if (!scope.active) return;
    const request = ++scope.request;
    setLoading(true);
    try {
      const [all, current] = await Promise.all([
        command<ZoteroProject[]>("zotero_projects_list"),
        command<ZoteroProject[]>("zotero_linked_projects", { itemKey }),
      ]);
      if (!scope.active || request !== scope.request) return;
      setProjects(all); setLinked(current); setError("");
    } catch (e) {
      if (scope.active && request === scope.request) setError(String(e));
    } finally {
      if (scope.active && request === scope.request) setLoading(false);
    }
  }, [itemKey]);
  useEffect(() => {
    const scope = { active: true, request: 0, pending: false };
    scopeRef.current = scope;
    setProjects([]); setLinked([]); setPending(null); setError("");
    void refresh();
    return () => { scope.active = false; scope.request += 1; };
  }, [refresh]);
  const links = new Set(linked.map((p) => p.id));
  async function toggle(id: string) {
    const scope = scopeRef.current;
    if (!scope.active || scope.pending || loading) return;
    scope.pending = true;
    setPending(id);
    try {
      await command(links.has(id) ? "zotero_project_unlink" : "zotero_project_link", { projectId: id, itemKey });
      if (scope.active) {
        await refresh();
        onChanged?.();
      }
    } catch (e) { if (scope.active) setError(String(e)); }
    finally { if (scope.active) { scope.pending = false; setPending(null); } }
  }
  return <section className="zpl-associations" aria-label="科研项目关联">
    <h3><Link2 size={16} /> 关联科研项目 <small>（{linked.length}）</small></h3>
    {error && <p role="alert" className="zpl-error">{error}</p>}
    {projects.length ? <div className="zpl-project-choices">{projects.map((p) =>
      <div key={p.id} className="zpl-project-choice">
        <label><input type="checkbox" checked={links.has(p.id)} disabled={loading || pending !== null}
          onChange={() => void toggle(p.id)} /> <span title={p.name}>{p.name}</span></label>
        {links.has(p.id) && <button type="button" className="icon-button" title="前往该科研项目" aria-label={`前往科研项目：${p.name}`} onClick={() => navigate(`/projects/${encodeURIComponent(p.id)}?tab=files&category=literature`)}><ExternalLink size={14} /></button>}
      </div>)}
    </div> : <p className="zpl-muted">{loading ? "正在读取项目关联…" : "暂无科研项目，请先建立项目。"}</p>}
    <p className="zpl-muted">关联只保存在 GRC，不会移动、修改或删除 Zotero 文献。</p>
  </section>;
}

/** Project's document folder: display and associate current Zotero metadata. */
export function ProjectZoteroPanel({ projectId }: { projectId: string }) {
  const navigate = useNavigate();
  const [items, setItems] = useState<ProjectItem[]>([]);
  const [cached, setCached] = useState<CachedItem[]>([]);
  const [query, setQuery] = useState("");
  const [picker, setPicker] = useState(false);
  const [pending, setPending] = useState<string | null>(null);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [error, setError] = useState("");
  const copiedTimerRef = useRef<number | null>(null);
  const scopeRef = useRef({ active: false, request: 0, pending: false });
  const reload = useCallback(async () => {
    const scope = scopeRef.current;
    if (!scope.active) return;
    const request = ++scope.request;
    try {
      const [linked, snapshot] = await Promise.all([
        command<ProjectItem[]>("zotero_project_items", { projectId }),
        command<ZoteroSnapshot>("zotero_cached"),
      ]);
      if (!scope.active || request !== scope.request) return;
      setItems(linked); setCached(snapshot.items); setError("");
    } catch (e) { if (scope.active && request === scope.request) setError(String(e)); }
  }, [projectId]);
  useEffect(() => {
    const scope = { active: true, request: 0, pending: false };
    scopeRef.current = scope;
    setItems([]); setCached([]); setPending(null); setError(""); setPicker(false); setQuery("");
    void reload();
    const onFocus = () => void reload();
    window.addEventListener("focus", onFocus);
    return () => {
      scope.active = false;
      scope.request += 1;
      if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
      window.removeEventListener("focus", onFocus);
    };
  }, [reload]);
  const cachedByKey = useMemo(() => new Map(cached.map((item) => [item.key, item])), [cached]);
  const linkedKeys = useMemo(() => new Set(items.map((i) => i.key)), [items]);
  const candidates = useMemo(() => cached.filter(readableZoteroItem).filter((i) => !linkedKeys.has(i.key)).filter((i) => {
    const s = query.toLowerCase().trim();
    return !s || `${i.title} ${i.authors.join(" ")} ${i.date}`.toLowerCase().includes(s);
  }).slice(0, 30), [cached, linkedKeys, query]);
  async function mutate(commandName: string, itemKey: string) {
    const scope = scopeRef.current;
    if (!scope.active || scope.pending) return;
    scope.pending = true;
    setPending(itemKey);
    try { await command(commandName, { projectId, itemKey }); if (scope.active) await reload(); }
    catch (e) { if (scope.active) setError(String(e)); }
    finally { if (scope.active) { scope.pending = false; setPending(null); } }
  }
  async function copyItemCitation(item: ProjectItem) {
    const scope = scopeRef.current;
    try {
      const full = cachedByKey.get(item.key);
      const citation = formatZoteroCitation({
        key: item.key,
        itemType: full?.itemType || "journalArticle",
        title: full?.title || item.title,
        authors: full?.authors?.length
          ? full.authors
          : item.authors.split(/[,，;；]/).map((s) => s.trim()).filter(Boolean),
        date: full?.date || item.date,
        publication: full?.publication || "",
        doi: full?.doi || "",
        url: full?.url || "",
      }, "gbt7714");
      await navigator.clipboard.writeText(citation);
      if (!scope.active) return;
      setCopiedKey(item.key);
      if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
      copiedTimerRef.current = window.setTimeout(() => {
        copiedTimerRef.current = null;
        if (scopeRef.current.active) setCopiedKey(null);
      }, 1800);
    } catch (e) {
      if (scope.active) setError(String(e));
    }
  }
  async function openItem(item: ProjectItem, pdf = false) {
    const scope = scopeRef.current;
    try {
      const itemKey = pdf && item.pdfKey ? item.pdfKey : item.key;
      await command("zotero_open_item", { itemKey, openPdf: pdf && !!item.pdfKey, collectionKey: !pdf ? (item.collectionKeys[0] ?? null) : null });
    } catch (e) { if (scope.active) setError(String(e)); }
  }
  return <section className="zpl-project-panel" aria-label="项目关联 Zotero 文献">
    <header className="zpl-header"><div><strong>Zotero 关联文献</strong><span className="zpl-muted">{items.length} 篇 · 原有 GRC 文献关联仍保留</span></div>
      <button type="button" className="button button--secondary" onClick={() => setPicker((v) => !v)}><Link2 size={15} />{picker ? "收起添加" : "从 Zotero 添加"}</button>
    </header>
    {error && <p role="alert" className="zpl-error">{error}</p>}
    {picker && <div className="zpl-picker"><label className="zpl-search"><Search size={15} /><input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="搜索 Zotero 文献标题或作者" /></label>
      <p className="zpl-muted">显示最多 30 个匹配结果；可先到知识库刷新 Zotero 元数据。</p>
      <div className="zpl-candidates">{candidates.map((item) => <div key={item.key} className="zpl-candidate"><span title={item.title}>{item.title || "未命名条目"}</span>
        <button type="button" className="button button--secondary" disabled={pending !== null} onClick={() => void mutate("zotero_project_link", item.key)}>关联</button></div>)}
        {!candidates.length && <p className="zpl-muted">没有可添加的文献</p>}
      </div></div>}
    {items.length ? <div className="zpl-linked-list">{items.map((item) => <div className="zpl-linked-row" key={item.key}>
      <div className="zpl-linked-text">
        <button
          type="button"
          className="zpl-linked-title-link"
          onClick={() => navigate(`/knowledge?item=${encodeURIComponent(item.key)}`)}
        >
          <strong>{item.title || "未命名条目"}</strong>
        </button>
        <small>{[item.authors, item.date].filter(Boolean).join(" · ")}{!item.presentInCache && " · 缓存缺失"}</small>
      </div>
      <div className="zpl-linked-actions">
        <button type="button" className="icon-button" title={copiedKey === item.key ? "已复制 GB/T 7714 引用" : "复制 GB/T 7714 引用"} aria-label={`复制引用：${item.title || "未命名条目"}`} onClick={() => void copyItemCitation(item)}>{copiedKey === item.key ? <Check size={15} /> : <Copy size={15} />}</button>
        <button type="button" className="icon-button" title="在 Zotero 中定位" aria-label="在 Zotero 中定位" disabled={!item.presentInCache} onClick={() => void openItem(item)}><ExternalLink size={16}/></button>
        {item.pdfKey && <button type="button" className="icon-button" title="Zotero 阅读 PDF" aria-label="Zotero 阅读 PDF" onClick={() => void openItem(item, true)}><BookOpen size={16}/></button>}
        <button type="button" className="icon-button" title="解除关联（不会删除 Zotero 文献）" aria-label="解除关联（不会删除 Zotero 文献）" disabled={pending !== null} onClick={() => void mutate("zotero_project_unlink", item.key)}><Unlink size={16}/></button>
      </div></div>)}</div> : <p className="zpl-muted">当前项目尚未关联 Zotero 文献。</p>}
    <button className="zpl-text-link" type="button" onClick={() => navigate("/knowledge")}>前往知识库浏览文献 →</button>
  </section>;
}

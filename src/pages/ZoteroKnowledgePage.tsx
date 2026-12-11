import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router";
import { BookOpen, Check, Copy, ExternalLink, FileText, Folder, FolderOpen, Link2, RefreshCw, Search, WifiOff } from "lucide-react";
import { PageHeader } from "../components/PageHeader";
import { command } from "../lib/backend";
import { formatZoteroCitation, type CitationFormat } from "../lib/citation";
import { readableZoteroItem } from "../lib/zotero";
import "./ZoteroKnowledgePage.css";
import { ZoteroProjectAssociations } from "./ZoteroProjectLinks";

const LazyKnowledgeCardsModal = lazy(() => import("../components/AllKnowledgeCardsModal").then((module) => ({
  default: module.AllKnowledgeCardsModal,
})));

type Collection = { key: string; name: string; parentKey: string | null; numItems: number };
type Item = {
  key: string; itemType: string; parentKey: string | null; title: string; authors: string[];
  date: string; publication: string; doi: string; abstractText: string; url: string;
  tags: string[]; collectionKeys: string[]; contentType: string;
};
type Snapshot = { connected: boolean; serverId: string | null; syncedAt: string | null; collections: Collection[]; items: Item[] };
const emptySnapshot: Snapshot = { connected: false, serverId: null, syncedAt: null, collections: [], items: [] };
const PAGE_SIZE = 70;

function buildTree(collections: Collection[]): Array<Collection & { depth: number }> {
  const byParent = new Map<string, Collection[]>();
  const keys = new Set(collections.map((c) => c.key));
  for (const c of collections) {
    const parent = c.parentKey && keys.has(c.parentKey) && c.parentKey !== c.key ? c.parentKey : "root";
    byParent.set(parent, [...(byParent.get(parent) || []), c]);
  }
  const result: Array<Collection & { depth: number }> = [];
  const visited = new Set<string>();
  const visit = (parent: string, depth: number) => {
    for (const c of (byParent.get(parent) || []).sort((a, b) => a.name.localeCompare(b.name, "zh-CN"))) {
      if (visited.has(c.key)) continue;
      visited.add(c.key);
      result.push({ ...c, depth });
      visit(c.key, depth + 1);
    }
  };
  visit("root", 0);
  for (const c of collections) if (!visited.has(c.key)) { result.push({ ...c, depth: 0 }); }
  return result;
}

export function ZoteroKnowledgePage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const requestedCardId = searchParams.get("card");
  const requestedItemKey = searchParams.get("item");
  const [cardsOpen, setCardsOpen] = useState(false);
  const [snapshot, setSnapshot] = useState<Snapshot>(emptySnapshot);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [folder, setFolder] = useState<string>("all");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const [page, setPage] = useState(0);
  const [openError, setOpenError] = useState("");
  const [compactView, setCompactView] = useState<"list" | "details">("list");
  const [linkedItemKeys, setLinkedItemKeys] = useState<Set<string>>(new Set());
  const [copiedCitation, setCopiedCitation] = useState<CitationFormat | null>(null);
  const viewSwitchRef = useRef<HTMLDivElement>(null);
  const detailsHeadingRef = useRef<HTMLHeadingElement>(null);
  const copiedTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);
  const refreshRequestRef = useRef(0);

  const loadLinkedKeys = useCallback(async () => {
    try {
      const keys = await command<string[]>("zotero_all_linked_item_keys");
      if (mountedRef.current && Array.isArray(keys)) {
        setLinkedItemKeys(new Set(keys));
      }
    } catch {
      // Keep previous linked set if Zotero library identity is not initialized yet.
    }
  }, []);

  const refresh = useCallback(async () => {
    const request = ++refreshRequestRef.current;
    setBusy(true);
    try {
      const result = await command<Snapshot>("zotero_refresh");
      if (!mountedRef.current || request !== refreshRequestRef.current) return;
      setSnapshot(result);
      setError("");
      void loadLinkedKeys();
    } catch (cause) {
      if (!mountedRef.current || request !== refreshRequestRef.current) return;
      setError(cause instanceof Error ? cause.message : String(cause));
      // A failed refresh intentionally leaves the last successful snapshot intact.
    } finally {
      if (mountedRef.current && request === refreshRequestRef.current) setBusy(false);
    }
  }, [loadLinkedKeys]);

  useEffect(() => {
    mountedRef.current = true;
    let active = true;
    void command<Snapshot>("zotero_cached").then((value) => {
      if (active) setSnapshot((previous) => previous.connected ? previous : value);
    }).catch((cause) => {
      if (active) setError(String(cause));
    });
    void loadLinkedKeys();
    void refresh();
    const onFocus = () => { void refresh(); };
    window.addEventListener("focus", onFocus);
    // Local API polling only while GRC is running, once every 2 minutes.
    const interval = window.setInterval(() => { if (!document.hidden) void refresh(); }, 120_000);
    return () => {
      active = false;
      mountedRef.current = false;
      refreshRequestRef.current += 1;
      if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
      window.removeEventListener("focus", onFocus);
      window.clearInterval(interval);
    };
  }, [loadLinkedKeys, refresh]);

  const tree = useMemo(() => buildTree(snapshot.collections), [snapshot.collections]);
  const linkedFolders = useMemo(() => {
    if (folder === "all" || folder === "__linked__") return null;
    const keys = new Set([folder]);
    let changed = true;
    while (changed) {
      changed = false;
      for (const c of snapshot.collections) {
        if (c.parentKey && keys.has(c.parentKey) && !keys.has(c.key)) {
          keys.add(c.key); changed = true;
        }
      }
    }
    return keys;
  }, [folder, snapshot.collections]);

  const papers = useMemo(() => snapshot.items.filter(readableZoteroItem), [snapshot.items]);
  const linkedPaperCount = useMemo(
    () => papers.filter((item) => linkedItemKeys.has(item.key)).length,
    [linkedItemKeys, papers],
  );

  const visible = useMemo(() => {
    const search = query.trim().toLocaleLowerCase();
    return papers.filter((item) => {
      if (folder === "__linked__" && !linkedItemKeys.has(item.key)) return false;
      if (linkedFolders && !item.collectionKeys.some((key) => linkedFolders.has(key))) return false;
      if (!search) return true;
      return [item.title, item.authors.join(" "), item.doi, item.publication, item.tags.join(" ")]
        .some((value) => value.toLocaleLowerCase().includes(search));
    }).sort((a, b) => a.title.localeCompare(b.title, "zh-CN"));
  }, [folder, linkedFolders, linkedItemKeys, papers, query]);
  const totalPages = Math.max(1, Math.ceil(visible.length / PAGE_SIZE));
  const pageIndex = Math.min(page, totalPages - 1);
  const currentItems = visible.slice(pageIndex * PAGE_SIZE, (pageIndex + 1) * PAGE_SIZE);
  const details = visible.find((item) => item.key === selected) ?? visible[0] ?? null;

  useEffect(() => {
    if (!requestedItemKey || !papers.length) return;
    const sorted = [...papers].sort((a, b) => a.title.localeCompare(b.title, "zh-CN"));
    const targetIndex = sorted.findIndex((item) => item.key === requestedItemKey);
    if (targetIndex < 0) return;
    setFolder("all");
    setQuery("");
    setPage(Math.floor(targetIndex / PAGE_SIZE));
    setSelected(requestedItemKey);
    setCompactView("details");
    setSearchParams((current) => {
      const next = new URLSearchParams(current);
      next.delete("item");
      return next;
    }, { replace: true });
  }, [papers, requestedItemKey, setSearchParams]);
  useEffect(() => {
    if (compactView === "details" && viewSwitchRef.current?.getClientRects().length) {
      detailsHeadingRef.current?.focus({ preventScroll: true });
    }
  }, [compactView]);
  const pdfKey = details?.itemType === "attachment" && details.contentType === "application/pdf" ? details.key :
    snapshot.items.find((item) => item.parentKey === details?.key && item.itemType === "attachment" && item.contentType === "application/pdf")?.key;

  async function openInZotero(key: string, openPdf: boolean) {
    setOpenError("");
    // Prefer the active GRC collection when the item is directly filed there.
    // A parent folder can display descendants, but Zotero's select URI must
    // refer to the actual child collection containing the item.
    const item = snapshot.items.find((entry) => entry.key === key);
    const collectionKey = !openPdf && item
      ? (item.collectionKeys.includes(folder)
          ? folder
          : item.collectionKeys.find((candidate) => linkedFolders?.has(candidate))
            ?? item.collectionKeys[0]
            ?? null)
      : null;
    try { await command("zotero_open_item", { itemKey: key, openPdf, collectionKey }); }
    catch (cause) { setOpenError(cause instanceof Error ? cause.message : String(cause)); }
  }
  async function copyCitation(item: Item, format: CitationFormat) {
    setOpenError("");
    try {
      const citation = formatZoteroCitation(item, format);
      await navigator.clipboard.writeText(citation);
      setCopiedCitation(format);
      if (copiedTimerRef.current !== null) window.clearTimeout(copiedTimerRef.current);
      copiedTimerRef.current = window.setTimeout(() => {
        copiedTimerRef.current = null;
        setCopiedCitation(null);
      }, 1800);
    } catch (cause) {
      setOpenError(cause instanceof Error ? cause.message : "复制引用失败");
    }
  }

  const changeFolder = (key: string) => { setFolder(key); setPage(0); setSelected(null); setCompactView("list"); };
  const closeCards = () => {
    setCardsOpen(false);
    if (requestedCardId !== null) {
      setSearchParams((current) => {
        const next = new URLSearchParams(current);
        next.delete("card");
        return next;
      }, { replace: true });
    }
  };

  return (
    <div className="page workspace-page zotero-page">
      <PageHeader title="知识库" actions={<>
        <button type="button" className="button button--secondary" onClick={() => setCardsOpen(true)}>
          <BookOpen size={16} /> 全部知识卡片
        </button>
        <button type="button" className="button button--secondary" disabled={busy} onClick={() => void refresh()}>
          <RefreshCw size={16} className={busy ? "zotero-spin" : ""} /> {busy ? "同步中…" : "刷新 Zotero"}
        </button>
      </>} />
      <div className="zotero-status">
        <span className={error ? "zotero-disconnected" : "zotero-connected"}>{error ? <WifiOff size={15} /> : <BookOpen size={15} />}</span>
        <span>{error ? "Zotero 未连接 · 显示上次缓存" : "Zotero 本地文献库"}</span>
        <span className="zotero-muted">{snapshot.collections.length} 个分类 · {papers.length} 个顶层条目 · {snapshot.items.length} 个总条目（含附件）</span>
        {snapshot.syncedAt && <span className="zotero-muted">最近缓存 {new Date(snapshot.syncedAt).toLocaleString("zh-CN")}</span>}
      </div>
      {error && <div className="zotero-warning" role="alert">{error}。请保持 Zotero 桌面程序运行并在“设置 → 高级”开启本地 API。</div>}
      {openError && <div className="zotero-warning" role="alert">{openError}</div>}
      <div ref={viewSwitchRef} className="segmented zotero-view-switch" role="group" aria-label="文献显示">
        <button type="button" className={compactView === "list" ? "active" : ""} aria-pressed={compactView === "list"} aria-controls="zotero-paper-list" onClick={() => setCompactView("list")}>文献列表</button>
        <button type="button" className={compactView === "details" ? "active" : ""} aria-pressed={compactView === "details"} aria-controls="zotero-paper-details" disabled={!details} onClick={() => setCompactView("details")}>文献详情</button>
      </div>
      <div className="zotero-body" data-view={compactView}>
        <aside className="zotero-sidebar" aria-label="Zotero 分类">
          <div className="zotero-pane-heading">文库分类</div>
          <button type="button" className={`zotero-folder ${folder === "all" ? "is-active" : ""}`} onClick={() => changeFolder("all") }>
            <BookOpen size={16} /> <span>全部条目</span> <small>{papers.length}</small>
          </button>
          <button type="button" className={`zotero-folder ${folder === "__linked__" ? "is-active" : ""}`} onClick={() => changeFolder("__linked__")}>
            <Link2 size={16} /> <span>已关联科研项目</span> <small>{linkedPaperCount}</small>
          </button>
          {tree.map((item) => <button type="button" key={item.key}
            className={`zotero-folder ${folder === item.key ? "is-active" : ""}`}
            style={{ paddingLeft: `${14 + Math.min(7, item.depth) * 16}px` }}
            onClick={() => changeFolder(item.key)} title={item.name}>
            {folder === item.key ? <FolderOpen size={15} /> : <Folder size={15} />}
            <span>{item.name}</span> <small>{item.numItems}</small>
          </button>)}
          {!snapshot.collections.length && <p className="zotero-muted zotero-empty">暂无分类缓存。请打开 Zotero 并刷新。</p>}
        </aside>
        <section className="zotero-list" id="zotero-paper-list" aria-label="文献列表">
          <div className="zotero-search"><Search size={17} /><input value={query} onChange={(e) => { setQuery(e.target.value); setPage(0); setSelected(null); setCompactView("list"); }} placeholder="搜索标题、作者、DOI 或标签" aria-label="搜索文献" /></div>
          <div className="zotero-list-head">文献列表 <span>{visible.length} 项</span></div>
          <div className="zotero-list-scroll">
            {currentItems.map((item) => <button key={item.key} type="button" className={`zotero-paper ${details?.key === item.key ? "is-selected" : ""}`} aria-pressed={details?.key === item.key} onClick={() => { setSelected(item.key); setCompactView("details"); }} onDoubleClick={() => void openInZotero(item.key, false)}>
              <div className="zotero-paper-title"><FileText size={15} /><strong>{item.title || "未命名条目"}</strong></div>
              <div className="zotero-paper-meta">{item.authors.slice(0, 3).join("、") || item.itemType} {item.date && `· ${item.date}`} {item.publication && `· ${item.publication}`}</div>
            </button>)}
            {!visible.length && <div className="zotero-empty">{snapshot.items.length ? "当前分类或搜索条件下没有文献" : "暂无文献缓存，请连接 Zotero 后刷新"}</div>}
          </div>
          <div className="zotero-pagination"><span>第 {pageIndex + 1} / {totalPages} 页</span><button className="button button--ghost button--small" type="button" disabled={pageIndex === 0} onClick={() => setPage((x) => x - 1)}>上一页</button><button className="button button--ghost button--small" type="button" disabled={pageIndex >= totalPages - 1} onClick={() => setPage((x) => x + 1)}>下一页</button></div>
        </section>
        <aside className="zotero-details" id="zotero-paper-details" aria-label="文献详情">
          {details ? <>
            <div className="zotero-pane-heading">文献详情</div>
            <h2 ref={detailsHeadingRef} tabIndex={-1}>{details.title || "未命名条目"}</h2>
            <div className="zotero-detail-line"><span>作者</span><p>{details.authors.join("、") || "—"}</p></div>
            <div className="zotero-detail-line"><span>日期</span><p>{details.date || "—"}</p></div>
            <div className="zotero-detail-line"><span>期刊 / 来源</span><p>{details.publication || "—"}</p></div>
            <div className="zotero-detail-line"><span>DOI</span><p>{details.doi || "—"}</p></div>
            {details.tags.length > 0 && <div className="zotero-tags">{details.tags.map((tag) => <span key={tag}>{tag}</span>)}</div>}
            <div className="zotero-detail-actions">
              <button type="button" className="button button--secondary" onClick={() => void openInZotero(details.key, false)}><ExternalLink size={15} /> 在 Zotero 中定位</button>
              {pdfKey && <button type="button" className="button" onClick={() => void openInZotero(pdfKey, true)}><BookOpen size={15} /> Zotero 阅读 PDF</button>}
            </div>
            <div className="zotero-cite-bar" role="group" aria-label="复制引用格式">
              <span className="zotero-muted">复制引用</span>
              {(
                [
                  ["gbt7714", "GB/T 7714"],
                  ["bibtex", "BibTeX"],
                  ["apa", "APA"],
                ] as const
              ).map(([format, label]) => (
                <button
                  key={format}
                  type="button"
                  className="button button--ghost button--small"
                  onClick={() => void copyCitation(details, format)}
                >
                  {copiedCitation === format ? <Check size={13} /> : <Copy size={13} />}
                  {copiedCitation === format ? "已复制" : label}
                </button>
              ))}
            </div>
            <ZoteroProjectAssociations key={details.key} itemKey={details.key} onChanged={() => void loadLinkedKeys()} />
            <h3>摘要</h3>
            <p className="zotero-abstract">{details.abstractText || "该条目暂未填写摘要，可在 Zotero 中补充。"}</p>
          </> : <div className="zotero-empty">选中文献后显示详情</div>}
        </aside>
      </div>
      <p className="zotero-footnote">文献原始数据由 Zotero 管理，GRC 只缓存元数据。双击条目可在 Zotero 中定位；PDF 使用 Zotero 阅读器打开。</p>
      {(cardsOpen || requestedCardId !== null) && (
        <Suspense fallback={<p role="status">正在读取知识卡片…</p>}>
          <LazyKnowledgeCardsModal open focusCardId={requestedCardId} onClose={closeCards} />
        </Suspense>
      )}
    </div>
  );
}

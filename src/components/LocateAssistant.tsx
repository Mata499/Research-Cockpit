import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowRight, Copy, FolderSearch, LoaderCircle, MapPin, Search, X } from "lucide-react";
import { command, inTauri } from "../lib/backend";
import { locateQueryVariants } from "../lib/locateQuery";
import type { LocateResult, SearchResult } from "../types";

/**
 * 问答式定位助手：
 * 直接提问「XX 在哪」，返回两条信息——
 *   1. 它在应用里的位置（面包屑 + 可跳转路由）
 *   2. 它在磁盘上的真实路径（仅文件类条目）
 *
 * 全程走本地数据库，不调用任何云端服务。
 */

const TYPE_HINTS: Record<string, string> = {
  project_file: "项目文件",
  personal_file: "个人文件",
  competition_file: "竞赛文件",
  project: "科研项目",
  task: "任务",
  knowledge_card: "知识卡片",
  experiment: "实验记录",
  literature: "文献",
  pdf_text: "PDF 正文",
  pdf_annotation: "PDF 批注",
  competition: "竞赛项目",
  mail_message: "邮件",
  quick_capture: "快速记录",
};

const SUGGESTIONS = [
  "我的实验数据文件在哪",
  "个人文件里的简历",
  "竞赛代码放哪了",
  "知识卡片",
];

type Props = { onNavigate: (path: string) => void; onClose: () => void };

export function LocateAssistant({ onNavigate, onClose }: Props) {
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<SearchResult[]>([]);
  const [located, setLocated] = useState<LocateResult | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const [hasSearched, setHasSearched] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const mountedRef = useRef(false);
  const requestRef = useRef(0);
  const copyRequestRef = useRef(0);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    inputRef.current?.focus();
    return () => {
      mountedRef.current = false;
      requestRef.current += 1;
      copyRequestRef.current += 1;
      if (copyTimerRef.current !== null) window.clearTimeout(copyTimerRef.current);
    };
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const isCurrent = (requestId: number) => mountedRef.current && requestRef.current === requestId;

  const clearCopyFeedback = () => {
    copyRequestRef.current += 1;
    if (copyTimerRef.current !== null) {
      window.clearTimeout(copyTimerRef.current);
      copyTimerRef.current = null;
    }
    setCopied(false);
  };

  const resetSearch = () => {
    requestRef.current += 1;
    clearCopyFeedback();
    setResults([]);
    setLocated(null);
    setError("");
    setBusy(false);
    setHasSearched(false);
  };

  const performRequest = async (work: (requestId: number) => Promise<void>) => {
    const requestId = ++requestRef.current;
    clearCopyFeedback();
    setLocated(null);
    setBusy(true);
    setHasSearched(true);
    setError("");
    try {
      await work(requestId);
    } catch (cause) {
      if (isCurrent(requestId)) {
        setError(cause instanceof Error ? cause.message : String(cause));
        setLocated(null);
      }
    } finally {
      if (isCurrent(requestId)) setBusy(false);
    }
  };

  const loadLocation = async (item: SearchResult, requestId: number) => {
    const result = await command<LocateResult>("locate_entity", {
      entityType: item.entityType,
      entityId: item.entityId,
    });
    if (isCurrent(requestId)) setLocated(result);
  };

  const run = async (raw: string) => {
    const variants = locateQueryVariants(raw);
    if (!variants.length || !inTauri()) {
      resetSearch();
      return;
    }
    setResults([]);
    await performRequest(async (requestId) => {
      for (const variant of variants) {
        const found = await command<SearchResult[]>("global_search", { query: variant, limit: 30 });
        if (!isCurrent(requestId)) return;
        if (!found.length) continue;
        setResults(found);
        if (found.length === 1) await loadLocation(found[0], requestId);
        return;
      }
    });
  };

  const locate = (item: SearchResult) => performRequest((requestId) => loadLocation(item, requestId));

  const whereText = useMemo(
    () => (located ? located.whereParts.filter(Boolean).join(" → ") : ""),
    [located],
  );

  const copyPath = async (value: string) => {
    clearCopyFeedback();
    const requestId = requestRef.current;
    const copyRequestId = copyRequestRef.current;
    const isCurrentCopy = () => isCurrent(requestId) && copyRequestRef.current === copyRequestId;
    try {
      await navigator.clipboard.writeText(value);
      if (!isCurrentCopy()) return;
      setCopied(true);
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        if (isCurrentCopy()) setCopied(false);
      }, 1600);
    } catch {
      if (isCurrentCopy()) setError("复制失败，请手动选择路径文本");
    }
  };

  return (
    <div className="locate-assistant" role="dialog" aria-label="文件与功能定位助手" aria-busy={busy}>
      <header className="locate-assistant__head">
        <div className="locate-assistant__title">
          <FolderSearch size={18} />
          <strong>定位助手</strong>
          <span>问我在哪，我说清位置</span>
        </div>
        <button type="button" className="icon-button" aria-label="关闭" onClick={onClose}>
          <X size={16} />
        </button>
      </header>

      <form
        className="locate-assistant__form"
        onSubmit={(event) => {
          event.preventDefault();
          void run(query);
        }}
      >
        <Search size={16} />
        <input
          ref={inputRef}
          value={query}
          aria-label="定位关键词或问题"
          placeholder="例如：我的实验数据文件在哪"
          onChange={(event) => {
            setQuery(event.target.value);
            resetSearch();
          }}
        />
        <button type="submit" aria-label="搜索位置" disabled={busy || !inTauri()}>
          {busy ? <LoaderCircle size={16} className="spin" /> : <ArrowRight size={16} />}
        </button>
      </form>

      {!inTauri() ? (
        <p className="locate-assistant__hint">浏览器预览模式无法查询本地数据，请用 npm run tauri:dev 启动。</p>
      ) : null}

      {error ? <p className="locate-assistant__error">{error}</p> : null}

      {!query.trim() ? (
        <div className="locate-assistant__suggestions">
          {SUGGESTIONS.map((text) => (
            <button
              key={text}
              type="button"
              disabled={!inTauri()}
              onClick={() => {
                setQuery(text);
                void run(text);
              }}
            >
              {text}
            </button>
          ))}
        </div>
      ) : null}

      {located ? (
        <section className="locate-assistant__answer">
          <div className="locate-assistant__row">
            <MapPin size={15} />
            <div>
              <span className="locate-assistant__label">应用内位置</span>
              <p>{whereText || "—"}</p>
            </div>
          </div>

          {located.diskPath ? (
            <div className="locate-assistant__row">
              <FolderSearch size={15} />
              <div className="locate-assistant__path">
                <span className="locate-assistant__label">磁盘路径</span>
                <p title={located.diskPath}>{located.diskPath}</p>
              </div>
              <button
                type="button"
                className="icon-button"
                aria-label={copied ? "已复制" : "复制路径"}
                title={copied ? "已复制" : "复制路径"}
                onClick={() => void copyPath(located.diskPath as string)}
              >
                <Copy size={14} />
              </button>
            </div>
          ) : (
            <p className="locate-assistant__hint">该条目内容存在数据库里，没有独立磁盘文件。</p>
          )}

          <div className="locate-assistant__actions">
            <button type="button" className="primary-button" onClick={() => onNavigate(located.actionPath)}>
              带我去看看
            </button>
            <span className="locate-assistant__type">{TYPE_HINTS[located.kind] ?? located.kind}</span>
          </div>
        </section>
      ) : null}

      {!located && results.length > 0 ? (
        <ul className="locate-assistant__results">
          {results.map((item) => (
            <li key={`${item.entityType}:${item.entityId}`}>
              <button type="button" onClick={() => void locate(item)}>
                <span className="locate-assistant__type">{TYPE_HINTS[item.entityType] ?? item.subtitle}</span>
                <strong>{item.title}</strong>
                {item.subtitle ? <small>{item.subtitle}</small> : null}
              </button>
            </li>
          ))}
        </ul>
      ) : null}

      {hasSearched && !busy && query.trim() && !located && results.length === 0 && !error ? (
        <p className="locate-assistant__hint">没有匹配的条目，换个关键词试试。</p>
      ) : null}
    </div>
  );
}

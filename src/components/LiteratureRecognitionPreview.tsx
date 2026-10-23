import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { command } from "../lib/backend";

type Preview = { id: string; path: string };

export function LiteratureRecognitionPreview({ sourcePath, pageCount }: { sourcePath: string; pageCount: number }) {
  const [page, setPage] = useState(1);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [zoom, setZoom] = useState(false);
  const limit = Math.max(1, Math.min(5, pageCount));

  useEffect(() => {
    let disposed = false;
    let prepared: Preview | null = null;
    const release = (item: Preview) => { void command("literature_preview_release", { id: item.id }).catch(() => undefined); };
    setLoading(true);
    setError("");
    setPreview(null);
    void command<Preview>("literature_preview_page", { sourcePath, pageNumber: page }).then((result) => {
      if (disposed) { release(result); return; }
      prepared = result;
      setPreview(result);
      setLoading(false);
    }).catch((cause: unknown) => {
      if (disposed) return;
      setError(cause instanceof Error ? cause.message : String(cause));
      setLoading(false);
    });
    return () => { disposed = true; if (prepared) release(prepared); };
  }, [sourcePath, page]);

  return (
    <section className="recognition-preview" aria-label="PDF 原文预览">
      <div className="recognition-preview__toolbar">
        <label>原文第 <select aria-label="原文预览页码" value={page} onChange={(event) => setPage(Number(event.target.value))}>
          {Array.from({ length: limit }, (_, index) => <option key={index + 1} value={index + 1}>{index + 1}</option>)}
        </select> 页</label>
        <button className="button button--secondary button--small" disabled={!preview} onClick={() => setZoom((current) => !current)}>{zoom ? "适应宽度" : "放大核对"}</button>
      </div>
      <div className="recognition-preview__page" aria-busy={loading}>
        {loading ? <p className="muted" role="status">正在生成原文预览…</p> : error ? <p className="inline-error" role="alert">{error}</p> : preview ? (
          <img src={convertFileSrc(preview.path)} alt={`PDF 第 ${page} 页原文`} style={{ width: zoom ? "180%" : "100%" }}
            onError={() => setError("预览图片加载失败；仍可填写并保存文献信息。")} />
        ) : null}
      </div>
      <small>对照原文核对右侧信息；预览仅在本机生成。</small>
    </section>
  );
}

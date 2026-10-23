import { useCallback, useEffect, useMemo, useRef, useState } from "react";

const THUMBNAIL_ITEM_HEIGHT = 188;
const THUMBNAIL_OVERSCAN = 4;
const MAX_THUMBNAIL_CACHE = 72;

type PdfThumbnailNavigatorProps = {
  totalPages: number;
  currentPage: number;
  rotation: number;
  renderThumbnail: (pageNumber: number, width: number) => Promise<string | null>;
  onSelect: (pageNumber: number) => void;
};

function clamp(value: number, min: number, max: number) {
  return Math.max(min, Math.min(max, value));
}

export function PdfThumbnailNavigator({
  totalPages,
  currentPage,
  rotation,
  renderThumbnail,
  onSelect,
}: PdfThumbnailNavigatorProps) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const scrollFrameRef = useRef(0);
  const cacheRef = useRef(new Map<number, string>());
  const pendingRef = useRef(new Set<number>());
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(560);
  const [, setCacheRevision] = useState(0);

  useEffect(() => {
    cacheRef.current.clear();
    pendingRef.current.clear();
    setCacheRevision((value) => value + 1);
  }, [rotation]);

  useEffect(() => {
    const element = scrollRef.current;
    if (!element) return;
    const update = () => setViewportHeight(Math.max(220, element.clientHeight));
    update();
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const range = useMemo(() => {
    const pageCount = Math.max(1, totalPages);
    const firstVisible = Math.floor(scrollTop / THUMBNAIL_ITEM_HEIGHT) + 1;
    const visibleCount = Math.ceil(viewportHeight / THUMBNAIL_ITEM_HEIGHT);
    return {
      start: clamp(firstVisible - THUMBNAIL_OVERSCAN, 1, pageCount),
      end: clamp(firstVisible + visibleCount + THUMBNAIL_OVERSCAN, 1, pageCount),
    };
  }, [scrollTop, totalPages, viewportHeight]);

  const visiblePages = useMemo(() => {
    const pages: number[] = [];
    for (let page = range.start; page <= range.end; page += 1) pages.push(page);
    return pages;
  }, [range.end, range.start]);

  useEffect(() => {
    let cancelled = false;
    const run = async () => {
      for (const pageNumber of visiblePages) {
        if (cancelled || cacheRef.current.has(pageNumber) || pendingRef.current.has(pageNumber)) {
          continue;
        }
        pendingRef.current.add(pageNumber);
        try {
          const dataUrl = await renderThumbnail(pageNumber, 132);
          if (cancelled || !dataUrl) continue;
          cacheRef.current.set(pageNumber, dataUrl);
          while (cacheRef.current.size > MAX_THUMBNAIL_CACHE) {
            const candidate = cacheRef.current.keys().next().value as number | undefined;
            if (candidate === undefined) break;
            if (Math.abs(candidate - currentPage) <= 3) {
              const value = cacheRef.current.get(candidate);
              cacheRef.current.delete(candidate);
              if (value) cacheRef.current.set(candidate, value);
              continue;
            }
            cacheRef.current.delete(candidate);
          }
          setCacheRevision((value) => value + 1);
        } catch {
          // A thumbnail is optional navigation chrome; a single page failure must not break the list.
        } finally {
          pendingRef.current.delete(pageNumber);
        }
      }
    };
    void run();
    return () => {
      cancelled = true;
    };
  }, [currentPage, renderThumbnail, rotation, visiblePages]);

  useEffect(() => {
    const element = scrollRef.current;
    if (!element || totalPages <= 0) return;
    const page = clamp(currentPage, 1, totalPages);
    const top = (page - 1) * THUMBNAIL_ITEM_HEIGHT;
    const bottom = top + THUMBNAIL_ITEM_HEIGHT;
    const visibleTop = element.scrollTop;
    const visibleBottom = visibleTop + element.clientHeight;
    if (top >= visibleTop && bottom <= visibleBottom) return;
    const target = Math.max(0, top - Math.max(0, element.clientHeight - THUMBNAIL_ITEM_HEIGHT) / 2);
    element.scrollTo({ top: target, behavior: "smooth" });
  }, [currentPage, totalPages]);

  // Coalesce native scroll events to one state update per frame.
  const handleScroll = useCallback(() => {
    if (scrollFrameRef.current) return;
    scrollFrameRef.current = window.requestAnimationFrame(() => {
      scrollFrameRef.current = 0;
      const element = scrollRef.current;
      if (element) setScrollTop(element.scrollTop);
    });
  }, []);

  useEffect(() => () => window.cancelAnimationFrame(scrollFrameRef.current), []);

  const totalHeight = Math.max(1, totalPages) * THUMBNAIL_ITEM_HEIGHT;

  return (
    <div
      ref={scrollRef}
      className="pdf-thumbnail-navigator"
      onScroll={handleScroll}
      data-thumbnail-cache-size={cacheRef.current.size}
      data-thumbnail-pending={pendingRef.current.size}
      data-thumbnail-range={`${range.start}-${range.end}`}
    >
      <div className="pdf-thumbnail-virtual-list" style={{ height: totalHeight }}>
        {visiblePages.map((pageNumber) => {
          const dataUrl = cacheRef.current.get(pageNumber);
          return (
            <button
              key={pageNumber}
              type="button"
              className={pageNumber === currentPage ? "active" : ""}
              style={{ top: (pageNumber - 1) * THUMBNAIL_ITEM_HEIGHT }}
              onClick={() => onSelect(pageNumber)}
              aria-label={`跳转到第 ${pageNumber} 页`}
            >
              <span className="pdf-thumbnail-preview">
                {dataUrl ? <img src={dataUrl} alt="" draggable={false} /> : <i>正在生成缩略图…</i>}
              </span>
              <strong>第 {pageNumber} 页</strong>
            </button>
          );
        })}
      </div>
    </div>
  );
}

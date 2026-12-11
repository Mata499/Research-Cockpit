import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Check, ChevronDown, ChevronRight, Save } from "lucide-react";
import { ErrorNotice } from "../components/ErrorNotice";
import { TextEditor } from "../components/TextEditor";
import { PageHeader } from "../components/PageHeader";
import { command } from "../lib/backend";
import { beijingCurrentYear, beijingToday, formatBeijingDateTime } from "../lib/timezone";
import type { DailyReview } from "../types";

interface ReviewIndexItem {
  reviewDate: string;
  completed: boolean;
}

type SaveStatus = "saved" | "dirty" | "saving" | "error";

const AUTO_SAVE_DELAY = 700;

export function ReviewPage() {
  const today = beijingToday();
  const [selectedDate, setSelectedDate] = useState(today);
  const [index, setIndex] = useState<ReviewIndexItem[]>([]);
  const [review, setReview] = useState<DailyReview | null>(null);
  const [content, setContent] = useState("");
  const [savedContent, setSavedContent] = useState("");
  const [saveStatus, setSaveStatus] = useState<SaveStatus>("saved");
  const [error, setError] = useState("");
  const [expandedYears, setExpandedYears] = useState<Set<number>>(new Set([beijingCurrentYear()]));
  const [expandedMonths, setExpandedMonths] = useState<Set<string>>(new Set([today.slice(0, 7)]));

  const selectedDateRef = useRef(selectedDate);
  const contentRef = useRef(content);
  const savedContentRef = useRef(savedContent);
  const saveTimerRef = useRef<number | null>(null);
  const saveQueueRef = useRef<Promise<void>>(Promise.resolve());
  const loadRequestRef = useRef(0);

  useEffect(() => { selectedDateRef.current = selectedDate; }, [selectedDate]);
  useEffect(() => { contentRef.current = content; }, [content]);
  useEffect(() => { savedContentRef.current = savedContent; }, [savedContent]);

  const loadIndex = useCallback(async () => {
    setIndex(await command<ReviewIndexItem[]>("daily_reviews_index"));
  }, []);

  const queueSave = useCallback((date: string, snapshot: string) => {
    const run = async () => {
      setSaveStatus("saving");
      try {
        const item = await command<DailyReview>("daily_review_upsert", {
          input: {
            reviewDate: date,
            content: snapshot,
            completed: snapshot.trim().length > 0,
          },
        });
        if (selectedDateRef.current === date && contentRef.current === snapshot) {
          setReview(item);
          setSavedContent(snapshot);
          setSaveStatus("saved");
          setError("");
        }
        await loadIndex();
      } catch (cause) {
        if (selectedDateRef.current === date) {
          setSaveStatus("error");
          setError(cause instanceof Error ? cause.message : String(cause));
        }
        throw cause;
      }
    };
    const next = saveQueueRef.current.catch(() => undefined).then(run);
    saveQueueRef.current = next.catch(() => undefined);
    return next;
  }, [loadIndex]);

  const flushPendingSave = useCallback(async () => {
    if (saveTimerRef.current !== null) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    const date = selectedDateRef.current;
    const snapshot = contentRef.current;
    if (snapshot !== savedContentRef.current) {
      await queueSave(date, snapshot);
    } else {
      await saveQueueRef.current;
    }
  }, [queueSave]);

  const scheduleSave = useCallback((date: string, snapshot: string) => {
    if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void queueSave(date, snapshot).catch(() => undefined);
    }, AUTO_SAVE_DELAY);
  }, [queueSave]);

  useEffect(() => {
    void loadIndex().catch((cause) => setError(cause instanceof Error ? cause.message : String(cause)));
  }, [loadIndex]);

  const loadReview = useCallback(async (date: string) => {
    const requestId = ++loadRequestRef.current;
    setError("");
    try {
      const item = await command<DailyReview | null>("daily_review_get", { date });
      if (requestId !== loadRequestRef.current || selectedDateRef.current !== date) return;
      const nextContent = item?.content ?? "";
      setReview(item);
      setContent(nextContent);
      setSavedContent(nextContent);
      setSaveStatus("saved");
    } catch (cause) {
      if (requestId === loadRequestRef.current) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    }
  }, []);

  useEffect(() => {
    void loadReview(selectedDate);
  }, [loadReview, selectedDate]);

  useEffect(() => {
    const handleBeforeUnload = (event: BeforeUnloadEvent) => {
      if (contentRef.current === savedContentRef.current) return;
      event.preventDefault();
      event.returnValue = "";
    };
    const handleSave = (event: Event) => {
      event.preventDefault();
      void flushPendingSave().catch(() => undefined);
    };
    window.addEventListener("beforeunload", handleBeforeUnload);
    window.addEventListener("app:save-current", handleSave);
    return () => {
      window.removeEventListener("beforeunload", handleBeforeUnload);
      window.removeEventListener("app:save-current", handleSave);
      if (saveTimerRef.current !== null) window.clearTimeout(saveTimerRef.current);
      if (contentRef.current !== savedContentRef.current) {
        void queueSave(selectedDateRef.current, contentRef.current).catch(() => undefined);
      }
    };
  }, [flushPendingSave, queueSave]);

  const selectDate = async (date: string) => {
    if (date === selectedDateRef.current) return;
    try {
      await flushPendingSave();
      selectedDateRef.current = date;
      setSelectedDate(date);
    } catch {
      // 保留当前日期，等待用户重试保存。
    }
  };

  const tree = useMemo(() => {
    const dates = new Set(index.map((item) => item.reviewDate));
    dates.add(today);
    const result = new Map<number, Map<string, string[]>>();
    Array.from(dates).sort().forEach((date) => {
      const year = Number(date.slice(0, 4));
      const month = date.slice(0, 7);
      if (!result.has(year)) result.set(year, new Map());
      const months = result.get(year)!;
      if (!months.has(month)) months.set(month, []);
      months.get(month)!.push(date);
    });
    return result;
  }, [index, today]);

  const completedDates = useMemo(
    () => new Set(index.filter((item) => item.completed).map((item) => item.reviewDate)),
    [index],
  );

  const statusLabel = saveStatus === "saved"
    ? "已保存"
    : saveStatus === "saving"
      ? "保存中…"
      : saveStatus === "error"
        ? "保存失败"
        : "待保存";

  return (
    <div className="page workspace-page review-page">
      <PageHeader
        title="日复盘"
        actions={<button type="button" className={`save-state ${saveStatus}`} disabled={saveStatus === "saving"} onClick={() => void flushPendingSave().catch(() => undefined)}><Save size={14} />{statusLabel}</button>}
      />
      {error ? <ErrorNotice message={error} onRetry={() => void flushPendingSave().catch(() => undefined)} /> : null}
      <div className="review-layout">
        <aside className="review-tree">
          {Array.from(tree.entries()).map(([year, months]) => (
            <div key={year}>
              <button
                className="tree-toggle"
                onClick={() => setExpandedYears((current) => {
                  const next = new Set(current);
                  next.has(year) ? next.delete(year) : next.add(year);
                  return next;
                })}
              >
                {expandedYears.has(year) ? <ChevronDown size={15} /> : <ChevronRight size={15} />}
                <strong>{year} 年</strong>
              </button>
              {expandedYears.has(year) ? (
                <div className="tree-months">
                  {Array.from(months.entries()).map(([month, dates]) => (
                    <div key={month}>
                      <button
                        className="tree-toggle"
                        onClick={() => setExpandedMonths((current) => {
                          const next = new Set(current);
                          next.has(month) ? next.delete(month) : next.add(month);
                          return next;
                        })}
                      >
                        {expandedMonths.has(month) ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                        <span>{Number(month.slice(5))} 月</span>
                      </button>
                      {expandedMonths.has(month) ? (
                        <div className="tree-days">
                          {dates.map((date) => {
                            const completed = completedDates.has(date);
                            return (
                              <button key={date} className={selectedDate === date ? "active" : ""} onClick={() => void selectDate(date)}>
                                <span>{Number(date.slice(8))} 日</span>{completed ? <Check size={13} /> : null}
                              </button>
                            );
                          })}
                        </div>
                      ) : null}
                    </div>
                  ))}
                </div>
              ) : null}
            </div>
          ))}
        </aside>
        <section className="review-editor-wrap">
          <TextEditor
            className="review-text-editor"
            value={content}
            onChange={(value) => {
              setContent(value);
              contentRef.current = value;
              setSaveStatus("dirty");
              scheduleSave(selectedDateRef.current, value);
            }}
            placeholder="写下今天值得记住的内容…"
            rows={24}
          />
          <footer>
            <span>{selectedDate}</span>
            {review?.updatedAt ? <span>最后修改：{formatBeijingDateTime(review.updatedAt)}</span> : null}
          </footer>
        </section>
      </div>
    </div>
  );
}

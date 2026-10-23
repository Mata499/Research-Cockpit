import type {
  DetectedAuthorField,
  DetectedListField,
  DetectedTextField,
  DetectedYearField,
  LiteratureAuthor,
  LiteratureDetection,
  LiteratureOnlineVerification,
} from "../types";
import { command, inTauri } from "./backend";

const crossrefBaseUrl = "https://api.crossref.org/works";
const defaultTimeoutMs = 12000;
const maxSearchResults = 5;
const onlineSource = "Crossref 权威元数据";

type CrossrefDate = { "date-parts"?: number[][] };
type CrossrefAuthor = { given?: string; family?: string; name?: string; ORCID?: string; affiliation?: Array<{ name?: string }> };
type CrossrefWork = {
  DOI?: string;
  title?: string[];
  author?: CrossrefAuthor[];
  "container-title"?: string[];
  type?: string;
  abstract?: string;
  subject?: string[];
  score?: number;
  issued?: CrossrefDate;
  published?: CrossrefDate;
  "published-print"?: CrossrefDate;
  "published-online"?: CrossrefDate;
};
type CrossrefSingleResponse = { status?: string; message?: CrossrefWork };
type CrossrefSearchResponse = { status?: string; message?: { items?: CrossrefWork[] } };

type CanonicalCandidate = {
  doi: string;
  title: string;
  authors: LiteratureAuthor[];
  year: number | null;
  journal: string;
  documentType: "article" | "conference" | "thesis" | "preprint" | "other";
  abstractText: string;
  providerScore: number;
};

type MatchEvaluation = {
  accepted: boolean;
  score: number;
  titleSimilarity: number;
  authorSimilarity: number;
  yearAgreement: boolean | null;
  journalSimilarity: number;
  notes: string[];
};

export type LiteratureRecognitionEdits = {
  title: string;
  authors: LiteratureAuthor[];
  yearText: string;
  journal: string;
  doi: string;
  abstractText: string;
  keywordsText: string;
  documentType: string;
};

// Manual corrections are evidence for retrying identity lookup, not permission
// for the next response to overwrite what the user has already entered.
export function prepareLiteratureRecognitionRetry(
  detection: LiteratureDetection,
  edits: LiteratureRecognitionEdits,
): LiteratureDetection {
  const manualField = <T,>(field: { value: T; confidence: number; source: string; warning: string | null }, value: T) =>
    JSON.stringify(field.value) === JSON.stringify(value) ? field
      : { ...field, value, source: "人工确认", confidence: value == null || value === "" || (Array.isArray(value) && !value.length) ? 0 : 0.9,
        warning: null };
  const authors = edits.authors.filter((author) => author.name.trim()).map((author) => ({ ...author, name: author.name.trim() }));
  const names = authors.map((author) => author.name);
  const keywords = [...new Set(edits.keywordsText.split(/[,，;；、\n]+/).map((value) => value.trim()).filter(Boolean))];
  const year = /^\d{4}$/.test(edits.yearText.trim()) ? Number(edits.yearText.trim()) : null;
  const corrected = {
    ...detection,
    title: manualField(detection.title, edits.title.trim()),
    authors: manualField(detection.authors, names),
    authorDetails: JSON.stringify(names) === JSON.stringify(detection.authors.value) ? detection.authorDetails
      : manualField(detection.authorDetails, authors),
    year: manualField(detection.year, year),
    journal: manualField(detection.journal, edits.journal.trim()),
    doi: manualField(detection.doi, edits.doi.trim()),
    abstractText: manualField(detection.abstractText, edits.abstractText.trim()),
    keywords: manualField(detection.keywords, keywords),
    documentType: manualField(detection.documentType, edits.documentType),
  };
  const correctedWarnings = new Set(["title", "authors", "year", "journal", "doi", "abstractText", "keywords", "documentType"]
    .flatMap((key) => {
      const field = key as "title" | "authors" | "year" | "journal" | "doi" | "abstractText" | "keywords" | "documentType";
      return corrected[field].source === "人工确认" && detection[field].warning ? [detection[field].warning] : [];
    }));
  return { ...corrected, overallConfidence: recomputeOverallConfidence(corrected),
    warnings: detection.warnings.filter((warning) => !correctedWarnings.has(warning)) };
}

export async function enrichLiteratureDetectionsOnline(
  detections: LiteratureDetection[],
  enabled: boolean,
): Promise<LiteratureDetection[]> {
  if (!enabled || detections.length === 0) return detections;
  const result = new Array<LiteratureDetection>(detections.length);
  let nextIndex = 0;
  const workerCount = Math.min(2, detections.length);
  const workers = Array.from({ length: workerCount }, async () => {
    while (nextIndex < detections.length) {
      const index = nextIndex;
      nextIndex += 1;
      result[index] = await enrichLiteratureDetectionOnline(detections[index]);
    }
  });
  await Promise.all(workers);
  return result;
}

export async function enrichLiteratureDetectionOnline(
  detection: LiteratureDetection,
  fetchImpl: typeof fetch = crossrefFetch,
): Promise<LiteratureDetection> {
  // Retrying should replace previous online diagnostics, not accumulate stale errors.
  const oldNotes = new Set(detection.onlineVerification?.notes ?? []);
  detection = { ...detection, onlineVerification: undefined, warnings: detection.warnings.filter((warning) =>
    !oldNotes.has(warning) && !warning.startsWith("在线权威校验：")) };
  const checkedAt = new Date().toISOString();
  const fallbackNotes: string[] = [];
  let doiFailure: LiteratureOnlineVerification | undefined;
  try {
    const localDoi = normalizeDoi(detection.doi.value);
    if (localDoi) {
      try {
        if (!/^10\.\d{4,9}\/\S+$/.test(localDoi)) throw new CrossrefHttpError(400);
        const response = await fetchJson<CrossrefSingleResponse>(
          `${crossrefBaseUrl}/${encodeURIComponent(localDoi).replace(/%2F/gi, "/")}`,
          fetchImpl,
        );
        const candidate = response.message ? crossrefWorkToCandidate(response.message) : null;
        if (candidate?.doi && candidate.doi === localDoi) {
          const evaluation = evaluateMatch(detection, candidate, true);
          if (evaluation.accepted) return applyCanonicalCandidate(detection, candidate, evaluation, "doi", checkedAt);
          doiFailure = {
            provider: "crossref", mode: "doi", status: "conflict", checkedAt,
            matchScore: evaluation.score, canonicalDoi: candidate.doi, canonicalTitle: candidate.title,
            notes: evaluation.notes,
          };
        } else {
          doiFailure = {
            provider: "crossref", mode: "doi", status: "no-match", checkedAt,
            matchScore: 0, canonicalDoi: "", canonicalTitle: "",
            notes: ["Crossref 未返回该 DOI 的可用元数据。"],
          };
        }
      } catch (cause) {
        // A missing or malformed DOI should not block title-based recovery.
        // Network outages and rate limits are not resolved by a second query.
        if (!(cause instanceof CrossrefHttpError) || ![400, 404, 422].includes(cause.status)) throw cause;
        doiFailure = {
          provider: "crossref",
          mode: "doi",
          status: "no-match",
          matchScore: 0,
          checkedAt,
          canonicalDoi: "",
          canonicalTitle: "",
          notes: [`DOI 查询没有找到记录（HTTP ${cause.status}）。`],
        };
      }
      fallbackNotes.push("原 DOI 未通过核验，已改用题目检索；只有可信题录匹配才会修正 DOI。");
    }

    if (detection.documentType.value === "thesis" && detection.documentType.confidence >= 0.70) {
      return withVerification(detection, doiFailure ?? {
        provider: "crossref",
        mode: "bibliographic",
        status: "skipped",
        matchScore: 0,
        checkedAt,
        canonicalDoi: "",
        canonicalTitle: "",
        notes: ["已识别为学位论文且没有 DOI，保持纯本地识别，不发送模糊题录查询。"],
      });
    }

    if (!isSearchableLocalTitle(detection.title.value, detection.title.confidence)) {
      return withVerification(detection, doiFailure ?? {
        provider: "crossref",
        mode: "bibliographic",
        status: "skipped",
        matchScore: 0,
        checkedAt,
        canonicalDoi: "",
        canonicalTitle: "",
        notes: ["本地题目信号不足，未向在线服务发送模糊检索请求。"],
      });
    }

    const query = buildBibliographicQuery(detection);
    const url = new URL(crossrefBaseUrl);
    url.searchParams.set("query.bibliographic", query);
    url.searchParams.set("rows", String(maxSearchResults));
    const response = await fetchJson<CrossrefSearchResponse>(url.toString(), fetchImpl);
    const candidates = (response.message?.items ?? [])
      .map(crossrefWorkToCandidate)
      .filter((candidate): candidate is CanonicalCandidate => Boolean(candidate?.title));

    const ranked = candidates.map((candidate) => ({ candidate, evaluation: evaluateMatch(detection, candidate, false) }))
      .sort((left, right) => right.evaluation.score - left.evaluation.score);
    const best = ranked.find((item) => item.evaluation.accepted) ?? ranked[0];
    const ambiguous = best?.evaluation.accepted && ranked.some((other) => other !== best
      && other.evaluation.accepted && other.candidate.doi !== best.candidate.doi
      && best.evaluation.score - other.evaluation.score < 0.04);
    if (!best || !best.evaluation.accepted || ambiguous) {
      if (doiFailure?.status === "conflict" && !ambiguous) {
        return withVerification(detection, { ...doiFailure, notes: [...doiFailure.notes, ...fallbackNotes,
          "题目检索也未找到可信记录，请核对 DOI 与本文是否对应。"] });
      }
      return withVerification(detection, {
        provider: "crossref",
        mode: "bibliographic",
        status: ambiguous ? "conflict" : "no-match",
        matchScore: best?.evaluation.score ?? 0,
        checkedAt,
        canonicalDoi: best?.candidate.doi ?? "",
        canonicalTitle: best?.candidate.title ?? "",
        notes: ambiguous ? [...fallbackNotes, "存在多个相近的文献记录，无法可靠确定本文，请补充 DOI 或作者后重试。"] : [...fallbackNotes, ...(best?.evaluation.notes.length
          ? best.evaluation.notes
          : ["未找到与本地题目、作者、年份足够一致的 Crossref 记录，未自动覆盖。"])],
      });
    }
    best.evaluation.notes.unshift(...fallbackNotes);
    if (doiFailure && detection.doi.source === "人工确认" && normalizeDoi(detection.doi.value) !== best.candidate.doi) {
      return withVerification(detection, {
        provider: "crossref", mode: "bibliographic", status: "conflict", checkedAt, matchScore: best.evaluation.score,
        canonicalDoi: best.candidate.doi, canonicalTitle: best.candidate.title,
        notes: [...best.evaluation.notes, `手工输入的 DOI 与匹配记录不同；候选 DOI：${best.candidate.doi}。请核对后修正。`],
      });
    }
    // Discard a disproved DOI only after a unique bibliographic match succeeds.
    const recovered = doiFailure ? { ...detection, doi: { ...detection.doi, confidence: 0 } } : detection;
    return applyCanonicalCandidate(recovered, best.candidate, best.evaluation, "bibliographic", checkedAt);
  } catch (cause) {
    const message = cause instanceof Error ? cause.message : String(cause);
    return withVerification(detection, {
      provider: "crossref",
      mode: normalizeDoi(detection.doi.value) ? "doi" : "bibliographic",
      status: "unavailable",
      matchScore: 0,
      checkedAt,
      canonicalDoi: "",
      canonicalTitle: "",
      notes: [...fallbackNotes, `Crossref 在线校验暂不可用（${compactError(message)}），已完整保留本地识别结果。`],
    });
  }
}

class CrossrefHttpError extends Error {
  constructor(readonly status: number) {
    super(`HTTP ${status}`);
  }
}

const crossrefFetch: typeof fetch = async (input, init) => {
  if (!inTauri()) return fetch(input, init);
  const url = new URL(String(input));
  const doi = url.pathname.startsWith("/works/") ? decodeURIComponent(url.pathname.slice(7)) : null;
  const query = url.searchParams.get("query.bibliographic");
  const result = await command<{ status: number; body: string }>("literature_crossref_lookup", {
    input: { doi, query },
  });
  return new Response(result.body, { status: result.status, headers: { "content-type": "application/json" } });
};

async function fetchJson<T>(url: string, fetchImpl: typeof fetch): Promise<T> {
  const controller = new AbortController();
  const timeout = globalThis.setTimeout(() => controller.abort(), defaultTimeoutMs);
  try {
    const response = await fetchImpl(url, {
      method: "GET",
      headers: { Accept: "application/json" },
      signal: controller.signal,
      cache: "no-store",
    });
    if (!response.ok) throw new CrossrefHttpError(response.status);
    return await response.json() as T;
  } finally {
    globalThis.clearTimeout(timeout);
  }
}

function crossrefWorkToCandidate(work: CrossrefWork): CanonicalCandidate | null {
  const title = cleanInlineText(work.title?.[0] ?? "");
  if (!title) return null;
  const authors = (work.author ?? []).map(crossrefAuthorToLiteratureAuthor).filter((author) => author.name);
  return {
    doi: normalizeDoi(work.DOI ?? ""),
    title,
    authors,
    year: crossrefYear(work),
    journal: cleanInlineText(work["container-title"]?.[0] ?? ""),
    documentType: mapCrossrefDocumentType(work.type ?? ""),
    abstractText: cleanCrossrefAbstract(work.abstract ?? ""),
    providerScore: clamp01((work.score ?? 0) / 100),
  };
}

function crossrefAuthorToLiteratureAuthor(author: CrossrefAuthor): LiteratureAuthor {
  const name = cleanInlineText(author.name ?? [author.given, author.family].filter(Boolean).join(" "));
  const affiliation = cleanInlineText((author.affiliation ?? []).map((item) => item.name ?? "").filter(Boolean).join("; "));
  return {
    name,
    email: "",
    affiliation,
    isCorresponding: false,
    marker: "",
    confidence: 0.96,
    source: onlineSource,
  };
}

function crossrefYear(work: CrossrefWork): number | null {
  for (const date of [work["published-print"], work["published-online"], work.published, work.issued]) {
    const year = date?.["date-parts"]?.[0]?.[0];
    if (Number.isInteger(year) && year! >= 1500 && year! <= 2100) return year!;
  }
  return null;
}

function mapCrossrefDocumentType(value: string): CanonicalCandidate["documentType"] {
  switch (value) {
    case "journal-article":
      return "article";
    case "proceedings-article":
      return "conference";
    case "dissertation":
      return "thesis";
    case "posted-content":
      return "preprint";
    default:
      return "other";
  }
}

function evaluateMatch(
  local: LiteratureDetection,
  candidate: CanonicalCandidate,
  exactDoi: boolean,
): MatchEvaluation {
  const titleSimilarity = stringSimilarity(local.title.value, candidate.title);
  const authorSimilarity = authorListSimilarity(local.authors.value, candidate.authors.map((author) => author.name));
  const journalSimilarity = local.journal.value && candidate.journal
    ? stringSimilarity(local.journal.value, candidate.journal)
    : 0;
  const yearAgreement = local.year.value && candidate.year
    ? local.year.value === candidate.year
    : null;
  const notes: string[] = [];

  let score: number;
  let accepted: boolean;
  if (exactDoi) {
    const localTitleWeak = local.title.confidence < 0.60 || looksLikeProductionTitle(local.title.value);
    score = 0.78
      + titleSimilarity * 0.14
      + authorSimilarity * 0.04
      + journalSimilarity * 0.02
      + (yearAgreement === true ? 0.02 : 0);
    score = clamp01(score);
    accepted = titleSimilarity >= 0.48 || localTitleWeak || (
      titleSimilarity >= 0.30
      && (journalSimilarity >= 0.70 || authorSimilarity >= 0.55 || yearAgreement === true)
    );
    if (!accepted) notes.push("DOI 能解析，但 Crossref 标题与本地首页题目冲突过大，因此没有自动覆盖其他字段。");
  } else {
    // Missing evidence is unknown, not a disagreement. Normalize over signals
    // that both records contain, and require stronger titles for title-only matches.
    const signals: Array<[number, number]> = [[titleSimilarity, 0.72]];
    const authorsComparable = local.authors.value.length > 0 && candidate.authors.length > 0
      && local.authors.confidence >= 0.70;
    const journalComparable = Boolean(local.journal.value && candidate.journal)
      && local.journal.confidence >= 0.78 && !looksLikePlaceholderJournal(local.journal.value);
    if (authorsComparable) signals.push([authorSimilarity, 0.13]);
    if (journalComparable) signals.push([journalSimilarity, 0.07]);
    if (yearAgreement != null && local.year.confidence >= 0.70) signals.push([yearAgreement ? 1 : 0, 0.06]);
    score = clamp01(signals.reduce((sum, [value, weight]) => sum + value * weight, 0)
      / signals.reduce((sum, [, weight]) => sum + weight, 0));
    const corroborated = (authorsComparable && authorSimilarity >= 0.55)
      || (journalComparable && journalSimilarity >= 0.70) || yearAgreement === true;
    const authorConflict = authorsComparable && authorSimilarity < 0.20;
    const yearConflict = yearAgreement === false && local.year.confidence >= 0.80
      && Math.abs(local.year.value! - candidate.year!) > 1;
    const sufficientlySpecific = normalizeText(local.title.value).replace(/\s/g, "").length >= 24;
    const exactTitle = normalizeText(local.title.value) === normalizeText(candidate.title);
    accepted = !authorConflict && !yearConflict && score >= 0.86
      && (corroborated ? titleSimilarity >= 0.86 : exactTitle && sufficientlySpecific);
    if (!accepted) notes.push("模糊检索候选与本地题目/作者/年份的一致性不足，未自动采用。");
  }

  if (accepted) {
    notes.push(exactDoi ? "DOI 精确命中 Crossref，并通过本地版面证据交叉校验。" : "Crossref 模糊检索结果与本地题目、作者和年份达到自动采用阈值。");
    notes.push(`题目相似度 ${Math.round(titleSimilarity * 100)}%${authorSimilarity > 0 ? `，作者相似度 ${Math.round(authorSimilarity * 100)}%` : ""}。`);
  }
  return { accepted, score, titleSimilarity, authorSimilarity, yearAgreement, journalSimilarity, notes };
}

function applyCanonicalCandidate(
  detection: LiteratureDetection,
  candidate: CanonicalCandidate,
  evaluation: MatchEvaluation,
  mode: LiteratureOnlineVerification["mode"],
  checkedAt: string,
): LiteratureDetection {
  if (!evaluation.accepted) {
    return withVerification(detection, {
      provider: "crossref",
      mode,
      status: "conflict",
      matchScore: evaluation.score,
      checkedAt,
      canonicalDoi: candidate.doi,
      canonicalTitle: candidate.title,
      notes: evaluation.notes,
    });
  }

  const exactDoi = mode === "doi";
  const localTitleWeak = detection.title.confidence < 0.78 || looksLikeProductionTitle(detection.title.value);
  const localAuthorsWeak = detection.authors.confidence < 0.78 || detection.authors.value.length === 0;
  const localJournalWeak = detection.journal.confidence < 0.78
    || looksLikeUrl(detection.journal.value)
    || looksLikePlaceholderJournal(detection.journal.value);
  const localYearWeak = detection.year.confidence < 0.70 || detection.year.value == null;
  const localDoiWeak = detection.doi.confidence < 0.80 || !normalizeDoi(detection.doi.value);
  const titleAgrees = evaluation.titleSimilarity >= 0.86;
  const canonicalExtendsLocalTitle = isSubstantialTitleFragment(detection.title.value, candidate.title);

  let title = detection.title;
  let authors = detection.authors;
  let authorDetails = detection.authorDetails;
  let journal = detection.journal;
  let year = detection.year;
  let doi = detection.doi;
  let abstractText = detection.abstractText;
  let documentType = detection.documentType;
  const warnings = [...detection.warnings];

  if (!(detection.title.source === "人工确认" && detection.title.value) && candidate.title && (localTitleWeak || titleAgrees || (exactDoi && canonicalExtendsLocalTitle))) {
    const reason = exactDoi && canonicalExtendsLocalTitle && !titleAgrees
      ? "Crossref DOI 精确记录补全本地截断题目"
      : "在线权威记录与本地版面一致";
    title = textField(candidate.title, exactDoi ? 0.99 : 0.96, reason);
  }
  const canonicalAuthorsCompleteEnough = candidate.authors.length >= detection.authors.value.length
    && evaluation.authorSimilarity >= 0.55;
  if (!(detection.authors.source === "人工确认" && detection.authors.value.length) && candidate.authors.length && (localAuthorsWeak || canonicalAuthorsCompleteEnough || evaluation.authorSimilarity >= 0.82 || (exactDoi && titleAgrees))) {
    const mergedAuthors = candidate.authors.map((author) => {
      const localAuthor = detection.authorDetails.value.find((item) => nameSimilarity(item.name, author.name) >= 0.82);
      return localAuthor ? { ...author, email: localAuthor.email, affiliation: author.affiliation || localAuthor.affiliation,
        isCorresponding: localAuthor.isCorresponding, marker: localAuthor.marker } : author;
    });
    const names = candidate.authors.map((author) => author.name);
    authors = listField(names, exactDoi ? 0.98 : 0.94, "在线权威作者列表，并与本文身份匹配");
    authorDetails = authorField(mergedAuthors, exactDoi ? 0.98 : 0.94, "在线权威作者列表，并与本文身份匹配");
  }
  if (!(detection.journal.source === "人工确认" && detection.journal.value) && candidate.journal && (localJournalWeak || evaluation.journalSimilarity >= 0.70 || exactDoi)) {
    journal = textField(candidate.journal, exactDoi ? 0.99 : 0.95, "在线权威来源刊名");
  }
  if (!(detection.year.source === "人工确认" && detection.year.value != null) && candidate.year && (localYearWeak || evaluation.yearAgreement !== false)) {
    year = yearField(candidate.year, exactDoi ? 0.98 : 0.94, "在线权威出版日期");
  }
  if ((detection.doi.source !== "人工确认" || !detection.doi.value) && candidate.doi && (localDoiWeak || exactDoi || evaluation.score >= 0.84)) {
    doi = textField(candidate.doi, exactDoi ? 1 : 0.97, "Crossref canonical DOI");
  }
  if (!(detection.abstractText.source === "人工确认" && detection.abstractText.value) && candidate.abstractText && (detection.abstractText.confidence < 0.58 || !plausibleAbstract(detection.abstractText.value))) {
    abstractText = textField(candidate.abstractText, 0.86, "Crossref deposited abstract；仅在本地摘要缺失或低可信时采用");
  }
  if (detection.documentType.source !== "人工确认" && candidate.documentType !== "other" && detection.documentType.confidence < 0.80) {
    documentType = textField(candidate.documentType, 0.94, "Crossref work type");
  }

  const canonicalSummary = `在线权威校验：Crossref ${mode === "doi" ? "DOI 精确命中" : "题录匹配"}，匹配度 ${Math.round(evaluation.score * 100)}%。`;
  addWarning(warnings, canonicalSummary);

  const enriched = {
    ...detection,
    title,
    authors,
    authorDetails,
    journal,
    year,
    doi,
    abstractText,
    documentType,
    warnings,
  };
  const finalWarnings = reconcileResolvedWarnings(warnings, enriched);

  return {
    ...enriched,
    warnings: finalWarnings,
    overallConfidence: recomputeOverallConfidence(enriched),
    onlineVerification: {
      provider: "crossref",
      mode,
      status: "matched",
      matchScore: evaluation.score,
      checkedAt,
      canonicalDoi: candidate.doi,
      canonicalTitle: candidate.title,
      notes: evaluation.notes,
    },
  };
}

function withVerification(
  detection: LiteratureDetection,
  verification: LiteratureOnlineVerification,
): LiteratureDetection {
  const warnings = [...detection.warnings];
  if (verification.status !== "matched") {
    for (const note of verification.notes) addWarning(warnings, note);
  }
  return { ...detection, warnings, onlineVerification: verification };
}

function textField(value: string, confidence: number, reason: string): DetectedTextField {
  return { value, confidence, source: onlineSource, warning: null, evidence: reason };
}

function listField(value: string[], confidence: number, reason: string): DetectedListField {
  return { value, confidence, source: onlineSource, warning: null, evidence: reason };
}

function authorField(value: LiteratureAuthor[], confidence: number, reason: string): DetectedAuthorField {
  return { value, confidence, source: onlineSource, warning: null, evidence: reason };
}

function yearField(value: number, confidence: number, reason: string): DetectedYearField {
  return { value, confidence, source: onlineSource, warning: null, evidence: reason };
}

function recomputeOverallConfidence(detection: LiteratureDetection): number {
  const weighted = [
    [detection.title.confidence, 2.0],
    [detection.authors.confidence, 1.4],
    [detection.year.confidence, 0.8],
    [detection.journal.confidence, 0.8],
    [detection.doi.confidence, 0.7],
    [detection.abstractText.confidence, 1.3],
    [detection.keywords.confidence, 0.5],
    [detection.documentType.confidence, 0.4],
  ] as const;
  const totalWeight = weighted.reduce((sum, [, weight]) => sum + weight, 0);
  return clamp01(weighted.reduce((sum, [confidence, weight]) => sum + confidence * weight, 0) / totalWeight);
}

function buildBibliographicQuery(detection: LiteratureDetection): string {
  const journal = looksLikePlaceholderJournal(detection.journal.value)
    ? ""
    : detection.journal.value;
  return [
    detection.title.value,
    ...detection.authors.value.slice(0, 2),
    journal,
    detection.year.value?.toString() ?? "",
  ].map(cleanInlineText).filter(Boolean).join(" ");
}

function isSearchableLocalTitle(value: string, confidence: number): boolean {
  const minLength = /\p{Script=Han}/u.test(value) ? 8 : 18;
  return confidence >= 0.55 && normalizeText(value).length >= minLength && !looksLikeProductionTitle(value);
}

function plausibleAbstract(value: string): boolean {
  const normalized = cleanInlineText(value);
  const minLength = /\p{Script=Han}/u.test(normalized) ? 30 : 80;
  return normalized.length >= minLength && /[.!?。！？]/.test(normalized);
}

function cleanCrossrefAbstract(value: string): string {
  return cleanInlineText(value
    .replace(/<jats:[^>]+>/gi, " ")
    .replace(/<\/jats:[^>]+>/gi, " ")
    .replace(/<[^>]+>/g, " ")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'"));
}

function authorListSimilarity(left: string[], right: string[]): number {
  if (!left.length || !right.length) return 0;
  let matched = 0;
  const used = new Set<number>();
  for (const local of left) {
    let bestIndex = -1;
    let bestScore = 0;
    for (let index = 0; index < right.length; index += 1) {
      if (used.has(index)) continue;
      const score = nameSimilarity(local, right[index]);
      if (score > bestScore) {
        bestIndex = index;
        bestScore = score;
      }
    }
    if (bestIndex >= 0 && bestScore >= 0.62) {
      used.add(bestIndex);
      matched += bestScore;
    }
  }
  // The local list is often incomplete. Check how much of the observed local
  // evidence is supported; extra canonical authors are not contradictions.
  return clamp01(matched / left.length);
}

function nameSimilarity(left: string, right: string): number {
  const leftTokens = tokenSet(left);
  const rightTokens = tokenSet(right);
  if (!leftTokens.size || !rightTokens.size) return 0;
  const intersection = [...leftTokens].filter((token) => rightTokens.has(token)).length;
  const union = new Set([...leftTokens, ...rightTokens]).size;
  const tokenScore = union ? intersection / union : 0;
  const compactLeft = [...leftTokens].join("");
  const compactRight = [...rightTokens].join("");
  const compactScore = stringSimilarity(compactLeft, compactRight);
  return Math.max(tokenScore, compactScore * 0.92);
}


function isSubstantialTitleFragment(local: string, canonical: string): boolean {
  const localNormalized = normalizeText(local);
  const canonicalNormalized = normalizeText(canonical);
  if (!localNormalized || !canonicalNormalized || localNormalized === canonicalNormalized) return false;
  const compactLocal = localNormalized.replace(/\s+/g, "");
  const compactCanonical = canonicalNormalized.replace(/\s+/g, "");
  if (compactLocal.length < 24 || compactCanonical.length <= compactLocal.length) return false;
  return compactCanonical.includes(compactLocal)
    && compactLocal.length / compactCanonical.length >= 0.30;
}

function stringSimilarity(left: string, right: string): number {
  const a = normalizeText(left);
  const b = normalizeText(right);
  if (!a || !b) return 0;
  if (a === b) return 1;
  const aTokens = tokenSet(a);
  const bTokens = tokenSet(b);
  const intersection = [...aTokens].filter((token) => bTokens.has(token)).length;
  const union = new Set([...aTokens, ...bTokens]).size;
  const jaccard = union ? intersection / union : 0;
  const containment = Math.min(aTokens.size, bTokens.size) > 0
    ? intersection / Math.min(aTokens.size, bTokens.size)
    : 0;
  return clamp01(jaccard * 0.62 + containment * 0.38);
}

function tokenSet(value: string): Set<string> {
  const tokens = new Set<string>();
  for (const token of normalizeText(value).split(" ")) {
    // Chinese has no word-separating spaces. Bigrams tolerate minor OCR and
    // wording differences without treating any shared single character as a match.
    for (const part of token.match(/\p{Script=Han}+|[^\p{Script=Han}]+/gu) ?? []) {
      if (/\p{Script=Han}/u.test(part)) {
        const chars = [...part];
        if (chars.length === 1) tokens.add(part);
        for (let index = 0; index < chars.length - 1; index += 1) tokens.add(chars[index] + chars[index + 1]);
      } else if (part.length > 1) tokens.add(part);
    }
  }
  return tokens;
}

function normalizeText(value: string): string {
  return value
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "")
    .toLowerCase()
    .replace(/&/g, " and ")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function normalizeDoi(value: string): string {
  return value
    .trim()
    .replace(/^https?:\/\/(?:dx\.)?doi\.org\//i, "")
    .replace(/^doi\s*:\s*/i, "")
    .replace(/[\s.,;:)>\]}]+$/g, "")
    .toLowerCase();
}

function cleanInlineText(value: string): string {
  return value.replace(/\s+/g, " ").trim();
}

function looksLikeProductionTitle(value: string): boolean {
  const lower = value.toLowerCase().trim();
  return !lower
    || /\b(crossmark|proof|galley|untitled|manuscript)\b/.test(lower)
    || /\.(?:eps|ai|svg|jpe?g|png|tiff?|indd|docx?|tex)$/.test(lower)
    || /^[a-z]{2,10}[-_]\d{2,}(?:[-_.]\d+)*(?:\s+\d+\.\.\d+)?$/i.test(lower);
}

function looksLikeUrl(value: string): boolean {
  return /^(?:https?:\/\/|www\.)/i.test(value.trim());
}

function looksLikePlaceholderJournal(value: string): boolean {
  const normalized = cleanInlineText(value).toLowerCase();
  if (!normalized) return false;
  return /(?:^|[\s,])vol\.?\s*x{1,4}\b/i.test(normalized)
    || /(?:^|[\s,])no\.?\s*x{1,4}\b/i.test(normalized)
    || /\bmonth\s+x{1,4}\b/i.test(normalized)
    || /\bx{4}\b/.test(normalized)
    || /xxxx-xxxx/.test(normalized);
}

function reconcileResolvedWarnings(
  warnings: string[],
  detection: LiteratureDetection,
): string[] {
  const overallConfidence = recomputeOverallConfidence(detection);
  return warnings.filter((warning) => {
    if (warning.startsWith("未可靠识别论文题目")
      && detection.title.value.trim()
      && detection.title.confidence >= 0.70) return false;
    if (warning.startsWith("未可靠识别完整作者列表")
      && detection.authors.value.length > 0
      && detection.authors.confidence >= 0.70) return false;
    if (warning.startsWith("未可靠识别出版年份")
      && detection.year.value != null
      && detection.year.confidence >= 0.70) return false;
    if (warning.startsWith("未可靠识别期刊、会议或学位授予单位")
      && detection.journal.value.trim()
      && detection.journal.confidence >= 0.70
      && !looksLikePlaceholderJournal(detection.journal.value)) return false;
    if (warning.startsWith("未识别 DOI") && normalizeDoi(detection.doi.value)) return false;
    if (warning.startsWith("未可靠识别关键词")
      && detection.keywords.value.length > 0
      && detection.keywords.confidence >= 0.60) return false;
    if (warning.startsWith("文献类型为规则推断")
      && detection.documentType.value.trim()
      && detection.documentType.confidence >= 0.80) return false;
    if (warning.startsWith("整体识别置信度较低") && overallConfidence >= 0.60) return false;
    return true;
  });
}

function addWarning(warnings: string[], value: string) {
  const normalized = value.trim();
  if (normalized && !warnings.includes(normalized)) warnings.push(normalized);
}

function compactError(value: string): string {
  return value.replace(/\s+/g, " ").trim().slice(0, 120) || "网络错误";
}

function clamp01(value: number): number {
  return Math.max(0, Math.min(1, value));
}

import { describe, expect, it, vi } from "vitest";
import { enrichLiteratureDetectionOnline, prepareLiteratureRecognitionRetry } from "./literatureOnlineRecognition";
import type { LiteratureDetection } from "../types";
import { command } from "./backend";

vi.mock("./backend", () => ({ command: vi.fn(), inTauri: () => true }));

function field(value: string, confidence = 0.8, source = "本地版面") {
  return { value, confidence, source, warning: null };
}

function detection(overrides: Partial<LiteratureDetection> = {}): LiteratureDetection {
  return {
    sourcePath: "C:/papers/sample.pdf",
    fileName: "sample.pdf",
    pageCount: 8,
    scanLikely: false,
    overallConfidence: 0.75,
    title: field("Local article title", 0.7),
    authors: { value: ["Alice Smith", "Bob Lee"], confidence: 0.75, source: "本地版面", warning: null },
    authorDetails: { value: [], confidence: 0.75, source: "本地版面", warning: null },
    year: { value: 2024, confidence: 0.75, source: "本地版面", warning: null },
    journal: field("Journal of Tests", 0.75),
    doi: field("", 0, "未识别"),
    abstractText: field("", 0, "未识别"),
    keywords: { value: [], confidence: 0, source: "未识别", warning: null },
    documentType: field("article", 0.66),
    warnings: [],
    toolStatus: {
      pdftotextAvailable: true,
      pdftoppmAvailable: true,
      tesseractAvailable: true,
      chineseOcrAvailable: true,
      ocrReady: true,
    },
    ...overrides,
  };
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  });
}

describe("literature online recognition", () => {
  it("completes a strong but partial local author list without penalizing extra canonical authors", async () => {
    const title = "A robust method for classification using deep neural networks";
    const local = detection({ title: field(title), authors: { ...detection().authors, value: ["Alice Smith"], confidence: 0.94 },
      journal: field("", 0), year: { ...detection().year, value: null, confidence: 0 } });
    const result = await enrichLiteratureDetectionOnline(local, async () => jsonResponse({ message: { items: [{
      DOI: "10.1234/complete", title: [title], author: [{ name: "Alice Smith" }, { name: "Bob Lee" }, { name: "Carol Jones" }],
    }] } }));
    expect(result.onlineVerification?.status).toBe("matched");
    expect(result.authors.value).toEqual(["Alice Smith", "Bob Lee", "Carol Jones"]);
  });

  it("routes desktop DOI lookups through the bounded native transport", async () => {
    const local = detection({ doi: field("10.1234/native") });
    vi.mocked(command).mockResolvedValueOnce({ status: 200, body: JSON.stringify({ message: {
      DOI: "10.1234/native", title: [local.title.value],
    } }) });
    const result = await enrichLiteratureDetectionOnline(local);
    expect(command).toHaveBeenCalledWith("literature_crossref_lookup", { input: { doi: "10.1234/native", query: null } });
    expect(result.onlineVerification?.status).toBe("matched");
  });

  it("uses edited identity for retries and preserves manually edited content", async () => {
    const local = detection();
    const title = "A robust method for classification using deep neural networks";
    const retry = prepareLiteratureRecognitionRetry(local, {
      title, authors: [], yearText: "", journal: "", doi: "10.1234/edited",
      abstractText: "My corrected abstract.", keywordsText: "关键词一，关键词二", documentType: "article",
    });
    let requested = "";
    const result = await enrichLiteratureDetectionOnline(retry, async (input) => {
      requested = String(input);
      return jsonResponse({ message: { DOI: "10.1234/edited", title: [title],
        abstract: "Provider abstract that should not replace the user's corrected content." } });
    });
    expect(requested).toContain("10.1234/edited");
    expect(result.title.value).toBe(title);
    expect(result.title.source).toBe("人工确认");
    expect(result.abstractText.value).toBe("My corrected abstract.");
    expect(result.keywords.value).toEqual(["关键词一", "关键词二"]);
    expect(local.title.value).toBe("Local article title");
  });

  it("clears old network warnings when a retry succeeds", async () => {
    const warning = "Crossref 在线校验暂不可用（Failed to fetch），已完整保留本地识别结果。";
    const local = detection({ doi: field("10.1234/retry"), warnings: [warning], onlineVerification: {
      provider: "crossref", mode: "doi", status: "unavailable", matchScore: 0, checkedAt: "before", canonicalDoi: "",
      canonicalTitle: "", notes: [warning],
    } });
    const result = await enrichLiteratureDetectionOnline(local, async () => jsonResponse({ message: {
      DOI: "10.1234/retry", title: [local.title.value],
    } }));
    expect(result.onlineVerification?.status).toBe("matched");
    expect(result.warnings).not.toContain(warning);
  });

  it("matches Chinese titles with a minor wording difference and corroborating metadata", async () => {
    const local = detection({
      title: field("基于深度学习的儿童足态检测与识别技术的研究", 0.9),
      authors: { ...detection().authors, value: ["张三"] },
      journal: field("测试期刊", 0.9),
    });
    const result = await enrichLiteratureDetectionOnline(local, async () => jsonResponse({ message: { items: [{
      DOI: "10.1234/chinese", title: ["基于深度学习的儿童足态检测与识别技术研究"],
      author: [{ name: "张三" }], "container-title": ["测试期刊"], issued: { "date-parts": [[2024]] },
    }] } }));
    expect(result.onlineVerification?.status).toBe("matched");
    expect(result.doi.value).toBe("10.1234/chinese");
  });

  it("can fill missing fields from a unique exact and specific title", async () => {
    const title = "A robust method for classification using deep neural networks";
    const local = detection({ title: field(title), authors: { ...detection().authors, value: [] },
      journal: field("", 0), year: { ...detection().year, value: null, confidence: 0 } });
    const result = await enrichLiteratureDetectionOnline(local, async () => jsonResponse({ message: { items: [{
      DOI: "10.1234/exact", title: [title], author: [{ name: "Alice Smith" }],
      "container-title": ["Journal of Tests"], issued: { "date-parts": [[2024]] },
    }] } }));
    expect(result.onlineVerification?.status).toBe("matched");
    expect(result.authors.value).toEqual(["Alice Smith"]);
    expect(result.year.value).toBe(2024);
  });

  it("falls back to bibliographic search after a missing DOI and replaces the disproved DOI", async () => {
    const title = "A robust method for classification using deep neural networks";
    const local = detection({ title: field(title), doi: field("10.1234/mistaken", 0.96) });
    const fakeFetch = vi.fn<typeof fetch>()
      .mockResolvedValueOnce(jsonResponse({}, 404))
      .mockResolvedValueOnce(jsonResponse({ message: { items: [{ DOI: "10.1234/correct", title: [title],
        author: [{ name: "Alice Smith" }, { name: "Bob Lee" }], issued: { "date-parts": [[2024]] },
        "container-title": ["Journal of Tests"],
      }] } }));
    const result = await enrichLiteratureDetectionOnline(local, fakeFetch);
    expect(fakeFetch).toHaveBeenCalledTimes(2);
    expect(String(fakeFetch.mock.calls[1][0])).toContain("query.bibliographic");
    expect(result.onlineVerification?.mode).toBe("bibliographic");
    expect(result.onlineVerification?.status).toBe("matched");
    expect(result.doi.value).toBe("10.1234/correct");
  });

  it("keeps the original DOI when fallback finds no match", async () => {
    const local = detection({ doi: field("10.1234/mistaken", 0.96) });
    const fakeFetch = vi.fn<typeof fetch>().mockResolvedValueOnce(jsonResponse({}, 404))
      .mockResolvedValueOnce(jsonResponse({ message: { items: [] } }));
    const result = await enrichLiteratureDetectionOnline(local, fakeFetch);
    expect(result.doi).toEqual(local.doi);
    expect(result.onlineVerification?.status).toBe("no-match");
    expect(result.warnings.some((warning) => warning.includes("未找到"))).toBe(true);
  });

  it("does not fan out on rate limiting or connection failure", async () => {
    const local = detection({ doi: field("10.1234/example") });
    for (const fakeFetch of [vi.fn<typeof fetch>().mockResolvedValue(jsonResponse({}, 429)),
      vi.fn<typeof fetch>().mockRejectedValue(new TypeError("Failed to fetch"))]) {
      const result = await enrichLiteratureDetectionOnline(local, fakeFetch);
      expect(fakeFetch).toHaveBeenCalledTimes(1);
      expect(result.onlineVerification?.status).toBe("unavailable");
      expect(result.title).toEqual(local.title);
    }
  });

  it("rejects a title-only match when multiple DOI records are indistinguishable", async () => {
    const title = "A robust method for classification using deep neural networks";
    const local = detection({ title: field(title), authors: { ...detection().authors, value: [] },
      journal: field("", 0), year: { ...detection().year, value: null, confidence: 0 } });
    const result = await enrichLiteratureDetectionOnline(local, async () => jsonResponse({ message: { items:
      ["10.1234/one", "10.1234/two"].map((DOI) => ({ DOI, title: [title] })),
    } }));
    expect(result.onlineVerification?.status).toBe("conflict");
    expect(result.doi.value).toBe("");
  });

  it("rejects an exact title with a conflicting known author list", async () => {
    const title = "A robust method for classification using deep neural networks";
    const local = detection({ title: field(title) });
    const result = await enrichLiteratureDetectionOnline(local, async () => jsonResponse({ message: { items: [{
      DOI: "10.1234/unrelated", title: [title], author: [{ name: "Carol Jones" }],
    }] } }));
    expect(result.onlineVerification?.status).toBe("no-match");
    expect(result.doi.value).toBe("");
  });

  it("does not accept unrelated Chinese titles", async () => {
    const result = await enrichLiteratureDetectionOnline(detection({ title: field("基于深度学习的儿童足态检测与识别技术研究") }),
      async () => jsonResponse({ message: { items: [{ DOI: "10.1234/unrelated", title: ["基于深度学习的海洋生物识别方法研究"] }] } }));
    expect(result.onlineVerification?.status).toBe("no-match");
  });

  it("uses an exact DOI record to replace production metadata after local corroboration", async () => {
    const local = detection({
      title: field("scts-2023-0585 1..9", 0.22, "XMP"),
      doi: field("10.1007/s11431-023-2533-8", 0.96, "PDF 首页 DOI"),
      journal: field("SCIENCE CHINA Technological Sciences", 0.88),
      year: { value: 2024, confidence: 0.9, source: "本地版面", warning: null },
    });
    const fakeFetch = vi.fn(async () => jsonResponse({
      status: "ok",
      message: {
        DOI: "10.1007/s11431-023-2533-8",
        title: ["A multiple flame-retardant, early fire-warning, and highly sensitive thread-shaped all-fabric-based piezoresistive sensor"],
        author: [
          { given: "WeiBiao", family: "Li" },
          { given: "Shuai", family: "Zhang" },
        ],
        "container-title": ["SCIENCE CHINA Technological Sciences"],
        "published-print": { "date-parts": [[2024, 4]] },
        type: "journal-article",
      },
    })) as unknown as typeof fetch;

    const result = await enrichLiteratureDetectionOnline(local, fakeFetch);
    expect(result.onlineVerification?.status).toBe("matched");
    expect(result.title.value).toContain("A multiple flame-retardant");
    expect(result.doi.value).toBe("10.1007/s11431-023-2533-8");
    expect(result.journal.value).toBe("SCIENCE CHINA Technological Sciences");
    expect(result.title.source).toBe("Crossref 权威元数据");
  });

  it("uses the canonical DOI title when the local layout captured only a substantial suffix", async () => {
    const local = detection({
      title: field("amino-functionalized carbon nanotubes paper-based piezoresistive sensor", 0.94, "正文首页"),
      authors: {
        value: ["Shuai Zhang", "Hancheng Chai", "Xin Luo", "Yongjun Qi", "Jie Zhu", "Shuzheng Shi"],
        confidence: 0.94,
        source: "正文首页",
        warning: null,
      },
      year: { value: 2025, confidence: 0.98, source: "正文首页", warning: null },
      journal: field("Materials Letters", 0.99, "正文首页"),
      doi: field("10.1016/j.matlet.2024.137950", 0.96, "PDF 首页 DOI"),
    });
    const fakeFetch = vi.fn(async () => jsonResponse({
      status: "ok",
      message: {
        DOI: "10.1016/j.matlet.2024.137950",
        title: ["A highly flame retardant and early fire-warning aluminium silicate/amino-functionalized carbon nanotubes paper-based piezoresistive sensor"],
        author: [
          { given: "Shuai", family: "Zhang" },
          { given: "Hancheng", family: "Chai" },
          { given: "Xin", family: "Luo" },
          { given: "Yongjun", family: "Qi" },
          { given: "Jie", family: "Zhu" },
          { given: "Shuzheng", family: "Shi" },
        ],
        "container-title": ["Materials Letters"],
        "published-print": { "date-parts": [[2025]] },
        type: "journal-article",
      },
    })) as unknown as typeof fetch;

    const result = await enrichLiteratureDetectionOnline(local, fakeFetch);
    expect(result.onlineVerification?.status).toBe("matched");
    expect(result.title.value).toBe("A highly flame retardant and early fire-warning aluminium silicate/amino-functionalized carbon nanotubes paper-based piezoresistive sensor");
    expect(result.title.source).toBe("Crossref 权威元数据");
    expect(result.title.evidence).toContain("补全本地截断题目");
  });

  it("does not overwrite a strong local title when an exact DOI record conflicts badly", async () => {
    const local = detection({
      title: field("A completely different local article title about fire sensors", 0.94),
      doi: field("10.1234/example", 0.92),
    });
    const fakeFetch = vi.fn(async () => jsonResponse({
      status: "ok",
      message: {
        DOI: "10.1234/example",
        title: ["Unrelated paper about marine biology"],
        author: [{ given: "Carol", family: "Jones" }],
        "container-title": ["Ocean Science"],
        "published-print": { "date-parts": [[2018]] },
        type: "journal-article",
      },
    })) as unknown as typeof fetch;

    const result = await enrichLiteratureDetectionOnline(local, fakeFetch);
    expect(result.onlineVerification?.status).toBe("conflict");
    expect(result.title.value).toBe(local.title.value);
    expect(result.warnings.some((warning) => warning.includes("冲突过大"))).toBe(true);
  });

  it("replaces an IEEE placeholder journal and clears warnings after canonical matching", async () => {
    const title = "Deep-learning-assisted piezoresistive intelligent glove for pressure monitoring and object identification";
    const local = detection({
      title: field(title, 0.94, "正文首页"),
      authors: {
        value: ["Jie Zhu", "Shuai Zhang", "Shuqi Ma", "Jiacheng Wang", "Quanbo Yuan", "Xin Luo", "Hancheng Chai", "Jinchen Liu", "Zhenhua Jia"],
        confidence: 0.88,
        source: "正文首页",
        warning: null,
      },
      year: { value: null, confidence: 0, source: "未识别", warning: "未可靠识别出版年份；收稿日期、作者出生年份和参考文献年份已排除，请人工确认。" },
      journal: field("IEEE SENSORS JOURNAL, VOL. XX, NO. XX, MONTH X, XXXX", 0.88, "正文首页"),
      doi: field("", 0, "未识别"),
      documentType: { value: "article", confidence: 0.66, source: "正文首页", warning: "文献类型为规则推断，请人工确认。" },
      warnings: [
        "未可靠识别出版年份；收稿日期、作者出生年份和参考文献年份已排除，请人工确认。",
        "未识别 DOI；学位论文、部分会议论文或预印本可能没有 DOI。",
        "文献类型为规则推断，请人工确认。",
      ],
    });
    let requestedInput: RequestInfo | URL | undefined;
    const fakeFetch: typeof fetch = async (input) => {
      requestedInput = input;
      return jsonResponse({
        status: "ok",
        message: {
          items: [{
          DOI: "10.1002/admt.202400254",
          title: ["Deep-Learning-Assisted Piezoresistive Intelligent Glove for Pressure Monitoring and Object Identification"],
          author: [
            { given: "Jie", family: "Zhu" },
            { given: "Shuai", family: "Zhang" },
            { given: "Shuqi", family: "Ma" },
            { given: "Jiacheng", family: "Wang" },
            { given: "Quanbo", family: "Yuan" },
            { given: "Xin", family: "Luo" },
            { given: "Hancheng", family: "Chai" },
            { given: "Jinchen", family: "Liu" },
            { given: "Zhenhua", family: "Jia" },
          ],
          "container-title": ["Advanced Materials Technologies"],
          "published-online": { "date-parts": [[2024, 7, 2]] },
          type: "journal-article",
          score: 98,
          }],
        },
      });
    };

    const result = await enrichLiteratureDetectionOnline(local, fakeFetch);
    expect(result.onlineVerification?.status).toBe("matched");
    expect(decodeURIComponent(String(requestedInput))).not.toContain("IEEE SENSORS JOURNAL");
    expect(result.journal.value).toBe("Advanced Materials Technologies");
    expect(result.journal.source).toBe("Crossref 权威元数据");
    expect(result.doi.value).toBe("10.1002/admt.202400254");
    expect(result.year.value).toBe(2024);
    expect(result.warnings.some((warning) => warning.startsWith("未可靠识别出版年份"))).toBe(false);
    expect(result.warnings.some((warning) => warning.startsWith("未识别 DOI"))).toBe(false);
    expect(result.warnings.some((warning) => warning.startsWith("文献类型为规则推断"))).toBe(false);
  });

  it("accepts a strong title-based match when the PDF has no DOI", async () => {
    const title = "Deep-learning-assisted piezoresistive intelligent glove for pressure monitoring and object identification";
    const local = detection({
      title: field(title, 0.9),
      authors: { value: ["Jie Zhu", "Shuai Zhang", "Shuqi Ma"], confidence: 0.8, source: "本地版面", warning: null },
      year: { value: null, confidence: 0, source: "未识别", warning: null },
      journal: field("IEEE SENSORS JOURNAL", 0.5),
    });
    const fakeFetch = vi.fn(async () => jsonResponse({
      status: "ok",
      message: {
        items: [{
          DOI: "10.1002/admt.202400254",
          title: ["Deep-Learning-Assisted Piezoresistive Intelligent Glove for Pressure Monitoring and Object Identification"],
          author: [
            { given: "Jie", family: "Zhu" },
            { given: "Shuai", family: "Zhang" },
            { given: "Shuqi", family: "Ma" },
          ],
          "container-title": ["Advanced Materials Technologies"],
          "published-online": { "date-parts": [[2024]] },
          type: "journal-article",
          score: 98,
        }],
      },
    })) as unknown as typeof fetch;

    const result = await enrichLiteratureDetectionOnline(local, fakeFetch);
    expect(result.onlineVerification?.status).toBe("matched");
    expect(result.doi.value).toBe("10.1002/admt.202400254");
    expect(result.journal.value).toBe("Advanced Materials Technologies");
    expect(result.year.value).toBe(2024);
  });
});

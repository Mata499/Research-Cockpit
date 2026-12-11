import { describe, expect, it } from "vitest";
import { formatZoteroCitation, type CitationMetadata } from "./citation";

const sample: CitationMetadata = {
  key: "AB12CD34",
  itemType: "journalArticle",
  title: "Flame-Retardant Sensors for Early Warning",
  authors: ["Zhang Wei", "Li Hua", "Wang Min", "Chen Lei"],
  date: "2026-05-12",
  publication: "Advanced Materials",
  doi: "10.1000/am.2026.001",
};

describe("Zotero citation formatter", () => {
  it("formats GB/T 7714 with et al for more than three authors", () => {
    const text = formatZoteroCitation(sample, "gbt7714");
    expect(text).toBe(
      "Zhang Wei, Li Hua, Wang Min, et al. Flame-Retardant Sensors for Early Warning[J]. Advanced Materials, 2026. DOI:10.1000/am.2026.001.",
    );
  });

  it("formats BibTeX with normalized entry type and cite key", () => {
    const text = formatZoteroCitation(sample, "bibtex");
    expect(text).toContain("@article{zhang2026_ab12,");
    expect(text).toContain("author = {Zhang Wei and Li Hua and Wang Min and Chen Lei}");
    expect(text).toContain("journal = {Advanced Materials}");
    expect(text).toContain("doi = {10.1000/am.2026.001}");
  });

  it("formats APA with ampersand and DOI URL", () => {
    const text = formatZoteroCitation(sample, "apa");
    expect(text).toBe(
      "Zhang Wei, Li Hua, Wang Min, & Chen Lei. (2026). Flame-Retardant Sensors for Early Warning. Advanced Materials. https://doi.org/10.1000/am.2026.001",
    );
  });
});

export interface CitationMetadata {
  key: string;
  itemType: string;
  title: string;
  authors: string[];
  date: string;
  publication: string;
  doi: string;
  url?: string;
}

export type CitationFormat = "gbt7714" | "bibtex" | "apa";

export function extractCitationYear(date: string): string {
  const match = date.match(/\b(1[5-9]\d{2}|20\d{2}|2100)\b/);
  return match ? match[1] : "";
}

function gbtTypeCode(itemType: string): string {
  if (itemType === "conferencePaper") return "C";
  if (itemType === "thesis") return "D";
  if (itemType === "book" || itemType === "bookSection") return "M";
  if (itemType === "preprint") return "EB/OL";
  return "J";
}

function bibtexEntryType(itemType: string): string {
  if (itemType === "conferencePaper") return "inproceedings";
  if (itemType === "thesis") return "phdthesis";
  if (itemType === "book") return "book";
  if (itemType === "bookSection") return "incollection";
  if (itemType === "preprint") return "misc";
  return "article";
}

function makeBibtexKey(item: CitationMetadata, year: string): string {
  const firstAuthor = (item.authors[0] ?? "ref")
    .split(/[,\s]+/)
    .find((part) => /[A-Za-z0-9]/.test(part))
    ?.replace(/[^A-Za-z0-9]/g, "")
    .toLowerCase();
  const prefix = firstAuthor || "ref";
  const suffix = year || item.key.toLowerCase();
  return `${prefix}${suffix}_${item.key.toLowerCase().slice(0, 4)}`;
}

function escapeBibtex(value: string): string {
  return value.replaceAll("\\", "\\\\").replaceAll("{", "\\{").replaceAll("}", "\\}");
}

export function formatZoteroCitation(item: CitationMetadata, format: CitationFormat): string {
  const title = item.title.trim() || "Untitled";
  const authors = item.authors.map((a) => a.trim()).filter(Boolean);
  const year = extractCitationYear(item.date);
  const publication = item.publication.trim();
  const doi = item.doi.trim().replace(/^https?:\/\/doi\.org\//i, "");

  if (format === "gbt7714") {
    const authorText = authors.length > 3
      ? `${authors.slice(0, 3).join(", ")}, et al`
      : authors.join(", ");
    const code = gbtTypeCode(item.itemType);
    const parts = [
      authorText ? `${authorText}.` : "",
      `${title}[${code}].`,
      publication ? `${publication}${year ? `, ${year}` : ""}.` : (year ? `${year}.` : ""),
      doi ? `DOI:${doi}.` : "",
    ].filter(Boolean);
    return parts.join(" ");
  }

  if (format === "apa") {
    const authorText = authors.length === 0
      ? ""
      : authors.length === 1
        ? authors[0]
        : authors.length <= 20
          ? `${authors.slice(0, -1).join(", ")}, & ${authors[authors.length - 1]}`
          : `${authors.slice(0, 19).join(", ")}, ... ${authors[authors.length - 1]}`;
    const parts = [
      authorText ? `${authorText}.` : "",
      year ? `(${year}).` : "(n.d.).",
      `${title}.`,
      publication ? `${publication}.` : "",
      doi ? `https://doi.org/${doi}` : (item.url?.trim() || ""),
    ].filter(Boolean);
    return parts.join(" ");
  }

  const entryType = bibtexEntryType(item.itemType);
  const citeKey = makeBibtexKey(item, year);
  const fields: string[] = [
    `  title = {${escapeBibtex(title)}}`,
  ];
  if (authors.length) fields.push(`  author = {${escapeBibtex(authors.join(" and "))}}`);
  if (year) fields.push(`  year = {${year}}`);
  if (publication) {
    const fieldName = entryType === "inproceedings" ? "booktitle" : "journal";
    fields.push(`  ${fieldName} = {${escapeBibtex(publication)}}`);
  }
  if (doi) fields.push(`  doi = {${escapeBibtex(doi)}}`);
  else if (item.url?.trim()) fields.push(`  url = {${escapeBibtex(item.url.trim())}}`);
  return `@${entryType}{${citeKey},\n${fields.join(",\n")}\n}`;
}

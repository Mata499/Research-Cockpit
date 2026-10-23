export type NewFileKind = "markdown" | "text" | "docx" | "xlsx" | "pptx" | "csv" | "readme";

export const NEW_FILE_TEMPLATES: ReadonlyArray<{ kind: NewFileKind; label: string }> = [
  { kind: "markdown", label: "新建 Markdown 文档" },
  { kind: "text", label: "新建文本文档" },
  { kind: "docx", label: "新建 Word 文档" },
  { kind: "xlsx", label: "新建 Excel 工作簿" },
  { kind: "pptx", label: "新建 PowerPoint 演示文稿" },
  { kind: "csv", label: "新建 CSV 数据" },
  { kind: "readme", label: "新建 README" },
];

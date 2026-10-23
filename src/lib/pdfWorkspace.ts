import { tauriCommandAdapter, type CommandAdapter } from "./backend";
import type {
  PdfAnnotation,
  PdfAutoOcrSummary,
  PdfBookmark,
  PdfOcrPageLayer,
  PdfReaderDocument,
  PdfReadingState,
  PdfSearchHit,
} from "../types";

export type PdfAnnotationInput = {
  id: string | null;
  literatureId: string;
  pageNumber: number;
  annotationType: PdfAnnotation["annotationType"];
  selectedText: string;
  content: string;
  color: string;
  positionJson: string;
  bookmarkState?: boolean;
  bookmarkId?: string | null;
};

export type KnowledgeCardInput = {
  title: string;
  summary: string;
  content: string;
  sourceLiteratureId: string;
  tags: string[];
  projectIds: string[];
};

export type PdfWorkspaceSnapshot = {
  document: PdfReaderDocument;
  readingState: PdfReadingState | null;
  bookmarks: PdfBookmark[];
  annotations: PdfAnnotation[];
};

export interface PdfWorkspace {
  open(literatureId: string): Promise<PdfWorkspaceSnapshot>;
  refresh(literatureId: string): Promise<PdfReaderDocument>;
  close(literatureId: string): Promise<void>;
  loadMarks(literatureId: string): Promise<{ bookmarks: PdfBookmark[]; annotations: PdfAnnotation[] }>;
  loadOcrPage(literatureId: string, pageNumber: number): Promise<PdfOcrPageLayer | null>;
  saveReadingState(state: PdfReadingState): Promise<void>;
  saveAnnotation(input: PdfAnnotationInput): Promise<string>;
  deleteAnnotation(id: string, bookmarkId?: string | null): Promise<void>;
  deleteAnnotations(literatureId: string, annotationIds: string[], bookmarkIds: string[]): Promise<number>;
  setBookmark(literatureId: string, pageNumber: number, label: string): Promise<string>;
  deleteBookmark(id: string): Promise<void>;
  search(literatureId: string, query: string, limit: number, taskId: string): Promise<PdfSearchHit[]>;
  indexOcr(literatureId: string, taskId: string): Promise<number>;
  autoIndexOcr(literatureId: string, taskId: string, priorityPage: number): Promise<PdfAutoOcrSummary>;
  cancelTask(taskId: string): Promise<void>;
  appendAnnotations(literatureId: string, annotationIds: string[]): Promise<number>;
  exportAnnotations(literatureId: string, annotationIds: string[]): Promise<string>;
  exportAnnotatedPdf(literatureId: string, annotationIds: string[]): Promise<string>;
  syncHighlightsToSource(literatureId: string): Promise<number>;
  deleteExternalHighlight(literatureId: string, pageNumber: number, annotationId: string): Promise<void>;
  createKnowledgeCard(input: KnowledgeCardInput): Promise<string>;
  openPath(path: string): Promise<void>;
  revealPath(path: string): Promise<void>;
}

export function createPdfWorkspace(commands: CommandAdapter): PdfWorkspace {
  const loadMarks: PdfWorkspace["loadMarks"] = async (literatureId) => {
    const [bookmarks, annotations] = await Promise.all([
      commands.invoke<PdfBookmark[]>("pdf_bookmarks_list", { literatureId }),
      commands.invoke<PdfAnnotation[]>("pdf_annotations_list", { literatureId }),
    ]);
    return { bookmarks, annotations };
  };

  const refresh = (literatureId: string) => commands.invoke<PdfReaderDocument>(
    "pdf_reader_prepare",
    { literatureId },
  );

  return {
    open: async (literatureId) => {
      const document = await refresh(literatureId);
      const [readingState, marks] = await Promise.all([
        commands.invoke<PdfReadingState>("pdf_reading_state_get", { literatureId })
          .catch(() => null),
        loadMarks(literatureId),
      ]);
      return { document, readingState, ...marks };
    },
    refresh,
    close: (literatureId) => commands.invoke<void>("pdf_reader_release", { literatureId }),
    loadMarks,
    loadOcrPage: (literatureId, pageNumber) => commands.invoke<PdfOcrPageLayer | null>(
      "pdf_ocr_page_layer_get",
      { input: { literatureId, pageNumber } },
    ),
    saveReadingState: (state) => commands.invoke<void>("pdf_reading_state_save", {
      input: {
        literatureId: state.literatureId,
        currentPage: state.currentPage,
        totalPages: state.totalPages,
        zoom: state.zoom,
        viewMode: state.viewMode,
        fitMode: state.fitMode,
        rotation: state.rotation,
        scrollOffset: state.scrollOffset,
      },
    }),
    saveAnnotation: (input) => commands.invoke<string>("pdf_annotation_save", { input }),
    deleteAnnotation: (id, bookmarkId = null) => commands.invoke<void>(
      "pdf_annotation_delete",
      { id, bookmarkId },
    ),
    deleteAnnotations: (literatureId, annotationIds, bookmarkIds) => commands.invoke<number>(
      "pdf_annotations_delete_batch",
      { input: { literatureId, annotationIds, bookmarkIds } },
    ),
    setBookmark: (literatureId, pageNumber, label) => commands.invoke<string>("pdf_bookmark_set", {
      input: { literatureId, pageNumber, label },
    }),
    deleteBookmark: (id) => commands.invoke<void>("pdf_bookmark_delete", { id }),
    search: (literatureId, query, limit, taskId) => commands.invoke<PdfSearchHit[]>(
      "pdf_text_search",
      { input: { literatureId, query: query.trim(), limit, taskId } },
    ),
    indexOcr: (literatureId, taskId) => commands.invoke<number>("pdf_ocr_index", {
      input: { literatureId, taskId },
    }),
    autoIndexOcr: (literatureId, taskId, priorityPage) => commands.invoke<PdfAutoOcrSummary>(
      "pdf_auto_ocr_index",
      { input: { literatureId, taskId, priorityPage } },
    ),
    cancelTask: async (taskId) => {
      await commands.invoke("long_task_cancel", { taskId });
    },
    appendAnnotations: (literatureId, annotationIds) => commands.invoke<number>(
      "pdf_annotations_append_to_literature_note",
      { input: { literatureId, annotationIds } },
    ),
    exportAnnotations: (literatureId, annotationIds) => commands.invoke<string>(
      "pdf_annotations_export_markdown",
      { input: { literatureId, annotationIds } },
    ),
    exportAnnotatedPdf: (literatureId, annotationIds) => commands.invoke<string>(
      "pdf_annotations_export_pdf",
      { input: { literatureId, annotationIds } },
    ),
    syncHighlightsToSource: (literatureId) => commands.invoke<number>(
      "pdf_annotations_sync_to_source",
      { literatureId },
    ),
    deleteExternalHighlight: (literatureId, pageNumber, annotationId) => commands.invoke<void>(
      "pdf_external_highlight_delete",
      { literatureId, pageNumber, annotationId },
    ),
    createKnowledgeCard: (input) => commands.invoke<string>("knowledge_card_create", { input }),
    openPath: (path) => commands.invoke<void>("open_external_path", { path }),
    revealPath: (path) => commands.invoke<void>("reveal_external_path", { path }),
  };
}

export const pdfWorkspace = createPdfWorkspace(tauriCommandAdapter);

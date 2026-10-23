use crate::{
    models::{
        DetectedAuthorField, DetectedListField, DetectedTextField, DetectedYearField,
        LiteratureAuthor, LiteratureDetection, PdfOcrWord, PdfToolStatus,
    },
    services::external_process,
};
use chrono::Datelike;
use encoding_rs::WINDOWS_1252;
use lopdf::{Dictionary, Document, Object};
use regex::Regex;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use uuid::Uuid;

const SOURCE_NONE: &str = "未识别";
const SOURCE_PDF_INFO: &str = "PDF 内置元数据";
const SOURCE_XMP: &str = "XMP 元数据";
const SOURCE_LAYOUT: &str = "正文首页版面";
const SOURCE_TEXT: &str = "PDF 前五页文字";
const SOURCE_POPPLER_TEXT: &str = "Poppler 兼容文字层";
const SOURCE_POPPLER_METADATA: &str = "Poppler PDF 元数据";
const SOURCE_OCR: &str = "PDF 前三页 OCR";
const SOURCE_OCR_LAYOUT: &str = "OCR 首页版面";
const SOURCE_FILENAME: &str = "文件名兜底";
const MAX_PDF_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ANALYSIS_PAGES: usize = 5;
const MAX_OCR_PAGES: usize = 3;
const MAX_OCR_PAGE_TEXT_CHARS: usize = 120_000;
const MAX_OCR_WORDS_PER_PAGE: usize = 5_000;
const MIN_OCR_WORD_CONFIDENCE: f64 = 15.0;
const MIN_PUBLICATION_YEAR: i64 = 1500;

#[derive(Default)]
struct EmbeddedMetadata {
    title: String,
    title_source: &'static str,
    authors: Vec<String>,
    authors_source: &'static str,
    year: Option<i64>,
    year_source: &'static str,
    year_confidence: f64,
    journal: String,
    journal_source: &'static str,
    doi: String,
    doi_source: &'static str,
    abstract_text: String,
    abstract_source: &'static str,
    keywords: Vec<String>,
    keywords_source: &'static str,
}

#[derive(Default)]
struct TextCandidates {
    title: String,
    authors: Vec<String>,
    year: Option<i64>,
    year_confidence: f64,
    year_context: String,
    journal: String,
    doi: String,
    doi_confidence: f64,
    doi_context: String,
    abstract_text: String,
    keywords: Vec<String>,
}

#[derive(Clone, Default)]
struct LayoutWord {
    text: String,
    x_min: f64,
    x_max: f64,
}

#[derive(Clone, Default)]
struct LayoutLine {
    text: String,
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,
    height: f64,
    words: Vec<LayoutWord>,
}

#[derive(Clone, Default)]
struct LayoutPage {
    page_number: usize,
    width: f64,
    height: f64,
    lines: Vec<LayoutLine>,
}

#[derive(Clone, Default)]
struct LayoutTitle {
    text: String,
    bottom_y: f64,
}

#[derive(Clone, Default)]
struct LayoutAbstract {
    text: String,
    page_number: usize,
    confidence: f64,
    warning: Option<String>,
}

#[derive(Clone, Debug)]
struct PublicationYearCandidate {
    year: i64,
    confidence: f64,
    source: String,
    context: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayoutPageRole {
    PublisherCover,
    ArticleFront,
    ThesisCover,
    Contents,
    References,
    Body,
}

pub fn analyze_pdf(source: &Path, cache_root: &Path) -> Result<LiteratureDetection, String> {
    validate_pdf_source(source)?;
    fs::create_dir_all(cache_root).map_err(|error| error.to_string())?;

    let tool_status = detect_tools();
    let mut warnings = Vec::new();
    let mut structural_error = None;
    let document = match Document::load(source) {
        Ok(document) => Some(document),
        Err(error) => {
            structural_error = Some(error.to_string());
            None
        }
    };

    let mut page_count = 0_i64;
    let mut embedded = EmbeddedMetadata::default();
    let mut poppler_metadata_ok = false;
    let mut page_texts = Vec::new();
    let mut native_text_error = None;
    let mut native_text_source = SOURCE_TEXT;

    if let Some(document) = document.as_ref() {
        page_count = document.get_pages().len() as i64;
        if document.is_encrypted() {
            warnings.push("PDF 已加密，部分元数据或正文可能无法读取。".to_string());
        }

        embedded = extract_embedded_metadata(document);
        let page_numbers: Vec<u32> = document
            .get_pages()
            .keys()
            .copied()
            .take(MAX_ANALYSIS_PAGES)
            .collect();
        for page_number in page_numbers {
            match document.extract_text(&[page_number]) {
                Ok(text) => page_texts.push(normalize_extracted_text(&text)),
                Err(error) => {
                    page_texts.push(String::new());
                    native_text_error = Some(error.to_string());
                }
            }
        }
    } else if let Some(pdfinfo) = find_command("pdfinfo") {
        match extract_poppler_metadata(&pdfinfo, source) {
            Ok((detected_page_count, detected_metadata)) => {
                page_count = detected_page_count;
                poppler_metadata_ok = detected_page_count > 0
                    || !detected_metadata.title.is_empty()
                    || !detected_metadata.doi.is_empty();
                embedded = detected_metadata;
            }
            Err(error) => warnings.push(format!("Poppler PDF 信息读取失败：{error}")),
        }
    }

    let temp_id = Uuid::new_v4().to_string();
    let layout_path = cache_root.join(format!("literature-layout-{temp_id}.html"));
    let text_path = cache_root.join(format!("literature-text-{temp_id}.txt"));
    let image_prefix = cache_root.join(format!("literature-ocr-{temp_id}"));

    let mut layout_pages = Vec::new();
    let mut poppler_text_ok = false;
    let mut poppler_layout_ok = false;
    if let Some(pdftotext) = find_command("pdftotext") {
        match run_pdftotext_layout(&pdftotext, source, &text_path, page_count) {
            Ok(()) => {
                if let Ok(text) = fs::read_to_string(&text_path) {
                    let normalized = normalize_extracted_text(&text);
                    if meaningful_char_count(&normalized) > 0 {
                        poppler_text_ok = true;
                        let poppler_pages = split_analysis_pages(&text, page_count);
                        page_texts.resize(poppler_pages.len(), String::new());
                        let mut used_poppler = false;
                        for (index, compatible_text) in poppler_pages.into_iter().enumerate() {
                            if prefer_extracted_text(&page_texts[index], &compatible_text) {
                                page_texts[index] = compatible_text;
                                used_poppler = true;
                            }
                        }
                        if used_poppler {
                            native_text_source = SOURCE_POPPLER_TEXT;
                        }
                    }
                }
            }
            Err(error) if structural_error.is_some() || native_text_error.is_some() => {
                warnings.push(format!("Poppler 兼容文本提取失败：{error}"));
            }
            Err(_) => {}
        }
        match run_pdftotext_bbox(&pdftotext, source, &layout_path, page_count) {
            Ok(()) => {
                if let Ok(html) = fs::read_to_string(&layout_path) {
                    layout_pages = parse_bbox_pages(&html);
                    poppler_layout_ok = !layout_pages.is_empty();
                }
            }
            Err(error) if structural_error.is_some() => {
                warnings.push(format!("Poppler 兼容版面解析失败：{error}"));
            }
            Err(_) => {}
        }
    }

    if page_count <= 0 && !layout_pages.is_empty() {
        page_count = layout_pages.len() as i64;
        warnings.push("未能读取 PDF 的完整页数，当前页数来自前几页兼容版面解析结果。".to_string());
    }

    if let Some(error) = native_text_error.as_ref() {
        if poppler_text_ok {
            warnings.push(format!(
                "PDF 原生文本解码失败（{error}），已自动切换到 Poppler 兼容文字层。"
            ));
        } else {
            warnings.push(format!(
                "PDF 原生文本解码失败，兼容文字层也未获得可用正文：{error}"
            ));
        }
    }

    if let Some(error) = structural_error.as_ref() {
        if poppler_text_ok || poppler_layout_ok || poppler_metadata_ok {
            warnings.push(format!(
                "PDF 结构包含当前原生解析器不兼容的索引/尾部信息（{error}），已使用 Poppler 兼容解析继续识别；原始 PDF 未被修改。"
            ));
        } else {
            let _ = fs::remove_file(&layout_path);
            let _ = fs::remove_file(&text_path);
            return Err(format!(
                "无法读取 PDF 结构：{error}；兼容解析器也未能提取可用页面或文字"
            ));
        }
    }

    page_count = page_count.max(1);
    let ocr_pages = recognition_ocr_pages(&page_texts, page_count);
    let scan_likely = !ocr_pages.is_empty();
    let mut text_source = native_text_source;
    let mut ocr_layout_pages = HashSet::new();
    if scan_likely && tool_status.ocr_ready {
        for page_number in ocr_pages {
            let index = page_number as usize - 1;
            page_texts.resize(page_texts.len().max(index + 1), String::new());
            match run_ocr(source, &image_prefix, page_number) {
                Ok((ocr_text, layout, used_chinese_model))
                    if meaningful_char_count(&ocr_text) >= 30 =>
                {
                    if prefer_extracted_text(&page_texts[index], &ocr_text) {
                        page_texts[index] = ocr_text;
                        text_source = SOURCE_OCR;
                        layout_pages.retain(|page| page.page_number != page_number as usize);
                        layout_pages.push(layout);
                        ocr_layout_pages.insert(page_number as usize);
                        warnings.push(format!(
                            "第 {page_number} 页已采用带坐标的 OCR，请核对题目、作者和数字。"
                        ));
                    }
                    if !used_chinese_model {
                        warnings.push(
                            "未检测到中文 OCR 语言模型；中文扫描页的识别准确率可能较低。"
                                .to_string(),
                        );
                    }
                }
                Ok(_) => warnings.push(format!("第 {page_number} 页 OCR 未获得足够可用文字。")),
                Err(error) => warnings.push(error),
            }
        }
    } else if scan_likely {
        warnings.push("PDF 文字层过少或质量较差，但当前 OCR 工具不可用。".to_string());
    }
    layout_pages.sort_by_key(|page| page.page_number);
    let analysis_text = page_texts.join("\n\x0C\n");

    if analysis_text.trim().is_empty() {
        warnings.push("未获得可分析的正文文字，将主要使用 PDF 元数据和文件名。".to_string());
    }

    let article_page = choose_article_page(&layout_pages, &embedded.title);
    if let Some(page) = article_page {
        if page.page_number > 1
            && layout_pages
                .first()
                .is_some_and(|first| publisher_cover_score(first) >= 2)
        {
            warnings.push(format!(
                "检测到第 1 页可能是出版商封面，已将第 {} 页作为论文正文首页。",
                page.page_number
            ));
        }
    }

    let article_page_number = article_page.map(|page| page.page_number);
    let layout_source =
        if article_page_number.is_some_and(|number| ocr_layout_pages.contains(&number)) {
            SOURCE_OCR_LAYOUT
        } else {
            SOURCE_LAYOUT
        };
    let layout_title = article_page.and_then(|page| choose_layout_title(&page.lines));
    let layout_journal = article_page
        .map(|page| extract_layout_journal(page, layout_title.as_ref()))
        .unwrap_or_default();
    let layout_authors = article_page
        .map(|page| extract_layout_authors(&page.lines, layout_title.as_ref()))
        .unwrap_or_default();
    let layout_abstract = extract_layout_abstract(&layout_pages, article_page_number)
        .or_else(|| extract_layout_unlabeled_abstract(&layout_pages, article_page_number));
    let layout_keywords = extract_layout_keywords(&layout_pages, article_page_number);
    let layout_year =
        extract_layout_publication_year(&layout_pages, article_page_number, &embedded.doi);

    let text_candidates = extract_text_candidates(
        &analysis_text,
        layout_title
            .as_ref()
            .map(|candidate| candidate.text.as_str()),
    );
    let filename_candidates = parse_filename_candidates(source);

    let title = choose_title_field(
        vec![
            candidate(
                &embedded.title,
                embedded_title_confidence(&embedded.title, embedded.title_source),
                embedded.title_source,
            ),
            candidate(
                layout_title
                    .as_ref()
                    .map(|candidate| candidate.text.as_str())
                    .unwrap_or(""),
                if layout_source == SOURCE_OCR_LAYOUT {
                    0.76
                } else {
                    0.90
                },
                layout_source,
            ),
            candidate(
                &text_candidates.title,
                text_confidence(text_source, 0.76),
                text_source,
            ),
            candidate(&filename_candidates.title, 0.34, SOURCE_FILENAME),
        ],
        "未可靠识别论文题目，请人工确认。",
    );

    let journal = choose_text_field(
        vec![
            candidate(
                &embedded.journal,
                embedded_journal_confidence(&embedded.journal, embedded.journal_source),
                embedded.journal_source,
            ),
            candidate(
                &layout_journal,
                if layout_source == SOURCE_OCR_LAYOUT {
                    0.74
                } else {
                    0.88
                },
                layout_source,
            ),
            candidate(
                &text_candidates.journal,
                text_confidence(text_source, 0.68),
                text_source,
            ),
        ],
        "未可靠识别期刊、会议或学位授予单位，可留空后人工补充。",
    );

    let authors = choose_author_field(
        vec![
            author_candidate(
                &layout_authors,
                text_confidence(
                    if layout_source == SOURCE_OCR_LAYOUT {
                        SOURCE_OCR
                    } else {
                        SOURCE_LAYOUT
                    },
                    0.92,
                ),
                layout_source,
                &title.value,
                &journal.value,
            ),
            author_candidate(
                &embedded.authors,
                embedded_confidence(embedded.authors_source, 0.92, 0.72),
                embedded.authors_source,
                &title.value,
                &journal.value,
            ),
            author_candidate(
                &text_candidates.authors,
                text_confidence(text_source, 0.70),
                text_source,
                &title.value,
                &journal.value,
            ),
            author_candidate(
                &filename_candidates.authors,
                0.28,
                SOURCE_FILENAME,
                &title.value,
                &journal.value,
            ),
        ],
        "未可靠识别完整作者列表，请人工确认作者姓名和顺序。",
    );
    let author_details = author_details_from_field(&authors);

    let mut year_candidates = Vec::new();
    if let Some(candidate) = layout_year.as_ref() {
        year_candidates.push(year_candidate(
            Some(candidate.year),
            candidate.confidence,
            &format!("{}；{}", candidate.source, candidate.context),
        ));
    }
    year_candidates.extend([
        year_candidate(
            embedded.year,
            embedded.year_confidence,
            embedded.year_source,
        ),
        year_candidate(
            text_candidates.year,
            text_confidence(text_source, text_candidates.year_confidence),
            if text_candidates.year_context.is_empty() {
                text_source
            } else {
                &text_candidates.year_context
            },
        ),
        year_candidate(filename_candidates.year, 0.30, SOURCE_FILENAME),
    ]);
    let year = choose_year_field(
        year_candidates,
        "未可靠识别出版年份；收稿日期、作者出生年份和参考文献年份已排除，请人工确认。",
    );

    let doi = choose_text_field(
        vec![
            candidate(
                &embedded.doi,
                embedded_confidence(embedded.doi_source, 0.96, 0.84),
                embedded.doi_source,
            ),
            candidate(
                &text_candidates.doi,
                text_confidence(text_source, text_candidates.doi_confidence),
                if text_candidates.doi_context.is_empty() {
                    text_source
                } else {
                    &text_candidates.doi_context
                },
            ),
        ],
        "未识别 DOI；学位论文、部分会议论文或预印本可能没有 DOI。",
    );

    let mut abstract_text = choose_abstract_field(
        layout_abstract.as_ref(),
        &text_candidates.abstract_text,
        text_source,
        &embedded.abstract_text,
        embedded.abstract_source,
    );
    if layout_abstract
        .as_ref()
        .is_some_and(|value| ocr_layout_pages.contains(&value.page_number))
    {
        abstract_text.source = SOURCE_OCR_LAYOUT.to_string();
        abstract_text.confidence = abstract_text.confidence.min(0.80);
    }

    let keywords = choose_list_field(
        vec![
            list_candidate(
                &layout_keywords,
                if !ocr_layout_pages.is_empty() {
                    0.76
                } else {
                    0.90
                },
                layout_source,
            ),
            list_candidate(
                &embedded.keywords,
                embedded_confidence(embedded.keywords_source, 0.90, 0.74),
                embedded.keywords_source,
            ),
            list_candidate(
                &text_candidates.keywords,
                text_confidence(text_source, 0.82),
                text_source,
            ),
        ],
        "未可靠识别关键词，可留空后人工补充。",
    );

    let document_type_value = detect_document_type(&analysis_text, &journal.value, source);
    let document_type_confidence = if document_type_value == "article" {
        0.66
    } else {
        0.84
    };
    let document_type = DetectedTextField {
        value: document_type_value,
        confidence: document_type_confidence,
        source: if analysis_text.trim().is_empty() {
            SOURCE_FILENAME.to_string()
        } else {
            text_source.to_string()
        },
        warning: if document_type_confidence < 0.70 {
            Some("文献类型为规则推断，请人工确认。".to_string())
        } else {
            None
        },
    };

    for field_warning in [
        title.warning.as_ref(),
        authors.warning.as_ref(),
        year.warning.as_ref(),
        journal.warning.as_ref(),
        doi.warning.as_ref(),
        abstract_text.warning.as_ref(),
        keywords.warning.as_ref(),
        document_type.warning.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if !warnings.contains(field_warning) {
            warnings.push(field_warning.clone());
        }
    }

    if scan_likely && !tool_status.ocr_ready {
        warnings.push(
            "扫描版识别需要 pdftoppm 与 Tesseract；当前环境未同时检测到这两个工具。".to_string(),
        );
    }

    let overall_confidence = overall_confidence(&[
        (title.confidence, 2.0),
        (authors.confidence, 1.4),
        (year.confidence, 0.8),
        (journal.confidence, 0.8),
        (doi.confidence, 0.7),
        (abstract_text.confidence, 1.3),
        (keywords.confidence, 0.5),
        (document_type.confidence, 0.4),
    ]);

    if overall_confidence < 0.60 {
        warnings.push("整体识别置信度较低，保存前请逐项核对。".to_string());
    }

    let _ = fs::remove_file(layout_path);
    let _ = fs::remove_file(text_path);
    cleanup_ocr_images(&image_prefix, page_count);

    Ok(LiteratureDetection {
        source_path: source.to_string_lossy().to_string(),
        file_name: source
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("document.pdf")
            .to_string(),
        page_count,
        scan_likely,
        overall_confidence,
        title,
        authors,
        author_details,
        year,
        journal,
        doi,
        abstract_text,
        keywords,
        document_type,
        warnings,
        tool_status,
    })
}

pub fn validate_pdf_source(source: &Path) -> Result<(), String> {
    if !source.is_file() {
        return Err(format!("PDF 文件不存在：{}", source.display()));
    }
    let is_pdf = source
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case("pdf"));
    if !is_pdf {
        return Err(format!("不是 PDF 文件：{}", source.display()));
    }
    let metadata = fs::metadata(source).map_err(|error| error.to_string())?;
    if metadata.len() == 0 {
        return Err("PDF 文件为空".to_string());
    }
    if metadata.len() > MAX_PDF_BYTES {
        return Err(format!(
            "PDF 文件超过 512 MB，为避免识别时占用过多内存，暂不处理：{}",
            source.display()
        ));
    }
    let mut file = File::open(source).map_err(|error| error.to_string())?;
    let mut header = [0_u8; 1024];
    let read = file.read(&mut header).map_err(|error| error.to_string())?;
    if !header[..read].windows(5).any(|window| window == b"%PDF-") {
        return Err("文件扩展名为 PDF，但未检测到有效的 PDF 文件头".to_string());
    }
    Ok(())
}

pub(crate) fn render_recognition_preview(
    source: &Path,
    cache: &Path,
    page: i64,
    id: &Uuid,
) -> Result<PathBuf, String> {
    validate_pdf_source(source)?;
    if !(1..=MAX_ANALYSIS_PAGES as i64).contains(&page) {
        return Err("识别预览只支持前五页".into());
    }
    let command = find_command("pdftoppm").ok_or_else(|| {
        "当前缺少 Poppler，无法生成页面预览；仍可填写并保存文献信息。".to_string()
    })?;
    fs::create_dir_all(cache).map_err(|error| error.to_string())?;
    let prefix = cache.join(format!("literature-preview-{id}"));
    let image = prefix.with_extension("png");
    let result = (|| {
        let child = external_process::hidden_command(&command)
            .args([
                "-f",
                &page.to_string(),
                "-l",
                &page.to_string(),
                "-singlefile",
                "-scale-to",
                "1600",
                "-png",
            ])
            .arg(source)
            .arg(&prefix)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|_| "无法启动 PDF 页面预览".to_string())?;
        let output = external_process::wait_for_output(
            child,
            std::time::Duration::from_secs(45),
            std::time::Duration::from_millis(50),
            || false,
        )
        .map_err(|_| "PDF 页面预览失败或超时".to_string())?;
        if !output.status.success() || !image.is_file() {
            return Err("无法生成该页预览，请确认 PDF 可读取且页码有效".into());
        }
        Ok(image.clone())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&image);
    }
    result
}

fn extract_embedded_metadata(document: &Document) -> EmbeddedMetadata {
    let mut metadata = EmbeddedMetadata::default();

    if let Ok(info_object) = document.trailer.get(b"Info") {
        if let Some(dictionary) = resolve_dictionary(document, info_object) {
            metadata.title = dictionary_text(dictionary, b"Title");
            if !metadata.title.trim().is_empty() {
                metadata.title_source = SOURCE_PDF_INFO;
            }
            metadata.authors = split_authors(&dictionary_text(dictionary, b"Author"));
            if !metadata.authors.is_empty() {
                metadata.authors_source = SOURCE_PDF_INFO;
            }

            let subject = dictionary_text(dictionary, b"Subject");
            let subject_doi = extract_doi(&subject);
            if let Some(value) = subject_doi.as_ref() {
                metadata.doi = value.clone();
                metadata.doi_source = SOURCE_PDF_INFO;
            }
            let keyword_text = dictionary_text(dictionary, b"Keywords");
            metadata.keywords = split_keywords(&keyword_text);
            if !metadata.keywords.is_empty() {
                metadata.keywords_source = SOURCE_PDF_INFO;
            }
            if metadata.doi.is_empty() {
                metadata.doi = [b"DOI".as_slice(), b"doi".as_slice()]
                    .into_iter()
                    .find_map(|key| extract_doi(&dictionary_text(dictionary, key)))
                    .or_else(|| extract_doi(&keyword_text))
                    .unwrap_or_default();
                if !metadata.doi.is_empty() {
                    metadata.doi_source = SOURCE_PDF_INFO;
                }
            }

            metadata.journal = [b"Journal".as_slice(), b"PublicationName".as_slice()]
                .into_iter()
                .map(|key| dictionary_text(dictionary, key))
                .find(|value| !value.trim().is_empty())
                .unwrap_or_default();
            if !metadata.journal.is_empty() {
                metadata.journal_source = SOURCE_PDF_INFO;
            }

            let publication_date = dictionary_text(dictionary, b"PublicationDate");
            if let Some(year) = extract_year(&publication_date) {
                metadata.year = Some(year);
                metadata.year_source = "PDF 出版日期元数据";
                metadata.year_confidence = 0.82;
            } else {
                let creation_date = dictionary_text(dictionary, b"CreationDate");
                let modification_date = dictionary_text(dictionary, b"ModDate");
                if let Some(year) =
                    extract_year(&creation_date).or_else(|| extract_year(&modification_date))
                {
                    metadata.year = Some(year);
                    metadata.year_source = "PDF 创建或修改日期（低可信）";
                    metadata.year_confidence = 0.28;
                }
            }
        }
    }

    let xmp = extract_xmp(document);
    if !xmp.is_empty() {
        apply_xmp_metadata(&mut metadata, &xmp);
    }

    metadata.title = clean_metadata_value(&metadata.title);
    metadata.authors = unique_nonempty(metadata.authors);
    metadata.journal = clean_metadata_value(&metadata.journal);
    metadata.doi = normalize_doi(&metadata.doi);
    metadata.abstract_text = clean_paragraph(&metadata.abstract_text);
    metadata.keywords = unique_nonempty(metadata.keywords);
    metadata
}

fn resolve_dictionary<'a>(document: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    match object {
        Object::Dictionary(dictionary) => Some(dictionary),
        Object::Reference(id) => document.get_object(*id).ok()?.as_dict().ok(),
        _ => None,
    }
}

fn dictionary_text(dictionary: &Dictionary, key: &[u8]) -> String {
    dictionary
        .get(key)
        .ok()
        .map(object_to_text)
        .unwrap_or_default()
}

fn object_to_text(object: &Object) -> String {
    match object {
        Object::String(bytes, _) => decode_pdf_bytes(bytes),
        Object::Name(bytes) => decode_pdf_bytes(bytes),
        Object::Integer(value) => value.to_string(),
        Object::Real(value) => value.to_string(),
        Object::Array(values) => values
            .iter()
            .map(object_to_text)
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join("; "),
        _ => String::new(),
    }
}

fn decode_pdf_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_be_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        return String::from_utf16_lossy(&units);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
            .collect::<Vec<_>>();
        return String::from_utf16_lossy(&units);
    }
    if let Ok(value) = std::str::from_utf8(bytes) {
        return value.to_string();
    }
    let (value, _, _) = WINDOWS_1252.decode(bytes);
    value.to_string()
}

fn apply_xmp_metadata(metadata: &mut EmbeddedMetadata, xmp: &str) {
    if let Some(value) = xml_first(xmp, &["dc:title", "pdf:title"]) {
        metadata.title = value;
        metadata.title_source = SOURCE_XMP;
    }
    let creators = xml_list(xmp, "dc:creator");
    if !creators.is_empty() {
        metadata.authors = creators;
        metadata.authors_source = SOURCE_XMP;
    }
    if let Some(value) = xml_first(
        xmp,
        &[
            "prism:publicationName",
            "journal-title",
            "citation_journal_title",
        ],
    ) {
        metadata.journal = value;
        metadata.journal_source = SOURCE_XMP;
    }
    if let Some(value) = xml_first(xmp, &["prism:doi"])
        .and_then(|value| extract_doi(&value).or_else(|| extract_doi(&format!("doi:{value}"))))
        .or_else(|| xml_first(xmp, &["dc:identifier"]).and_then(|value| extract_doi(&value)))
    {
        metadata.doi = value;
        metadata.doi_source = SOURCE_XMP;
    }
    if let Some(value) = xml_first(xmp, &["prism:abstract"])
        .or_else(|| xml_first(xmp, &["dc:description"]).filter(|value| plausible_abstract(value)))
    {
        metadata.abstract_text = value;
        metadata.abstract_source = SOURCE_XMP;
    }
    let subjects = xml_list(xmp, "dc:subject");
    if !subjects.is_empty() {
        metadata.keywords = subjects;
        metadata.keywords_source = SOURCE_XMP;
    } else if let Some(value) = xml_first(xmp, &["pdf:Keywords", "prism:keyword"]) {
        metadata.keywords = split_keywords(&value);
        if !metadata.keywords.is_empty() {
            metadata.keywords_source = SOURCE_XMP;
        }
    }
    if let Some(value) = xml_first(xmp, &["prism:publicationDate", "dc:date"]) {
        if let Some(year) = extract_year(&value) {
            metadata.year = Some(year);
            metadata.year_source = "XMP 出版日期";
            metadata.year_confidence = 0.90;
        }
    } else if metadata.year_confidence < 0.30 {
        if let Some(value) = xml_first(xmp, &["xmp:CreateDate", "xmp:ModifyDate"]) {
            if let Some(year) = extract_year(&value) {
                metadata.year = Some(year);
                metadata.year_source = "XMP 创建或修改日期（低可信）";
                metadata.year_confidence = 0.30;
            }
        }
    }
}

fn metadata_object_text(document: &Document, object: &Object) -> Option<String> {
    let resolved = match object {
        Object::Reference(id) => document.get_object(*id).ok()?,
        other => other,
    };
    let Object::Stream(stream) = resolved else {
        return None;
    };
    let bytes = stream
        .decompressed_content()
        .unwrap_or_else(|_| stream.content.clone());
    let text = decode_pdf_bytes(&bytes);
    (text.contains("xmpmeta") || text.contains("rdf:RDF")).then_some(text)
}

fn xmp_document_score(text: &str) -> f64 {
    let lower = text.to_lowercase();
    let mut score = 0.0_f64;
    for (marker, weight) in [
        ("prism:doi", 3.0),
        ("prism:publicationname", 2.5),
        ("citation_journal_title", 2.0),
        ("dc:title", 1.8),
        ("dc:creator", 1.6),
        ("dc:identifier", 1.2),
        ("pdf:keywords", 0.8),
    ] {
        if lower.contains(marker) {
            score += weight;
        }
    }
    if let Some(title) = xml_first(text, &["dc:title", "pdf:title"]) {
        if looks_like_production_metadata_title(&title) {
            score -= 4.0;
        }
    }
    if lower.contains("photoshop")
        || lower.contains("illustrator")
        || lower.contains("crossmark_color")
        || lower.contains("adobe:ns:meta")
            && !lower.contains("prism:doi")
            && !lower.contains("prism:publicationname")
    {
        score -= 1.5;
    }
    score
}

fn extract_xmp(document: &Document) -> String {
    // The document catalog's /Metadata entry is the authoritative XMP packet.
    // Resource/image XMP streams may contain titles such as EPS/figure filenames and
    // must not be mistaken for article-level bibliographic metadata.
    if let Ok(root_object) = document.trailer.get(b"Root") {
        if let Some(root) = resolve_dictionary(document, root_object) {
            if let Ok(metadata_object) = root.get(b"Metadata") {
                if let Some(text) = metadata_object_text(document, metadata_object) {
                    return text;
                }
            }
        }
    }

    // Some producer PDFs omit Catalog/Metadata. Fall back conservatively to the
    // most document-like XMP packet instead of returning the first XML stream.
    document
        .objects
        .values()
        .filter_map(|object| metadata_object_text(document, object))
        .map(|text| {
            let score = xmp_document_score(&text);
            (text, score)
        })
        .filter(|(_, score)| *score >= 5.0)
        .max_by(|left, right| left.1.total_cmp(&right.1))
        .map(|candidate| candidate.0)
        .unwrap_or_default()
}

fn extract_poppler_metadata(
    command: &Path,
    source: &Path,
) -> Result<(i64, EmbeddedMetadata), String> {
    let output = external_process::hidden_command(command)
        .arg(source)
        .output()
        .map_err(|error| format!("调用 pdfinfo 失败：{error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let info = String::from_utf8_lossy(&output.stdout);
    let mut page_count = 0_i64;
    let mut metadata = EmbeddedMetadata::default();
    let mut subject = String::new();
    let mut creation_date = String::new();
    let mut modification_date = String::new();

    for line in info.lines() {
        let Some((key, raw_value)) = line.split_once(':') else {
            continue;
        };
        let value = clean_metadata_value(raw_value.trim());
        match key.trim().to_ascii_lowercase().as_str() {
            "pages" => {
                page_count = value.parse::<i64>().unwrap_or(0);
            }
            "title" if !value.is_empty() => {
                metadata.title = value;
                metadata.title_source = SOURCE_POPPLER_METADATA;
            }
            "author" if !value.is_empty() => {
                metadata.authors = split_authors(&value);
                if !metadata.authors.is_empty() {
                    metadata.authors_source = SOURCE_POPPLER_METADATA;
                }
            }
            "subject" if !value.is_empty() => subject = value,
            "keywords" if !value.is_empty() => {
                metadata.keywords = split_keywords(&value);
                if !metadata.keywords.is_empty() {
                    metadata.keywords_source = SOURCE_POPPLER_METADATA;
                }
            }
            "creationdate" => creation_date = value,
            "moddate" => modification_date = value,
            _ => {}
        }
    }

    if let Some(doi) = extract_doi(&subject) {
        metadata.doi = doi;
        metadata.doi_source = SOURCE_POPPLER_METADATA;
    }
    if let Some(journal) = journal_from_pdf_subject(&subject) {
        metadata.journal = journal;
        metadata.journal_source = SOURCE_POPPLER_METADATA;
    }
    if let Some(year) = extract_year(&subject) {
        metadata.year = Some(year);
        metadata.year_source = "Poppler PDF Subject 出版信息";
        metadata.year_confidence = 0.74;
    } else if let Some(year) =
        extract_year(&creation_date).or_else(|| extract_year(&modification_date))
    {
        metadata.year = Some(year);
        metadata.year_source = "Poppler PDF 创建或修改日期（低可信）";
        metadata.year_confidence = 0.28;
    }

    // pdfinfo -meta returns the document-level XMP packet when Poppler can
    // recover it, including for PDFs that lopdf rejects because of xref/trailer issues.
    if let Ok(meta_output) = external_process::hidden_command(command)
        .arg("-meta")
        .arg(source)
        .output()
    {
        if meta_output.status.success() {
            let xmp = String::from_utf8_lossy(&meta_output.stdout);
            if xmp.contains("xmpmeta") || xmp.contains("rdf:RDF") {
                apply_xmp_metadata(&mut metadata, &xmp);
            }
        }
    }

    metadata.title = clean_metadata_value(&metadata.title);
    metadata.authors = unique_nonempty(metadata.authors);
    metadata.journal = clean_metadata_value(&metadata.journal);
    metadata.doi = normalize_doi(&metadata.doi);
    metadata.abstract_text = clean_paragraph(&metadata.abstract_text);
    metadata.keywords = unique_nonempty(metadata.keywords);
    Ok((page_count, metadata))
}

fn journal_from_pdf_subject(subject: &str) -> Option<String> {
    let value = clean_paragraph(subject);
    if value.is_empty() || !value.contains(',') {
        return None;
    }
    let first = clean_journal_candidate(value.split(',').next().unwrap_or_default());
    (!first.is_empty()
        && !looks_like_web_address(&first)
        && first.chars().count() >= 3
        && first.chars().count() <= 140)
        .then_some(first)
}

fn xml_first(xml: &str, tags: &[&str]) -> Option<String> {
    let list_item_regex = Regex::new(r"(?is)<rdf:li\b[^>]*>(.*?)</rdf:li>").expect("valid regex");

    for tag in tags {
        let escaped = regex::escape(tag);
        let patterns = [
            format!(r"(?is)<{escaped}\b[^>]*>(.*?)</{escaped}>"),
            format!(r#"(?is)\b{escaped}\s*=\s*[\"']([^\"']+)[\"']"#),
        ];
        for pattern in patterns {
            let regex = Regex::new(&pattern).ok()?;
            if let Some(capture) = regex.captures(xml) {
                let raw = capture.get(1)?.as_str();
                let list_item = list_item_regex
                    .captures(raw)
                    .and_then(|item_capture| item_capture.get(1))
                    .map(|item| item.as_str())
                    .unwrap_or(raw);
                let value = strip_xml(list_item);
                if !value.is_empty() {
                    return Some(value);
                }
            }
        }
    }
    None
}

fn xml_list(xml: &str, container_tag: &str) -> Vec<String> {
    let escaped = regex::escape(container_tag);
    let container = Regex::new(&format!(r"(?is)<{escaped}\b[^>]*>(.*?)</{escaped}>"))
        .ok()
        .and_then(|regex| regex.captures(xml))
        .and_then(|capture| capture.get(1).map(|value| value.as_str().to_string()))
        .unwrap_or_default();
    if container.is_empty() {
        return Vec::new();
    }
    let item_regex = Regex::new(r"(?is)<rdf:li\b[^>]*>(.*?)</rdf:li>").expect("valid regex");
    unique_nonempty(
        item_regex
            .captures_iter(&container)
            .filter_map(|capture| capture.get(1))
            .map(|value| strip_xml(value.as_str()))
            .collect(),
    )
}

fn strip_xml(value: &str) -> String {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    let tag_re = TAG_RE.get_or_init(|| Regex::new(r"(?is)<[^>]+>").expect("valid regex"));
    let stripped = tag_re.replace_all(value, " ");
    clean_paragraph(&decode_xml_entities(&stripped))
}

fn decode_xml_entities(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
}

fn analysis_last_page(page_count: i64) -> i64 {
    if page_count > 0 {
        page_count.min(MAX_ANALYSIS_PAGES as i64)
    } else {
        MAX_ANALYSIS_PAGES as i64
    }
}

pub(crate) fn inspect_pdf_with_poppler(source: &Path) -> Result<(i64, bool), String> {
    let pdfinfo = find_command("pdfinfo").ok_or_else(|| {
        "未检测到 pdfinfo，无法为原生解析失败的 PDF 建立阅读器页数信息".to_string()
    })?;
    let (page_count, _) = extract_poppler_metadata(&pdfinfo, source)?;
    if page_count <= 0 {
        return Err("pdfinfo 未返回有效页数".into());
    }

    let sample_end = page_count.min(3);
    let pages = extract_pdf_page_texts_with_poppler(source, 1, sample_end)?;
    let has_text_layer = pages
        .iter()
        .any(|(_, text)| meaningful_char_count(text) >= 12);
    Ok((page_count, has_text_layer))
}

pub(crate) fn extract_pdf_page_texts_with_poppler(
    source: &Path,
    start_page: i64,
    end_page: i64,
) -> Result<Vec<(i64, String)>, String> {
    if start_page < 1 || end_page < start_page {
        return Err("PDF 兼容文字层页码范围无效".into());
    }
    let command = find_command("pdftotext")
        .ok_or_else(|| "未检测到 pdftotext，无法读取 PDF 兼容文字层".to_string())?;
    extract_pdf_page_texts_with_poppler_command(&command, source, start_page, end_page)
}

fn extract_pdf_page_texts_with_poppler_command(
    command: &Path,
    source: &Path,
    start_page: i64,
    end_page: i64,
) -> Result<Vec<(i64, String)>, String> {
    let start_arg = start_page.to_string();
    let end_arg = end_page.to_string();
    let output = external_process::hidden_command(command)
        .args(["-f", &start_arg, "-l", &end_arg, "-layout", "-enc", "UTF-8"])
        .arg(source)
        .arg("-")
        .output()
        .map_err(|error| format!("调用 pdftotext 阅读器兼容文字层失败：{error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    let decoded = String::from_utf8_lossy(&output.stdout)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let expected = (end_page - start_page + 1) as usize;
    let mut segments = decoded.split('\u{000c}').collect::<Vec<_>>();
    if segments
        .last()
        .is_some_and(|segment| segment.trim().is_empty())
    {
        segments.pop();
    }

    if expected > 1 && segments.len() < expected {
        let mut pages = Vec::with_capacity(expected);
        for page_number in start_page..=end_page {
            let mut single = extract_pdf_page_texts_with_poppler_command(
                command,
                source,
                page_number,
                page_number,
            )?;
            let text = single.pop().map(|(_, text)| text).unwrap_or_default();
            pages.push((page_number, text));
        }
        return Ok(pages);
    }

    Ok((start_page..=end_page)
        .enumerate()
        .map(|(index, page_number)| {
            let text = segments
                .get(index)
                .map(|segment| normalize_extracted_text(segment))
                .unwrap_or_default();
            (page_number, text)
        })
        .collect())
}

fn run_pdftotext_layout(
    command: &Path,
    source: &Path,
    output: &Path,
    page_count: i64,
) -> Result<(), String> {
    let last_page = analysis_last_page(page_count).to_string();
    let result = external_process::hidden_command(command)
        .args(["-f", "1", "-l", &last_page, "-layout", "-enc", "UTF-8"])
        .arg(source)
        .arg(output)
        .output()
        .map_err(|error| format!("调用 pdftotext 失败：{error}"))?;
    if result.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&result.stderr).trim().to_string())
    }
}

fn run_pdftotext_bbox(
    command: &Path,
    source: &Path,
    output: &Path,
    page_count: i64,
) -> Result<(), String> {
    let last_page = analysis_last_page(page_count).to_string();
    let result = external_process::hidden_command(command)
        .args(["-f", "1", "-l", &last_page, "-bbox-layout", "-enc", "UTF-8"])
        .arg(source)
        .arg(output)
        .output()
        .map_err(|error| format!("调用 pdftotext 版面分析失败：{error}"))?;
    if result.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&result.stderr).trim().to_string())
    }
}

fn ocr_page_prefix(image_prefix: &Path, page: i64) -> PathBuf {
    let mut page_prefix = image_prefix.to_path_buf();
    let mut file_name = image_prefix
        .file_name()
        .map(|value| value.to_os_string())
        .unwrap_or_else(|| "literature-ocr".into());
    file_name.push(format!("-page-{page}"));
    page_prefix.set_file_name(file_name);
    page_prefix
}

fn run_ocr(
    source: &Path,
    image_prefix: &Path,
    page: i64,
) -> Result<(String, LayoutPage, bool), String> {
    let pdftoppm = find_command("pdftoppm")
        .ok_or_else(|| "未检测到 pdftoppm，扫描版 PDF 暂时无法转为 OCR 图片。".to_string())?;
    let tesseract = find_command("tesseract")
        .ok_or_else(|| "未检测到 Tesseract，扫描版 PDF 暂时无法识别。".to_string())?;

    let languages = tesseract_languages(&tesseract);
    let (preferred_language, mut used_chinese_model) = preferred_ocr_language(&languages);
    let page_prefix = ocr_page_prefix(image_prefix, page);
    let render = external_process::hidden_command(&pdftoppm)
        .args([
            "-f",
            &page.to_string(),
            "-l",
            &page.to_string(),
            "-singlefile",
            "-r",
            "300",
            "-png",
        ])
        .arg(source)
        .arg(&page_prefix)
        .output()
        .map_err(|error| format!("调用 pdftoppm 失败：{error}"))?;
    if !render.status.success() {
        return Err(format!(
            "PDF 第 {page} 页转图片失败：{}",
            String::from_utf8_lossy(&render.stderr).trim()
        ));
    }

    let image = page_prefix.with_extension("png");
    let mut result = run_tesseract_tsv(&tesseract, &image, &preferred_language)?;
    if !result.status.success()
        && preferred_language != "eng"
        && languages.iter().any(|item| item == "eng")
    {
        result = run_tesseract_tsv(&tesseract, &image, "eng")?;
        used_chinese_model = false;
    }
    let _ = fs::remove_file(&image);
    if !result.status.success() {
        return Err(format!(
            "OCR 第 {page} 页识别失败：{}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    let tsv = String::from_utf8_lossy(&result.stdout);
    let (text, _) = parse_tesseract_tsv(&tsv)?;
    let layout = parse_ocr_layout(&tsv, page as usize);
    Ok((text, layout, used_chinese_model))
}

fn cleanup_ocr_images(image_prefix: &Path, page_count: i64) {
    for page in 1..=page_count.clamp(1, MAX_OCR_PAGES as i64) {
        let page_prefix = ocr_page_prefix(image_prefix, page);
        let _ = fs::remove_file(page_prefix.with_extension("png"));
    }
}

fn tesseract_languages(command: &Path) -> Vec<String> {
    let Ok(output) = external_process::hidden_command(command)
        .arg("--list-langs")
        .output()
    else {
        return Vec::new();
    };
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    unique_nonempty(
        combined
            .lines()
            .map(str::trim)
            .filter(|line| {
                !line.is_empty()
                    && !line.to_lowercase().contains("list of available languages")
                    && line.chars().all(|character| {
                        character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
                    })
            })
            .map(ToString::to_string)
            .collect(),
    )
}

fn preferred_ocr_language(languages: &[String]) -> (String, bool) {
    let chinese = ["chi_sim", "HanS", "chi_tra", "HanT"]
        .into_iter()
        .find(|candidate| languages.iter().any(|language| language == candidate));
    match chinese {
        Some(language) if languages.iter().any(|item| item == "eng") => {
            (format!("{language}+eng"), true)
        }
        Some(language) => (language.to_string(), true),
        None if languages.iter().any(|item| item == "eng") => ("eng".to_string(), false),
        None => (
            languages
                .first()
                .cloned()
                .unwrap_or_else(|| "eng".to_string()),
            false,
        ),
    }
}

pub(crate) fn pdf_tool_status() -> PdfToolStatus {
    static TOOL_STATUS: OnceLock<PdfToolStatus> = OnceLock::new();
    TOOL_STATUS.get_or_init(detect_tools).clone()
}

pub(crate) fn ocr_pdf_page_with_layout(
    source: &Path,
    cache_root: &Path,
    page_number: i64,
) -> Result<(String, Vec<PdfOcrWord>), String> {
    if page_number < 1 {
        return Err("OCR 页码无效".into());
    }
    fs::create_dir_all(cache_root).map_err(|error| error.to_string())?;
    let pdftoppm = find_command("pdftoppm")
        .ok_or_else(|| "未检测到 pdftoppm，扫描版 PDF 暂时无法转为 OCR 图片。".to_string())?;
    let tesseract = find_command("tesseract")
        .ok_or_else(|| "未检测到 Tesseract，扫描版 PDF 暂时无法识别。".to_string())?;
    let languages = tesseract_languages(&tesseract);
    let (preferred_language, _) = preferred_ocr_language(&languages);
    let prefix = cache_root.join(format!(
        "pdf-reader-ocr-{}-page-{page_number}",
        Uuid::new_v4()
    ));
    let page = page_number.to_string();
    let image = prefix.with_extension("png");
    let render = external_process::hidden_command(&pdftoppm)
        .args([
            "-f",
            page.as_str(),
            "-l",
            page.as_str(),
            "-singlefile",
            "-r",
            "240",
            "-png",
        ])
        .arg(source)
        .arg(&prefix)
        .output()
        .map_err(|error| format!("调用 pdftoppm 失败：{error}"))?;
    if !render.status.success() {
        let _ = fs::remove_file(&image);
        let detail = String::from_utf8_lossy(&render.stderr)
            .trim()
            .chars()
            .take(500)
            .collect::<String>();
        return Err(format!(
            "PDF 第 {page_number} 页转 OCR 坐标图片失败：{detail}"
        ));
    }
    let result = (|| {
        let mut result = run_tesseract_tsv(&tesseract, &image, &preferred_language)?;
        if !result.status.success()
            && preferred_language != "eng"
            && languages.iter().any(|item| item == "eng")
        {
            result = run_tesseract_tsv(&tesseract, &image, "eng")?;
        }
        Ok::<_, String>(result)
    })();
    let _ = fs::remove_file(&image);
    let result = result?;
    if !result.status.success() {
        let detail = String::from_utf8_lossy(&result.stderr)
            .trim()
            .chars()
            .take(500)
            .collect::<String>();
        return Err(format!("OCR 第 {page_number} 页识别失败：{detail}"));
    }
    parse_tesseract_tsv(&String::from_utf8_lossy(&result.stdout))
}

#[derive(Clone)]
struct OcrTsvWord {
    text: String,
    confidence: f64,
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    line_key: (i64, i64, i64),
}

fn parse_tesseract_tsv(tsv: &str) -> Result<(String, Vec<PdfOcrWord>), String> {
    let mut page_width = 0_f64;
    let mut page_height = 0_f64;
    let mut raw_words = Vec::<OcrTsvWord>::new();
    for line in tsv.lines() {
        if line.starts_with("level\t") || line.trim().is_empty() {
            continue;
        }
        let columns = line.splitn(12, '\t').collect::<Vec<_>>();
        if columns.len() < 12 {
            continue;
        }
        let level = columns[0].parse::<i64>().unwrap_or_default();
        let left = columns[6].parse::<f64>().unwrap_or_default();
        let top = columns[7].parse::<f64>().unwrap_or_default();
        let width = columns[8].parse::<f64>().unwrap_or_default();
        let height = columns[9].parse::<f64>().unwrap_or_default();
        if level == 1 && width > 0.0 && height > 0.0 {
            page_width = width;
            page_height = height;
            continue;
        }
        if level != 5 || width <= 0.0 || height <= 0.0 {
            continue;
        }
        let text = columns[11].trim();
        if text.is_empty() {
            continue;
        }
        raw_words.push(OcrTsvWord {
            text: text.to_string(),
            confidence: columns[10].parse::<f64>().unwrap_or(-1.0),
            left,
            top,
            width,
            height,
            line_key: (
                columns[2].parse::<i64>().unwrap_or_default(),
                columns[3].parse::<i64>().unwrap_or_default(),
                columns[4].parse::<i64>().unwrap_or_default(),
            ),
        });
        if raw_words.len() >= MAX_OCR_WORDS_PER_PAGE {
            break;
        }
    }
    if raw_words.is_empty() {
        return Ok((String::new(), Vec::new()));
    }
    if page_width <= 0.0 || page_height <= 0.0 {
        page_width = raw_words
            .iter()
            .map(|word| word.left + word.width)
            .fold(0.0, f64::max);
        page_height = raw_words
            .iter()
            .map(|word| word.top + word.height)
            .fold(0.0, f64::max);
    }
    if page_width <= 0.0 || page_height <= 0.0 {
        return Err("Tesseract OCR 坐标缺少有效页面尺寸".into());
    }

    let confident = raw_words
        .iter()
        .filter(|word| word.confidence >= MIN_OCR_WORD_CONFIDENCE)
        .cloned()
        .collect::<Vec<_>>();
    let selected = if confident
        .iter()
        .map(|word| word.text.chars().count())
        .sum::<usize>()
        >= 8
    {
        confident
    } else {
        raw_words
            .into_iter()
            .filter(|word| word.confidence >= 0.0)
            .collect::<Vec<_>>()
    };

    let mut text = String::new();
    let mut previous: Option<&OcrTsvWord> = None;
    let mut words = Vec::with_capacity(selected.len());
    for word in &selected {
        if let Some(last) = previous {
            if last.line_key != word.line_key {
                text.push('\n');
            } else if ocr_words_need_space(&last.text, &word.text) {
                text.push(' ');
            }
        }
        text.push_str(&word.text);
        previous = Some(word);
        words.push(PdfOcrWord {
            text: word.text.clone(),
            confidence: word.confidence,
            left: (word.left / page_width).clamp(0.0, 1.0),
            top: (word.top / page_height).clamp(0.0, 1.0),
            width: (word.width / page_width).clamp(0.0, 1.0),
            height: (word.height / page_height).clamp(0.0, 1.0),
        });
    }
    Ok((
        normalize_extracted_text(&text)
            .chars()
            .take(MAX_OCR_PAGE_TEXT_CHARS)
            .collect(),
        words,
    ))
}

fn ocr_words_need_space(previous: &str, current: &str) -> bool {
    let previous_last = previous.chars().last();
    let current_first = current.chars().next();
    if previous_last.is_some_and(is_cjk_character) && current_first.is_some_and(is_cjk_character) {
        return false;
    }
    if current_first.is_some_and(|character| {
        matches!(
            character,
            ',' | '.'
                | ';'
                | ':'
                | '!'
                | '?'
                | '%'
                | ')'
                | ']'
                | '}'
                | '，'
                | '。'
                | '；'
                | '：'
                | '！'
                | '？'
                | '、'
                | '）'
                | '】'
                | '》'
        )
    }) {
        return false;
    }
    !previous_last
        .is_some_and(|character| matches!(character, '(' | '[' | '{' | '（' | '【' | '《'))
}

fn is_cjk_character(character: char) -> bool {
    matches!(
        character as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

fn run_tesseract_tsv(
    command: &Path,
    image: &Path,
    language: &str,
) -> Result<std::process::Output, String> {
    external_process::hidden_command(command)
        .arg(image)
        .arg("stdout")
        .args(["-l", language, "--oem", "1", "--psm", "3", "tsv"])
        .output()
        .map_err(|error| format!("调用 Tesseract TSV 失败：{error}"))
}

fn detect_tools() -> PdfToolStatus {
    let pdftotext_available = find_command("pdftotext").is_some();
    let pdftoppm_available = find_command("pdftoppm").is_some();
    let tesseract = find_command("tesseract");
    let tesseract_available = tesseract.is_some();
    let chinese_ocr_available =
        tesseract
            .as_deref()
            .map(tesseract_languages)
            .is_some_and(|languages| {
                ["chi_sim", "HanS", "chi_tra", "HanT"]
                    .iter()
                    .any(|candidate| languages.iter().any(|language| language == candidate))
            });
    PdfToolStatus {
        pdftotext_available,
        pdftoppm_available,
        tesseract_available,
        chinese_ocr_available,
        ocr_ready: pdftoppm_available && tesseract_available,
    }
}

fn find_command(name: &str) -> Option<PathBuf> {
    let executable = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    // 先查固定安装位置，最后才退回 PATH。
    //
    // PATH 里常出现用户可写的目录（conda 的 Scripts、~/.cargo/bin、WindowsApps 等），
    // 只要在其中放一个同名 exe，用户一做 OCR 就会以应用权限被执行；而且 PATH 里
    // 常混着旧版本，容易让提取结果莫名其妙地不稳定。
    let mut candidates = Vec::new();
    if cfg!(windows) {
        for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(root) = env::var_os(variable) {
                let root = PathBuf::from(root);
                candidates.extend([
                    root.join("Tesseract-OCR").join(&executable),
                    root.join("poppler")
                        .join("Library")
                        .join("bin")
                        .join(&executable),
                    root.join("poppler").join("bin").join(&executable),
                ]);
            }
        }
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join(&executable),
            );
        }
    } else {
        candidates.extend([
            PathBuf::from("/usr/bin").join(&executable),
            PathBuf::from("/usr/local/bin").join(&executable),
        ]);
    }
    if let Some(found) = candidates.into_iter().find(|path| path.is_file()) {
        return Some(found);
    }

    if let Some(paths) = env::var_os("PATH") {
        for directory in env::split_paths(&paths) {
            let candidate = directory.join(&executable);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn parse_bbox_pages(html: &str) -> Vec<LayoutPage> {
    let page_regex = Regex::new(r"(?is)<page\b([^>]*)>(.*?)</page>").expect("valid regex");
    let line_regex = Regex::new(r"(?is)<line\b([^>]*)>(.*?)</line>").expect("valid regex");
    let word_regex = Regex::new(r"(?is)<word\b([^>]*)>(.*?)</word>").expect("valid regex");

    page_regex
        .captures_iter(html)
        .enumerate()
        .filter_map(|(page_index, page_capture)| {
            let page_attributes = page_capture.get(1)?.as_str();
            let page_body = page_capture.get(2)?.as_str();
            let width = attribute_number(page_attributes, "width")?;
            let height = attribute_number(page_attributes, "height")?;
            let lines = line_regex
                .captures_iter(page_body)
                .filter_map(|capture| {
                    let attributes = capture.get(1)?.as_str();
                    let body = capture.get(2)?.as_str();
                    let x_min = attribute_number(attributes, "xMin")?;
                    let x_max = attribute_number(attributes, "xMax")?;
                    let y_min = attribute_number(attributes, "yMin")?;
                    let y_max = attribute_number(attributes, "yMax")?;
                    let words = word_regex
                        .captures_iter(body)
                        .filter_map(|word_capture| {
                            let word_attributes = word_capture.get(1)?.as_str();
                            let text = strip_xml(word_capture.get(2)?.as_str());
                            if text.is_empty() {
                                return None;
                            }
                            Some(LayoutWord {
                                text,
                                x_min: attribute_number(word_attributes, "xMin")?,
                                x_max: attribute_number(word_attributes, "xMax")?,
                            })
                        })
                        .collect::<Vec<_>>();
                    let text = words
                        .iter()
                        .map(|word| word.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if text.is_empty() {
                        None
                    } else {
                        Some(LayoutLine {
                            text,
                            x_min,
                            x_max,
                            y_min,
                            y_max,
                            height: (y_max - y_min).abs(),
                            words,
                        })
                    }
                })
                .collect::<Vec<_>>();
            let lines = merge_same_baseline_fragments(lines);
            Some(LayoutPage {
                page_number: page_index + 1,
                width,
                height,
                lines,
            })
        })
        .collect()
}

fn merge_same_baseline_fragments(mut lines: Vec<LayoutLine>) -> Vec<LayoutLine> {
    lines.sort_by(|left, right| {
        left.y_min
            .total_cmp(&right.y_min)
            .then_with(|| left.x_min.total_cmp(&right.x_min))
    });
    let mut merged = Vec::<LayoutLine>::new();
    for line in lines {
        if let Some(previous) = merged.last_mut() {
            let baseline_delta = (previous.y_min - line.y_min).abs();
            let gap = line.x_min - previous.x_max;
            let gap_limit = (previous.height.max(line.height) * 5.0).clamp(24.0, 64.0);
            let similar_height = (previous.height - line.height).abs()
                <= previous.height.max(line.height).max(1.0) * 0.45;
            if baseline_delta <= 1.6 && gap >= -1.0 && gap <= gap_limit && similar_height {
                if !previous.text.is_empty() && !line.text.is_empty() {
                    previous.text.push(' ');
                }
                previous.text.push_str(&line.text);
                previous.x_min = previous.x_min.min(line.x_min);
                previous.x_max = previous.x_max.max(line.x_max);
                previous.y_min = previous.y_min.min(line.y_min);
                previous.y_max = previous.y_max.max(line.y_max);
                previous.height = (previous.y_max - previous.y_min).abs();
                previous.words.extend(line.words);
                continue;
            }
        }
        merged.push(line);
    }
    merged
}

fn attribute_number(attributes: &str, name: &str) -> Option<f64> {
    let regex = Regex::new(&format!(r#"\b{}=[\"']([0-9.]+)[\"']"#, regex::escape(name))).ok()?;
    regex
        .captures(attributes)?
        .get(1)?
        .as_str()
        .parse::<f64>()
        .ok()
}

fn choose_article_page<'a>(
    pages: &'a [LayoutPage],
    embedded_title: &str,
) -> Option<&'a LayoutPage> {
    pages
        .iter()
        .filter(|page| {
            !matches!(
                classify_layout_page(page, embedded_title),
                LayoutPageRole::PublisherCover
                    | LayoutPageRole::Contents
                    | LayoutPageRole::References
            )
        })
        .max_by(|left, right| {
            article_page_score(left, embedded_title)
                .total_cmp(&article_page_score(right, embedded_title))
        })
}

fn article_page_score(page: &LayoutPage, embedded_title: &str) -> f64 {
    let mut score = -(page.page_number as f64 * 0.03);
    let cover_score = publisher_cover_score(page) as f64;
    score -= cover_score * 2.4;

    if page.lines.iter().any(|line| {
        abstract_anchor_remainder(&line.text).is_some() && !looks_like_contents_entry(&line.text)
    }) {
        score += 7.0;
    }
    if page
        .lines
        .iter()
        .any(|line| starts_major_section(&line.text))
    {
        score += 1.5;
    }
    if let Some(title) = choose_layout_title(&page.lines) {
        score += 2.0;
        score += title_similarity(&title.text, embedded_title) * 5.0;
        let authors = extract_layout_authors(&page.lines, Some(&title));
        score += authors.len().min(6) as f64 * 0.35;
    }
    score
}

fn publisher_cover_score(page: &LayoutPage) -> usize {
    const SIGNALS: &[&str] = &[
        "to cite this article",
        "to link to this article",
        "published online",
        "submit your article",
        "article views",
        "view related articles",
        "view crossmark data",
        "full terms & conditions",
        "journal homepage",
    ];
    let page_text = page
        .lines
        .iter()
        .map(|line| line.text.to_lowercase())
        .collect::<Vec<_>>()
        .join("\n");
    SIGNALS
        .iter()
        .filter(|signal| page_text.contains(**signal))
        .count()
}

fn classify_layout_page(page: &LayoutPage, embedded_title: &str) -> LayoutPageRole {
    if publisher_cover_score(page) >= 2 {
        return LayoutPageRole::PublisherCover;
    }
    if looks_like_reference_page(page) {
        return LayoutPageRole::References;
    }
    if looks_like_contents_page(page) {
        return LayoutPageRole::Contents;
    }
    let page_text = page
        .lines
        .iter()
        .map(|line| line.text.to_lowercase())
        .collect::<Vec<_>>()
        .join("\n");
    if [
        "博士学位论文",
        "硕士学位论文",
        "学位论文",
        "doctoral dissertation",
        "master thesis",
        "a dissertation submitted",
    ]
    .iter()
    .any(|marker| page_text.contains(marker))
    {
        return LayoutPageRole::ThesisCover;
    }
    if article_page_score(page, embedded_title) >= 4.0 {
        LayoutPageRole::ArticleFront
    } else {
        LayoutPageRole::Body
    }
}

fn looks_like_reference_page(page: &LayoutPage) -> bool {
    static NUMBERED_REFERENCE_RE: OnceLock<Regex> = OnceLock::new();
    static YEAR_RE: OnceLock<Regex> = OnceLock::new();
    let numbered = NUMBERED_REFERENCE_RE.get_or_init(|| {
        Regex::new(r"^\s*(?:\[?\d{1,3}\]?|\d{1,3}[.)])\s+").expect("valid reference regex")
    });
    let years =
        YEAR_RE.get_or_init(|| Regex::new(r"\b(?:18|19|20)\d{2}\b").expect("valid year regex"));
    let mut explicit_heading = false;
    let mut numbered_count = 0usize;
    let mut year_count = 0usize;
    for line in &page.lines {
        let compact = normalize_compare(&line.text);
        if matches!(
            compact.as_str(),
            "references" | "bibliography" | "参考文献" | "参考资料"
        ) {
            explicit_heading = true;
        }
        if numbered.is_match(&line.text) {
            numbered_count += 1;
        }
        year_count += years.find_iter(&line.text).count();
    }
    explicit_heading || (numbered_count >= 5 && year_count >= 5) || year_count >= 18
}

fn looks_like_contents_page(page: &LayoutPage) -> bool {
    let heading = page.lines.iter().take(25).any(|line| {
        matches!(
            normalize_compare(&line.text).as_str(),
            "contents" | "tableofcontents" | "目录" | "目次"
        )
    });
    let dotted_entries = page
        .lines
        .iter()
        .filter(|line| looks_like_contents_entry(&line.text))
        .count();
    heading && dotted_entries >= 2
}

fn extract_layout_publication_year(
    pages: &[LayoutPage],
    preferred_page_number: Option<usize>,
    doi: &str,
) -> Option<PublicationYearCandidate> {
    static YEAR_RE: OnceLock<Regex> = OnceLock::new();
    let year_re =
        YEAR_RE.get_or_init(|| Regex::new(r"\b(?:18|19|20)\d{2}\b").expect("valid year regex"));
    let mut grouped: HashMap<i64, Vec<PublicationYearCandidate>> = HashMap::new();

    for page in pages {
        let role = classify_layout_page(page, "");
        if matches!(role, LayoutPageRole::References | LayoutPageRole::Contents) {
            continue;
        }
        for line in &page.lines {
            let context = clean_paragraph(&line.text);
            if context.is_empty() || is_non_publication_date_context(&context) {
                continue;
            }
            for matched in year_re.find_iter(&context) {
                let Ok(year) = matched.as_str().parse::<i64>() else {
                    continue;
                };
                if !plausible_publication_year(year) {
                    continue;
                }
                let lower = context.to_lowercase();
                let mut confidence: f64 = 0.38;
                if Some(page.page_number) == preferred_page_number {
                    confidence += 0.18;
                }
                if page.height > 0.0 && line.y_min / page.height <= 0.25 {
                    confidence += 0.16;
                }
                if contains_volume_issue_page_pattern(&context, year) {
                    confidence += 0.34;
                }
                if contains_article_number_year(&context, year) {
                    confidence += 0.27;
                }
                if contains_explicit_publication_context(&context) {
                    confidence += 0.23;
                }
                if matches!(role, LayoutPageRole::PublisherCover)
                    && (lower.contains("to cite this article")
                        || lower.contains("published online"))
                {
                    confidence += 0.18;
                }
                if !doi.is_empty() && lower.contains(&doi.to_lowercase()) {
                    confidence += 0.08;
                }
                if matches!(role, LayoutPageRole::Body)
                    && Some(page.page_number) != preferred_page_number
                {
                    confidence -= 0.15;
                }
                let source = match role {
                    LayoutPageRole::PublisherCover => "出版商封面出版信息",
                    LayoutPageRole::ArticleFront => "正文首页出版信息",
                    LayoutPageRole::ThesisCover => "学位论文封面年份",
                    LayoutPageRole::Body => "正文前页出版信息",
                    LayoutPageRole::Contents | LayoutPageRole::References => continue,
                };
                grouped
                    .entry(year)
                    .or_default()
                    .push(PublicationYearCandidate {
                        year,
                        confidence: confidence.clamp(0.10, 0.98),
                        source: source.to_string(),
                        context: truncate_context(&context, 120),
                    });
            }
        }
    }

    grouped
        .into_values()
        .filter_map(|candidates| {
            let mut best = candidates
                .iter()
                .max_by(|left, right| left.confidence.total_cmp(&right.confidence))?
                .clone();
            let corroboration_count = candidates
                .iter()
                .filter(|candidate| candidate.confidence >= 0.60)
                .count();
            if corroboration_count >= 2 {
                best.confidence = (best.confidence + 0.06).min(0.99);
                best.source = format!(
                    "{}；{} 处版面信息相互印证",
                    best.source, corroboration_count
                );
            }
            Some(best)
        })
        .max_by(|left, right| left.confidence.total_cmp(&right.confidence))
}

fn contains_volume_issue_page_pattern(context: &str, year: i64) -> bool {
    let compact = context.replace(' ', "");
    let escaped_year = year.to_string();
    let patterns = [
        format!(
            r"(?i){}[,，]\d{{1,4}}[（(]\d{{1,4}}[）)][：:]",
            escaped_year
        ),
        // Wiley and other journals: "Adv. Funct. Mater. 2025, 35, 2503601".
        // The final component is an article number rather than an issue.
        format!(r"(?i){}[,，]\d{{1,4}}[,，]\d{{3,9}}(?:\b|$)", escaped_year),
        format!(r"(?i){}年(?:第)?\d{{1,4}}卷", escaped_year),
        format!(r"(?i)(?:vol(?:ume)?\.?|卷)[^\n]{{0,30}}{}", escaped_year),
        format!(
            r"(?i){}[^\n]{{0,30}}(?:vol(?:ume)?\.?|卷|no\.?|期)",
            escaped_year
        ),
    ];
    patterns
        .iter()
        .any(|pattern| Regex::new(pattern).is_ok_and(|regex| regex.is_match(&compact)))
}

fn contains_article_number_year(context: &str, year: i64) -> bool {
    let compact = context.replace(' ', "");
    let pattern = format!(r"[（(]{}[）)][-—–]?\d{{2,4}}[-—–]?\d{{2,6}}", year);
    Regex::new(&pattern).is_ok_and(|regex| regex.is_match(&compact))
        || (compact.contains("文章编号") && compact.contains(&format!("({year})")))
}

fn contains_explicit_publication_context(context: &str) -> bool {
    let lower = context.to_lowercase();
    [
        "published online",
        "publication date",
        "published:",
        "出版日期",
        "出版年",
        "正式出版",
        "online publication",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn is_non_publication_date_context(context: &str) -> bool {
    let lower = context.to_lowercase();
    [
        "received",
        "accepted",
        "revised",
        "submitted",
        "收稿",
        "修回",
        "录用",
        "投稿",
        "作者简介",
        "出生",
        "born",
        "基金项目",
        "资助项目",
        "grant",
        "research fund",
        "fund project",
        "foundation",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn plausible_publication_year(year: i64) -> bool {
    let latest = i64::from(chrono::Utc::now().year()) + 2;
    (MIN_PUBLICATION_YEAR..=latest).contains(&year)
}

fn truncate_context(value: &str, max_chars: usize) -> String {
    let mut result = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars {
        result.push('…');
    }
    result
}

fn extract_layout_journal(page: &LayoutPage, title: Option<&LayoutTitle>) -> String {
    let title_text = title
        .map(|value| normalize_compare(&value.text))
        .unwrap_or_default();
    let mut top_lines = page
        .lines
        .iter()
        .filter(|line| page.height <= 0.0 || line.y_min <= page.height * 0.32)
        .cloned()
        .collect::<Vec<_>>();
    top_lines.sort_by(|left, right| {
        left.y_min
            .total_cmp(&right.y_min)
            .then_with(|| left.x_min.total_cmp(&right.x_min))
    });

    let mut candidates = top_lines.clone();
    for pair in top_lines.windows(2) {
        let first = &pair[0];
        let second = &pair[1];
        let vertical_gap = (second.y_min - first.y_max).max(0.0);
        let first_center = (first.x_min + first.x_max) / 2.0;
        let second_center = (second.x_min + second.x_max) / 2.0;
        let aligned =
            page.width <= 0.0 || (first_center - second_center).abs() <= page.width * 0.18;
        if vertical_gap <= 18.0
            && aligned
            && first.text.chars().count() <= 90
            && second.text.chars().count() <= 90
        {
            let mut combined = first.clone();
            combined.text = clean_paragraph(&format!("{} {}", first.text, second.text));
            combined.x_min = first.x_min.min(second.x_min);
            combined.x_max = first.x_max.max(second.x_max);
            combined.y_min = first.y_min.min(second.y_min);
            combined.y_max = first.y_max.max(second.y_max);
            combined.height = combined.y_max - combined.y_min;
            candidates.push(combined);
        }
    }

    candidates
        .iter()
        .filter_map(|line| {
            let candidate = clean_journal_candidate(&line.text);
            if candidate.is_empty()
                || looks_like_web_address(&candidate)
                || (!title_text.is_empty() && title_text.contains(&normalize_compare(&candidate)))
            {
                return None;
            }
            let score = journal_candidate_score(&candidate, line, page);
            (score > 0.0).then_some((candidate, score))
        })
        .max_by(|left, right| left.1.total_cmp(&right.1))
        .map(|candidate| candidate.0)
        .unwrap_or_default()
}

fn clean_journal_candidate(value: &str) -> String {
    static TRAILING_VOLUME_YEAR_RE: OnceLock<Regex> = OnceLock::new();
    static TRAILING_ISSUE_RE: OnceLock<Regex> = OnceLock::new();
    static PREFIX_RE: OnceLock<Regex> = OnceLock::new();
    let volume_year = TRAILING_VOLUME_YEAR_RE.get_or_init(|| {
        Regex::new(r"(?i)\s+\d{1,4}\s*[\(\[]\s*(?:18|19|20)\d{2}\s*[\)\]].*$")
            .expect("valid journal volume/year regex")
    });
    let trailing = TRAILING_ISSUE_RE.get_or_init(|| {
        Regex::new(r"(?i)\s+(?:18|19|20)\d{2}\s*[,，].*$").expect("valid journal issue regex")
    });
    let prefix = PREFIX_RE.get_or_init(|| {
        Regex::new(r"(?i)^\s*(?:journal\s+homepage\s*:\s*|issn\s*[:：]?\s*)")
            .expect("valid journal prefix regex")
    });
    let without_volume = volume_year.replace(value, "");
    let without_issue = trailing.replace(&without_volume, "");
    clean_paragraph(&prefix.replace(&without_issue, ""))
}

fn looks_like_journal_header_line(value: &str) -> bool {
    static HEADER_RE: OnceLock<Regex> = OnceLock::new();
    let regex = HEADER_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^.{3,140}\s+\d{1,4}\s*[\(\[]\s*(?:18|19|20)\d{2}\s*[\)\]]\s+(?:\d{3,}|[a-z]?\d{1,4}(?:[-–—]\d{1,4})?)\s*$",
        )
        .expect("valid journal header regex")
    });
    regex.is_match(clean_paragraph(value).as_str())
}

fn journal_candidate_score(candidate: &str, line: &LayoutLine, page: &LayoutPage) -> f64 {
    let lower = candidate.to_lowercase();
    if !(3..=140).contains(&candidate.chars().count())
        || candidate.contains('@')
        || looks_like_web_address(candidate)
        || starts_section(candidate)
        || lower.contains("contents lists available")
        || lower.contains("sciencedirect")
        || lower.contains("available online")
        || lower.contains("journal homepage")
        || lower.contains("all rights reserved")
    {
        return -1.0;
    }
    let markers = [
        "journal",
        "transactions",
        "proceedings",
        "letters",
        "review",
        "science china",
        "sciences",
        "学报",
        "研究",
        "杂志",
        "科学",
        "技术",
    ];
    let marker_score = markers
        .iter()
        .filter(|marker| lower.contains(**marker))
        .count() as f64;
    let header_score = if looks_like_journal_header_line(&line.text) {
        1.8
    } else {
        0.0
    };
    if marker_score == 0.0 && header_score == 0.0 {
        return -1.0;
    }
    let top_bonus = if page.height > 0.0 && line.y_min / page.height < 0.18 {
        0.8
    } else {
        0.2
    };
    marker_score + header_score + top_bonus
}

fn extract_layout_keywords(
    pages: &[LayoutPage],
    preferred_page_number: Option<usize>,
) -> Vec<String> {
    let mut ordered = pages.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|page| {
        if Some(page.page_number) == preferred_page_number {
            0
        } else {
            page.page_number + 1
        }
    });
    for page in &ordered {
        let mut lines = page.lines.iter().collect::<Vec<_>>();
        lines.sort_by(|left, right| {
            left.y_min
                .total_cmp(&right.y_min)
                .then_with(|| left.x_min.total_cmp(&right.x_min))
        });
        for (index, anchor) in lines.iter().enumerate() {
            let Some(inline) = keyword_anchor_remainder(&anchor.text) else {
                continue;
            };
            let mut values = Vec::new();
            if !inline.is_empty() {
                values.push(inline);
            }
            for line in lines.iter().skip(index + 1).take(12) {
                if line.y_min < anchor.y_min || !line_in_abstract_column(line, anchor, page.width) {
                    continue;
                }
                if line.y_min - anchor.y_max > 95.0
                    || starts_major_section(&line.text)
                    || abstract_anchor_remainder(&line.text).is_some()
                    || looks_like_layout_metadata_heading(&line.text)
                {
                    break;
                }
                values.push(clean_paragraph(&line.text));
            }
            let joiner = if is_index_terms_anchor(&anchor.text) {
                " "
            } else {
                "; "
            };
            let keywords = split_keywords(&values.join(joiner));
            if !keywords.is_empty() {
                return keywords;
            }
        }
    }

    for page in ordered {
        let mut lines = page.lines.iter().collect::<Vec<_>>();
        lines.sort_by(|left, right| {
            left.y_min
                .total_cmp(&right.y_min)
                .then_with(|| left.x_min.total_cmp(&right.x_min))
        });
        for (index, line) in lines.iter().enumerate() {
            if !looks_like_unlabeled_keyword_line(&line.text)
                || (page.height > 0.0 && line.y_min > page.height * 0.72)
            {
                continue;
            }
            let previous = lines[..index]
                .iter()
                .rev()
                .find(|candidate| !clean_paragraph(&candidate.text).is_empty());
            let next = lines[index + 1..]
                .iter()
                .find(|candidate| !clean_paragraph(&candidate.text).is_empty());
            let previous_is_abstract_prose = previous.is_some_and(|candidate| {
                let cleaned = clean_paragraph(&candidate.text);
                meaningful_char_count(&cleaned) >= 70
                    && (cleaned.ends_with('.')
                        || cleaned.ends_with('。')
                        || cleaned.contains(". ")
                        || cleaned.contains("。"))
                    && (line.y_min - candidate.y_max).max(0.0) <= 32.0
            });
            let next_is_boundary = match next {
                Some(candidate) => {
                    let cleaned = clean_paragraph(&candidate.text);
                    starts_major_section(&cleaned)
                        || normalize_compare(&cleaned).starts_with("citation")
                        || looks_like_page_header_or_footer(&cleaned)
                        || (candidate.y_min - line.y_max).max(0.0) > 36.0
                }
                None => true,
            };
            if previous_is_abstract_prose && next_is_boundary {
                let keywords = split_keywords(&line.text);
                if keywords.len() >= 3 {
                    return keywords;
                }
            }
        }
    }
    Vec::new()
}

fn keyword_anchor_remainder(line: &str) -> Option<String> {
    static KEYWORD_RE: OnceLock<Regex> = OnceLock::new();
    let regex = KEYWORD_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\s*(?:keywords?|key\s*words?|index\s*terms?|关键词|关\s*键\s*词)\s*(?:[:：—–-]\s*)?(.*)$",
        )
        .expect("valid keyword anchor regex")
    });
    regex
        .captures(line)
        .and_then(|capture| capture.get(1))
        .map(|value| clean_paragraph(value.as_str()))
}

fn is_index_terms_anchor(line: &str) -> bool {
    let normalized = clean_paragraph(line).to_ascii_lowercase();
    normalized.trim_start().starts_with("index terms")
        || normalize_compare(line).starts_with("indexterms")
}

fn title_similarity(left: &str, right: &str) -> f64 {
    let left = normalize_compare(left);
    let right = normalize_compare(right);
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    if left == right {
        return 1.0;
    }
    if left.contains(&right) || right.contains(&left) {
        let shorter = left.chars().count().min(right.chars().count()) as f64;
        let longer = left.chars().count().max(right.chars().count()) as f64;
        return (shorter / longer).clamp(0.0, 0.96);
    }
    let left_tokens = normalized_title_tokens(left.as_str());
    let right_tokens = normalized_title_tokens(right.as_str());
    if left_tokens.is_empty() || right_tokens.is_empty() {
        return 0.0;
    }
    let intersection = left_tokens.intersection(&right_tokens).count() as f64;
    let union = left_tokens.union(&right_tokens).count() as f64;
    (intersection / union).clamp(0.0, 1.0)
}

fn normalized_title_tokens(value: &str) -> HashSet<String> {
    value
        .split(|character: char| !character.is_alphanumeric())
        .map(str::trim)
        .filter(|token| token.chars().count() >= 2)
        .map(ToString::to_string)
        .collect()
}

fn extract_layout_abstract(
    pages: &[LayoutPage],
    preferred_page_number: Option<usize>,
) -> Option<LayoutAbstract> {
    let mut ordered_pages = pages.iter().collect::<Vec<_>>();
    ordered_pages.sort_by_key(|page| {
        if Some(page.page_number) == preferred_page_number {
            0
        } else {
            page.page_number + 1
        }
    });

    for page in ordered_pages {
        let mut lines = page.lines.iter().collect::<Vec<_>>();
        lines.sort_by(|left, right| {
            left.y_min
                .total_cmp(&right.y_min)
                .then_with(|| left.x_min.total_cmp(&right.x_min))
        });

        for (anchor_index, source_anchor) in lines.iter().enumerate() {
            let Some((anchor, inline)) = layout_abstract_anchor(source_anchor) else {
                continue;
            };
            if looks_like_contents_entry(&source_anchor.text) {
                continue;
            }

            let mut collected = Vec::new();
            if !inline.is_empty() {
                collected.push(inline);
            }
            let mut ended_by_heading = false;
            let mut previous_y = anchor.y_max;

            for line in lines.iter().skip(anchor_index + 1) {
                if line.y_min + 0.5 < anchor.y_min {
                    continue;
                }
                if line.y_min > page.height * 0.90 {
                    break;
                }
                // In two-column journal layouts the next major section may start in
                // the opposite column. Treat a genuine section heading as a global
                // abstract boundary before applying the column filter.
                if starts_major_section(&line.text) && line.y_min > anchor.y_max {
                    ended_by_heading = true;
                    break;
                }
                if !line_in_abstract_column(line, &anchor, page.width) {
                    continue;
                }
                if abstract_end_anchor(&line.text) {
                    ended_by_heading = true;
                    break;
                }
                if abstract_anchor_remainder(&line.text).is_some() {
                    if !collected.is_empty() {
                        break;
                    }
                    continue;
                }
                if looks_like_page_header_or_footer(&line.text)
                    || looks_like_layout_metadata_heading(&line.text)
                {
                    continue;
                }
                let vertical_gap = (line.y_min - previous_y).max(0.0);
                if !collected.is_empty() && vertical_gap > 44.0 {
                    break;
                }
                let cleaned = clean_paragraph(&line.text);
                if cleaned.is_empty() {
                    continue;
                }
                collected.push(cleaned);
                previous_y = line.y_max;
                if meaningful_char_count(&collected.join(" ")) > 8000 {
                    break;
                }
            }

            let value = join_layout_paragraph(&collected);
            if !plausible_abstract(&value) {
                continue;
            }
            let is_preferred = Some(page.page_number) == preferred_page_number;
            let confidence: f64 = match (is_preferred, ended_by_heading) {
                (true, true) => 0.98,
                (true, false) => 0.91,
                (false, true) => 0.90,
                (false, false) => 0.82,
            };
            let warning = (!ended_by_heading).then(|| {
                format!(
                    "已在第 {} 页定位摘要标题，但未找到明确的下一章节标题，请人工核对摘要结束位置。",
                    page.page_number
                )
            });
            return Some(LayoutAbstract {
                text: value,
                page_number: page.page_number,
                confidence,
                warning,
            });
        }
    }
    None
}

fn layout_abstract_anchor(line: &LayoutLine) -> Option<(LayoutLine, String)> {
    if let Some(inline) = abstract_anchor_remainder(&line.text) {
        if is_standalone_abstract_anchor(line) {
            return Some((line.clone(), inline));
        }
    }

    // Poppler versions differ in how they group same-baseline blocks. In
    // two-column Elsevier PDFs, "ARTICLE INFO" and the spaced "A B S T R A C T"
    // heading may occasionally appear in one logical line. Recover the heading's
    // actual x-range from its words so the abstract column can still be isolated.
    const LETTERS: [&str; 8] = ["a", "b", "s", "t", "r", "a", "c", "t"];
    let normalized_words = line
        .words
        .iter()
        .map(|word| normalize_compare(&word.text))
        .collect::<Vec<_>>();

    if let Some(index) = normalized_words.iter().position(|word| word == "abstract") {
        let word = &line.words[index];
        let mut anchor = line.clone();
        anchor.text = "Abstract".to_string();
        anchor.x_min = word.x_min;
        anchor.x_max = word.x_max;
        return Some((anchor, String::new()));
    }

    for start in 0..normalized_words.len().saturating_sub(LETTERS.len() - 1) {
        if normalized_words[start..start + LETTERS.len()]
            .iter()
            .map(String::as_str)
            .eq(LETTERS)
        {
            let mut anchor = line.clone();
            anchor.text = "Abstract".to_string();
            anchor.x_min = line.words[start].x_min;
            anchor.x_max = line.words[start + LETTERS.len() - 1].x_max;
            return Some((anchor, String::new()));
        }
    }
    None
}

fn extract_layout_unlabeled_abstract(
    pages: &[LayoutPage],
    preferred_page_number: Option<usize>,
) -> Option<LayoutAbstract> {
    let mut ordered_pages = pages.iter().collect::<Vec<_>>();
    ordered_pages.sort_by_key(|page| {
        if Some(page.page_number) == preferred_page_number {
            0
        } else {
            page.page_number + 1
        }
    });

    for page in ordered_pages {
        let Some(title) = choose_layout_title(&page.lines) else {
            continue;
        };
        let mut lines = page.lines.iter().collect::<Vec<_>>();
        lines.sort_by(|left, right| {
            left.y_min
                .total_cmp(&right.y_min)
                .then_with(|| left.x_min.total_cmp(&right.x_min))
        });

        let mut saw_author = false;
        let mut start_index = None;
        for (index, line) in lines.iter().enumerate() {
            if line.y_min <= title.bottom_y {
                continue;
            }
            if line.y_min > page.height * 0.74 {
                break;
            }
            if looks_like_author_line(&line.text) {
                saw_author = true;
                continue;
            }
            if !saw_author {
                continue;
            }
            if looks_like_affiliation(&line.text)
                || is_publication_metadata_line(&line.text)
                || looks_like_page_header_or_footer(&line.text)
                || looks_like_layout_metadata_heading(&line.text)
                || starts_major_section(&line.text)
                || abstract_end_anchor(&line.text)
                || line.text.to_lowercase().contains("corresponding author")
            {
                continue;
            }
            let meaningful = meaningful_char_count(&line.text);
            if meaningful >= 55 && line.text.chars().count() <= 700 {
                start_index = Some(index);
                break;
            }
        }

        let Some(start_index) = start_index else {
            continue;
        };
        let start = lines[start_index];
        let mut collected = Vec::new();
        let mut previous_y = start.y_max;
        let mut ended_by_heading = false;

        for line in lines.iter().skip(start_index) {
            if line.y_min > page.height * 0.90 {
                break;
            }
            if starts_major_section(&line.text)
                || normalize_compare(&line.text).starts_with("citation")
            {
                ended_by_heading = true;
                break;
            }
            if is_publication_metadata_line(&line.text)
                || looks_like_page_header_or_footer(&line.text)
                || looks_like_affiliation(&line.text)
                || line.text.to_lowercase().contains("corresponding author")
            {
                continue;
            }
            if !same_unlabeled_abstract_region(line, start, page.width) {
                continue;
            }
            let vertical_gap = (line.y_min - previous_y).max(0.0);
            if looks_like_unlabeled_keyword_line(&line.text)
                && unlabeled_keyword_boundary_is_confident(&collected, vertical_gap)
            {
                ended_by_heading = true;
                break;
            }
            if !collected.is_empty() && vertical_gap > 38.0 {
                break;
            }
            let cleaned = clean_paragraph(&line.text);
            if cleaned.is_empty() {
                continue;
            }
            collected.push(cleaned);
            previous_y = line.y_max;
            if meaningful_char_count(&collected.join(" ")) > 8000 {
                break;
            }
        }

        let value = join_layout_paragraph(&collected);
        if plausible_abstract(&value) && meaningful_char_count(&value) >= 140 {
            let confidence = if ended_by_heading { 0.89 } else { 0.78 };
            return Some(LayoutAbstract {
                text: value,
                page_number: page.page_number,
                confidence,
                warning: Some(
                    "首页未印刷独立的“摘要 / Abstract”标题；已依据题目、作者后的连续正文版面块保守推断摘要，请核对结束位置。"
                        .to_string(),
                ),
            });
        }
    }
    None
}

fn is_publication_metadata_line(value: &str) -> bool {
    let lower = value.to_lowercase();
    [
        "received ",
        "accepted ",
        "published ",
        "published online",
        "available online",
        "doi:",
        "https://doi.org",
        "e-mail",
        "email:",
        "licence and permissions",
        "license and permissions",
        "journal homepage",
        "contents lists available",
        "收稿",
        "录用",
        "修回",
        "出版",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn unlabeled_keyword_boundary_is_confident(collected: &[String], vertical_gap: f64) -> bool {
    let previous_ends_sentence = collected.last().is_some_and(|value| {
        value
            .trim_end()
            .chars()
            .last()
            .is_some_and(|character| matches!(character, '.' | '!' | '?' | '。' | '！' | '？'))
    });
    previous_ends_sentence || vertical_gap >= 6.0
}

fn looks_like_unlabeled_keyword_line(value: &str) -> bool {
    let cleaned = clean_paragraph(value);
    if cleaned.chars().count() > 260
        || cleaned.contains('.')
        || cleaned.contains('。')
        || cleaned.contains(':')
        || cleaned.contains('：')
    {
        return false;
    }
    let separators = cleaned.matches(',').count()
        + cleaned.matches('，').count()
        + cleaned.matches(';').count()
        + cleaned.matches('；').count();
    let parts = cleaned
        .split([',', '，', ';', '；'])
        .map(str::trim)
        .filter(|part| meaningful_char_count(part) >= 2)
        .collect::<Vec<_>>();
    separators >= 3 && parts.len() >= 4 && parts.iter().all(|part| part.chars().count() <= 55)
}

fn same_unlabeled_abstract_region(line: &LayoutLine, start: &LayoutLine, page_width: f64) -> bool {
    if page_width <= 0.0 {
        return true;
    }
    let start_left = start.x_min / page_width;
    let start_right = start.x_max / page_width;
    if start_left < 0.20 && start_right > 0.70 {
        line.x_min / page_width < 0.24 && line.x_max / page_width > 0.60
    } else if start_left >= 0.24 && start_right > 0.68 {
        line.x_min / page_width >= 0.24
    } else {
        line_in_abstract_column(line, start, page_width)
    }
}

fn is_standalone_abstract_anchor(line: &LayoutLine) -> bool {
    let compact = normalize_compare(&line.text);
    let is_exact = matches!(
        compact.as_str(),
        "abstract" | "structuredabstract" | "摘要" | "中文摘要" | "内容摘要"
    );
    if is_exact || line.text.chars().count() <= 36 {
        return true;
    }
    abstract_anchor_remainder(&line.text)
        .is_some_and(|remainder| meaningful_char_count(&remainder) >= 20)
}

fn line_in_abstract_column(line: &LayoutLine, anchor: &LayoutLine, page_width: f64) -> bool {
    if page_width <= 0.0 {
        return true;
    }
    let anchor_center = (anchor.x_min + anchor.x_max) / 2.0;
    let center_ratio = anchor_center / page_width;
    let left_ratio = anchor.x_min / page_width;
    let right_ratio = anchor.x_max / page_width;

    if left_ratio < 0.20 {
        line.x_min < page_width * 0.48
    } else if (0.28..0.42).contains(&left_ratio) && right_ratio <= 0.62 {
        line.x_min >= page_width * 0.28
    } else if center_ratio > 0.58 {
        line.x_max > page_width * 0.52
    } else {
        // Centered/full-width abstract headings are common in single-column
        // manuscripts and theses; do not invent a column boundary there.
        true
    }
}

fn looks_like_layout_metadata_heading(line: &str) -> bool {
    let compact = normalize_compare(line);
    [
        "articlehistory",
        "keywords",
        "contact",
        "publishedonline",
        "received",
        "accepted",
        "citation",
        "中图分类号",
        "文献标识码",
        "文章编号",
        "收稿日期",
        "修回日期",
        "作者简介",
    ]
    .iter()
    .any(|value| compact.starts_with(value))
}

fn join_layout_paragraph(lines: &[String]) -> String {
    let mut result = String::new();
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let next_starts_lowercase = line
            .chars()
            .next()
            .is_some_and(|character| character.is_lowercase());
        if (result.ends_with('-') || result.ends_with('\u{00ad}')) && next_starts_lowercase {
            result.pop();
            result.push_str(line);
        } else {
            if !result.is_empty() {
                result.push(' ');
            }
            result.push_str(line);
        }
    }
    clean_paragraph(&result)
}

fn choose_layout_title(lines: &[LayoutLine]) -> Option<LayoutTitle> {
    if lines.is_empty() {
        return None;
    }
    let mut heights: Vec<f64> = lines
        .iter()
        .map(|line| line.height)
        .filter(|value| *value > 0.0)
        .collect();
    heights.sort_by(f64::total_cmp);
    let median = heights.get(heights.len() / 2).copied().unwrap_or(0.0);
    let page_left = lines
        .iter()
        .map(|line| line.x_min)
        .fold(f64::INFINITY, f64::min);
    let page_right = lines
        .iter()
        .map(|line| line.x_max)
        .fold(f64::NEG_INFINITY, f64::max);
    let page_width = (page_right - page_left).max(1.0);
    let mut candidates = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| {
            line.y_min < 360.0
                && line.height >= median * 1.12
                && plausible_title(&line.text)
                // Author rows are often wide, larger than body text and located
                // in the same vertical band as the title. They must not compete
                // for the title score (Wiley/AFM first pages are an example).
                && !looks_like_multiple_authors(&line.text)
                && !looks_like_layout_title_noise(line, page_width)
        })
        .map(|(index, line)| {
            (
                index,
                line,
                layout_title_candidate_score(line, median, page_width),
            )
        })
        .collect::<Vec<_>>();
    candidates.sort_by(|left, right| {
        right
            .2
            .total_cmp(&left.2)
            .then_with(|| right.1.height.total_cmp(&left.1.height))
            .then_with(|| left.1.y_min.total_cmp(&right.1.y_min))
    });
    let (first_index, first, _) = candidates.first().copied()?;
    let mut selected = vec![first_index];
    for (index, line) in lines.iter().enumerate() {
        let vertical_distance = (line.y_min - first.y_min).abs();
        if index != first_index
            && vertical_distance < 70.0
            && (line.height - first.height).abs() <= first.height * 0.25
            && plausible_title(&line.text)
            && !looks_like_multiple_authors(&line.text)
            // The general name detector also matches short Title-Case fragments
            // like "Gyroscope-Inspired Triboelectric Three-Axis Acceleration".
            // Recover long, same-font title lines without absorbing a nearby
            // single-author byline such as "Alice Smith".
            && (!looks_like_author_line(&line.text)
                || (line.height >= first.height * 0.90
                    && line.text.chars().count() >= 32))
            && !looks_like_layout_title_noise(line, page_width)
        {
            selected.push(index);
        }
    }
    selected.sort_by(|left, right| lines[*left].y_min.total_cmp(&lines[*right].y_min));
    selected.dedup();

    let mut title_parts = Vec::new();
    let mut bottom_y = first.y_max;
    for index in selected {
        let line = &lines[index];
        if title_parts
            .iter()
            .any(|part: &String| normalize_compare(part) == normalize_compare(&line.text))
        {
            continue;
        }
        let current_length: usize = title_parts
            .iter()
            .map(|part: &String| part.chars().count())
            .sum();
        if current_length + line.text.chars().count() > 320 {
            break;
        }
        title_parts.push(line.text.clone());
        bottom_y = bottom_y.max(line.y_max);
    }
    let text = clean_title(&title_parts.join(" "));
    plausible_title(&text).then_some(LayoutTitle { text, bottom_y })
}

fn looks_like_layout_title_noise(line: &LayoutLine, _page_width: f64) -> bool {
    let cleaned = clean_paragraph(&line.text);
    let lower = cleaned.to_lowercase();
    let compact = normalize_compare(&cleaned);
    matches!(
        compact.as_str(),
        "article" | "paper" | "review" | "letter" | "communication" | "editorial"
    ) || lower.starts_with("https://doi.org/")
        || lower.starts_with("doi:")
        || looks_like_web_address(&cleaned)
        || is_publication_metadata_line(&cleaned)
}

fn layout_title_candidate_score(line: &LayoutLine, median: f64, page_width: f64) -> f64 {
    let length = line.text.chars().count();
    let width_ratio = ((line.x_max - line.x_min).max(0.0) / page_width).clamp(0.0, 1.0);
    let height_ratio = if median > 0.0 {
        (line.height / median).clamp(0.0, 4.0)
    } else {
        1.0
    };
    let position_bonus = if (130.0..=330.0).contains(&line.y_min) {
        2.2
    } else if line.y_min >= 90.0 {
        0.8
    } else {
        0.0
    };
    let length_bonus = if (28..=220).contains(&length) {
        1.2
    } else if length >= 16 {
        0.4
    } else {
        -0.8
    };
    height_ratio * 1.4 + width_ratio * 3.2 + position_bonus + length_bonus
}

fn extract_layout_authors(lines: &[LayoutLine], title: Option<&LayoutTitle>) -> Vec<String> {
    let Some(title) = title else {
        return Vec::new();
    };
    let mut ordered = lines
        .iter()
        .filter(|line| line.y_min > title.bottom_y && line.y_min - title.bottom_y <= 220.0)
        .collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        left.y_min
            .total_cmp(&right.y_min)
            .then_with(|| left.x_min.total_cmp(&right.x_min))
    });

    let mut candidates = Vec::new();
    for line in ordered.into_iter().take(20) {
        if looks_like_author_marker_only_line(&line.text) {
            continue;
        }
        if looks_like_affiliation(&line.text) || starts_section(&line.text) {
            if !candidates.is_empty() {
                break;
            }
            continue;
        }
        let authors = split_layout_author_line(line);
        if authors.is_empty() {
            if !candidates.is_empty() {
                break;
            }
            continue;
        }
        candidates.extend(authors);
        if candidates.len() >= 40 {
            break;
        }
    }
    unique_nonempty(candidates)
}

fn looks_like_author_marker_only_line(value: &str) -> bool {
    static MARKER_RE: OnceLock<Regex> = OnceLock::new();
    let cleaned = clean_paragraph(value);
    if cleaned.is_empty() {
        return true;
    }
    let regex = MARKER_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\s*(?:[,;]?\s*(?:[a-z]|\d+)(?:\s*,\s*(?:[a-z]|\d+))*(?:\s*,?\s*[*†‡]+)?|[*†‡,;]+)\s*$",
        )
        .expect("valid author marker-only regex")
    });
    regex.is_match(&cleaned)
}

fn split_layout_author_line(line: &LayoutLine) -> Vec<String> {
    if !looks_like_author_line(&line.text) {
        return Vec::new();
    }
    if !contains_cjk(&line.text) || line.words.len() < 2 {
        return split_authors(&line.text);
    }
    if line
        .text
        .chars()
        .any(|character| matches!(character, '，' | '、' | ';' | '；' | ','))
    {
        return split_authors(&line.text);
    }

    let words = line
        .words
        .iter()
        .filter_map(|word| {
            let text = clean_author_token(&word.text);
            (!text.is_empty()).then_some(LayoutWord {
                text,
                x_min: word.x_min,
                x_max: word.x_max,
            })
        })
        .collect::<Vec<_>>();
    if words.is_empty() {
        return Vec::new();
    }

    let gaps = words
        .windows(2)
        .map(|pair| (pair[1].x_min - pair[0].x_max).max(0.0))
        .collect::<Vec<_>>();
    let threshold = author_gap_threshold(&gaps);
    let mut groups = Vec::<String>::new();
    let mut current = words[0].text.clone();
    for (index, pair) in words.windows(2).enumerate() {
        let gap = gaps[index];
        let current_length = current.chars().count();
        let next_length = pair[1].text.chars().count();
        let should_join = gap <= threshold
            && is_cjk_token(&pair[0].text)
            && is_cjk_token(&pair[1].text)
            && current_length + next_length <= 3;
        if should_join {
            current.push_str(&pair[1].text);
        } else {
            groups.push(current);
            current = pair[1].text.clone();
        }
    }
    groups.push(current);

    let parsed = groups
        .into_iter()
        .flat_map(|group| split_chinese_author_segment(&group))
        .collect::<Vec<_>>();
    if parsed.iter().all(|author| plausible_author_name(author)) {
        unique_nonempty(parsed)
    } else {
        split_authors(&line.text)
    }
}

fn author_gap_threshold(gaps: &[f64]) -> f64 {
    let mut positive = gaps
        .iter()
        .copied()
        .filter(|gap| *gap > 0.05)
        .collect::<Vec<_>>();
    if positive.is_empty() {
        return 3.5;
    }
    positive.sort_by(f64::total_cmp);
    let mut best_threshold = positive[positive.len() / 2].max(2.0);
    let mut best_ratio = 1.0;
    for pair in positive.windows(2) {
        let ratio = pair[1] / pair[0].max(0.1);
        if ratio > best_ratio && ratio >= 1.8 {
            best_ratio = ratio;
            best_threshold = (pair[0] + pair[1]) / 2.0;
        }
    }
    best_threshold.clamp(2.0, 14.0)
}

fn extract_text_candidates(text: &str, layout_title: Option<&str>) -> TextCandidates {
    let lines = meaningful_lines(text);
    let title_index = locate_title_index(&lines, layout_title);
    // A text candidate must be extracted independently. Copying layout_title
    // here makes the same guess appear twice and inflates agreement confidence.
    let title = choose_text_title(&lines)
        .map(|(_, value)| value)
        .unwrap_or_default();
    let authors = extract_authors(
        &lines,
        title_index.or_else(|| locate_title_index(&lines, Some(&title))),
        &title,
    );
    let doi_candidate = extract_document_doi(text);
    let doi = doi_candidate
        .as_ref()
        .map(|candidate| candidate.0.clone())
        .unwrap_or_default();
    let doi_confidence = doi_candidate
        .as_ref()
        .map(|candidate| candidate.1)
        .unwrap_or(0.0);
    let doi_context = doi_candidate
        .as_ref()
        .map(|candidate| candidate.2.clone())
        .unwrap_or_default();
    let year_candidate = extract_publication_year(text, &doi);
    let year = year_candidate.as_ref().map(|candidate| candidate.year);
    let year_confidence = year_candidate
        .as_ref()
        .map(|candidate| candidate.confidence)
        .unwrap_or(0.0);
    let year_context = year_candidate
        .as_ref()
        .map(|candidate| format!("{}；{}", candidate.source, candidate.context))
        .unwrap_or_default();
    let mut journal = extract_journal(&lines, &doi);
    if journal.is_empty() && contains_thesis_marker(text) {
        journal = extract_granting_institution(&lines);
    }
    let abstract_text = extract_anchored_abstract(text);
    let keywords = extract_keywords(text);
    TextCandidates {
        title,
        authors,
        year,
        year_confidence,
        year_context,
        journal,
        doi,
        doi_confidence,
        doi_context,
        abstract_text,
        keywords,
    }
}

fn meaningful_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(clean_paragraph)
        .filter(|line| {
            line.chars()
                .filter(|character| !character.is_whitespace())
                .count()
                >= 2
        })
        .take(600)
        .collect()
}

fn choose_text_title(lines: &[String]) -> Option<(usize, String)> {
    let candidates = lines
        .iter()
        .enumerate()
        .take(35)
        .filter(|(_, line)| plausible_title(line))
        .map(|(index, line)| {
            let length = line.chars().count();
            let position_bonus = (35usize.saturating_sub(index)) as f64 / 35.0;
            let length_score = if (18..=180).contains(&length) {
                1.0
            } else {
                0.5
            };
            let author_penalty = if looks_like_author_line(line) {
                0.55
            } else {
                0.0
            };
            let score = position_bonus + length_score - author_penalty;
            (index, clean_title(line), score)
        })
        .max_by(|left, right| left.2.total_cmp(&right.2))?;
    Some((candidates.0, candidates.1))
}

fn locate_title_index(lines: &[String], title: Option<&str>) -> Option<usize> {
    let normalized_title = title.map(normalize_compare).unwrap_or_default();
    if normalized_title.is_empty() {
        return choose_text_title(lines).map(|candidate| candidate.0);
    }
    lines.iter().position(|line| {
        let normalized_line = normalize_compare(line);
        normalized_line == normalized_title
            || normalized_line.contains(&normalized_title)
            || normalized_title.contains(&normalized_line)
    })
}

fn extract_authors(lines: &[String], title_index: Option<usize>, title: &str) -> Vec<String> {
    let start = title_index.map(|value| value + 1).unwrap_or(1);
    let normalized_title = normalize_compare(title);
    let mut collected = Vec::new();
    let mut non_author_after_start = 0usize;

    for line in lines.iter().skip(start).take(18) {
        let normalized_line = normalize_compare(line);
        if !normalized_line.is_empty() && normalized_title.contains(&normalized_line) {
            continue;
        }
        if looks_like_affiliation(line) || starts_section(line) {
            if !collected.is_empty() {
                break;
            }
            continue;
        }
        if looks_like_author_line(line) {
            collected.push(line.clone());
            non_author_after_start = 0;
            if collected.len() >= 10 {
                break;
            }
        } else if !collected.is_empty() {
            non_author_after_start += 1;
            if non_author_after_start >= 2 {
                break;
            }
        }
    }

    split_authors(&collected.join("; "))
}

fn author_details_from_field(authors: &DetectedListField) -> DetectedAuthorField {
    DetectedAuthorField {
        value: authors
            .value
            .iter()
            .map(|name| LiteratureAuthor {
                name: name.clone(),
                email: String::new(),
                affiliation: String::new(),
                is_corresponding: false,
                marker: String::new(),
                confidence: authors.confidence,
                source: authors.source.clone(),
            })
            .collect(),
        confidence: authors.confidence,
        source: authors.source.clone(),
        warning: authors.warning.clone(),
    }
}

fn extract_publication_year(text: &str, doi: &str) -> Option<PublicationYearCandidate> {
    static YEAR_RE: OnceLock<Regex> = OnceLock::new();
    let year_re =
        YEAR_RE.get_or_init(|| Regex::new(r"\b(?:18|19|20)\d{2}\b").expect("valid year regex"));
    let lines = meaningful_lines(text);
    let mut scored = Vec::<PublicationYearCandidate>::new();
    let mut references_started = false;

    for (index, line) in lines.iter().enumerate().take(220) {
        let compact = normalize_compare(line);
        if matches!(
            compact.as_str(),
            "references" | "bibliography" | "参考文献" | "参考资料"
        ) {
            references_started = true;
            continue;
        }
        if references_started || is_non_publication_date_context(line) {
            continue;
        }
        for matched in year_re.find_iter(line) {
            let Ok(year) = matched.as_str().parse::<i64>() else {
                continue;
            };
            if !plausible_publication_year(year) {
                continue;
            }
            let mut score: f64 = 0.24;
            if index <= 30 {
                score += 0.16;
            }
            if contains_volume_issue_page_pattern(line, year) {
                score += 0.36;
            }
            if contains_article_number_year(line, year) {
                score += 0.30;
            }
            if contains_explicit_publication_context(line) {
                score += 0.26;
            }
            if !doi.is_empty() && line.to_lowercase().contains(&doi.to_lowercase()) {
                score += 0.08;
            }
            scored.push(PublicationYearCandidate {
                year,
                confidence: score.clamp(0.10, 0.92),
                source: "PDF 前几页出版年份证据".to_string(),
                context: truncate_context(line, 120),
            });
        }
    }

    let mut grouped = HashMap::<i64, Vec<PublicationYearCandidate>>::new();
    for candidate in scored {
        grouped.entry(candidate.year).or_default().push(candidate);
    }
    grouped
        .into_values()
        .filter_map(|candidates| {
            let mut best = candidates
                .iter()
                .max_by(|left, right| left.confidence.total_cmp(&right.confidence))?
                .clone();
            let corroboration = candidates
                .iter()
                .filter(|candidate| candidate.confidence >= 0.55)
                .count();
            best.confidence =
                (best.confidence + (corroboration.saturating_sub(1) as f64 * 0.05)).min(0.95);
            Some(best)
        })
        .max_by(|left, right| left.confidence.total_cmp(&right.confidence))
}

fn extract_journal(lines: &[String], doi: &str) -> String {
    let journal_regex = Regex::new(
        r"(?i)\b(journal of|international journal|transactions on|proceedings of|conference on|letters|review|学报|期刊|会议论文集|自然科学版)\b",
    )
    .expect("valid regex");
    if let Some(line) = lines.iter().take(45).find(|line| {
        journal_regex.is_match(line)
            && line.chars().count() <= 220
            && !line.to_lowercase().contains("references")
    }) {
        return clean_paragraph(line);
    }
    if !doi.is_empty() {
        let doi_lower = doi.to_lowercase();
        if let Some(index) = lines
            .iter()
            .position(|line| line.to_lowercase().contains(&doi_lower))
        {
            for line in lines[index.saturating_sub(3)..=index].iter() {
                if line.chars().count() >= 5 && line.chars().count() <= 180 && !line.contains('@') {
                    return clean_paragraph(line);
                }
            }
        }
    }
    String::new()
}

fn contains_thesis_marker(text: &str) -> bool {
    static ENGLISH_THESIS_RE: OnceLock<Regex> = OnceLock::new();
    let lower = text.to_lowercase();
    if [
        "硕士学位论文",
        "博士学位论文",
        "学位论文",
        "申请学位类别",
        "申请博士学位",
        "申请硕士学位",
        "答辩日期",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return true;
    }

    let regex = ENGLISH_THESIS_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:master(?:'s)?|doctoral|doctor(?:al)?|ph\.?d\.?)\s+(?:degree\s+)?(?:thesis|dissertation)\b|\ba\s+(?:thesis|dissertation)\s+submitted\b|\bsubmitted\s+in\s+partial\s+fulfillment\b|\bdegree\s+of\s+(?:master|doctor)\b",
        )
        .expect("valid thesis marker regex")
    });
    regex.is_match(text)
}

fn extract_granting_institution(lines: &[String]) -> String {
    lines
        .iter()
        .take(60)
        .find(|line| {
            let lower = line.to_lowercase();
            (lower.contains("university")
                || lower.contains("institute of technology")
                || line.contains("大学")
                || line.contains("科学院"))
                && line.chars().count() <= 160
                && !line.contains('@')
        })
        .map(|line| clean_paragraph(line))
        .unwrap_or_default()
}

fn extract_anchored_abstract(text: &str) -> String {
    let lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(700)
        .collect::<Vec<_>>();

    for (index, line) in lines.iter().enumerate() {
        let Some(inline) = abstract_anchor_remainder(line) else {
            continue;
        };
        if looks_like_contents_entry(line) {
            continue;
        }

        let two_column_layout = normalize_compare(line).starts_with("articleinfoabstract");
        let mut collected = Vec::new();
        if !inline.is_empty() {
            collected.push(inline);
        }

        for raw_candidate in lines.iter().skip(index + 1).take(140) {
            let mut candidate = (*raw_candidate).to_string();

            if two_column_layout {
                if let Some((left, right)) = split_wide_columns(raw_candidate) {
                    if starts_major_section(&left) {
                        break;
                    }
                    if !right.is_empty() {
                        candidate = right;
                    } else if abstract_end_anchor(&left)
                        || looks_like_layout_metadata_heading(&left)
                    {
                        continue;
                    }
                } else if starts_major_section(raw_candidate) {
                    break;
                } else if abstract_end_anchor(raw_candidate) {
                    // A left-column ARTICLE INFO/Keywords row without a right
                    // fragment is not the abstract boundary in pdftotext -layout.
                    continue;
                }
            } else if abstract_end_anchor(raw_candidate) {
                break;
            }

            if looks_like_page_header_or_footer(&candidate) {
                continue;
            }
            if starts_major_section(&candidate) && meaningful_char_count(&collected.join(" ")) >= 80
            {
                break;
            }
            if abstract_anchor_remainder(&candidate).is_some() && !collected.is_empty() {
                break;
            }
            if !candidate.trim().is_empty() {
                collected.push(candidate);
            }
            if meaningful_char_count(&collected.join(" ")) > 7000 {
                break;
            }
        }

        let value = clean_paragraph(&collected.join(" "));
        if plausible_abstract(&value) {
            return value;
        }
    }

    String::new()
}

fn split_wide_columns(line: &str) -> Option<(String, String)> {
    static WIDE_SPACE_RE: OnceLock<Regex> = OnceLock::new();
    let regex =
        WIDE_SPACE_RE.get_or_init(|| Regex::new(r"[ \t]{4,}").expect("valid wide-space regex"));
    let matched = regex.find(line)?;
    let left = clean_paragraph(&line[..matched.start()]);
    let right = clean_paragraph(&line[matched.end()..]);
    if left.is_empty() && right.is_empty() {
        None
    } else {
        Some((left, right))
    }
}

fn abstract_anchor_remainder(line: &str) -> Option<String> {
    static ENGLISH_ABSTRACT_RE: OnceLock<Regex> = OnceLock::new();
    static CHINESE_ABSTRACT_RE: OnceLock<Regex> = OnceLock::new();
    let english = ENGLISH_ABSTRACT_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^[ \t]*(?:(?:a[ \t]*r[ \t]*t[ \t]*i[ \t]*c[ \t]*l[ \t]*e[ \t]*i[ \t]*n[ \t]*f[ \t]*o)[ \t]+)?(?:s[ \t]*t[ \t]*r[ \t]*u[ \t]*c[ \t]*t[ \t]*u[ \t]*r[ \t]*e[ \t]*d[ \t]*a[ \t]*b[ \t]*s[ \t]*t[ \t]*r[ \t]*a[ \t]*c[ \t]*t|a[ \t]*b[ \t]*s[ \t]*t[ \t]*r[ \t]*a[ \t]*c[ \t]*t)[ \t]*(?:[:：.\-–—][ \t]*)?(.*)$",
        )
        .expect("valid abstract anchor regex")
    });
    let chinese = CHINESE_ABSTRACT_RE.get_or_init(|| {
        Regex::new(r"^\s*(?:中文摘要|内容摘要|摘\s*要)\s*(?:[:：.\-–—]\s*)?(.*)$")
            .expect("valid Chinese abstract anchor regex")
    });
    let compact = normalize_compare(line);
    if compact.starts_with("graphicalabstract")
        || compact.starts_with("abstracting")
        || compact.starts_with("abstractedby")
    {
        return None;
    }
    english
        .captures(line)
        .or_else(|| chinese.captures(line))
        .and_then(|capture| capture.get(1))
        .map(|value| clean_paragraph(value.as_str()))
}

fn abstract_end_anchor(line: &str) -> bool {
    let compact = normalize_compare(line);
    if compact.is_empty() {
        return false;
    }
    [
        "keywords",
        "keyword",
        "key words",
        "indexterms",
        "关键词",
        "关键字",
        "中图分类号",
    ]
    .iter()
    .any(|value| compact.starts_with(&normalize_compare(value)))
        || starts_major_section(line)
}

fn starts_major_section(line: &str) -> bool {
    static NUMBERED_SECTION_RE: OnceLock<Regex> = OnceLock::new();
    let numbered = NUMBERED_SECTION_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^\s*(?:(?:\d+(?:\.\d+)*|[ivxlcdm]+)[.)、:]?\s*)?(?:introduction|引言|绪论)\s*$|^\s*第\s*[一二三四五六七八九十0-9]+\s*章\s*(?:引言|绪论)\s*$",
        )
        .expect("valid section regex")
    });
    numbered.is_match(line.trim())
}

fn looks_like_contents_entry(line: &str) -> bool {
    static CONTENTS_ENTRY_RE: OnceLock<Regex> = OnceLock::new();
    let regex = CONTENTS_ENTRY_RE
        .get_or_init(|| Regex::new(r"\.{4,}\s*[ivx\d]+\s*$").expect("valid contents regex"));
    let compact = line.replace(' ', "");
    compact.contains("……")
        || compact.contains("......")
        || compact.contains("····")
        || regex.is_match(line)
}

fn looks_like_page_header_or_footer(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.chars().all(|character| character.is_ascii_digit()) {
        return true;
    }
    let lower = trimmed.to_lowercase();
    lower.starts_with("doi:")
        || lower.starts_with("https://doi.org/")
        || lower.starts_with("©")
        || lower.contains("all rights reserved")
}

fn plausible_abstract(value: &str) -> bool {
    let cleaned = clean_paragraph(value);
    let length = meaningful_char_count(&cleaned);
    let minimum_length = if contains_cjk(&cleaned) { 30 } else { 60 };
    if !(minimum_length..=8000).contains(&length) {
        return false;
    }
    let lower = cleaned.to_lowercase();
    if lower.starts_with("doi:")
        || lower.starts_with("https://doi.org/")
        || lower.starts_with("journal of ")
        || lower.starts_with("published by ")
        || lower.contains("all rights reserved")
    {
        return false;
    }
    let sentence_signals = cleaned
        .chars()
        .filter(|character| matches!(character, '.' | '。' | ';' | '；' | ':' | '：'))
        .count();
    sentence_signals > 0 || length >= 160
}

fn extract_keywords(text: &str) -> Vec<String> {
    let lines = text.lines().take(700).collect::<Vec<_>>();
    for (index, raw_line) in lines.iter().enumerate() {
        let left = split_wide_columns(raw_line)
            .map(|parts| parts.0)
            .unwrap_or_else(|| clean_paragraph(raw_line));
        let Some(inline) = keyword_anchor_remainder(&left) else {
            continue;
        };
        let mut values = Vec::new();
        if !inline.is_empty() {
            values.push(inline);
        }
        for raw_candidate in lines.iter().skip(index + 1).take(16) {
            let candidate = match split_wide_columns(raw_candidate) {
                Some((left, _)) => left,
                None => clean_paragraph(raw_candidate),
            };
            if candidate.is_empty()
                || abstract_anchor_remainder(&candidate).is_some()
                || starts_major_section(&candidate)
                || looks_like_layout_metadata_heading(&candidate)
                || is_publication_metadata_line(&candidate)
            {
                break;
            }
            if meaningful_char_count(&candidate) > 80 {
                break;
            }
            values.push(candidate);
        }
        let combined = if is_index_terms_anchor(&left) {
            values.join(" ")
        } else {
            values.join("; ")
        };
        let keywords = split_keywords(&combined);
        if !keywords.is_empty() {
            return keywords;
        }
    }
    Vec::new()
}

fn extract_document_doi(text: &str) -> Option<(String, f64, String)> {
    static DOI_RE: OnceLock<Regex> = OnceLock::new();
    static NUMBERED_REFERENCE_RE: OnceLock<Regex> = OnceLock::new();
    let doi_re = DOI_RE.get_or_init(|| {
        Regex::new(r"(?i)\b10\.\d{4,9}/[-._;()/:A-Z0-9]+\b").expect("valid DOI regex")
    });
    let reference_re = NUMBERED_REFERENCE_RE.get_or_init(|| {
        Regex::new(r"^\s*(?:\[\d{1,3}\]|\d{1,3}[.)])\s+").expect("valid reference-line regex")
    });

    let lines = text.lines().take(500).collect::<Vec<_>>();
    let mut references_started = false;
    let mut candidates = HashMap::<String, Vec<(f64, String)>>::new();

    for (index, raw_line) in lines.iter().enumerate() {
        let line = clean_paragraph(raw_line);
        let compact = normalize_compare(&line);
        if matches!(
            compact.as_str(),
            "references" | "bibliography" | "参考文献" | "参考资料"
        ) {
            references_started = true;
            continue;
        }
        for matched in doi_re.find_iter(&line) {
            let doi = normalize_doi(matched.as_str());
            if doi.is_empty() {
                continue;
            }
            let lower = line.to_lowercase();
            let mut confidence: f64 = 0.42;
            if index <= 45 {
                confidence += 0.18;
            }
            if index <= 20 {
                confidence += 0.08;
            }
            if lower.contains("doi:") || lower.contains("doi.org/") {
                confidence += 0.20;
            }
            if lower.contains("citation") || lower.contains("cite this") {
                confidence += 0.10;
            }
            if references_started || reference_re.is_match(&line) {
                confidence -= 0.40;
            }
            if line.chars().count() > 260 {
                confidence -= 0.08;
            }
            candidates
                .entry(doi)
                .or_default()
                .push((confidence.clamp(0.05, 0.96), truncate_context(&line, 140)));
        }
    }

    candidates
        .into_iter()
        .map(|(doi, observations)| {
            let mut best = observations
                .iter()
                .max_by(|left, right| left.0.total_cmp(&right.0))
                .cloned()
                .unwrap_or((0.0, String::new()));
            if observations.len() >= 2 && best.0 >= 0.60 {
                best.0 = (best.0 + 0.04).min(0.98);
            }
            (doi, best.0, format!("PDF DOI 位置证据；{}", best.1))
        })
        .max_by(|left, right| left.1.total_cmp(&right.1))
        .filter(|candidate| candidate.1 >= 0.45)
}

fn extract_doi(text: &str) -> Option<String> {
    static DOI_RE: OnceLock<Regex> = OnceLock::new();
    let regex = DOI_RE.get_or_init(|| {
        Regex::new(r"(?i)\b10\.\d{4,9}/[-._;()/:A-Z0-9]+\b").expect("valid DOI regex")
    });
    regex
        .find(text)
        .map(|value| normalize_doi(value.as_str()))
        .filter(|value| !value.is_empty())
}

fn extract_year(text: &str) -> Option<i64> {
    static YEAR_RE: OnceLock<Regex> = OnceLock::new();
    let regex =
        YEAR_RE.get_or_init(|| Regex::new(r"\b((?:1[5-9]|20)\d{2})\b").expect("valid regex"));
    regex
        .captures(text)
        .and_then(|capture| capture.get(1))
        .and_then(|value| value.as_str().parse::<i64>().ok())
        .filter(|year| plausible_publication_year(*year))
}

fn parse_filename_candidates(source: &Path) -> TextCandidates {
    let stem = source
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("Untitled");
    let parts: Vec<&str> = stem
        .split(['-', '_'])
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect();
    let year_index = parts.iter().position(|part| extract_year(part).is_some());
    let year = year_index.and_then(|index| extract_year(parts[index]));

    let authors = year_index
        .filter(|index| *index > 0)
        .map(|index| split_authors(&parts[..index].join(" ")))
        .filter(|values| !values.is_empty())
        .or_else(|| (parts.len() >= 2 && year_index == Some(0)).then(|| split_authors(parts[1])))
        .unwrap_or_default();

    let title = match year_index {
        Some(0) if parts.len() >= 3 => parts[2..].join(" "),
        Some(index) if index + 1 < parts.len() => parts[index + 1..].join(" "),
        _ => stem.replace(['_', '-'], " "),
    };
    TextCandidates {
        title: clean_title(&title),
        authors,
        year,
        ..TextCandidates::default()
    }
}

fn detect_document_type(text: &str, journal: &str, source: &Path) -> String {
    let combined = format!(
        "{} {} {}",
        text.to_lowercase(),
        journal.to_lowercase(),
        source
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_lowercase()
    );
    if contains_thesis_marker(&combined) {
        "thesis".to_string()
    } else if [
        "conference",
        "proceedings",
        "会议论文",
        "会议论文集",
        "symposium",
    ]
    .iter()
    .any(|needle| combined.contains(needle))
    {
        "conference".to_string()
    } else if ["arxiv", "biorxiv", "medrxiv", "preprint"]
        .iter()
        .any(|needle| combined.contains(needle))
    {
        "preprint".to_string()
    } else {
        "article".to_string()
    }
}

fn looks_like_web_address(value: &str) -> bool {
    let lower = value.trim().to_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("www.")
        || lower.contains("://")
        || Regex::new(r"(?i)\b[a-z0-9.-]+\.(?:com|org|net|edu|gov|cn)(?:/|\b)")
            .is_ok_and(|regex| regex.is_match(&lower))
}

fn looks_like_production_metadata_title(value: &str) -> bool {
    static RANGE_RE: OnceLock<Regex> = OnceLock::new();
    static JOB_RE: OnceLock<Regex> = OnceLock::new();
    let cleaned = clean_paragraph(value);
    let lower = cleaned.to_lowercase();
    if lower.is_empty() {
        return true;
    }
    if [
        "crossmark",
        "microsoft word",
        "adobe indesign",
        "adobe illustrator",
        "untitled",
        "main document",
        "manuscript proof",
        "author proof",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return true;
    }
    if [
        ".eps", ".ai", ".svg", ".jpg", ".jpeg", ".png", ".tif", ".tiff", ".indd", ".doc", ".docx",
        ".tex",
    ]
    .iter()
    .any(|extension| lower.ends_with(extension))
    {
        return true;
    }
    let range = RANGE_RE
        .get_or_init(|| Regex::new(r"\b\d+\s*\.\.\s*\d+\b").expect("valid page-range regex"));
    if range.is_match(&lower) {
        return true;
    }
    let job = JOB_RE.get_or_init(|| {
        Regex::new(r"(?i)^[a-z]{2,12}[-_]\d{2,4}[-_][a-z0-9-]+(?:\s+\d+.*)?$")
            .expect("valid production-job regex")
    });
    job.is_match(&cleaned)
}

fn plausible_title(value: &str) -> bool {
    let value = value.trim();
    let length = value.chars().count();
    if !(8..=320).contains(&length) {
        return false;
    }
    let lower = value.to_lowercase();
    let rejected = [
        "abstract",
        "keywords",
        "doi:",
        "http://",
        "https://",
        "received",
        "accepted",
        "published",
        "摘要",
        "关键词",
        "作者简介",
        "中图分类号",
        "基金项目",
    ];
    !rejected.iter().any(|needle| lower.starts_with(needle))
        && !looks_like_affiliation(value)
        && value
            .chars()
            .filter(|character| character.is_alphabetic())
            .count()
            >= 4
}

fn looks_like_author_line(value: &str) -> bool {
    let value = clean_author(value);
    let lower = value.to_lowercase();
    if value.contains('@')
        || lower.contains("university")
        || lower.contains("institute")
        || lower.contains("laboratory")
        || lower.contains("department")
        || value.contains("大学")
        || value.contains("学院")
        || value.contains("研究所")
        || value.contains("实验室")
    {
        return false;
    }
    let length = value.chars().count();
    if !(2..=220).contains(&length) {
        return false;
    }

    let separators = [",", ";", "，", "；", "、", " and ", " & "];
    if separators.iter().any(|separator| value.contains(separator)) {
        return split_authors(&value).len() >= 2;
    }

    let cjk_chars = value
        .chars()
        .filter(|character| matches!(*character as u32, 0x4E00..=0x9FFF))
        .count();
    if cjk_chars > 0 {
        let tokens = value.split_whitespace().count();
        return cjk_chars <= 12 && (tokens <= 8 || value.chars().any(char::is_whitespace));
    }

    let title_words = [
        "analysis",
        "approach",
        "based",
        "classification",
        "design",
        "detection",
        "effect",
        "learning",
        "method",
        "methods",
        "model",
        "models",
        "recognition",
        "review",
        "sensor",
        "sensors",
        "study",
        "system",
        "systems",
        "using",
    ];
    if title_words.iter().any(|word| {
        lower
            .split_whitespace()
            .any(|item| item.trim_matches(|character: char| !character.is_alphabetic()) == *word)
    }) {
        return false;
    }

    let words = value
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|character: char| !character.is_alphabetic() && character != '-')
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    (2..=5).contains(&words.len())
        && words.iter().all(|word| {
            let mut characters = word.chars();
            characters.next().is_some_and(char::is_uppercase)
                || matches!(
                    word.to_lowercase().as_str(),
                    "de" | "da" | "del" | "der" | "di" | "van" | "von"
                )
        })
}

fn looks_like_multiple_authors(value: &str) -> bool {
    if !value
        .chars()
        .any(|character| matches!(character, ',' | ';' | '，' | '；' | '、'))
        || !looks_like_author_line(value)
    {
        return false;
    }
    let authors = split_authors(value);
    authors.len() >= 3
        && authors
            .iter()
            .all(|author| contains_cjk(author) || author.split_whitespace().count() >= 2)
}

fn looks_like_affiliation(value: &str) -> bool {
    let lower = value.to_lowercase();
    [
        "university",
        "université",
        "universidad",
        "universität",
        "institute",
        "institut",
        "department",
        "departamento",
        "laboratory",
        "laboratoire",
        "laboratorio",
        "college",
        "faculty",
        "facultad",
        "faculdade",
        "school of",
        "academy",
        "centre national",
        "center for",
        "cnrs",
        "corresponding author",
        "大学",
        "学院",
        "研究所",
        "实验室",
        "通信作者",
        "基金项目",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
        || value.contains('@')
}

fn starts_section(value: &str) -> bool {
    let lower = value.trim().to_lowercase();
    [
        "abstract",
        "摘要",
        "摘 要",
        "keywords",
        "key words",
        "关键词",
        "关 键 词",
        "introduction",
        "1 introduction",
        "1. introduction",
        "引言",
        "绪论",
    ]
    .iter()
    .any(|prefix| lower == *prefix || lower.starts_with(prefix))
}

fn split_authors(value: &str) -> Vec<String> {
    let normalized = value
        .replace(" and ", ";")
        .replace(" AND ", ";")
        .replace('&', ";")
        .replace(['；', '、', '\n', '\r'], ";");

    let mut authors = Vec::new();
    for segment in normalized
        .split(';')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
    {
        let cleaned_segment = clean_author(segment);
        if cleaned_segment.is_empty() {
            continue;
        }
        if contains_cjk(&cleaned_segment) {
            for part in cleaned_segment
                .split(['，', ','])
                .map(str::trim)
                .filter(|part| !part.is_empty())
            {
                authors.extend(split_chinese_author_segment(part));
            }
            continue;
        }

        let comma_parts = cleaned_segment
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        let should_split_commas = comma_parts.len() >= 3
            || (comma_parts.len() == 2
                && comma_parts
                    .iter()
                    .any(|part| part.split_whitespace().count() >= 2));
        if should_split_commas {
            for part in comma_parts {
                let author = clean_author(part);
                if plausible_author_name(&author) {
                    authors.push(author);
                }
            }
        } else {
            let author = clean_author(&cleaned_segment);
            if plausible_author_name(&author) {
                authors.push(author);
            }
        }
    }
    unique_nonempty(authors)
}

fn split_chinese_author_segment(value: &str) -> Vec<String> {
    let cleaned = clean_author_token(value);
    if cleaned.is_empty() {
        return Vec::new();
    }
    let tokens = cleaned
        .split_whitespace()
        .map(clean_author_token)
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    if tokens.len() <= 1 {
        let compact = cleaned.replace(' ', "");
        return if plausible_author_name(&compact) {
            vec![compact]
        } else {
            Vec::new()
        };
    }

    let mut result = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        let token_len = token.chars().count();
        if token_len == 1 && index + 1 < tokens.len() && tokens[index + 1].chars().count() == 1 {
            let combined = format!("{}{}", token, tokens[index + 1]);
            if plausible_author_name(&combined) {
                result.push(combined);
                index += 2;
                continue;
            }
        }
        if plausible_author_name(token) {
            result.push(token.clone());
        }
        index += 1;
    }
    result
}

fn clean_author_token(value: &str) -> String {
    clean_author(value)
        .trim_matches(|character: char| {
            matches!(
                character,
                ',' | '，' | ';' | '；' | '、' | '(' | ')' | '（' | '）' | '[' | ']' | '【' | '】'
            )
        })
        .trim()
        .to_string()
}

fn is_cjk_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|character| matches!(character as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF))
}

fn plausible_author_name(value: &str) -> bool {
    let value = clean_author_token(value);
    if value.is_empty()
        || looks_like_affiliation(&value)
        || starts_section(&value)
        || looks_like_bibliographic_noise(&value)
    {
        return false;
    }
    if value
        .chars()
        .any(|character| character.is_ascii_digit() || character == '@')
    {
        return false;
    }
    if contains_cjk(&value) {
        let compact = value.replace(' ', "");
        return (2..=4).contains(&compact.chars().count())
            && is_cjk_token(&compact)
            && ![
                "摘要",
                "关键词",
                "作者简介",
                "基金项目",
                "文章编号",
                "文献标识",
            ]
            .contains(&compact.as_str());
    }

    let words = value
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|character: char| {
                !character.is_alphabetic() && character != '-' && character != '\''
            })
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    if !(1..=10).contains(&words.len()) {
        return false;
    }
    let lower_particles = [
        "al", "bin", "da", "de", "del", "den", "der", "di", "dos", "du", "la", "le", "van", "von",
        "y",
    ];
    let common_non_names = [
        "article",
        "research",
        "specimens",
        "morphological",
        "anatomical",
        "journal",
        "letters",
        "study",
        "method",
        "methods",
        "using",
        "based",
        "analysis",
        "abstract",
        "keywords",
    ];
    if words
        .iter()
        .any(|word| common_non_names.contains(&word.to_lowercase().as_str()))
    {
        return false;
    }
    let mut significant_name_tokens = 0usize;
    for word in &words {
        let lower = word.to_lowercase();
        if lower_particles.contains(&lower.as_str()) {
            continue;
        }
        let starts_like_name = word
            .chars()
            .next()
            .is_some_and(|character| character.is_uppercase())
            || word
                .chars()
                .all(|character| !character.is_alphabetic() || character.is_uppercase());
        if !starts_like_name {
            return false;
        }
        significant_name_tokens += 1;
    }
    significant_name_tokens >= 1
}

fn split_keywords(value: &str) -> Vec<String> {
    unique_nonempty(
        value
            .split([',', '，', ';', '；', '、', '|'])
            .map(clean_metadata_value)
            .filter(|item| !item.is_empty())
            .collect(),
    )
}

fn clean_author(value: &str) -> String {
    static PREFIX_RE: OnceLock<Regex> = OnceLock::new();
    static SUFFIX_RE: OnceLock<Regex> = OnceLock::new();
    let prefix = PREFIX_RE.get_or_init(|| {
        Regex::new(r"^\s*(?:[\*†‡]+\s*)?(?:[a-z](?:\s*,\s*[a-z])*)\s+([A-Z])")
            .expect("valid author affiliation-prefix regex")
    });
    let suffix = SUFFIX_RE.get_or_init(|| {
        Regex::new(
            r"(?:\s+(?:[a-z](?:\s*,\s*[a-z])*|\d+(?:\s*,\s*\d+)*)(?:\s*,?\s*[\*†‡]+)?|\s*[,;]?\s*[\*†‡]+)\s*$",
        )
        .expect("valid author affiliation-marker regex")
    });
    let without_prefix = prefix.replace(value.trim(), "$1");
    let without_suffix = suffix.replace_all(&without_prefix, "");
    // A comma-separated Wiley byline can contain ",* Next Author".
    // Remove the unattached correspondence marker, not the name that follows.
    let without_leading_markers = without_suffix.trim_start_matches(['*', '†', '‡']).trim();
    clean_metadata_value(without_leading_markers)
}

fn clean_title(value: &str) -> String {
    static SLASH_SPACE_RE: OnceLock<Regex> = OnceLock::new();
    let cleaned = clean_paragraph(value);
    let regex = SLASH_SPACE_RE.get_or_init(|| Regex::new(r"\s*/\s*").expect("valid regex"));
    regex
        .replace_all(&cleaned, "/")
        .trim_matches(|character: char| {
            character == '“'
                || character == '”'
                || character == '"'
                || character == '\''
                || character == '《'
                || character == '》'
        })
        .trim()
        .to_string()
}

fn clean_metadata_value(value: &str) -> String {
    let value = clean_paragraph(value);
    let lower = value.to_lowercase();
    if [
        "untitled",
        "unknown",
        "none",
        "microsoft word",
        "adobe indesign",
    ]
    .iter()
    .any(|placeholder| lower == *placeholder || lower.starts_with(&format!("{placeholder} - ")))
    {
        String::new()
    } else {
        value
    }
}

fn clean_paragraph(value: &str) -> String {
    static SPACE_RE: OnceLock<Regex> = OnceLock::new();
    let regex = SPACE_RE.get_or_init(|| Regex::new(r"[\t\r\n ]+").expect("valid regex"));
    regex.replace_all(value.trim(), " ").trim().to_string()
}

fn normalize_extracted_text(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
}

fn normalize_compare(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|character| character.is_alphanumeric())
        .collect()
}

fn normalize_doi(value: &str) -> String {
    value
        .trim()
        .trim_start_matches("https://doi.org/")
        .trim_start_matches("http://doi.org/")
        .trim_start_matches("doi:")
        .trim_start_matches("DOI:")
        .trim_end_matches(|character: char| ".,;:)]}".contains(character))
        .to_string()
}

fn contains_cjk(value: &str) -> bool {
    value
        .chars()
        .any(|character| matches!(character as u32, 0x4E00..=0x9FFF))
}

fn split_analysis_pages(text: &str, page_count: i64) -> Vec<String> {
    let count = analysis_last_page(page_count) as usize;
    let mut pages = text
        .split('\x0C')
        .take(count)
        .map(normalize_extracted_text)
        .collect::<Vec<_>>();
    pages.resize(count, String::new());
    pages
}

fn recognition_ocr_pages(pages: &[String], page_count: i64) -> Vec<i64> {
    (1..=page_count.clamp(1, MAX_OCR_PAGES as i64))
        .filter(|number| {
            let text = pages
                .get(*number as usize - 1)
                .map(String::as_str)
                .unwrap_or("");
            meaningful_char_count(text) < 80 || text_layer_quality(text) < 0.46
        })
        .collect()
}

fn prefer_extracted_text(current: &str, candidate: &str) -> bool {
    let current_count = meaningful_char_count(current);
    let candidate_count = meaningful_char_count(candidate);
    let current_quality = text_layer_quality(current);
    let candidate_quality = text_layer_quality(candidate);
    candidate_count > 0
        && candidate_quality >= 0.28
        && (current_count < 30
            || candidate_quality > current_quality + 0.06
            || (candidate_quality + 0.04 >= current_quality && candidate_count > current_count))
}

fn parse_ocr_layout(tsv: &str, page_number: usize) -> LayoutPage {
    // Import OCR is rendered at 300 dpi. Keep the same point units as Poppler
    // so both sources pass through the existing title/author/abstract resolver.
    let point_scale = 72.0 / 300.0;
    let mut page = LayoutPage {
        page_number,
        ..LayoutPage::default()
    };
    let mut lines = HashMap::<(i64, i64, i64), LayoutLine>::new();
    for row in tsv.lines() {
        let columns = row.splitn(12, '\t').collect::<Vec<_>>();
        if columns.len() < 12 {
            continue;
        }
        let number = |index: usize| columns[index].parse::<f64>().unwrap_or_default();
        let level = columns[0].parse::<i64>().unwrap_or_default();
        if level == 1 {
            page.width = number(8) * point_scale;
            page.height = number(9) * point_scale;
            continue;
        }
        if level != 5
            || number(10) < MIN_OCR_WORD_CONFIDENCE
            || columns[11].trim().is_empty()
            || number(8) <= 0.0
            || number(9) <= 0.0
        {
            continue;
        }
        let key = (
            columns[2].parse().unwrap_or_default(),
            columns[3].parse().unwrap_or_default(),
            columns[4].parse().unwrap_or_default(),
        );
        let x_min = number(6) * point_scale;
        let x_max = (number(6) + number(8)) * point_scale;
        let y_min = number(7) * point_scale;
        let y_max = (number(7) + number(9)) * point_scale;
        let line = lines.entry(key).or_insert_with(|| LayoutLine {
            x_min,
            x_max,
            y_min,
            y_max,
            ..LayoutLine::default()
        });
        line.x_min = line.x_min.min(x_min);
        line.x_max = line.x_max.max(x_max);
        line.y_min = line.y_min.min(y_min);
        line.y_max = line.y_max.max(y_max);
        let text = columns[11].trim().to_string();
        if line
            .words
            .last()
            .is_some_and(|previous| ocr_words_need_space(&previous.text, &text))
        {
            line.text.push(' ');
        }
        line.text.push_str(&text);
        line.words.push(LayoutWord { text, x_min, x_max });
        line.height = line.y_max - line.y_min;
    }
    page.lines = lines.into_values().collect();
    page.lines.sort_by(|left, right| {
        left.y_min
            .total_cmp(&right.y_min)
            .then_with(|| left.x_min.total_cmp(&right.x_min))
    });
    page
}

fn meaningful_char_count(value: &str) -> usize {
    value
        .chars()
        .filter(|character| {
            character.is_alphanumeric() || matches!(*character as u32, 0x4E00..=0x9FFF)
        })
        .count()
}

fn text_layer_quality(value: &str) -> f64 {
    let total = value.chars().count();
    if total == 0 {
        return 0.0;
    }
    let meaningful = meaningful_char_count(value);
    let replacement = value
        .chars()
        .filter(|character| matches!(*character, '\u{FFFD}' | '\u{0000}'))
        .count();
    let visible_ratio = meaningful as f64 / total as f64;
    let replacement_penalty = replacement as f64 / total as f64;
    let line_count = value.lines().filter(|line| !line.trim().is_empty()).count();
    let line_bonus = if line_count >= 8 {
        0.12
    } else {
        line_count as f64 * 0.012
    };
    let length_bonus = if meaningful >= 600 {
        0.20
    } else {
        meaningful as f64 / 3000.0
    };
    (visible_ratio * 0.72 + line_bonus + length_bonus - replacement_penalty * 2.5).clamp(0.0, 1.0)
}

fn unique_nonempty(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::<String>::new();
    values
        .into_iter()
        .map(|value| clean_metadata_value(&value))
        .filter(|value| !value.is_empty())
        .filter(|value| seen.insert(value.to_lowercase()))
        .collect()
}

fn candidate(value: &str, confidence: f64, source: &str) -> (String, f64, String) {
    (clean_metadata_value(value), confidence, source.to_string())
}

fn list_candidate(value: &[String], confidence: f64, source: &str) -> (Vec<String>, f64, String) {
    (
        unique_nonempty(value.to_vec()),
        confidence,
        source.to_string(),
    )
}

fn author_candidate(
    value: &[String],
    confidence: f64,
    source: &str,
    title: &str,
    journal: &str,
) -> (Vec<String>, f64, String) {
    let authors = unique_nonempty(
        value
            .iter()
            .flat_map(|item| split_authors(item))
            .filter(|item| plausible_author_name(item))
            .filter(|item| !author_conflicts_with_document_fields(item, title, journal))
            .filter(|item| !looks_like_bibliographic_noise(item))
            .collect(),
    );
    (authors, confidence, source.to_string())
}

fn author_conflicts_with_document_fields(author: &str, title: &str, journal: &str) -> bool {
    let author_normalized = normalize_compare(author);
    if author_normalized.is_empty() {
        return true;
    }
    let title_normalized = normalize_compare(title);
    let journal_normalized = normalize_compare(journal);
    let minimum_overlap_length = if contains_cjk(author) { 3 } else { 8 };
    (author_normalized.chars().count() >= minimum_overlap_length
        && !title_normalized.is_empty()
        && title_normalized.contains(&author_normalized))
        || (!journal_normalized.is_empty()
            && (journal_normalized == author_normalized
                || (author_normalized.chars().count() >= minimum_overlap_length
                    && journal_normalized.contains(&author_normalized))))
}

fn looks_like_bibliographic_noise(value: &str) -> bool {
    let lower = value.to_lowercase();
    [
        "to cite this article",
        "to link to this article",
        "published online",
        "article views",
        "journal homepage",
        "full terms",
        "abstract",
        "keywords",
        "doi",
        "volume",
        "issue",
        "作者简介",
        "文章编号",
        "中图分类号",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn choose_author_field(
    candidates: Vec<(Vec<String>, f64, String)>,
    low_confidence_warning: &str,
) -> DetectedListField {
    let usable = candidates
        .into_iter()
        .filter(|candidate| !candidate.0.is_empty())
        .collect::<Vec<_>>();
    let selected_index = usable
        .iter()
        .enumerate()
        .max_by(|left, right| {
            let left_score = author_candidate_score(&left.1 .0, left.1 .1, &left.1 .2);
            let right_score = author_candidate_score(&right.1 .0, right.1 .1, &right.1 .2);
            left_score.total_cmp(&right_score)
        })
        .map(|candidate| candidate.0);

    match selected_index {
        Some(index) => {
            let (value, base_confidence, source) = usable[index].clone();
            let corroborated = usable
                .iter()
                .enumerate()
                .filter(|(other_index, other)| {
                    *other_index != index && author_lists_agree(&value, &other.0)
                })
                .count();
            let confidence = (base_confidence
                + if corroborated > 0 { 0.05 } else { 0.0 }
                + if (2..=12).contains(&value.len()) {
                    0.02
                } else {
                    0.0
                })
            .min(0.98);
            if confidence < 0.55 {
                return DetectedListField {
                    value: Vec::new(),
                    confidence: 0.0,
                    source: SOURCE_NONE.to_string(),
                    warning: Some(low_confidence_warning.to_string()),
                };
            }
            let warning = if confidence < 0.68 {
                Some(low_confidence_warning.to_string())
            } else if value.len() > 20 {
                Some("识别到的作者数量异常偏多，请人工核对。".to_string())
            } else {
                None
            };
            DetectedListField {
                value,
                confidence,
                source,
                warning,
            }
        }
        None => DetectedListField {
            value: Vec::new(),
            confidence: 0.0,
            source: SOURCE_NONE.to_string(),
            warning: Some(low_confidence_warning.to_string()),
        },
    }
}

fn author_candidate_score(authors: &[String], confidence: f64, source: &str) -> f64 {
    let source_bonus = if source == SOURCE_LAYOUT {
        0.30
    } else if source == SOURCE_XMP {
        0.16
    } else if source == SOURCE_PDF_INFO || source == SOURCE_POPPLER_METADATA {
        0.04
    } else if source == SOURCE_FILENAME {
        -0.18
    } else {
        0.0
    };
    let count_score = match authors.len() {
        0 => -1.0,
        1 => 0.01,
        2..=8 => 0.10 + authors.len() as f64 * 0.006,
        9..=20 => 0.05,
        _ => -0.35,
    };
    let quality_score = if authors.iter().all(|author| plausible_author_name(author)) {
        0.08
    } else {
        -0.25
    };
    confidence + source_bonus + count_score + quality_score
}

fn author_lists_agree(left: &[String], right: &[String]) -> bool {
    if left.is_empty() || right.is_empty() {
        return false;
    }
    let left_set = left
        .iter()
        .map(|value| normalize_compare(value))
        .filter(|value| !value.is_empty())
        .collect::<HashSet<_>>();
    let right_set = right
        .iter()
        .map(|value| normalize_compare(value))
        .filter(|value| !value.is_empty())
        .collect::<HashSet<_>>();
    let intersection = left_set.intersection(&right_set).count();
    let smaller = left_set.len().min(right_set.len());
    smaller > 0 && intersection * 2 >= smaller
}

fn choose_abstract_field(
    layout: Option<&LayoutAbstract>,
    anchored: &str,
    text_source: &str,
    embedded: &str,
    embedded_source: &str,
) -> DetectedTextField {
    if let Some(layout) = layout.filter(|candidate| plausible_abstract(&candidate.text)) {
        return DetectedTextField {
            value: clean_paragraph(&layout.text),
            confidence: layout.confidence,
            source: format!("{SOURCE_LAYOUT}；第 {} 页摘要版面块", layout.page_number),
            warning: layout.warning.clone(),
        };
    }
    if plausible_abstract(anchored) {
        let confidence = text_confidence(text_source, 0.88);
        return DetectedTextField {
            value: clean_paragraph(anchored),
            confidence,
            source: format!("{text_source}；摘要标题锚点（无栏位坐标）"),
            warning: Some("摘要根据扁平文本锚点提取，未获得可靠栏位边界，请人工核对。".to_string()),
        };
    }
    if plausible_abstract(embedded) {
        let confidence = embedded_confidence(embedded_source, 0.86, 0.68);
        return DetectedTextField {
            value: clean_paragraph(embedded),
            confidence,
            source: embedded_source.to_string(),
            warning: (confidence < 0.72)
                .then(|| "摘要来自内置元数据，请与正文摘要核对。".to_string()),
        };
    }
    DetectedTextField {
        value: String::new(),
        confidence: 0.0,
        source: SOURCE_NONE.to_string(),
        warning: Some(
            "未在 PDF 前几页可靠定位独立的“摘要 / Abstract”标题，摘要已留空，请人工填写。"
                .to_string(),
        ),
    }
}

fn year_candidate(value: Option<i64>, confidence: f64, source: &str) -> (Option<i64>, f64, String) {
    (value, confidence, source.to_string())
}

fn choose_title_field(
    candidates: Vec<(String, f64, String)>,
    low_confidence_warning: &str,
) -> DetectedTextField {
    let usable = candidates
        .into_iter()
        .filter(|candidate| {
            !candidate.0.trim().is_empty()
                // Independently reject rows that contain multiple author
                // names. Otherwise a mistaken layout candidate can override
                // even a correct PDF-Info/XMP title at 0.90 confidence.
                && !looks_like_multiple_authors(&candidate.0)
        })
        .collect::<Vec<_>>();
    let selected = usable
        .iter()
        .enumerate()
        .map(|(index, candidate)| {
            let corroboration = usable
                .iter()
                .enumerate()
                .filter(|(other_index, _)| *other_index != index)
                .map(|(_, other)| title_similarity(&candidate.0, &other.0))
                .fold(0.0_f64, f64::max);
            let agreement_bonus = if corroboration >= 0.88 {
                0.08
            } else if corroboration >= 0.68 {
                0.04
            } else {
                0.0
            };
            let layout_bonus = if candidate.2 == SOURCE_LAYOUT {
                0.025
            } else {
                0.0
            };
            (
                index,
                candidate.1 + agreement_bonus + layout_bonus,
                corroboration,
            )
        })
        .max_by(|left, right| left.1.total_cmp(&right.1));

    match selected {
        Some((index, _, corroboration)) => {
            let selected_normalized = normalize_compare(&usable[index].0);
            let selected_length = selected_normalized.chars().count();
            let preferred_index = usable
                .iter()
                .enumerate()
                .filter(|(other_index, other)| {
                    if *other_index == index || other.2 == SOURCE_FILENAME {
                        return false;
                    }
                    let normalized = normalize_compare(&other.0);
                    let length = normalized.chars().count();
                    length >= selected_length.saturating_add(16)
                        && selected_length >= 18
                        && normalized.contains(&selected_normalized)
                        && other.1 + 0.08 >= usable[index].1
                })
                .max_by_key(|(_, candidate)| normalize_compare(&candidate.0).chars().count())
                .map(|(other_index, _)| other_index)
                .unwrap_or(index);
            let preferred_corroboration = if preferred_index == index {
                corroboration
            } else {
                usable
                    .iter()
                    .enumerate()
                    .filter(|(other_index, _)| *other_index != preferred_index)
                    .map(|(_, other)| title_similarity(&usable[preferred_index].0, &other.0))
                    .fold(0.0_f64, f64::max)
            };
            let (value, base_confidence, source) = usable[preferred_index].clone();
            let confidence = (base_confidence
                + if preferred_corroboration >= 0.88 {
                    0.04
                } else if preferred_corroboration >= 0.68 {
                    0.02
                } else {
                    0.0
                })
            .min(0.99);
            if confidence < 0.55 {
                return DetectedTextField {
                    value: String::new(),
                    confidence: 0.0,
                    source: SOURCE_NONE.to_string(),
                    warning: Some(low_confidence_warning.to_string()),
                };
            }
            DetectedTextField {
                value,
                confidence,
                source,
                warning: (confidence < 0.60).then(|| low_confidence_warning.to_string()),
            }
        }
        None => DetectedTextField {
            value: String::new(),
            confidence: 0.0,
            source: SOURCE_NONE.to_string(),
            warning: Some(low_confidence_warning.to_string()),
        },
    }
}

fn choose_text_field(
    candidates: Vec<(String, f64, String)>,
    low_confidence_warning: &str,
) -> DetectedTextField {
    let selected = candidates
        .into_iter()
        .filter(|candidate| !candidate.0.trim().is_empty())
        .max_by(|left, right| left.1.total_cmp(&right.1));
    match selected {
        Some((value, confidence, source)) if confidence >= 0.55 => DetectedTextField {
            value,
            confidence,
            source,
            warning: (confidence < 0.60).then(|| low_confidence_warning.to_string()),
        },
        Some(_) => DetectedTextField {
            value: String::new(),
            confidence: 0.0,
            source: SOURCE_NONE.to_string(),
            warning: Some(low_confidence_warning.to_string()),
        },
        None => DetectedTextField {
            value: String::new(),
            confidence: 0.0,
            source: SOURCE_NONE.to_string(),
            warning: Some(low_confidence_warning.to_string()),
        },
    }
}

fn choose_list_field(
    candidates: Vec<(Vec<String>, f64, String)>,
    low_confidence_warning: &str,
) -> DetectedListField {
    let selected = candidates
        .into_iter()
        .filter(|candidate| !candidate.0.is_empty())
        .max_by(|left, right| left.1.total_cmp(&right.1));
    match selected {
        Some((value, confidence, source)) if confidence >= 0.55 => DetectedListField {
            value,
            confidence,
            source,
            warning: (confidence < 0.60).then(|| low_confidence_warning.to_string()),
        },
        Some(_) => DetectedListField {
            value: Vec::new(),
            confidence: 0.0,
            source: SOURCE_NONE.to_string(),
            warning: Some(low_confidence_warning.to_string()),
        },
        None => DetectedListField {
            value: Vec::new(),
            confidence: 0.0,
            source: SOURCE_NONE.to_string(),
            warning: Some(low_confidence_warning.to_string()),
        },
    }
}

fn choose_year_field(
    candidates: Vec<(Option<i64>, f64, String)>,
    low_confidence_warning: &str,
) -> DetectedYearField {
    let selected = candidates
        .into_iter()
        .filter(|candidate| candidate.0.is_some())
        .max_by(|left, right| left.1.total_cmp(&right.1));
    match selected {
        Some((value, confidence, source)) if confidence >= 0.55 => DetectedYearField {
            value,
            confidence,
            source,
            warning: (confidence < 0.60).then(|| low_confidence_warning.to_string()),
        },
        Some(_) => DetectedYearField {
            value: None,
            confidence: 0.0,
            source: SOURCE_NONE.to_string(),
            warning: Some(low_confidence_warning.to_string()),
        },
        None => DetectedYearField {
            value: None,
            confidence: 0.0,
            source: SOURCE_NONE.to_string(),
            warning: Some(low_confidence_warning.to_string()),
        },
    }
}

fn embedded_confidence(source: &str, xmp_confidence: f64, info_confidence: f64) -> f64 {
    if source == SOURCE_XMP {
        xmp_confidence
    } else if source == SOURCE_PDF_INFO || source == SOURCE_POPPLER_METADATA {
        info_confidence
    } else {
        0.0
    }
}

fn embedded_title_confidence(value: &str, source: &str) -> f64 {
    let base = embedded_confidence(source, 0.96, 0.82);
    if value.trim().is_empty() {
        return 0.0;
    }
    if looks_like_production_metadata_title(value) {
        return base.min(0.24);
    }
    if !plausible_title(value) {
        return base.min(0.46);
    }
    base
}

fn embedded_journal_confidence(value: &str, source: &str) -> f64 {
    let base = embedded_confidence(source, 0.93, 0.70);
    if value.trim().is_empty() {
        return 0.0;
    }
    if looks_like_web_address(value) || looks_like_production_metadata_title(value) {
        return base.min(0.22);
    }
    base
}

fn text_confidence(source: &str, base: f64) -> f64 {
    if source == SOURCE_OCR {
        (base - 0.14).max(0.25)
    } else {
        base
    }
}

fn overall_confidence(values: &[(f64, f64)]) -> f64 {
    let total_weight: f64 = values.iter().map(|(_, weight)| weight).sum();
    if total_weight <= 0.0 {
        return 0.0;
    }
    let value = values
        .iter()
        .map(|(confidence, weight)| confidence.clamp(0.0, 1.0) * weight)
        .sum::<f64>()
        / total_weight;
    (value * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn afm_2025_gyroscope_title_and_all_ten_authors_from_layout() {
        // Coordinates and lines sampled from the user's 13-page Wiley AFM
        // PDF (DOI 10.1002/adfm.202503601), Poppler -bbox-layout, page 1.
        // Crucially, the author row is wider and falls into the 130..330
        // position-bonus zone. A score-only selector would rank it above
        // the actual title.
        fn line(text: &str, x_min: f64, x_max: f64, y_min: f64, height: f64) -> LayoutLine {
            LayoutLine {
                text: text.to_string(),
                x_min,
                x_max,
                y_min,
                y_max: y_min + height,
                height,
                words: Vec::new(),
            }
        }
        let correct_title = "Gyroscope-Inspired Triboelectric Three-Axis Acceleration Sensor for Vehicle Motion States Monitoring";
        let first_authors =
            "Shitong Yang, Chunyang Wang, Xiaosong Zhang, Jiacheng Wei, Yang Yu, Hengyu Li,";
        let last_authors = "Xiaohui Lu, Bangcheng Zhang,* Xiaojun Cheng,* and Tinghai Cheng*";
        let mut lines = vec![
            line("RESEARCH ARTICLE", 50.8, 177.0, 26.7, 15.5),
            line("www.afm-journal.de", 472.4, 546.8, 49.3, 8.9),
            line(
                "Gyroscope-Inspired Triboelectric Three-Axis Acceleration",
                50.8,
                514.7,
                76.1,
                19.7,
            ),
            line(
                "Sensor for Vehicle Motion States Monitoring",
                50.8,
                416.9,
                99.0,
                19.7,
            ),
            line(first_authors, 50.8, 512.5, 136.2, 14.1),
            line(last_authors, 50.8, 437.8, 154.2, 14.1),
        ];
        // Text-heavy journal first pages have many small body lines;
        // include them so the median line height reflects the real page.
        for i in 0..12 {
            lines.push(line(
                "With the rapid development of intelligent transportation systems",
                50.8,
                400.0,
                204.0 + i as f64 * 13.0,
                9.6,
            ));
        }

        assert!(looks_like_multiple_authors(first_authors));
        assert!(looks_like_multiple_authors(last_authors));
        let title = choose_layout_title(&lines).expect("true title should be detected");
        assert_eq!(title.text, correct_title);
        assert!(title.bottom_y < 136.2);
        let authors = extract_layout_authors(&lines, Some(&title));
        assert_eq!(
            authors.iter().map(String::as_str).collect::<Vec<_>>(),
            vec![
                "Shitong Yang",
                "Chunyang Wang",
                "Xiaosong Zhang",
                "Jiacheng Wei",
                "Yang Yu",
                "Hengyu Li",
                "Xiaohui Lu",
                "Bangcheng Zhang",
                "Xiaojun Cheng",
                "Tinghai Cheng",
            ]
        );
        let chosen = choose_title_field(
            vec![
                candidate(first_authors, 0.90, SOURCE_LAYOUT),
                candidate(correct_title, 0.82, SOURCE_PDF_INFO),
            ],
            "title needs review",
        );
        assert_eq!(chosen.value, correct_title);
    }

    #[test]
    fn title_case_heading_line_is_not_dropped_or_joined_with_a_single_author() {
        let first_title = "Gyroscope-Inspired Triboelectric Three-Axis Acceleration";
        // A name-only heuristic considers this title line to be an author.
        assert!(looks_like_author_line(first_title));
        let mut lines = vec![
            LayoutLine {
                text: first_title.to_string(),
                x_min: 50.8,
                x_max: 514.7,
                y_min: 76.1,
                y_max: 95.8,
                height: 19.7,
                words: Vec::new(),
            },
            LayoutLine {
                text: "Sensor for Vehicle Motion States Monitoring".to_string(),
                x_min: 50.8,
                x_max: 416.9,
                y_min: 99.0,
                y_max: 118.7,
                height: 19.7,
                words: Vec::new(),
            },
            LayoutLine {
                text: "Alice Smith".to_string(),
                x_min: 50.8,
                x_max: 180.0,
                y_min: 125.0,
                y_max: 144.0,
                height: 19.0,
                words: Vec::new(),
            },
        ];
        for index in 0..12 {
            lines.push(LayoutLine {
                text: "Short normal body text".to_string(),
                x_min: 50.8,
                x_max: 360.0,
                y_min: 210.0 + index as f64 * 13.0,
                y_max: 219.6 + index as f64 * 13.0,
                height: 9.6,
                words: Vec::new(),
            });
        }
        let title = choose_layout_title(&lines).expect("multiline title");
        assert_eq!(
            title.text,
            format!("{first_title} Sensor for Vehicle Motion States Monitoring")
        );
        assert_eq!(title.bottom_y, 118.7);
    }

    #[test]
    #[ignore = "requires GRC_AFM_REGRESSION_PDF pointing to the user-supplied PDF and Poppler"]
    fn afm_2025_real_pdf_end_to_end_regression() {
        let path = PathBuf::from(
            env::var("GRC_AFM_REGRESSION_PDF")
                .expect("set GRC_AFM_REGRESSION_PDF to the uploaded 13-page Wiley PDF"),
        );
        let cache = tempfile::tempdir().expect("create regression cache");
        let detection = analyze_pdf(&path, cache.path()).expect("analyze real AFM PDF");
        assert_eq!(
            normalize_compare(&detection.title.value),
            normalize_compare("Gyroscope-Inspired Triboelectric Three-Axis Acceleration Sensor for Vehicle Motion States Monitoring"),
        );
        assert_eq!(
            detection
                .authors
                .value
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            vec![
                "Shitong Yang",
                "Chunyang Wang",
                "Xiaosong Zhang",
                "Jiacheng Wei",
                "Yang Yu",
                "Hengyu Li",
                "Xiaohui Lu",
                "Bangcheng Zhang",
                "Xiaojun Cheng",
                "Tinghai Cheng",
            ],
        );
        assert_eq!(
            normalize_doi(&detection.doi.value),
            "10.1002/adfm.202503601"
        );
        assert_eq!(detection.year.value, Some(2025));
        assert_eq!(detection.document_type.value, "article");
    }

    #[test]
    fn publisher_year_volume_article_number_is_publication_evidence() {
        assert!(contains_volume_issue_page_pattern(
            "Adv. Funct. Mater. 2025, 35, 2503601",
            2025,
        ));
        assert!(!contains_volume_issue_page_pattern(
            "Adv. Funct. Mater. 2025, 35, 2503601",
            2024,
        ));
    }

    #[test]
    fn comma_containing_title_is_not_mistaken_for_author_list() {
        assert!(!looks_like_multiple_authors(
            "Design, fabrication, and characterization of self-powered sensors"
        ));
        assert!(!looks_like_multiple_authors(
            "Machine Learning, Deep Learning"
        ));
    }

    #[test]
    fn mixed_pdf_ocr_checks_each_front_page_independently() {
        let good = "A readable page with normal text and meaningful content.\n".repeat(30);
        let pages = vec![String::new(), good.clone(), good];
        assert_eq!(recognition_ocr_pages(&pages, 20), vec![1]);
        let split = split_analysis_pages("\x0Csecond page\x0Cthird page\x0C", 3);
        assert_eq!(split.len(), 3);
        assert_eq!(split[0], "");
        assert_eq!(split[1], "second page");
    }

    #[test]
    fn longer_but_corrupt_text_does_not_replace_a_readable_page() {
        let good = "Normal readable words on a PDF page.\n".repeat(30);
        let corrupt = format!("{}{}", "\u{FFFD}".repeat(9000), "garbled".repeat(500));
        assert!(!prefer_extracted_text(&good, &corrupt));
        assert!(prefer_extracted_text("", &good));
    }

    #[test]
    fn import_ocr_layout_keeps_lines_and_converts_pixels_to_pdf_points() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n1\t1\t0\t0\t0\t0\t0\t0\t2500\t3300\t-1\t\n5\t1\t1\t1\t1\t1\t100\t200\t200\t80\t96\tDeep\n5\t1\t1\t1\t1\t2\t320\t200\t240\t80\t94\tLearning\n5\t1\t1\t1\t2\t1\t100\t400\t180\t40\t93\tAlice\n";
        let page = parse_ocr_layout(tsv, 2);
        assert_eq!(page.page_number, 2);
        assert_eq!(page.width, 600.0);
        assert_eq!(page.height, 792.0);
        assert_eq!(page.lines.len(), 2);
        assert_eq!(page.lines[0].text, "Deep Learning");
        assert_eq!(page.lines[0].y_min, 48.0);
        assert_eq!(page.lines[0].words.len(), 2);
    }

    #[test]
    fn text_title_is_not_a_copy_of_the_layout_title_hint() {
        let text = "A robust method for classification using deep neural networks\nAlice Smith, Bob Lee\nAbstract\nThis paper describes a robust classification method.";
        let candidates =
            extract_text_candidates(text, Some("Incorrect title copied from a page header"));
        assert_ne!(
            candidates.title,
            "Incorrect title copied from a page header"
        );
        assert!(candidates.title.contains("A robust method"));
    }

    #[test]
    fn parses_tesseract_tsv_into_normalized_word_boxes() {
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n1\t1\t0\t0\t0\t0\t0\t0\t1000\t2000\t-1\t\n5\t1\t1\t1\t1\t1\t100\t200\t200\t80\t96.5\tDeep\n5\t1\t1\t1\t1\t2\t320\t200\t240\t80\t94.0\tLearning\n5\t1\t1\t1\t2\t1\t100\t400\t180\t80\t92.0\t测试\n5\t1\t1\t1\t2\t2\t300\t400\t180\t80\t93.0\t文本\n";
        let (text, words) = parse_tesseract_tsv(tsv).expect("parse TSV");
        assert!(text.contains("Deep Learning"));
        assert!(text.contains("测试文本"));
        assert_eq!(words.len(), 4);
        assert!((words[0].left - 0.1).abs() < 0.0001);
        assert!((words[0].top - 0.1).abs() < 0.0001);
        assert!((words[0].width - 0.2).abs() < 0.0001);
        assert!((words[0].height - 0.04).abs() < 0.0001);
    }

    #[test]
    fn extracts_doi_and_anchored_abstract() {
        let text = "A Useful Paper\nAlice Smith; Bob Lee\nABSTRACT\nThis study proposes a reliable method. Experimental results demonstrate stable performance across multiple datasets.\nKeywords: sensor; learning\n1. Introduction\nhttps://doi.org/10.1234/example.5";
        assert_eq!(extract_doi(text).as_deref(), Some("10.1234/example.5"));
        let abstract_text = extract_anchored_abstract(text);
        assert!(abstract_text.contains("This study proposes"));
        assert!(!abstract_text.contains("Keywords"));
        assert!(!abstract_text.contains("Introduction"));
    }

    #[test]
    fn recognizes_spaced_english_abstract_label() {
        let text = "Multifunctional composite sponge\nA B S T R A C T\nThe mechanical shock and thermal damage generally exist together in hazardous environments. This study develops a multifunctional composite with reliable impact resistance, flame retardancy, and sensing performance.\nKeywords: composite; sensing\n1. Introduction";
        let abstract_text = extract_anchored_abstract(text);
        assert!(abstract_text.contains("mechanical shock and thermal damage"));
        assert!(!abstract_text.contains("Keywords"));
        assert!(!abstract_text.contains("Introduction"));
    }

    #[test]
    fn extracts_layout_abstract_from_spaced_english_heading() {
        let page = LayoutPage {
            page_number: 1,
            width: 600.0,
            height: 800.0,
            lines: vec![
                LayoutLine {
                    text: "A B S T R A C T".into(),
                    x_min: 72.0,
                    x_max: 180.0,
                    y_min: 120.0,
                    y_max: 132.0,
                    height: 12.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "The mechanical shock and thermal damage generally exist together in hazardous environments, while conventional protective materials struggle to provide comprehensive protection.".into(),
                    x_min: 72.0,
                    x_max: 520.0,
                    y_min: 145.0,
                    y_max: 157.0,
                    height: 12.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "Keywords: impact resistance; flame retardancy".into(),
                    x_min: 72.0,
                    x_max: 420.0,
                    y_min: 175.0,
                    y_max: 187.0,
                    height: 12.0,
                    words: Vec::new(),
                },
            ],
        };
        let candidate = extract_layout_abstract(&[page], Some(1)).expect("layout abstract");
        assert!(candidate
            .text
            .contains("mechanical shock and thermal damage"));
        assert!(!candidate.text.contains("Keywords"));
    }

    #[test]
    fn rejects_bibliographic_line_as_abstract() {
        let text =
            "Paper title\nBotany Letters, 2018. doi:10.1080/23818107.2018.1451775\n1 Introduction";
        assert!(extract_anchored_abstract(text).is_empty());
    }

    #[test]
    fn recognizes_spaced_chinese_abstract_label() {
        let text = "论文题目\n摘 要\n本文提出一种稳定的识别方法，并通过多组实验验证其有效性。结果表明，该方法具有较好的准确率和鲁棒性。\n关 键 词：柔性传感器；深度学习\n1 引言";
        let abstract_text = extract_anchored_abstract(text);
        assert!(abstract_text.contains("稳定的识别方法"));
        assert!(!abstract_text.contains("关 键 词"));
        assert_eq!(extract_keywords(text), vec!["柔性传感器", "深度学习"]);
    }

    #[test]
    fn rejects_too_short_chinese_abstract_candidate() {
        let text = "论文题目\n摘 要\n测试。\n关键词：示例\n1 引言";
        assert!(extract_anchored_abstract(text).is_empty());
    }

    #[test]
    fn keeps_two_character_chinese_names_together() {
        assert_eq!(
            split_authors("李 明 王伟 张 三"),
            vec!["李明", "王伟", "张三"]
        );
        assert_eq!(
            split_authors("李 明，王伟，张 三"),
            vec!["李明", "王伟", "张三"]
        );
    }

    #[test]
    fn removes_affiliation_letters_from_english_authors() {
        assert_eq!(
            split_authors("Felipe Espinosa a,b and Myreya Pinedo Castro c"),
            vec!["Felipe Espinosa", "Myreya Pinedo Castro"]
        );
    }

    #[test]
    fn merges_split_chinese_abstract_anchor_but_not_distant_columns() {
        let merged = merge_same_baseline_fragments(vec![
            LayoutLine {
                text: "摘".to_string(),
                x_min: 57.6,
                x_max: 66.6,
                y_min: 211.7,
                y_max: 220.7,
                height: 9.0,
                words: vec![LayoutWord {
                    text: "摘".to_string(),
                    x_min: 57.6,
                    x_max: 66.6,
                }],
            },
            LayoutLine {
                text: "要: 本文提出一种通用方法。".to_string(),
                x_min: 76.0,
                x_max: 260.0,
                y_min: 211.7,
                y_max: 220.7,
                height: 9.0,
                words: vec![LayoutWord {
                    text: "要: 本文提出一种通用方法。".to_string(),
                    x_min: 76.0,
                    x_max: 260.0,
                }],
            },
            LayoutLine {
                text: "ARTICLE HISTORY".to_string(),
                x_min: 445.0,
                x_max: 520.0,
                y_min: 211.8,
                y_max: 220.8,
                height: 9.0,
                words: Vec::new(),
            },
        ]);
        assert_eq!(merged.len(), 2);
        assert!(merged[0].text.starts_with("摘 要:"));
        assert_eq!(merged[1].text, "ARTICLE HISTORY");
    }

    #[test]
    fn extracts_multiline_english_authors() {
        let lines = vec![
            "A Reliable Research Title".to_string(),
            "Alice Smith, Bob Lee,".to_string(),
            "Maria García-López and Chen Wang".to_string(),
            "Department of Engineering, Example University".to_string(),
            "Abstract".to_string(),
        ];
        assert_eq!(
            extract_authors(&lines, Some(0), &lines[0]),
            vec!["Alice Smith", "Bob Lee", "Maria García-López", "Chen Wang"]
        );
    }

    #[test]
    fn detects_document_types() {
        assert_eq!(
            detect_document_type("博士学位论文", "", Path::new("a.pdf")),
            "thesis"
        );
        assert_eq!(
            detect_document_type("arXiv preprint", "", Path::new("a.pdf")),
            "preprint"
        );
        assert_eq!(
            detect_document_type("Proceedings of ABC", "", Path::new("a.pdf")),
            "conference"
        );
    }

    #[test]
    fn filename_is_only_low_confidence_fallback() {
        let fallback = parse_filename_candidates(Path::new("2023-Smith-Good Paper.pdf"));
        assert_eq!(fallback.year, Some(2023));
        assert_eq!(fallback.authors, vec!["Smith"]);
        assert_eq!(fallback.title, "Good Paper");
    }

    #[test]
    fn prefers_chinese_and_english_ocr_when_available() {
        let languages = vec!["eng".to_string(), "chi_sim".to_string()];
        assert_eq!(
            preferred_ocr_language(&languages),
            ("chi_sim+eng".to_string(), true)
        );
        assert_eq!(
            preferred_ocr_language(&["eng".to_string()]),
            ("eng".to_string(), false)
        );
    }

    #[test]
    fn builds_distinct_ocr_page_prefixes_without_losing_parent_path() {
        let base = Path::new("科研资料")
            .join("cache")
            .join("literature-ocr-test");
        assert_eq!(
            ocr_page_prefix(&base, 1),
            Path::new("科研资料")
                .join("cache")
                .join("literature-ocr-test-page-1")
        );
        assert_eq!(
            ocr_page_prefix(&base, 3),
            Path::new("科研资料")
                .join("cache")
                .join("literature-ocr-test-page-3")
        );
    }

    #[test]
    fn skips_publisher_cover_and_extracts_same_column_abstract() {
        let html = r#"
        <page width="634.32" height="833.04">
          <line xMin="97" yMin="166" xMax="445" yMax="195"><word xMin="97" yMin="166" xMax="445" yMax="195">Publisher cover title</word></line>
          <line xMin="97" yMin="274" xMax="520" yMax="287"><word xMin="97" yMin="274" xMax="520" yMax="287">To cite this article</word></line>
          <line xMin="97" yMin="300" xMax="520" yMax="313"><word xMin="97" yMin="300" xMax="520" yMax="313">Published online</word></line>
          <line xMin="97" yMin="326" xMax="520" yMax="339"><word xMin="97" yMin="326" xMax="520" yMax="339">Article views</word></line>
        </page>
        <page width="595.27" height="841.89">
          <line xMin="60" yMin="100" xMax="482" yMax="117"><word xMin="60" yMin="100" xMax="482" yMax="117">On the use of herbarium specimens for morphological and anatomical research</word></line>
          <line xMin="60" yMin="130" xMax="300" yMax="145"><word xMin="60" yMin="130" xMax="300" yMax="145">Felipe Espinosa and Myreya Pinedo Castro</word></line>
          <line xMin="72" yMin="236" xMax="110" yMax="245"><word xMin="72" yMin="236" xMax="110" yMax="245">ABSTRACT</word></line>
          <line xMin="445" yMin="236" xMax="508" yMax="245"><word xMin="445" yMin="236" xMax="508" yMax="245">ARTICLE HISTORY</word></line>
          <line xMin="72" yMin="255" xMax="427" yMax="266"><word xMin="72" yMin="255" xMax="427" yMax="266">Herbarium material is crucial to answer questions in plant systematics and evolution.</word></line>
          <line xMin="445" yMin="270" xMax="487" yMax="279"><word xMin="445" yMin="270" xMax="487" yMax="279">KEYWORDS</word></line>
          <line xMin="72" yMin="270" xMax="427" yMax="281"><word xMin="72" yMin="270" xMax="427" yMax="281">This technical note presents reliable restoration and exploitation methods for dried specimens.</word></line>
          <line xMin="445" yMin="284" xMax="535" yMax="295"><word xMin="445" yMin="284" xMax="535" yMax="295">Plant Anatomy</word></line>
          <line xMin="60" yMin="342" xMax="122" yMax="356"><word xMin="60" yMin="342" xMax="122" yMax="356">Introduction</word></line>
        </page>
        "#;
        let pages = parse_bbox_pages(html);
        assert_eq!(pages.len(), 2);
        let article_page = choose_article_page(
            &pages,
            "On the use of herbarium specimens for morphological and anatomical research",
        )
        .expect("article page");
        assert_eq!(article_page.page_number, 2);

        let abstract_candidate = extract_layout_abstract(&pages, Some(article_page.page_number))
            .expect("layout abstract");
        assert!(abstract_candidate
            .text
            .contains("Herbarium material is crucial"));
        assert!(abstract_candidate.text.contains("reliable restoration"));
        assert!(!abstract_candidate.text.contains("ARTICLE HISTORY"));
        assert!(!abstract_candidate.text.contains("Plant Anatomy"));
        assert!(!abstract_candidate.text.contains("Introduction"));
        assert!(abstract_candidate.confidence >= 0.95);
    }

    #[test]
    fn prefers_layout_author_block_over_noisy_full_text_candidates() {
        let title = "On the use of herbarium specimens for morphological and anatomical research";
        let journal = "Botany Letters";
        let selected = choose_author_field(
            vec![
                author_candidate(
                    &[
                        "Felipe Espinosa".to_string(),
                        "Myreya Pinedo Castro".to_string(),
                    ],
                    0.92,
                    SOURCE_LAYOUT,
                    title,
                    journal,
                ),
                author_candidate(
                    &[
                        "Felipe Espinosa".to_string(),
                        "Myreya Pinedo Castro".to_string(),
                        "To cite this article: Felipe Espinosa".to_string(),
                        "specimens for morphological".to_string(),
                        "anatomical research".to_string(),
                        "Botany Letters".to_string(),
                    ],
                    0.70,
                    SOURCE_TEXT,
                    title,
                    journal,
                ),
            ],
            "需要核对",
        );
        assert_eq!(
            selected.value,
            vec!["Felipe Espinosa", "Myreya Pinedo Castro"]
        );
        assert_eq!(selected.source, SOURCE_LAYOUT);
    }

    #[test]
    fn extracts_2002_from_chinese_journal_header_and_ignores_other_dates() {
        let page = LayoutPage {
            page_number: 1,
            width: 548.0,
            height: 780.0,
            lines: vec![
                LayoutLine {
                    text: "武汉植物学研究 2002, 20 (4): 258～262".to_string(),
                    x_min: 36.0,
                    x_max: 188.0,
                    y_min: 65.0,
                    y_max: 75.0,
                    height: 10.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "十字花科四属植物叶片脉序的比较研究".to_string(),
                    x_min: 120.0,
                    x_max: 426.0,
                    y_min: 128.0,
                    y_max: 147.0,
                    height: 19.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "摘 要: 本文对四属植物叶片脉序进行了比较研究，并得到稳定结论。"
                        .to_string(),
                    x_min: 58.0,
                    x_max: 490.0,
                    y_min: 212.0,
                    y_max: 225.0,
                    height: 13.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "文章编号: 1000-2470X (2002) 04-0258-05".to_string(),
                    x_min: 300.0,
                    x_max: 510.0,
                    y_min: 330.0,
                    y_max: 340.0,
                    height: 10.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "收稿日期: 2001-12-23, 修回日期: 2002-04-15".to_string(),
                    x_min: 45.0,
                    x_max: 380.0,
                    y_min: 730.0,
                    y_max: 740.0,
                    height: 10.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "作者简介: 周桂玲 (1957-)".to_string(),
                    x_min: 45.0,
                    x_max: 250.0,
                    y_min: 745.0,
                    y_max: 755.0,
                    height: 10.0,
                    words: Vec::new(),
                },
            ],
        };
        let reference_page = LayoutPage {
            page_number: 5,
            width: 548.0,
            height: 780.0,
            lines: vec![
                LayoutLine {
                    text: "参考文献".to_string(),
                    x_min: 40.0,
                    x_max: 100.0,
                    y_min: 80.0,
                    y_max: 92.0,
                    height: 12.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "[1] 某某. 植物分类研究. 北京: 科学出版社, 1987.".to_string(),
                    x_min: 40.0,
                    x_max: 500.0,
                    y_min: 120.0,
                    y_max: 132.0,
                    height: 12.0,
                    words: Vec::new(),
                },
            ],
        };
        let candidate = extract_layout_publication_year(&[page, reference_page], Some(1), "")
            .expect("publication year");
        assert_eq!(candidate.year, 2002);
        assert!(candidate.confidence >= 0.95);
    }

    #[test]
    fn extracts_inline_chinese_layout_abstract_and_keywords() {
        let page = LayoutPage {
            page_number: 1,
            width: 548.0,
            height: 780.0,
            lines: vec![
                LayoutLine {
                    text: "摘 要: 本文提出一种稳定的通用识别方法，并通过多组实验验证其准确性和鲁棒性。".to_string(),
                    x_min: 58.0,
                    x_max: 510.0,
                    y_min: 210.0,
                    y_max: 225.0,
                    height: 15.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "结果表明，该方法能够正确处理多种版式的中文和英文论文。".to_string(),
                    x_min: 58.0,
                    x_max: 510.0,
                    y_min: 228.0,
                    y_max: 242.0,
                    height: 14.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "关键词: 十字花科; 叶片脉序; 植物分类".to_string(),
                    x_min: 58.0,
                    x_max: 400.0,
                    y_min: 248.0,
                    y_max: 260.0,
                    height: 12.0,
                    words: Vec::new(),
                },
            ],
        };
        let abstract_candidate =
            extract_layout_abstract(std::slice::from_ref(&page), Some(1)).expect("layout abstract");
        assert!(abstract_candidate.text.contains("通用识别方法"));
        assert!(!abstract_candidate.text.contains("关键词"));
        assert_eq!(
            extract_layout_keywords(&[page], Some(1)),
            vec!["十字花科", "叶片脉序", "植物分类"]
        );
    }

    #[test]
    fn extracts_journal_name_from_header_without_issue_suffix() {
        let page = LayoutPage {
            page_number: 1,
            width: 548.0,
            height: 780.0,
            lines: vec![LayoutLine {
                text: "武汉植物学研究 2002, 20 (4): 258～262".to_string(),
                x_min: 36.0,
                x_max: 188.0,
                y_min: 65.0,
                y_max: 75.0,
                height: 10.0,
                words: Vec::new(),
            }],
        };
        assert_eq!(extract_layout_journal(&page, None), "武汉植物学研究");
    }

    #[test]
    fn text_year_extraction_stops_at_reference_section() {
        let text = "武汉植物学研究 2002, 20(4): 258-262\n论文题目\n摘要正文\n参考文献\n[1] 某某. 植物学研究. 1987.";
        assert_eq!(
            extract_publication_year(text, "").map(|candidate| candidate.year),
            Some(2002)
        );
    }

    #[test]
    fn thesis_marker_does_not_match_synthesis_words() {
        assert!(!contains_thesis_marker(
            "Synthesis and characterization of multifunctional nanocomposites"
        ));
        assert!(!contains_thesis_marker(
            "The samples were synthesized by a hydrothermal synthesis method."
        ));
        assert!(contains_thesis_marker(
            "硕士学位论文 申请学位类别：专业学位"
        ));
        assert!(contains_thesis_marker(
            "A thesis submitted in partial fulfillment of the requirements for the degree of Master"
        ));
    }

    #[test]
    fn production_xmp_title_is_not_treated_as_article_title() {
        assert!(looks_like_production_metadata_title(
            "CROSSMARK_Color_txt_230x50.eps"
        ));
        assert!(looks_like_production_metadata_title("scts-2023-0585 1..9"));
        assert!(embedded_title_confidence("CROSSMARK_Color_txt_230x50.eps", SOURCE_XMP) < 0.30);
        assert!(!looks_like_production_metadata_title(
            "A multiple flame-retardant, early fire-warning, and highly sensitive thread-shaped all-fabric-based piezoresistive sensor"
        ));
    }

    #[test]
    fn title_field_prefers_a_high_confidence_complete_superset_over_a_truncated_suffix() {
        let full = "A highly flame retardant and early fire-warning aluminium silicate/amino-functionalized carbon nanotubes paper-based piezoresistive sensor";
        let suffix = "amino-functionalized carbon nanotubes paper-based piezoresistive sensor";
        let selected = choose_title_field(
            vec![
                candidate(full, 0.96, SOURCE_XMP),
                candidate(suffix, 0.90, SOURCE_LAYOUT),
                candidate(suffix, 0.76, SOURCE_POPPLER_TEXT),
            ],
            "missing",
        );
        assert_eq!(selected.value, full);
    }

    #[test]
    fn two_column_flat_text_keeps_abstract_and_keywords_separate() {
        let text = "A R T I C L E  I N F O                         A B S T R A C T\nKeywords:                                      Herein, a novel fire-resistant piezoresistive sponge is developed through a coating method.\nPiezoresistive sponge                          The resulting material demonstrates reliable pressure sensing and strong flame retardancy in repeated tests.\nFlame retardancy                               Therefore, this work offers a practical route for multifunctional sensing applications.\nNickel particles\nAmmonium polyphosphate\n1. Introduction";
        let abstract_text = extract_anchored_abstract(text);
        assert!(abstract_text.contains("novel fire-resistant piezoresistive sponge"));
        assert!(abstract_text.contains("multifunctional sensing applications"));
        assert!(!abstract_text.contains("Piezoresistive sponge The resulting"));

        let keywords = extract_keywords(text);
        assert!(keywords
            .iter()
            .any(|value| value == "Piezoresistive sponge"));
        assert!(keywords.iter().any(|value| value == "Flame retardancy"));
        assert!(!keywords.iter().any(|value| value.contains("Herein")));
    }

    #[test]
    fn multiline_layout_title_recovers_lines_above_the_best_scoring_seed() {
        let lines = vec![
            LayoutLine {
                text: "Materials Letters".to_string(),
                x_min: 246.954,
                x_max: 350.538,
                y_min: 80.037,
                y_max: 102.841,
                height: 22.804,
                words: Vec::new(),
            },
            LayoutLine {
                text: "journal homepage: www.elsevier.com/locate/matlet".to_string(),
                x_min: 201.260,
                x_max: 396.214,
                y_min: 118.817,
                y_max: 125.990,
                height: 7.173,
                words: Vec::new(),
            },
            LayoutLine {
                text: "A highly flame retardant and early fire-warning aluminium silicate/"
                    .to_string(),
                x_min: 37.587,
                x_max: 447.310,
                y_min: 160.966,
                y_max: 182.956,
                height: 21.990,
                words: Vec::new(),
            },
            LayoutLine {
                text: "amino-functionalized carbon nanotubes paper-based piezoresistive sensor"
                    .to_string(),
                x_min: 37.587,
                x_max: 478.340,
                y_min: 178.201,
                y_max: 200.191,
                height: 21.990,
                words: Vec::new(),
            },
            LayoutLine {
                text: "Shuai Zhang, Hancheng Chai, Xin Luo, Yongjun Qi, Jie Zhu, Shuzheng Shi"
                    .to_string(),
                x_min: 37.587,
                x_max: 447.644,
                y_min: 206.658,
                y_max: 223.924,
                height: 17.266,
                words: Vec::new(),
            },
            LayoutLine {
                text: "School of Computer Science and Engineering".to_string(),
                x_min: 50.0,
                x_max: 260.0,
                y_min: 228.0,
                y_max: 235.2,
                height: 7.2,
                words: Vec::new(),
            },
            LayoutLine {
                text: "Herein, a newly aluminium silicate sensor was developed.".to_string(),
                x_min: 300.0,
                x_max: 550.0,
                y_min: 350.0,
                y_max: 358.2,
                height: 8.2,
                words: Vec::new(),
            },
        ];
        let title = choose_layout_title(&lines).expect("layout title");
        assert_eq!(
            title.text,
            "A highly flame retardant and early fire-warning aluminium silicate/amino-functionalized carbon nanotubes paper-based piezoresistive sensor"
        );
    }

    #[test]
    fn layout_paragraph_joins_line_end_soft_hyphen() {
        let text = join_layout_paragraph(&[
            "maintains a sensitivity over a mea\u{00ad}".to_string(),
            "surement range of 9.20–46.71 kPa.".to_string(),
        ]);
        assert!(text.contains("measurement range"));
        assert!(!text.contains('\u{00ad}'));
    }

    #[test]
    fn science_china_layout_ignores_masthead_and_recovers_front_matter() {
        let page = LayoutPage {
            page_number: 1,
            width: 595.276,
            height: 793.701,
            lines: vec![
                LayoutLine {
                    text: "SCIENCE CHINA".to_string(),
                    x_min: 232.724,
                    x_max: 362.530,
                    y_min: 54.762,
                    y_max: 69.050,
                    height: 14.288,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "Technological Sciences".to_string(),
                    x_min: 223.710,
                    x_max: 371.572,
                    y_min: 71.161,
                    y_max: 84.296,
                    height: 13.135,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "•Article•".to_string(),
                    x_min: 45.354,
                    x_max: 88.722,
                    y_min: 92.940,
                    y_max: 103.939,
                    height: 10.999,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "April 2024 Vol.67 No.4: 1151–1159".to_string(),
                    x_min: 426.557,
                    x_max: 549.899,
                    y_min: 96.844,
                    y_max: 104.116,
                    height: 7.272,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "https://doi.org/10.1007/s11431-023-2533-8".to_string(),
                    x_min: 411.589,
                    x_max: 549.899,
                    y_min: 106.428,
                    y_max: 113.700,
                    height: 7.272,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "A multiple flame-retardant, early fire-warning, and highly sensitive".to_string(),
                    x_min: 68.031,
                    x_max: 527.226,
                    y_min: 184.759,
                    y_max: 199.047,
                    height: 14.288,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "thread-shaped all-fabric-based piezoresistive sensor".to_string(),
                    x_min: 119.167,
                    x_max: 476.106,
                    y_min: 203.927,
                    y_max: 218.215,
                    height: 14.288,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "1".to_string(),
                    x_min: 157.550,
                    x_max: 161.435,
                    y_min: 226.149,
                    y_max: 233.212,
                    height: 7.063,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "LI WeiBiao , ZHANG Shuai , MA ShuQi , WANG JiaCheng , WANG Huan".to_string(),
                    x_min: 100.630,
                    x_max: 478.071,
                    y_min: 229.429,
                    y_max: 240.296,
                    height: 10.867,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "1,3*".to_string(),
                    x_min: 478.035,
                    x_max: 491.634,
                    y_min: 226.149,
                    y_max: 233.212,
                    height: 7.063,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "2".to_string(),
                    x_min: 254.494,
                    x_max: 258.379,
                    y_min: 240.492,
                    y_max: 247.555,
                    height: 7.063,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "YANG QiRong , SONG YongTao & ZHU Jie".to_string(),
                    x_min: 179.374,
                    x_max: 408.152,
                    y_min: 243.772,
                    y_max: 254.642,
                    height: 10.870,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "North China Institute of Aerospace Engineering, Langfang 065000, China;".to_string(),
                    x_min: 177.279,
                    x_max: 423.276,
                    y_min: 270.940,
                    y_max: 278.220,
                    height: 7.280,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "Received July 24, 2023; accepted October 23, 2023; published online January 24, 2024".to_string(),
                    x_min: 154.032,
                    x_max: 441.237,
                    y_min: 311.260,
                    y_max: 318.532,
                    height: 7.272,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "In the artificial intelligence age, multifunctional and intelligent fireproof fabric-based electronics are urgently needed. Herein, a".to_string(),
                    x_min: 68.031,
                    x_max: 527.243,
                    y_min: 348.205,
                    y_max: 356.388,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "novel thread-shaped all-fabric-based piezoresistive sensor (denoted as TAFPS) with properties such as flame retardancy, fire-".to_string(),
                    x_min: 68.031,
                    x_max: 527.261,
                    y_min: 359.656,
                    y_max: 367.839,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "warning, and piezoresistivity is proposed, which is composed of an inner nickel-plated fabric electrode, a multifunctional double".to_string(),
                    x_min: 68.031,
                    x_max: 527.252,
                    y_min: 371.107,
                    y_max: 379.290,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "helix fabric, and an external flame-retardant encapsulation fabric. Owing to the multiple flame-retardant properties of glass fiber".to_string(),
                    x_min: 68.031,
                    x_max: 527.225,
                    y_min: 382.504,
                    y_max: 390.687,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "tubular fabric, aminated carbon nanotubes (ACNTs), and ammonium polyphosphate, the char residue of the TAFPS reaches".to_string(),
                    x_min: 68.031,
                    x_max: 527.225,
                    y_min: 393.955,
                    y_max: 402.138,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "40.3 wt% at 800°C. In addition, the heat-sensitive effect of ACNTs during combustion causes a rapid decrease in the TAFPS".to_string(),
                    x_min: 68.031,
                    x_max: 527.198,
                    y_min: 405.405,
                    y_max: 413.588,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "resistance, triggering the fire alarm system within 2 s. Additionally, benefiting from the force-sensitive behavior of the double".to_string(),
                    x_min: 68.031,
                    x_max: 527.234,
                    y_min: 416.802,
                    y_max: 424.985,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "helix layer and tightly wrapped pattern of the external heat-shrinkable tubular fabric, TAFPS demonstrated a high sensitivity of".to_string(),
                    x_min: 68.031,
                    x_max: 527.234,
                    y_min: 428.253,
                    y_max: 436.436,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "−1".to_string(),
                    x_min: 99.553,
                    x_max: 105.778,
                    y_min: 437.186,
                    y_max: 442.505,
                    height: 5.319,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "4.40 kPa (0–5.81 kPa) and good stability for 10000 s. Considering its excellent flame resistance, high sensitivity, and agreeable".to_string(),
                    x_min: 68.031,
                    x_max: 527.254,
                    y_min: 439.704,
                    y_max: 447.891,
                    height: 8.188,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "stability, the developed TAFPS can be integrated into fire suits to monitor the exercise training process and the external fire".to_string(),
                    x_min: 68.034,
                    x_max: 527.272,
                    y_min: 451.105,
                    y_max: 459.288,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "environment. This work offers a novel approach for fabricating all-fabric-based piezoresistive sensors in the future for fire".to_string(),
                    x_min: 68.034,
                    x_max: 527.263,
                    y_min: 462.556,
                    y_max: 470.739,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "prevention and fire alarms, with promising applications in fire protection, the Internet of Things, and smart apparel.".to_string(),
                    x_min: 68.034,
                    x_max: 491.236,
                    y_min: 474.007,
                    y_max: 482.190,
                    height: 8.183,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "all-fabric, piezoresistive sensor, multiple flame retardancy, agile fire-warning, high sensitivity".to_string(),
                    x_min: 68.034,
                    x_max: 429.346,
                    y_min: 490.985,
                    y_max: 499.024,
                    height: 8.039,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "Citation: Li W B, Zhang S, Ma S Q, et al.".to_string(),
                    x_min: 68.031,
                    x_max: 527.264,
                    y_min: 519.216,
                    y_max: 525.583,
                    height: 6.367,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "1 Introduction".to_string(),
                    x_min: 45.354,
                    x_max: 125.104,
                    y_min: 562.204,
                    y_max: 572.476,
                    height: 10.272,
                    words: Vec::new(),
                },
            ],
        };

        let title = choose_layout_title(&page.lines).expect("layout title");
        assert_eq!(
            title.text,
            "A multiple flame-retardant, early fire-warning, and highly sensitive thread-shaped all-fabric-based piezoresistive sensor"
        );
        assert_eq!(extract_layout_authors(&page.lines, Some(&title)).len(), 8);

        let abstract_candidate =
            extract_layout_unlabeled_abstract(std::slice::from_ref(&page), Some(1))
                .expect("unlabeled abstract");
        assert!(abstract_candidate
            .text
            .starts_with("In the artificial intelligence age"));
        assert!(abstract_candidate.text.contains("ammonium polyphosphate"));
        assert!(abstract_candidate.text.contains("smart apparel"));
        assert!(!abstract_candidate
            .text
            .contains("all-fabric, piezoresistive sensor"));
        assert_eq!(
            extract_layout_keywords(&[page], Some(1)),
            vec![
                "all-fabric",
                "piezoresistive sensor",
                "multiple flame retardancy",
                "agile fire-warning",
                "high sensitivity"
            ]
        );
    }

    #[test]
    fn author_markers_do_not_drop_last_author() {
        assert!(looks_like_author_marker_only_line("1,3*"));
        assert!(looks_like_author_marker_only_line("a,b,*"));
        let authors = split_authors(
            "Jie Zhu a, Yongtao Song a, Shuqi Ma a, Yuchao Yang b, Xueli Liu a, Tingyu Chen a,* , Zhenhua Jia a,*",
        );
        assert!(authors.iter().any(|value| value == "Tingyu Chen"));
        assert!(authors.iter().any(|value| value == "Zhenhua Jia"));
        assert_eq!(authors.len(), 7);
    }

    #[test]
    fn journal_url_is_not_a_journal_candidate() {
        let page = LayoutPage {
            page_number: 1,
            width: 600.0,
            height: 800.0,
            lines: vec![
                LayoutLine {
                    text: "Polymer Degradation and Stability 211 (2023) 110338".to_string(),
                    x_min: 30.0,
                    x_max: 320.0,
                    y_min: 22.0,
                    y_max: 34.0,
                    height: 12.0,
                    words: Vec::new(),
                },
                LayoutLine {
                    text: "www.journals.elsevier.com/polymer-degradation-and-stability".to_string(),
                    x_min: 30.0,
                    x_max: 330.0,
                    y_min: 80.0,
                    y_max: 90.0,
                    height: 10.0,
                    words: Vec::new(),
                },
            ],
        };
        assert_eq!(
            extract_layout_journal(&page, None),
            "Polymer Degradation and Stability"
        );
    }

    #[test]
    fn extracts_wrapped_ieee_index_terms() {
        let text = "Index Terms—Grip recognition system, piezoresistive\narray,multiple subgraphs, capsule network\n\nI. INTRODUCTION";
        assert_eq!(
            extract_keywords(text),
            vec![
                "Grip recognition system",
                "piezoresistive array",
                "multiple subgraphs",
                "capsule network",
            ]
        );
    }

    #[test]
    fn ieee_placeholder_year_is_not_inferred_from_research_fund() {
        let text = "IEEE SENSORS JOURNAL, VOL. XX, NO. XX, MONTH X, XXXX\nDeep-learning-assisted piezoresistive intelligent glove for pressure monitoring and object identification\nThis work was supported by the School research fund project (YKY-2023-33, YKY-2023-35).";
        assert!(extract_publication_year(text, "").is_none());
    }

    #[derive(Clone, Copy)]
    struct RealPdfExpectation {
        label: &'static str,
        sha256: &'static str,
        title_contains: &'static str,
        doi: &'static str,
        year: Option<i64>,
        journal_contains: &'static str,
        document_type: &'static str,
        author_count: Option<usize>,
        abstract_contains: &'static str,
        keyword_contains: &'static str,
    }

    fn sha256_file(path: &Path) -> String {
        use sha2::{Digest, Sha256};
        use std::io::Read as _;

        let mut file = File::open(path).expect("open regression PDF");
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer).expect("read regression PDF");
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        format!("{:x}", hasher.finalize())
    }

    fn locate_real_fixture(root: &Path, expected_hash: &str) -> Option<PathBuf> {
        walkdir::WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| entry.into_path())
            .filter(|path| {
                path.extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|value| value.eq_ignore_ascii_case("pdf"))
            })
            .find(|path| sha256_file(path) == expected_hash)
    }

    #[test]
    #[ignore = "requires the user-provided real PDF regression corpus and local Poppler tools"]
    fn real_pdf_regression_corpus() {
        let root = env::var("GRC_PDF_REGRESSION_DIR")
            .map(PathBuf::from)
            .expect("set GRC_PDF_REGRESSION_DIR to the directory containing the real PDF samples");
        let cache = tempfile::tempdir().expect("create regression cache");
        let expectations = [
            RealPdfExpectation {
                label: "Science China invalid-trailer PDF",
                sha256: "74e7b34ef6506c3ffd8953ae6d9114e6e7c77b104658eae2a183e45a92982fd7",
                title_contains: "A multiple flame-retardant, early fire-warning, and highly sensitive thread-shaped all-fabric-based piezoresistive sensor",
                doi: "10.1007/s11431-023-2533-8",
                year: Some(2024),
                journal_contains: "Technological Sciences",
                document_type: "article",
                author_count: Some(8),
                abstract_contains: "In the artificial intelligence age",
                keyword_contains: "all-fabric",
            },
            RealPdfExpectation {
                label: "Materials Letters 2025 multiline-title PDF",
                sha256: "27d4865a7ae4a845e6aa714d512d9a41f940b391e91169482062fa1e1ce3f92f",
                title_contains: "A highly flame retardant and early fire-warning aluminium silicate/amino-functionalized carbon nanotubes paper-based piezoresistive sensor",
                doi: "10.1016/j.matlet.2024.137950",
                year: Some(2025),
                journal_contains: "Materials Letters",
                document_type: "article",
                author_count: Some(6),
                abstract_contains: "measurement range of 9.20",
                keyword_contains: "Aluminium silicate paper",
            },
            RealPdfExpectation {
                label: "Materials Letters 2026 ToUnicode PDF",
                sha256: "8e1d80982d24f4e242acb586cf146510f541c52a65b68e1a8719bb7948d26f51",
                title_contains: "A novel fire-resistant piezoresistive sponge for monitoring infant sleep behaviors and realizing edge-hazard warnings",
                doi: "10.1016/j.matlet.2026.140093",
                year: Some(2026),
                journal_contains: "Materials Letters",
                document_type: "article",
                author_count: Some(7),
                abstract_contains: "Herein, a novel fire-resistant piezoresistive sponge",
                keyword_contains: "",
            },
            RealPdfExpectation {
                label: "Materials Letters 2025 ToUnicode PDF",
                sha256: "f9365eb7a0bbb85dbffab55a1335684b95c73ad32e6b864317e5f15fc7462f08",
                title_contains: "Multifunctional phytic acid/chitosan/polyvinyl acetate-coated polyurethane sponge with excellent flame retardancy",
                doi: "10.1016/j.matlet.2025.138657",
                year: Some(2025),
                journal_contains: "Materials Letters",
                document_type: "article",
                author_count: Some(5),
                abstract_contains: "novel multifunctional polyurethane",
                keyword_contains: "",
            },
            RealPdfExpectation {
                label: "Materials Letters 2023 author-tail PDF",
                sha256: "0bc410ebb3caf7a2888296db4677a85222f6df7d9d3a33713e28e22dd65cf815",
                title_contains: "A flexible carboxymethyl chitosan/aminated CNTs/cotton fabric piezoresistive sensor with flame retardancy and fire warning",
                doi: "10.1016/j.matlet.2022.133771",
                year: Some(2023),
                journal_contains: "Materials Letters",
                document_type: "article",
                author_count: Some(7),
                abstract_contains: "highly flame-retardant and sensitive fire-alarm piezoresistive sensor",
                keyword_contains: "",
            },
            RealPdfExpectation {
                label: "Polymer Degradation and Stability 2023 two-column PDF",
                sha256: "776553ed2c498f6cda008688625f76b3d98dc8a43b211e702f147444875fb86f",
                title_contains: "A highly flame-retardant, agile fire-alarming and ultrasensitive cotton fabric-based piezoresistive sensor for intelligent fire system",
                doi: "10.1016/j.polymdegradstab.2023.110338",
                year: Some(2023),
                journal_contains: "Polymer Degradation and Stability",
                document_type: "article",
                author_count: Some(8),
                abstract_contains: "With the high frequency of fires",
                keyword_contains: "",
            },
            RealPdfExpectation {
                label: "RSC document-XMP scope PDF",
                sha256: "2e09bcb856e56c42cd540d86336348c8c67f5bc78adb0b3b8b2a0a952e3836dd",
                title_contains: "Phytic acid-modified graphene/cobalt oxide nanocomposites",
                doi: "10.1039/d3nj00091e",
                year: Some(2023),
                journal_contains: "New Journal of Chemistry",
                document_type: "article",
                author_count: Some(6),
                abstract_contains: "Graphene oxide",
                keyword_contains: "",
            },
            RealPdfExpectation {
                label: "Composites Part B 2024 thesis-false-positive PDF",
                sha256: "38749eb37b89722b50836716d14440f507ec695606a690ec652283b0682cabee",
                title_contains: "An integrative warning-protection shear thickened composite sponge",
                doi: "10.1016/j.compositesb.2024.111466",
                year: Some(2024),
                journal_contains: "Composites Part B",
                document_type: "article",
                author_count: Some(8),
                abstract_contains: "mechanical shock and thermal damage",
                keyword_contains: "",
            },
            RealPdfExpectation {
                label: "IEEE manuscript placeholder-year PDF",
                sha256: "029573cde8f93baeddbd74c69c58c8d0deac36c8f4ca2f8f840e503b408430d8",
                title_contains: "Deep-learning-assisted piezoresistive intelligent glove for pressure monitoring and object identification",
                doi: "",
                year: None,
                journal_contains: "IEEE SENSORS JOURNAL",
                document_type: "article",
                author_count: None,
                abstract_contains: "Array tactile information processing capability",
                keyword_contains: "piezoresistive array",
            },
            RealPdfExpectation {
                label: "Chinese master's thesis",
                sha256: "2586e866d72c1b09d03e840bfcfdc6d0dc3d41fdf095e305e0039fd61647faa9",
                title_contains: "基于机器学习的柔性压阻键盘身份识别系统研究",
                doi: "",
                year: Some(2024),
                journal_contains: "北华航天工业学院",
                document_type: "thesis",
                author_count: Some(1),
                abstract_contains: "随着数字社会发展",
                keyword_contains: "",
            },
        ];

        for expected in expectations {
            let path = locate_real_fixture(&root, expected.sha256).unwrap_or_else(|| {
                panic!(
                    "missing real fixture: {} ({})",
                    expected.label, expected.sha256
                )
            });
            let detection = analyze_pdf(&path, cache.path())
                .unwrap_or_else(|error| panic!("{} failed to analyze: {error}", expected.label));

            assert!(
                normalize_compare(&detection.title.value)
                    .contains(&normalize_compare(expected.title_contains)),
                "{} title mismatch: {:?}",
                expected.label,
                detection.title.value
            );
            assert_eq!(
                normalize_doi(&detection.doi.value).to_lowercase(),
                expected.doi.to_lowercase(),
                "{} DOI mismatch",
                expected.label
            );
            assert_eq!(
                detection.year.value, expected.year,
                "{} year mismatch",
                expected.label
            );
            assert!(
                expected.journal_contains.is_empty()
                    || normalize_compare(&detection.journal.value)
                        .contains(&normalize_compare(expected.journal_contains)),
                "{} journal mismatch: {:?}",
                expected.label,
                detection.journal.value
            );
            assert_eq!(
                detection.document_type.value, expected.document_type,
                "{} document type mismatch",
                expected.label
            );
            if let Some(author_count) = expected.author_count {
                assert_eq!(
                    detection.authors.value.len(),
                    author_count,
                    "{} author count mismatch: {:?}",
                    expected.label,
                    detection.authors.value
                );
            }
            assert!(
                expected.abstract_contains.is_empty()
                    || normalize_compare(&detection.abstract_text.value)
                        .contains(&normalize_compare(expected.abstract_contains)),
                "{} abstract mismatch: {:?}",
                expected.label,
                detection.abstract_text.value
            );
            assert!(
                expected.keyword_contains.is_empty()
                    || detection.keywords.value.iter().any(|value| {
                        normalize_compare(value)
                            .contains(&normalize_compare(expected.keyword_contains))
                    }),
                "{} keyword mismatch: {:?}",
                expected.label,
                detection.keywords.value
            );
            if expected.sha256 == "74e7b34ef6506c3ffd8953ae6d9114e6e7c77b104658eae2a183e45a92982fd7"
            {
                let (page_count, has_text_layer) = inspect_pdf_with_poppler(&path)
                    .unwrap_or_else(|error| panic!("reader compatibility inspect failed: {error}"));
                assert_eq!(page_count, 9);
                assert!(has_text_layer);
                let first_page = extract_pdf_page_texts_with_poppler(&path, 1, 1)
                    .expect("reader compatibility first-page text");
                assert!(first_page.first().is_some_and(|(_, text)| {
                    text.contains("A multiple flame-retardant, early fire-warning")
                }));
            }
        }
    }

    #[test]
    fn rejects_fake_pdf_files() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let path = directory.path().join("fake.pdf");
        fs::write(&path, b"not a real PDF").expect("write fake PDF");
        assert!(validate_pdf_source(&path)
            .expect_err("fake PDF should be rejected")
            .contains("PDF 文件头"));
    }
}

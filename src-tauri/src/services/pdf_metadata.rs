use crate::{
    models::{PdfOcrWord, PdfToolStatus},
    services::external_process,
};
use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use uuid::Uuid;

const MAX_OCR_PAGE_TEXT_CHARS: usize = 120_000;
const MAX_OCR_WORDS_PER_PAGE: usize = 5_000;
const MIN_OCR_WORD_CONFIDENCE: f64 = 15.0;

fn extract_poppler_page_count(command: &Path, source: &Path) -> Result<i64, String> {
    let mut cmd = external_process::hidden_command(command);
    cmd.arg(source)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = external_process::output_with_timeout(
        cmd,
        std::time::Duration::from_secs(30),
        "pdfinfo 读取元信息",
    )?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let info = String::from_utf8_lossy(&output.stdout);
    for line in info.lines() {
        let Some((key, raw_value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("pages") {
            return Ok(raw_value.trim().parse::<i64>().unwrap_or(0));
        }
    }
    Ok(0)
}

pub(crate) fn inspect_pdf_with_poppler(source: &Path) -> Result<(i64, bool), String> {
    let pdfinfo = find_command("pdfinfo").ok_or_else(|| {
        "未检测到 pdfinfo，无法为原生解析失败的 PDF 建立阅读器页数信息".to_string()
    })?;
    let page_count = extract_poppler_page_count(&pdfinfo, source)?;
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
    let mut cmd = external_process::hidden_command(command);
    cmd.args(["-f", &start_arg, "-l", &end_arg, "-layout", "-enc", "UTF-8"])
        .arg(source)
        .arg("-")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let output = external_process::output_with_timeout(
        cmd,
        std::time::Duration::from_secs(60),
        "pdftotext 提取文字层",
    )?;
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

fn tesseract_languages(command: &Path) -> Vec<String> {
    let mut cmd = external_process::hidden_command(command);
    cmd.arg("--list-langs")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let Ok(output) = external_process::output_with_timeout(
        cmd,
        std::time::Duration::from_secs(15),
        "Tesseract 语言检测",
    ) else {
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
    let mut render_cmd = external_process::hidden_command(&pdftoppm);
    render_cmd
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
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let render = external_process::output_with_timeout(
        render_cmd,
        std::time::Duration::from_secs(60),
        "pdftoppm 渲染 OCR 页面",
    )?;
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
    let mut cmd = external_process::hidden_command(command);
    cmd.arg(image)
        .arg("stdout")
        .args(["-l", language, "--oem", "1", "--psm", "3", "tsv"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    external_process::output_with_timeout(
        cmd,
        std::time::Duration::from_secs(90),
        "Tesseract OCR 识别",
    )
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

fn normalize_extracted_text(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n")
}

fn meaningful_char_count(value: &str) -> usize {
    value
        .chars()
        .filter(|character| {
            character.is_alphanumeric() || matches!(*character as u32, 0x4E00..=0x9FFF)
        })
        .count()
}

fn unique_nonempty(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::<String>::new();
    values
        .into_iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .filter(|value| seen.insert(value.to_lowercase()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_chinese_plus_english_ocr_language() {
        let langs = vec!["eng".to_string(), "chi_sim".to_string()];
        assert_eq!(
            preferred_ocr_language(&langs),
            ("chi_sim+eng".to_string(), true)
        );
        let eng_only = vec!["eng".to_string()];
        assert_eq!(
            preferred_ocr_language(&eng_only),
            ("eng".to_string(), false)
        );
    }

    #[test]
    fn parses_tesseract_tsv_with_cjk_and_latin_spacing() {
        let tsv = "\
level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
1\t1\t0\t0\t0\t0\t0\t0\t1000\t2000\t-1\t
5\t1\t1\t1\t1\t1\t100\t200\t80\t40\t95\tHello
5\t1\t1\t1\t1\t2\t190\t200\t90\t40\t92\tworld
5\t1\t1\t1\t2\t1\t100\t260\t40\t40\t96\t中
5\t1\t1\t1\t2\t2\t140\t260\t40\t40\t96\t文
";
        let (text, words) = parse_tesseract_tsv(tsv).expect("parse tsv");
        assert_eq!(text, "Hello world\n中文");
        assert_eq!(words.len(), 4);
        assert!((words[0].left - 0.1).abs() < 1e-6);
        assert!((words[0].top - 0.1).abs() < 1e-6);
    }
}

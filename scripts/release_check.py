#!/usr/bin/env python3
from __future__ import annotations

import json
import re
from pathlib import Path
from project_schema import schema_version

ROOT = Path(__file__).resolve().parents[1]
errors: list[str] = []
warnings: list[str] = []
EXPECTED_APP_VERSION = str(json.loads((ROOT / "package.json").read_text(encoding="utf-8")).get("version", ""))
EXPECTED_SCHEMA_VERSION = schema_version(ROOT)


def require(relative: str) -> Path:
    path = ROOT / relative
    if not path.exists():
        errors.append(f"缺少发布必需文件：{relative}")
    return path


package_path = require("package.json")
cargo_path = require("src-tauri/Cargo.toml")
tauri_path = require("src-tauri/tauri.conf.json")
require("package-lock.json")
require("src-tauri/Cargo.lock")
require("src/pages/PdfReaderPage.tsx")
require("src/components/PdfEditorWorkspace.tsx")
require("src/components/PdfThumbnailNavigator.tsx")
require("src/lib/pdfMarkGeometry.ts")
require("src/lib/pdfWorkspace.ts")
require("src-tauri/src/services/mail_sync.rs")
require("src-tauri/src/services/oauth.rs")
require("src-tauri/src/services/credential_store.rs")
require("scripts/validate_project.py")
require("scripts/build_windows_release.ps1")
require("scripts/run_e1_validation.ps1")
require("scripts/cleanup_legacy_docs.ps1")
require("scripts/audit_query_plans.py")
require("scripts/run_v1_1_release_validation.ps1")
require("scripts/verify_release_artifacts.py")
require("scripts/project_schema.py")

MIGRATIONS = [path.name for path in sorted((ROOT / "src-tauri/migrations").glob("*.sql"))]
for version, filename in enumerate(MIGRATIONS, start=1):
    path = require(f"src-tauri/migrations/{filename}")
    if path.exists():
        source = path.read_text(encoding="utf-8")
        registration = re.compile(
            rf"schema_migrations\s*\([^)]*version[^)]*\)\s*VALUES\s*\(\s*{version}\s*[,)]",
            re.IGNORECASE | re.DOTALL,
        )
        if not registration.search(source):
            errors.append(f"迁移 {version:03d} 未登记数据库版本 {version}：{filename}")

CURRENT_DOCUMENTS = [
    "README.md",
    "docs/README.md",
    "docs/PRODUCT_BASELINE_V3.md",
    "docs/IMPLEMENTATION_STATUS_CURRENT.md",
    "docs/ARCHITECTURE.md",
    "docs/BUILD_WINDOWS.md",
    "docs/RELEASE_CHECKLIST.md",
    "docs/KNOWN_ISSUES.md",
    "docs/DOCUMENT_POLICY.md",
]
for document in CURRENT_DOCUMENTS:
    require(document)

legacy_root_markdown = sorted(path.name for path in ROOT.glob("*.md") if path.name != "README.md")
if legacy_root_markdown:
    errors.append(
        "项目根目录仍包含版本遗留 Markdown："
        + ", ".join(legacy_root_markdown)
        + "。请先运行 scripts\\cleanup_legacy_docs.ps1 -Mode Archive"
    )

versions: dict[str, str] = {}
try:
    package = json.loads(package_path.read_text(encoding="utf-8"))
    versions["package.json"] = str(package.get("version", ""))
    if package.get("packageManager") != "npm@11.12.1":
        warnings.append("packageManager 不是 npm@11.12.1，请确认锁文件由正式 Node/npm 环境生成")
    if package.get("dependencies", {}).get("pdfjs-dist") != "6.2.108":
        errors.append("pdfjs-dist 必须锁定为 6.2.108，避免 PDF Editor API 漂移")
except Exception as exc:
    errors.append(f"package.json 无效：{exc}")

try:
    cargo_text = cargo_path.read_text(encoding="utf-8")
    match = re.search(r'^version\s*=\s*"([^"]+)"', cargo_text, re.MULTILINE)
    versions["Cargo.toml"] = match.group(1) if match else ""
    if 'rust-version = "1.77.2"' not in cargo_text:
        errors.append("Cargo.toml 的 rust-version 必须保持 1.77.2")
except Exception as exc:
    errors.append(f"Cargo.toml 无效：{exc}")

try:
    tauri = json.loads(tauri_path.read_text(encoding="utf-8"))
    versions["tauri.conf.json"] = str(tauri.get("version", ""))
    if not str(tauri.get("$schema", "")).endswith("config/2"):
        errors.append("tauri.conf.json 不是 Tauri 2 配置")
    if not tauri.get("bundle", {}).get("active"):
        errors.append("Tauri bundle.active 必须为 true")
except Exception as exc:
    errors.append(f"tauri.conf.json 无效：{exc}")

non_empty_versions = {value for value in versions.values() if value}
if not re.fullmatch(r"\d+\.\d+\.\d+", EXPECTED_APP_VERSION):
    errors.append("package.json 应用版本必须为有效的三段发布版本号")
if len(non_empty_versions) != 1 or len(versions) != 3:
    errors.append(f"版本号不一致：{versions}")
if non_empty_versions != {EXPECTED_APP_VERSION}:
    errors.append(f"Release Candidate 应用版本必须为 {EXPECTED_APP_VERSION}：{versions}")

try:
    package_lock = json.loads((ROOT / "package-lock.json").read_text(encoding="utf-8"))
    lock_root_version = str(package_lock.get("version", ""))
    lock_package_version = str(package_lock.get("packages", {}).get("", {}).get("version", ""))
    if lock_root_version != EXPECTED_APP_VERSION or lock_package_version != EXPECTED_APP_VERSION:
        errors.append(
            "package-lock.json 根版本未与应用版本同步："
            f"root={lock_root_version!r}, package={lock_package_version!r}"
        )
except Exception as exc:
    errors.append(f"package-lock.json 无效：{exc}")

try:
    cargo_lock_text = (ROOT / "src-tauri/Cargo.lock").read_text(encoding="utf-8")
    local_package = re.search(
        r'\[\[package\]\]\nname = "g-research-cockpit"\nversion = "([^"]+)"',
        cargo_lock_text,
    )
    cargo_lock_version = local_package.group(1) if local_package else ""
    if cargo_lock_version != EXPECTED_APP_VERSION:
        errors.append(
            f"Cargo.lock 本地包版本未与应用版本同步：{cargo_lock_version or 'missing'}"
        )
except Exception as exc:
    errors.append(f"Cargo.lock 无效：{exc}")

feature_checks = {
    "src/components/PdfEditorWorkspace.tsx": [
        "MAX_CANVAS_PIXELS",
        "MAX_CONCURRENT_PAGE_RENDERS",
        "PAGE_RENDER_SCHEDULER",
        "visibilitychange",
    ],
    "src/lib/pdfMarkGeometry.ts": [
        "ocr-word-layer-v1",
        "ocr-word-layer-v2",
        "pdf-text-layer-v2",
    ],
    "src/lib/pdfWorkspace.ts": [
        "pdf_annotations_delete_batch",
        "pdf_annotations_append_to_literature_note",
        "pdf_annotations_export_markdown",
        "pdf_annotations_sync_to_source",
        "pdf_external_highlight_delete",
    ],
    "src/pages/PdfReaderPage.tsx": [
        "MAX_OCR_PAGE_LAYER_CACHE",
        "MAX_BATCH_ANNOTATIONS",
        "ocrCacheGenerationRef",
        "AnnotationSort",
        "createCombinedCard",
        'type ReaderTab = "search" | "marks";',
        'type ReadingMarkFilter = "all" | "bookmark" | PdfAnnotation["annotationType"];',
        "bookmarkMatchesAnnotation",
        "bookmarkRelations",
        "standaloneBookmarks",
        "checked={noteDraft.bookmarked}",
        "高亮并编辑标注",
        'data-mark-kind="bookmark"',
        "PDF_DEBUG_ENABLED = import.meta.env.DEV",
    ],
    "src-tauri/src/commands/pdf_reader.rs": [
        "pdf_annotations_delete_batch",
        "pdf_annotations_append_to_literature_note",
        "pdf_annotations_export_markdown",
        "pdf_annotations_sync_to_source",
        "pdf_external_highlight_delete",
        "pdf_bookmark_delete",
        "bookmark_state",
        "normalized_bookmark_ids",
        "page_mark_note_id",
    ],
    "src-tauri/src/services/mail_sync.rs": [
        "MAIL_SYNC_MAX_ATTEMPTS",
        "is_retryable_sync_error",
        "retry_delay",
        "wait_with_cancel",
    ],
    "src-tauri/src/services/export.rs": [
        '"mailBodiesIncluded": false',
        '"pdfTextIncluded": false',
        '"credentialsIncluded": false',
        '"absoluteDataPathsIncluded": false',
        "redact_diagnostic_message",
    ],
    "src-tauri/src/services/diagnostics.rs": [
        "FROM personal_files",
        "FROM competition_files",
        "personal_file_versions",
        "LATEST_SCHEMA_VERSION",
    ],
    "scripts/run_e1_validation.ps1": [
        '"--check"',
        'Get-Process -Name "g-research-cockpit"',
        "Windows file-lock error 5",
    ],
    "scripts/build_and_diagnose.ps1": [
        '$env:PYTHONUTF8 = "1"',
        '$env:PYTHONIOENCODING = "utf-8"',
    ],
}
for relative, tokens in feature_checks.items():
    path = require(relative)
    if not path.exists():
        continue
    source = path.read_text(encoding="utf-8", errors="replace")
    for token in tokens:
        if token not in source:
            errors.append(f"发布收尾能力缺失：{relative} -> {token}")

# Windows PowerShell 5.1-safe E1 validation uses ASCII-only English control text.
# Accept the historical Chinese label as well so older validated snapshots remain readable.
e1_validation_path = require("scripts/run_e1_validation.ps1")
if e1_validation_path.exists():
    e1_validation_source = e1_validation_path.read_text(encoding="utf-8", errors="replace")
    if "Rust format gate" not in e1_validation_source and "Rust 格式门禁" not in e1_validation_source:
        errors.append("发布收尾能力缺失：scripts/run_e1_validation.ps1 -> Rust format gate")

try:
    db_mod = (ROOT / "src-tauri/src/db/mod.rs").read_text(encoding="utf-8")
    if f"LATEST_SCHEMA_VERSION: i64 = {EXPECTED_SCHEMA_VERSION}" not in db_mod:
        errors.append(f"数据库最新版本必须为 {EXPECTED_SCHEMA_VERSION}")
    pdf_reader = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    if "PDF_DEBUG_ENABLED = true" in pdf_reader:
        errors.append("PDF Debug Monitor 不能在 Release 源码中硬编码启用")
    if "PDF_DEBUG_ENABLED = import.meta.env.DEV" not in pdf_reader:
        errors.append("PDF Debug Monitor 必须继续由 import.meta.env.DEV 控制")
except Exception as exc:
    errors.append(f"v1.1 Release guard 检查失败：{exc}")

for relative in ["src", "src-tauri/src"]:
    for path in (ROOT / relative).rglob("*"):
        if not path.is_file() or path.suffix not in {".ts", ".tsx", ".rs"}:
            continue
        source = path.read_text(encoding="utf-8", errors="replace")
        if "TODO_RELEASE_BLOCKER" in source or "FIXME_RELEASE_BLOCKER" in source:
            errors.append(f"存在发布阻断标记：{path.relative_to(ROOT)}")

# v1.1-J.3 keeps one annotation action surface for highlight + note + bookmark state.
try:
    pdf_reader_j3 = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    for forbidden in [
        'onClick={() => void toggleAnnotationBookmark(',
        '<Bookmark size={15} />建立相关书签',
        '<ScanText size={15} />高亮并建立书签',
        '<NotebookPen size={15} />编辑批注',
    ]:
        if forbidden in pdf_reader_j3:
            errors.append(f"v1.1-J.3 PDF 标注右键仍保留分裂操作：{forbidden}")
    for required in [
        'bookmarked: boolean;',
        'checked={noteDraft.bookmarked}',
        'bookmarked: event.target.checked',
        '高亮并编辑标注',
        '<NotebookPen size={15} />编辑标注',
    ]:
        if required not in pdf_reader_j3:
            errors.append(f"v1.1-J.3 PDF 统一标注编辑缺少：{required}")
except Exception as exc:
    errors.append(f"v1.1-J.3 PDF 统一标注发布检查失败：{exc}")

# v1.1-K closes annotation/bookmark partial-write paths and removes the obsolete J.1 API.
try:
    pdf_backend_k = (ROOT / "src-tauri/src/commands/pdf_reader.rs").read_text(encoding="utf-8")
    pdf_models_k = (ROOT / "src-tauri/src/models.rs").read_text(encoding="utf-8")
    lib_k = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    pdf_frontend_k = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    for forbidden in ["pdf_page_mark_save", "pdf_page_mark_delete", "PdfPageMarkSaveInput"]:
        if forbidden in pdf_backend_k or forbidden in pdf_models_k or forbidden in lib_k:
            errors.append(f"v1.1-K 仍保留废弃 PDF 页面标记 API：{forbidden}")
    for required in [
        "bookmark_state",
        "bookmark_id",
        "normalized_bookmark_ids",
    ]:
        if required not in pdf_backend_k and required not in pdf_models_k:
            errors.append(f"v1.1-K PDF 原子标注状态缺少：{required}")
    for required in [
        "bookmarkState: noteDraft.bookmarked",
        "bookmarkId: relatedBookmark?.id ?? null",
        "bookmarkIds,",
        "setSelectedAnnotationIds([]);",
    ]:
        if required not in pdf_frontend_k:
            errors.append(f"v1.1-K PDF 前端一致性保护缺少：{required}")
except Exception as exc:
    errors.append(f"v1.1-K PDF 数据一致性发布检查失败：{exc}")


# v1.1-L only marks Windows notifications delivered after the plugin call succeeds.
try:
    reminder_l = (ROOT / "src/components/ReminderHost.tsx").read_text(encoding="utf-8")
    topbar_l = (ROOT / "src/components/Topbar.tsx").read_text(encoding="utf-8")
    workflow_l = (ROOT / "src-tauri/src/commands/workflow.rs").read_text(encoding="utf-8")
    lib_l = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    for required in [
        "await sendNotification(notification)",
        "notifications_mark_delivered",
        "deliveredSessionRef",
    ]:
        if required not in reminder_l:
            errors.append(f"v1.1-L 通知可靠投递缺少：{required}")
    for required in [
        "WHERE delivered_at IS NULL",
        "fn mark_notifications_delivered",
        "pub fn notifications_mark_delivered",
    ]:
        if required not in workflow_l:
            errors.append(f"v1.1-L 通知 ACK 后端缺少：{required}")
    if "commands::workflow::notifications_mark_delivered" not in lib_l:
        errors.append("v1.1-L 通知 ACK Tauri 命令未注册")
    if 'globalThis.document.visibilityState === "visible"' not in topbar_l:
        errors.append("v1.1-L 顶部通知轮询未避开隐藏窗口")
except Exception as exc:
    errors.append(f"v1.1-L 通知投递发布检查失败：{exc}")

# v1.1-M hardens the final Windows release packaging path.
try:
    build_m = (ROOT / "scripts/build_windows_release.ps1").read_text(encoding="utf-8")
    verify_m = (ROOT / "scripts/verify_release_artifacts.py").read_text(encoding="utf-8")
    checklist_m = (ROOT / "docs/RELEASE_CHECKLIST.md").read_text(encoding="utf-8")
    for required in [
        "run_v1_1_release_validation.ps1",
        "Preserve previous installers before building",
        "release-manifest.json",
        "SHA256SUMS.txt",
        "verify_release_artifacts.py",
        "sourceRelativePath",
        "schemaVersion = $SchemaVersion",
    ]:
        if required not in build_m:
            errors.append(f"v1.1-M 最终 Windows 发布脚本缺少：{required}")
    if "sourceRoot =" in build_m:
        errors.append("v1.1-M 发布 manifest 不应继续写入本机绝对 sourceRoot")
    for required in [
        "RELEASE ARTIFACT VERIFICATION PASSED",
        "SHA256SUMS.txt",
        "sourceRoot",
        "sourceRelativePath",
        "Windows installer artifact",
    ]:
        if required not in verify_m:
            errors.append(f"v1.1-M 发布产物复核脚本缺少：{required}")
    for required in [
        "build_windows_release.ps1",
        "verify_release_artifacts.py",
        "SHA256SUMS.txt",
        "安装后首次启动",
        "升级安装",
        "保留用户数据卸载",
    ]:
        if required not in checklist_m:
            errors.append(f"v1.1-M Release Checklist 缺少：{required}")
except Exception as exc:
    errors.append(f"v1.1-M 最终发布硬化检查失败：{exc}")

if errors:
    print("RELEASE CHECK FAILED")
    for error in errors:
        print(f"- {error}")
    if warnings:
        print("WARNINGS")
        for warning in warnings:
            print(f"- {warning}")
    raise SystemExit(1)

print("RELEASE CHECK PASSED")
print(f"- Version: {next(iter(non_empty_versions))}")
print("- Lockfiles: present")
print("- Tauri 2 bundle config: present")
print(f"- SQLite migrations 001-{EXPECTED_SCHEMA_VERSION:03d}: present and registered")
print("- v1.1 application and lockfile versions: synchronized")
print("- PDF Debug Monitor release guard: DEV-only")
print("- v1.1-I unified PDF reading marks: present")
print("- v1.1-J.3 unified PDF annotation context/editor: present")
print("- v1.1-K annotation integrity and Windows lock preflight: present")
print("- v1.1-L acknowledged notification delivery: present")
print("- v1.1-M verified, privacy-safe Windows release packaging: present")
print("- PDF Editor C2-C7 final workflow/performance gates: present")
print("- Sanitized diagnostics export: present")
print("- Mail transient retry/backoff: present")
print("- Current documentation baseline: present")
if warnings:
    print("WARNINGS")
    for warning in warnings:
        print(f"- {warning}")

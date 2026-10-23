#!/usr/bin/env python3
from __future__ import annotations

import json
import os
import re
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path
from project_schema import schema_version

ROOT = Path(__file__).resolve().parents[1]
LATEST_SCHEMA_VERSION = schema_version(ROOT)
errors: list[str] = []
warnings: list[str] = []

required = [
    "package.json",
    "src/main.tsx",
    "src/App.tsx",
    "src-tauri/Cargo.toml",
    "src-tauri/tauri.conf.json",
    "src-tauri/src/lib.rs",
    "src-tauri/src/main.rs",
    "src-tauri/migrations/001_initial.sql",
    "src-tauri/migrations/002_search_trigram.sql",
    "src-tauri/migrations/003_data_safety.sql",
    "src-tauri/migrations/004_core_workflow.sql",
    "src-tauri/migrations/005_literature_metadata.sql",
    "src-tauri/migrations/006_literature_folders.sql",
    "src-tauri/migrations/007_literature_authors.sql",
    "src-tauri/migrations/008_quick_capture_inbox.sql",
    "src-tauri/migrations/009_unified_todo_list.sql",
    "src-tauri/migrations/010_physical_storage_and_capture_conversions.sql",
    "src-tauri/migrations/011_stage_bcd_completion.sql",
    "src-tauri/migrations/012_mail_manager.sql",
    "src-tauri/migrations/013_mail_receive_foundation.sql",
    "src-tauri/migrations/014_mail_sync_runtime.sql",
    "src-tauri/migrations/015_pdf_reader.sql",
    "src-tauri/migrations/016_project_file_folders.sql",
    "src-tauri/migrations/017_ep_file_list_index.sql",
    "src-tauri/migrations/018_ep_file_observation.sql",
    "src-tauri/migrations/019_ep_pdf_cache.sql",
    "src-tauri/migrations/020_ep_file_name_order.sql",
    "src-tauri/migrations/021_project_competitions.sql",
    "src-tauri/migrations/022_dynamic_project_file_categories.sql",
    "src-tauri/migrations/023_personal_files.sql",
    "src-tauri/migrations/024_independent_competition_files.sql",
    "src-tauri/migrations/025_independent_file_versions.sql",
    "src-tauri/migrations/026_query_plan_indexes.sql",
    "src-tauri/migrations/027_global_search_v2.sql",
    "src-tauri/migrations/028_pdf_annotation_bookmark_state.sql",
    "src-tauri/migrations/029_mail_attachment_personal_files.sql",
    "src-tauri/migrations/030_mail_compose_smtp.sql",
    "src-tauri/migrations/031_mail_compose_rich_text.sql",
    "src-tauri/migrations/032_mail_persistent_action_queue.sql",
    "src-tauri/migrations/033_mail_search_advanced.sql",
    "src-tauri/migrations/034_qq_calendar.sql",
    "src-tauri/migrations/035_qq_calendar_collections.sql",
    "src-tauri/src/services/independent_file_history.rs",
    "src-tauri/src/commands/competitions.rs",
    "src-tauri/src/commands/personal_files.rs",
    "src/pages/CompetitionProjectsPage.tsx",
    "src/pages/PersonalFilesPage.tsx",
    "src/pages/PdfReaderPage.tsx",
    "src/pages/project-detail/OverviewTab.tsx",
    "src/pages/project-detail/TasksTab.tsx",
    "src/components/PdfEditorWorkspace.tsx",
    "src/components/PdfThumbnailNavigator.tsx",
    "src-tauri/src/commands/pdf_reader.rs",
    "src-tauri/src/services/imap_action.rs",
    "src-tauri/src/services/imap_sync.rs",
    "src-tauri/src/services/mail_mime.rs",
    "src-tauri/src/services/mail_sync.rs",
    "src-tauri/src/services/oauth.rs",
    "src/components/TextEditor.tsx",
    "src/components/GlobalTooltip.tsx",
    "src/components/FloatingMenu.tsx",
    "src-tauri/src/services/storage.rs",
    "src-tauri/src/services/trash.rs",
    "src-tauri/src/services/pdf_metadata.rs",
    "src/lib/timezone.ts",
    "src/lib/confirm.ts",
    "src/lib/desktopBehavior.ts",
    "src/lib/mailHtml.ts",
    "src/lib/mailHtml.test.ts",
    "src/components/DesktopBehaviorHost.tsx",
    "src/hooks/useDesktopDialogLayer.ts",
    "src-tauri/src/services/timezone.rs",
    "src-tauri/src/services/diagnostics.rs",
    "src-tauri/src/services/export.rs",
    "src-tauri/src/services/data_reset.rs",
    "src-tauri/src/commands/workflow.rs",
    "src/components/ReminderHost.tsx",
    "src/components/AppErrorBoundary.tsx",
    "src/pages/MailManagerPage.tsx",
    "src-tauri/src/commands/mail.rs",
    "src-tauri/src/services/credential_store.rs",
    "src-tauri/src/services/imap_probe.rs",
    "scripts/release_check.py",
    "scripts/build_windows_release.ps1",
    "scripts/audit_query_plans.py",
    "scripts/verify_release_artifacts.py",
]
for rel in required:
    if not (ROOT / rel).exists():
        errors.append(f"缺少文件：{rel}")

# The initial migration is a bootstrap script. Re-running it after migration 009
# would recreate legacy Todo indexes that reference removed source/plan_date columns.
try:
    db_module = (ROOT / "src-tauri" / "src" / "db" / "mod.rs").read_text(
        encoding="utf-8"
    )
    if "fn migration_table_exists" not in db_module:
        errors.append("数据库迁移器缺少 schema_migrations 存在性检查")
    if "if !migration_table_exists(connection)?" not in db_module:
        errors.append("数据库迁移器未限制 001_initial.sql 仅在首次建库时执行")
    if "reopens_database_after_unified_todo_migration" not in db_module:
        errors.append("数据库迁移器缺少 Todo 统一迁移后的重启回归测试")
except Exception as exc:
    errors.append(f"数据库迁移器检查失败：{exc}")

try:
    package = json.loads((ROOT / "package.json").read_text(encoding="utf-8"))
    dependencies = package.get("dependencies", {})
    for dependency in ["react", "@tauri-apps/api", "react-router"]:
        if dependency not in dependencies:
            errors.append(f"package.json 缺少依赖：{dependency}")

    if "react-router-dom" in dependencies:
        errors.append("package.json 不应继续依赖 react-router-dom")

    if dependencies.get("react-router") != "8.3.0":
        errors.append("react-router 必须固定为 8.3.0")
except Exception as exc:
    errors.append(f"package.json 无效：{exc}")

try:
    cargo_toml = (ROOT / "src-tauri" / "Cargo.toml").read_text(encoding="utf-8")
    for token in [
        'lopdf = { version = "=0.34.0"',
        'regex = "1.11"',
        'encoding_rs = "0.8"',
        'indexmap = "=2.2.6"',
        'time = "=0.3.36"',
    ]:
        if token not in cargo_toml:
            errors.append(f"Cargo.toml 缺少 PDF 识别依赖或兼容性约束：{token}")
except Exception as exc:
    errors.append(f"Cargo.toml 读取失败：{exc}")

if not (ROOT / "package-lock.json").exists():
    warnings.append("尚未生成 package-lock.json，请运行 scripts\\refresh_lockfiles.ps1")
if not (ROOT / "src-tauri" / "Cargo.lock").exists():
    warnings.append("尚未生成 src-tauri\\Cargo.lock，请运行 scripts\\refresh_lockfiles.ps1")

try:
    config = json.loads(
        (ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8")
    )
    if not str(config.get("$schema", "")).endswith("config/2"):
        errors.append("tauri.conf.json 不是 Tauri 2 配置")
except Exception as exc:
    errors.append(f"tauri.conf.json 无效：{exc}")

try:
    with tempfile.TemporaryDirectory() as temp_dir:
        database_path = Path(temp_dir) / "validation.db"
        connection = sqlite3.connect(database_path)
        try:
            for migration in sorted((ROOT / "src-tauri" / "migrations").glob("*.sql")):
                connection.executescript(migration.read_text(encoding="utf-8"))

            tables = {
                row[0]
                for row in connection.execute(
                    "SELECT name FROM sqlite_master WHERE type IN ('table','view')"
                )
            }
            for table in [
                "projects",
                "tasks",
                "literature",
                "managed_files",
                "daily_reviews",
                "global_search",
                "global_search_v2",
                "backup_records",
                "experiment_files",
                "literature_folders",
                "mail_records",
                "mail_attachments",
                "mail_templates",
                "mail_accounts",
                "mail_folders",
                "mail_messages",
                "mail_message_attachments",
                "mail_action_queue",
                "mail_message_search",
                "mail_sync_runs",
                "literature_reading_states",
                "literature_bookmarks",
                "literature_annotations",
                "project_file_folders",
                "pdf_document_cache",
                "pdf_page_text_cache",
                "project_competitions",
                "project_competition_files",
                "project_file_categories",
                "personal_file_folders",
                "personal_files",
                "competition_file_folders",
                "competition_files",
                "personal_file_versions",
                "competition_file_versions",
            ]:
                if table not in tables:
                    errors.append(f"迁移后缺少数据表：{table}")

            version = connection.execute(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations"
            ).fetchone()[0]
            if version != LATEST_SCHEMA_VERSION:
                errors.append(f"数据库迁移版本应为 {LATEST_SCHEMA_VERSION}，实际为：{version}")

            managed_file_columns = {
                row[1] for row in connection.execute("PRAGMA table_info(managed_files)")
            }
            if "observed_mtime_ns" not in managed_file_columns:
                errors.append("迁移后 managed_files 缺少 observed_mtime_ns 字段")
            file_list_indexes = {
                row[1] for row in connection.execute("PRAGMA index_list(managed_files)")
            }
            for index_name in [
                "idx_managed_files_folder_modified",
                "idx_managed_files_folder_name",
            ]:
                if index_name not in file_list_indexes:
                    errors.append(f"迁移后缺少项目文件组合索引：{index_name}")
            project_folder_indexes = {
                row[1] for row in connection.execute("PRAGMA index_list(project_file_folders)")
            }
            if "idx_project_file_folders_parent_name" not in project_folder_indexes:
                errors.append("迁移后缺少项目文件夹名称排序索引")
            if "folder_id" not in managed_file_columns:
                errors.append("managed_files 缺少项目文件夹关联字段 folder_id")

            mail_attachment_columns = {
                row[1]
                for row in connection.execute("PRAGMA table_info(mail_message_attachments)")
            }
            if "personal_file_id" not in mail_attachment_columns:
                errors.append("迁移 029 后 mail_message_attachments 缺少 personal_file_id 字段")

            annotation_columns = {
                row[1] for row in connection.execute("PRAGMA table_info(literature_annotations)")
            }
            if "bookmarked" not in annotation_columns:
                errors.append("迁移 028 后 literature_annotations 缺少 bookmarked 字段")

            for table_name in ["personal_files", "competition_files"]:
                columns = {
                    row[1]
                    for row in connection.execute(f"PRAGMA table_info({table_name})")
                }
                for column in ["version_count", "current_hash", "observed_mtime_ns"]:
                    if column not in columns:
                        errors.append(f"迁移 025 后 {table_name} 缺少历史版本字段：{column}")

            pdf_cache_columns = {
                row[1] for row in connection.execute("PRAGMA table_info(pdf_document_cache)")
            }
            for column in ["file_size", "modified_ns", "indexed_pages", "index_complete", "index_source"]:
                if column not in pdf_cache_columns:
                    errors.append(f"pdf_document_cache 缺少字段：{column}")

            mail_template_count = connection.execute(
                "SELECT COUNT(*) FROM mail_templates"
            ).fetchone()[0]
            if mail_template_count < 3:
                errors.append("邮件管家默认模板未完整初始化")

            connection.execute(
                "INSERT INTO mail_accounts(id,display_name,email,provider,auth_type,imap_host,imap_port,security,username,credential_target) "
                "VALUES(?,?,?,?,?,?,?,?,?,?)",
                (
                    "mail-account-check",
                    "验证邮箱",
                    "research@example.com",
                    "custom",
                    "password",
                    "imap.example.com",
                    993,
                    "tls",
                    "research@example.com",
                    "GResearchCockpit/mail/mail-account-check",
                ),
            )
            connection.execute(
                "INSERT INTO mail_folders(id,account_id,remote_name,display_name,special_use) "
                "VALUES(?,?,?,?,?)",
                ("mail-folder-check", "mail-account-check", "INBOX", "收件箱", "inbox"),
            )
            connection.execute(
                "INSERT INTO mail_messages(id,account_id,folder_id,remote_uid,subject,sender_name,sender_email,preview,text_body) "
                "VALUES(?,?,?,?,?,?,?,?,?)",
                (
                    "mail-message-check",
                    "mail-account-check",
                    "mail-folder-check",
                    1,
                    "接收邮件验证",
                    "Researcher",
                    "sender@example.com",
                    "用于验证邮件搜索索引",
                    "邮件正文",
                ),
            )
            indexed_mail = connection.execute(
                "SELECT COUNT(*) FROM global_search "
                "WHERE entity_type='mail_message' AND entity_id='mail-message-check'"
            ).fetchone()[0]
            if indexed_mail != 1:
                errors.append("接收邮件未写入全局搜索索引")
            fts_mail = connection.execute(
                "SELECT COUNT(*) FROM mail_message_search WHERE mail_message_search MATCH ?",
                ("接收邮件",),
            ).fetchone()[0]
            if fts_mail != 1:
                errors.append("邮件本地全文搜索索引未建立")
            connection.execute(
                "UPDATE mail_messages SET subject='接收邮件验证已更新' "
                "WHERE id='mail-message-check'"
            )
            updated_title = connection.execute(
                "SELECT title FROM global_search "
                "WHERE entity_type='mail_message' AND entity_id='mail-message-check'"
            ).fetchone()
            if updated_title is None or updated_title[0] != "接收邮件验证已更新":
                errors.append("接收邮件更新后全局搜索索引未同步")
            connection.execute("DELETE FROM mail_messages WHERE id='mail-message-check'")
            deleted_mail_index = connection.execute(
                "SELECT COUNT(*) FROM global_search "
                "WHERE entity_type='mail_message' AND entity_id='mail-message-check'"
            ).fetchone()[0]
            if deleted_mail_index != 0:
                errors.append("接收邮件删除后全局搜索索引未清理")

            connection.execute(
                "INSERT INTO projects(id,name) VALUES('project-literature-check','关联显示验证')"
            )
            connection.execute(
                "INSERT INTO literature(id,title,first_author,journal,file_path) "
                "VALUES('literature-project-check','关联文献验证','Tester','Validation Journal','knowledge/literature/test.pdf')"
            )
            connection.execute(
                "INSERT INTO literature_projects(literature_id,project_id) "
                "VALUES('literature-project-check','project-literature-check')"
            )
            linked_title = connection.execute(
                "SELECT l.title FROM literature l "
                "JOIN literature_projects lp ON lp.literature_id=l.id "
                "WHERE lp.project_id='project-literature-check'"
            ).fetchone()
            if linked_title is None or linked_title[0] != "关联文献验证":
                errors.append("项目与知识库文献关联无法从项目侧查询")
            connection.execute(
                "DELETE FROM literature_projects "
                "WHERE literature_id='literature-project-check' "
                "AND project_id='project-literature-check'"
            )
            linked_count = connection.execute(
                "SELECT COUNT(*) FROM literature_projects "
                "WHERE literature_id='literature-project-check' "
                "AND project_id='project-literature-check'"
            ).fetchone()[0]
            if linked_count != 0:
                errors.append("项目文献关联取消失败")

            experiment_columns = {
                row[1] for row in connection.execute("PRAGMA table_info(experiments)")
            }
            if "content_markdown" not in experiment_columns:
                errors.append("experiments 表缺少兼容字段 content_markdown")

            quick_capture_columns = {
                row[1] for row in connection.execute("PRAGMA table_info(quick_captures)")
            }
            for column in ["updated_at", "processed_at"]:
                if column not in quick_capture_columns:
                    errors.append(f"quick_captures 表缺少字段：{column}")

            todo_columns = {
                row[1] for row in connection.execute("PRAGMA table_info(todos)")
            }
            for legacy_column in ["source", "plan_date"]:
                if legacy_column in todo_columns:
                    errors.append(f"todos 表仍包含旧分类字段：{legacy_column}")
            for column in ["id", "title", "pinned", "completed", "completed_at", "created_at", "updated_at"]:
                if column not in todo_columns:
                    errors.append(f"todos 表缺少字段：{column}")

            literature_columns = {
                row[1] for row in connection.execute("PRAGMA table_info(literature)")
            }
            for column in [
                "authors",
                "journal",
                "doi",
                "abstract_text",
                "keywords",
                "document_type",
                "recognition_confidence",
                "recognition_warnings",
                "recognition_metadata",
                "folder_id",
                "author_details",
            ]:
                if column not in literature_columns:
                    errors.append(f"literature 表缺少字段：{column}")

            integrity = connection.execute("PRAGMA integrity_check").fetchone()[0]
            if integrity != "ok":
                errors.append(f"SQLite 完整性检查失败：{integrity}")
            foreign_key_errors = list(connection.execute("PRAGMA foreign_key_check"))
            if foreign_key_errors:
                errors.append(f"SQLite 外键检查失败：{foreign_key_errors}")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 迁移失败：{exc}")

# Verify migration 020 upgrades an existing 019 database without changing file records.
try:
    with tempfile.TemporaryDirectory() as tmp:
        upgrade_database = Path(tmp) / "ep-a-upgrade.db"
        connection = sqlite3.connect(upgrade_database)
        connection.execute("PRAGMA foreign_keys=ON")
        try:
            migrations = sorted((ROOT / "src-tauri" / "migrations").glob("*.sql"))
            for migration in migrations[:19]:
                connection.executescript(migration.read_text(encoding="utf-8"))
            connection.execute(
                "INSERT INTO projects(id,name) VALUES(?,?)",
                ("ep-a-project", "E-P-A migration check"),
            )
            connection.execute(
                "INSERT INTO project_file_folders(id,project_id,category,name) VALUES(?,?,?,?)",
                ("ep-a-folder", "ep-a-project", "project_materials", "资料"),
            )
            connection.execute(
                "INSERT INTO managed_files(id,project_id,category,folder_id,display_name,relative_path) VALUES(?,?,?,?,?,?)",
                (
                    "ep-a-file",
                    "ep-a-project",
                    "project_materials",
                    "ep-a-folder",
                    "样例.txt",
                    "projects/sample.txt",
                ),
            )
            connection.executescript(migrations[19].read_text(encoding="utf-8"))
            preserved = connection.execute(
                "SELECT COUNT(*) FROM managed_files WHERE id='ep-a-file' AND folder_id='ep-a-folder'"
            ).fetchone()[0]
            if preserved != 1:
                errors.append("迁移 020 升级后受管文件或文件夹关联丢失")
            version = connection.execute(
                "SELECT COALESCE(MAX(version),0) FROM schema_migrations"
            ).fetchone()[0]
            if version != 20:
                errors.append(f"迁移 020 升级后版本异常：{version}")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 迁移 020 升级检查失败：{exc}")


# Verify migration 021 adds competition projects without changing managed files.
try:
    with tempfile.TemporaryDirectory() as tmp:
        upgrade_database = Path(tmp) / "competition-upgrade.db"
        connection = sqlite3.connect(upgrade_database)
        connection.execute("PRAGMA foreign_keys=ON")
        try:
            migrations = sorted((ROOT / "src-tauri" / "migrations").glob("*.sql"))
            for migration in migrations[:20]:
                connection.executescript(migration.read_text(encoding="utf-8"))
            connection.execute(
                "INSERT INTO projects(id,name) VALUES(?,?)",
                ("competition-project", "竞赛项目迁移检查"),
            )
            connection.execute(
                "INSERT INTO managed_files(id,project_id,category,display_name,relative_path) VALUES(?,?,?,?,?)",
                (
                    "competition-code-file",
                    "competition-project",
                    "code_models",
                    "solution.zip",
                    "projects/solution.zip",
                ),
            )
            connection.executescript(migrations[20].read_text(encoding="utf-8"))
            connection.execute(
                "INSERT INTO project_competitions(id,project_id,name) VALUES(?,?,?)",
                ("competition-entry", "competition-project", "软件设计竞赛"),
            )
            connection.execute(
                "INSERT INTO project_competition_files(competition_id,managed_file_id,file_role) VALUES(?,?,?)",
                ("competition-entry", "competition-code-file", "code"),
            )
            version = connection.execute(
                "SELECT COALESCE(MAX(version),0) FROM schema_migrations"
            ).fetchone()[0]
            if version != 21:
                errors.append(f"迁移 021 升级后版本异常：{version}")
            connection.execute(
                "DELETE FROM project_competitions WHERE id='competition-entry'"
            )
            file_count = connection.execute(
                "SELECT COUNT(*) FROM managed_files WHERE id='competition-code-file'"
            ).fetchone()[0]
            link_count = connection.execute(
                "SELECT COUNT(*) FROM project_competition_files"
            ).fetchone()[0]
            if file_count != 1 or link_count != 0:
                errors.append("删除竞赛项目时未正确保留项目文件或清理附件关联")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 迁移 021 升级检查失败：{exc}")

# Migration 022 must preserve populated legacy categories while removing empty defaults from the UI registry.
try:
    with tempfile.TemporaryDirectory() as temp_dir:
        db_path = Path(temp_dir) / "migration_022.sqlite3"
        connection = sqlite3.connect(db_path)
        try:
            migrations = sorted((ROOT / "src-tauri" / "migrations").glob("*.sql"))
            for migration in migrations[:21]:
                connection.executescript(migration.read_text(encoding="utf-8"))
            connection.execute(
                "INSERT INTO projects(id,name) VALUES(?,?)",
                ("category-project", "分类迁移检查"),
            )
            connection.execute(
                "INSERT INTO managed_files(id,project_id,category,display_name,relative_path) VALUES(?,?,?,?,?)",
                (
                    "legacy-code-file",
                    "category-project",
                    "code_models",
                    "legacy.zip",
                    "projects/category-project/代码与模型/legacy.zip",
                ),
            )
            connection.executescript(migrations[21].read_text(encoding="utf-8"))
            version = connection.execute(
                "SELECT COALESCE(MAX(version),0) FROM schema_migrations"
            ).fetchone()[0]
            if version != 22:
                errors.append(f"迁移 022 升级后版本异常：{version}")
            categories = connection.execute(
                "SELECT category_key,display_name FROM project_file_categories WHERE project_id=? AND is_hidden=0 ORDER BY category_key",
                ("category-project",),
            ).fetchall()
            if categories != [("code_models", "代码与模型")]:
                errors.append(f"迁移 022 未正确保留有内容的旧分类：{categories}")
            indexes = {
                row[1] for row in connection.execute("PRAGMA index_list(project_file_categories)")
            }
            for index_name in [
                "idx_project_file_categories_name",
                "idx_project_file_categories_storage",
                "idx_project_file_categories_order",
            ]:
                if index_name not in indexes:
                    errors.append(f"迁移 022 缺少项目文件分类索引：{index_name}")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 迁移 022 升级检查失败：{exc}")

# Migration 023 adds personal-file storage and the hidden experiment attachment category.
try:
    with tempfile.TemporaryDirectory() as temp_dir:
        db_path = Path(temp_dir) / "migration_023.sqlite3"
        connection = sqlite3.connect(db_path)
        try:
            connection.execute("PRAGMA foreign_keys=ON")
            migrations = sorted((ROOT / "src-tauri" / "migrations").glob("*.sql"))
            for migration in migrations[:22]:
                connection.executescript(migration.read_text(encoding="utf-8"))
            connection.execute(
                "INSERT INTO projects(id,name) VALUES(?,?)",
                ("personal-project", "个人文件迁移检查"),
            )
            connection.executescript(migrations[22].read_text(encoding="utf-8"))
            version = connection.execute(
                "SELECT COALESCE(MAX(version),0) FROM schema_migrations"
            ).fetchone()[0]
            if version != 23:
                errors.append(f"迁移 023 升级后版本异常：{version}")
            tables = {
                row[0]
                for row in connection.execute(
                    "SELECT name FROM sqlite_master WHERE type='table'"
                )
            }
            for table_name in ["personal_file_folders", "personal_files"]:
                if table_name not in tables:
                    errors.append(f"迁移 023 缺少个人文件数据表：{table_name}")
            hidden_experiment = connection.execute(
                "SELECT COUNT(*) FROM project_file_categories "
                "WHERE project_id=? AND category_key='experiment_data' AND is_hidden=1",
                ("personal-project",),
            ).fetchone()[0]
            if hidden_experiment != 1:
                errors.append("迁移 023 未为已有科研项目补齐隐藏实验附件分类")
            folder_indexes = {
                row[1] for row in connection.execute("PRAGMA index_list(personal_file_folders)")
            }
            file_indexes = {
                row[1] for row in connection.execute("PRAGMA index_list(personal_files)")
            }
            if "idx_personal_file_folders_parent_order" not in folder_indexes:
                errors.append("迁移 023 缺少个人文件夹名称索引")
            if "idx_personal_files_folder_name" not in file_indexes:
                errors.append("迁移 023 缺少个人文件名称索引")
            if connection.execute("PRAGMA foreign_key_check").fetchall():
                errors.append("迁移 023 外键检查失败")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 迁移 023 升级检查失败：{exc}")

# Migration 024 makes competition projects independent and adds nested competition-code storage.
try:
    with tempfile.TemporaryDirectory() as temp_dir:
        db_path = Path(temp_dir) / "migration_024.sqlite3"
        connection = sqlite3.connect(db_path)
        try:
            connection.execute("PRAGMA foreign_keys=ON")
            migrations = sorted((ROOT / "src-tauri" / "migrations").glob("*.sql"))
            for migration in migrations[:23]:
                connection.executescript(migration.read_text(encoding="utf-8"))
            connection.execute(
                "INSERT INTO projects(id,name) VALUES(?,?)",
                ("legacy-competition-project", "旧科研项目"),
            )
            connection.execute(
                "INSERT INTO managed_files(id,project_id,category,display_name,relative_path) VALUES(?,?,?,?,?)",
                (
                    "legacy-competition-code",
                    "legacy-competition-project",
                    "code_models",
                    "solution.zip",
                    "projects/legacy-competition-project/代码与模型/solution.zip",
                ),
            )
            connection.execute(
                "INSERT INTO project_competitions(id,project_id,name) VALUES(?,?,?)",
                ("legacy-competition", "legacy-competition-project", "旧竞赛项目"),
            )
            connection.execute(
                "INSERT INTO project_competition_files(competition_id,managed_file_id,file_role) VALUES(?,?,?)",
                ("legacy-competition", "legacy-competition-code", "code"),
            )
            connection.executescript(migrations[23].read_text(encoding="utf-8"))
            version = connection.execute(
                "SELECT COALESCE(MAX(version),0) FROM schema_migrations"
            ).fetchone()[0]
            if version != 24:
                errors.append(f"迁移 024 升级后版本异常：{version}")
            columns = {
                row[1]
                for row in connection.execute("PRAGMA table_info(project_competitions)")
            }
            if "project_id" in columns:
                errors.append("迁移 024 后竞赛项目仍依赖科研项目 project_id")
            tables = {
                row[0]
                for row in connection.execute(
                    "SELECT name FROM sqlite_master WHERE type='table'"
                )
            }
            for table_name in ["competition_file_folders", "competition_files"]:
                if table_name not in tables:
                    errors.append(f"迁移 024 缺少独立竞赛文件数据表：{table_name}")
            legacy_link = connection.execute(
                "SELECT COUNT(*) FROM project_competition_files WHERE competition_id='legacy-competition'"
            ).fetchone()[0]
            if legacy_link != 1:
                errors.append("迁移 024 未保留旧竞赛附件关联供运行时安全复制")
            competition_name = connection.execute(
                "SELECT name FROM project_competitions WHERE id='legacy-competition'"
            ).fetchone()
            if competition_name != ("旧竞赛项目",):
                errors.append("迁移 024 未保留旧竞赛项目记录")
            if connection.execute("PRAGMA foreign_key_check").fetchall():
                errors.append("迁移 024 外键检查失败")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 迁移 024 升级检查失败：{exc}")

# Migration 025 adds three-version history for personal files and competition code files.
try:
    with tempfile.TemporaryDirectory() as temp_dir:
        db_path = Path(temp_dir) / "migration_025.sqlite3"
        connection = sqlite3.connect(db_path)
        try:
            connection.execute("PRAGMA foreign_keys=ON")
            migrations = sorted((ROOT / "src-tauri" / "migrations").glob("*.sql"))
            for migration in migrations[:24]:
                connection.executescript(migration.read_text(encoding="utf-8"))
            connection.execute(
                "INSERT INTO personal_files(id,display_name,relative_path,extension,size_bytes) "
                "VALUES(?,?,?,?,?)",
                ("personal-025", "notes.txt", "personal-files/notes.txt", "txt", 12),
            )
            connection.execute(
                "INSERT INTO project_competitions(id,name) VALUES(?,?)",
                ("competition-025", "版本测试竞赛"),
            )
            connection.execute(
                "INSERT INTO competition_files("
                "id,competition_id,file_role,display_name,relative_path,extension,size_bytes"
                ") VALUES(?,?,?,?,?,?,?)",
                (
                    "code-025",
                    "competition-025",
                    "code",
                    "main.rs",
                    "competition-files/competition-025/code/main.rs",
                    "rs",
                    20,
                ),
            )
            connection.executescript(migrations[24].read_text(encoding="utf-8"))
            version = connection.execute(
                "SELECT COALESCE(MAX(version),0) FROM schema_migrations"
            ).fetchone()[0]
            if version != 25:
                errors.append(f"迁移 025 升级后版本异常：{version}")
            for table_name in ["personal_file_versions", "competition_file_versions"]:
                exists = connection.execute(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?",
                    (table_name,),
                ).fetchone()[0]
                if exists != 1:
                    errors.append(f"迁移 025 缺少独立文件历史表：{table_name}")
            for table_name in ["personal_files", "competition_files"]:
                columns = {
                    row[1]
                    for row in connection.execute(f"PRAGMA table_info({table_name})")
                }
                for column in ["version_count", "current_hash", "observed_mtime_ns"]:
                    if column not in columns:
                        errors.append(f"迁移 025 后 {table_name} 缺少字段：{column}")
            if connection.execute(
                "SELECT display_name FROM personal_files WHERE id='personal-025'"
            ).fetchone() != ("notes.txt",):
                errors.append("迁移 025 改变了已有个人文件记录")
            if connection.execute(
                "SELECT display_name FROM competition_files WHERE id='code-025'"
            ).fetchone() != ("main.rs",):
                errors.append("迁移 025 改变了已有竞赛代码记录")
            if connection.execute("PRAGMA foreign_key_check").fetchall():
                errors.append("迁移 025 外键检查失败")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 迁移 025 升级检查失败：{exc}")


# Verify migration 005 upgrades pre-existing literature safely.
try:
    with tempfile.TemporaryDirectory() as tmp:
        legacy_database = Path(tmp) / "legacy.db"
        connection = sqlite3.connect(legacy_database)
        try:
            for migration_name in [
                "001_initial.sql",
                "002_search_trigram.sql",
                "003_data_safety.sql",
                "004_core_workflow.sql",
            ]:
                connection.executescript(
                    (ROOT / "src-tauri" / "migrations" / migration_name).read_text(
                        encoding="utf-8"
                    )
                )
            connection.execute(
                "INSERT INTO literature(id,title,first_author,file_path) VALUES(?,?,?,?)",
                ("legacy-lit", "Legacy Paper", "Alice", "knowledge/literature/legacy.pdf"),
            )
            connection.executescript(
                (ROOT / "src-tauri" / "migrations" / "005_literature_metadata.sql").read_text(
                    encoding="utf-8"
                )
            )
            row = connection.execute(
                "SELECT authors,document_type,recognition_warnings,recognition_metadata "
                "FROM literature WHERE id='legacy-lit'"
            ).fetchone()
            if row is None:
                errors.append("迁移 005 后历史文献丢失")
            else:
                authors, document_type, recognition_warnings, recognition_metadata = row
                if json.loads(authors) != ["Alice"]:
                    errors.append("迁移 005 未将历史第一作者写入 authors")
                if document_type != "other":
                    errors.append("迁移 005 的历史文献类型默认值应为 other")
                if not json.loads(recognition_warnings):
                    errors.append("迁移 005 未标记历史文献需要人工核对")
                if json.loads(recognition_metadata).get("legacy") != 1:
                    errors.append("迁移 005 未保存历史文献标记")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 历史文献升级检查失败：{exc}")

# Verify migration 006 preserves existing literature and enables nested folders.
try:
    with tempfile.TemporaryDirectory() as tmp:
        legacy_database = Path(tmp) / "folders-upgrade.db"
        connection = sqlite3.connect(legacy_database)
        connection.execute("PRAGMA foreign_keys=ON")
        try:
            for migration_name in [
                "001_initial.sql",
                "002_search_trigram.sql",
                "003_data_safety.sql",
                "004_core_workflow.sql",
                "005_literature_metadata.sql",
            ]:
                connection.executescript(
                    (ROOT / "src-tauri" / "migrations" / migration_name).read_text(encoding="utf-8")
                )
            connection.execute(
                "INSERT INTO literature(id,title,first_author) VALUES(?,?,?)",
                ("folder-lit", "Folder Paper", "Alice"),
            )
            connection.executescript(
                (ROOT / "src-tauri" / "migrations" / "006_literature_folders.sql").read_text(encoding="utf-8")
            )
            connection.execute(
                "INSERT INTO literature_folders(id,name,parent_id,position) VALUES('root','柔性传感器',NULL,0)"
            )
            connection.execute(
                "INSERT INTO literature_folders(id,name,parent_id,position) VALUES('child','湿度传感','root',0)"
            )
            connection.execute(
                "UPDATE literature SET folder_id='child' WHERE id='folder-lit'"
            )
            row = connection.execute(
                "SELECT folder_id FROM literature WHERE id='folder-lit'"
            ).fetchone()
            if row != ("child",):
                errors.append("迁移 006 后文献无法归入嵌套文件夹")
            connection.execute("DELETE FROM literature_folders WHERE id='root'")
            row = connection.execute(
                "SELECT folder_id FROM literature WHERE id='folder-lit'"
            ).fetchone()
            if row != (None,):
                errors.append("删除文件夹后文献未安全回到未分类")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 文献文件夹升级检查失败：{exc}")

# Verify migration 007 adds structured author metadata without changing legacy author names.
try:
    with tempfile.TemporaryDirectory() as tmp:
        legacy_database = Path(tmp) / "author-upgrade.db"
        connection = sqlite3.connect(legacy_database)
        try:
            for migration_name in [
                "001_initial.sql",
                "002_search_trigram.sql",
                "003_data_safety.sql",
                "004_core_workflow.sql",
                "005_literature_metadata.sql",
                "006_literature_folders.sql",
            ]:
                connection.executescript(
                    (ROOT / "src-tauri" / "migrations" / migration_name).read_text(encoding="utf-8")
                )
            connection.execute(
                "INSERT INTO literature(id,title,first_author,authors) VALUES(?,?,?,?)",
                ("author-lit", "Author Paper", "Alice", json.dumps(["Alice", "Bob"])),
            )
            connection.executescript(
                (ROOT / "src-tauri" / "migrations" / "007_literature_authors.sql").read_text(encoding="utf-8")
            )
            row = connection.execute(
                "SELECT authors,author_details FROM literature WHERE id='author-lit'"
            ).fetchone()
            if row is None:
                errors.append("迁移 007 后历史文献丢失")
            else:
                authors, author_details = row
                if json.loads(authors) != ["Alice", "Bob"]:
                    errors.append("迁移 007 改变了历史作者顺序")
                if json.loads(author_details) != []:
                    errors.append("迁移 007 的结构化作者默认值应为空数组")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 结构化作者升级检查失败：{exc}")


# Verify migration 008 preserves existing captures and keeps global search synchronized.
try:
    with tempfile.TemporaryDirectory() as tmp:
        legacy_database = Path(tmp) / "quick-capture-upgrade.db"
        connection = sqlite3.connect(legacy_database)
        try:
            for migration_name in [
                "001_initial.sql",
                "002_search_trigram.sql",
                "003_data_safety.sql",
                "004_core_workflow.sql",
                "005_literature_metadata.sql",
                "006_literature_folders.sql",
                "007_literature_authors.sql",
            ]:
                connection.executescript(
                    (ROOT / "src-tauri" / "migrations" / migration_name).read_text(encoding="utf-8")
                )
            connection.execute(
                "INSERT INTO quick_captures(id,content,category,processed) VALUES(?,?,?,?)",
                ("legacy-capture", "# 灵感\n检查实验方案", "experiment", 0),
            )
            connection.executescript(
                (ROOT / "src-tauri" / "migrations" / "008_quick_capture_inbox.sql").read_text(encoding="utf-8")
            )
            row = connection.execute(
                "SELECT content,category,processed,updated_at,processed_at "
                "FROM quick_captures WHERE id='legacy-capture'"
            ).fetchone()
            if row is None:
                errors.append("迁移 008 后历史快速记录丢失")
            else:
                content, category, processed, updated_at, processed_at = row
                if content != "# 灵感\n检查实验方案" or category != "experiment" or processed != 0:
                    errors.append("迁移 008 改变了历史快速记录内容或状态")
                if not updated_at or processed_at is not None:
                    errors.append("迁移 008 未正确初始化更新时间或处理时间")
            search_row = connection.execute(
                "SELECT title,subtitle FROM global_search "
                "WHERE entity_type='quick_capture' AND entity_id='legacy-capture'"
            ).fetchone()
            if search_row is None or search_row[1] != "experiment":
                errors.append("迁移 008 未将历史快速记录加入全局搜索")
            connection.execute(
                "UPDATE quick_captures SET content='更新后的记录',category='code' "
                "WHERE id='legacy-capture'"
            )
            search_row = connection.execute(
                "SELECT title,subtitle FROM global_search "
                "WHERE entity_type='quick_capture' AND entity_id='legacy-capture'"
            ).fetchone()
            if search_row != ("更新后的记录", "code"):
                errors.append("快速记录更新后全局搜索索引未同步")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite 快速记录升级检查失败：{exc}")

# Verify migration 009 preserves all legacy todos while removing daily/long-term coupling.
try:
    with tempfile.TemporaryDirectory() as tmp:
        legacy_database = Path(tmp) / "todo-upgrade.db"
        connection = sqlite3.connect(legacy_database)
        try:
            for migration_name in [
                "001_initial.sql",
                "002_search_trigram.sql",
                "003_data_safety.sql",
                "004_core_workflow.sql",
                "005_literature_metadata.sql",
                "006_literature_folders.sql",
                "007_literature_authors.sql",
                "008_quick_capture_inbox.sql",
            ]:
                connection.executescript(
                    (ROOT / "src-tauri" / "migrations" / migration_name).read_text(encoding="utf-8")
                )
            connection.execute(
                "INSERT INTO todos(id,title,source,plan_date,pinned,completed,completed_at) "
                "VALUES(?,?,?,?,?,?,?)",
                ("daily", "旧日计划", "daily_plan", "2026-08-04", 0, 0, None),
            )
            connection.execute(
                "INSERT INTO todos(id,title,source,plan_date,pinned,completed,completed_at) "
                "VALUES(?,?,?,?,?,?,datetime('now'))",
                ("long", "旧长期待办", "long_term", None, 1, 1),
            )
            connection.executescript(
                (ROOT / "src-tauri" / "migrations" / "009_unified_todo_list.sql").read_text(encoding="utf-8")
            )
            rows = connection.execute(
                "SELECT id,title,pinned,completed FROM todos ORDER BY id"
            ).fetchall()
            if rows != [
                ("daily", "旧日计划", 0, 0),
                ("long", "旧长期待办", 1, 1),
            ]:
                errors.append("迁移 009 未完整保留历史日计划和长期待办")
            todo_columns = {
                row[1] for row in connection.execute("PRAGMA table_info(todos)")
            }
            if "source" in todo_columns or "plan_date" in todo_columns:
                errors.append("迁移 009 未移除 Todo 分类和日期耦合字段")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"SQLite Todo 统一升级检查失败：{exc}")

# TypeScript syntax-only validation. Full type checking remains `npm run typecheck`.
node_script = r'''
const fs = require('fs');
const path = require('path');
const ts = require(process.env.TS_MODULE);
const root = process.env.SRC_ROOT;
let failed = false;
function walk(dir) {
  for (const name of fs.readdirSync(dir)) {
    const full = path.join(dir, name);
    const stat = fs.statSync(full);
    if (stat.isDirectory()) walk(full);
    else if (/\.tsx?$/.test(name)) {
      const source = fs.readFileSync(full, 'utf8');
      const result = ts.transpileModule(source, {
        compilerOptions: {
          target: ts.ScriptTarget.ES2022,
          module: ts.ModuleKind.ESNext,
          jsx: ts.JsxEmit.ReactJSX,
        },
        reportDiagnostics: true,
        fileName: full,
      });
      const diagnostics = result.diagnostics || [];
      for (const diagnostic of diagnostics) {
        if (diagnostic.category === ts.DiagnosticCategory.Error) {
          failed = true;
          console.error(
            full + ': ' + ts.flattenDiagnosticMessageText(diagnostic.messageText, '\n'),
          );
        }
      }
    }
  }
}
walk(root);
process.exit(failed ? 1 : 0);
'''
try:
    typescript_module = (
        ROOT / "node_modules" / "typescript" / "lib" / "typescript.js"
    )
    if not typescript_module.exists():
        global_root = subprocess.run(
            ["npm", "root", "-g"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout.strip()
        global_typescript = Path(global_root) / "typescript" / "lib" / "typescript.js"
        if global_typescript.exists():
            typescript_module = global_typescript
        else:
            raise FileNotFoundError(
                f"未找到 TypeScript：{typescript_module}；请先运行 npm install"
            )

    env = {
        **os.environ,
        "TS_MODULE": str(typescript_module),
        "SRC_ROOT": str(ROOT / "src"),
    }
    subprocess.run(["node", "-e", node_script], env=env, check=True)
except Exception as exc:
    errors.append(f"TypeScript 语法检查失败：{exc}")

# Stage 3 workflow checks.
project_detail_path = ROOT / "src" / "pages" / "ProjectDetailPage.tsx"
project_files_module_path = ROOT / "src" / "lib" / "projectFiles.ts"
project_files_source = project_files_module_path.read_text(encoding="utf-8") if project_files_module_path.exists() else ""
if project_detail_path.exists():
    project_detail = project_detail_path.read_text(encoding="utf-8")
    project_experiments_source = (ROOT / "src" / "lib" / "projectExperiments.ts").read_text(encoding="utf-8")
    if '"papers"' in project_detail or 'labels[item]' in project_detail and 'papers:' in project_detail:
        errors.append("项目详情仍包含论文标签")
    if 'experiment_records' in project_detail:
        errors.append("项目文件界面仍包含 experiment_records 分类")
    for command in [
        "experiment_update",
        "experiment_files_list",
        "experiment_files_attach",
        "experiment_file_unlink",
    ]:
        if command not in project_experiments_source:
            errors.append(f"实验记录页面缺少命令调用：{command}")

    overview_tab_path = ROOT / "src" / "pages" / "project-detail" / "OverviewTab.tsx"
    tasks_tab_path = ROOT / "src" / "pages" / "project-detail" / "TasksTab.tsx"
    if overview_tab_path.exists() and tasks_tab_path.exists():
        overview_tab = overview_tab_path.read_text(encoding="utf-8")
        tasks_tab = tasks_tab_path.read_text(encoding="utf-8")
        for token in [
            'import { OverviewTab } from "./project-detail/OverviewTab"',
            'import { TasksTab } from "./project-detail/TasksTab"',
            '<OverviewTab project={project} onNavigate={setTab} onChanged={load} />',
            '<TasksTab project={project} onChanged={load} focusTaskId={requestedTaskId} />',
        ]:
            if token not in project_detail:
                errors.append(f"项目详情页缺少已拆分标签页接线：{token}")
        for forbidden in [
            "function OverviewTab(",
            "function TasksTab(",
            "interface StageDraft",
            "interface TaskFormState",
        ]:
            if forbidden in project_detail:
                errors.append(f"项目详情页重新内联了已拆分实现：{forbidden}")
        for token in ["export interface OverviewTabProps", "export function OverviewTab", "projectWorkspace.saveStages"]:
            if token not in overview_tab:
                errors.append(f"项目概览模块缺少 interface 或实现：{token}")
        for token in ["export interface TasksTabProps", "export function TasksTab", "projectWorkspace.saveTask"]:
            if token not in tasks_tab:
                errors.append(f"项目任务模块缺少 interface 或实现：{token}")

files_command_path = ROOT / "src-tauri" / "src" / "commands" / "files.rs"
if files_command_path.exists():
    files_command = files_command_path.read_text(encoding="utf-8")
    if "MANAGED_FILE_CATEGORIES" in files_command:
        errors.append("项目文件仍使用固定八分类常量")
    for command in [
        "project_file_categories_list",
        "project_file_category_create",
        "project_file_category_rename",
        "project_file_category_delete",
    ]:
        if f"pub fn {command}" not in files_command:
            errors.append(f"动态项目文件分类缺少后端命令：{command}")
    if "category == \"literature\"" not in files_command:
        errors.append("项目文件分类未保留文献资料系统分类保护")

if project_detail_path.exists():
    project_detail = project_detail_path.read_text(encoding="utf-8")
    for command in [
        "project_file_categories_list",
        "project_file_category_create",
        "project_file_category_rename",
        "project_file_category_delete",
    ]:
        if command not in project_files_source:
            errors.append(f"项目文件分类界面缺少命令调用：{command}")
    if '["project_materials", "项目材料"]' in project_detail:
        errors.append("项目文件界面仍保留固定默认分类数组")

export_path = ROOT / "src-tauri" / "src" / "services" / "export.rs"
if export_path.exists():
    export_source = export_path.read_text(encoding="utf-8")
    if '"project_file_categories"' not in export_source:
        errors.append("完整业务数据导出未包含动态项目文件分类")
    single_project_category_export = re.search(
        r'\(\s*"file_categories"\s*,\s*"SELECT \* FROM project_file_categories WHERE project_id=\?1',
        export_source,
    )
    if not single_project_category_export:
        errors.append("单项目数据导出未包含动态项目文件分类")

# Lightweight Rust source checks. Full Rust checks remain cargo fmt/clippy/test.
lib_path = ROOT / "src-tauri" / "src" / "lib.rs"
if lib_path.exists():
    lib = lib_path.read_text(encoding="utf-8")
    command_files = list((ROOT / "src-tauri" / "src" / "commands").glob("*.rs"))
    for command in re.findall(r"commands::[a-z_]+::([a-z_]+)", lib):
        exists = any(
            re.search(
                rf"pub\s+(?:async\s+)?fn\s+{re.escape(command)}\b",
                file.read_text(encoding="utf-8"),
            )
            for file in command_files
        )
        if not exists:
            errors.append(f"invoke_handler 注册的命令不存在：{command}")

# Stage 3.1 managed-file workflow checks.
if project_detail_path.exists():
    project_detail = project_detail_path.read_text(encoding="utf-8")
    for token in [
        "managed_file_rename",
        "managed_file_move",
        "managed_file_delete",
        "managed_files_sync",
        "project_file_folder_create",
        "project_file_folder_rename",
        "project_file_folder_delete",
        "literature_folders_list",
    ]:
        if token not in project_files_source:
            errors.append(f"项目文件模块缺少功能：{token}")
    for token in [
        "RefreshCw",
        "data-tooltip",
    ]:
        if token not in project_detail:
            errors.append(f"项目文件页面缺少功能：{token}")

if files_command_path.exists():
    files_command = files_command_path.read_text(encoding="utf-8")
    for command_name in [
        "managed_file_rename",
        "managed_file_move",
        "managed_file_delete",
        "managed_file_absolute_path",
        "managed_files_reconcile_project",
        "managed_files_folder_list",
        "project_file_folders_list",
        "project_file_folder_create",
        "project_file_folder_rename",
        "project_file_folder_delete",
        "reconcile_managed_file_categories",
    ]:
        if not re.search(rf"pub\s+(?:async\s+)?fn\s+{command_name}\b", files_command):
            errors.append(f"受管文件后端缺少命令：{command_name}")

trash_service_path = ROOT / "src-tauri" / "src" / "services" / "trash.rs"
if trash_service_path.exists():
    trash_service = trash_service_path.read_text(encoding="utf-8")
    for token in ["delete_managed_file", 'entity_type == "managed_file"', "restore_managed_file"]:
        if token not in trash_service:
            errors.append(f"文件回收站闭环缺少实现：{token}")

# Stage 3.2 global portal tooltip checks.
tooltip_path = ROOT / "src" / "components" / "GlobalTooltip.tsx"
app_path = ROOT / "src" / "App.tsx"
css_path = ROOT / "src" / "app.css"
if tooltip_path.exists():
    tooltip_source = tooltip_path.read_text(encoding="utf-8")
    for token in ["createPortal", "document.body", "position", "data-tooltip", "visualViewport"]:
        if token not in tooltip_source:
            errors.append(f"全局 Tooltip 缺少实现：{token}")

if app_path.exists():
    app_source = app_path.read_text(encoding="utf-8")
    if "<GlobalTooltip />" not in app_source:
        errors.append("App 未挂载全局 Tooltip")

if css_path.exists():
    css_source = css_path.read_text(encoding="utf-8")
    if ".global-tooltip" not in css_source or "position: fixed" not in css_source:
        errors.append("全局 Tooltip 未使用 fixed 定位")
    if "z-index: 2147483647" not in css_source:
        errors.append("全局 Tooltip 未使用最高层级")
    if ".tooltip-button::after" in css_source:
        errors.append("仍存在会被 overflow 裁剪的局部伪元素 Tooltip")

for source_file in (ROOT / "src").rglob("*.tsx"):
    source = source_file.read_text(encoding="utf-8")
    if re.search(r"<button[^>]*data-tooltip=[^>]*\btitle=", source, re.S):
        errors.append(f"按钮同时使用 Portal Tooltip 和原生 title：{source_file.relative_to(ROOT)}")


# Stage 3.3 PDF literature recognition checks.
knowledge_page_path = ROOT / "src" / "pages" / "KnowledgePage.tsx"
knowledge_command_path = ROOT / "src-tauri" / "src" / "commands" / "knowledge.rs"
pdf_metadata_path = ROOT / "src-tauri" / "src" / "services" / "pdf_metadata.rs"
if knowledge_page_path.exists():
    knowledge_page = knowledge_page_path.read_text(encoding="utf-8")
    for token in [
        "literature_analyze_pdfs",
        "literature_create",
        "literature_update",
        "literature_delete",
        "recognitionConfidence",
        "PDF 文献信息识别",
        "prepareLiteratureRecognitionRetry",
        "重新联网校验",
        "LiteratureRecognitionPreview",
    ]:
        if token not in knowledge_page:
            errors.append(f"文献识别页面缺少功能：{token}")
    if "literature_import_pdfs" in knowledge_page:
        errors.append("文献页面仍在使用旧的直接导入命令")

if knowledge_command_path.exists():
    knowledge_command = knowledge_command_path.read_text(encoding="utf-8")
    for command_name in [
        "literature_analyze_pdfs",
        "literature_crossref_lookup",
        "literature_preview_page",
        "literature_preview_release",
        "literature_create",
        "literature_update",
        "literature_delete",
    ]:
        if not re.search(rf"pub\s+(?:async\s+)?fn\s+{command_name}\b", knowledge_command):
            errors.append(f"文献识别后端缺少命令：{command_name}")

if pdf_metadata_path.exists():
    pdf_metadata = pdf_metadata_path.read_text(encoding="utf-8")
    for token in [
        "validate_pdf_source",
        "extract_embedded_metadata",
        "choose_layout_title",
        "run_ocr",
        "preferred_ocr_language",
        "chinese_ocr_available",
        "parse_filename_candidates",
        "overall_confidence",
        "recognition_ocr_pages",
        "parse_ocr_layout",
    ]:
        if token not in pdf_metadata:
            errors.append(f"PDF 识别服务缺少实现：{token}")


# Stage 3.4 PDF literature deletion and Beijing timezone checks.
timezone_frontend_path = ROOT / "src" / "lib" / "timezone.ts"
timezone_backend_path = ROOT / "src-tauri" / "src" / "services" / "timezone.rs"
if timezone_frontend_path.exists():
    timezone_frontend = timezone_frontend_path.read_text(encoding="utf-8")
    for token in [
        'BEIJING_TIME_ZONE = "Asia/Shanghai"',
        "beijingToday",
        "beijingNowIso",
        "formatBeijingDateTime",
    ]:
        if token not in timezone_frontend:
            errors.append(f"前端北京时间工具缺少实现：{token}")

if timezone_backend_path.exists():
    timezone_backend = timezone_backend_path.read_text(encoding="utf-8")
    for token in ["BEIJING_OFFSET_SECONDS", "pub fn today", "pub fn rfc3339"]:
        if token not in timezone_backend:
            errors.append(f"Rust 北京时间工具缺少实现：{token}")

if trash_service_path.exists():
    trash_service = trash_service_path.read_text(encoding="utf-8")
    for token in [
        "delete_literature",
        'entity_type == "literature"',
        "restore_literature",
        'join("literature")',
    ]:
        if token not in trash_service:
            errors.append(f"PDF 文献回收站闭环缺少实现：{token}")

if knowledge_page_path.exists():
    knowledge_page = knowledge_page_path.read_text(encoding="utf-8")
    for token in ["删除 PDF 文献", "literature_delete", "beijingNowIso"]:
        if token not in knowledge_page:
            errors.append(f"文献删除或北京时间界面缺少实现：{token}")



# Stage 3.5 nested literature folders and integrated detail checks.
if knowledge_page_path.exists():
    knowledge_page = knowledge_page_path.read_text(encoding="utf-8")
    for token in [
        "literature_folders_list",
        "literature_folder_create",
        "literature_folder_update",
        "literature_folder_delete",
        "literature_move",
        "knowledge_cards_list",
        "knowledge-workspace",
        "全部文献",
        "未分类",
    ]:
        if token not in knowledge_page:
            errors.append(f"知识库文件夹三栏界面缺少功能：{token}")

# Stage 3.6 fixed metadata and switchable lower detail tabs.
if knowledge_page_path.exists():
    knowledge_page = knowledge_page_path.read_text(encoding="utf-8")
    for token in [
        'type LiteratureDetailTab = "abstract" | "note" | "cards"',
        'className="literature-detail-fixed"',
        'className="literature-detail-tabs"',
        'role="tablist"',
        'role="tabpanel"',
        'detailTab === "abstract"',
        'detailTab === "note"',
        'detailTab === "cards"',
    ]:
        if token not in knowledge_page:
            errors.append(f"知识库右侧固定信息和标签切换缺少实现：{token}")

app_css_path = ROOT / "src" / "app.css"
if app_css_path.exists():
    app_css = app_css_path.read_text(encoding="utf-8")
    for token in [
        "grid-template-columns: minmax(230px, 22fr) minmax(430px, 46fr) minmax(340px, 32fr)",
        ".literature-detail-fixed",
        ".literature-detail-tabs",
        ".literature-detail-tab-content",
        "overflow: hidden",
    ]:
        if token not in app_css:
            errors.append(f"知识库加宽文件夹栏或独立滚动缺少样式：{token}")

if knowledge_command_path.exists():
    knowledge_command = knowledge_command_path.read_text(encoding="utf-8")
    for command_name in [
        "literature_folders_list",
        "literature_folder_create",
        "literature_folder_update",
        "literature_folder_delete",
        "literature_move",
    ]:
        if not re.search(rf"pub\s+(?:async\s+)?fn\s+{command_name}\b", knowledge_command):
            errors.append(f"知识库文件夹后端缺少命令：{command_name}")



# Stage 3.8 anchored abstract extraction, complete author names, inline editing,
# and project-overview description.
if knowledge_page_path.exists():
    knowledge_page = knowledge_page_path.read_text(encoding="utf-8")
    for token in [
        "literature-detail-title",
        "AuthorSummary",
        "AuthorEditor",
        "literature_content_update",
        "InlineAutosaveField",
        'onSave={(value) => saveLiteratureContent("abstract", value)}',
        'onSave={(value) => saveLiteratureContent("note", value)}',
        "const visible = normalized.slice(0, 3);",
    ]:
        if token not in knowledge_page:
            errors.append(f"Stage 3.8 文献界面缺少实现：{token}")
    for removed_token in ["CorrespondingAuthors", "作者与通讯作者", "设为通讯作者"]:
        if removed_token in knowledge_page:
            errors.append(f"Stage 3.8 仍包含已移除的通讯作者界面：{removed_token}")

if pdf_metadata_path.exists():
    pdf_metadata = pdf_metadata_path.read_text(encoding="utf-8")
    for token in [
        "extract_anchored_abstract",
        "abstract_anchor_remainder",
        "choose_abstract_field",
        "extract_layout_authors",
        "split_chinese_author_segment",
        "author_gap_threshold",
        "MAX_ANALYSIS_PAGES",
    ]:
        if token not in pdf_metadata:
            errors.append(f"Stage 3.8 PDF 识别服务缺少实现：{token}")
    for removed_token in ["detect_author_details", "has_correspondence_keyword", "nearby_author_email"]:
        if removed_token in pdf_metadata:
            errors.append(f"Stage 3.8 仍包含通讯作者自动识别逻辑：{removed_token}")

# Stage 3.9 publisher-cover detection and coordinate-aware abstract extraction.
if pdf_metadata_path.exists():
    pdf_metadata = pdf_metadata_path.read_text(encoding="utf-8")
    for token in [
        "parse_bbox_pages",
        "choose_article_page",
        "publisher_cover_score",
        "extract_layout_abstract",
        "line_in_abstract_column",
        "same_column_abstract",
    ]:
        if token == "same_column_abstract":
            if "skips_publisher_cover_and_extracts_same_column_abstract" not in pdf_metadata:
                errors.append("Stage 3.9 缺少出版商封面与同栏摘要回归测试")
        elif token not in pdf_metadata:
            errors.append(f"Stage 3.9 PDF 版面识别缺少实现：{token}")
    if '.args(["-f", "1", "-l", "1", "-bbox-layout"' in pdf_metadata:
        errors.append("Stage 3.9 仍只对 PDF 第 1 页执行 bbox 版面分析")
    for token in [
        "recognizes_spaced_english_abstract_label",
        "extracts_layout_abstract_from_spaced_english_heading",
        'a[ \\t]*b[ \\t]*s[ \\t]*t[ \\t]*r[ \\t]*a[ \\t]*c[ \\t]*t',
    ]:
        if token not in pdf_metadata:
            errors.append(f"PDF 字间距英文摘要标题识别修复缺少：{token}")

# Stage 3.10 general-purpose PDF recognition hardening.
if pdf_metadata_path.exists():
    pdf_metadata = pdf_metadata_path.read_text(encoding="utf-8")
    for token in [
        "merge_same_baseline_fragments",
        "classify_layout_page",
        "extract_layout_publication_year",
        "contains_volume_issue_page_pattern",
        "is_non_publication_date_context",
        "extract_layout_journal",
        "extract_layout_keywords",
        "author_conflicts_with_document_fields",
        "author_lists_agree",
        "text_layer_quality",
        "prefers_layout_author_block_over_noisy_full_text_candidates",
        "extracts_2002_from_chinese_journal_header_and_ignores_other_dates",
        "text_year_extraction_stops_at_reference_section",
    ]:
        if token not in pdf_metadata:
            errors.append(f"Stage 3.10 通用 PDF 识别缺少实现或回归测试：{token}")
    if 'year_source = "PDF 创建或修改日期（低可信）"' not in pdf_metadata:
        errors.append("Stage 3.10 未降低 PDF 创建日期作为出版年份的置信度")
    if "references_started" not in pdf_metadata:
        errors.append("Stage 3.10 未排除参考文献区域中的年份")


if knowledge_command_path.exists():
    knowledge_command = knowledge_command_path.read_text(encoding="utf-8")
    for token in ["literature_content_update", "author_details", "normalize_author_details"]:
        if token not in knowledge_command:
            errors.append(f"Stage 3.8 文献保存逻辑缺少实现：{token}")

if app_css_path.exists():
    app_css = app_css_path.read_text(encoding="utf-8")
    for token in [
        ".literature-detail-title",
        "text-align: justify",
        "word-break: normal",
        "hyphens: none",
        ".literature-tab-toolbar",
        ".author-editor-row",
    ]:
        if token not in app_css:
            errors.append(f"Stage 3.8 文献排版缺少样式：{token}")

if project_detail_path.exists():
    project_detail = project_detail_path.read_text(encoding="utf-8")
    project_overview = (ROOT / "src" / "pages" / "project-detail" / "OverviewTab.tsx").read_text(encoding="utf-8")
    for token in [
        "project-overview-description",
        "<h2>项目简介</h2>",
        "<TextView source={project.description}",
    ]:
        if token not in project_overview:
            errors.append(f"科研项目概览缺少项目简介展示：{token}")



# Stage 3.11 quick-capture inbox and lifecycle checks.
quick_page_path = ROOT / "src" / "pages" / "QuickCapturesPage.tsx"
sidebar_path = ROOT / "src" / "components" / "Sidebar.tsx"
system_command_path = ROOT / "src-tauri" / "src" / "commands" / "system.rs"
if quick_page_path.exists():
    quick_page = quick_page_path.read_text(encoding="utf-8")
    for token in [
        "quick_captures_list",
        "quick_capture_update",
        "quick_capture_set_processed",
        "quick_capture_convert_to_todo",
        "quick_capture_delete",
        "InlineAutosaveField",
        "saveQuickCapture(value, selected.category)",
        "快速记录",
    ]:
        if token not in quick_page:
            errors.append(f"快速记录收件箱缺少功能：{token}")
else:
    errors.append("缺少快速记录页面：src/pages/QuickCapturesPage.tsx")

if sidebar_path.exists():
    sidebar_source = sidebar_path.read_text(encoding="utf-8")
    achievement_position = sidebar_source.find('label: "成果墙"')
    capture_position = sidebar_source.find('label: "快速记录"')
    review_position = sidebar_source.find('label: "日复盘"')
    if not (achievement_position >= 0 and achievement_position < capture_position < review_position):
        errors.append("侧边栏中的快速记录必须位于成果墙之后、日复盘之前")

if system_command_path.exists():
    system_source = system_command_path.read_text(encoding="utf-8")
    for command_name in [
        "quick_captures_list",
        "quick_capture_update",
        "quick_capture_set_processed",
        "quick_capture_convert_to_todo",
        "quick_capture_delete",
    ]:
        if not re.search(rf"pub\s+(?:async\s+)?fn\s+{command_name}\b", system_source):
            errors.append(f"快速记录后端缺少命令：{command_name}")

if trash_service_path.exists():
    trash_service = trash_service_path.read_text(encoding="utf-8")
    for token in ["delete_quick_capture", 'entity_type == "quick_capture"', "restore_quick_capture"]:
        if token not in trash_service:
            errors.append(f"快速记录回收站闭环缺少实现：{token}")

# Stage 3.12 file action menu portal fix checks.
floating_menu_path = ROOT / "src" / "components" / "FloatingMenu.tsx"
if floating_menu_path.exists():
    floating_menu_source = floating_menu_path.read_text(encoding="utf-8")
    for token in [
        "createPortal",
        "document.body",
        "getBoundingClientRect",
        "visualViewport",
        'event.key === "Escape"',
    ]:
        if token not in floating_menu_source:
            errors.append(f"文件更多操作浮层缺少实现：{token}")

file_action_menu_path = ROOT / "src" / "components" / "FileActionMenu.tsx"
if file_action_menu_path.exists():
    file_action_menu_source = file_action_menu_path.read_text(encoding="utf-8")
    for token in [
        'import { FloatingMenu } from "./FloatingMenu"',
        "<FloatingMenu",
        'role="menuitem"',
        "FileActionMenuItem",
    ]:
        if token not in file_action_menu_source:
            errors.append(f"统一文件操作菜单缺少实现：{token}")

if project_detail_path.exists():
    project_detail = project_detail_path.read_text(encoding="utf-8")
    for token in [
        'import { FileActionMenu, type FileActionMenuItem } from "../components/FileActionMenu"',
        "moreMenuAnchor",
        'aria-haspopup="menu"',
        "<FileActionMenu",
    ]:
        if token not in project_detail:
            errors.append(f"项目文件更多操作未接入全局浮层：{token}")

# v1.1-A unified desktop file menus and shortcuts.
file_shortcuts_path = ROOT / "src" / "hooks" / "useFileKeyboardShortcuts.ts"
if file_shortcuts_path.exists():
    file_shortcuts_source = file_shortcuts_path.read_text(encoding="utf-8")
    for token in [
        'event.key === "Enter"',
        'event.key === "F2"',
        'event.key === "Delete"',
        "event.altKey",
        'key === "c"',
        'key === "v"',
        "isEditableTarget",
        "hasBlockingLayer",
    ]:
        if token not in file_shortcuts_source:
            errors.append(f"桌面文件快捷键缺少实现：{token}")
else:
    errors.append("桌面文件快捷键 Hook 缺失")

for relative_path in [
    "src/pages/ProjectDetailPage.tsx",
    "src/pages/PersonalFilesPage.tsx",
    "src/pages/CompetitionProjectsPage.tsx",
    "src/pages/KnowledgePage.tsx",
]:
    page_path = ROOT / relative_path
    if not page_path.exists():
        continue
    page_source = page_path.read_text(encoding="utf-8")
    for token in ["useFileKeyboardShortcuts", "FileActionMenu"]:
        if token not in page_source:
            errors.append(f"v1.1-A 文件操作入口未统一：{relative_path} 缺少 {token}")

if app_css_path.exists():
    app_css = app_css_path.read_text(encoding="utf-8")
    for token in [
        ".floating-menu",
        "position: fixed",
        "z-index: 2147483646",
        "max-height: calc(100vh - 16px)",
    ]:
        if token not in app_css:
            errors.append(f"文件更多操作浮层样式缺少：{token}")

# Stage 3.12 unified Todo / Done board and calendar decoupling checks.
dashboard_path = ROOT / "src" / "pages" / "DashboardPage.tsx"
calendar_path = ROOT / "src" / "pages" / "CalendarPage.tsx"
planning_path = ROOT / "src-tauri" / "src" / "commands" / "planning.rs"
if dashboard_path.exists():
    dashboard_source = dashboard_path.read_text(encoding="utf-8")
    for token in [
        'type TodoTab = "todo" | "done"',
        "todo_set_pinned",
        "todo_delete",
        "回退到 Todo",
        "彻底删除",
        "todo-board-tabs",
    ]:
        if token not in dashboard_source:
            errors.append(f"Todo / Done 看板缺少功能：{token}")

if calendar_path.exists():
    calendar_source = calendar_path.read_text(encoding="utf-8")
    for forbidden in ["todos_list", "todo_create", "todo_toggle", "日计划"]:
        if forbidden in calendar_source:
            errors.append(f"日历仍与 Todo List 耦合：{forbidden}")

if planning_path.exists():
    planning_source = planning_path.read_text(encoding="utf-8")
    for command_name in ["todo_create", "todo_toggle", "todo_set_pinned", "todo_delete"]:
        if not re.search(rf"pub\s+(?:async\s+)?fn\s+{command_name}\b", planning_source):
            errors.append(f"Todo 后端缺少命令：{command_name}")
    for legacy_token in ["daily_plan", "long_term", "plan_date"]:
        if legacy_token in planning_source:
            errors.append(f"Todo 后端仍包含旧分类逻辑：{legacy_token}")


# Stage 3.13 plain-text editing and compact project-file list checks.
text_editor_path = ROOT / "src" / "components" / "TextEditor.tsx"
if text_editor_path.exists():
    text_editor_source = text_editor_path.read_text(encoding="utf-8")
    for token in ["export function TextEditor", "export function TextView", "plainTextExcerpt", "<textarea"]:
        if token not in text_editor_source:
            errors.append(f"纯文本编辑组件缺少实现：{token}")
else:
    errors.append("缺少纯文本编辑组件：src/components/TextEditor.tsx")

frontend_sources = "\n".join(
    path.read_text(encoding="utf-8")
    for path in (ROOT / "src").rglob("*.tsx")
)
for forbidden in [
    "components/MarkdownEditor",
    "<MarkdownEditor",
    "<MarkdownView",
    "使用 Markdown",
    "支持 Markdown",
    "Markdown 内容",
]:
    if forbidden in frontend_sources:
        errors.append(f"前端仍包含 Markdown 输入或展示：{forbidden}")

if project_detail_path.exists():
    project_detail = project_detail_path.read_text(encoding="utf-8")
    compact_header = '<thead><tr><th>文件名</th><th>版本</th><th className="file-actions-heading">操作</th></tr></thead>'
    if compact_header not in project_detail:
        errors.append("项目文件列表未精简为文件名、版本和操作")
    for forbidden_header in ["<th>类型</th>", "<th>大小</th>", "<th>修改时间</th>"]:
        if forbidden_header in project_detail:
            errors.append(f"项目文件列表仍显示详情字段：{forbidden_header}")
    for detail_token in [
        "<h2>{selected.displayName}</h2>",
        '<dt>文件大小</dt>',
        '<dt>修改时间</dt>',
        '<dt>版本数量</dt>',
        "selected.modifiedAt",
    ]:
        if detail_token not in project_detail:
            errors.append(f"文件详情缺少字段：{detail_token}")
    for forbidden_detail in [
        '<dt>分类</dt>',
        '<dt>文件夹</dt>',
        '<dt>相对路径</dt>',
        '<dt>类型</dt>',
        '<dt>SHA-256</dt>',
    ]:
        if forbidden_detail in project_detail:
            errors.append(f"文件详情仍显示已精简字段：{forbidden_detail}")
    if 'forceHash: false' not in project_files_source:
        errors.append("项目文件普通刷新未关闭强制全量哈希")
    if 'managed_files_reconcile_project' in project_detail or 'managed_files_reconcile_project' in project_files_source:
        errors.append("项目文件普通刷新仍会执行全项目路径修复")
    project_detail_text_ui = project_detail + (ROOT / "src" / "pages" / "project-detail" / "OverviewTab.tsx").read_text(encoding="utf-8")
    for token in ["contentText", "TextEditor", "TextView", "plainTextExcerpt"]:
        if token not in project_detail_text_ui:
            errors.append(f"项目页未完成纯文本改造：{token}")

if app_css_path.exists():
    app_css = app_css_path.read_text(encoding="utf-8")
    for token in [".text-editor", ".text-view", ".experiment-text-surface", ".file-table { min-width: 660px"]:
        if token not in app_css:
            errors.append(f"Stage 3.13 样式缺少：{token}")
    for forbidden in [".markdown-editor", ".markdown-view", ".experiment-markdown-surface"]:
        if forbidden in app_css:
            errors.append(f"样式中仍包含 Markdown 编辑器：{forbidden}")
    for token in [
        ".file-folder-grid {",
        "grid-template-columns: minmax(0, 1fr);",
        ".file-folder-grid article {",
        "width: 100%;",
    ]:
        if token not in app_css:
            errors.append(f"项目文件夹未保持一行一个文件夹布局：{token}")

projects_page_path = ROOT / "src" / "pages" / "ProjectsPage.tsx"
if projects_page_path.exists():
    projects_page = projects_page_path.read_text(encoding="utf-8")
    for token in [
        "interface StageDraft",
        "key={stage.id}",
        "weight: event.target.value",
        "requestId === loadRequestRef.current",
    ]:
        if token not in projects_page:
            errors.append(f"E-P-A 项目页稳定性修复缺少：{token}")
    if 'key={`${index}-${name}`}' in projects_page:
        errors.append("新建项目阶段输入仍使用随名称变化的 React key")

async_hook_path = ROOT / "src" / "hooks" / "useAsyncCommand.ts"
if async_hook_path.exists():
    async_hook = async_hook_path.read_text(encoding="utf-8")
    for token in ["mountedRef", "requestIdRef", "requestId === requestIdRef.current"]:
        if token not in async_hook:
            errors.append(f"通用异步请求缺少卸载或竞态保护：{token}")

if files_command_path.exists():
    files_command = files_command_path.read_text(encoding="utf-8")
    for token in [
        "ORDER BY display_name COLLATE NOCASE,id",
        "COUNT(*) AS direct_count",
        "m.project_id=f.project_id",
        "m.category=f.category",
    ]:
        if token not in files_command:
            errors.append(f"E-P-A 文件列表查询优化缺少：{token}")
    for token in [
        "pub async fn managed_file_prepare_open",
        "pub async fn managed_files_sync",
        "pub async fn file_version_restore",
        "fn prepare_versions(",
        "fn insert_prepared_versions(",
        "fn cleanup_orphan_operation_files(",
        "copy_file_atomic(source, &staged)",
        "Some(&mut journal)",
    ]:
        if token not in files_command:
            errors.append(f"E-P-B 文件后台化或原子版本提交缺少：{token}")
    for forbidden in ["fn create_version_tracked(", "fn create_version("]:
        if forbidden in files_command:
            errors.append(f"E-P-B 仍在数据库事务内复制历史版本：{forbidden}")
    if "const FILE_VERSION_RETENTION: i64 = 3;" not in files_command:
        errors.append("文件历史版本保留规则未调整为最近 3 版")

storage_path = ROOT / "src-tauri" / "src" / "services" / "storage.rs"
if storage_path.exists():
    storage_source = storage_path.read_text(encoding="utf-8")
    for token in [
        "pub fn copy_file_atomic",
        ".copying-{}",
        "fs::rename(&temporary, target)",
        "atomic_copy_commits_file_without_leaving_temporary_content",
    ]:
        if token not in storage_source:
            errors.append(f"E-P-B 原子文件复制缺少：{token}")

pdf_session_path = ROOT / "src-tauri" / "src" / "services" / "pdf_document_session.rs"
if not pdf_session_path.exists():
    errors.append("E-P-C 缺少 PDF 文档会话缓存服务")
else:
    pdf_session_source = pdf_session_path.read_text(encoding="utf-8")
    for token in [
        "const MAX_OPEN_DOCUMENTS: usize = 2;",
        "pub struct PdfDocumentSessionCache",
        "pub fn open(&self, path: &Path)",
        "pub fn release(&self, path: &Path)",
        "while inner.documents.len() > MAX_OPEN_DOCUMENTS",
    ]:
        if token not in pdf_session_source:
            errors.append(f"E-P-C PDF 会话缓存缺少：{token}")

pdf_reader_command_path = ROOT / "src-tauri" / "src" / "commands" / "pdf_reader.rs"
if pdf_reader_command_path.exists():
    pdf_reader_command = pdf_reader_command_path.read_text(encoding="utf-8")
    for token in [
        "const SEARCH_BATCH_SIZE: usize = 8;",
        "const MAX_SEARCH_RESULTS: usize = 200;",
        "pub fn pdf_reader_release",
        "cached_pages_for_source",
        "existing_ocr_pages.contains(&page_number)",
        "worker_documents.open(&path)",
    ]:
        if token not in pdf_reader_command:
            errors.append(f"E-P-C PDF 后端优化缺少：{token}")
    if "Document::load(&path)" in pdf_reader_command:
        errors.append("PDF 页面文字或搜索仍重复直接加载完整 Document")

pdf_reader_page_path = ROOT / "src" / "pages" / "PdfReaderPage.tsx"
pdf_editor_workspace_path = ROOT / "src" / "components" / "PdfEditorWorkspace.tsx"
pdf_workspace_api_path = ROOT / "src" / "lib" / "pdfWorkspace.ts"
pdf_geometry_path = ROOT / "src" / "lib" / "pdfMarkGeometry.ts"
if pdf_reader_page_path.exists():
    pdf_reader_page = pdf_reader_page_path.read_text(encoding="utf-8")
    for token in [
        "const SEARCH_RESULT_LIMIT = 200;",
        ".slice(0, SEARCH_RESULT_LIMIT)",
        "PdfEditorWorkspace",
        "onSelectionContext={handleEditorSelection}",
        "onAnnotationContext={handleEditorAnnotation}",
        "positionJson: selectionMenu.positionJson",
        "updateHighlightColor",
        "checked={noteDraft.bookmarked}",
        "goToSearchHit",
        "activeSearchPage",
        'lazy(() => import("../components/PdfEditorWorkspace"))',
        "PdfThumbnailNavigator",
        "markFilter",
        "annotationColorFilter",
        "thumbnailOpen",
        "pdf-reader-thumbnail-side",
        "onZoomDelta={changeZoom}",
        "pdf-reader-shortcut-dialog",
        "editorRef.current?.focusPage",
    ]:
        if token not in pdf_reader_page:
            errors.append(f"E-P-C PDF 前端资源控制缺少：{token}")
    if not pdf_workspace_api_path.exists() or '"pdf_reader_release"' not in pdf_workspace_api_path.read_text(encoding="utf-8"):
        errors.append("E-P-C PDF 前端资源控制缺少：pdf_reader_release")
    for forbidden in ["<iframe", "pdf-text-selection-panel", "pageTextCacheRef"]:
        if forbidden in pdf_reader_page:
            errors.append(f"PDF 编辑器工作区仍残留旧 iframe/旁路文字选择实现：{forbidden}")

if not pdf_editor_workspace_path.exists():
    errors.append("PDF 编辑器工作区组件缺失")
else:
    pdf_editor_workspace = pdf_editor_workspace_path.read_text(encoding="utf-8")
    pdf_geometry_source = pdf_geometry_path.read_text(encoding="utf-8") if pdf_geometry_path.exists() else ""
    for token in [
        "getDocument",
        "TextLayer",
        "AnnotationLayer",
        "pdf.worker.min.mjs?url",
        "pdfjs-dist/web/pdf_viewer.css",
        "const RENDER_OVERSCAN_PAGES = 2;",
        "renderTaskRef.current?.cancel()",
        "canvas.width = 0",
        ".finally(() => page.cleanup())",
        "TextLayer.cleanup()",
        "convertToPdfPoint",
        "convertToViewportPoint",
        'reading.viewMode === "single"',
        "searchHighlightRects",
        "annotationAtPoint",
        "focusAnnotation",
        "focusPage",
        "scrollToRenderedAnnotation",
        "captureScrollAnchor",
        "restorePendingAnchor",
        "handleWheelZoom",
        "data-annotation-anchor-id",
        "renderThumbnail",
        "data-page-focused",
        "data-focused",
        "onAnnotationContext",
        "PdfEditorWorkspaceEntry",
    ]:
        if token not in pdf_editor_workspace:
            errors.append(f"PDF 编辑器 Canvas/Text/Annotation/虚拟化缺少：{token}")
    if '"pdf-text-layer-v1"' not in pdf_geometry_source:
        errors.append('PDF 编辑器 Canvas/Text/Annotation/虚拟化缺少：source: "pdf-text-layer-v1"')

thumbnail_navigator_path = ROOT / "src" / "components" / "PdfThumbnailNavigator.tsx"
if not thumbnail_navigator_path.exists():
    errors.append("PDF C4 缩略图虚拟导航组件缺失")
else:
    thumbnail_navigator = thumbnail_navigator_path.read_text(encoding="utf-8")
    for token in [
        "THUMBNAIL_ITEM_HEIGHT",
        "THUMBNAIL_OVERSCAN",
        "MAX_THUMBNAIL_CACHE",
        "visiblePages",
        "renderThumbnail",
    ]:
        if token not in thumbnail_navigator:
            errors.append(f"PDF C4 缩略图虚拟化缺少：{token}")

app_css_path = ROOT / "src" / "app.css"
if app_css_path.exists():
    app_css = app_css_path.read_text(encoding="utf-8")
    for token in [
        '.pdf-editor-highlight-layer > span[data-kind="search"]',
        '.pdf-editor-highlight-layer > span[data-focused="true"]',
        '.pdf-reader-result-list > button.active',
        '.pdf-annotation-context-menu > button.danger',
    ]:
        if token not in app_css:
            errors.append(f"PDF 编辑器 C3 高亮交互样式缺少：{token}")
    for token in [
        ".pdf-thumbnail-navigator",
        ".pdf-thumbnail-virtual-list",
        ".pdf-reader-annotation-filters",
        '.pdf-editor-page[data-page-focused="true"]',
        ".pdf-reader-shortcut-dialog",
        ".pdf-reader-workspace.has-thumbnails",
        "overflow-anchor: none",
    ]:
        if token not in app_css:
            errors.append(f"PDF 编辑器 C4 导航/快捷键样式缺少：{token}")

package_json_path = ROOT / "package.json"
if package_json_path.exists():
    package_json = json.loads(package_json_path.read_text(encoding="utf-8"))
    if package_json.get("dependencies", {}).get("pdfjs-dist") != "6.2.108":
        errors.append("PDF 编辑器未锁定 pdfjs-dist 6.2.108")

tauri_config_path = ROOT / "src-tauri" / "tauri.conf.json"
if tauri_config_path.exists():
    tauri_config = json.loads(tauri_config_path.read_text(encoding="utf-8"))
    csp = tauri_config.get("app", {}).get("security", {}).get("csp", "")
    for token in [
        "connect-src ipc: http://ipc.localhost asset: http://asset.localhost",
        "worker-src 'self' blob:",
    ]:
        if token not in csp:
            errors.append(f"PDF.js 本地文件/Worker CSP 缺少：{token}")

project_detail_path = ROOT / "src" / "pages" / "ProjectDetailPage.tsx"
if project_detail_path.exists():
    project_detail_source = project_detail_path.read_text(encoding="utf-8")
    if "仅保留最近 3 个版本" not in project_detail_source:
        errors.append("项目文件历史版本提示未更新为最近 3 版")

lib_path = ROOT / "src-tauri" / "src" / "lib.rs"
if lib_path.exists() and "commands::pdf_reader::pdf_reader_release" not in lib_path.read_text(encoding="utf-8"):
    errors.append("pdf_reader_release 未注册到 Tauri invoke handler")

projects_command_path = ROOT / "src-tauri" / "src" / "commands" / "projects.rs"
if projects_command_path.exists():
    projects_command = projects_command_path.read_text(encoding="utf-8")
    for token in ["plain_text_summary", "input.content_text", "content_markdown"]:
        if token not in projects_command:
            errors.append(f"实验记录纯文本兼容逻辑缺少：{token}")
    if "markdown_summary" in projects_command:
        errors.append("实验记录后端仍使用 markdown_summary")


# Stage 3.13.2 fixed-height Todo card and destructive-action confirmation checks.
confirm_path = ROOT / "src" / "lib" / "confirm.ts"
if confirm_path.exists():
    confirm_source = confirm_path.read_text(encoding="utf-8")
    for token in ["confirmDelete", "confirmPermanentDelete", "activeRequest", "listener?.(activeRequest)"]:
        if token not in confirm_source:
            errors.append(f"统一删除确认工具缺少实现：{token}")
    if "window.confirm" in confirm_source:
        errors.append("统一删除确认工具不应回退到浏览器 window.confirm")

if app_css_path.exists():
    app_css = app_css_path.read_text(encoding="utf-8")
    for token in [
        ".todo-board-card { display: flex; flex-direction: column; height: 430px; min-height: 430px; max-height: 430px; overflow: hidden",
        ".todo-board-scroll { min-height: 0; flex: 1; overflow: auto",
        "scrollbar-gutter: stable",
    ]:
        if token not in app_css:
            errors.append(f"首页 Todo 固定高度样式缺少：{token}")

confirmation_checks = {
    "src/pages/DashboardPage.tsx": ["confirmDelete(prompt)", "todo_delete"],
    "src/pages/ProjectDetailPage.tsx": ["projectDeleteOpen", 'title="确认删除项目"', "requestProjectDelete", "projectDeleting", "confirmDelete(`确定将“${file.displayName}”移入回收站", "project_delete", "managed_file_delete"],
    "src/pages/QuickCapturesPage.tsx": ['confirmDelete("确定将这条快速记录移入回收站', "quick_capture_delete"],
    "src/pages/KnowledgePage.tsx": ["confirmDelete(`确定将“${item.title}”移入回收站", "confirmDelete(`确定删除“${label}”吗", "literature_delete", 'title="删除文件夹"', "确认删除"],
    "src/pages/ProjectsPage.tsx": ["confirmDelete(`确定删除阶段", ">删除</button>"],
    "src/pages/TrashPage.tsx": ["confirmPermanentDelete", "trash_purge_many"],
}
confirmation_companions = {
    "src/pages/ProjectDetailPage.tsx": ["src/lib/projectWorkspace.ts", "src/lib/projectFiles.ts"],
}
for relative_path, tokens in confirmation_checks.items():
    source_path = ROOT / relative_path
    if not source_path.exists():
        errors.append(f"删除确认检查缺少文件：{relative_path}")
        continue
    source = source_path.read_text(encoding="utf-8")
    for companion in confirmation_companions.get(relative_path, []):
        source += (ROOT / companion).read_text(encoding="utf-8")
    for token in tokens:
        if token not in source:
            errors.append(f"删除操作缺少二次确认：{relative_path} -> {token}")



# E-P-C dashboard 1 + 4 + 1 fixed-workbench layout and explicit project-delete modal.
if dashboard_path.exists():
    dashboard_source = dashboard_path.read_text(encoding="utf-8")
    for token in [
        'className="dashboard-top-row"',
        'className="dashboard-review-shortcut"',
        'dashboard-four-panels',
        'title="今日三件事"',
        'title="倒计时"',
        'title="今日日程"',
        'dashboard-todo-card',
        'title="进行中的项目"',
    ]:
        if token not in dashboard_source:
            errors.append(f"首页 1 + 4 + 1 工作台布局缺少：{token}")
    positions = [
        dashboard_source.find('title="今日三件事"'),
        dashboard_source.find('title="倒计时"'),
        dashboard_source.find('title="今日日程"'),
        dashboard_source.find('dashboard-todo-card'),
        dashboard_source.find('title="进行中的项目"'),
    ]
    if any(position < 0 for position in positions) or positions != sorted(positions):
        errors.append("首页板块顺序应为：今日三件事 → 倒计时 → 今日日程 → TODO → 进行中的项目")

if app_css_path.exists():
    app_css = app_css_path.read_text(encoding="utf-8")
    for token in [
        ".dashboard-workspace-v2",
        "grid-template-columns: repeat(4, minmax(0, 1fr))",
        ".dashboard-projects-card",
        ".pdf-reader-task-progress",
    ]:
        if token not in app_css:
            errors.append(f"E-P-C 工作台或 PDF 稳定性样式缺少：{token}")

if project_detail_path.exists():
    project_detail = project_detail_path.read_text(encoding="utf-8")
    for token in [
        "projectDeleteOpen",
        "requestProjectDelete",
        'title="确认删除项目"',
        "确认删除项目",
        "projectDeleting",
    ]:
        if token not in project_detail:
            errors.append(f"项目删除专用确认弹窗缺少：{token}")

# Stage 3 final completion and growth-module retirement checks.
for rel in [
    "src-tauri/src/services/workspace.rs",
    "src-tauri/migrations/010_physical_storage_and_capture_conversions.sql",
    "src-tauri/migrations/011_stage_bcd_completion.sql",
    "src-tauri/migrations/012_mail_manager.sql",
    "src-tauri/migrations/013_mail_receive_foundation.sql",
    "src/components/ConfirmHost.tsx",
]:
    if not (ROOT / rel).exists():
        errors.append(f"第三阶段收尾缺少文件：{rel}")

workspace_path = ROOT / "src-tauri" / "src" / "services" / "workspace.rs"
if workspace_path.exists():
    workspace_source = workspace_path.read_text(encoding="utf-8")
    for token in [
        "project_category_storage_name",
        "validate_component",
        "ensure_project_layout",
        "literature_uncategorized_dir",
        "folder_path",
        "physical_storage_reconcile_needed",
    ]:
        if token not in workspace_source:
            errors.append(f"物理目录同步缺少实现：{token}")

quick_page_final = ROOT / "src" / "pages" / "QuickCapturesPage.tsx"
if quick_page_final.exists():
    quick_source = quick_page_final.read_text(encoding="utf-8")
    for token in [
        "quick_capture_convert_to_task",
        "quick_capture_convert_to_experiment",
        "quick_capture_convert_to_knowledge_card",
    ]:
        if token not in quick_source:
            errors.append(f"快速记录转换闭环缺少实现：{token}")

knowledge_page_final = ROOT / "src" / "pages" / "KnowledgePage.tsx"
if knowledge_page_final.exists():
    knowledge_source = knowledge_page_final.read_text(encoding="utf-8")
    for token in ["literature_reveal", "打开 PDF 所在文件夹"]:
        if token not in knowledge_source:
            errors.append(f"文献物理目录入口缺少实现：{token}")

project_detail_final = ROOT / "src" / "pages" / "ProjectDetailPage.tsx"
if project_detail_final.exists():
    project_source = project_detail_final.read_text(encoding="utf-8")
    for token in ["打开项目文件夹"]:
        if token not in project_source:
            errors.append(f"项目物理目录入口缺少实现：{token}")
    for token in ["project_storage_root", "reveal_external_path"]:
        if token not in project_files_source:
            errors.append(f"项目文件模块缺少物理目录实现：{token}")

lib_final = ROOT / "src-tauri" / "src" / "lib.rs"
if lib_final.exists():
    lib_source = lib_final.read_text(encoding="utf-8")
    maintenance_tokens = [
        'record_maintenance_error(&state, "项目物理目录同步失败"',
        'record_maintenance_error(&state, "文献物理目录同步失败"',
    ]
    if not all(token in lib_source for token in maintenance_tokens):
        errors.append("物理目录自动迁移失败时仍可能阻断应用启动")

# Growth records are removed from active UI, routes, commands, models and dashboard payload.
growth_forbidden = {
    "src/App.tsx": ["GrowthPage", 'path="growth"'],
    "src/components/Sidebar.tsx": ["成长记录", 'to: "/growth"'],
    "src/pages/DashboardPage.tsx": ["本月成长摘要", "data.growth"],
    "src/types.ts": ["interface GrowthSummary", "growth: GrowthSummary"],
    "src-tauri/src/models.rs": ["struct GrowthSummary", "struct GrowthEvent", "pub growth:"],
    "src-tauri/src/commands/planning.rs": ["pub fn growth_summary", "pub fn growth_events_list"],
    "src-tauri/src/commands/system.rs": ["fn compute_growth", "fn growth_numbers"],
    "src-tauri/src/lib.rs": ["growth_summary", "growth_events_list"],
}
for rel, tokens in growth_forbidden.items():
    path = ROOT / rel
    if not path.exists():
        continue
    source = path.read_text(encoding="utf-8")
    for token in tokens:
        if token in source:
            errors.append(f"成长记录模块仍有活动代码：{rel} -> {token}")
if (ROOT / "src" / "pages" / "GrowthPage.tsx").exists():
    errors.append("成长记录页面仍存在：src/pages/GrowthPage.tsx")



# Stage B1.5 desktop interaction hardening checks.
try:
    desktop_host = (ROOT / "src" / "components" / "DesktopBehaviorHost.tsx").read_text(encoding="utf-8")
    desktop_logic = (ROOT / "src" / "lib" / "desktopBehavior.ts").read_text(encoding="utf-8")
    app_source = (ROOT / "src" / "App.tsx").read_text(encoding="utf-8")
    modal_source = (ROOT / "src" / "components" / "Modal.tsx").read_text(encoding="utf-8")
    drawer_source = (ROOT / "src" / "components" / "Drawer.tsx").read_text(encoding="utf-8")
    quick_capture_source = (ROOT / "src" / "components" / "QuickCaptureDrawer.tsx").read_text(encoding="utf-8")
    for token in [
        'document.addEventListener("contextmenu"',
        'document.addEventListener("wheel"',
        'app:save-current',
        'performEditableAction',
        'event.defaultPrevented',
    ]:
        if token not in desktop_host:
            errors.append(f"桌面交互宿主缺少实现：{token}")
    for token in [
        'getDesktopShortcutAction',
        'replaceEditableSelection',
        'navigator.clipboard',
        'F12',
        'ArrowLeft',
    ]:
        if token not in desktop_logic:
            errors.append(f"桌面交互逻辑缺少实现：{token}")
    if "<DesktopBehaviorHost />" not in app_source:
        errors.append("App.tsx 未挂载桌面交互宿主")
    if 'data-desktop-dialog-layer="true"' not in modal_source or 'data-desktop-dialog-layer="true"' not in drawer_source:
        errors.append("弹窗或抽屉未接入桌面焦点层")
    if "requestConfirm" not in quick_capture_source or "window.confirm" in quick_capture_source:
        errors.append("快速记录关闭保护未使用应用内确认弹窗")
except Exception as exc:
    errors.append(f"桌面交互加固检查失败：{exc}")


# Stage B2 task and research-stage management checks.
try:
    project_commands = (ROOT / "src-tauri" / "src" / "commands" / "projects.rs").read_text(encoding="utf-8")
    models_source = (ROOT / "src-tauri" / "src" / "models.rs").read_text(encoding="utf-8")
    lib_source = (ROOT / "src-tauri" / "src" / "lib.rs").read_text(encoding="utf-8")
    project_page = (ROOT / "src" / "pages" / "ProjectDetailPage.tsx").read_text(encoding="utf-8")
    project_overview_tab = (ROOT / "src" / "pages" / "project-detail" / "OverviewTab.tsx").read_text(encoding="utf-8")
    project_tasks_tab = (ROOT / "src" / "pages" / "project-detail" / "TasksTab.tsx").read_text(encoding="utf-8")
    project_detail_ui = project_page + project_overview_tab + project_tasks_tab
    project_workspace = (ROOT / "src" / "lib" / "projectWorkspace.ts").read_text(encoding="utf-8")
    types_source = (ROOT / "src" / "types.ts").read_text(encoding="utf-8")
    css_source = (ROOT / "src" / "app.css").read_text(encoding="utf-8")

    for token in [
        "pub fn task_update",
        "pub fn task_delete",
        "pub fn project_stages_save",
        "fn apply_project_stages",
        "fn validate_stage_save_input",
        "fn task_status_progress",
        "status<>'cancelled'",
        "project_stage_weight",
    ]:
        if token not in project_commands:
            errors.append(f"阶段 B2 后端缺少实现：{token}")
    for token in [
        "TaskUpdateInput",
        "ProjectStagesSaveInput",
        "ProjectStageMigrationInput",
        "pub task_count: i64",
    ]:
        if token not in models_source:
            errors.append(f"阶段 B2 数据模型缺少：{token}")
    for token in [
        "commands::projects::project_stages_save",
        "commands::projects::task_update",
        "commands::projects::task_delete",
        "commands::system::data_delete_all",
    ]:
        if token not in lib_source:
            errors.append(f"阶段 B2 命令未注册或历史命令被覆盖：{token}")
    for token in [
        "管理项目阶段",
        "迁移并删除阶段",
        "task-kanban-card",
        "task-title-button",
    ]:
        if token not in project_detail_ui:
            errors.append(f"阶段 B2 项目详情页缺少实现：{token}")
    for token in [
        'commands.invoke<void>("project_stages_save"',
        'commands.invoke<void>("task_update"',
        'commands.invoke<void>("task_delete"',
    ]:
        if token not in project_workspace:
            errors.append(f"阶段 B2 项目工作区接口缺少实现：{token}")
    for token in [
        "taskCount: number",
        "ProjectStagesSaveInput",
        "TaskUpdateInput",
    ]:
        if token not in types_source:
            errors.append(f"阶段 B2 前端类型缺少：{token}")
    for token in [
        ".stage-manager-row",
        ".task-table",
        ".task-kanban-card",
        ".readonly-notice",
    ]:
        if token not in css_source:
            errors.append(f"阶段 B2 样式缺少：{token}")
    for obsolete_header in ["<th>截止时间</th>", "<th>预计耗时</th>", "<th>依赖</th>", "<th>完成进度</th>"]:
        if obsolete_header in project_tasks_tab:
            errors.append(f"任务清单仍显示无法维护的旧字段：{obsolete_header}")
except Exception as exc:
    errors.append(f"阶段 B2 检查失败：{exc}")


# Stage B/C/D completion checks.
try:
    migration_011 = (ROOT / "src-tauri" / "migrations" / "011_stage_bcd_completion.sql").read_text(encoding="utf-8")
    workflow_source = (ROOT / "src-tauri" / "src" / "commands" / "workflow.rs").read_text(encoding="utf-8")
    system_source = (ROOT / "src-tauri" / "src" / "commands" / "system.rs").read_text(encoding="utf-8")
    services_source = (ROOT / "src-tauri" / "src" / "services" / "mod.rs").read_text(encoding="utf-8")
    settings_source = (ROOT / "src" / "pages" / "SettingsPage.tsx").read_text(encoding="utf-8")
    dashboard_source = (ROOT / "src" / "pages" / "DashboardPage.tsx").read_text(encoding="utf-8")
    review_source = (ROOT / "src" / "pages" / "ReviewPage.tsx").read_text(encoding="utf-8")
    calendar_source = (ROOT / "src" / "pages" / "CalendarPage.tsx").read_text(encoding="utf-8")
    knowledge_source = (ROOT / "src" / "pages" / "KnowledgePage.tsx").read_text(encoding="utf-8")
    topbar_source = (ROOT / "src" / "components" / "Topbar.tsx").read_text(encoding="utf-8")
    app_source = (ROOT / "src" / "App.tsx").read_text(encoding="utf-8")
    css_source = (ROOT / "src" / "app.css").read_text(encoding="utf-8")

    for token in ["daily_focus_tasks", "export_records", "operation_logs", "entity_type", "file_watch_enabled"]:
        if token not in migration_011:
            errors.append(f"迁移 011 缺少阶段 B/C/D 数据结构：{token}")
    for command in [
        "daily_focus_get", "daily_focus_save", "calendar_event_update", "calendar_event_delete",
        "reminders_due", "notification_mark_read", "notifications_mark_all_read",
        "countdown_create", "countdown_update", "countdown_delete",
        "literature_projects_set", "knowledge_card_update", "knowledge_card_delete",
        "data_export", "project_report_export", "system_health_get", "diagnostics_export",
        "managed_files_scan_all",
    ]:
        if not re.search(rf"pub\s+(?:async\s+)?fn\s+{command}\b", workflow_source):
            errors.append(f"阶段 B/C 后端缺少命令：{command}")
    for token in ["pub mod diagnostics;", "pub mod export;", "pub mod data_reset;"]:
        if token not in services_source:
            errors.append(f"阶段 C 服务未注册：{token}")
    for token in ["data_delete_all", "validate_settings", "file_watch_interval_minutes"]:
        if token not in system_source:
            errors.append(f"系统设置与安全重置缺少实现：{token}")
    for token in ["确认今日三件事", "daily_focus_save", "countdown_create"]:
        if token not in dashboard_source:
            errors.append(f"阶段 B3 首页闭环缺少：{token}")
    for token in ["app:save-current", "beforeunload", "queueSave", "flushPendingSave"]:
        if token not in review_source:
            errors.append(f"阶段 B4 日复盘保存保护缺少：{token}")
    for token in ["calendar_event_update", "calendar_event_delete", "reminderMinutes"]:
        if token not in calendar_source:
            errors.append(f"阶段 B5 日历维护缺少：{token}")
    for token in ["notification_mark_read", "notifications_mark_all_read", "notification--unread"]:
        if token not in topbar_source:
            errors.append(f"阶段 B6 通知闭环缺少：{token}")
    for token in ["literature_projects_set", "knowledge_card_update", "knowledge_card_delete", "ProjectChecklist"]:
        if token not in knowledge_source:
            errors.append(f"阶段 B7 知识关联闭环缺少：{token}")
    for token in ["managed_files_scan_all", "system_health_get", "data_export", "project_report_export", "data_delete_all"]:
        if token not in settings_source:
            errors.append(f"阶段 B/C 设置入口缺少：{token}")
    for token in ["<ReminderHost />", "<AppErrorBoundary>"]:
        if token not in app_source:
            errors.append(f"阶段 C 全局可靠性宿主缺少：{token}")
    for token in [".health-checks", ".export-grid", ".danger-zone", ".focus-manager"]:
        if token not in css_source:
            errors.append(f"阶段 B/C 界面样式缺少：{token}")

    release_script = (ROOT / "scripts" / "build_windows_release.ps1").read_text(encoding="utf-8")
    release_runner = (ROOT / "scripts" / "run_v1_1_release_validation.ps1").read_text(encoding="utf-8")
    diagnostic_script = (ROOT / "scripts" / "build_and_diagnose.ps1").read_text(encoding="utf-8")
    release_check = (ROOT / "scripts" / "release_check.py").read_text(encoding="utf-8")
    for token in ["npm ci", "run_v1_1_release_validation.ps1", "BuildInstaller", "release-manifest.json"]:
        if token not in release_script:
            errors.append(f"阶段 D 最终发布入口缺少：{token}")
    for token in ["run_e1_validation.ps1", "BuildInstaller", "release_check.py"]:
        if token not in release_runner:
            errors.append(f"阶段 D Release 验证入口缺少：{token}")
    for token in ["前端类型检查", "Rust Clippy 严格检查", "Rust 完整测试", "Tauri Windows 安装包构建"]:
        if token not in diagnostic_script:
            errors.append(f"阶段 D 全链路诊断缺少：{token}")
    for token in ["package-lock.json", "Cargo.lock", "version", "tauri.conf.json"]:
        if token not in release_check:
            errors.append(f"阶段 D 发布检查缺少：{token}")
except Exception as exc:
    errors.append(f"阶段 B/C/D 完整性检查失败：{exc}")


# Mail manager E2.1 receive/read foundation checks.
try:
    mail_migration = (ROOT / "src-tauri" / "migrations" / "013_mail_receive_foundation.sql").read_text(encoding="utf-8")
    mail_commands = (ROOT / "src-tauri" / "src" / "commands" / "mail.rs").read_text(encoding="utf-8")
    mail_page = (ROOT / "src" / "pages" / "MailManagerPage.tsx").read_text(encoding="utf-8")
    credential_source = (ROOT / "src-tauri" / "src" / "services" / "credential_store.rs").read_text(encoding="utf-8")
    probe_source = (ROOT / "src-tauri" / "src" / "services" / "imap_probe.rs").read_text(encoding="utf-8")
    external_process_source = (ROOT / "src-tauri" / "src" / "services" / "external_process.rs").read_text(encoding="utf-8")
    mail_sync_service = (ROOT / "src-tauri" / "src" / "services" / "mail_sync.rs").read_text(encoding="utf-8")
    mail_mime_service = (ROOT / "src-tauri" / "src" / "services" / "mail_mime.rs").read_text(encoding="utf-8")
    sidebar_source = (ROOT / "src" / "components" / "Sidebar.tsx").read_text(encoding="utf-8")
    app_source = (ROOT / "src" / "App.tsx").read_text(encoding="utf-8")
    lib_source = (ROOT / "src-tauri" / "src" / "lib.rs").read_text(encoding="utf-8")
    workflow_source = (ROOT / "src-tauri" / "src" / "commands" / "workflow.rs").read_text(encoding="utf-8")
    topbar_source = (ROOT / "src" / "components" / "Topbar.tsx").read_text(encoding="utf-8")
    services_source = (ROOT / "src-tauri" / "src" / "services" / "mod.rs").read_text(encoding="utf-8")

    for token in [
        "mail_accounts", "mail_folders", "mail_messages", "mail_message_attachments",
        "mail_message_search", "credential_target", "schema_migrations(version) VALUES(13)",
        "DROP TRIGGER IF EXISTS mail_records_search_insert",
    ]:
        if token not in mail_migration:
            errors.append(f"E2.1 邮件接收迁移缺少：{token}")

    for command in [
        "mail_accounts_summary", "mail_accounts_list", "mail_account_test",
        "mail_account_save", "mail_account_set_enabled", "mail_account_delete",
        "mail_folders_list", "mail_messages_list", "mail_message_get",
        "mail_threads_list", "mail_thread_get",
    ]:
        if not re.search(rf"pub\s+(?:async\s+)?fn\s+{command}\b", mail_commands):
            errors.append(f"E2.1 邮件后端缺少命令：{command}")
        if f"commands::mail::{command}" not in lib_source:
            errors.append(f"E2.1 邮件命令未注册：{command}")

    for token in [
        "CredWriteW", "CredReadW", "CredDeleteW", "GResearchCockpit/mail/",
    ]:
        if token not in credential_source:
            errors.append(f"Windows 安全凭据实现缺少：{token}")
    for token in [
        "SslStream", "AuthenticateAsClient", "CAPABILITY", "STARTTLS", "LOGIN",
        "GRC_IMAP_PASSWORD",
    ]:
        if token not in probe_source:
            errors.append(f"IMAP 加密连接测试缺少：{token}")
    if "external_process::hidden_powershell()" not in probe_source or "0x0800_0000" not in external_process_source:
        errors.append("IMAP 加密连接测试缺少统一的隐藏进程适配器")
    for token in ["pub mod credential_store;", "pub mod external_process;", "pub mod imap_probe;", "pub mod mail_threads;"]:
        if token not in services_source:
            errors.append(f"E2.1 邮件服务未注册：{token}")
    for token in ["In-Reply-To", "References", "thread_key_for_message", "ensure_thread_keys_repaired"]:
        if token not in mail_mime_service and token not in mail_sync_service and token not in mail_commands:
            errors.append(f"E2.1 邮件会话聚合缺少：{token}")

    for token in [
        "邮件管家", "/mail", "mail_accounts_list", "mail_account_test",
        "mail_account_save", "mail_folders_list", "mail_threads_list",
        "Windows 凭据管理器",
    ]:
        if token not in mail_page and token not in sidebar_source and token not in app_source:
            errors.append(f"E2.1 邮件前端缺少实现：{token}")
    for removed_token in [
        "mail_record_save", "mail_attachments_import", "mail_open_compose",
        "mail_templates_list", "模板管理", "新建邮件记录",
    ]:
        if removed_token in mail_page:
            errors.append(f"E2.1 邮件页面仍暴露旧手工工作流：{removed_token}")
    if "collect_due_follow_ups" in workflow_source:
        errors.append("提醒轮询仍接入旧邮件跟进记录")

    home_position = sidebar_source.find('label: "首页"')
    mail_position = sidebar_source.find('label: "邮件管家"')
    projects_position = sidebar_source.find('label: "科研项目"')
    if min(home_position, mail_position, projects_position) < 0 or not (
        home_position < mail_position < projects_position
    ):
        errors.append("邮件管家未放在首页和科研项目之间")
    if '"mail_message"' not in topbar_source or "item.actionPath" not in topbar_source:
        errors.append("全局搜索未接通接收邮件跳转")

    for token in [
        "MAIL_ACCOUNTS_LIST_SQL", "MAIL_FOLDERS_LIST_SQL", "MAIL_ATTACHMENTS_LIST_SQL",
        "provider_uses_email_as_username",
        "known_providers_use_full_email_as_login_username",
    ]:
        if token not in mail_commands:
            errors.append(f"E2.1 邮件查询或登录用户名修复缺少：{token}")
    for broken_sql in ["FROM mail_accounts\\", "FROM mail_folders\\"]:
        if broken_sql in mail_commands:
            errors.append(f"E2.1 邮件 SQL 仍可能拼接丢失空格：{broken_sql}")
    for token in [
        "providerUsesEmail", "readOnly={providerUsesEmail",
        "完整邮箱地址",
    ]:
        if token not in mail_page:
            errors.append(f"E2.1 邮箱登录用户名界面修复缺少：{token}")
    for token in ["friendly_probe_error", "完整邮箱地址", "客户端授权码"]:
        if token not in probe_source:
            errors.append(f"E2.1 IMAP 错误提示修复缺少：{token}")
except Exception as exc:
    errors.append(f"E2.1 邮件接收基础检查失败：{exc}")

# Stage E1 installed-app smoke-test and storage-layout fixes.
try:
    main_source = (ROOT / "src-tauri" / "src" / "main.rs").read_text(encoding="utf-8")
    files_source = (ROOT / "src-tauri" / "src" / "commands" / "files.rs").read_text(encoding="utf-8")
    knowledge_commands = (ROOT / "src-tauri" / "src" / "commands" / "knowledge.rs").read_text(encoding="utf-8")
    workspace_source = (ROOT / "src-tauri" / "src" / "services" / "workspace.rs").read_text(encoding="utf-8")
    workflow_source = (ROOT / "src-tauri" / "src" / "commands" / "workflow.rs").read_text(encoding="utf-8")
    lib_source = (ROOT / "src-tauri" / "src" / "lib.rs").read_text(encoding="utf-8")
    project_source = (ROOT / "src" / "pages" / "ProjectDetailPage.tsx").read_text(encoding="utf-8")
    types_source = (ROOT / "src" / "types.ts").read_text(encoding="utf-8")

    if '#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]' not in main_source:
        errors.append("Release 主程序未关闭 Windows 控制台窗口")

    for token in [
        "pub(crate) fn reveal_existing_path",
        "fs::canonicalize(target)",
        "strip_extended_length_prefix",
        'Command::new("explorer.exe")',
        "command.raw_arg(select_argument(&target))",
        'OsString::from("/select,\\\"")',
    ]:
        if token not in files_source:
            errors.append(f"Windows Explorer 文件定位缺少实现：{token}")
    if "SHOpenFolderAndSelectItems" in files_source or "SHParseDisplayName" in files_source:
        errors.append("文件定位仍使用会错误跳转到文档目录的 Shell PIDL 实现")
    for source_name, source in [("KnowledgePage", (ROOT / "src" / "pages" / "KnowledgePage.tsx").read_text(encoding="utf-8")), ("ProjectDetailPage", project_source)]:
        if 'command<string>("literature_reveal"' in source:
            errors.append(f"{source_name} 仍把文献路径往返传给前端，未使用后端直接定位")
    if "files::reveal_existing_path(Path::new(&path))" not in knowledge_commands:
        errors.append("文献定位命令未在 Rust 后端直接调用 Explorer")

    for token in [
        "pub fn folder_parent_path",
        "None => Ok(literature_root(root))",
        "return Ok(literature_uncategorized_dir(root))",
        'LITERATURE_STORAGE_LAYOUT_VERSION: &str = "2"',
        "literature_storage_reconcile_needed",
        "mark_literature_storage_reconciled",
    ]:
        if token not in workspace_source:
            errors.append(f"文献根级文件夹布局修复缺少实现：{token}")

    if knowledge_commands.count("workspace::folder_parent_path") < 2:
        errors.append("文献文件夹新建或移动仍可能把根级分类放入未分类目录")
    for token in [
        "cleanup_legacy_root_folder_artifacts",
        "remove_empty_directory_tree",
        "workspace::mark_literature_storage_reconciled(pool)",
    ]:
        if token not in knowledge_commands:
            errors.append(f"旧版未分类嵌套目录自动修复缺少实现：{token}")
    for token in [
        "literature_storage_reconcile_needed",
        "reconcile_all_literature_storage",
        'record_maintenance_error(&state, "文献物理目录同步失败"',
    ]:
        if token not in lib_source:
            errors.append(f"文献目录布局升级未接入启动流程：{token}")

    for token in ["pub fn project_literature_list", "pub fn literature_project_unlink", "ProjectLiteratureFile"]:
        if token not in workflow_source:
            errors.append(f"项目侧文献关联查询缺少后端实现：{token}")
    for token in ["commands::workflow::project_literature_list", "commands::workflow::literature_project_unlink"]:
        if token not in lib_source:
            errors.append(f"项目侧文献关联命令未注册：{token}")
    for token in ["知识库关联文献"]:
        if token not in project_source:
            errors.append(f"项目文件页缺少关联文献显示闭环：{token}")
    for token in ["project_literature_list", "literature_project_unlink"]:
        if token not in project_files_source:
            errors.append(f"项目文件模块缺少关联文献显示闭环：{token}")
    if "ProjectLiteratureFile" not in types_source or (
        "ProjectLiteratureFile" not in project_source and "ProjectLiteratureFile" not in project_files_source
    ):
        errors.append("前端缺少 ProjectLiteratureFile 类型或页面接入")

    tauri_config = json.loads((ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
    bundle = tauri_config.get("bundle", {})
    resources = bundle.get("resources", {})
    nsis = bundle.get("windows", {}).get("nsis", {})
    if resources.get("windows/remove-user-data.ps1") != "uninstall/remove-user-data.ps1":
        errors.append("NSIS 安装包未携带外部数据目录清理脚本")
    if nsis.get("installerHooks") != "./windows/installer-hooks.nsh":
        errors.append("NSIS 安装包未注册卸载钩子")

    hook_source = (ROOT / "src-tauri" / "windows" / "installer-hooks.nsh").read_text(encoding="utf-8-sig")
    cleanup_source = (ROOT / "src-tauri" / "windows" / "remove-user-data.ps1").read_text(encoding="utf-8-sig")
    for token in [
        "NSIS_HOOK_PREUNINSTALL",
        "$DeleteAppDataCheckboxState = 1",
        "$UpdateMode <> 1",
        "remove-user-data.ps1",
        'BundleId "${BUNDLEID}"',
    ]:
        if token not in hook_source:
            errors.append(f"NSIS 外部数据卸载钩子缺少实现：{token}")
    for token in [
        "bootstrap.json",
        "$bootstrap.dataRoot",
        "g_research_cockpit.db",
        "Refusing to delete a drive root",
        "Refusing to delete a protected user directory",
        "Remove-Item -LiteralPath $dataRoot -Recurse -Force",
    ]:
        if token not in cleanup_source:
            errors.append(f"外部数据安全清理脚本缺少实现：{token}")
except Exception as exc:
    errors.append(f"Stage E1 安装版与存储修复检查失败：{exc}")


# Unified page-title row checks.
try:
    page_header_source = (ROOT / "src" / "components" / "PageHeader.tsx").read_text(encoding="utf-8")
    css_source = (ROOT / "src" / "app.css").read_text(encoding="utf-8")
    if "hasNavigationContext" not in page_header_source:
        errors.append("页面标题组件仍会渲染空面包屑行")
    if "page-header__description" in page_header_source:
        errors.append("页面标题下方仍在渲染介绍文字")
    for token in [
        ".page-header__main { min-width: 0; display: flex; align-items: center;",
        ".page-header__main h1 { margin: 0;",
    ]:
        if token not in css_source:
            errors.append(f"页面标题与右侧操作同排样式缺少：{token}")
    if ".page-header__top { align-items: flex-start; flex-direction: column;" in css_source:
        errors.append("窄窗口仍会把页面标题和右侧操作拆成上下两行")
except Exception as exc:
    errors.append(f"统一页面标题检查失败：{exc}")

try:
    tauri_config = json.loads((ROOT / "src-tauri" / "tauri.conf.json").read_text(encoding="utf-8"))
    windows = tauri_config.get("app", {}).get("windows", [])
    if not windows or windows[0].get("dragDropEnabled") is not True:
        errors.append("Tauri 主窗口未显式启用原生文件拖拽")
    file_drop_service = (ROOT / "src-tauri" / "src" / "services" / "file_drop.rs").read_text(encoding="utf-8")
    system_source = (ROOT / "src-tauri" / "src" / "commands" / "system.rs").read_text(encoding="utf-8")
    lib_source = (ROOT / "src-tauri" / "src" / "lib.rs").read_text(encoding="utf-8")
    knowledge_source = (ROOT / "src" / "pages" / "KnowledgePage.tsx").read_text(encoding="utf-8")
    drop_source = (ROOT / "src" / "lib" / "pdfDrop.ts").read_text(encoding="utf-8")
    for token in ["WebviewEvent::DragDrop", "app-file-drop", "process_is_elevated"]:
        if token not in file_drop_service:
            errors.append(f"Rust PDF 拖拽桥接缺少：{token}")
    if "pub fn drag_drop_diagnostics" not in system_source:
        errors.append("缺少拖拽诊断命令")
    if ".on_webview_event(" not in lib_source or "commands::system::drag_drop_diagnostics" not in lib_source:
        errors.append("Rust 拖拽桥接或诊断命令未注册")
    for token in ["subscribePdfFileDrop", "rust-bridge", "tauri-api", "DUPLICATE_EVENT_WINDOW_MS"]:
        if token not in drop_source:
            errors.append(f"前端 PDF 拖拽双通道缺少：{token}")
    for token in ["pdf-drop-status", "pdf-drop-diagnostic", "selectDroppedPdfPaths", "subscribePdfFileDrop"]:
        if token not in knowledge_source:
            errors.append(f"知识库 PDF-only 拖拽界面缺少：{token}")
    if "drag_drop_diagnostics" in knowledge_source:
        errors.append("知识库仍启用管理员权限拖拽提示；当前产品规则要求关闭该提示")
except Exception as exc:
    errors.append(f"PDF 原生拖拽加固检查失败：{exc}")


# Complete E-stage mail synchronization and in-app PDF reader checks.
try:
    migration_014 = (ROOT / "src-tauri/migrations/014_mail_sync_runtime.sql").read_text(encoding="utf-8")
    migration_015 = (ROOT / "src-tauri/migrations/015_pdf_reader.sql").read_text(encoding="utf-8")
    mail_commands = (ROOT / "src-tauri/src/commands/mail.rs").read_text(encoding="utf-8")
    mail_sync_service = (ROOT / "src-tauri/src/services/mail_sync.rs").read_text(encoding="utf-8")
    imap_sync_service = (ROOT / "src-tauri/src/services/imap_sync.rs").read_text(encoding="utf-8")
    imap_probe_service = (ROOT / "src-tauri/src/services/imap_probe.rs").read_text(encoding="utf-8")
    imap_action_service = (ROOT / "src-tauri/src/services/imap_action.rs").read_text(encoding="utf-8")
    mail_mime_service = (ROOT / "src-tauri/src/services/mail_mime.rs").read_text(encoding="utf-8")
    oauth_service = (ROOT / "src-tauri/src/services/oauth.rs").read_text(encoding="utf-8")
    pdf_commands = (ROOT / "src-tauri/src/commands/pdf_reader.rs").read_text(encoding="utf-8")
    mail_page = (ROOT / "src/pages/MailManagerPage.tsx").read_text(encoding="utf-8")
    pdf_page = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    pdf_workspace_module = (ROOT / "src/lib/pdfWorkspace.ts").read_text(encoding="utf-8")
    app_source = (ROOT / "src/App.tsx").read_text(encoding="utf-8")
    reminder_source = (ROOT / "src/components/ReminderHost.tsx").read_text(encoding="utf-8")
    lib_source = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    knowledge_source = (ROOT / "src-tauri/src/commands/knowledge.rs").read_text(encoding="utf-8")
    types_source = (ROOT / "src/types.ts").read_text(encoding="utf-8")

    for token in [
        "mail_sync_runs", "pending_read_state", "pending_starred_state",
        "remote_deleted", "oauth_client_id", "mail_background_sync_enabled",
        "schema_migrations(version) VALUES(14)",
    ]:
        if token not in migration_014:
            errors.append(f"E2 邮件同步迁移缺少：{token}")
    for token in [
        "literature_reading_states", "literature_bookmarks", "literature_annotations",
        "schema_migrations(version) VALUES(15)",
    ]:
        if token not in migration_015:
            errors.append(f"E3 PDF 阅读迁移缺少：{token}")

    for token in [
        "mail_account_sync", "mail_sync_all",
        "mail_message_set_read", "mail_message_set_starred",
        "mail_attachment_download", "mail_account_oauth_authorize",
        "mail_settings_get", "mail_settings_save",
    ]:
        if not re.search(rf"pub\s+(?:async\s+)?fn\s+{token}\b", mail_commands):
            errors.append(f"E2 邮件运行时命令缺少：{token}")
        if f"commands::mail::{token}" not in lib_source:
            errors.append(f"E2 邮件运行时命令未注册：{token}")

    for token in ["sync_account_with_cancel", "sync_with_cancel", "flush_pending_flags", "UIDVALIDITY"]:
        if token not in (mail_sync_service + imap_sync_service):
            errors.append(f"E2 增量同步与离线队列缺少：{token}")
    for token in ["Test-NetEaseImapHost", 'ID ("name" "G Research Cockpit"', "imap.163.com", "imap.126.com", "imap.yeah.net"]:
        if token not in imap_sync_service or token not in imap_probe_service:
            errors.append(f"E2 网易 IMAP ID 兼容缺少：{token}")
    for token in ["UID STORE", "AUTHENTICATE XOAUTH2"]:
        if token not in imap_action_service:
            errors.append(f"E2 远程邮件标志同步缺少：{token}")
    for token in ["\\Seen", "\\Flagged"]:
        if token not in mail_sync_service:
            errors.append(f"E2 远程邮件标志同步缺少：{token}")
    for token in ["sanitize_html", "attachments", "multipart", "script", "iframe", "form"]:
        if token.lower() not in mail_mime_service.lower():
            errors.append(f"E2 MIME/HTML 安全处理缺少：{token}")
    for token in [
        'data-remote-src',
        '[远程图片已阻止]',
        'escape_html_attribute(source_value)',
    ]:
        if token not in mail_mime_service:
            errors.append(f"E2 邮件远程图片隐私保护缺少：{token}")
    for token in [
        'mailHtmlHasRemoteImages(item.htmlBody)',
        'settings.allowRemoteImages',
        '显示此邮件图片',
    ]:
        if token not in mail_page:
            errors.append(f"E2 邮件远程图片前端控制缺少：{token}")
    tauri_config_source = (ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8")
    system_source = (ROOT / "src-tauri/src/commands/system.rs").read_text(encoding="utf-8")
    if '"scope": []' not in tauri_config_source:
        errors.append("Asset Protocol 静态 scope 应保持为空并由运行时按数据根目录授权")
    for token in ["asset_protocol_scope()", "allow_directory(&root, true)"]:
        if token not in lib_source:
            errors.append(f"Asset Protocol 启动授权缺少：{token}")
    for token in ["update_asset_protocol_root", "forbid_directory(previous, true)"]:
        if token not in system_source:
            errors.append(f"Asset Protocol 数据目录切换保护缺少：{token}")
    for token in [
        "code_verifier", "refresh_token", "127.0.0.1", "access_token",
        "client_secret", "Invoke-OAuthToken", "accessToken=", "refreshToken=",
    ]:
        if token not in oauth_service:
            errors.append(f"E2 OAuth2 PKCE/令牌交换/刷新缺少：{token}")
    if "OAuth 客户端密钥" not in mail_page or "oauthClientSecret" not in mail_page:
        errors.append("E2 Gmail OAuth 桌面客户端密钥输入缺少")
    for token in ["统一收件箱", "同步全部", "mailHtmlDocument", "mailHtmlHasRemoteImages", "mail_threads_list"]:
        if token not in mail_page:
            errors.append(f"E2 邮件工作台缺少：{token}")

    for token in [
        "pdf_reader_prepare", "pdf_reading_state_save", "pdf_bookmark_toggle",
        "pdf_bookmark_set", "pdf_page_text_get", "pdf_annotation_save", "pdf_text_search",
        "pdf_ocr_index",
    ]:
        if f"pub " not in pdf_commands or token not in pdf_commands:
            errors.append(f"E3 PDF 阅读命令缺少：{token}")
        if f"commands::pdf_reader::{token}" not in lib_source:
            errors.append(f"E3 PDF 阅读命令未注册：{token}")
    for token in [
        "convertFileSrc", "requestFullscreen", "PdfEditorWorkspace",
        "toggleCurrentPageBookmark", "handleEditorSelection",
        'setViewMode("continuous")', 'setViewMode("single")',
        "高亮并编辑标注",
    ]:
        if token not in pdf_page:
            errors.append(f"E3 PDF 阅读界面缺少：{token}")
    for token in ["pdf_text_search", "pdf_bookmark_set", "pdf_annotation_save"]:
        if token not in pdf_workspace_module:
            errors.append(f"E3 PDF 工作流模块缺少：{token}")
    if 'from "../lib/backend"' in pdf_page or "command(" in pdf_page:
        errors.append("E3 PDF 阅读页面不应绕过 pdfWorkspace 直接调用后端")
    if 'path="knowledge/:id/read"' not in app_source:
        errors.append("E3 应用路由缺少 PDF 阅读页面")
    for token in ["last_read_page", "total_pages", "reading_progress"]:
        if token not in knowledge_source:
            errors.append(f"知识库列表缺少阅读进度字段：{token}")
    for token in ["lastReadPage", "totalPages", "readingProgress"]:
        if token not in types_source:
            errors.append(f"前端文献类型缺少阅读进度字段：{token}")

    for token in ["registerActionTypes", "onAction", "actionPath"]:
        if token not in reminder_source:
            errors.append(f"E2 新邮件通知点击跳转缺少：{token}")
    if "run_mail_sync_if_due" not in lib_source:
        errors.append("E2 后台定时同步未接入 Tauri 运行时")

    with tempfile.TemporaryDirectory() as temp_dir:
        database = Path(temp_dir) / "e-stage.db"
        connection = sqlite3.connect(database)
        try:
            for migration in sorted((ROOT / "src-tauri/migrations").glob("*.sql")):
                connection.executescript(migration.read_text(encoding="utf-8"))
            connection.execute(
                "INSERT INTO literature(id,title,first_author,authors,author_details) VALUES(?,?,?,?,?)",
                ("e-pdf", "E PDF", "Researcher", "[]", "[]"),
            )
            connection.execute(
                "INSERT INTO literature_reading_states(literature_id,current_page,total_pages,read_status) VALUES(?,?,?,?)",
                ("e-pdf", 5, 10, "reading"),
            )
            state = connection.execute(
                "SELECT current_page,total_pages,read_status FROM literature_reading_states WHERE literature_id='e-pdf'"
            ).fetchone()
            if state != (5, 10, "reading"):
                errors.append("E3 PDF 阅读状态写入失败")

            connection.execute(
                "INSERT INTO mail_accounts(id,display_name,email,imap_host,imap_port,security,username,credential_target) VALUES(?,?,?,?,?,?,?,?)",
                ("e-mail", "E Mail", "mail@example.com", "imap.example.com", 993, "tls", "mail@example.com", "GRC/e-mail"),
            )
            connection.execute(
                "INSERT INTO mail_folders(id,account_id,remote_name,display_name,special_use) VALUES(?,?,?,?,?)",
                ("e-inbox", "e-mail", "INBOX", "收件箱", "inbox"),
            )
            connection.execute(
                "INSERT INTO mail_messages(id,account_id,folder_id,remote_uid,subject,text_body) VALUES(?,?,?,?,?,?)",
                ("e-message", "e-mail", "e-inbox", 1, "科研进展", "实验结果"),
            )
            if connection.execute(
                "SELECT COUNT(*) FROM mail_message_search WHERE mail_message_search MATCH ?",
                ('"科研进展"',),
            ).fetchone()[0] != 1:
                errors.append("E2 邮件全文索引未建立")
            connection.execute("UPDATE mail_messages SET remote_deleted=1 WHERE id='e-message'")
            if connection.execute(
                "SELECT COUNT(*) FROM mail_message_search WHERE message_id='e-message'"
            ).fetchone()[0] != 0:
                errors.append("E2 远程删除邮件仍残留于全文索引")
            connection.execute("UPDATE mail_messages SET remote_deleted=0 WHERE id='e-message'")
            if connection.execute(
                "SELECT COUNT(*) FROM mail_message_search WHERE message_id='e-message'"
            ).fetchone()[0] != 1:
                errors.append("E2 邮件恢复后全文索引缺失或重复")
        finally:
            connection.close()
except Exception as exc:
    errors.append(f"完整 E 阶段检查失败：{exc}")

try:
    project_detail_source = (ROOT / "src/pages/ProjectDetailPage.tsx").read_text(encoding="utf-8")
    competition_page_source = (ROOT / "src/pages/CompetitionProjectsPage.tsx").read_text(encoding="utf-8")
    personal_page_source = (ROOT / "src/pages/PersonalFilesPage.tsx").read_text(encoding="utf-8")
    sidebar_source = (ROOT / "src/components/Sidebar.tsx").read_text(encoding="utf-8")
    app_source = (ROOT / "src/App.tsx").read_text(encoding="utf-8")
    competition_command_source = (ROOT / "src-tauri/src/commands/competitions.rs").read_text(encoding="utf-8")
    personal_command_source = (ROOT / "src-tauri/src/commands/personal_files.rs").read_text(encoding="utf-8")
    trash_source = (ROOT / "src-tauri/src/services/trash.rs").read_text(encoding="utf-8")
    app_css_source = (ROOT / "src/app.css").read_text(encoding="utf-8")
    drop_source = (ROOT / "src/lib/pdfDrop.ts").read_text(encoding="utf-8")
    backup_source = (ROOT / "src-tauri/src/services/backup.rs").read_text(encoding="utf-8")
    reset_source = (ROOT / "src-tauri/src/services/data_reset.rs").read_text(encoding="utf-8")
    state_source_personal = (ROOT / "src-tauri/src/state.rs").read_text(encoding="utf-8")
    export_source_personal = (ROOT / "src-tauri/src/services/export.rs").read_text(encoding="utf-8")
    lib_source_personal = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    services_mod_source = (ROOT / "src-tauri/src/services/mod.rs").read_text(encoding="utf-8")
    import_operation_source = (ROOT / "src-tauri/src/services/import_operation.rs").read_text(encoding="utf-8")
    import_tree_source = (ROOT / "src-tauri/src/services/import_tree.rs").read_text(encoding="utf-8")
    history_source = (ROOT / "src-tauri/src/services/independent_file_history.rs").read_text(encoding="utf-8")
    knowledge_page_source = (ROOT / "src/pages/KnowledgePage.tsx").read_text(encoding="utf-8")
    knowledge_command_source = (ROOT / "src-tauri/src/commands/knowledge.rs").read_text(encoding="utf-8")
    file_command_source = (ROOT / "src-tauri/src/commands/files.rs").read_text(encoding="utf-8")

    for token in [
        '{ to: "/competitions", label: "竞赛项目"',
        '{ to: "/personal-files", label: "个人文件"',
    ]:
        if token not in sidebar_source:
            errors.append(f"顶层工作台导航缺少：{token}")
    for token in [
        'path="competitions"',
        'path="personal-files"',
        '<LazyCompetitionProjectsPage />',
        '<LazyPersonalFilesPage />',
    ]:
        if token not in app_source:
            errors.append(f"顶层竞赛/个人文件路由缺少：{token}")
    if '"competitions"' in re.search(r"const tabs = \[(.*?)\] as const;", project_detail_source, re.S).group(1):
        errors.append("科研项目详情页仍保留重复的竞赛项目页签")
    for token in [
        "competition_projects_all",
        "competition_project_create",
        "competition_file_folder_create",
        "competition_file_rename",
        "competition_file_move",
        "competition_file_delete",
        "competition_file_duplicate",
        "reveal_external_path",
        "subscribeFileDrop",
        "directory: true",
        "importedFolderCount",
    ]:
        if token not in competition_page_source:
            errors.append(f"顶层竞赛项目界面缺少：{token}")
    for token in [
        "pub fn competition_projects_all",
        "pub fn competition_project_create",
        "pub fn competition_file_folder_create",
        "pub fn competition_file_folder_rename",
        "pub fn competition_file_folder_move",
        "pub fn competition_file_folder_delete",
        "pub async fn competition_files_import",
        "pub fn competition_file_rename",
        "pub fn competition_file_move",
        "pub fn competition_file_delete",
        "pub async fn competition_file_duplicate",
        "import_competition_source",
        "migrate_legacy_attachments",
    ]:
        if token not in competition_command_source:
            errors.append(f"竞赛项目后端缺少：{token}")
    for token in [
        "competition_project",
        "competition_folder",
        "competition_file",
        "competitionFiles",
        "competitionFolders",
    ]:
        if token not in trash_source:
            errors.append(f"独立竞赛项目回收站兼容缺少：{token}")
    if "归属科研项目" in competition_page_source or "projectId" in competition_page_source:
        errors.append("竞赛项目界面仍保留科研项目归属关系")
    if "project_id" in re.search(
        r"CREATE TABLE IF NOT EXISTS project_competitions_024 \((.*?)\);",
        (ROOT / "src-tauri/migrations/024_independent_competition_files.sql").read_text(encoding="utf-8"),
        re.S,
    ).group(1):
        errors.append("迁移 024 的竞赛项目表仍包含 project_id")

    for token in [
        "personal_file_folders_list",
        "personal_file_folder_create",
        "personal_file_folder_rename",
        "personal_file_folder_move",
        "personal_file_folder_delete",
        "personal_file_rename",
        "personal_file_move",
        "personal_file_delete",
        "personal_files_import",
        "personal_file_duplicate",
        "reveal_external_path",
        "subscribeFileDrop",
        "directory: true",
        "importedFolderCount",
        "file-folder-grid",
    ]:
        if token not in personal_page_source:
            errors.append(f"个人文件界面缺少：{token}")
    for page_name, page_source in [("顶层竞赛项目", competition_page_source), ("个人文件", personal_page_source)]:
        if "drag_drop_diagnostics" in page_source:
            errors.append(f"{page_name}仍启用管理员权限拖拽提示；当前产品规则要求关闭该提示")
    for token in [
        "pub fn personal_file_folders_list",
        "pub fn personal_file_folders_all",
        "pub fn personal_file_folder_create",
        "pub fn personal_file_folder_rename",
        "pub fn personal_file_folder_move",
        "pub fn personal_file_folder_delete",
        "pub async fn personal_files_import",
        "pub fn personal_file_rename",
        "pub fn personal_file_move",
        "pub fn personal_file_delete",
        "pub async fn personal_file_duplicate",
        "import_personal_source",
        "copy_file_atomic",
    ]:
        if token not in personal_command_source:
            errors.append(f"个人文件后端缺少：{token}")
    if '"personal-files"' not in backup_source:
        errors.append("个人文件未接入完整备份/恢复")
    if '"competition-files"' not in backup_source:
        errors.append("独立竞赛文件未接入完整备份/恢复")
    for token in [
        "const BACKUP_FORMAT_VERSION: i64 = 3",
        "BackupManifestFile",
        "data_directories",
        "file_count",
        "total_size_bytes",
        "sha256",
        "pub fn verify_backup",
        "PRAGMA integrity_check",
        "PRAGMA foreign_key_check",
        "create_backup_with_report",
    ]:
        if token not in backup_source:
            errors.append(f"v1.1-B 备份完整性验证缺少：{token}")
    system_command_source = (ROOT / "src-tauri/src/commands/system.rs").read_text(encoding="utf-8")
    settings_page_source = (ROOT / "src/pages/SettingsPage.tsx").read_text(encoding="utf-8")
    if "pub fn backup_verify" not in system_command_source or "commands::system::backup_verify" not in lib_source_personal:
        errors.append("v1.1-B 手动备份验证命令缺少或未注册")
    for token in [
        'command<BackupVerificationReport>("backup_create"',
        'command<BackupVerificationReport>("backup_verify"',
        "验证已有备份",
        "backup-verification",
    ]:
        if token not in settings_page_source and token != "backup-verification":
            errors.append(f"v1.1-B 备份验证界面缺少：{token}")
    if ".backup-verification" not in app_css_source:
        errors.append("v1.1-B 备份验证结果样式缺少")
    for token in [
        '"personal-files"',
        '"personal_files"',
        '"personal_file_folders"',
        '"competition-files"',
        '"competition_files"',
        '"competition_file_folders"',
    ]:
        if token not in reset_source:
            errors.append(f"个人/竞赛文件未接入安全清空：{token}")
    if '"personal-files"' not in state_source_personal:
        errors.append("个人文件未跟随数据根目录迁移")
    if '"competition-files"' not in state_source_personal or "migrate_legacy_attachments" not in state_source_personal:
        errors.append("独立竞赛文件未跟随数据根目录迁移或缺少旧附件迁移")
    for token in [
        '"personal_file_folders"',
        '"personal_files"',
        '"competition_file_folders"',
        '"competition_files"',
    ]:
        if token not in export_source_personal:
            errors.append(f"个人/竞赛文件未进入完整业务数据导出：{token}")
    for token in ["ImportOperationJournal", "mark_committed", "recover_pending", "rollback"]:
        if token not in import_operation_source:
            errors.append(f"个人/竞赛目录导入故障恢复缺少：{token}")
    for token in ["pub mod import_operation;", "pub mod import_tree;"]:
        if token not in services_mod_source:
            errors.append(f"目录导入服务未注册：{token}")
    if "import_operation::recover_pending" not in state_source_personal:
        errors.append("目录导入操作日志未接入启动恢复")
    for token in [
        "commands::personal_files::personal_file_duplicate",
        "commands::competitions::competition_file_duplicate",
    ]:
        if token not in lib_source_personal:
            errors.append(f"文件复制副本命令未注册：{token}")
    for token in ["WalkDir", "MAX_MANAGED_FOLDER_DEPTH", "ensure_not_link_or_reparse"]:
        if token not in import_tree_source:
            errors.append(f"整文件夹递归导入安全检查缺少：{token}")

    for token in [
        "INDEPENDENT_FILE_VERSION_RETENTION: i64 = 3",
        "IndependentFileKind::Personal",
        "IndependentFileKind::CompetitionCode",
        "ensure_current_snapshot",
        "prune_versions",
        "restore_version",
        "recover_pending",
    ]:
        if token not in history_source:
            errors.append(f"025 独立文件最近三版服务缺少：{token}")
    if 'Err("获奖证书不建立历史版本"' not in history_source:
        errors.append("025 未明确排除竞赛获奖证书历史版本")
    if "independent_file_history::recover_pending" not in state_source_personal:
        errors.append("025 独立文件历史恢复日志未接入启动恢复")
    for token in [
        "personal_file_versions_list",
        "personal_file_version_restore",
        "personal_file_folder_reveal",
    ]:
        if token not in personal_page_source or token not in personal_command_source:
            errors.append(f"个人文件历史/文件夹定位缺少：{token}")
    for token in [
        "competition_file_versions_list",
        "competition_file_version_restore",
        "competition_file_folder_reveal",
    ]:
        if token not in competition_page_source or token not in competition_command_source:
            errors.append(f"竞赛代码历史/文件夹定位缺少：{token}")
    for token in [
        "commands::personal_files::personal_file_versions_list",
        "commands::personal_files::personal_file_version_restore",
        "commands::personal_files::personal_file_folder_reveal",
        "commands::competitions::competition_file_versions_list",
        "commands::competitions::competition_file_version_restore",
        "commands::competitions::competition_file_folder_reveal",
        "commands::knowledge::literature_folder_reveal",
        "commands::files::project_file_folder_reveal",
    ]:
        if token not in lib_source_personal:
            errors.append(f"025 历史/文件夹定位 Tauri 命令未注册：{token}")
    if "literature_folder_reveal" not in knowledge_page_source or "pub fn literature_folder_reveal" not in knowledge_command_source:
        errors.append("知识库实体文件夹缺少打开文件夹位置能力")
    if "project_file_folder_reveal" not in project_files_source or "pub fn project_file_folder_reveal" not in file_command_source:
        errors.append("科研项目实体文件夹缺少打开文件夹位置能力")
    for token in ['"personal_file_versions"', '"competition_file_versions"']:
        if token not in export_source_personal:
            errors.append(f"025 独立文件历史未进入业务数据导出：{token}")
        if token not in reset_source:
            errors.append(f"025 独立文件历史未进入数据清空：{token}")
    for token in ["personalFileVersions", "competitionFileVersions"]:
        if token not in trash_source:
            errors.append(f"025 独立文件历史未接入回收站快照：{token}")
    for token in ["SELECT payload_json FROM trash_items", "personalFileVersions", "competitionFileVersions"]:
        if token not in history_source:
            errors.append(f"025 回收站中的历史版本未被启动清理保护：{token}")

    for token in [
        "export function selectDroppedFilePaths",
        "export async function subscribeFileDrop",
    ]:
        if token not in drop_source:
            errors.append(f"通用多文件拖拽缺少：{token}")
    for token in [
        'grid-template-columns: minmax(0, 1fr);',
        '.file-folder-grid article {',
        'width: 100%;',
    ]:
        if token not in app_css_source:
            errors.append(f"文件夹一行一项布局缺少：{token}")
    if "subscribeFileDrop" not in project_detail_source or "project-file-drop-overlay" not in project_detail_source:
        errors.append("科研项目文件区未接入多文件拖拽导入")
    if "experiment-drop-overlay" not in project_detail_source:
        errors.append("实验相关文件区未接入多文件拖拽导入")
except Exception as exc:
    errors.append(f"顶层竞赛/个人文件与拖拽静态检查失败：{exc}")



# PDF Editor C5-C7 and R1 finalization checks.
try:
    pdf_page_final = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    pdf_workspace_final = (ROOT / "src/components/PdfEditorWorkspace.tsx").read_text(encoding="utf-8")
    pdf_workflow_final = (ROOT / "src/lib/pdfWorkspace.ts").read_text(encoding="utf-8")
    pdf_geometry_final = (ROOT / "src/lib/pdfMarkGeometry.ts").read_text(encoding="utf-8")
    types_final = (ROOT / "src/types.ts").read_text(encoding="utf-8")
    pdf_commands_final = (ROOT / "src-tauri/src/commands/pdf_reader.rs").read_text(encoding="utf-8")
    pdf_metadata_final = (ROOT / "src-tauri/src/services/pdf_metadata.rs").read_text(encoding="utf-8")
    models_final = (ROOT / "src-tauri/src/models.rs").read_text(encoding="utf-8")
    lib_final = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    mail_sync_final = (ROOT / "src-tauri/src/services/mail_sync.rs").read_text(encoding="utf-8")
    export_final = (ROOT / "src-tauri/src/services/export.rs").read_text(encoding="utf-8")
    diagnostics_final = (ROOT / "src-tauri/src/services/diagnostics.rs").read_text(encoding="utf-8")
    settings_final = (ROOT / "src/pages/SettingsPage.tsx").read_text(encoding="utf-8")
    e1_final = (ROOT / "scripts/run_e1_validation.ps1").read_text(encoding="utf-8-sig")
    release_final = (ROOT / "scripts/release_check.py").read_text(encoding="utf-8")

    for token in [
        "pub struct PdfOcrWord",
        "pub struct PdfOcrPageLayer",
    ]:
        if token not in models_final:
            errors.append(f"PDF C5 OCR 坐标模型缺少：{token}")
    for token in [
        "export interface PdfOcrWord",
        "export interface PdfOcrPageLayer",
    ]:
        if token not in types_final:
            errors.append(f"PDF C5 前端 OCR 坐标类型缺少：{token}")
    for token in [
        "pub async fn pdf_ocr_page_layer_get",
        "save_ocr_page_layer",
        "load_ocr_page_layer",
    ]:
        if token not in pdf_commands_final:
            errors.append(f"PDF C5 OCR 坐标缓存/命令缺少：{token}")
    for token in ["run_tesseract_tsv", "parse_tesseract_tsv", '"tsv"', "MAX_OCR_WORDS_PER_PAGE"]:
        if token not in pdf_metadata_final:
            errors.append(f"PDF C5 Tesseract TSV 词级坐标缺少：{token}")
    if "commands::pdf_reader::pdf_ocr_page_layer_get" not in lib_final:
        errors.append("PDF C5 OCR 页面坐标命令未注册")
    if '"ocr-word-layer-v1"' not in pdf_geometry_final:
        errors.append('PDF C5 扫描页原位 OCR Text Layer 缺少：source: "ocr-word-layer-v1"')
    if "pdf-editor-ocr-text-layer" not in pdf_workspace_final:
        errors.append("PDF C5 扫描页原位 OCR Text Layer 缺少：pdf-editor-ocr-text-layer")

    for token in [
        "pdf_annotations_delete_batch",
        "pdf_annotations_append_to_literature_note",
        "pdf_annotations_export_markdown",
        "pdf_annotations_export_pdf",
        "pdf_bookmark_delete",
    ]:
        if f"pub fn {token}" not in pdf_commands_final:
            errors.append(f"PDF C6 批注工作流后端缺少：{token}")
        if f"commands::pdf_reader::{token}" not in lib_final:
            errors.append(f"PDF C6 Tauri 命令未注册：{token}")
    for token in [
        "AnnotationSort",
        "selectedAnnotationIds",
        "appendAnnotationsToLiteratureNote",
        "createCombinedCard",
        "deleteSelectedAnnotations",
        "copyAnnotationQuote",
        "saveSelectionAsHighlightAndNote",
    ]:
        if token not in pdf_page_final:
            errors.append(f"PDF C6 批注科研联动缺少：{token}")
    if "pdf_annotations_export_markdown" not in pdf_workflow_final:
        errors.append("PDF C6 批注科研联动缺少：pdf_annotations_export_markdown")
    if "pdf_annotations_export_pdf" not in pdf_workflow_final:
        errors.append("PDF C6 标准高亮 PDF 导出缺少：pdf_annotations_export_pdf")

    for token in [
        "MAX_CANVAS_PIXELS",
        "MAX_CONCURRENT_PAGE_RENDERS",
        "PAGE_RENDER_SCHEDULER",
        "boundedCanvasRatio",
        "visibilitychange",
        "data-render-suspended",
    ]:
        if token not in pdf_workspace_final:
            errors.append(f"PDF C7 渲染资源加固缺少：{token}")
    for token in ["MAX_OCR_PAGE_LAYER_CACHE", "ocrCacheGenerationRef"]:
        if token not in pdf_page_final:
            errors.append(f"PDF C7 OCR 缓存/竞态保护缺少：{token}")

    for token in [
        "MAIL_SYNC_MAX_ATTEMPTS",
        "is_retryable_sync_error",
        "retry_delay",
        "wait_with_cancel",
        "retry_count + 1 < MAIL_SYNC_MAX_ATTEMPTS",
    ]:
        if token not in mail_sync_final:
            errors.append(f"R1 邮件瞬态网络指数退避缺少：{token}")
    for token in [
        '"mailBodiesIncluded": false',
        '"pdfTextIncluded": false',
        '"credentialsIncluded": false',
        '"operationLogDetailsIncluded": false',
        '"absoluteDataPathsIncluded": false',
        "redact_diagnostic_message",
        "LIMIT 200",
    ]:
        if token not in export_final:
            errors.append(f"R1 脱敏诊断导出缺少：{token}")
    if "details_json" in export_final[export_final.find("pub fn export_diagnostics"):]:
        errors.append("R1 诊断导出不应包含 operation_logs.details_json")
    for token in ["FROM personal_files", "FROM competition_files", "LATEST_SCHEMA_VERSION"]:
        if token not in diagnostics_final:
            errors.append(f"R1 系统健康检查缺少：{token}")
    if "导出脱敏诊断信息" not in settings_final:
        errors.append("R1 设置页未明确显示脱敏诊断导出")
    if '"--check"' not in e1_final or 'Rust 自动格式化' in e1_final:
        errors.append("R1 完整验证脚本必须使用 cargo fmt --check，不能先自动改写源码")
    for token in ["pdfjs-dist", "MAX_CANVAS_PIXELS", "MAIL_SYNC_MAX_ATTEMPTS"]:
        if token not in release_final:
            errors.append(f"R1 release_check.py 未更新到最终基线：{token}")
    release_result = subprocess.run(
        [sys.executable, str(ROOT / "scripts/release_check.py")],
        cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
        env={**os.environ, "PYTHONIOENCODING": "utf-8"}, check=False,
    )
    if release_result.returncode != 0:
        errors.append(f"当前迁移和发布检查失败：{release_result.stdout or release_result.stderr}")
except Exception as exc:
    errors.append(f"PDF C5-C7 / R1 最终收尾静态检查失败：{exc}")


# v1.1-C system health center, storage visibility, and safe cache cleanup.
try:
    diagnostics_v11c = (ROOT / "src-tauri/src/services/diagnostics.rs").read_text(encoding="utf-8")
    workflow_v11c = (ROOT / "src-tauri/src/commands/workflow.rs").read_text(encoding="utf-8")
    models_v11c = (ROOT / "src-tauri/src/models.rs").read_text(encoding="utf-8")
    lib_v11c = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    settings_v11c = (ROOT / "src/pages/SettingsPage.tsx").read_text(encoding="utf-8")
    types_v11c = (ROOT / "src/types.ts").read_text(encoding="utf-8")
    css_v11c = (ROOT / "src/app.css").read_text(encoding="utf-8")
    backup_v11c = (ROOT / "src-tauri/src/services/backup.rs").read_text(encoding="utf-8")

    for token in [
        '"database_integrity"', '"foreign_keys"', '"migration_version"',
        '"pdfjs"', '"poppler"', '"tesseract"', '"ocr_cache"',
        '"credential_store"', '"imap_status"', 'storage_usage',
        '"mail_attachments"', '"versions"', '"backups"',
        'pub fn cleanup(', '"ocr_cache" =>', '"pdf_temp_cache" =>',
        '"temp_files" =>', '"diagnostic_logs" =>', 'TEMP_FILE_MIN_AGE',
    ]:
        if token not in diagnostics_v11c:
            errors.append(f"v1.1-C 系统健康后端缺少：{token}")
    for token in ["HealthStorageItem", "HealthCleanupResult", "pub storage: Vec<HealthStorageItem>"]:
        if token not in models_v11c:
            errors.append(f"v1.1-C 健康模型缺少：{token}")
    for token in ["HealthStorageItem", "HealthCleanupResult", "storage: HealthStorageItem[]"]:
        if token not in types_v11c:
            errors.append(f"v1.1-C 前端健康类型缺少：{token}")
    if "pub fn system_health_cleanup" not in workflow_v11c:
        errors.append("v1.1-C 系统健康清理命令缺少")
    if "commands::workflow::system_health_cleanup" not in lib_v11c:
        errors.append("v1.1-C 系统健康清理命令未注册")
    for token in [
        "系统健康中心", "存储占用", "安全清理", "healthGroups", "cleanupTargets",
        'command<HealthCleanupResult>("system_health_cleanup"',
        "不会删除原始科研文件",
    ]:
        if token not in settings_v11c:
            errors.append(f"v1.1-C 系统健康界面缺少：{token}")
    for token in [".health-storage-grid", ".health-cleanup-grid", ".health-group__title"]:
        if token not in css_v11c:
            errors.append(f"v1.1-C 系统健康样式缺少：{token}")
    if "db::{database_path, DbPool, LATEST_SCHEMA_VERSION}" not in diagnostics_v11c:
        errors.append("系统健康检查必须使用 db 模块的共享 schema 版本")
    if "pub fn verify_backup(root: &Path, archive_path: &Path)" not in backup_v11c:
        errors.append("v1.1-B backup.rs rustfmt 格式修复未纳入 v1.1-C 基线")
except Exception as exc:
    errors.append(f"v1.1-C 系统健康中心静态检查失败：{exc}")


# E-P-D global stability, mail cancellation/paging, and bounded diagnostics checks.
try:
    module_boundary = (ROOT / "src/components/ModuleErrorBoundary.tsx").read_text(encoding="utf-8")
    app_boundary = (ROOT / "src/components/AppErrorBoundary.tsx").read_text(encoding="utf-8")
    app_source = (ROOT / "src/App.tsx").read_text(encoding="utf-8")
    mail_page = (ROOT / "src/pages/MailManagerPage.tsx").read_text(encoding="utf-8")
    mail_commands = (ROOT / "src-tauri/src/commands/mail.rs").read_text(encoding="utf-8")
    mail_models = (ROOT / "src-tauri/src/models.rs").read_text(encoding="utf-8")
    mail_sync_service = (ROOT / "src-tauri/src/services/mail_sync.rs").read_text(encoding="utf-8")
    imap_sync_service = (ROOT / "src-tauri/src/services/imap_sync.rs").read_text(encoding="utf-8")
    external_process_service = (ROOT / "src-tauri/src/services/external_process.rs").read_text(encoding="utf-8")
    diagnostics_service = (ROOT / "src-tauri/src/services/diagnostics.rs").read_text(encoding="utf-8")
    state_source = (ROOT / "src-tauri/src/state.rs").read_text(encoding="utf-8")
    system_source = (ROOT / "src-tauri/src/commands/system.rs").read_text(encoding="utf-8")
    lib_source = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    css_source = (ROOT / "src/app.css").read_text(encoding="utf-8")

    for token in ["client_error_log", "错误摘要已写入诊断日志", "返回首页", "重新加载界面"]:
        if token not in module_boundary:
            errors.append(f"E-P-D 模块错误边界缺少：{token}")
    if "client_error_log" not in app_boundary:
        errors.append("E-P-D 全局错误边界未写入结构化诊断日志")
    for label in ["邮件管家", "科研项目", "知识库", "PDF 阅读器"]:
        if f'<ModuleErrorBoundary name="{label}">' not in app_source:
            errors.append(f"E-P-D 关键模块未接入局部错误边界：{label}")

    for token in [
        "messageLoadingMore", "detailRequest", "foundationRequest", "folderRequest",
        "loadMessages(threads.length)", "long_task_cancel", "taskId", "取消同步",
        "activeSyncTaskRef",
    ]:
        if token not in mail_page:
            errors.append(f"E-P-D 邮件分页/竞态/取消保护缺少：{token}")
    if "pub task_id: Option<String>" not in mail_models:
        errors.append("E-P-D MailSyncInput 缺少 task_id")
    for token in ["mail-account:", "task_coordinator().begin", "sync_account_with_cancel"]:
        if token not in mail_commands:
            errors.append(f"E-P-D 邮件账号并发控制缺少：{token}")
    for token in ["is_cancelled", "sync_with_cancel"]:
        if token not in mail_sync_service:
            errors.append(f"E-P-D 邮件同步取消链路缺少：{token}")
    for token in ["cleanup_stale_spool", "copy_file_atomic(spool_path, &raw_path)", "MailSyncSpoolGuard"]:
        if token not in mail_sync_service:
            errors.append(f"E-P-D 邮件同步临时文件恢复/原子落盘缺少：{token}")
    for token in ["IMAP_PROCESS_TIMEOUT", "Duration::from_secs(300)", "wait_for_output", "WaitForOutputError::TimedOut", "WaitForOutputError::Cancelled", "邮箱同步已取消"]:
        if token not in imap_sync_service:
            errors.append(f"E-P-D IMAP 超时/取消保护缺少：{token}")
    for token in ["capture_in_background", "child.try_wait()", "child.kill()"]:
        if token not in external_process_service:
            errors.append(f"E-P-D 外部进程超时/取消/管道排空缺少：{token}")
    for token in ["spool_dir", "WriteAllBytes", "rawPath=$RawPath"]:
        if token not in (imap_sync_service + mail_sync_service):
            errors.append(f"E-P-D 邮件正文分批落盘缺少：{token}")
    if "rawBase64=$Raw" in imap_sync_service or "rawBase64 = $Raw" in imap_sync_service:
        errors.append("E-P-D IMAP 同步仍将完整邮件正文 Base64 嵌入结果 JSON")

    for token in ["pub fn prune_operation_logs", "-30 days", "OFFSET 5000"]:
        if token not in diagnostics_service:
            errors.append(f"E-P-D 诊断日志上限缺少：{token}")
    if "diagnostics::prune_operation_logs(&pool)" not in state_source:
        errors.append("E-P-D 启动时未执行诊断日志清理")
    if "mail_sync::cleanup_stale_spool(&config.data_root)" not in state_source:
        errors.append("E-P-D 启动时未清理中断的邮件同步临时目录")
    if "pub fn client_error_log" not in system_source or "commands::system::client_error_log" not in lib_source:
        errors.append("E-P-D 前端错误日志命令缺少或未注册")
    for token in ["install_panic_logging", "std::panic::set_hook", '"rust_panic"']:
        if token not in lib_source:
            errors.append(f"E-P-D Rust panic 结构化日志缺少：{token}")
    for token in [".module-error-boundary", ".mail-v2-load-more"]:
        if token not in css_source:
            errors.append(f"E-P-D 稳定性界面样式缺少：{token}")
except Exception as exc:
    errors.append(f"E-P-D 稳定性静态检查失败：{exc}")


# v1.1-D route lazy-loading and query-plan audit checks.
try:
    app_v11d = (ROOT / "src/App.tsx").read_text(encoding="utf-8")
    for token in [
        "LazyMailManagerPage",
        "LazyProjectDetailPage",
        "LazyCompetitionProjectsPage",
        "LazyPersonalFilesPage",
        "LazyKnowledgePage",
        "LazyPdfReaderPage",
        "LazySettingsPage",
        "Suspense",
        "RouteFallback",
    ]:
        if token not in app_v11d:
            errors.append(f"v1.1-D 路由按需加载缺少：{token}")

    migration_026 = (ROOT / "src-tauri/migrations/026_query_plan_indexes.sql").read_text(
        encoding="utf-8"
    )
    for token in [
        "idx_mail_messages_account_sort",
        "idx_mail_messages_folder_sort",
        "idx_trash_deleted_order",
        "VALUES(26",
    ]:
        if token not in migration_026:
            errors.append(f"v1.1-D 查询计划迁移缺少：{token}")

    mail_v11d = (ROOT / "src-tauri/src/commands/mail.rs").read_text(encoding="utf-8")
    for token in ["mail_message_filter", "params_from_iter", "m.remote_deleted=0"]:
        if token not in mail_v11d:
            errors.append(f"v1.1-D 邮件分页动态筛选缺少：{token}")

    pdf_v11d = (ROOT / "src-tauri/src/commands/pdf_reader.rs").read_text(encoding="utf-8")
    if "ORDER BY page_number,datetime(created_at)" in pdf_v11d:
        errors.append("v1.1-D PDF 批注排序仍使用会阻断索引排序的 datetime(created_at)")

    audit = subprocess.run(
        [sys.executable, str(ROOT / "scripts/audit_query_plans.py")],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        env={**os.environ, "PYTHONIOENCODING": "utf-8"},
        timeout=60,
        check=False,
    )
    if audit.returncode != 0:
        errors.append(
            "v1.1-D SQLite 查询计划审计失败："
            + (audit.stderr.strip() or audit.stdout.strip() or f"exit={audit.returncode}")
        )
except Exception as exc:
    errors.append(f"v1.1-D 优化静态检查失败：{exc}")


# v1.1-E grouped global search and deep-context navigation.
try:
    migration_027 = (ROOT / "src-tauri/migrations/027_global_search_v2.sql").read_text(encoding="utf-8")
    search_backend = (ROOT / "src-tauri/src/commands/system.rs").read_text(encoding="utf-8")
    search_models = (ROOT / "src-tauri/src/models.rs").read_text(encoding="utf-8")
    search_types = (ROOT / "src/types.ts").read_text(encoding="utf-8")
    topbar_v11e = (ROOT / "src/components/Topbar.tsx").read_text(encoding="utf-8")
    project_v11e = (ROOT / "src/pages/ProjectDetailPage.tsx").read_text(encoding="utf-8")
    personal_v11e = (ROOT / "src/pages/PersonalFilesPage.tsx").read_text(encoding="utf-8")
    competition_v11e = (ROOT / "src/pages/CompetitionProjectsPage.tsx").read_text(encoding="utf-8")
    knowledge_v11e = (ROOT / "src/pages/KnowledgePage.tsx").read_text(encoding="utf-8")
    pdf_v11e = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    css_v11e = (ROOT / "src/app.css").read_text(encoding="utf-8")
    db_tests_v11e = (ROOT / "src-tauri/tests/database.rs").read_text(encoding="utf-8")
    data_reset_v11e = (ROOT / "src-tauri/src/services/data_reset.rs").read_text(encoding="utf-8")

    for token in [
        "global_search_v2", "tokenize = 'trigram'", "'project'", "'task'", "'experiment'",
        "'project_file'", "'literature'", "'pdf_text'", "'pdf_annotation'", "'knowledge_card'",
        "'personal_file'", "'competition'", "'competition_file'", "'mail_message'", "'quick_capture'",
        "VALUES(27",
    ]:
        if token not in migration_027:
            errors.append(f"v1.1-E 全局搜索迁移缺少：{token}")
    for token in ["snippet(global_search_v2", "bm25(global_search_v2)", "action_path", "result_limit"]:
        if token not in search_backend:
            errors.append(f"v1.1-E 全局搜索后端缺少：{token}")
    for token in ["pub snippet: String", "pub action_path: String"]:
        if token not in search_models:
            errors.append(f"v1.1-E 搜索结果模型缺少：{token}")
    for token in ["SearchEntityType", "snippet: string", "actionPath: string"]:
        if token not in search_types:
            errors.append(f"v1.1-E 前端搜索类型缺少：{token}")
    for token in [
        "SEARCH_GROUPS", "科研项目与执行", "文献与知识", "个人文件与竞赛", "邮件与快速记录",
        "ArrowDown", "ArrowUp", "openSearchResult", "item.actionPath", 'limit: 64',
    ]:
        if token not in topbar_v11e:
            errors.append(f"v1.1-E 顶部全局搜索缺少：{token}")
    for source, tokens, label in [
        (project_v11e, ["focusTaskId", "preferredId", "focusFileId", "search-context-focus"], "科研项目深链"),
        (personal_v11e, ["requestedFileId", "requestedFolderId", "data-personal-file-id"], "个人文件深链"),
        (competition_v11e, ["requestedCompetitionId", "requestedFileId", "data-competition-file-id"], "竞赛深链"),
        (knowledge_v11e, ["requestedCardId", "focusCardId", "data-knowledge-card-id"], "知识卡片深链"),
        (pdf_v11e, ["deepLinkHandledRef", 'searchParams.get("annotation")', 'searchParams.get("page")', 'searchParams.get("search")'], "PDF 深链"),
    ]:
        for token in tokens:
            if token not in source:
                errors.append(f"v1.1-E {label}缺少：{token}")
    for token in [".search-results--global", ".search-result-group", ".search-context-focus"]:
        if token not in css_v11e:
            errors.append(f"v1.1-E 全局搜索样式缺少：{token}")
    if "migration_027_builds_global_search_without_data_loss" not in db_tests_v11e:
        errors.append("v1.1-E migration 027 缺少无损升级回归测试")
    if 'DELETE FROM global_search_v2' not in data_reset_v11e:
        errors.append("v1.1-E 安全清空未同步清理 global_search_v2")
except Exception as exc:
    errors.append(f"v1.1-E 全局搜索静态检查失败：{exc}")


# v1.1-F development-only PDF debug monitor.
try:
    pdf_page_v11f = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    pdf_editor_v11f = (ROOT / "src/components/PdfEditorWorkspace.tsx").read_text(encoding="utf-8")
    thumbnails_v11f = (ROOT / "src/components/PdfThumbnailNavigator.tsx").read_text(encoding="utf-8")
    css_v11f = (ROOT / "src/app.css").read_text(encoding="utf-8")
    for token in [
        "PDF_DEBUG_ENABLED = import.meta.env.DEV", "PdfDebugStats", "Ctrl+Shift+D",
        "pdf-debug-monitor", "renderRange", "pendingRenderCount", "ocrCacheSize", "workerStatus",
    ]:
        if token not in pdf_page_v11f:
            errors.append(f"v1.1-F PDF Debug Monitor 缺少：{token}")
    for token in ["data-render-range", "data-worker-status"]:
        if token not in pdf_editor_v11f:
            errors.append(f"v1.1-F PDF Editor 调试只读状态缺少：{token}")
    for token in ["data-thumbnail-cache-size", "data-thumbnail-pending", "data-thumbnail-range"]:
        if token not in thumbnails_v11f:
            errors.append(f"v1.1-F 缩略图调试状态缺少：{token}")
    if ".pdf-debug-monitor" not in css_v11f:
        errors.append("v1.1-F PDF Debug Monitor 样式缺少")
except Exception as exc:
    errors.append(f"v1.1-F PDF Debug Monitor 静态检查失败：{exc}")


# v1.1-G shared desktop micro-interactions and accessibility consistency.
try:
    floating_v11g = (ROOT / "src/components/FloatingMenu.tsx").read_text(encoding="utf-8")
    modal_v11g = (ROOT / "src/components/Modal.tsx").read_text(encoding="utf-8")
    progress_v11g = (ROOT / "src/components/ProgressBar.tsx").read_text(encoding="utf-8")
    skeleton_v11g = (ROOT / "src/components/Skeleton.tsx").read_text(encoding="utf-8")
    empty_v11g = (ROOT / "src/components/EmptyState.tsx").read_text(encoding="utf-8")
    css_v11g = (ROOT / "src/app.css").read_text(encoding="utf-8")
    for token in ["ArrowDown", "ArrowUp", 'role="menuitem"', "items[nextIndex]?.focus()"]:
        if token not in floating_v11g:
            errors.append(f"v1.1-G 浮层菜单键盘一致性缺少：{token}")
    for token in ["useId", "aria-labelledby", "titleId"]:
        if token not in modal_v11g:
            errors.append(f"v1.1-G Modal 可访问性缺少：{token}")
    for token in ['role="progressbar"', "aria-valuenow"]:
        if token not in progress_v11g:
            errors.append(f"v1.1-G Progress Bar 语义缺少：{token}")
    if 'aria-busy="true"' not in skeleton_v11g or 'role="status"' not in skeleton_v11g:
        errors.append("v1.1-G Skeleton 加载语义缺少")
    if 'role="status"' not in empty_v11g:
        errors.append("v1.1-G EmptyState 状态语义缺少")
    for token in [
        "--focus-ring", ".file-action-menu button kbd", ".file-action-menu button.danger",
        "button:focus-visible", "prefers-reduced-motion", "--danger: var(--red)",
    ]:
        if token not in css_v11g:
            errors.append(f"v1.1-G 微交互统一样式缺少：{token}")
except Exception as exc:
    errors.append(f"v1.1-G 微交互统一静态检查失败：{exc}")


# v1.1-H layered status/error feedback and v1.1 closeout.
try:
    transient_v11h = (ROOT / "src/components/TransientNotice.tsx").read_text(encoding="utf-8")
    critical_v11h = (ROOT / "src/components/CriticalErrorModal.tsx").read_text(encoding="utf-8")
    modal_v11h = (ROOT / "src/components/Modal.tsx").read_text(encoding="utf-8")
    settings_v11h = (ROOT / "src/pages/SettingsPage.tsx").read_text(encoding="utf-8")
    css_v11h = (ROOT / "src/app.css").read_text(encoding="utf-8")
    for token in ["查看详情", "transient-notice__details", "detailsOpen", 'tone === "error" ? 8000 : 5000']:
        if token not in transient_v11h:
            errors.append(f"v1.1-H 普通错误详情反馈缺少：{token}")
    for token in ["CriticalErrorModal", "处理建议", "复制错误信息", "closeOnBackdrop={false}"]:
        if token not in critical_v11h:
            errors.append(f"v1.1-H 关键错误弹窗缺少：{token}")
    if "closeOnBackdrop = true" not in modal_v11h:
        errors.append("v1.1-H Modal 缺少阻止背景关闭能力")
    for token in ["runCritical", "备份恢复准备失败", "数据目录迁移失败", "安全清空未完成"]:
        if token not in settings_v11h:
            errors.append(f"v1.1-H 高风险操作错误分级缺少：{token}")
    for token in [".critical-error-content", ".transient-notice__details-toggle", ".transient-notice__details"]:
        if token not in css_v11h:
            errors.append(f"v1.1-H 分级错误反馈样式缺少：{token}")
except Exception as exc:
    errors.append(f"v1.1-H 分级错误反馈静态检查失败：{exc}")

# v1.1-I / J.2 PDF reading marks: one passage owns highlight + optional note + bookmark state.
try:
    pdf_v11i = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    css_v11i = (ROOT / "src/app.css").read_text(encoding="utf-8")
    for token in [
        'type ReaderTab = "search" | "marks";',
        'type ReadingMarkFilter = "all" | "bookmark" | PdfAnnotation["annotationType"];',
        'bookmarkMatchesAnnotation',
        'const bookmarkRelations = useMemo',
        'const standaloneBookmarks = useMemo',
        'toggleCurrentPageBookmark',
        'bookmarked: boolean;',
        'checked={noteDraft.bookmarked}',
        'bookmarked: event.target.checked',
        '高亮并编辑标注',
        '<NotebookPen size={15} />编辑标注',
        'data-mark-kind="bookmark"',
        'pdf-reader-mark-note-jump',
        'onClick={() => focusAnnotation(annotation)}',
    ]:
        if token not in pdf_v11i:
            errors.append(f"v1.1-J.2 PDF 高亮/书签/笔记单记录合并缺少：{token}")
    for forbidden in [
        'type ReadingMarkFilter = "all" | "page-mark"',
        'pageMarkDraft',
        'openPageMark(',
        'pdf_page_mark_save',
        'pdf_page_mark_delete',
        'data-mark-kind="page-mark"',
        '页面标记同时承担书签与页码笔记功能',
        'onClick={() => void toggleAnnotationBookmark(',
        '<Bookmark size={15} />建立相关书签',
        '<ScanText size={15} />高亮并建立书签',
        '<NotebookPen size={15} />编辑批注',
    ]:
        if forbidden in pdf_v11i:
            errors.append(f"v1.1-J.2 PDF 前端仍保留旧页面标记分裂流程：{forbidden}")
    if pdf_v11i.count('ref={selectionMenuRef}') != 1:
        errors.append("v1.1-I PDF 文字选择菜单 ref 应仅绑定一次")
    for token in [
        '.pdf-reader-mark-list article[data-mark-kind="bookmark"]',
        '.pdf-reader-mark-text-jump',
        '.pdf-reader-mark-note-jump',
        '.pdf-reader-mark-bookmark-state',
        '.pdf-reader-mark-editor-meta',
        '.pdf-reader-mark-editor-source',
        '.pdf-reader-mark-bookmark-toggle',
    ]:
        if token not in css_v11i:
            errors.append(f"v1.1-J.2 PDF 单记录标注样式缺少：{token}")
except Exception as exc:
    errors.append(f"v1.1-J.2 PDF 高亮/书签/笔记单记录合并静态检查失败：{exc}")


# v1.1-K stability audit: atomic annotation/bookmark writes, batch cleanup, and Windows lock preflight.
try:
    pdf_frontend_k = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    pdf_backend_k = (ROOT / "src-tauri/src/commands/pdf_reader.rs").read_text(encoding="utf-8")
    pdf_models_k = (ROOT / "src-tauri/src/models.rs").read_text(encoding="utf-8")
    lib_k = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    e1_k = (ROOT / "scripts/run_e1_validation.ps1").read_text(encoding="utf-8", errors="replace")
    build_diag_k = (ROOT / "scripts/build_and_diagnose.ps1").read_text(encoding="utf-8-sig", errors="replace")
    for forbidden in ["pdf_page_mark_save", "pdf_page_mark_delete", "PdfPageMarkSaveInput"]:
        if forbidden in pdf_backend_k or forbidden in pdf_models_k or forbidden in lib_k:
            errors.append(f"v1.1-K 废弃 PDF 页面标记 API 仍存在：{forbidden}")
    for token in [
        "bookmark_state",
        "bookmark_id",
        "normalized_bookmark_ids",
        "DELETE FROM literature_bookmarks WHERE id=?1 AND literature_id=?2",
    ]:
        if token not in pdf_backend_k and token not in pdf_models_k:
            errors.append(f"v1.1-K PDF 原子数据一致性缺少：{token}")
    for token in [
        "bookmarkState: noteDraft.bookmarked",
        "bookmarkId: relatedBookmark?.id ?? null",
        "bookmarkIds,",
        "setSelectedAnnotationIds([]);",
        "高亮和编辑标注",
    ]:
        if token not in pdf_frontend_k:
            errors.append(f"v1.1-K PDF 前端一致性修复缺少：{token}")
    for token in ['Get-Process -Name "g-research-cockpit"', "Windows file-lock error 5"]:
        if token not in e1_k:
            errors.append(f"v1.1-K Windows 文件锁预检缺少：{token}")
    for token in ['$env:PYTHONUTF8 = "1"', '$env:PYTHONIOENCODING = "utf-8"']:
        if token not in build_diag_k:
            errors.append(f"v1.1-K 诊断输出 UTF-8 保护缺少：{token}")
except Exception as exc:
    errors.append(f"v1.1-K 稳定性审计静态检查失败：{exc}")


# PDF reader maturity: command boundary, versioned highlight geometry, and direct selection actions.
try:
    pdf_reader_maturity = (ROOT / "src/pages/PdfReaderPage.tsx").read_text(encoding="utf-8")
    pdf_editor_maturity = (ROOT / "src/components/PdfEditorWorkspace.tsx").read_text(encoding="utf-8")
    pdf_workflow_maturity = (ROOT / "src/lib/pdfWorkspace.ts").read_text(encoding="utf-8")
    pdf_geometry_maturity = (ROOT / "src/lib/pdfMarkGeometry.ts").read_text(encoding="utf-8")
    if 'import { pdfWorkspace } from "../lib/pdfWorkspace"' not in pdf_reader_maturity:
        errors.append("PDF 阅读页面缺少统一工作流入口")
    if 'from "../lib/backend"' in pdf_reader_maturity or re.search(r"\bcommand(?:<[^>]+>)?\(", pdf_reader_maturity):
        errors.append("PDF 阅读页面重新引入了直接后端调用")
    for token in ["export interface PdfWorkspace", "createPdfWorkspace", "loadMarks", "saveAnnotation"]:
        if token not in pdf_workflow_maturity:
            errors.append(f"PDF 工作流模块缺少：{token}")
    for token in [
        "parsePdfMarkGeometry",
        "serializePdfMarkGeometry",
        "normalizeViewportHighlightRects",
        "MAX_RECTS_PER_MARK",
        '"pdf-text-layer-v2"',
        '"ocr-word-layer-v2"',
    ]:
        if token not in pdf_geometry_maturity:
            errors.append(f"PDF 高亮几何边界缺少：{token}")
    for token in [
        "normalizeViewportHighlightRects",
        "serializePdfMarkGeometry",
        "emitSelectionContext",
        "onMouseUp={handleMouseUp}",
    ]:
        if token not in pdf_editor_maturity:
            errors.append(f"PDF 选字批注交互缺少：{token}")
    pdf_backend_maturity = (ROOT / "src-tauri/src/commands/pdf_reader.rs").read_text(encoding="utf-8")
    pdf_runtime_maturity = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    for token in [
        "pdf_annotations_export_pdf",
        '"Subtype" => "Highlight"',
        '"QuadPoints" => quad_points',
        "write_annotated_pdf_copy",
        "批注 PDF 校验失败",
    ]:
        if token not in pdf_backend_maturity:
            errors.append(f"PDF 标准高亮副本导出缺少：{token}")
    if "commands::pdf_reader::pdf_annotations_export_pdf" not in pdf_runtime_maturity:
        errors.append("PDF 标准高亮副本导出命令未注册")
    for token in ["exportAnnotatedPdf", "导出高亮 PDF", "原文献未修改"]:
        if token not in pdf_reader_maturity:
            errors.append(f"PDF 标准高亮副本界面缺少：{token}")
except Exception as exc:
    errors.append(f"PDF 阅读成熟化静态检查失败：{exc}")



# v1.1-L notification delivery reliability and visible-window polling.
try:
    reminder_l = (ROOT / "src/components/ReminderHost.tsx").read_text(encoding="utf-8")
    topbar_l = (ROOT / "src/components/Topbar.tsx").read_text(encoding="utf-8")
    workflow_l = (ROOT / "src-tauri/src/commands/workflow.rs").read_text(encoding="utf-8")
    lib_l = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
    for token in [
        'await sendNotification(notification)',
        'notifications_mark_delivered',
        'deliveredSessionRef',
        'permissionPromptAttemptedRef',
        'window.dispatchEvent(new CustomEvent("notifications:changed"))',
        'if (cancelled) {',
        'await listener.unregister()',
    ]:
        if token not in reminder_l:
            errors.append(f"v1.1-L 系统通知可靠投递缺少：{token}")
    for token in [
        'WHERE delivered_at IS NULL',
        "category IN ('calendar','review','mail')",
        'fn mark_notifications_delivered',
        'pub fn notifications_mark_delivered',
        'delivered_ack_is_deduplicated_and_only_updates_pending_notifications',
    ]:
        if token not in workflow_l:
            errors.append(f"v1.1-L 通知 ACK 后端缺少：{token}")
    if 'commands::workflow::notifications_mark_delivered' not in lib_l:
        errors.append("v1.1-L Tauri 通知 ACK 命令未注册")
    if "action_path,delivered_at" in workflow_l and "'calendar'" in workflow_l:
        errors.append("v1.1-L 日历提醒仍可能在系统通知成功前写 delivered_at")
    for token in [
        'globalThis.document.visibilityState === "visible"',
        'globalThis.document.addEventListener("visibilitychange", refreshWhenVisible)',
        'globalThis.document.removeEventListener("visibilitychange", refreshWhenVisible)',
    ]:
        if token not in topbar_l:
            errors.append(f"v1.1-L 顶部通知可见窗口轮询缺少：{token}")
except Exception as exc:
    errors.append(f"v1.1-L 通知投递与后台生命周期静态检查失败：{exc}")

# v1.1-M final Windows release packaging and artifact verification.
try:
    build_m = (ROOT / "scripts/build_windows_release.ps1").read_text(encoding="utf-8")
    verify_m = (ROOT / "scripts/verify_release_artifacts.py").read_text(encoding="utf-8")
    checklist_m = (ROOT / "docs/RELEASE_CHECKLIST.md").read_text(encoding="utf-8")
    for token in [
        "Assert-ChildPath",
        'Get-Process -Name "g-research-cockpit"',
        "Preserve previous installers before building",
        "run_v1_1_release_validation.ps1",
        "release-manifest.json",
        "SHA256SUMS.txt",
        "verify_release_artifacts.py",
        "sourceRelativePath",
        "schemaVersion = $SchemaVersion",
    ]:
        if token not in build_m:
            errors.append(f"v1.1-M Windows 最终打包脚本缺少：{token}")
    if "sourceRoot =" in build_m:
        errors.append("v1.1-M release-manifest 仍写入本机 sourceRoot")
    for token in [
        "sha256_file",
        "release-manifest.json",
        "SHA256SUMS.txt",
        "sourceRelativePath",
        "sourceRoot",
        "installer_count",
        "RELEASE ARTIFACT VERIFICATION PASSED",
    ]:
        if token not in verify_m:
            errors.append(f"v1.1-M 发布产物独立复核缺少：{token}")
    for token in [
        "build_windows_release.ps1",
        "verify_release_artifacts.py",
        "安装后首次启动",
        "升级安装",
        "保留用户数据卸载",
        "删除用户数据卸载",
    ]:
        if token not in checklist_m:
            errors.append(f"v1.1-M Release 冒烟清单缺少：{token}")
except Exception as exc:
    errors.append(f"v1.1-M 最终 Release 打包静态检查失败：{exc}")

# v1.1-J Release Candidate version and release-gate consistency.
try:
    import json as _json
    package_v11j = _json.loads((ROOT / "package.json").read_text(encoding="utf-8"))
    package_lock_v11j = _json.loads((ROOT / "package-lock.json").read_text(encoding="utf-8"))
    tauri_v11j = _json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
    cargo_v11j = (ROOT / "src-tauri/Cargo.toml").read_text(encoding="utf-8")
    cargo_lock_v11j = (ROOT / "src-tauri/Cargo.lock").read_text(encoding="utf-8")
    release_v11j = (ROOT / "scripts/release_check.py").read_text(encoding="utf-8")
    release_runner_v11j = (ROOT / "scripts/run_v1_1_release_validation.ps1").read_text(encoding="utf-8")
    expected_version = str(package_v11j.get("version", ""))
    if not re.fullmatch(r"\d+\.\d+\.\d+", expected_version):
        errors.append("package.json 应用版本必须为有效的三段发布版本号")
    if package_lock_v11j.get("version") != expected_version or package_lock_v11j.get("packages", {}).get("", {}).get("version") != expected_version:
        errors.append("package-lock.json 根版本必须与 package.json 一致")
    if tauri_v11j.get("version") != expected_version:
        errors.append("tauri.conf.json 版本必须与 package.json 一致")
    if f'name = "g-research-cockpit"\nversion = "{expected_version}"' not in cargo_v11j:
        errors.append("Cargo.toml 应用版本必须与 package.json 一致")
    if f'name = "g-research-cockpit"\nversion = "{expected_version}"' not in cargo_lock_v11j:
        errors.append("Cargo.lock 本地包版本必须与 package.json 一致")
    for token in [
        'EXPECTED_APP_VERSION = str(json.loads(',
        'EXPECTED_SCHEMA_VERSION = schema_version(ROOT)',
        'PDF Debug Monitor 不能在 Release 源码中硬编码启用',
        'v1.1-I unified PDF reading marks: present',
    ]:
        if token not in release_v11j:
            errors.append(f"v1.1-J release_check 缺少：{token}")
    for token in [
        "run_e1_validation.ps1",
        "audit_query_plans.py",
        "validate_project.py",
        "release_check.py",
        "BuildInstaller",
    ]:
        if token not in release_runner_v11j:
            errors.append(f"v1.1-J Release 验证入口缺少：{token}")
except Exception as exc:
    errors.append(f"v1.1-J Release Candidate 静态检查失败：{exc}")



# Mail Increment 05 Phase B persistent structural action queue.
try:
    mail_action_migration = (ROOT / "src-tauri/migrations/032_mail_persistent_action_queue.sql").read_text(encoding="utf-8")
    mail_action_worker = (ROOT / "src-tauri/src/services/mail_action_worker.rs").read_text(encoding="utf-8")
    mail_commands_phase_b = (ROOT / "src-tauri/src/commands/mail.rs").read_text(encoding="utf-8")
    for token in [
        "CREATE TABLE IF NOT EXISTS mail_action_queue",
        "remote_done",
        "UNIQUE(message_id)",
        "VALUES(32, datetime('now'))",
    ]:
        if token not in mail_action_migration:
            errors.append(f"Mail Increment 05 Phase B migration 缺少：{token}")
    for token in [
        "enqueue_structural_action",
        "resume_pending",
        "flush_structural_actions",
        "mark_action_remote_done",
        "finalize_local_action",
    ]:
        if token not in mail_action_worker:
            errors.append(f"Mail Increment 05 Phase B worker 缺少：{token}")
    for token in [
        "StructuralActionRequest",
        "mail_action_queue queued_action",
        "已加入后台归档队列",
    ]:
        if token not in mail_commands_phase_b and token not in (ROOT / "src/pages/MailManagerPage.tsx").read_text(encoding="utf-8"):
            errors.append(f"Mail Increment 05 Phase B wiring 缺少：{token}")
except Exception as exc:
    errors.append(f"Mail Increment 05 Phase B 静态检查失败：{exc}")


# Mail Increment 06 advanced FTS search and filter grammar.
try:
    mail_search_migration = (ROOT / "src-tauri/migrations/033_mail_search_advanced.sql").read_text(encoding="utf-8")
    mail_search_commands = (ROOT / "src-tauri/src/commands/mail.rs").read_text(encoding="utf-8")
    mail_search_ui = (ROOT / "src/pages/MailManagerPage.tsx").read_text(encoding="utf-8")
    for token in [
        "attachments,",
        "mail_attachments_search_insert",
        "mail_attachments_search_delete",
        "group_concat(display_name, ' ')",
        "VALUES(33, datetime('now'))",
    ]:
        if token not in mail_search_migration:
            errors.append(f"Mail Increment 06 FTS migration 缺少：{token}")
    for token in [
        "parse_mail_search",
        '"from"',
        '"subject"',
        '"attachment"',
        '"after"',
        '"before"',
        "mail_message_search MATCH",
    ]:
        if token not in mail_search_commands:
            errors.append(f"Mail Increment 06 搜索后端缺少：{token}")
    for token in [
        "mail-advanced-search",
        "SlidersHorizontal",
        "recentSearches",
        "HighlightedMailText",
        "has:attachment",
        "is:unread",
    ]:
        if token not in mail_search_ui:
            errors.append(f"Mail Increment 06 搜索前端缺少：{token}")
except Exception as exc:
    errors.append(f"Mail Increment 06 静态检查失败：{exc}")


schema_tests = subprocess.run(
    [sys.executable, "-m", "unittest", "discover", "-s", str(ROOT / "scripts"), "-p", "test_project_schema.py"],
    cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace",
    env={**os.environ, "PYTHONIOENCODING": "utf-8"}, timeout=60, check=False,
)
if schema_tests.returncode != 0:
    errors.append(f"共享 schema 与发布 manifest 回归测试失败：{schema_tests.stdout or schema_tests.stderr}")

if errors:
    print("VALIDATION FAILED")
    for item in errors:
        print("-", item)
    if warnings:
        print("WARNINGS")
        for item in warnings:
            print("-", item)
    raise SystemExit(1)

print("VALIDATION PASSED")
print("- Tauri 2 structure: OK")
print("- React/TypeScript syntax: OK")
print("- SQLite migration: OK")
print(f"- Shared runtime/release schema {LATEST_SCHEMA_VERSION} and manifest regression tests: OK")
print("- Tauri command registration: OK")
print("- Global portal tooltip: OK")
print("- File action menu global portal layer: OK")
print("- PDF literature recognition workflow: OK")
print("- PDF literature trash workflow: OK")
print("- Nested literature folders and three-pane workspace: OK")
print("- Fixed metadata and switchable detail tabs (22/46/32): OK")
print("- Anchored abstracts, complete authors, and inline plain-text editing: OK")
print("- Publisher-cover detection and coordinate-aware abstract blocks: OK")
print("- General-purpose PDF field candidates and publication-year scoring: OK")
print("- Quick-capture inbox, processing, conversion, and trash recovery: OK")
print("- Unified Todo / Done board and calendar decoupling: OK")
print("- Fixed-height Todo panel and global deletion confirmations: OK")
print("- Dashboard 50/25/25 three-column layout: OK")
print("- Explicit project-delete confirmation modal: OK")
print("- Physical project/literature storage synchronization: OK")
print("- Quick-capture task/experiment/knowledge-card conversion: OK")
print("- Growth-record UI and active code removed: OK")
print("- Global plain-text input and compact project-file list: OK")
print("- Task editing/deletion and stage-management transaction flow: OK")
print("- Stage B workflow completion (focus/calendar/reminders/knowledge/export): OK")
print("- Stage C diagnostics, file watch, safe reset, and error boundary: OK")
print("- Stage D release checks and Windows build pipeline: OK")
print("- Mail E2.1 accounts, encrypted IMAP probe, Windows credentials, and local receive/read schema: OK")
print("- Mail E2.2-E2.4 folders, incremental sync, MIME, attachments, OAuth, background sync, and notifications: OK")
print("- PDF E3.1-E3.2 in-app reading, progress, search, bookmarks, notes, and knowledge-card linkage: OK")
print(f"- Complete database migrations 001-{LATEST_SCHEMA_VERSION:03d} and runtime wiring: OK")
print("- E-P-A name ordering, lightweight refresh, stable stage input, and stale-request guards: OK")
print("- E-P-B background file commands, atomic version copies, and startup recovery cleanup: OK")
print("- E-P-C bounded PDF document sessions, batched search/OCR, and reader cleanup: OK")
print("- PDF Editor Workspace canvas/text/annotation layers, virtual pages, and page-position highlights: OK")
print("- PDF Editor C3 interactive highlights, annotation focus, recolor/delete, and search markers: OK")
print("- PDF Editor C4 lazy chunking, virtual thumbnails, annotation filters, unified focus, and shortcuts: OK")
print("- PDF Editor C5 OCR word-coordinate layer and scanned-page in-place selection: OK")
print("- PDF Editor C6 annotation batching, research-note/card linkage, export, and sorting: OK")
print("- PDF Editor C7 bounded rendering, background release, and OCR cache race guards: OK")
print("- R1 transient mail retry, sanitized diagnostics export, and release gates: OK")
print("- E-P-D module error isolation, mail paging/cancellation/timeout, and bounded diagnostics: OK")
print("- Managed-file history retention increased to the latest three versions: OK")
print("- Personal files and competition code retain the latest three content versions: OK")
print("- Physical file folders can be revealed from project, personal, competition, and knowledge workspaces: OK")
print("- Independent competition projects with optional files and nested code folders: OK")
print("- Project/personal folders use one full-width row per folder: OK")
print("- Personal files with nested folders plus rename/move/delete/open and atomic import: OK")
print("- Generic multi-file drag/drop for knowledge, project files, experiments, competitions, and personal files: OK")
print("- Mail SQL spacing, provider login username, and spaced ABSTRACT recognition regressions: OK")
print("- Native PDF drag/drop bridge and dual-channel fallback: OK")
print("- Release console suppression, direct Explorer file selection, and project-linked literature display: OK")
print("- Root-level literature folders, one-time legacy layout repair, and NSIS external-data cleanup: OK")
print("- Unified one-row page titles with description lines removed: OK")
print("- Beijing timezone standardization: OK")
print("- v1.1-B verified backup manifest, SHA-256 validation, and manual backup verification: OK")
print("- v1.1-C grouped system health, storage usage, and safe cache cleanup: OK")
print("- v1.1-D route lazy loading and SQLite query-plan audit: OK")
print("- v1.1-E grouped global search and deep-context navigation: OK")
print("- v1.1-F development-only PDF Debug Monitor: OK")
print("- v1.1-G shared desktop micro-interaction consistency: OK")
print("- v1.1-H layered status/error feedback and v1.1 closeout: OK")
print("- v1.1-I unified PDF reading marks panel: OK")
print("- v1.1-J.3 unified PDF annotation context/editor: OK")
print("- v1.1-J Release Candidate version and release gates: OK")
print("- v1.1-K annotation integrity, stale-selection, and Windows lock guards: OK")
print("- v1.1-L acknowledged notification delivery and visible-window polling: OK")
print("- v1.1-M verified, privacy-safe Windows release packaging and smoke gates: OK")
if warnings:
    print("WARNINGS")
    for item in warnings:
        print("-", item)

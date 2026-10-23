#!/usr/bin/env python3
"""Audit v1.1-D hot SQLite query plans without running a large pressure test."""
from __future__ import annotations

import sqlite3
import tempfile
from pathlib import Path
from project_schema import schema_version

ROOT = Path(__file__).resolve().parents[1]
MIGRATIONS = sorted((ROOT / "src-tauri" / "migrations").glob("*.sql"))
LATEST_SCHEMA_VERSION = schema_version(ROOT)


def apply(connection: sqlite3.Connection, migrations: list[Path]) -> None:
    connection.execute("PRAGMA foreign_keys=ON")
    for migration in migrations:
        connection.executescript(migration.read_text(encoding="utf-8"))


def plan(connection: sqlite3.Connection, sql: str, params: tuple[object, ...]) -> list[str]:
    return [row[3] for row in connection.execute("EXPLAIN QUERY PLAN " + sql, params)]


def require_plan(name: str, details: list[str], tokens: tuple[str, ...], forbid_temp_sort: bool = False) -> None:
    joined = "\n".join(details)
    missing = [token for token in tokens if token not in joined]
    if missing:
        raise RuntimeError(f"{name} 查询计划缺少 {missing}:\n{joined}")
    if forbid_temp_sort and "USE TEMP B-TREE FOR ORDER BY" in joined:
        raise RuntimeError(f"{name} 仍使用临时排序 B-Tree:\n{joined}")


def audit_current_schema(connection: sqlite3.Connection) -> dict[str, list[str]]:
    queries: dict[str, tuple[str, tuple[object, ...], tuple[str, ...], bool]] = {
        "科研项目文件分页": (
            "SELECT id FROM managed_files WHERE project_id=? AND category=? AND folder_id IS ? "
            "ORDER BY display_name COLLATE NOCASE,id LIMIT ? OFFSET ?",
            ("project", "code_models", None, 100, 0),
            ("idx_managed_files_folder_name",),
            True,
        ),
        "个人文件列表": (
            "SELECT id FROM personal_files WHERE folder_id IS ? "
            "ORDER BY display_name COLLATE NOCASE,id",
            (None,),
            ("idx_personal_files_folder_name",),
            True,
        ),
        "竞赛代码列表": (
            "SELECT id FROM competition_files WHERE competition_id=? AND file_role=? AND folder_id IS ? "
            "ORDER BY display_name COLLATE NOCASE,id",
            ("competition", "code", None),
            ("idx_competition_files_folder_name",),
            True,
        ),
        "科研文件历史版本": (
            "SELECT id FROM file_versions WHERE file_id=? ORDER BY version_no DESC",
            ("file",),
            ("file_versions", "file_id=?"),
            True,
        ),
        "个人文件历史版本": (
            "SELECT id FROM personal_file_versions WHERE file_id=? ORDER BY version_no DESC,id",
            ("file",),
            ("idx_personal_file_versions_file_order",),
            True,
        ),
        "竞赛代码历史版本": (
            "SELECT id FROM competition_file_versions WHERE file_id=? ORDER BY version_no DESC,id",
            ("file",),
            ("idx_competition_file_versions_file_order",),
            True,
        ),
        "知识库最近导入": (
            "SELECT id FROM literature ORDER BY imported_at DESC LIMIT ? OFFSET ?",
            (100, 0),
            ("idx_literature_imported",),
            True,
        ),
        "知识库文献分页后聚合": (
            "WITH page_rows AS ("
            "SELECT id,imported_at FROM literature ORDER BY imported_at DESC LIMIT ? OFFSET ?"
            ") SELECT p.id,"
            "(SELECT GROUP_CONCAT(t.name) FROM literature_tags lt JOIN tags t ON t.id=lt.tag_id WHERE lt.literature_id=p.id),"
            "(SELECT COUNT(*) FROM literature_projects lp WHERE lp.literature_id=p.id) "
            "FROM page_rows p ORDER BY p.imported_at DESC",
            (100, 0),
            ("idx_literature_imported", "sqlite_autoindex_literature_tags_1", "sqlite_autoindex_literature_projects_1"),
            False,
        ),
        "知识卡片分页后聚合": (
            "WITH page_rows AS ("
            "SELECT id,updated_at FROM knowledge_cards ORDER BY updated_at DESC LIMIT ? OFFSET ?"
            ") SELECT p.id,"
            "(SELECT GROUP_CONCAT(t.name) FROM knowledge_card_tags kt JOIN tags t ON t.id=kt.tag_id WHERE kt.card_id=p.id),"
            "(SELECT GROUP_CONCAT(kp.project_id, char(31)) FROM knowledge_card_projects kp WHERE kp.card_id=p.id) "
            "FROM page_rows p ORDER BY p.updated_at DESC",
            (120, 0),
            ("idx_cards_updated", "sqlite_autoindex_knowledge_card_tags_1", "sqlite_autoindex_knowledge_card_projects_1"),
            False,
        ),
        "邮件账号分页": (
            "SELECT id FROM mail_messages WHERE remote_deleted=0 AND account_id=? "
            "ORDER BY datetime(COALESCE(received_at,created_at)) DESC,remote_uid DESC,id DESC "
            "LIMIT ? OFFSET ?",
            ("account", 60, 0),
            ("idx_mail_messages_account_sort",),
            True,
        ),
        "邮件文件夹分页": (
            "SELECT id FROM mail_messages WHERE remote_deleted=0 AND account_id=? AND folder_id=? "
            "ORDER BY datetime(COALESCE(received_at,created_at)) DESC,remote_uid DESC,id DESC "
            "LIMIT ? OFFSET ?",
            ("account", "folder", 60, 0),
            ("idx_mail_messages_folder_sort",),
            True,
        ),
        "邮件远端删除核对": (
            "SELECT id,remote_uid FROM mail_messages WHERE folder_id=? AND remote_deleted=0",
            ("folder",),
            ("idx_mail_messages_folder_sort",),
            False,
        ),
        "Todo 未完成列表": (
            "SELECT id FROM todos WHERE completed=0 ORDER BY pinned DESC,created_at LIMIT 100",
            (),
            ("idx_todos_todo",),
            True,
        ),
        "回收站列表": (
            "SELECT id FROM trash_items ORDER BY deleted_at DESC",
            (),
            ("idx_trash_deleted_order",),
            True,
        ),
        "PDF 批注列表": (
            "SELECT id FROM literature_annotations WHERE literature_id=? "
            "ORDER BY page_number,created_at",
            ("literature",),
            ("idx_literature_annotations_literature",),
            True,
        ),
    }

    output: dict[str, list[str]] = {}
    for name, (sql, params, tokens, forbid_temp_sort) in queries.items():
        details = plan(connection, sql, params)
        require_plan(name, details, tokens, forbid_temp_sort)
        output[name] = details
    return output


def validate_knowledge_hot_path_source() -> None:
    source = (ROOT / "src-tauri" / "src" / "commands" / "knowledge.rs").read_text(encoding="utf-8")
    models = (ROOT / "src-tauri" / "src" / "models.rs").read_text(encoding="utf-8")
    required = (
        "WITH page_rows AS (",
        "GROUP_CONCAT(project_id, char(31))",
    )
    missing = [token for token in required if token not in source]
    if missing:
        raise RuntimeError(f"知识库热点查询缺少分页后聚合保护：{missing}")
    forbidden = (
        "COUNT(DISTINCT kp.project_id)",
        "SELECT project_id FROM knowledge_card_projects WHERE card_id=?1 ORDER BY project_id",
    )
    present = [token for token in forbidden if token in source]
    if present:
        raise RuntimeError(f"知识卡片查询重新引入了聚合放大或 N+1：{present}")
    if "pub card_id: Option<String>" not in models:
        raise RuntimeError("知识卡片深链定点读取参数 card_id 缺失")


def validate_database(connection: sqlite3.Connection, expected_version: int) -> None:
    version = connection.execute(
        "SELECT COALESCE(MAX(version),0) FROM schema_migrations"
    ).fetchone()[0]
    if version != expected_version:
        raise RuntimeError(f"schema 版本应为 {expected_version}，实际为 {version}")
    integrity = connection.execute("PRAGMA integrity_check").fetchone()[0]
    if integrity != "ok":
        raise RuntimeError(f"integrity_check 失败：{integrity}")
    foreign_keys = connection.execute("PRAGMA foreign_key_check").fetchall()
    if foreign_keys:
        raise RuntimeError(f"foreign_key_check 发现 {len(foreign_keys)} 条异常")


def main() -> None:
    validate_knowledge_hot_path_source()
    if len(MIGRATIONS) != LATEST_SCHEMA_VERSION:
        raise RuntimeError(
            f"迁移文件数量应为 {LATEST_SCHEMA_VERSION}，实际为 {len(MIGRATIONS)}"
        )

    with tempfile.TemporaryDirectory(prefix="grc-query-plan-") as temp_dir:
        fresh_path = Path(temp_dir) / "fresh.sqlite3"
        fresh = sqlite3.connect(fresh_path)
        apply(fresh, MIGRATIONS)
        validate_database(fresh, LATEST_SCHEMA_VERSION)
        plans = audit_current_schema(fresh)
        fresh.close()

        upgrade_path = Path(temp_dir) / "upgrade.sqlite3"
        upgrade = sqlite3.connect(upgrade_path)
        apply(upgrade, MIGRATIONS[:25])
        validate_database(upgrade, 25)
        upgrade.execute(
            "INSERT INTO project_competitions(id,name) VALUES('upgrade-026','升级保护记录')"
        )
        upgrade.commit()
        for migration in MIGRATIONS[25:]:
            upgrade.executescript(migration.read_text(encoding="utf-8"))
        validate_database(upgrade, LATEST_SCHEMA_VERSION)
        preserved = upgrade.execute(
            "SELECT COUNT(*) FROM project_competitions WHERE id='upgrade-026'"
        ).fetchone()[0]
        if preserved != 1:
            raise RuntimeError("025 → 最新版本升级改变了已有竞赛项目数据")
        upgrade.close()

    print("v1.1-D SQLite query-plan audit: PASSED")
    print(f"- empty database 001 -> {LATEST_SCHEMA_VERSION}: integrity/fk OK")
    print(f"- upgrade 025 -> {LATEST_SCHEMA_VERSION}: data/integrity/fk OK")
    for name, details in plans.items():
        print(f"- {name}: {details[0]}")


if __name__ == "__main__":
    main()

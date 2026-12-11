"""Regression tests for shared schema and installer-manifest validation."""
from __future__ import annotations

import hashlib
import json
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from project_schema import schema_version


class QqCalendarSchemaTests(unittest.TestCase):
    def load_schema(self, version: int | None = None) -> sqlite3.Connection:
        root = Path(__file__).resolve().parents[1]
        db = sqlite3.connect(":memory:")
        db.execute("PRAGMA foreign_keys=ON")
        for migration in sorted((root / "src-tauri/migrations").glob("*.sql")):
            migration_version = int(migration.name.split("_", 1)[0])
            if version is not None and migration_version > version:
                continue
            db.executescript(migration.read_text(encoding="utf-8"))
        return db

    def test_qq_collection_selection_and_cascade(self) -> None:
        root = Path(__file__).resolve().parents[1]
        conn = self.load_schema()
        self.assertEqual(
            conn.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0],
            schema_version(root),
        )
        conn.execute(
            "INSERT INTO caldav_accounts(id,email,credential_target) VALUES('a','sample@qq.com','credential')"
        )
        urls = ["https://dav.qq.com/calendar/a/", "https://dav.qq.com/calendar/b/"]
        for i, url in enumerate(urls):
            conn.execute(
                "INSERT INTO caldav_collections(account_id,calendar_url,display_name,enabled,is_present) VALUES(?,?,?,?,1)",
                ("a", url, f"集合 {i + 1}", 1 if i == 0 else 0),
            )
            conn.execute(
                "INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at) VALUES(?,?,?,?,?,?)",
                (f"e{i}", "a", url, f"id-{i}", f"日程 {i + 1}", "2026-10-13T10:00:00"),
            )
        query = """SELECT e.id FROM caldav_events e
          JOIN caldav_accounts a ON a.id=e.account_id
          JOIN caldav_collections c ON c.account_id=e.account_id AND c.calendar_url=e.calendar_url
          WHERE a.enabled=1 AND c.enabled=1 AND c.is_present=1"""
        self.assertEqual(conn.execute(query).fetchall(), [("e0",)])
        conn.execute("UPDATE caldav_collections SET enabled=0 WHERE calendar_url=?", (urls[0],))
        conn.execute("UPDATE caldav_collections SET enabled=1 WHERE calendar_url=?", (urls[1],))
        self.assertEqual(conn.execute(query).fetchall(), [("e1",)])
        conn.execute("DELETE FROM caldav_accounts WHERE id='a'")
        self.assertEqual(conn.execute("SELECT COUNT(*) FROM caldav_collections").fetchone()[0], 0)
        self.assertEqual(conn.execute("SELECT COUNT(*) FROM caldav_events").fetchone()[0], 0)
        self.assertEqual(conn.execute("PRAGMA foreign_key_check").fetchall(), [])

    def test_qq_todo_pending_write_upgrade_and_cascade(self) -> None:
        root = Path(__file__).resolve().parents[1]
        db = self.load_schema(39)
        db.execute(
            "INSERT INTO caldav_accounts(id,email,credential_target,todo_sync_enabled) "
            "VALUES('account','test@qq.com','testkey',1)"
        )
        db.execute(
            "INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at,remote_etag) "
            "VALUES('r','account','https://dav.qq.com/calendar/a/','uid','⭕ 购买材料','2026-10-19T00:00:00','etag-old')"
        )
        db.execute("INSERT INTO todos(id,title,completed) VALUES('qq-todo:r','购买材料',1)")
        db.execute(
            "INSERT INTO caldav_todo_links(todo_id,account_id,calendar_url,remote_uid,remote_completed) "
            "VALUES('qq-todo:r','account','https://dav.qq.com/calendar/a/','uid',1)"
        )
        migration = root / "src-tauri/migrations/040_qq_todo_write_confirmation.sql"
        db.executescript(migration.read_text(encoding="utf-8"))
        self.assertEqual(db.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0], 40)
        db.execute(
            "INSERT INTO caldav_todo_pending_writes(todo_id,expected_completed,prior_etag) "
            "VALUES('qq-todo:r',1,'etag-old')"
        )
        self.assertEqual(
            db.execute("SELECT expected_completed FROM caldav_todo_pending_writes").fetchone(),
            (1,),
        )
        db.execute("DELETE FROM todos WHERE id='qq-todo:r'")
        self.assertEqual(
            db.execute("SELECT COUNT(*) FROM caldav_todo_pending_writes").fetchone()[0],
            0,
        )
        self.assertEqual(db.execute("PRAGMA foreign_key_check").fetchall(), [])


class SchemaVersionTests(unittest.TestCase):
    def make_project(self, root: Path, version: int, numbers: list[int]) -> None:
        source = root / "src-tauri/src/db/mod.rs"
        source.parent.mkdir(parents=True)
        source.write_text(f"pub const LATEST_SCHEMA_VERSION: i64 = {version};\n", encoding="utf-8")
        migrations = root / "src-tauri/migrations"
        migrations.mkdir()
        for number in numbers:
            (migrations / f"{number:03d}_fixture.sql").write_text("-- fixture\n", encoding="utf-8")

    def test_reads_the_specified_projects_version(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.make_project(root, 2, [1, 2])
            self.assertEqual(schema_version(root), 2)

    def test_rejects_gaps_and_migrations_beyond_the_runtime(self) -> None:
        for declared, numbers in [(3, [1, 3]), (2, [1, 2, 3])]:
            with self.subTest(declared=declared, numbers=numbers), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                self.make_project(root, declared, numbers)
                with self.assertRaisesRegex(ValueError, "does not match runtime schema"):
                    schema_version(root)

    def test_release_verifier_uses_target_project_and_rejects_stale_manifest(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.make_project(root, 2, [1, 2])
            (root / "package.json").write_text(json.dumps({"version": "1.1.0"}), encoding="utf-8")
            (root / "src-tauri/tauri.conf.json").write_text(json.dumps({"identifier": "com.example.fixture"}), encoding="utf-8")
            release = root / "release"
            release.mkdir()
            installer = release / "fixture.exe"
            installer.write_bytes(b"Test fixture only. Never execute.")
            digest = hashlib.sha256(installer.read_bytes()).hexdigest()
            manifest = {"formatVersion": 1, "product": "G Research Cockpit", "version": "1.1.0", "schemaVersion": 2, "bundleIdentifier": "com.example.fixture", "artifacts": [{"file": installer.name, "sourceRelativePath": "nsis/fixture.exe", "sizeBytes": installer.stat().st_size, "sha256": digest}]}
            (release / "SHA256SUMS.txt").write_text(f"{digest}  {installer.name}\n", encoding="utf-8")
            command = [sys.executable, str(Path(__file__).with_name("verify_release_artifacts.py")), "--project-root", str(root), "--release-dir", str(release)]
            for version, expected in [(2, 0), (34, 1)]:
                manifest["schemaVersion"] = version
                (release / "release-manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
                result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", check=False)
                self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
                if expected == 0:
                    self.assertIn("Schema: 2", result.stdout)
                else:
                    self.assertIn("schemaVersion must be 2", result.stdout)


if __name__ == "__main__":
    unittest.main()

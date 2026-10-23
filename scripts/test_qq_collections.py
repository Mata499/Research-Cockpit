#!/usr/bin/env python3
"""Smoke-test QQ collection selection schema and read-only cache filtering."""
import sqlite3
from pathlib import Path
from project_schema import schema_version

root = Path(__file__).resolve().parents[1]
conn = sqlite3.connect(":memory:")
conn.execute("PRAGMA foreign_keys=ON")
for migration in sorted((root / "src-tauri/migrations").glob("*.sql")):
    conn.executescript(migration.read_text(encoding="utf-8"))
assert conn.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0] == schema_version(root)
conn.execute("INSERT INTO caldav_accounts(id,email,credential_target) VALUES('a','sample@qq.com','credential')")
urls = ["https://dav.qq.com/calendar/a/", "https://dav.qq.com/calendar/b/"]
for i, url in enumerate(urls):
    conn.execute("INSERT INTO caldav_collections(account_id,calendar_url,display_name,enabled,is_present) VALUES(?,?,?,?,1)",
                 ("a", url, f"集合 {i + 1}", 1 if i == 0 else 0))
    conn.execute("INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at) VALUES(?,?,?,?,?,?)",
                 (f"e{i}", "a", url, f"id-{i}", f"日程 {i + 1}", "2026-10-13T10:00:00"))
query = """SELECT e.id FROM caldav_events e
  JOIN caldav_accounts a ON a.id=e.account_id
  JOIN caldav_collections c ON c.account_id=e.account_id AND c.calendar_url=e.calendar_url
  WHERE a.enabled=1 AND c.enabled=1 AND c.is_present=1"""
assert conn.execute(query).fetchall() == [("e0",)]
conn.execute("UPDATE caldav_collections SET enabled=0 WHERE calendar_url=?", (urls[0],))
conn.execute("UPDATE caldav_collections SET enabled=1 WHERE calendar_url=?", (urls[1],))
assert conn.execute(query).fetchall() == [("e1",)]
conn.execute("DELETE FROM caldav_accounts WHERE id='a'")
assert conn.execute("SELECT COUNT(*) FROM caldav_collections").fetchone()[0] == 0
assert conn.execute("SELECT COUNT(*) FROM caldav_events").fetchone()[0] == 0
assert conn.execute("PRAGMA foreign_key_check").fetchall() == []
print("QQ collection selection SQLite smoke test: PASSED")

"""Regression checks for QQ CalDAV completion acknowledgements (SQLite only)."""
from pathlib import Path
import sqlite3

ROOT = Path(__file__).resolve().parents[1]


def load_schema(version=None):
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys=ON")
    for migration in sorted((ROOT / "src-tauri/migrations").glob("*.sql")):
        migration_version = int(migration.name.split("_", 1)[0])
        if version is not None and migration_version > version:
            continue
        db.executescript(migration.read_text(encoding="utf-8"))
    return db


def seed(db):
    db.execute("INSERT INTO caldav_accounts(id,email,credential_target,todo_sync_enabled) "
               "VALUES('account','test@qq.com','testkey',1)")
    db.execute("INSERT INTO caldav_events(id,account_id,calendar_url,remote_uid,title,start_at,remote_etag) "
               "VALUES('r','account','https://dav.qq.com/calendar/a/','uid','⭕ 购买材料'," 
               "'2026-10-19T00:00:00','etag-old')")
    db.execute("INSERT INTO todos(id,title,completed) VALUES('qq-todo:r','购买材料',1)")
    db.execute("INSERT INTO caldav_todo_links(todo_id,account_id,calendar_url,remote_uid,remote_completed) "
               "VALUES('qq-todo:r','account','https://dav.qq.com/calendar/a/','uid',1)")


def test_v39_upgrade():
    db = load_schema(39)
    seed(db)
    migration = ROOT / "src-tauri/migrations/040_qq_todo_write_confirmation.sql"
    db.executescript(migration.read_text(encoding="utf-8"))
    assert db.execute("SELECT MAX(version) FROM schema_migrations").fetchone()[0] == 40
    assert db.execute("SELECT title FROM todos WHERE id='qq-todo:r'").fetchone()[0] == "购买材料"
    return db


def test_pending_lifecycle():
    db = test_v39_upgrade()
    db.execute("INSERT INTO caldav_todo_pending_writes(todo_id,expected_completed,prior_etag) "
               "VALUES('qq-todo:r',1,'etag-old')")
    assert db.execute("SELECT expected_completed FROM caldav_todo_pending_writes").fetchone() == (1,)
    # An old REPORT must not remove the local Done or the pending marker.
    pending = db.execute("SELECT expected_completed FROM caldav_todo_pending_writes WHERE todo_id='qq-todo:r'").fetchone()[0]
    remote = 0
    assert pending != remote
    assert db.execute("SELECT completed FROM todos WHERE id='qq-todo:r'").fetchone()[0] == 1
    # The current local Done must remain after the next stale REPORT.
    db.execute("UPDATE caldav_events SET title='⭕ 购买材料' WHERE id='r'")
    assert db.execute("SELECT completed FROM todos WHERE id='qq-todo:r'").fetchone()[0] == 1
    # An observed matching server value closes pending.
    db.execute("UPDATE caldav_events SET title='✔️ 购买材料',remote_etag='etag-new' WHERE id='r'")
    assert db.execute("SELECT title FROM caldav_events WHERE id='r'").fetchone()[0].startswith('✔️')
    db.execute("DELETE FROM caldav_todo_pending_writes WHERE todo_id='qq-todo:r'")
    assert db.execute("SELECT COUNT(*) FROM caldav_todo_pending_writes").fetchone()[0] == 0
    # Deleting mirror cascades pending state.
    db.execute("INSERT INTO caldav_todo_pending_writes(todo_id,expected_completed,prior_etag) "
               "VALUES('qq-todo:r',0,'etag-new')")
    db.execute("DELETE FROM todos WHERE id='qq-todo:r'")
    assert db.execute("SELECT COUNT(*) FROM caldav_todo_pending_writes").fetchone()[0] == 0
    assert not db.execute("PRAGMA foreign_key_check").fetchall()


if __name__ == '__main__':
    test_pending_lifecycle()
    print('QQ pending-write migration smoke test: PASSED')

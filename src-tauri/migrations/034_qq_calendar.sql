-- QQ CalDAV read-only mirror. Never merge remote rows into editable local calendar_events.
CREATE TABLE IF NOT EXISTS caldav_accounts (
  id TEXT PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  server_url TEXT NOT NULL DEFAULT 'https://dav.qq.com/',
  credential_target TEXT NOT NULL,
  enabled INTEGER NOT NULL DEFAULT 1 CHECK(enabled IN (0,1)),
  last_synced_at TEXT,
  last_attempt_at TEXT,
  last_error TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS caldav_events (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES caldav_accounts(id) ON DELETE CASCADE,
  calendar_url TEXT NOT NULL,
  remote_uid TEXT NOT NULL,
  recurrence_id TEXT NOT NULL DEFAULT '',
  title TEXT NOT NULL,
  start_at TEXT NOT NULL,
  end_at TEXT,
  location TEXT NOT NULL DEFAULT '',
  notes TEXT NOT NULL DEFAULT '',
  all_day INTEGER NOT NULL DEFAULT 0 CHECK(all_day IN (0,1)),
  UNIQUE(account_id,calendar_url,remote_uid,recurrence_id)
);
CREATE INDEX IF NOT EXISTS idx_caldav_events_date ON caldav_events(start_at,end_at);
CREATE INDEX IF NOT EXISTS idx_caldav_events_account ON caldav_events(account_id);
INSERT OR IGNORE INTO schema_migrations(version) VALUES(34);

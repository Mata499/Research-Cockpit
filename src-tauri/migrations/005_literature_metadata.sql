ALTER TABLE literature ADD COLUMN authors TEXT NOT NULL DEFAULT '[]';
ALTER TABLE literature ADD COLUMN journal TEXT NOT NULL DEFAULT '';
ALTER TABLE literature ADD COLUMN doi TEXT NOT NULL DEFAULT '';
ALTER TABLE literature ADD COLUMN abstract_text TEXT NOT NULL DEFAULT '';
ALTER TABLE literature ADD COLUMN keywords TEXT NOT NULL DEFAULT '[]';
ALTER TABLE literature ADD COLUMN document_type TEXT NOT NULL DEFAULT 'other';
ALTER TABLE literature ADD COLUMN recognition_confidence REAL NOT NULL DEFAULT 0;
ALTER TABLE literature ADD COLUMN recognition_warnings TEXT NOT NULL DEFAULT '[]';
ALTER TABLE literature ADD COLUMN recognition_metadata TEXT NOT NULL DEFAULT '{}';

UPDATE literature
SET authors = CASE
  WHEN TRIM(first_author) = '' THEN '[]'
  ELSE json_array(first_author)
END
WHERE authors = '[]';

UPDATE literature
SET recognition_warnings = json_array('历史文献未经过 PDF 自动识别，请人工核对元数据。'),
    recognition_metadata = json_object('legacy', 1)
WHERE recognition_warnings = '[]';

CREATE INDEX IF NOT EXISTS idx_literature_doi ON literature(doi);
CREATE INDEX IF NOT EXISTS idx_literature_journal ON literature(journal);

INSERT OR IGNORE INTO schema_migrations(version, applied_at)
VALUES(5, datetime('now'));

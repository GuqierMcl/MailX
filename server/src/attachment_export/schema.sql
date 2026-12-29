CREATE TABLE IF NOT EXISTS attachment_export_settings (
    id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL,
    enabled INTEGER NOT NULL, folder TEXT, independent INTEGER NOT NULL
);
INSERT OR IGNORE INTO attachment_export_settings VALUES (1,0,0,NULL,0);
CREATE TABLE IF NOT EXISTS attachment_export_directories (
    id TEXT PRIMARY KEY, path TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS attachment_export_favorites (
    folder TEXT PRIMARY KEY REFERENCES attachment_export_directories(id)
);

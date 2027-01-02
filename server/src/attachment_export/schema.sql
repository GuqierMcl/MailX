CREATE TABLE IF NOT EXISTS attachment_export_settings (
    id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL,
    enabled INTEGER NOT NULL, folder TEXT, independent INTEGER NOT NULL
);
INSERT OR IGNORE INTO attachment_export_settings VALUES (1,0,0,NULL,0);
CREATE TABLE IF NOT EXISTS attachment_export_directories (
    id TEXT PRIMARY KEY, path TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS attachment_export_jobs (
    id TEXT PRIMARY KEY, fingerprint TEXT NOT NULL, created INTEGER NOT NULL,
    migration INTEGER NOT NULL, finished INTEGER
);
CREATE INDEX IF NOT EXISTS export_jobs_created ON attachment_export_jobs(created);
-- Only historical-copy jobs have a row here. The existing email and
-- attachment columns remain display keys, never a fallback read location.
CREATE TABLE IF NOT EXISTS attachment_export_backups (
    job TEXT PRIMARY KEY REFERENCES attachment_export_jobs(id) ON DELETE CASCADE,
    copy_ref TEXT NOT NULL CHECK(json_valid(copy_ref))
);
CREATE TABLE IF NOT EXISTS attachment_export_items (
    id INTEGER PRIMARY KEY, job TEXT NOT NULL REFERENCES attachment_export_jobs(id) ON DELETE CASCADE,
    account TEXT NOT NULL, email TEXT NOT NULL, attachment TEXT NOT NULL, base TEXT NOT NULL,
    folder TEXT NOT NULL, follow_default INTEGER NOT NULL, independent INTEGER NOT NULL,
    source INTEGER, status TEXT NOT NULL DEFAULT 'queued', pending TEXT, error TEXT,
    location INTEGER, name TEXT, kind TEXT, wake INTEGER NOT NULL DEFAULT 0, original TEXT
);
CREATE INDEX IF NOT EXISTS export_items_job ON attachment_export_items(job,status);
CREATE INDEX IF NOT EXISTS export_items_work ON attachment_export_items(wake,id)
    WHERE status IN ('queued','running','waiting','cancelling');
CREATE UNIQUE INDEX IF NOT EXISTS export_publications ON attachment_export_items(
    json_extract(pending,'$.parent'),json_extract(pending,'$.name')) WHERE pending IS NOT NULL;
CREATE TABLE IF NOT EXISTS attachment_export_pauses (
    folder TEXT PRIMARY KEY, delay INTEGER NOT NULL, wake INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS attachment_export_files (
    id INTEGER PRIMARY KEY, account TEXT NOT NULL, email TEXT NOT NULL, attachment TEXT NOT NULL,
    base TEXT NOT NULL, digest TEXT NOT NULL, size INTEGER NOT NULL, original TEXT,
    UNIQUE(account,email,attachment,digest)
);
CREATE TABLE IF NOT EXISTS attachment_export_locations (
    id INTEGER PRIMARY KEY AUTOINCREMENT, file INTEGER NOT NULL REFERENCES attachment_export_files(id),
    folder TEXT NOT NULL, name TEXT NOT NULL, identity TEXT NOT NULL, kind TEXT NOT NULL,
    follow_default INTEGER NOT NULL, independent INTEGER NOT NULL, created INTEGER NOT NULL,
    removed INTEGER, removing TEXT, parent TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS export_live_entry ON attachment_export_locations(parent,name)
    WHERE removed IS NULL;
CREATE INDEX IF NOT EXISTS export_removals ON attachment_export_locations(parent,name)
    WHERE removed IS NULL AND removing IS NOT NULL;
CREATE INDEX IF NOT EXISTS export_locations_file ON attachment_export_locations(file);
CREATE INDEX IF NOT EXISTS export_locations_folder ON attachment_export_locations(folder,removed);

CREATE TABLE IF NOT EXISTS attachment_export_favorites (
    folder TEXT PRIMARY KEY REFERENCES attachment_export_directories(id)
);

CREATE TABLE IF NOT EXISTS attachment_export_hidden (
    job TEXT PRIMARY KEY REFERENCES attachment_export_jobs(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS export_locations_live ON attachment_export_locations(id) WHERE removed IS NULL;
CREATE INDEX IF NOT EXISTS export_jobs_finished_created ON attachment_export_jobs(finished,created);
DROP INDEX IF EXISTS export_jobs_finished;
CREATE INDEX IF NOT EXISTS export_items_job_order ON attachment_export_items(job,id);
CREATE INDEX IF NOT EXISTS export_items_folder ON attachment_export_items(folder,job);
CREATE INDEX IF NOT EXISTS export_items_attention ON attachment_export_items(job)
    WHERE status IN ('waiting','failed');

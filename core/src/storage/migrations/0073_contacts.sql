-- Local-first address book containers, saved contacts, multi-email bindings,
-- contact groups, and autocomplete suppression entries (docs/architecture/contacts.md).

CREATE TABLE address_books (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('local', 'carddav', 'graph', 'ews')),
    account_id TEXT REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    read_only INTEGER NOT NULL DEFAULT 0 CHECK (read_only IN (0, 1)),
    remote_id TEXT,
    sync_token TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    CHECK ((kind = 'local' AND account_id IS NULL) OR (kind <> 'local' AND account_id IS NOT NULL))
) STRICT;

INSERT INTO address_books (
    id,
    kind,
    account_id,
    name,
    read_only,
    created_at,
    updated_at
) VALUES (
    'local-default',
    'local',
    NULL,
    'Personal',
    0,
    '1970-01-01T00:00:00.000Z',
    '1970-01-01T00:00:00.000Z'
);

CREATE TABLE contacts (
    id TEXT PRIMARY KEY NOT NULL,
    book_id TEXT NOT NULL REFERENCES address_books(id) ON DELETE CASCADE,
    uid TEXT NOT NULL CHECK (length(trim(uid)) > 0),
    display_name TEXT NOT NULL CHECK (length(trim(display_name)) > 0),
    company TEXT NOT NULL DEFAULT '',
    title TEXT NOT NULL DEFAULT '',
    phone TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    is_starred INTEGER NOT NULL DEFAULT 0 CHECK (is_starred IN (0, 1)),
    source TEXT NOT NULL DEFAULT 'manual' CHECK (source IN ('manual', 'auto_sent', 'import', 'remote')),
    vcard_extra TEXT,
    remote_etag TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (id, book_id),
    UNIQUE (book_id, uid)
) STRICT;

CREATE INDEX idx_contacts_book_name ON contacts (book_id, display_name COLLATE NOCASE);

CREATE TABLE contact_emails (
    contact_id TEXT NOT NULL,
    book_id TEXT NOT NULL,
    address TEXT NOT NULL CHECK (address = lower(address) AND instr(address, '@') > 1),
    label TEXT NOT NULL DEFAULT '',
    is_primary INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1)),
    position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
    PRIMARY KEY (contact_id, address),
    UNIQUE (book_id, address),
    FOREIGN KEY (contact_id, book_id) REFERENCES contacts(id, book_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX idx_contact_emails_address ON contact_emails (address);

CREATE TABLE contact_groups (
    id TEXT PRIMARY KEY NOT NULL,
    book_id TEXT NOT NULL REFERENCES address_books(id) ON DELETE CASCADE,
    name TEXT NOT NULL CHECK (length(trim(name)) > 0),
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (id, book_id)
) STRICT;

CREATE TABLE contact_group_members (
    group_id TEXT NOT NULL,
    contact_id TEXT NOT NULL,
    book_id TEXT NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (group_id, contact_id),
    FOREIGN KEY (group_id, book_id) REFERENCES contact_groups(id, book_id) ON DELETE CASCADE,
    FOREIGN KEY (contact_id, book_id) REFERENCES contacts(id, book_id) ON DELETE CASCADE
) STRICT;

CREATE INDEX idx_contact_group_members_contact ON contact_group_members (contact_id);

CREATE TABLE contact_suggestion_suppressions (
    address TEXT PRIMARY KEY NOT NULL CHECK (address = lower(address) AND instr(address, '@') > 1),
    created_at TEXT NOT NULL
) STRICT;

CREATE TABLE instance (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    format_version INTEGER NOT NULL CHECK (format_version = 1),
    instance_id TEXT NOT NULL,
    key_check BLOB NOT NULL CHECK (length(key_check) = 32),
    setup_state TEXT NOT NULL DEFAULT 'empty' CHECK (setup_state IN ('empty', 'registered', 'initialized')),
    initialized_at INTEGER NOT NULL
);

CREATE TABLE owner (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    email TEXT NOT NULL CHECK (length(email) > 0),
    display_name TEXT NOT NULL,
    password_hash TEXT NOT NULL CHECK (length(password_hash) > 0),
    totp_secret TEXT,
    totp_enabled INTEGER NOT NULL CHECK (totp_enabled IN (0, 1)),
    last_totp_step INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK (totp_enabled = (totp_secret IS NOT NULL)),
    CHECK (totp_enabled OR last_totp_step IS NULL)
);

CREATE TABLE oidc_binding (
    id INTEGER PRIMARY KEY REFERENCES owner(id) ON DELETE CASCADE CHECK (id = 1),
    issuer TEXT NOT NULL CHECK (length(issuer) > 0),
    subject TEXT NOT NULL CHECK (length(subject) > 0),
    client_id TEXT NOT NULL CHECK (length(client_id) > 0),
    provider_name TEXT NOT NULL CHECK (length(provider_name) > 0),
    scopes TEXT NOT NULL CHECK (length(scopes) > 0),
    client_secret_set INTEGER NOT NULL DEFAULT 0 CHECK (client_secret_set IN (0, 1)),
    verified INTEGER NOT NULL DEFAULT 1 CHECK (verified IN (0, 1))
);

CREATE TABLE instance_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    revision INTEGER NOT NULL CHECK (revision >= 0),
    config_json TEXT NOT NULL CHECK (json_valid(config_json) AND json_type(config_json) = 'object'),
    encrypted_secrets BLOB
);
INSERT INTO instance_settings (id, revision, config_json) VALUES (1, 0, '{
    "updateCheckEnabled": true,
    "remoteMcp": {"mode":"disabled"},
    "access": {"publicOrigin":"", "additionalOrigins":[], "trustedProxies":["127.0.0.0/8", "::1"]},
    "network": {"allowPrivateOutbound":false, "allowedPrivateHosts":[], "allowCustomProxies":false}
}');

CREATE TABLE recovery_codes (
    code_hash TEXT NOT NULL PRIMARY KEY,
    used_at INTEGER,
    created_at INTEGER NOT NULL
);

CREATE TABLE sessions (
    session_hash TEXT NOT NULL PRIMARY KEY,
    login_method TEXT NOT NULL CHECK (login_method IN ('local', 'oidc')),
    csrf_token TEXT NOT NULL,
    expires_at INTEGER NOT NULL,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL
);
CREATE INDEX idx_sessions_expires_at ON sessions(expires_at);
CREATE INDEX idx_sessions_revoked_at ON sessions(revoked_at) WHERE revoked_at IS NOT NULL;

CREATE VIEW registered_owner AS
    SELECT o.* FROM owner o JOIN instance i ON o.id = i.id
    WHERE i.id = 1 AND i.setup_state IN ('registered', 'initialized');

-- Check the deadline at the point of use, including actions sharing a write transaction.
CREATE VIEW owner_sessions AS
    SELECT s.session_hash, s.login_method, s.csrf_token, s.expires_at, s.last_seen_at,
           o.email, o.display_name, o.totp_enabled
    FROM sessions s CROSS JOIN registered_owner o
    WHERE s.revoked_at IS NULL
      AND (s.login_method = 'local' OR EXISTS (
            SELECT 1 FROM oidc_binding WHERE id = 1 AND verified = 1 AND length(issuer) > 0 AND length(subject) > 0
      ));

CREATE TABLE login_rate_limits (
    rate_key TEXT PRIMARY KEY,
    failures INTEGER NOT NULL,
    blocked_until INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);

CREATE TABLE oidc_tx_states (
    state_hash TEXT NOT NULL PRIMARY KEY,
    nonce TEXT NOT NULL,
    code_verifier TEXT NOT NULL,
    return_to TEXT NOT NULL DEFAULT '/',
    browser_hash TEXT NOT NULL,
    binding_id TEXT,
    expires_at INTEGER NOT NULL,
    consumed_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_oidc_tx_states_expires_at ON oidc_tx_states(expires_at);
CREATE INDEX idx_oidc_tx_states_consumed_at ON oidc_tx_states(consumed_at) WHERE consumed_at IS NOT NULL;

CREATE TABLE mcp_tokens (
    id TEXT NOT NULL PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    token_prefix TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_used_at INTEGER,
    expires_at INTEGER,
    revoked_at INTEGER
);

CREATE TABLE mcp_oauth_clients (
    client_id TEXT NOT NULL PRIMARY KEY,
    client_secret_hash TEXT,
    client_secret_prefix TEXT,
    name TEXT NOT NULL,
    redirect_uris_json TEXT NOT NULL,
    grant_types_json TEXT NOT NULL,
    token_endpoint_auth_method TEXT NOT NULL,
    registration_source TEXT NOT NULL CHECK (registration_source IN ('manual', 'dcr')),
    created_at INTEGER NOT NULL,
    last_used_at INTEGER,
    revoked_at INTEGER
);

CREATE TABLE mcp_oauth_codes (
    code_hash TEXT NOT NULL PRIMARY KEY,
    client_id TEXT NOT NULL REFERENCES mcp_oauth_clients(client_id) ON DELETE CASCADE,
    redirect_uri TEXT NOT NULL,
    scope TEXT NOT NULL,
    code_challenge TEXT,
    code_challenge_method TEXT,
    resource TEXT NOT NULL CHECK (length(resource) > 0),
    expires_at INTEGER NOT NULL,
    consumed_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_mcp_oauth_codes_exp ON mcp_oauth_codes(expires_at);

CREATE TABLE mcp_oauth_access_tokens (
    id TEXT NOT NULL PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    family_id TEXT NOT NULL,
    client_id TEXT NOT NULL REFERENCES mcp_oauth_clients(client_id) ON DELETE CASCADE,
    scope TEXT NOT NULL,
    resource TEXT NOT NULL CHECK (length(resource) > 0),
    expires_at INTEGER NOT NULL,
    last_used_at INTEGER,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_mcp_oauth_access_family ON mcp_oauth_access_tokens(family_id);
CREATE INDEX idx_mcp_oauth_access_tokens_expires_at ON mcp_oauth_access_tokens(expires_at);
CREATE INDEX idx_mcp_oauth_access_tokens_revoked_at ON mcp_oauth_access_tokens(revoked_at) WHERE revoked_at IS NOT NULL;

CREATE TABLE mcp_oauth_refresh_tokens (
    id TEXT NOT NULL PRIMARY KEY,
    token_hash TEXT NOT NULL UNIQUE,
    family_id TEXT NOT NULL,
    client_id TEXT NOT NULL REFERENCES mcp_oauth_clients(client_id) ON DELETE CASCADE,
    scope TEXT NOT NULL,
    resource TEXT NOT NULL CHECK (length(resource) > 0),
    expires_at INTEGER NOT NULL,
    consumed_at INTEGER,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_mcp_oauth_refresh_family ON mcp_oauth_refresh_tokens(family_id);
CREATE INDEX idx_mcp_oauth_refresh_tokens_expires_at ON mcp_oauth_refresh_tokens(expires_at);
CREATE INDEX idx_mcp_oauth_refresh_tokens_revoked_at ON mcp_oauth_refresh_tokens(revoked_at) WHERE revoked_at IS NOT NULL;

CREATE TABLE audit_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    action TEXT NOT NULL,
    detail_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_audit_log_created_at ON audit_log(created_at);

//! Instance creation and recovery share the same layout and key checks.
//! Serving and offline owner initialization can claim an empty directory.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use mailx_core::bound_database_name;
use rusqlite::{Connection, OpenFlags, params};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::auth::{self, AuthStore};
use crate::config::{MasterKeySource, ServerConfig, parse_key_32};
use crate::secret_store::EncryptedVaultStore;

const DATABASE: &str = "instance.sqlite3";
const JOURNAL: &str = "instance.sqlite3-journal";
const MAIL_SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];
const KEY_FILE: &str = "master.key";
const LOCK_FILE: &str = "instance.lock";

pub(crate) struct Instance {
    pub(crate) auth: AuthStore,
    pub(crate) mail_dir: PathBuf,
    pub(crate) vault: Arc<EncryptedVaultStore>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMode {
    Serve,
    InitOwner,
    ResetOwner,
    RecoverAccess,
}

impl OpenMode {
    fn requires_owner(self) -> bool {
        matches!(self, Self::ResetOwner | Self::RecoverAccess)
    }
}

impl Instance {
    pub(crate) fn open(config: &ServerConfig) -> Result<Self, String> {
        Self::open_configured(config, OpenMode::Serve)
    }

    fn open_configured(config: &ServerConfig, mode: OpenMode) -> Result<Self, String> {
        Self::open_at_with_body_origin(
            &config.data_dir,
            &config.master_key,
            mode,
            Some(&config.body_origin),
        )
    }

    fn open_at(root: &Path, source: &MasterKeySource, mode: OpenMode) -> Result<Self, String> {
        Self::open_at_with_body_origin(root, source, mode, None)
    }

    fn open_at_with_body_origin(
        root: &Path,
        source: &MasterKeySource,
        mode: OpenMode,
        body_origin: Option<&str>,
    ) -> Result<Self, String> {
        let root = std::path::absolute(root).map_err(|e| format!("invalid data directory: {e}"))?;
        check_ancestors(&root)?;
        let fresh = match fs::read_dir(&root) {
            Ok(mut entries) => entries.next().is_none(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(e) => return Err(format!("cannot inspect '{}': {e}", root.display())),
        };
        if fresh && mode.requires_owner() {
            return Err(
                "reset-owner and recover-access require an existing, registered instance".into(),
            );
        }
        let auth_dir = root.join("auth");
        let mail_dir = root.join("mail");
        let db_path = auth_dir.join(DATABASE);
        if fresh {
            // Only the process that creates auth may initialize this instance.
            create_directory(&root, true)?;
            create_directory(&auth_dir, false)?;
            create_directory(&mail_dir, false)?;
        }
        check_layout(&root, &auth_dir, &mail_dir, fresh)?;
        let lock = open_lock(&auth_dir, fresh, mode)?;
        if mode == OpenMode::InitOwner {
            // Login needs a rollback journal, and the first mailbox open needs
            // to stage a database even when an owner is already registered.
            for dir in [&auth_dir, &mail_dir] {
                check_writable_directory(dir)
                    .map_err(|e| format!("Cannot write to '{}': {e}", dir.display()))?;
            }
            check_optional_sidecar(&auth_dir.join(JOURNAL))?;
        }
        let master = load_key(source, &auth_dir.join(KEY_FILE), fresh)?;
        let id = if fresh {
            Uuid::new_v4()
        } else {
            check_database_header(&db_path)?;
            let MailboxState {
                id,
                initialized,
                registered,
            } = preflight(&db_path, &master, mode)?;
            // The runtime walks the entire tree just before opening the core.
            // Recovery and setup must also be safe when no core will be opened.
            let recursive =
                mode != OpenMode::Serve || !initialized || auth_dir.join(JOURNAL).exists();
            check_mail_files(&mail_dir, id, recursive)?;
            let check_database = match (initialized, registered) {
                (true, _) => true,
                (false, false) => false,
                (false, true) => {
                    let path = mail_dir.join(bound_database_name(id));
                    // Only absence permits init-owner to skip validation. Serving and
                    // recovery must still allow login and repair after a failed first open.
                    if mode == OpenMode::InitOwner {
                        path.try_exists()
                            .map_err(|e| format!("Cannot inspect mail database: {e}"))?
                    } else {
                        path.is_file()
                    }
                }
            };
            if check_database {
                check_mail_database(&mail_dir, id, lock.is_some(), mode)?;
            }
            id
        };

        let hkdf = Hkdf::<Sha256>::new(Some(id.as_bytes()), &*master);
        let vault = EncryptedVaultStore::open(
            &mail_dir,
            id,
            derive(&hkdf, b"mailx-instance-vault-v1")?,
            fresh,
        )
        .map_err(|_| {
            "Cannot authenticate mail/vault.enc. Restore the matching instance backup.".to_owned()
        })?;
        let totp_key = derive(&hkdf, b"mailx-instance-totp-v1")?;
        let settings_key = derive(&hkdf, b"mailx-instance-settings-v1")?;
        if fresh {
            write_new_file(&db_path, &[]).map_err(|e| format!("create instance database: {e}"))?;
            // Persist the key and vault directory entries before committing the instance row.
            #[cfg(unix)]
            for dir in [&auth_dir, &mail_dir, &root] {
                File::open(dir)
                    .and_then(|file| file.sync_all())
                    .map_err(|e| format!("sync instance directory '{}': {e}", dir.display()))?;
            }
        }
        let mut conn = open_database(&db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        // SQLite can fall back to a read-only connection despite READ_WRITE.
        if mode == OpenMode::InitOwner
            && conn
                .is_readonly(rusqlite::MAIN_DB)
                .map_err(database_error)?
        {
            return Err("auth/instance.sqlite3 is read-only. Check the file permissions.".into());
        }
        conn.pragma_update(None, "synchronous", "FULL")
            .map_err(database_error)?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(database_error)?;
        if fresh {
            initialize_database(&mut conn, id, &master)?;
        } else if verify_instance(&conn, &master)?.0 != id {
            return Err("Instance changed while opening its database".into());
        }
        let vault = Arc::new(vault);
        let auth = AuthStore::from_instance(
            conn,
            id,
            totp_key,
            settings_key,
            lock,
            Arc::clone(&vault),
            matches!(source, MasterKeySource::Local),
        )?;
        if let Some(body_origin) = body_origin
            && auth
                .settings()
                .values
                .access
                .origins()
                .any(|origin| origin == body_origin)
        {
            return Err("The mail body origin must differ from all workbench origins".into());
        }
        if mode != OpenMode::ResetOwner {
            auth.check_ready_pre_migration()?;
        }
        if mode == OpenMode::Serve {
            auth.initialize_sessions()?;
            auth.initialize_notifications().map_err(|e| e.message())?;
            auth.ready_check()?;
        }
        Ok(Self {
            auth,
            mail_dir,
            vault,
        })
    }
}

/// Recheck the mounted volume before opening settings or starting the mail core.
pub(crate) fn validate_mailbox(
    mail_dir: &Path,
    vault: &EncryptedVaultStore,
    auth: &AuthStore,
) -> Result<(), String> {
    let root = mail_dir.parent().ok_or("Missing instance directory")?;
    check_ancestors(root)?;
    check_layout(root, &root.join("auth"), mail_dir, false)?;
    let key_path = root.join("auth").join(KEY_FILE);
    if auth.local_master_key {
        let key = load_key(&MasterKeySource::Local, &key_path, false)?;
        let conn = auth.lock_conn().map_err(|e| e.message())?;
        if verify_instance(&conn, &key)?.0 != auth.instance_id {
            return Err("Instance changed while validating its master key".into());
        }
    } else if key_path.try_exists().map_err(|e| e.to_string())? {
        return Err("Found both auth/master.key and an external master key".into());
    }
    vault
        .validate(mail_dir, auth.instance_id)
        .map_err(|_| "Cannot authenticate mail/vault.enc. Restore the matching instance backup.")?;
    let initialized = {
        let conn = auth.lock_conn().map_err(|e| e.message())?;
        if !auth::existing_owner(&conn)? {
            return Err("Register the owner before initializing the mailbox".into());
        }
        auth.mailbox_initialized(&conn)?
    };
    check_mail_files(mail_dir, auth.instance_id, true)?;
    if !initialized
        && !mail_dir
            .join(bound_database_name(auth.instance_id))
            .try_exists()
            .map_err(|e| e.to_string())?
    {
        create_mail_database(mail_dir, auth.instance_id)?;
    }
    check_mail_database(mail_dir, auth.instance_id, true, OpenMode::Serve)
}

/// Called immediately after MailxCore::open succeeds, including on retries.
pub(crate) fn mark_mailbox_initialized(auth: &AuthStore) -> Result<(), String> {
    let conn = auth.lock_conn().map_err(|e| e.message())?;
    if auth.mailbox_initialized(&conn)? {
        return Ok(());
    }
    if !auth::existing_owner(&conn)? {
        return Err("Register the owner before initializing the mailbox".into());
    }
    let changed = conn
        .execute(
            "UPDATE instance SET setup_state = 'initialized'
             WHERE id = 1 AND instance_id = ?1 AND setup_state = 'registered'",
            [auth.instance_id.to_string()],
        )
        .map_err(database_error)?;
    if changed != 1 {
        return Err("Instance changed while opening the mailbox".into());
    }
    Ok(())
}

/// Recover a lost workbench address while the instance is stopped. The HTTP
/// authority is the local port used by the browser, including an SSH tunnel.
pub fn recover_access(data_dir: Option<&Path>, origin: &str) -> Result<(), String> {
    let origin = crate::config::normalize_origin(origin, "--origin")?;
    let url = url::Url::parse(&origin).map_err(|e| e.to_string())?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
        || url.port() == Some(0)
    {
        return Err("Use an HTTP loopback origin such as http://127.0.0.1:8080".into());
    }
    let config = offline_config(data_dir, OpenMode::RecoverAccess)?;
    let instance = Instance::open_at(
        &config.data_dir,
        &config.master_key,
        OpenMode::RecoverAccess,
    )?;
    instance
        .auth
        .recover_access(origin, &config.body_origin)
        .map_err(|e| e.message())
}

/// Reset the existing owner using the same deployment key as the serving process.
pub fn reset_owner(
    data_dir: Option<&Path>,
    email: &str,
) -> Result<(String, String, String, Vec<String>), String> {
    let vars = crate::env_loader::recovery_env(data_dir.is_none())?;
    let data_dir = match data_dir {
        Some(dir) => normalize_cli_data_dir(dir)?,
        None => {
            let raw = vars
                .get("MAILX_DATA_DIR")
                .ok_or("Specify --data-dir or MAILX_DATA_DIR for reset-owner")?;
            crate::config::parse_data_dir(raw, "MAILX_DATA_DIR")?
        }
    };
    let source = MasterKeySource::from_lookup(|key| vars.get(key).cloned())?;
    let issuer = match vars
        .get("MAILX_BRAND_NAME")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        Some(raw) => crate::web_branding::validate_plain_text(raw, "MAILX_BRAND_NAME", 128)?,
        None => "MailX".to_owned(),
    };
    let instance = Instance::open_at(&data_dir, &source, OpenMode::ResetOwner)?;
    instance.auth.reset_owner(email, &issuer)
}

fn normalize_cli_data_dir(raw: &Path) -> Result<PathBuf, String> {
    if let Some(s) = raw.to_str() {
        return crate::config::parse_data_dir(s, "--data-dir");
    }
    if raw.as_os_str().is_empty() {
        return Err("--data-dir must name a directory".into());
    }
    Ok(raw.to_path_buf())
}

// Both init-owner and recover-access need the body origin. An explicit directory
// suppresses reads of the deployment's directory file, which may be unavailable.
fn offline_config(data_dir: Option<&Path>, mode: OpenMode) -> Result<ServerConfig, String> {
    let mut names = vec![
        "MAILX_MASTER_KEY",
        "MAILX_BODY_ORIGIN",
        "MAILX_BODY_BIND",
        "MAILX_BIND",
    ];
    if data_dir.is_none() {
        names.push("MAILX_DATA_DIR");
    }
    let vars = crate::env_loader::selected_env(&names)?;
    if mode == OpenMode::RecoverAccess && data_dir.is_none() && !vars.contains_key("MAILX_DATA_DIR")
    {
        return Err("Specify --data-dir or MAILX_DATA_DIR for recover-access".into());
    }
    let mut config = ServerConfig::from_lookup(|key| vars.get(key).cloned())?;
    if let Some(raw) = data_dir {
        config.data_dir = normalize_cli_data_dir(raw)?;
    }
    Ok(config)
}

#[derive(Clone, Debug)]
pub struct InitOwnerOptions {
    pub data_dir: Option<PathBuf>,
    pub email: String,
    pub display_name: Option<String>,
    pub password_file: Option<PathBuf>,
    pub public_origin: Option<String>,
    pub trusted_proxies: Vec<String>,
}

pub enum InitOwnerOutcome {
    Created {
        email: String,
        initial_password: Option<Zeroizing<String>>,
    },
    AlreadyRegistered,
}

/// Validate all inputs before the container entrypoint prepares an empty volume.
/// The same process retains the validated credentials through registration.
pub fn init_owner(
    options: InitOwnerOptions,
    prepare_volume: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<InitOwnerOutcome, String> {
    let config = offline_config(options.data_dir.as_deref(), OpenMode::InitOwner)?;
    let owner = auth::PreparedInitOwner::prepare(options, &config.body_origin)?;
    prepare_volume(&config.data_dir)?;
    let instance = Instance::open_configured(&config, OpenMode::InitOwner)?;
    instance.auth.init_owner(owner)
}

fn derive(hkdf: &Hkdf<Sha256>, purpose: &[u8]) -> Result<Zeroizing<[u8; 32]>, String> {
    let mut key = Zeroizing::new([0; 32]);
    hkdf.expand(purpose, &mut *key)
        .map_err(|_| "instance key derivation failed")?;
    Ok(key)
}

fn pairing_mac(master: &[u8; 32], id: Uuid) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(master).expect("HMAC accepts 32-byte keys");
    mac.update(b"mailx-instance-key-check-v1");
    mac.update(id.as_bytes());
    mac
}

fn initialize_database(conn: &mut Connection, id: Uuid, master: &[u8; 32]) -> Result<(), String> {
    conn.pragma_update(None, "journal_mode", "DELETE")
        .map_err(database_error)?;
    let tx = conn.transaction().map_err(database_error)?;
    auth::init_schema(&tx)?;
    auth::sessions::create_tables(&tx).map_err(database_error)?;
    auth::notifications::create_tables(&tx).map_err(database_error)?;
    let check = pairing_mac(master, id).finalize().into_bytes();
    tx.execute(
        "INSERT INTO instance (id, format_version, instance_id, key_check, initialized_at)
         VALUES (1, 1, ?1, ?2, unixepoch())",
        params![id.to_string(), &check[..]],
    )
    .map_err(database_error)?;
    tx.commit().map_err(database_error)
}

struct MailboxState {
    id: Uuid,
    initialized: bool,
    registered: bool,
}

fn preflight(path: &Path, master: &[u8; 32], mode: OpenMode) -> Result<MailboxState, String> {
    let inspect = |conn: &Connection| {
        let (id, initialized) = verify_instance(conn, master)?;
        let owner = auth::existing_owner(conn)?;
        if !owner && mode.requires_owner() {
            return Err(
                "Missing owner credentials. Register the owner or restore the instance backup."
                    .into(),
            );
        }
        check_database(conn)?;
        Ok(MailboxState {
            id,
            initialized,
            registered: owner,
        })
    };

    let mut reader = open_database(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = reader.transaction().map_err(database_error)?;
    // Force the deferred transaction's first database read while the extended
    // error code is still available. All other failures remain read-only.
    match tx.pragma_query_value(None, "schema_version", |row| row.get::<_, i64>(0)) {
        Ok(_) => inspect(&tx),
        Err(error)
            if error
                .sqlite_error()
                .is_some_and(|e| e.extended_code == rusqlite::ffi::SQLITE_READONLY_ROLLBACK) =>
        {
            drop(tx);
            drop(reader);
            inspect_auth_copy(path, &std::env::temp_dir(), inspect)
        }
        Err(error) => Err(database_error(error)),
    }
}

// Recover a hot rollback journal only on a private copy of the auth database.
fn inspect_auth_copy<T>(
    path: &Path,
    temp_root: &Path,
    inspect: impl FnOnce(&Connection) -> Result<T, String>,
) -> Result<T, String> {
    // SQLite NOFOLLOW checks every component. The OS temp root can be a
    // symlink (e.g. /var on macOS), so resolve it before creating our copy.
    #[cfg(unix)]
    let temp_root = temp_root
        .canonicalize()
        .map_err(|e| format!("Resolve temporary directory for recovery: {e}"))?;
    let dir = temp_root.join(format!("mailx-preflight-{}", Uuid::new_v4()));
    create_directory(&dir, false)?;
    let result = (|| {
        for name in [DATABASE, JOURNAL] {
            let mut source =
                open_private_file(&path.with_file_name(name), private_options().read(true))
                    .map_err(|e| format!("Read {name} for recovery: {e}"))?;
            let mut target = private_options()
                .write(true)
                .create_new(true)
                .open(dir.join(name))
                .map_err(|e| format!("Create private recovery copy of {name}: {e}"))?;
            io::copy(&mut source, &mut target)
                .map_err(|e| format!("Copy {name} for recovery: {e}"))?;
        }
        let recovered = open_database(&dir.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        inspect(&recovered)
    })();
    fs::remove_dir_all(&dir)
        .map_err(|e| format!("Remove private recovery copy '{}': {e}", dir.display()))?;
    result
}

fn verify_instance(conn: &Connection, master: &[u8; 32]) -> Result<(Uuid, bool), String> {
    let (raw, check, initialized): (String, Vec<u8>, bool) = conn
        .query_row(
            "SELECT instance_id, key_check, setup_state = 'initialized' FROM instance
         WHERE id = 1 AND format_version = 1 AND initialized_at > 0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(database_error)?;
    let id = Uuid::parse_str(&raw).map_err(|_| "Invalid instance identifier")?;
    if id.get_version_num() != 4 || id.to_string() != raw {
        return Err("Invalid instance identifier".into());
    }
    pairing_mac(master, id)
        .verify_slice(&check)
        .map_err(|_| "Master key mismatch. Restore the original key for this instance.")?;
    Ok((id, initialized))
}

fn check_database_header(path: &Path) -> Result<(), String> {
    // SQLite can create WAL sidecars even for a read-only connection. Both file
    // format versions at offsets 18 and 19 must specify rollback journaling.
    let mut header = [0; 20];
    open_private_file(path, private_options().read(true))
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|e| {
            format!("Cannot read auth/instance.sqlite3: {e}. Check the instance backup.")
        })?;
    if &header[..16] != b"SQLite format 3\0" || header[18..] != [1, 1] {
        return Err(
            "Invalid auth/instance.sqlite3 header. Restore the matching instance backup.".into(),
        );
    }
    Ok(())
}

fn check_database(conn: &Connection) -> Result<(), String> {
    auth::check_schema(conn)?;
    auth::sessions::check_existing_storage(conn)
        .map_err(|err| format!("check session storage: {err}"))?;
    let result: String = conn
        .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
        .map_err(database_error)?;
    if result != "ok"
        || conn
            .prepare("PRAGMA foreign_key_check")
            .map_err(database_error)?
            .exists([])
            .map_err(database_error)?
    {
        return Err("Damaged instance database. Restore the matching backup.".into());
    }
    Ok(())
}

fn database_error(error: rusqlite::Error) -> String {
    format!("Cannot open auth/instance.sqlite3: {error}. Check the instance layout and backup.")
}

fn open_database(path: &Path, mode: OpenFlags) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NOFOLLOW)
        .map_err(database_error)?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(database_error)?;
    Ok(conn)
}

fn create_directory(path: &Path, recursive: bool) -> Result<(), String> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .recursive(recursive)
        .create(path)
        .map_err(|e| format!("cannot initialize '{}': {e}", path.display()))
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn check_ancestors(path: &Path) -> Result<(), String> {
    let ancestors: Vec<_> = path.ancestors().collect();
    for component in ancestors.into_iter().rev() {
        match fs::symlink_metadata(component) {
            Ok(meta) if !meta.is_dir() || is_link(&meta) => {
                return Err(format!(
                    "Expected a directory without links: '{}'",
                    component.display()
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Creating a missing prefix could make a later '..' resolve to an
                // existing, previously uninspected directory.
                if path.strip_prefix(component).is_ok_and(|rest| {
                    rest.components()
                        .any(|part| part == std::path::Component::ParentDir)
                }) {
                    return Err("Use a data directory without unresolved parent components".into());
                }
                break;
            }
            Err(e) => return Err(format!("cannot inspect '{}': {e}", component.display())),
        }
    }
    Ok(())
}

fn check_layout(root: &Path, auth: &Path, mail: &Path, fresh: bool) -> Result<(), String> {
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path != auth && path != mail {
            return Err(format!(
                "Unknown data directory entry '{}'. Use an empty directory or restore the entire instance.",
                path.display()
            ));
        }
    }
    for dir in [auth, mail] {
        let meta = fs::symlink_metadata(dir).map_err(|e| {
            format!(
                "Incomplete instance: '{}': {e}. Restore the entire instance.",
                dir.display()
            )
        })?;
        if !meta.is_dir() || is_link(&meta) {
            return Err(format!("Invalid instance directory '{}'", dir.display()));
        }
        if fresh
            && fs::read_dir(dir)
                .map_err(|e| e.to_string())?
                .next()
                .is_some()
        {
            return Err(format!("Expected an empty directory: '{}'", dir.display()));
        }
    }
    if fresh {
        return Ok(());
    }
    let mut has_database = false;
    for entry in fs::read_dir(auth).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if !matches!(
            entry.file_name().to_str(),
            Some(DATABASE | KEY_FILE | LOCK_FILE | JOURNAL)
        ) || checked_entry_type(&entry)?.is_some_and(|kind| !kind.is_file())
        {
            return Err(format!(
                "Invalid instance file '{}'. Check the data volume.",
                entry.path().display()
            ));
        }
        has_database |= entry.file_name() == DATABASE;
    }
    // A concurrent initializer creates the database only after taking the lock.
    if !has_database {
        return Err("Incomplete instance: missing auth/instance.sqlite3. Check initialization or restore the entire instance.".into());
    }
    Ok(())
}

// Check the running user's permissions without creating probe files in the instance.
fn check_writable_directory(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use rustix::fs::{Access, AtFlags, CWD, accessat};
        accessat(
            CWD,
            dir,
            Access::READ_OK | Access::WRITE_OK | Access::EXEC_OK,
            AtFlags::EACCESS,
        )?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_ADD_FILE: u32 = 0x0002;
        const FILE_TRAVERSE: u32 = 0x0020;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        File::options()
            .access_mode(FILE_ADD_FILE | FILE_TRAVERSE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)?;
    }
    Ok(())
}

// Even an empty WAL or SHM can prevent the runtime from opening the database.
// Request read/write access without creating, truncating or repairing anything.
fn check_optional_sidecar(path: &Path) -> Result<(), String> {
    match open_private_file(path, private_options().read(true).write(true)) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "Cannot open SQLite sidecar '{}' for reading and writing: {e}",
            path.display()
        )),
    }
}

fn create_mail_database(mail: &Path, id: Uuid) -> Result<(), String> {
    let database = bound_database_name(id);
    let staged =
        tempfile::NamedTempFile::new_in(mail).map_err(|e| format!("Stage mail/{database}: {e}"))?;
    mailx_core::initialize_bound_database(staged.path(), id)
        .map_err(|e| format!("Initialize mail/{database}: {:?}", e.code))?;
    staged
        .as_file()
        .sync_all()
        .map_err(|e| format!("Sync mail/{database}: {e}"))?;
    staged
        .persist_noclobber(mail.join(&database))
        .map_err(|e| format!("Publish mail/{database}: {e}"))?;
    #[cfg(unix)]
    File::open(mail)
        .and_then(|dir| dir.sync_all())
        .map_err(|e| format!("Sync mail directory: {e}"))?;
    Ok(())
}

fn check_mail_database(
    mail: &Path,
    id: Uuid,
    exclusive: bool,
    mode: OpenMode,
) -> Result<(), String> {
    let database = bound_database_name(id);
    let path = mail.join(&database);
    let mut file = open_private_file(
        &path,
        private_options()
            .read(true)
            .write(mode == OpenMode::InitOwner),
    )
    .map_err(|e| {
        if mode == OpenMode::InitOwner && e.kind() == io::ErrorKind::PermissionDenied {
            return format!("Cannot open mail/{database} for reading and writing: {e}");
        }
        format!("Cannot open mail/{database}: {e}. Restore the complete instance backup.")
    })?;
    if mode == OpenMode::InitOwner {
        for suffix in MAIL_SIDECARS {
            check_optional_sidecar(&mail.join(format!("{database}{suffix}")))?;
        }
    }
    let mut header = [0; 100];
    file.read_exact(&mut header).map_err(|e| {
        format!("Incomplete mail/{database}: {e}. Restore the complete instance backup.")
    })?;
    let page_size = match u16::from_be_bytes([header[16], header[17]]) {
        1 => 65536,
        size => u64::from(size),
    };
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    if &header[..16] != b"SQLite format 3\0"
        || page_size < 512
        || !page_size.is_power_of_two()
        || !len.is_multiple_of(page_size)
    {
        return Err(format!(
            "Invalid mail/{database}. Restore the complete instance backup."
        ));
    }
    let has_wal = match fs::symlink_metadata(mail.join(format!("{database}-wal"))) {
        Ok(meta) => meta.len() > 0,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(format!("Check mail/{database}-wal: {e}")),
    };
    let encoded = percent_encoding::percent_encode(
        path.as_os_str().as_encoded_bytes(),
        percent_encoding::NON_ALPHANUMERIC,
    );
    let main = Connection::open_with_flags(
        format!("file:{encoded}?immutable=1"),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(database_error)?;
    let verify = |db: &Connection| {
        mailx_core::verify_database_binding(db, id).map_err(|_| {
            format!("Unpaired mail/{database}. Restore the complete matching instance backup.")
        })
    };
    let snapshot = if has_wal {
        if header[18..20] != [2, 2]
            || mail
                .join(format!("{database}-journal"))
                .try_exists()
                .map_err(|e| e.to_string())?
        {
            return Err(
                "Unexpected mail database journal. Restore the complete instance backup.".into(),
            );
        }
        // Both the base file and the committed WAL snapshot must belong to
        // this host. The snapshot also supplies the effective schema version.
        verify(&main)?;
        open_mail_snapshot(&path, exclusive)?
    } else {
        main
    };
    let tx = snapshot.unchecked_transaction().map_err(database_error)?;
    let version: i32 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(database_error)?;
    if version <= 0 {
        return Err(format!(
            "Uninitialized mail/{database}. Restore the complete instance backup."
        ));
    }
    verify(&tx)?;
    if mode != OpenMode::Serve {
        mailx_core::verify_existing_schema(&tx).map_err(|_| format!("Invalid migration history or schema in mail/{database}. Restore the complete matching instance backup."))?;
    }
    Ok(())
}

fn open_mail_snapshot(path: &Path, exclusive: bool) -> Result<Connection, String> {
    if !exclusive {
        // An online reset shares the serving process's live WAL index.
        return open_database(path, OpenFlags::SQLITE_OPEN_READ_ONLY);
    }
    // SQLite needs a write-capable descriptor to lock the database. Keep the
    // WAL index in memory and suppress checkpoints even on a rejected volume.
    let db = open_database(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .map_err(database_error)?;
    db.pragma_update(None, "query_only", true)
        .map_err(database_error)?;
    db.pragma_update(None, "locking_mode", "EXCLUSIVE")
        .map_err(database_error)?;
    Ok(db)
}

fn check_mail_files(mail: &Path, id: Uuid, recursive: bool) -> Result<(), String> {
    let database = bound_database_name(id);
    // Registration can precede the first database. A journal always requires
    // its matching main file, including during offline recovery.
    if !mail.join(&database).is_file() {
        for suffix in MAIL_SIDECARS {
            let name = format!("{database}{suffix}");
            if mail.join(&name).try_exists().map_err(|e| e.to_string())? {
                return Err(format!(
                    "Missing mail/{database} for {name}. Restore the complete instance backup."
                ));
            }
        }
    }
    let mut directories = vec![mail.to_path_buf()];
    while let Some(dir) = directories.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            // A completed upload may have removed its staging directory while
            // an online reset was walking the rest of the mailbox.
            Err(e) if dir != mail && e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("inspect '{}': {e}", dir.display())),
        };
        for entry in entries {
            let entry = entry.map_err(|e| e.to_string())?;
            if dir == mail {
                // A foreign WAL can contain just data pages. Detect a mixed
                // backup by its instance-specific name before opening SQLite.
                let file = entry.file_name();
                let name = file.to_string_lossy();
                if let Some((stem, extension)) = name.rsplit_once('.')
                    && matches!(
                        extension,
                        "sqlite3" | "sqlite3-wal" | "sqlite3-shm" | "sqlite3-journal"
                    )
                    && stem != database.trim_end_matches(".sqlite3")
                {
                    return Err(format!(
                        "Unpaired mail/{name}. Restore the complete matching instance backup."
                    ));
                }
            }
            if checked_entry_type(&entry)?.is_some_and(|kind| kind.is_dir()) && recursive {
                directories.push(entry.path());
            }
        }
    }
    Ok(())
}

fn checked_entry_type(entry: &fs::DirEntry) -> Result<Option<fs::FileType>, String> {
    let inspect = || -> io::Result<fs::FileType> {
        let meta = entry.metadata()?;
        if meta.is_dir() && !is_link(&meta) {
            return Ok(meta.file_type());
        }
        if !is_regular(&meta) {
            return Err(io::Error::other("unexpected link or special file"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // Attribute-only handles also work while SQLite holds the file open.
            const FILE_READ_ATTRIBUTES: u32 = 0x80;
            open_private_file(
                &entry.path(),
                private_options().access_mode(FILE_READ_ATTRIBUTES),
            )?;
        }
        Ok(meta.file_type())
    };
    match inspect() {
        Ok(kind) => Ok(Some(kind)),
        // A live server can remove a rollback journal or a temporary mail file.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(
            "Invalid instance entry '{}': {e}",
            entry.path().display()
        )),
    }
}

fn is_regular(meta: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return false;
        }
    }
    meta.is_file() && !is_link(meta)
}

fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options
}

pub(crate) fn write_new_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = private_options().write(true).create_new(true).open(path)?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn open_private_file(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    let file = options.open(path)?;
    if !is_regular(&file.metadata()?) {
        return Err(io::Error::other("unexpected link or special file"));
    }
    #[cfg(windows)]
    if winapi_util::file::information(&file)?.number_of_links() != 1 {
        return Err(io::Error::other("unexpected hard link"));
    }
    Ok(file)
}

pub(crate) fn read_private_file(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = open_private_file(path, private_options().read(true))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(crate) struct InstanceLock(File);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        // A concurrent process launch can retain a duplicate until exec. Release
        // the lock when the store closes, without waiting for that last close.
        if self.0.unlock().is_err() {
            eprintln!("[mailx-server] instance unlock failed, falling back to file close");
        }
    }
}

fn open_lock(auth: &Path, fresh: bool, mode: OpenMode) -> Result<Option<InstanceLock>, String> {
    let lock = open_private_file(
        &auth.join(LOCK_FILE),
        private_options().read(true).write(true).create_new(fresh),
    )
    .map_err(|e| {
        format!("Cannot open auth/instance.lock: {e}. Check the volume and file ownership.")
    })?;
    match lock.try_lock() {
        Ok(()) => Ok(Some(InstanceLock(lock))),
        Err(fs::TryLockError::WouldBlock) if mode == OpenMode::ResetOwner => Ok(None),
        Err(e) => Err(format!(
            "Cannot lock this instance: {e}. Check for another running MailX server."
        )),
    }
}

fn load_key(
    source: &MasterKeySource,
    path: &Path,
    fresh: bool,
) -> Result<Zeroizing<[u8; 32]>, String> {
    if let MasterKeySource::External(key) = source {
        if path.try_exists().map_err(|e| e.to_string())? {
            return Err("Found both auth/master.key and an external master key. Check the original deployment configuration.".into());
        }
        return Ok(key.clone());
    }
    if fresh {
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(|e| format!("generate master key: {e}"))?;
        let encoded = Zeroizing::new(hex::encode(key.as_slice()));
        write_new_file(path, encoded.as_bytes())
            .map_err(|e| format!("save auth/master.key: {e}"))?;
        return Ok(key);
    }
    let raw = Zeroizing::new(read_private_file(path).map_err(|e| {
        format!("Cannot read auth/master.key: {e}. Restore the original key or provide the external key.")
    })?);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::symlink_metadata(path)
            .map_err(|e| e.to_string())?
            .permissions()
            .mode()
            & 0o777
            != 0o600
        {
            return Err("Set auth/master.key permissions to 0600".into());
        }
    }
    let value = std::str::from_utf8(&raw).map_err(|_| "Invalid auth/master.key encoding")?;
    parse_key_32(value).map_err(|e| format!("Invalid auth/master.key: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(root: &Path, mode: OpenMode) -> Result<Instance, String> {
        Instance::open_at(root, &MasterKeySource::Local, mode)
    }

    fn assert_rejected(root: &Path, reason: &str) {
        for mode in [OpenMode::Serve, OpenMode::ResetOwner] {
            let error = open(root, mode).err().expect("instance must be rejected");
            assert!(error.contains(reason), "{error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn retiring_instance_releases_lock_even_with_a_duplicate_descriptor() {
        let dir = crate::test_support::instance_dir();
        let lock = open_lock(dir.path(), true, OpenMode::Serve)
            .unwrap()
            .unwrap();
        // Model a concurrent process launch before close-on-exec takes effect.
        let _inherited = lock.0.try_clone().unwrap();
        assert!(
            open_lock(dir.path(), false, OpenMode::ResetOwner)
                .unwrap()
                .is_none()
        );
        assert!(open_lock(dir.path(), false, OpenMode::Serve).is_err());
        drop(lock);
        assert!(
            open_lock(dir.path(), false, OpenMode::Serve)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn registration_rejects_preexisting_mail_and_credentials_even_after_open() {
        use mailx_core::secrets::{SecretStore, SecretValue};
        for credentials in [false, true] {
            let dir = crate::test_support::instance_dir();
            let instance = open(dir.path(), OpenMode::Serve).unwrap();
            let setup = instance
                .auth
                .prepare_owner_setup(
                    "owner@example.test",
                    "Owner",
                    auth::TEST_OWNER_PASSPHRASE,
                    "MailX",
                )
                .unwrap();
            if credentials {
                instance
                    .vault
                    .set("imap", &SecretValue::new("fixture".to_owned()))
                    .unwrap();
            } else {
                Connection::open(
                    instance
                        .mail_dir
                        .join(bound_database_name(instance.auth.instance_id)),
                )
                .unwrap()
                .execute_batch("CREATE TABLE example(id INTEGER)")
                .unwrap();
            }
            let code = auth::totp::compute_totp_at(
                &setup.totp_secret,
                chrono::Utc::now().timestamp() as u64,
            )
            .unwrap();
            assert!(
                instance
                    .auth
                    .complete_owner_setup(&setup.prepare_token, &code, &Default::default())
                    .is_err()
            );
            assert!(!auth::existing_owner(&instance.auth.lock_conn().unwrap()).unwrap());
            assert!(instance.auth.ready_check().is_err());
            drop(instance);
            assert!(
                open(dir.path(), OpenMode::Serve)
                    .err()
                    .unwrap()
                    .contains("Unregistered instance")
            );
        }
    }

    #[test]
    fn corrupted_credentials_block_startup_but_local_recovery_still_works() {
        for damage in [
            "UPDATE owner SET totp_secret = substr(totp_secret, 1, 16)",
            // Truncate the entire final digest field, including its delimiter.
            "UPDATE owner SET password_hash = substr(password_hash, 1, length(password_hash) - 44)",
        ] {
            let dir = crate::test_support::instance_dir();
            let instance = open(dir.path(), OpenMode::Serve).unwrap();
            instance.auth.test_owner();
            let email = "owner@example.test";
            instance.auth.reset_owner(email, "MailX").unwrap();
            instance
                .auth
                .lock_conn()
                .unwrap()
                .execute(damage, [])
                .unwrap();
            assert!(instance.auth.ready_check().is_err());
            drop(instance);
            assert!(
                open(dir.path(), OpenMode::Serve)
                    .err()
                    .unwrap()
                    .contains("reset-owner")
            );
            let recovery = open(dir.path(), OpenMode::ResetOwner).unwrap();
            recovery.auth.reset_owner(email, "MailX").unwrap();
            drop(recovery);
            open(dir.path(), OpenMode::Serve)
                .unwrap()
                .auth
                .ready_check()
                .unwrap();
        }
    }

    #[test]
    fn concurrent_servers_claim_one_instance_and_release_it_on_close() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path().join("new");
        let start = std::sync::Barrier::new(4);
        let results = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        open(&root, OpenMode::Serve)
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(open(&root, OpenMode::Serve).is_err());
        drop(results);
        let key = root.join("auth/master.key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&key).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let original = fs::read(&key).unwrap();
        drop(open(&root, OpenMode::Serve).unwrap());
        assert!(fs::read(key).unwrap() == original);
    }

    #[test]
    fn partial_initialization_is_never_claimed_or_repaired() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path().join("absent");
        assert!(open(&root, OpenMode::ResetOwner).is_err());
        assert!(!root.exists());
        fs::create_dir_all(root.join("auth")).unwrap();
        fs::create_dir(root.join("mail")).unwrap();
        assert_rejected(&root, "auth/instance.sqlite3");
        for name in ["auth", "mail"] {
            assert_eq!(fs::read_dir(root.join(name)).unwrap().count(), 0);
        }
    }

    #[test]
    fn damaged_registered_database_is_rejected_before_opening_for_writes() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path();
        let instance = open(root, OpenMode::Serve).unwrap();
        instance.auth.test_owner();
        drop(instance);
        let path = root.join("auth").join(DATABASE);
        let mut bytes = fs::read(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TABLE mcp_tokens")
            .unwrap();
        let incomplete = fs::read(&path).unwrap();
        assert_rejected(root, "mcp_tokens");
        assert!(fs::read(&path).unwrap() == incomplete);

        // WAL headers must not cause even a read-only probe to create sidecars.
        bytes[18..20].copy_from_slice(&[2, 2]);
        fs::write(&path, &bytes).unwrap();
        assert_rejected(root, "auth/instance.sqlite3");
        assert!(fs::read(&path).unwrap() == bytes);
        fs::write(&path, b"truncated").unwrap();
        assert_rejected(root, "auth/instance.sqlite3");
        assert_eq!(fs::read(&path).unwrap(), b"truncated");
        assert_eq!(fs::read_dir(root.join("auth")).unwrap().count(), 3);
    }

    #[test]
    fn access_recovery_requires_exclusive_access_and_suspends_external_authority() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path();
        assert!(open(root, OpenMode::RecoverAccess).is_err());
        let serving = open(root, OpenMode::Serve).unwrap();
        serving.auth.test_owner();
        serving.auth.set_test_mcp("https://lost.example.test", None);
        serving
            .auth
            .set_test_binding("https://identity.example.test");
        let id = serving.auth.instance_id;
        assert!(open(root, OpenMode::RecoverAccess).is_err());
        drop(serving);
        for bad in [
            "https://lost.example.test",
            "http://0.0.0.0",
            "http://127.0.0.1:0",
            "http://127.0.0.1:8080/path",
        ] {
            assert!(recover_access(Some(root), bad).is_err());
        }
        let recovery = open(root, OpenMode::RecoverAccess).unwrap();
        let origin = "http://127.0.0.1:18080";
        assert!(recovery.auth.recover_access(origin.into(), origin).is_err());
        recovery.auth.recover_access(origin.into(), "").unwrap();
        drop(recovery);
        let restarted = open(root, OpenMode::Serve).unwrap();
        assert_eq!(restarted.auth.instance_id, id);
        let current = restarted.auth.settings();
        assert_eq!(current.values.access.public_origin, origin);
        assert!(current.values.access.trusted_proxies.is_empty());
        assert!(current.values.access.additional_origins.is_empty());
        assert!(!current.values.remote_mcp.enabled());
        assert!(!current.oidc.as_ref().unwrap().verified);
        assert!(current.provider.is_none());
    }

    #[test]
    fn incomplete_registration_rejects_orphaned_mail_journals_before_recovery() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path();
        let instance = open(root, OpenMode::Serve).unwrap();
        instance.auth.test_owner();
        let database = bound_database_name(instance.auth.instance_id);
        drop(instance);
        let auth_db = root.join("auth").join(DATABASE);
        let before = fs::read(&auth_db).unwrap();
        for suffix in ["-wal", "-shm", "-journal"] {
            let orphan = root.join("mail").join(format!("{database}{suffix}"));
            fs::write(&orphan, b"incomplete").unwrap();
            for mode in [
                OpenMode::InitOwner,
                OpenMode::ResetOwner,
                OpenMode::RecoverAccess,
                OpenMode::Serve,
            ] {
                let error = open(root, mode).err().expect("orphaned journal");
                assert!(
                    error.contains(&format!("Missing mail/{database}")),
                    "{error}"
                );
                assert!(fs::read(&auth_db).unwrap() == before);
                assert_eq!(fs::read(&orphan).unwrap(), b"incomplete");
            }
            fs::remove_file(orphan).unwrap();
        }
        drop(open(root, OpenMode::RecoverAccess).unwrap());
    }

    #[test]
    fn initialized_mailbox_requires_the_original_vault_and_a_complete_database() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path();
        let instance = open(root, OpenMode::Serve).unwrap();
        let validate = || validate_mailbox(&instance.mail_dir, &instance.vault, &instance.auth);
        assert!(validate().is_err());
        assert!(
            !instance
                .mail_dir
                .join(bound_database_name(instance.auth.instance_id))
                .exists()
        );
        instance.auth.test_owner();
        validate().unwrap();
        let path = instance
            .mail_dir
            .join(bound_database_name(instance.auth.instance_id));
        mark_mailbox_initialized(&instance.auth).unwrap();
        mark_mailbox_initialized(&instance.auth).unwrap();
        validate().unwrap();

        let master = root.join("auth").join(KEY_FILE);
        let original_key = fs::read(&master).unwrap();
        fs::write(&master, "00".repeat(32)).unwrap();
        assert!(validate().unwrap_err().contains("Master key mismatch"));
        fs::remove_file(&master).unwrap();
        assert!(validate().unwrap_err().contains("master.key"));
        write_new_file(&master, &original_key).unwrap();
        validate().unwrap();

        let other = crate::test_support::instance_dir();
        let replacement = open(other.path(), OpenMode::Serve).unwrap();
        let vault = instance.mail_dir.join("vault.enc");
        let original = fs::read(&vault).unwrap();
        fs::copy(replacement.mail_dir.join("vault.enc"), &vault).unwrap();
        assert!(validate().unwrap_err().contains("vault.enc"));
        fs::write(&vault, original).unwrap();
        assert!(
            validate_mailbox(&replacement.mail_dir, &replacement.vault, &instance.auth).is_err()
        );
        validate().unwrap();

        fs::remove_file(&path).unwrap();
        assert!(validate().unwrap_err().contains("mail/mailx-"));
        drop(instance);
        assert_rejected(root, "mail/mailx-");
        assert!(!path.exists());
        Connection::open(&path)
            .unwrap()
            .execute_batch("VACUUM")
            .unwrap();
        let empty = fs::read(&path).unwrap();
        assert!(empty.starts_with(b"SQLite format 3\0"));
        assert_rejected(root, "Uninitialized mail/mailx-");
        assert_eq!(fs::read(&path).unwrap(), empty);
        assert!(!path.with_extension("sqlite3-wal").exists());
        assert!(!path.with_extension("sqlite3-shm").exists());
        fs::write(&path, b"truncated").unwrap();
        assert_rejected(root, "mail/mailx-");
        assert_eq!(fs::read(path).unwrap(), b"truncated");
    }

    #[test]
    fn mailbox_rejects_a_foreign_incremental_wal_before_opening_sqlite() {
        let root = crate::test_support::instance_dir();
        let instance = open(root.path(), OpenMode::Serve).unwrap();
        instance.auth.test_owner();
        let mail = instance.mail_dir.clone();
        validate_mailbox(&mail, &instance.vault, &instance.auth).unwrap();
        mark_mailbox_initialized(&instance.auth).unwrap();
        let path = mail.join(bound_database_name(instance.auth.instance_id));
        let original = fs::read(&path).unwrap();
        drop(instance);

        let source = crate::test_support::instance_dir();
        let foreign = Uuid::new_v4();
        let name = bound_database_name(foreign);
        create_mail_database(source.path(), foreign).unwrap();
        let db = Connection::open(source.path().join(&name)).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE changes(id INTEGER); PRAGMA wal_checkpoint(TRUNCATE);
             INSERT INTO changes VALUES (1);",
        )
        .unwrap();
        for suffix in ["-wal", "-shm", "", "-journal"] {
            let target = mail.join(format!("{name}{suffix}"));
            let log = fs::read(source.path().join(format!("{name}-wal"))).unwrap();
            assert!(!log.is_empty());
            fs::write(&target, &log).unwrap();
            assert_rejected(root.path(), "Unpaired mail/");
            assert!(fs::read(&path).unwrap() == original);
            assert!(fs::read(&target).unwrap() == log);
            fs::remove_file(target).unwrap();
        }
        drop(open(root.path(), OpenMode::Serve).unwrap());
    }

    #[test]
    fn mailbox_preflight_reads_committed_wal_version_without_touching_the_volume() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path();
        let instance = open(root, OpenMode::Serve).unwrap();
        instance.auth.test_owner();
        let mail = instance.mail_dir.clone();
        let source = crate::test_support::instance_dir();
        let id = instance.auth.instance_id;
        create_mail_database(source.path(), id).unwrap();
        let database = bound_database_name(id);
        let wal = format!("{database}-wal");
        let db = Connection::open(source.path().join(&database)).unwrap();
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        db.execute_batch(&format!(
            "PRAGMA user_version = 0; PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE example(id INTEGER); PRAGMA user_version = {version};",
        ))
        .unwrap();

        // Simulate a backup containing the main file and committed WAL, without SHM.
        let restore = |main_version: u32| {
            for name in [&database, &wal] {
                fs::copy(source.path().join(name), mail.join(name)).unwrap();
            }
            let bytes = fs::read(mail.join(&database)).unwrap();
            assert_eq!(bytes[60..64], main_version.to_be_bytes());
        };
        let check_files = || {
            for name in [&database, &wal] {
                assert!(
                    fs::read(mail.join(name)).unwrap()
                        == fs::read(source.path().join(name)).unwrap()
                );
            }
            assert!(!mail.join(format!("{database}-shm")).exists());
        };
        restore(0);
        mark_mailbox_initialized(&instance.auth).unwrap();
        validate_mailbox(&mail, &instance.vault, &instance.auth).unwrap();
        drop(instance);
        for mode in [OpenMode::Serve, OpenMode::InitOwner, OpenMode::ResetOwner] {
            drop(open(root, mode).unwrap());
        }
        check_files();
        let checksum: String = db
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        db.execute(
            "UPDATE schema_migrations SET checksum = 'broken' WHERE version = 1",
            [],
        )
        .unwrap();
        restore(0);
        for mode in [
            OpenMode::InitOwner,
            OpenMode::ResetOwner,
            OpenMode::RecoverAccess,
        ] {
            assert!(
                open(root, mode)
                    .err()
                    .unwrap()
                    .contains("migration history")
            );
        }
        check_files();
        db.execute(
            "UPDATE schema_migrations SET checksum = ?1 WHERE version = 1",
            [checksum],
        )
        .unwrap();
        // A committed WAL can replace the binding even when the base file is valid.
        db.execute(
            "UPDATE host_binding SET binding = ?1",
            [Uuid::new_v4().as_bytes().as_slice()],
        )
        .unwrap();
        restore(0);
        assert_rejected(root, "Unpaired mail/mailx-");
        check_files();
        db.execute(
            "UPDATE host_binding SET binding = ?1",
            [id.as_bytes().as_slice()],
        )
        .unwrap();

        db.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE); DROP TABLE example; PRAGMA user_version = 0;",
        )
        .unwrap();
        restore(version);
        assert_rejected(root, "Uninitialized mail/mailx-");
        check_files();
    }

    // Capture SQLite's on-disk state after a dirty page has spilled but before
    // commit, then restore those bytes after the writing connection closes.
    fn leave_hot_journal(path: &Path) {
        let journal = path.with_file_name(JOURNAL);
        let committed = fs::read(path).unwrap();
        let (dirty, rollback) = {
            let mut db = open_database(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
            db.pragma_update(None, "synchronous", "FULL").unwrap();
            let tx = db.transaction().unwrap();
            tx.execute("UPDATE instance SET key_check = zeroblob(32)", [])
                .unwrap();
            tx.cache_flush().unwrap();
            (fs::read(path).unwrap(), fs::read(&journal).unwrap())
        };
        assert!(
            dirty != committed,
            "the uncommitted page must reach the main database"
        );
        fs::write(path, dirty).unwrap();
        fs::write(journal, rollback).unwrap();
        let conn = open_database(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let error = conn
            .pragma_query_value(None, "schema_version", |row| row.get::<_, i64>(0))
            .unwrap_err();
        assert_eq!(
            error.sqlite_error().unwrap().extended_code,
            rusqlite::ffi::SQLITE_READONLY_ROLLBACK
        );
    }

    #[cfg(unix)]
    #[test]
    fn hot_journal_preflight_uses_a_private_copy_under_a_linked_temp_root() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path().join("instance");
        let source = MasterKeySource::External(Zeroizing::new([11; 32]));
        let instance = Instance::open_at(&root, &source, OpenMode::Serve).unwrap();
        let id = instance.auth.instance_id;
        drop(instance);

        let database = root.join("auth").join(DATABASE);
        leave_hot_journal(&database);
        let journal = database.with_file_name(JOURNAL);
        let snapshot = || (fs::read(&database).unwrap(), fs::read(&journal).unwrap());
        let before = snapshot();
        let scratch = dir.path().join("scratch");
        fs::create_dir(&scratch).unwrap();
        let link = dir.path().join("tmp");
        std::os::unix::fs::symlink(&scratch, &link).unwrap();

        let inspect = |key| inspect_auth_copy(&database, &link, |conn| verify_instance(conn, key));
        let error = inspect(&[12; 32]).unwrap_err();
        assert!(error.contains("Master key mismatch"), "{error}");
        assert!(snapshot() == before);
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
        assert_eq!(inspect(&[11; 32]).unwrap().0, id);
        assert!(snapshot() == before);
        assert_eq!(fs::read_dir(scratch).unwrap().count(), 0);
    }

    #[test]
    fn hot_journal_recovery_verifies_the_backup_before_writing_to_the_original() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path();
        let source = MasterKeySource::External(Zeroizing::new([11; 32]));
        let wrong = MasterKeySource::External(Zeroizing::new([12; 32]));
        let instance = Instance::open_at(root, &source, OpenMode::Serve).unwrap();
        let owner = instance.auth.test_owner();
        let mail_db = instance
            .mail_dir
            .join(bound_database_name(instance.auth.instance_id));
        create_mail_database(&instance.mail_dir, instance.auth.instance_id).unwrap();
        mark_mailbox_initialized(&instance.auth).unwrap();
        drop(instance);
        let database = root.join("auth").join(DATABASE);
        let journal = database.with_file_name(JOURNAL);
        let vault = root.join("mail/vault.enc");
        let original = fs::read(&vault).unwrap();
        for mode in [OpenMode::Serve, OpenMode::InitOwner, OpenMode::ResetOwner] {
            leave_hot_journal(&database);
            let snapshot = || (fs::read(&database).unwrap(), fs::read(&journal).unwrap());
            let before = snapshot();
            let reject = |key, reason: &str| {
                let error = Instance::open_at(root, key, mode)
                    .err()
                    .expect("reject invalid instance");
                assert!(error.contains(reason), "{error}");
                assert!(snapshot() == before);
            };
            reject(&wrong, "Master key mismatch");
            fs::write(&vault, b"broken").unwrap();
            reject(&source, "mail/vault.enc");
            fs::write(&vault, &original).unwrap();
            let saved = mail_db.with_extension("saved");
            fs::rename(&mail_db, &saved).unwrap();
            reject(&source, "mail/mailx-");
            fs::rename(saved, &mail_db).unwrap();

            let recovered = Instance::open_at(root, &source, mode).unwrap();
            assert!(!journal.exists());
            recovered.auth.ready_check().unwrap();
            assert!(
                recovered
                    .auth
                    .validate_session(&owner.cookie_value)
                    .unwrap()
                    .is_some()
            );
        }
    }

    #[test]
    fn hard_links_in_auth_and_nested_mail_are_rejected() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path().join("instance");
        let instance = open(&root, OpenMode::Serve).unwrap();
        instance.auth.test_owner();
        drop(instance);
        fs::create_dir(root.join("mail/attachments")).unwrap();
        fs::write(root.join("mail/attachments/file"), b"attachment").unwrap();
        let alias = dir.path().join("outside");
        for name in [
            "auth/master.key",
            "auth/instance.sqlite3",
            "mail/vault.enc",
            "mail/attachments/file",
        ] {
            fs::hard_link(root.join(name), &alias).unwrap();
            assert_rejected(&root, "link");
            fs::remove_file(&alias).unwrap();
        }
        drop(open(&root, OpenMode::Serve).unwrap());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn linked_ancestors_and_mail_subdirectories_are_rejected() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path().join("instance");
        let instance = open(&root, OpenMode::Serve).unwrap();
        instance.auth.test_owner();
        validate_mailbox(&instance.mail_dir, &instance.vault, &instance.auth).unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        let link = root.join("mail/linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        #[cfg(windows)]
        {
            let result = std::process::Command::new("cmd.exe")
                .current_dir(dir.path())
                .args([
                    "/D",
                    "/C",
                    "mklink",
                    "/J",
                    r"instance\mail\linked",
                    "outside",
                ])
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
        }
        let error =
            validate_mailbox(&instance.mail_dir, &instance.vault, &instance.auth).unwrap_err();
        assert!(error.contains("link"), "{error}");
        drop(instance);
        assert_rejected(&root, "link");
        assert_rejected(&link.join("new"), "link");
        assert_eq!(fs::read_dir(outside).unwrap().count(), 0);
    }

    #[test]
    fn init_owner_provisions_empty_volume_and_fails_closed_on_invalid_input_or_rerun() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path().join("fresh-instance");
        let padded_root = PathBuf::from(format!("  {}  ", root.display()));
        let pw_file = dir.path().join("owner.pw");
        fs::write(&pw_file, b"  correct horse battery staple  \r\n\xff").unwrap();

        let https_origin = format!("{}://mail.example.test", "https");
        let port_zero_origin = format!("{}://mail.example.test:0", "https");

        // Invalid inputs must fail closed before touching or creating the empty data directory.
        for invalid in [
            InitOwnerOptions {
                data_dir: Some(padded_root.clone()),
                email: "owner@@example.test".into(),
                display_name: None,
                password_file: Some(pw_file.clone()),
                public_origin: Some(https_origin.clone()),
                trusted_proxies: vec![],
            },
            InitOwnerOptions {
                data_dir: Some(padded_root.clone()),
                email: "owner@example.test".into(),
                display_name: None,
                password_file: Some(pw_file.clone()),
                public_origin: Some(port_zero_origin),
                trusted_proxies: vec![],
            },
            InitOwnerOptions {
                data_dir: Some(padded_root.clone()),
                email: "owner@example.test".into(),
                display_name: None,
                password_file: Some(pw_file.clone()),
                public_origin: Some(https_origin.clone()),
                trusted_proxies: vec!["not-a-cidr".into()],
            },
        ] {
            assert!(init_owner(invalid, |_| panic!("invalid inputs prepared a volume")).is_err());
            assert!(!root.exists());
        }

        // Valid headless initialization with padded data_dir, padded password file, origin, and trusted proxy.
        let generated = init_owner(
            InitOwnerOptions {
                data_dir: Some(padded_root),
                email: "  Owner@Example.Test  ".into(),
                display_name: Some("Instance Owner".into()),
                password_file: Some(pw_file.clone()),
                public_origin: Some(https_origin.clone()),
                trusted_proxies: vec!["10.0.0.0/8".into()],
            },
            |target| {
                assert_eq!(target, root);
                // A mounted secret can disappear or rotate after preflight.
                fs::remove_file(&pw_file).unwrap();
                Ok(())
            },
        )
        .unwrap();
        assert!(matches!(
            generated,
            InitOwnerOutcome::Created {
                initial_password: None,
                ..
            }
        ));

        // Re-running init-owner on an already-registered volume must fail closed.
        let rerun = init_owner(
            InitOwnerOptions {
                data_dir: Some(root.clone()),
                email: "other@example.test".into(),
                display_name: None,
                password_file: None,
                public_origin: None,
                trusted_proxies: vec![],
            },
            |_| Ok(()),
        );
        assert!(matches!(rerun, Err(err) if err.contains("Owner is already registered")));

        // Re-opening the instance verifies ready_check, trimmed Argon2id password, TOTP disabled, and access settings.
        let reopened = open(&root, OpenMode::Serve).unwrap();
        assert!(reopened.auth.has_owner().unwrap());
        let signed_in = reopened
            .auth
            .login_local(
                "owner@example.test",
                "correct horse battery staple",
                None,
                "127.0.0.1",
                None,
            )
            .unwrap();
        assert!(!signed_in.owner.totp_enabled);
        let settings = reopened.auth.settings();
        assert_eq!(settings.values.access.public_origin, https_origin);
        assert!(
            settings
                .values
                .access
                .is_trusted_proxy("10.1.2.3".parse().unwrap())
        );
        assert!(settings.oidc.is_none());
    }

    #[test]
    fn init_owner_reruns_never_mutate_pre_upgrade_or_expired_session_databases() {
        let dir = crate::test_support::instance_dir();
        let root = dir.path().join("upgraded");
        let https_origin = format!("{}://mail.example.test", "https");
        let pw_file = dir.path().join("owner.pw");
        fs::write(&pw_file, "correct horse battery staple\n").unwrap();
        let outcome = init_owner(
            InitOwnerOptions {
                data_dir: Some(root.clone()),
                email: "owner@example.test".into(),
                display_name: None,
                password_file: Some(pw_file),
                public_origin: Some(https_origin.clone()),
                trusted_proxies: vec![],
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(matches!(outcome, InitOwnerOutcome::Created { .. }));

        // Simulate a pre-upgrade registered database containing an expired session and an active OIDC session.
        let db_path = root.join("auth").join(DATABASE);
        let future = chrono::Utc::now().timestamp() + 3600;
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "DROP TABLE web_session_details;
                 DROP TABLE web_login_failure_buckets;
                 INSERT INTO sessions (session_hash, login_method, csrf_token, expires_at, created_at, last_seen_at)
                 VALUES ('expired-hash', 'local', 'csrf', 1, 1, 1);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO sessions (session_hash, login_method, csrf_token, expires_at, created_at, last_seen_at)
                 VALUES ('oidc-hash', 'oidc', 'csrf-oidc', ?1, 1, 1)",
                [future],
            )
            .unwrap();
        }
        let before = fs::read(&db_path).unwrap();

        // Matching owner skips cleanly (AlreadyRegistered) without writing to SQLite.
        let same = init_owner(
            InitOwnerOptions {
                data_dir: Some(root.clone()),
                email: "owner@example.test".into(),
                display_name: None,
                password_file: None,
                public_origin: None,
                trusted_proxies: vec![],
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(matches!(same, InitOwnerOutcome::AlreadyRegistered));
        assert_eq!(fs::read(&db_path).unwrap(), before);

        // Wrong owner fails closed without writing to SQLite.
        let wrong = init_owner(
            InitOwnerOptions {
                data_dir: Some(root.clone()),
                email: "other@example.test".into(),
                display_name: None,
                password_file: None,
                public_origin: None,
                trusted_proxies: vec![],
            },
            |_| Ok(()),
        );
        assert!(matches!(wrong, Err(err) if err.contains("Owner is already registered")));
        assert_eq!(fs::read(&db_path).unwrap(), before);

        // Conflicting body_origin fails closed without writing to SQLite.
        let conflict = Instance::open_at_with_body_origin(
            &root,
            &MasterKeySource::Local,
            OpenMode::InitOwner,
            Some(&https_origin),
        );
        assert!(matches!(conflict, Err(err) if err.contains("mail body origin")));
        assert_eq!(fs::read(&db_path).unwrap(), before);

        // Rejected recover-access leaves the pre-upgrade database untouched; valid recover-access migrates and archives active OIDC sessions.
        let body_origin = "http://127.0.0.1:8081";
        let recover = open(&root, OpenMode::RecoverAccess).unwrap();
        assert!(
            recover
                .auth
                .recover_access(body_origin.into(), body_origin)
                .is_err()
        );
        drop(recover);
        assert_eq!(fs::read(&db_path).unwrap(), before);

        let recover = open(&root, OpenMode::RecoverAccess).unwrap();
        recover
            .auth
            .recover_access("http://127.0.0.1:8080".into(), body_origin)
            .unwrap();
        drop(recover);

        // Opening Serve completes initialization and passes ready_check.
        let served = open(&root, OpenMode::Serve).unwrap();
        served.auth.ready_check().unwrap();
        assert_eq!(
            served.auth.settings().values.access.public_origin,
            "http://127.0.0.1:8080"
        );
    }
}

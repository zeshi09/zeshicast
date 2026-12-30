use std::cell::Cell;
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Result, TransactionBehavior, params};

use super::crypto::Cipher;

const CURRENT_SCHEMA_VERSION: i64 = 11;

const DB_FILE: &str = "zeshicast.db";

// R4.2: rows written per transaction so a full rebuild never holds the write
// lock for long.
const FILE_WRITE_BATCH: usize = 500;

fn open(config_dir: &Path) -> Result<Connection> {
    if let Err(error) = std::fs::create_dir_all(config_dir) {
        log::warn!("could not create {}: {error}", config_dir.display());
    }
    let db_path = config_dir.join(DB_FILE);
    let mut conn = Connection::open(&db_path)?;
    // The daemon and the CLI share the file: a writer waits up to 5 s for the
    // other instead of failing with SQLITE_BUSY. rusqlite opens with this
    // timeout already; it is set here so the code does not rely on that.
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    // P4.4: this used to be a silent `let _ =`. The database holds clipboard
    // history, so failing to restrict it to 0600 is worth a journal entry.
    if let Err(error) = secure_database_permissions(&db_path) {
        log::warn!("could not restrict {} to 0600: {error}", db_path.display());
    }
    // Q6.3: freed pages are zeroed, so a value that was rewritten sealed (or
    // deleted) does not linger readable in the file. R4.2: in WAL mode the
    // default FULL fsyncs on every commit; NORMAL stays durable across app
    // crashes, only an OS crash can roll back the last commit.
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA secure_delete = ON;",
    )?;
    init(&mut conn)?;
    secure_sidecar_permissions(&db_path);
    Ok(conn)
}

#[cfg(unix)]
fn secure_database_permissions(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn secure_database_permissions(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// WAL/SHM sidecars carry the same clipboard history as the database, so they
/// need the same 0600. SQLite usually inherits the DB's permissions, but that is
/// not guaranteed across versions (N-7).
fn secure_sidecar_permissions(db_path: &Path) {
    for suffix in ["-wal", "-shm"] {
        let mut name = db_path.as_os_str().to_os_string();
        name.push(suffix);
        let sidecar = std::path::PathBuf::from(name);
        if sidecar.exists()
            && let Err(error) = secure_database_permissions(&sidecar)
        {
            log::warn!("could not restrict {} to 0600: {error}", sidecar.display());
        }
    }
}

fn init(conn: &mut Connection) -> Result<()> {
    migrate(conn)
}

/// R4.2: the version is read again inside a BEGIN IMMEDIATE transaction, so a
/// daemon and a CLI opening the same old database one after the other migrate
/// it once instead of one of them tripping on a half-applied schema.
fn migrate(conn: &mut Connection) -> Result<()> {
    let version = schema_version(conn)?;
    if version > CURRENT_SCHEMA_VERSION {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "database schema version {version} is newer than supported {CURRENT_SCHEMA_VERSION}"
        )));
    }
    if version == CURRENT_SCHEMA_VERSION {
        return Ok(());
    }

    let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut version = schema_version(&transaction)?;
    if version > CURRENT_SCHEMA_VERSION {
        return Err(rusqlite::Error::InvalidParameterName(format!(
            "database schema version {version} is newer than supported {CURRENT_SCHEMA_VERSION}"
        )));
    }
    while version < CURRENT_SCHEMA_VERSION {
        match version {
            0 => {
                migrate_0_to_1(&transaction)?;
                version = 1;
            }
            1 => {
                migrate_1_to_2(&transaction)?;
                version = 2;
            }
            2 => {
                migrate_2_to_3(&transaction)?;
                version = 3;
            }
            3 => {
                migrate_3_to_4(&transaction)?;
                version = 4;
            }
            4 => {
                migrate_4_to_5(&transaction)?;
                version = 5;
            }
            5 => {
                migrate_5_to_6(&transaction)?;
                version = 6;
            }
            6 => {
                migrate_6_to_7(&transaction)?;
                version = 7;
            }
            7 => {
                migrate_7_to_8(&transaction)?;
                version = 8;
            }
            8 => {
                migrate_8_to_9(&transaction)?;
                version = 9;
            }
            9 => {
                migrate_9_to_10(&transaction)?;
                version = 10;
            }
            10 => {
                migrate_10_to_11(&transaction)?;
                version = 11;
            }
            _ => {
                return Err(rusqlite::Error::InvalidParameterName(format!(
                    "no migration path from schema version {version}"
                )));
            }
        }
    }
    transaction.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)?;
    transaction.commit()?;
    // Rows a migration deleted as private are zeroed in the file; drop them
    // from the WAL too. Busy (another process reads) only delays that.
    if let Err(error) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
        log::warn!("could not truncate the WAL after a migration: {error}");
    }
    Ok(())
}
fn schema_version(conn: &Connection) -> Result<i64> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

fn migrate_0_to_1(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS clipboard (
            id       INTEGER PRIMARY KEY AUTOINCREMENT,
            text     TEXT    NOT NULL UNIQUE,
            added_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS usage (
            identity  TEXT    NOT NULL PRIMARY KEY,
            last_used INTEGER NOT NULL,
            count     INTEGER NOT NULL DEFAULT 1
        );
        CREATE INDEX IF NOT EXISTS idx_clipboard_added_at ON clipboard(added_at);
        CREATE INDEX IF NOT EXISTS idx_usage_last_used ON usage(last_used);",
    )
}

fn migrate_1_to_2(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS snippets (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            title      TEXT    NOT NULL,
            prefix     TEXT    NOT NULL DEFAULT '',
            content    TEXT    NOT NULL,
            tags       TEXT    NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_snippets_title ON snippets(title);
        CREATE INDEX IF NOT EXISTS idx_snippets_prefix ON snippets(prefix);",
    )
}

fn migrate_2_to_3(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS extension_audit (
            id         INTEGER PRIMARY KEY AUTOINCREMENT,
            extension  TEXT    NOT NULL,
            capability TEXT    NOT NULL,
            detail     TEXT    NOT NULL DEFAULT '',
            outcome    TEXT    NOT NULL,
            at         INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_extension_audit_extension ON extension_audit(extension, id);",
    )
}

/// Q6.1: the file index survives restarts. path is the raw OS bytes, so a
/// non-UTF-8 name reopens exactly; mtime (nanoseconds) is kept for folders
/// and tells which ones changed while the daemon was not running.
fn migrate_3_to_4(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS files (
            path       BLOB    NOT NULL PRIMARY KEY,
            name_lower TEXT    NOT NULL,
            is_dir     INTEGER NOT NULL,
            mtime      INTEGER NOT NULL DEFAULT 0
        );",
    )
}

/// Q6.3: clipboard and snippet values are sealed (see services::crypto).
/// meta remembers that a key was set up; text_hash (a keyed fingerprint)
/// replaces the plaintext UNIQUE lookup for de-duplication. Existing rows
/// are sealed by the first keyed open, not here: a migration runs without
/// the key.
fn migrate_4_to_5(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meta (
            key   TEXT NOT NULL PRIMARY KEY,
            value BLOB NOT NULL
        );
        ALTER TABLE clipboard ADD COLUMN text_hash BLOB;
        CREATE UNIQUE INDEX IF NOT EXISTS idx_clipboard_text_hash ON clipboard(text_hash);",
    )
}

/// Q6.4: a clipboard entry keeps its original format next to the text it
/// is searched and shown by: text/html for rich text, text/uri-list for
/// copied files. extra is sealed like text.
fn migrate_5_to_6(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "ALTER TABLE clipboard ADD COLUMN extra_mime TEXT;
         ALTER TABLE clipboard ADD COLUMN extra BLOB;",
    )
}

/// Q6.5: notification history survives a restart. Summary and body are
/// sealed (they carry messages and one-time codes); body is NULL when it
/// was received in private mode.
fn migrate_6_to_7(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS notifications (
            id          INTEGER PRIMARY KEY,
            app_name    TEXT    NOT NULL,
            summary     BLOB    NOT NULL,
            body        BLOB,
            received_at INTEGER NOT NULL
        );",
    )
}

/// R1.7 (T#14): the usage table used to store Clipboard:<text>,
/// Snippet:<title> and Calculator:<expr = result> identities in plaintext.
/// Drop those legacy rows; new ones are keyed HMACs.
fn migrate_7_to_8(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM usage WHERE lower(identity) LIKE 'clipboard:%'
            OR lower(identity) LIKE 'snippet:%'
            OR lower(identity) LIKE 'calculator:%'",
        [],
    )?;
    Ok(())
}

/// R3.7: a critical notification keeps its red marker across restarts.
fn migrate_8_to_9(conn: &Connection) -> Result<()> {
    conn.execute_batch("ALTER TABLE notifications ADD COLUMN urgency INTEGER NOT NULL DEFAULT 0;")
}

/// R4.2: a full rebuild of the file index spans several transactions, and
/// [`FILES_COMPLETE_KEY`] marks the table as whole. Older versions wrote it
/// in one transaction, so a non-empty table from them is complete.
fn migrate_9_to_10(conn: &Connection) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO meta (key, value)
         SELECT ?1, X'31' WHERE EXISTS (SELECT 1 FROM files)",
        params![FILES_COMPLETE_KEY],
    )?;
    Ok(())
}

/// P2-2: what the user typed (shell commands, questions, texts to translate or
/// search for) was kept in `usage` in plaintext. New rows are keyed HMACs.
fn migrate_10_to_11(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM usage WHERE lower(identity) LIKE 'shell:%'
            OR lower(identity) LIKE 'ai:%'
            OR lower(identity) LIKE 'translate:%'
            OR lower(identity) LIKE 'web search:%'",
        [],
    )?;
    Ok(())
}

/// Whether a `category:title` identity from an old version holds private text.
fn is_private_legacy_identity(identity: &str) -> bool {
    identity.split_once(':').is_some_and(|(category, _)| {
        super::crypto::PRIVATE_USAGE_CATEGORIES
            .iter()
            .any(|private| private.eq_ignore_ascii_case(category))
    })
}

fn meta_get(conn: &Connection, key: &str) -> Option<Vec<u8>> {
    meta_read(conn, key).ok().flatten()
}

/// [`meta_get`] that tells "not there" from "could not be read".
fn meta_read(conn: &Connection, key: &str) -> Result<Option<Vec<u8>>> {
    conn.query_row(
        "SELECT value FROM meta WHERE key = ?1",
        params![key],
        |row| row.get(0),
    )
    .optional()
}

fn meta_set(conn: &Connection, key: &str, value: &[u8]) -> Result<()> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = ?2",
        params![key, value],
    )?;
    Ok(())
}

const LEGACY_MIGRATED_KEY: &str = "legacy_migrated";

/// R1.11: the key store could not answer (locked or unreachable keyring,
/// I/O), as opposed to the key being lost or wrong. A retryable failure
/// must not be treated as an empty or lost history.
pub fn error_is_key_unavailable(error: &rusqlite::Error) -> bool {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(current) = source {
        if let Some(key_error) = current.downcast_ref::<super::db_key::KeyError>() {
            return matches!(key_error, super::db_key::KeyError::Unavailable(_));
        }
        source = current.source();
    }
    false
}

fn key_error(error: super::db_key::KeyError) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn seal_error(error: std::io::Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn open_error(error: super::crypto::CryptoError) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(error.to_string().into())
}

fn seal_plaintext_rows(conn: &Connection, cipher: &Cipher) -> Result<()> {
    let clipboard: Vec<(i64, String)> = conn
        .prepare("SELECT id, text FROM clipboard WHERE typeof(text) = 'text'")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_>>()?;
    let snippets: Vec<(i64, [String; 4])> = conn
        .prepare(
            "SELECT id, title, prefix, content, tags FROM snippets WHERE typeof(content) = 'text'",
        )?
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                [row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?],
            ))
        })?
        .collect::<Result<_>>()?;
    if clipboard.is_empty() && snippets.is_empty() {
        return Ok(());
    }
    for (id, text) in &clipboard {
        conn.execute(
            "UPDATE clipboard SET text = ?1, text_hash = ?2 WHERE id = ?3",
            params![
                cipher.seal(text.as_bytes()).map_err(seal_error)?,
                cipher.fingerprint(text.as_bytes()),
                id
            ],
        )?;
    }
    for (id, fields) in &snippets {
        let sealed = fields
            .iter()
            .map(|field| cipher.seal(field.as_bytes()).map_err(seal_error))
            .collect::<Result<Vec<_>>>()?;
        conn.execute(
            "UPDATE snippets SET title = ?1, prefix = ?2, content = ?3, tags = ?4 WHERE id = ?5",
            params![sealed[0], sealed[1], sealed[2], sealed[3], id],
        )?;
    }
    // The plaintext versions are gone from the pages (secure_delete); also
    // drop them from the WAL.
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    Ok(())
}
/// A connection plus the database's cipher; seals rows still stored in
/// plaintext (written before Q6.3, or by a legacy import) on the way.
#[cfg(test)]
fn open_keyed(config_dir: &Path) -> Result<(Connection, Arc<Cipher>)> {
    let mut conn = open(config_dir)?;
    let cipher = keyed_cipher(&mut conn, config_dir)?;
    seal_plaintext_rows(&conn, &cipher)?;
    Ok((conn, cipher))
}

fn keyed_cipher(conn: &mut Connection, config_dir: &Path) -> Result<Arc<Cipher>> {
    // An error must not pass for "no key was set up yet": that would create a
    // second key over encrypted rows.
    let stored_check = meta_read(conn, "key_check")?;
    let stored_store = meta_read(conn, "key_store")?
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .and_then(|label| super::db_key::KeyStore::from_label(label.trim()));
    let conn_ref: &Connection = conn;
    super::db_key::cipher_for(config_dir, stored_check, stored_store, |check, store| {
        meta_set(conn_ref, "key_check", check)
            .and_then(|()| meta_set(conn_ref, "key_store", store.label().as_bytes()))
            .map_err(std::io::Error::other)
    })
    .map_err(key_error)
}

/// The database lives behind one long-lived connection on a dedicated worker
/// thread (R4.2). Every public function sends a job to the worker for its
/// config_dir and waits for the reply, so pragmas, chmod, the schema check,
/// keyring lookups and all SQLite/fsync work happen off the calling (main)
/// thread; the connection itself is opened once per config_dir.
struct Store {
    config_dir: PathBuf,
    conn: Option<Connection>,
    /// (device, inode) of the database file `conn` was opened on.
    opened_file: Option<(u64, u64)>,
    sealed: bool,
}

fn file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

impl Store {
    fn new(config_dir: &Path) -> Self {
        Self {
            config_dir: config_dir.to_path_buf(),
            conn: None,
            opened_file: None,
            sealed: false,
        }
    }

    fn db_path(&self) -> PathBuf {
        self.config_dir.join(DB_FILE)
    }

    /// Close the connection; the next job opens whatever is on disk then.
    fn reset(&mut self) {
        self.conn = None;
        self.opened_file = None;
        self.sealed = false;
        // The next connection may be another database with another key.
        forget_usage_cipher(&self.config_dir);
    }

    fn connection(&mut self) -> Result<&mut Connection> {
        if self.conn.is_none() {
            let conn = open(&self.config_dir)?;
            self.opened_file = file_identity(&self.db_path());
            self.conn = Some(conn);
        }
        Ok(self.conn.as_mut().expect("connection was just opened"))
    }

    fn keyed(&mut self) -> Result<(&mut Connection, Arc<Cipher>)> {
        let config_dir = self.config_dir.clone();
        let already_sealed = self.sealed;
        self.connection()?;
        let conn = self.conn.as_mut().expect("connection was just opened");
        let cipher = keyed_cipher(conn, &config_dir)?;
        publish_usage_cipher(&config_dir, &cipher);
        if !already_sealed {
            seal_plaintext_rows(conn, &cipher)?;
            self.sealed = true;
        }
        Ok((conn, cipher))
    }

    /// A CLI import (another process) renames the config dir under a running
    /// daemon; the open connection would follow the inode into
    /// `.zeshicast-backup-*` and keep writing there. Checked before every job:
    /// a database path that now names another file (or none) is reopened,
    /// with its own key.
    fn follow_moved_database(&mut self) {
        if self.conn.is_none() {
            return;
        }
        let current = file_identity(&self.db_path());
        if current.is_some() && current == self.opened_file {
            return;
        }
        log::info!(
            "{} was replaced on disk; reopening it",
            self.db_path().display()
        );
        self.reset();
        super::db_key::forget(&self.config_dir);
    }
}

/// The worker could not answer: the job panicked, or the thread is gone or
/// could not be started. Callers get it like any other storage error instead
/// of a panic inside a GTK callback.
#[derive(Debug)]
struct WorkerError(String);

impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "storage worker: {}", self.0)
    }
}

impl std::error::Error for WorkerError {}

fn worker_error(reason: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(WorkerError(reason.into())))
}

type Job = Box<dyn FnOnce(&mut Store) + Send>;

thread_local! {
    static ON_STORAGE_WORKER: Cell<bool> = const { Cell::new(false) };
}

fn on_storage_worker() -> bool {
    ON_STORAGE_WORKER.with(Cell::get)
}

fn workers() -> &'static Mutex<HashMap<PathBuf, mpsc::Sender<Job>>> {
    static WORKERS: OnceLock<Mutex<HashMap<PathBuf, mpsc::Sender<Job>>>> = OnceLock::new();
    WORKERS.get_or_init(Default::default)
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("a non-text panic")
}

fn spawn_worker(config_dir: &Path) -> std::io::Result<mpsc::Sender<Job>> {
    let (tx, rx) = mpsc::channel::<Job>();
    let dir = config_dir.to_path_buf();
    std::thread::Builder::new()
        .name("zeshicast-storage".to_string())
        .spawn(move || {
            ON_STORAGE_WORKER.with(|flag| flag.set(true));
            let mut store = Store::new(&dir);
            while let Ok(job) = rx.recv() {
                store.follow_moved_database();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    job(&mut store);
                }));
                if let Err(payload) = outcome {
                    log::error!(
                        "a storage job for {} panicked: {}",
                        dir.display(),
                        panic_message(payload.as_ref())
                    );
                    // Whatever it left half-done must not leak into the next job.
                    store.reset();
                }
            }
        })?;
    Ok(tx)
}

fn worker_for(config_dir: &Path) -> Result<mpsc::Sender<Job>> {
    let mut map = workers()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if let Some(sender) = map.get(config_dir) {
        return Ok(sender.clone());
    }
    let sender = spawn_worker(config_dir)
        .map_err(|error| worker_error(format!("could not start a thread: {error}")))?;
    map.insert(config_dir.to_path_buf(), sender.clone());
    Ok(sender)
}

/// Run `job` on the worker for config_dir and wait for its result. A job that
/// panics, or a worker that cannot be started, comes back as an error.
fn run_job<T: Send + 'static>(
    config_dir: &Path,
    job: impl FnOnce(&mut Store) -> Result<T> + Send + 'static,
) -> Result<T> {
    // A job that calls storage would wait for itself on its own worker.
    let reentrant = on_storage_worker();
    debug_assert!(!reentrant, "storage was called from inside a storage job");
    if reentrant {
        return Err(worker_error("called from inside a storage job"));
    }
    let (reply_tx, reply_rx) = mpsc::channel();
    send_job(
        config_dir,
        Box::new(move |store: &mut Store| {
            // The caller only stops listening when it is gone itself.
            let _ = reply_tx.send(job(store));
        }),
    )?;
    // A panicking job drops reply_tx without answering.
    reply_rx
        .recv()
        .unwrap_or_else(|_| Err(worker_error("the request failed; see the log")))
}

/// Queue `job` on the worker for config_dir and return at once (R4.2): for a
/// write whose effect the caller already applied to its in-memory state, so
/// the GTK main thread never waits on SQLite, fsync or the keyring. Jobs run
/// in the order they were queued, so a later [`run_job`] read for the same
/// config_dir sees this write. A failure is logged on the worker, naming
/// `what`; only a worker that cannot be started comes back here.
fn submit(
    config_dir: &Path,
    what: &'static str,
    job: impl FnOnce(&mut Store) -> Result<()> + Send + 'static,
) -> Result<()> {
    let dir = config_dir.to_path_buf();
    send_job(
        config_dir,
        Box::new(move |store: &mut Store| {
            if let Err(error) = job(store) {
                log::warn!("could not {what} in {}: {error}", dir.display());
            }
        }),
    )
}

/// Hand `work` to the worker for config_dir, starting a fresh worker once if
/// the old thread is gone.
fn send_job(config_dir: &Path, mut work: Job) -> Result<()> {
    for _ in 0..2 {
        let sender = worker_for(config_dir)?;
        match sender.send(work) {
            Ok(()) => return Ok(()),
            Err(mpsc::SendError(returned)) => {
                // The worker thread is gone: forget it and try a fresh one.
                workers()
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .remove(config_dir);
                work = returned;
            }
        }
    }
    Err(worker_error("the worker thread is not running"))
}

const INVALIDATE_WAIT: Duration = Duration::from_secs(5);

/// Drop the worker connection and cached key for config_dir, so the next call
/// opens whatever is on disk now (used after an import swaps the config dir).
pub(crate) fn invalidate_connection(config_dir: &Path) {
    let sender = workers()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(config_dir);
    if let Some(sender) = sender
        && !close_connection(&sender, INVALIDATE_WAIT)
    {
        log::warn!(
            "the storage worker for {} did not close its database within {}s; \
             it may still write to the old file",
            config_dir.display(),
            INVALIDATE_WAIT.as_secs()
        );
    }
    forget_usage_cipher(config_dir);
    super::db_key::forget(config_dir);
}

/// Ask a worker to close its connection; `false` when it did not confirm
/// within `wait` (busy with a long job, or stuck).
fn close_connection(sender: &mpsc::Sender<Job>, wait: Duration) -> bool {
    let (done_tx, done_rx) = mpsc::channel();
    let sent = sender.send(Box::new(move |store: &mut Store| {
        store.reset();
        let _ = done_tx.send(());
    }));
    // A worker that is already gone holds no connection.
    sent.is_err() || done_rx.recv_timeout(wait).is_ok()
}

/// Wait up to `wait` until every job queued for config_dir so far has run:
/// the queue is FIFO, so a no-op marker that runs means the writes queued
/// before it landed. Called at app shutdown, since queued history writes
/// (R4.2) would otherwise die with the process. `false` when the worker did
/// not get there in time (busy, or stuck on the keyring).
pub fn flush(config_dir: &Path, wait: Duration) -> bool {
    if on_storage_worker() {
        // The marker would queue behind the job that is waiting for it.
        return false;
    }
    let sender = workers()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(config_dir)
        .cloned();
    // No worker yet means nothing was ever queued.
    let Some(sender) = sender else { return true };
    let (done_tx, done_rx) = mpsc::channel();
    let sent = sender.send(Box::new(move |_: &mut Store| {
        let _ = done_tx.send(());
    }));
    // A worker that is gone has nothing left to run.
    sent.is_err() || done_rx.recv_timeout(wait).is_ok()
}

/// [`flush`] every config dir that has a worker, sharing one `wait` budget.
/// Returns whether all of them finished in time.
pub fn flush_all(wait: Duration) -> bool {
    let dirs: Vec<PathBuf> = workers()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .keys()
        .cloned()
        .collect();
    let deadline = std::time::Instant::now() + wait;
    let mut all = true;
    for dir in dirs {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if !flush(&dir, left) {
            log::warn!(
                "queued storage writes for {} did not finish within {}s; they may be lost",
                dir.display(),
                wait.as_secs()
            );
            all = false;
        }
    }
    all
}

// ── Main-thread view of the worker (R4.2) ────────────────────────────────────

fn usage_ciphers() -> &'static Mutex<HashMap<PathBuf, Arc<Cipher>>> {
    static CIPHERS: OnceLock<Mutex<HashMap<PathBuf, Arc<Cipher>>>> = OnceLock::new();
    CIPHERS.get_or_init(Default::default)
}

/// The key `usage` identities of clipboard, snippet and calculator rows are
/// made with, as last found by the storage worker. A map lookup only: it
/// never reads the key file or asks the keyring, so the GTK main thread can
/// call it per result row. `None` until a keyed job (the history load at
/// start) or a usage write found the key.
pub(crate) fn usage_cipher(config_dir: &Path) -> Option<Arc<Cipher>> {
    usage_ciphers()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .get(config_dir)
        .cloned()
}

fn publish_usage_cipher(config_dir: &Path, cipher: &Arc<Cipher>) {
    usage_ciphers()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(config_dir.to_path_buf(), Arc::clone(cipher));
}

fn forget_usage_cipher(config_dir: &Path) {
    usage_ciphers()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .remove(config_dir);
}

fn queued_dirs() -> &'static Mutex<std::collections::HashSet<PathBuf>> {
    static DIRS: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> = OnceLock::new();
    DIRS.get_or_init(Default::default)
}

/// From now on, history writes for config_dir (clipboard copies, `usage`
/// rows) are queued to the worker instead of waited for (R4.2). The GUI
/// (daemon or not) turns this on for its config dir and [`flush`]es at
/// shutdown; the CLI and tests leave it off, since a short-lived process
/// with no shutdown hook could exit before a queued write lands.
#[cfg(any(feature = "gui", test))]
pub(crate) fn queue_history_writes(config_dir: &Path) {
    queued_dirs()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(config_dir.to_path_buf());
}

/// Whether [`queue_history_writes`] was turned on for config_dir.
pub(crate) fn history_writes_queued(config_dir: &Path) -> bool {
    queued_dirs()
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .contains(config_dir)
}

pub fn legacy_migrated(config_dir: &Path) -> bool {
    run_job(config_dir, |store| {
        let conn = store.connection()?;
        Ok(meta_get(conn, LEGACY_MIGRATED_KEY).is_some())
    })
    .unwrap_or(false)
}

pub fn mark_legacy_migrated(config_dir: &Path) -> Result<()> {
    run_job(config_dir, |store| {
        let conn = store.connection()?;
        meta_set(conn, LEGACY_MIGRATED_KEY, b"1")?;
        // synchronous=NORMAL leaves the last WAL commits unsynced; once this
        // is recorded the legacy text files are no longer read, so the rows
        // migrated from them must survive an OS crash too.
        conn.execute_batch("PRAGMA wal_checkpoint(FULL);")
    })
}

/// Delete the encrypted data and its key, so the next start sets up a new
/// one: the way out when the key is lost (--reset-encrypted-data).
pub fn reset_encrypted_data(config_dir: &Path) -> Result<()> {
    run_job(config_dir, |store| {
        {
            let conn = store.connection()?;
            conn.execute_batch(
                "DELETE FROM clipboard;
                 DELETE FROM snippets;
                 DELETE FROM notifications;
                 DELETE FROM meta WHERE key IN ('key_check', 'key_store');
                 PRAGMA wal_checkpoint(TRUNCATE);",
            )?;
        }
        store.reset();
        super::db_key::delete_key(&store.config_dir);
        Ok(())
    })
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
// ── Clipboard ────────────────────────────────────────────────────────────────

/// Newest first. Fails when the key is missing or wrong (the database's
/// check value does not open). R4.2: ties on added_at break by id, and a
/// single row that cannot be read or decrypted is skipped with a warning
/// instead of failing the whole history.
pub fn clipboard_load_with_limit(config_dir: &Path, limit: usize) -> Result<Vec<(String, i64)>> {
    run_job(config_dir, move |store| {
        let (conn, cipher) = store.keyed()?;
        let mut stmt = conn.prepare(
            "SELECT id, text, added_at FROM clipboard ORDER BY added_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut loaded = Vec::new();
        for row in rows {
            let (id, sealed, added_at) = match row {
                Ok(row) => row,
                Err(error) => {
                    log::warn!("skipping unreadable clipboard row: {error}");
                    continue;
                }
            };
            match cipher.open_text(&sealed) {
                Ok(text) => loaded.push((text, added_at)),
                Err(error) => log::warn!("skipping unreadable clipboard row {id}: {error}"),
            }
        }
        Ok(loaded)
    })
}

#[cfg(test)]
pub fn clipboard_insert_with_limit(config_dir: &Path, text: &str, limit: usize) -> Result<()> {
    clipboard_insert_entry(config_dir, text, None, limit)
}

/// Insert (or move to the top) text, with its original format when it
/// had one; a later copy of the same text replaces the format.
pub fn clipboard_insert_entry(
    config_dir: &Path,
    text: &str,
    extra: Option<(&str, &[u8])>,
    limit: usize,
) -> Result<()> {
    run_job(config_dir, clipboard_insert_job(text, extra, limit))
}

/// [`clipboard_insert_entry`] without waiting for it (R4.2): for a copy the
/// caller already shows in its in-memory history.
pub(crate) fn clipboard_insert_entry_in_background(
    config_dir: &Path,
    text: &str,
    extra: Option<(&str, &[u8])>,
    limit: usize,
) -> Result<()> {
    submit(
        config_dir,
        "save the clipboard entry",
        clipboard_insert_job(text, extra, limit),
    )
}

fn clipboard_insert_job(
    text: &str,
    extra: Option<(&str, &[u8])>,
    limit: usize,
) -> impl FnOnce(&mut Store) -> Result<()> + Send + 'static {
    let input = ClipboardInsert {
        text: text.to_string(),
        extra: extra.map(|(mime, data)| (mime.to_string(), data.to_vec())),
        limit,
    };
    move |store: &mut Store| {
        let (conn, cipher) = store.keyed()?;
        let extra_sealed = match &input.extra {
            Some((_, data)) => Some(cipher.seal(data).map_err(seal_error)?),
            None => None,
        };
        // R4.2: REPLACE deletes the earlier copy and inserts a new row, so a
        // re-copied text gets a new (AUTOINCREMENT, ever larger) id and sorts
        // first even within the same second; an upsert kept its old id.
        conn.execute(
            "INSERT OR REPLACE INTO clipboard (text, text_hash, added_at, extra_mime, extra)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                cipher.seal(input.text.as_bytes()).map_err(seal_error)?,
                cipher.fingerprint(input.text.as_bytes()),
                now(),
                input.extra.as_ref().map(|(mime, _)| mime.as_str()),
                extra_sealed
            ],
        )?;
        // Keep the table bounded — only the newest entries are ever loaded
        // (LIMIT 100), so prune the rest to stop the db growing without bound.
        conn.execute(
            "DELETE FROM clipboard WHERE id NOT IN (
                SELECT id FROM clipboard ORDER BY added_at DESC, id DESC LIMIT ?1
            )",
            params![input.limit as i64],
        )?;
        Ok(())
    }
}

struct ClipboardInsert {
    text: String,
    extra: Option<(String, Vec<u8>)>,
    limit: usize,
}

pub fn clipboard_prune(config_dir: &Path, limit: usize) -> Result<()> {
    run_job(config_dir, move |store| {
        let conn = store.connection()?;
        conn.execute(
            "DELETE FROM clipboard WHERE id NOT IN (
                SELECT id FROM clipboard ORDER BY added_at DESC, id DESC LIMIT ?1
            )",
            params![limit as i64],
        )?;
        Ok(())
    })
}

/// The original format stored with text: (mime, bytes).
pub fn clipboard_extra(config_dir: &Path, text: &str) -> Result<Option<(String, Vec<u8>)>> {
    let text = text.to_string();
    run_job(config_dir, move |store| {
        let (conn, cipher) = store.keyed()?;
        let row: Option<(Option<String>, Option<Vec<u8>>)> = conn
            .query_row(
                "SELECT extra_mime, extra FROM clipboard WHERE text_hash = ?1",
                params![cipher.fingerprint(text.as_bytes())],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok();
        match row {
            Some((Some(mime), Some(sealed))) => {
                Ok(Some((mime, cipher.open(&sealed).map_err(open_error)?)))
            }
            _ => Ok(None),
        }
    })
}

pub fn clipboard_delete(config_dir: &Path, text: &str) -> Result<()> {
    let text = text.to_string();
    run_job(config_dir, move |store| {
        let (conn, cipher) = store.keyed()?;
        conn.execute(
            "DELETE FROM clipboard WHERE text_hash = ?1",
            params![cipher.fingerprint(text.as_bytes())],
        )?;
        if let Some(identity) = super::crypto::usage_identity("Clipboard", &text, Some(&cipher)) {
            conn.execute("DELETE FROM usage WHERE identity = ?1", params![identity])?;
        }
        Ok(())
    })
}

pub fn clipboard_clear(config_dir: &Path) -> Result<()> {
    run_job(config_dir, |store| {
        let conn = store.connection()?;
        conn.execute("DELETE FROM clipboard", [])?;
        conn.execute(
            "DELETE FROM usage WHERE lower(identity) LIKE 'clipboard:%' OR lower(identity) = 'clipboard'",
            [],
        )?;
        Ok(())
    })
}

pub fn clipboard_has_data(config_dir: &Path) -> bool {
    run_job(config_dir, |store| {
        store
            .connection()?
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|n| n > 0)
    })
    .unwrap_or(false)
}
// ── Usage (recent + frequency) ───────────────────────────────────────────────

/// How many usage rows are kept; older ones are dropped (LRU).
const MAX_USAGE_ROWS: i64 = 5000;

/// Waits for the write; the app queues it instead (R4.2).
#[cfg(test)]
pub fn usage_record(config_dir: &Path, identity: &str) -> Result<()> {
    let identity = identity.to_string();
    run_job(config_dir, move |store| {
        write_usage(store.connection()?, &identity)
    })
}

fn write_usage(conn: &Connection, identity: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO usage (identity, last_used, count) VALUES (?1, ?2, 1)
         ON CONFLICT(identity) DO UPDATE SET last_used = ?2, count = count + 1",
        params![identity, now()],
    )?;
    conn.execute(
        "DELETE FROM usage WHERE identity NOT IN (
            SELECT identity FROM usage ORDER BY last_used DESC LIMIT ?1
        )",
        params![MAX_USAGE_ROWS],
    )?;
    Ok(())
}

/// One use of an action, for the `usage` table (R4.2). `identity` is set when
/// the caller could name the row without I/O; otherwise the worker derives
/// it from category and value with the key, looked up there (R1.7), and
/// falls back to `fallback`, the plain `category:title`.
#[derive(Debug, Clone)]
pub(crate) struct UsageEvent {
    pub identity: Option<String>,
    pub category: String,
    pub value: String,
    pub fallback: String,
}

/// Record `event` and return the identity it was stored under.
pub(crate) fn usage_record_event(config_dir: &Path, event: UsageEvent) -> Result<String> {
    run_job(
        config_dir,
        usage_event_job(event, super::db_key::existing_cipher),
    )
}

/// [`usage_record_event`] without waiting for it (R4.2).
pub(crate) fn usage_record_event_in_background(config_dir: &Path, event: UsageEvent) -> Result<()> {
    usage_record_event_in_background_with(config_dir, event, super::db_key::existing_cipher)
}

/// `find_cipher` is [`super::db_key::existing_cipher`] outside tests; it
/// runs on the worker, never on the calling thread.
fn usage_record_event_in_background_with(
    config_dir: &Path,
    event: UsageEvent,
    find_cipher: impl FnOnce(&Path, Option<Vec<u8>>) -> Option<Arc<Cipher>> + Send + 'static,
) -> Result<()> {
    let job = usage_event_job(event, find_cipher);
    submit(config_dir, "record the recent action", move |store| {
        job(store).map(drop)
    })
}

fn usage_event_job(
    event: UsageEvent,
    find_cipher: impl FnOnce(&Path, Option<Vec<u8>>) -> Option<Arc<Cipher>> + Send + 'static,
) -> impl FnOnce(&mut Store) -> Result<String> + Send + 'static {
    move |store: &mut Store| {
        let identity = match event.identity {
            Some(identity) => identity,
            None => {
                // Never mints a key: a usage row alone is no reason to (R1.7).
                let mut cipher = usage_cipher(&store.config_dir);
                if cipher.is_none() {
                    let check = meta_read(store.connection()?, "key_check")?;
                    cipher = find_cipher(&store.config_dir, check);
                    if let Some(cipher) = &cipher {
                        publish_usage_cipher(&store.config_dir, cipher);
                    }
                }
                super::crypto::usage_identity(&event.category, &event.value, cipher.as_deref())
                    .unwrap_or(event.fallback)
            }
        };
        write_usage(store.connection()?, &identity)?;
        Ok(identity)
    }
}

pub fn usage_recent(config_dir: &Path, limit: usize) -> Vec<String> {
    run_job(config_dir, move |store| {
        let conn = store.connection()?;
        let mut stmt =
            conn.prepare("SELECT identity FROM usage ORDER BY last_used DESC LIMIT ?1")?;
        let recent = stmt
            .query_map(params![limit as i64], |row| row.get(0))?
            .flatten()
            .collect();
        Ok(recent)
    })
    .unwrap_or_default()
}

pub fn usage_frequencies(config_dir: &Path) -> HashMap<String, u32> {
    run_job(config_dir, |store| {
        let conn = store.connection()?;
        let mut stmt = conn.prepare("SELECT identity, count FROM usage")?;
        let frequencies = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
            })?
            .flatten()
            .collect();
        Ok(frequencies)
    })
    .unwrap_or_default()
}

pub fn usage_has_data(config_dir: &Path) -> bool {
    run_job(config_dir, |store| {
        store
            .connection()?
            .query_row("SELECT COUNT(*) FROM usage", [], |row| row.get::<_, i64>(0))
            .map(|n| n > 0)
    })
    .unwrap_or(false)
}

// ── Extension audit log (Q5.4) ───────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRow {
    pub extension: String,
    pub capability: String,
    pub detail: String,
    pub outcome: String,
    pub at: i64,
}

/// Append one row and keep only the newest limit. The log is written
/// whatever the private mode says: it is a security record, not history.
pub fn audit_insert(
    config_dir: &Path,
    extension: &str,
    capability: &str,
    detail: &str,
    outcome: &str,
    limit: usize,
) -> Result<()> {
    let row = (
        extension.to_string(),
        capability.to_string(),
        detail.to_string(),
        outcome.to_string(),
    );
    run_job(config_dir, move |store| {
        let conn = store.connection()?;
        conn.execute(
            "INSERT INTO extension_audit (extension, capability, detail, outcome, at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![row.0, row.1, row.2, row.3, now()],
        )?;
        conn.execute(
            "DELETE FROM extension_audit WHERE id NOT IN (
                SELECT id FROM extension_audit ORDER BY id DESC LIMIT ?1
            )",
            params![limit as i64],
        )?;
        Ok(())
    })
}

/// Newest first; extension = None reads every extension's rows.
pub fn audit_recent(config_dir: &Path, extension: Option<&str>, limit: usize) -> Vec<AuditRow> {
    let extension = extension.map(str::to_string);
    run_job(config_dir, move |store| {
        let conn = store.connection()?;
        let mut stmt = conn.prepare(
            "SELECT extension, capability, detail, outcome, at FROM extension_audit
             WHERE ?1 IS NULL OR extension = ?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![extension, limit as i64], |row| {
                Ok(AuditRow {
                    extension: row.get(0)?,
                    capability: row.get(1)?,
                    detail: row.get(2)?,
                    outcome: row.get(3)?,
                    at: row.get(4)?,
                })
            })?
            .flatten()
            .collect();
        Ok(rows)
    })
    .unwrap_or_default()
}

// ── File index (Q6.1) ────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub path: std::path::PathBuf,
    pub is_dir: bool,
    pub mtime: i64,
}

fn path_bytes(path: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes()
}

/// R4.2: set once the whole index is in the table; cleared while a write
/// that spans several transactions is under way.
const FILES_COMPLETE_KEY: &str = "files_complete";

/// The stored index; empty when it is not known to be complete (an
/// interrupted rebuild), so the caller walks the disk again.
pub fn files_load(config_dir: &Path) -> Vec<FileRow> {
    use std::os::unix::ffi::OsStringExt;
    run_job(config_dir, |store| {
        let conn = store.connection()?;
        if meta_get(conn, FILES_COMPLETE_KEY).is_none() {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare("SELECT path, is_dir, mtime FROM files")?;
        let rows = stmt
            .query_map([], |row| {
                Ok(FileRow {
                    path: std::ffi::OsString::from_vec(row.get::<_, Vec<u8>>(0)?).into(),
                    is_dir: row.get(1)?,
                    mtime: row.get(2)?,
                })
            })?
            .flatten()
            .collect();
        Ok(rows)
    })
    .unwrap_or_default()
}

/// Apply rows and removals; replace empties the table first (a full
/// rebuild). R4.2: written in FILE_WRITE_BATCH-row transactions, one worker
/// job each, so clipboard and notification jobs get their turn during a long
/// rebuild. The table counts as complete again only when the last chunk
/// commits: a crash in between makes the next start rebuild it.
pub fn files_apply(
    config_dir: &Path,
    rows: &[FileRow],
    removed: &[std::path::PathBuf],
    replace: bool,
) -> Result<()> {
    files_apply_paced(config_dir, rows, removed, replace, |_| {
        ControlFlow::Continue(())
    })
}

/// `between` runs on the calling thread after every chunk but the last;
/// tests use it to run other jobs in between and to stop as a crash would.
fn files_apply_paced(
    config_dir: &Path,
    rows: &[FileRow],
    removed: &[std::path::PathBuf],
    replace: bool,
    mut between: impl FnMut(usize) -> ControlFlow<()>,
) -> Result<()> {
    let chunks: Vec<&[FileRow]> = if rows.is_empty() {
        vec![&[]]
    } else {
        rows.chunks(FILE_WRITE_BATCH).collect()
    };
    let last = chunks.len() - 1;
    let mut complete = false;
    for (index, chunk) in chunks.into_iter().enumerate() {
        let step = ChunkStep {
            first: index == 0,
            last: index == last,
            replace,
            complete,
        };
        let chunk = chunk.to_vec();
        let removed = if step.first {
            removed.to_vec()
        } else {
            Vec::new()
        };
        complete = run_job(config_dir, move |store| {
            write_file_chunk(store.connection()?, &chunk, &removed, step)
        })?;
        if !step.last && between(index).is_break() {
            break;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct ChunkStep {
    first: bool,
    last: bool,
    replace: bool,
    /// Whether the table is complete once the whole write lands (carried
    /// from the first chunk to the others).
    complete: bool,
}

/// One chunk in one transaction. Returns whether the table is complete once
/// the whole write lands: always after a rebuild, after an incremental write
/// only when it was complete before.
fn write_file_chunk(
    conn: &Connection,
    rows: &[FileRow],
    removed: &[std::path::PathBuf],
    step: ChunkStep,
) -> Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let mut complete = step.complete;
    if step.first {
        complete = step.replace || meta_get(&tx, FILES_COMPLETE_KEY).is_some();
        tx.execute(
            "DELETE FROM meta WHERE key = ?1",
            params![FILES_COMPLETE_KEY],
        )?;
        if step.replace {
            tx.execute("DELETE FROM files", [])?;
        }
    }
    apply_file_rows(&tx, rows, removed)?;
    if step.last && complete {
        meta_set(&tx, FILES_COMPLETE_KEY, b"1")?;
    }
    tx.commit()?;
    Ok(complete)
}

fn apply_file_rows(
    tx: &rusqlite::Transaction<'_>,
    rows: &[FileRow],
    removed: &[std::path::PathBuf],
) -> Result<()> {
    {
        let mut delete = tx.prepare("DELETE FROM files WHERE path = ?1")?;
        for path in removed {
            delete.execute(params![path_bytes(path)])?;
        }
        let mut upsert = tx.prepare(
            "INSERT INTO files (path, name_lower, is_dir, mtime) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET is_dir = ?3, mtime = ?4",
        )?;
        for row in rows {
            let name_lower = row
                .path
                .file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            upsert.execute(params![
                path_bytes(&row.path),
                name_lower,
                row.is_dir,
                row.mtime
            ])?;
        }
    }
    Ok(())
}
// ── Notification history (Q6.5) ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationRow {
    pub id: u32,
    pub app_name: String,
    pub summary: String,
    /// None when it arrived in private mode.
    pub body: Option<String>,
    pub received_at: u64,
    /// A critical notification: kept out of DND and marked in the UI.
    pub critical: bool,
}

/// Store (or replace, by id) one notification and keep the newest limit.
/// Waits for the write; the app queues it instead (R4.2).
#[cfg(test)]
pub fn notification_save(config_dir: &Path, row: &NotificationRow, limit: usize) -> Result<()> {
    run_job(config_dir, notification_save_job(row, limit))
}

/// [`notification_save`] without waiting for it (R4.2): the notification
/// server already holds the row in memory.
pub(crate) fn notification_save_in_background(
    config_dir: &Path,
    row: &NotificationRow,
    limit: usize,
) -> Result<()> {
    submit(
        config_dir,
        "save the notification",
        notification_save_job(row, limit),
    )
}

fn notification_save_job(
    row: &NotificationRow,
    limit: usize,
) -> impl FnOnce(&mut Store) -> Result<()> + Send + 'static {
    let row = row.clone();
    move |store: &mut Store| {
        let (conn, cipher) = store.keyed()?;
        let body = match &row.body {
            Some(body) => Some(cipher.seal(body.as_bytes()).map_err(seal_error)?),
            None => None,
        };
        conn.execute(
            "INSERT OR REPLACE INTO notifications (id, app_name, summary, body, received_at, urgency)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                row.id,
                row.app_name,
                cipher.seal(row.summary.as_bytes()).map_err(seal_error)?,
                body,
                row.received_at as i64,
                i64::from(row.critical)
            ],
        )?;
        conn.execute(
            "DELETE FROM notifications WHERE id NOT IN (
                SELECT id FROM notifications ORDER BY received_at DESC, id DESC LIMIT ?1
            )",
            params![limit as i64],
        )?;
        Ok(())
    }
}

/// Newest first. Fails when the key is missing or wrong. R4.2: a row that
/// cannot be decrypted with the key is skipped with a warning instead of
/// failing the whole history.
pub fn notifications_load(config_dir: &Path, limit: usize) -> Result<Vec<NotificationRow>> {
    run_job(config_dir, move |store| {
        let (conn, cipher) = store.keyed()?;
        let mut stmt = conn.prepare(
            "SELECT id, app_name, summary, body, received_at, urgency FROM notifications
             ORDER BY received_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, Option<Vec<u8>>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })?;
        let mut loaded = Vec::new();
        for row in rows {
            let (id, app_name, summary, body, received_at, urgency) = match row {
                Ok(row) => row,
                Err(error) => {
                    log::warn!("skipping unreadable notification row: {error}");
                    continue;
                }
            };
            let summary = match cipher.open_text(&summary) {
                Ok(text) => text,
                Err(error) => {
                    log::warn!("skipping unreadable notification row {id}: {error}");
                    continue;
                }
            };
            let body = match body.map(|body| cipher.open_text(&body)).transpose() {
                Ok(body) => body,
                Err(error) => {
                    log::warn!("skipping unreadable notification row {id}: {error}");
                    continue;
                }
            };
            loaded.push(NotificationRow {
                id,
                app_name,
                summary,
                body,
                received_at: received_at.max(0) as u64,
                critical: urgency > 0,
            });
        }
        Ok(loaded)
    })
}

/// Waits for the write; the app queues it instead (R4.2).
#[cfg(test)]
pub fn notification_delete(config_dir: &Path, id: u32) -> Result<()> {
    run_job(config_dir, notification_delete_job(id))
}

/// [`notification_delete`] without waiting for it (R4.2).
pub(crate) fn notification_delete_in_background(config_dir: &Path, id: u32) -> Result<()> {
    submit(
        config_dir,
        "delete the saved notification",
        notification_delete_job(id),
    )
}

fn notification_delete_job(id: u32) -> impl FnOnce(&mut Store) -> Result<()> + Send + 'static {
    move |store: &mut Store| {
        store
            .connection()?
            .execute("DELETE FROM notifications WHERE id = ?1", params![id])?;
        Ok(())
    }
}

/// Waits for the write; the app queues it instead (R4.2).
#[cfg(test)]
pub fn notifications_clear(config_dir: &Path) -> Result<()> {
    run_job(config_dir, notifications_clear_job)
}

/// [`notifications_clear`] without waiting for it (R4.2).
pub(crate) fn notifications_clear_in_background(config_dir: &Path) -> Result<()> {
    submit(
        config_dir,
        "clear the saved notifications",
        notifications_clear_job,
    )
}

fn notifications_clear_job(store: &mut Store) -> Result<()> {
    store
        .connection()?
        .execute("DELETE FROM notifications", [])?;
    Ok(())
}

// ── Snippets ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnippetRecord {
    pub id: i64,
    pub title: String,
    pub prefix: String,
    pub content: String,
    pub tags: Vec<String>,
}

/// Every snippet, decrypted. Fails when the key is missing or wrong.
pub fn snippets_load(config_dir: &Path) -> Result<Vec<SnippetRecord>> {
    run_job(config_dir, |store| {
        let (conn, cipher) = store.keyed()?;
        let mut stmt =
            conn.prepare("SELECT id, title, prefix, content, tags FROM snippets ORDER BY id ASC")?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    [
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, Vec<u8>>(3)?,
                        row.get::<_, Vec<u8>>(4)?,
                    ],
                ))
            })?
            .collect::<Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(id, sealed)| {
                let [title, prefix, content, tags] = sealed;
                let open = |blob: &[u8]| cipher.open_text(blob).map_err(open_error);
                let tags = open(&tags)?
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                Ok(SnippetRecord {
                    id,
                    title: open(&title)?,
                    prefix: open(&prefix)?,
                    content: open(&content)?,
                    tags,
                })
            })
            .collect()
    })
}

fn seal_snippet(
    cipher: &Cipher,
    title: &str,
    prefix: &str,
    content: &str,
    tags: &[String],
) -> Result<[Vec<u8>; 4]> {
    let seal = |text: &str| cipher.seal(text.as_bytes()).map_err(seal_error);
    Ok([
        seal(title)?,
        seal(prefix)?,
        seal(content)?,
        seal(&tags.join(", "))?,
    ])
}

pub fn snippet_insert(
    config_dir: &Path,
    title: &str,
    prefix: &str,
    content: &str,
    tags: &[String],
) -> Result<i64> {
    let input = SnippetInput {
        title: title.to_string(),
        prefix: prefix.to_string(),
        content: content.to_string(),
        tags: tags.to_vec(),
    };
    run_job(config_dir, move |store| {
        let (conn, cipher) = store.keyed()?;
        let [title, prefix, content, tags] = seal_snippet(
            &cipher,
            &input.title,
            &input.prefix,
            &input.content,
            &input.tags,
        )?;
        let ts = now();
        conn.execute(
            "INSERT INTO snippets (title, prefix, content, tags, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![title, prefix, content, tags, ts, ts],
        )?;
        Ok(conn.last_insert_rowid())
    })
}

struct SnippetInput {
    title: String,
    prefix: String,
    content: String,
    tags: Vec<String>,
}

pub fn snippet_update(
    config_dir: &Path,
    id: i64,
    title: &str,
    prefix: &str,
    content: &str,
    tags: &[String],
) -> Result<()> {
    let input = SnippetInput {
        title: title.to_string(),
        prefix: prefix.to_string(),
        content: content.to_string(),
        tags: tags.to_vec(),
    };
    run_job(config_dir, move |store| {
        let (conn, cipher) = store.keyed()?;
        let [title, prefix, content, tags] = seal_snippet(
            &cipher,
            &input.title,
            &input.prefix,
            &input.content,
            &input.tags,
        )?;
        conn.execute(
            "UPDATE snippets SET title = ?1, prefix = ?2, content = ?3, tags = ?4, updated_at = ?5 WHERE id = ?6",
            params![title, prefix, content, tags, now(), id],
        )?;
        Ok(())
    })
}

pub fn snippet_delete(config_dir: &Path, id: i64) -> Result<()> {
    run_job(config_dir, move |store| {
        store
            .connection()?
            .execute("DELETE FROM snippets WHERE id = ?1", params![id])?;
        Ok(())
    })
}

pub fn snippet_delete_by_title_and_content(
    config_dir: &Path,
    title: &str,
    content: &str,
) -> Result<()> {
    let title = title.to_string();
    let content = content.to_string();
    // Sealed values differ per row, so match after decrypting. Both reads and
    // deletes run on the same worker connection (one round trip).
    run_job(config_dir, move |store| {
        let ids: Vec<i64> = {
            let (conn, cipher) = store.keyed()?;
            let mut stmt = conn.prepare("SELECT id, title, content FROM snippets")?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>>>()?;
            let mut ids = Vec::new();
            for (id, sealed_title, sealed_content) in rows {
                let Ok(row_title) = cipher.open_text(&sealed_title) else {
                    continue;
                };
                let Ok(row_content) = cipher.open_text(&sealed_content) else {
                    continue;
                };
                if row_title == title && row_content == content {
                    ids.push(id);
                }
            }
            ids
        };
        let conn = store.connection()?;
        for id in ids {
            conn.execute("DELETE FROM snippets WHERE id = ?1", params![id])?;
        }
        Ok(())
    })
}

pub fn snippet_has_data(config_dir: &Path) -> bool {
    run_job(config_dir, |store| {
        store
            .connection()?
            .query_row("SELECT COUNT(*) FROM snippets", [], |row| {
                row.get::<_, i64>(0)
            })
            .map(|n| n > 0)
    })
    .unwrap_or(false)
}

// ── One-time migrations from text files ──────────────────────────────────────

pub fn migrate_snippets(
    config_dir: &Path,
    entries: &[(String, String, Vec<String>)],
) -> Result<()> {
    let entries = entries.to_vec();
    run_job(config_dir, move |store| {
        let conn = store.connection()?;
        let ts = now();
        for (title, content, tags) in &entries {
            conn.execute(
                "INSERT INTO snippets (title, prefix, content, tags, created_at, updated_at) VALUES (?1, '', ?2, ?3, ?4, ?5)",
                params![title, content, tags.join(", "), ts, ts],
            )?;
        }
        // Plaintext rows: the next keyed job seals them.
        store.sealed = false;
        Ok(())
    })
}

pub fn migrate_clipboard(config_dir: &Path, entries: &[String]) -> Result<()> {
    let entries = entries.to_vec();
    run_job(config_dir, move |store| {
        let conn = store.connection()?;
        let base = now();
        for (i, text) in entries.iter().enumerate() {
            let ts = base - i as i64;
            conn.execute(
                "INSERT OR IGNORE INTO clipboard (text, added_at) VALUES (?1, ?2)",
                params![text, ts],
            )?;
        }
        // Plaintext rows: the next keyed job seals them.
        store.sealed = false;
        Ok(())
    })
}

pub fn migrate_usage(
    config_dir: &Path,
    recent: &[String],
    frequencies: &HashMap<String, u32>,
) -> Result<()> {
    let recent = recent.to_vec();
    let frequencies = frequencies.clone();
    run_job(config_dir, move |store| {
        let conn = store.connection()?;
        let base = now();
        for (i, identity) in recent.iter().enumerate() {
            if is_private_legacy_identity(identity) {
                continue;
            }
            let last_used = base - i as i64;
            let count = frequencies.get(identity).copied().unwrap_or(1);
            conn.execute(
                "INSERT OR IGNORE INTO usage (identity, last_used, count) VALUES (?1, ?2, ?3)",
                params![identity, last_used, count],
            )?;
        }
        Ok(())
    })
}

#[cfg(test)]
#[path = "storage_tests.rs"]
mod tests;

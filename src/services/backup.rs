//! Config export and import: the `.tar.gz` archive of the config directory.
//!
//! This sits above `config` (TOML, paths, atomic writes) and `services` (the
//! database and its key): both are used here, neither depends on it.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::config::{EXPORT_SECRETS_PREFERENCE_KEY, load_preferences, unix_now, write_preferences};
use crate::services::db_key::{KEY_FILE, export_key};

/// The one top-level directory of an export archive.
const ARCHIVE_ROOT: &str = "zeshicast";

pub fn export_config_with_options(
    config_dir: &Path,
    dest: &Path,
    include_secrets: bool,
    include_history: bool,
) -> io::Result<()> {
    // One path for both exports: secrets only relax the preference filter,
    // never the history filter (R1.9).
    let parent = config_dir.parent().unwrap_or(config_dir);
    fs::create_dir_all(parent)?;
    let staging = staging_dir(parent, ".zeshicast-export-")?;
    // The archive's root is always `zeshicast/`: import accepts nothing else.
    let staged_config = staging.path().join(ARCHIVE_ROOT);
    fs::create_dir_all(&staged_config)?;

    copy_config_sanitized(
        config_dir,
        &staged_config,
        Path::new(""),
        include_secrets,
        include_history,
    )?;
    if include_history {
        stage_database_key(config_dir, &staged_config, include_secrets)?;
    }
    export_config_dir(&staged_config, dest)
}

/// A staging directory beside the config. Owner-only, so nothing unpacked or
/// copied into it is readable by others, whatever its own mode is at the time.
fn staging_dir(parent: &Path, prefix: &str) -> io::Result<tempfile::TempDir> {
    use std::os::unix::fs::PermissionsExt;
    tempfile::Builder::new()
        .prefix(prefix)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(parent)
}

fn export_config_dir(config_dir: &Path, dest: &Path) -> io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let dest_file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(dest)?;
    // The archive can carry the key and the history: keep it readable by the
    // owner only, even when the destination already existed (R1.9).
    fs::set_permissions(dest, fs::Permissions::from_mode(0o600))?;
    let enc = flate2::write::GzEncoder::new(dest_file, flate2::Compression::default());
    let mut builder = tar::Builder::new(enc);
    // Append the tree by hand instead of `append_dir_all`: the latter follows
    // symlinks, so a link pointing at `/etc/shadow` would be archived as its
    // target's content (M-12).
    let base = config_dir.parent().unwrap_or(Path::new("/"));
    append_tree(&mut builder, base, config_dir)?;
    // Finish the gzip stream too: left to `Drop`, a failed trailer write (a
    // full disk) was swallowed and a truncated archive reported as saved.
    builder.into_inner()?.finish()?;
    Ok(())
}

/// Archive `dir` (relative to `base`) without ever following a symlink.
fn append_tree<W: io::Write>(
    builder: &mut tar::Builder<W>,
    base: &Path,
    dir: &Path,
) -> io::Result<()> {
    let mut entries: Vec<fs::DirEntry> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        // `file_type` comes from the directory entry, so it reports a symlink
        // instead of resolving it.
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let relative = path
            .strip_prefix(base)
            .map_err(|_| io::Error::other("path outside the config directory"))?
            .to_path_buf();
        let metadata = entry.metadata()?;

        if file_type.is_dir() {
            let mut header = tar::Header::new_gnu();
            header.set_metadata(&metadata);
            builder.append_data(&mut header, &relative, io::empty())?;
            append_tree(builder, base, &path)?;
        } else if file_type.is_file() {
            let mut header = tar::Header::new_gnu();
            header.set_metadata(&metadata);
            let mut file = fs::File::open(&path)?;
            builder.append_data(&mut header, &relative, &mut file)?;
        }
    }
    Ok(())
}

/// Clipboard/usage history files, excluded from a "safe" export. The
/// database key goes with the database: without it the encrypted history
/// is unreadable (Q6.3), with it the archive is as sensitive as the history.
const HISTORY_FILES: [&str; 5] = [
    "zeshicast.db",
    "zeshicast.db-wal",
    "zeshicast.db-shm",
    "calc_history.json",
    KEY_FILE,
];

/// Plaintext history from before SQLite, kept under its own name until it is
/// imported and as `<name>.migrated` after that (P2-1).
const LEGACY_HISTORY_FILES: [&str; 4] = [
    "clipboard.txt",
    "recent.txt",
    "frequencies.txt",
    "snippets.txt",
];

fn is_legacy_history(name: &str) -> bool {
    LEGACY_HISTORY_FILES.contains(&name.strip_suffix(".migrated").unwrap_or(name))
}

/// Whether a history export made with these options holds encrypted history
/// but not the key that opens it, so it restores only next to this keyring.
pub fn history_export_lacks_key(config_dir: &Path, include_secrets: bool) -> bool {
    let database = config_dir.join("zeshicast.db");
    if config_dir.join(KEY_FILE).exists() || !database.exists() {
        return false;
    }
    let encrypted = rusqlite::Connection::open_with_flags(
        &database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .and_then(|connection| {
        connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM meta WHERE key = 'key_check')",
            [],
            |row| row.get::<_, bool>(0),
        )
    })
    // No `meta` table: a database from before encryption.
    .unwrap_or(false);
    encrypted && !(include_secrets && export_key(config_dir).is_some())
}

/// A key kept in the keyring is written into the archive as the key file,
/// so the history restores on a machine without that keyring. Only an
/// explicit `--include-secrets` pulls the keyring key into the archive.
fn stage_database_key(
    config_dir: &Path,
    staged_config: &Path,
    include_keyring_key: bool,
) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if !include_keyring_key {
        return Ok(());
    }
    let staged = staged_config.join(KEY_FILE);
    if staged.exists() {
        return Ok(());
    }
    let Some(key) = export_key(config_dir) else {
        return Ok(());
    };
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(staged)?;
    file.write_all(&key)
}

fn copy_config_sanitized(
    src: &Path,
    dest: &Path,
    relative: &Path,
    include_secrets: bool,
    include_history: bool,
) -> io::Result<()> {
    if !src.exists() {
        return Ok(());
    }

    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }

        let name = entry.file_name();
        let name = name.to_string_lossy().into_owned();
        let child_relative = relative.join(&name);
        let path = entry.path();
        let dest_path = dest.join(&name);
        if file_type.is_dir() {
            fs::create_dir_all(&dest_path)?;
            copy_config_sanitized(
                &path,
                &dest_path,
                &child_relative,
                include_secrets,
                include_history,
            )?;
        } else if file_type.is_file() {
            copy_config_file(
                &path,
                &dest_path,
                &name,
                &child_relative,
                relative.as_os_str().is_empty(),
                include_secrets,
                include_history,
            )?;
        }
    }
    Ok(())
}

fn copy_config_file(
    path: &Path,
    dest_path: &Path,
    name: &str,
    child_relative: &Path,
    at_root: bool,
    include_secrets: bool,
    include_history: bool,
) -> io::Result<()> {
    if at_root && name == "preferences.toml" {
        return copy_preferences(path, dest_path, include_secrets);
    }
    if name == "zeshicast.db" {
        if include_history {
            snapshot_database(path, dest_path)?;
        }
        return Ok(());
    }
    if matches!(name, "zeshicast.db-wal" | "zeshicast.db-shm") {
        // The snapshot is a consistent single file; WAL/SHM belong to the live
        // database (R1.9).
        return Ok(());
    }
    if !include_history && (HISTORY_FILES.contains(&name) || (at_root && is_legacy_history(name))) {
        return Ok(());
    }
    if !include_secrets && is_stray_toml_copy(name) {
        log::info!("{} is left out of the export", path.display());
        return Ok(());
    }
    if !include_secrets && is_command_toml(child_relative) {
        // `[env]` values are frequently tokens, so the safe export drops the
        // table (M-12).
        // An unreadable or unparseable command fails the export: archived as
        // it is it could carry tokens, left out it would be lost on import.
        // The parser's message quotes the line, so it is not repeated here.
        let content = fs::read_to_string(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let stripped = strip_env_table(&content).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{} is not valid TOML, so its `env` cannot be removed: \
                     fix the file or export with --include-secrets",
                    path.display()
                ),
            )
        })?;
        fs::write(dest_path, stripped)?;
        return fs::set_permissions(dest_path, fs::metadata(path)?.permissions());
    }
    fs::copy(path, dest_path)?;
    if name == KEY_FILE {
        set_owner_only(dest_path)?;
    }
    Ok(())
}

fn copy_preferences(path: &Path, dest_path: &Path, include_secrets: bool) -> io::Result<()> {
    if include_secrets {
        fs::copy(path, dest_path)?;
        return set_owner_only(dest_path);
    }
    // Sanitize before the file ever reaches staging: a raw copy would leave
    // API keys in a sibling directory that survives a crash (R1.9).
    let preferences = load_preferences(path)?;
    write_preferences(dest_path, &sanitized_preferences(preferences))
}

fn set_owner_only(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

/// Snapshot the live database with `VACUUM INTO` instead of copying the file
/// (a plain copy of a WAL database can be torn) (R1.9).
fn snapshot_database(source: &Path, dest: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let connection = rusqlite::Connection::open(source)
        .map_err(|error| io::Error::other(format!("cannot open {}: {error}", source.display())))?;
    let dest_string = dest.to_string_lossy().into_owned();
    // SQLite would create the file under the umask. It accepts an existing
    // empty one, so create that owner-only first.
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dest)?;
    connection
        .execute("VACUUM INTO ?1", rusqlite::params![dest_string])
        .map_err(|error| io::Error::other(format!("VACUUM INTO failed: {error}")))?;
    set_owner_only(dest)
}

/// A copy of a TOML file under another name: `preferences.toml.bad-<time>` kept
/// from a corrupt file, a temporary one, an editor's `deploy.toml.bak`. It holds
/// the secrets of the original and nothing loads it.
fn is_stray_toml_copy(name: &str) -> bool {
    let extra_preferences = name.starts_with("preferences") && name != "preferences.toml";
    extra_preferences || (name.contains(".toml") && !name.ends_with(".toml"))
}

/// `commands/*.toml` (custom commands) and `extensions/*/extension.toml`.
fn is_command_toml(relative: &Path) -> bool {
    relative.extension().is_some_and(|ext| ext == "toml")
        && matches!(
            relative
                .components()
                .next()
                .and_then(|component| match component {
                    std::path::Component::Normal(name) => name.to_str(),
                    _ => None,
                }),
            Some("commands" | "extensions")
        )
}

/// A command TOML without its `env` tables. Parsed by the same crate that runs
/// the commands, so no spelling of the key can hide from it; a file without
/// `env` keeps its text (and comments) as it is.
fn strip_env_table(content: &str) -> Result<String, toml::de::Error> {
    let mut table = content.parse::<toml::Table>()?;
    let mut changed = table.remove("env").is_some();
    changed |= remove_env(&mut table);
    // Emptied, not removed: the command still declares that it reads the key.
    if let Some(toml::Value::Table(preferences)) = table.get_mut("preferences") {
        for (key, value) in preferences.iter_mut() {
            if is_secret_preference_key(key) && value.as_str() != Some("") {
                *value = toml::Value::String(String::new());
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(content.to_string());
    }
    Ok(table.to_string())
}

/// Drop every nested `env` table: a token is a token wherever it sits. A plain
/// `env = "prod"` below the top level is some other setting.
fn remove_env(table: &mut toml::Table) -> bool {
    let is_table = |value: &toml::Value| value.is_table() || value.is_array();
    let mut removed = table.get("env").is_some_and(is_table);
    if removed {
        table.remove("env");
    }
    for (_, value) in table.iter_mut() {
        removed |= remove_env_in(value);
    }
    removed
}

fn remove_env_in(value: &mut toml::Value) -> bool {
    match value {
        toml::Value::Table(table) => remove_env(table),
        // Not `any`: every item has to be visited.
        toml::Value::Array(items) => items
            .iter_mut()
            .fold(false, |removed, item| remove_env_in(item) | removed),
        _ => false,
    }
}

fn sanitized_preferences(mut preferences: HashMap<String, String>) -> HashMap<String, String> {
    preferences.retain(|key, _| !is_secret_preference_key(key));
    preferences.remove(EXPORT_SECRETS_PREFERENCE_KEY);
    preferences
}

#[cfg(test)]
fn sanitize_export_preferences(path: &Path) -> io::Result<()> {
    // Strict on purpose: a file we cannot parse must not be rewritten as an
    // empty one (the exported copy would silently lose every preference).
    let preferences = load_preferences(path)?;
    write_preferences(path, &sanitized_preferences(preferences))
}

fn is_secret_preference_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.ends_with("_api_key")
        || key.contains("secret")
        || key.contains("token")
        || key.contains("password")
}

pub fn import_config(src: &Path, config_dir: &Path) -> io::Result<()> {
    import_config_with_limits(src, config_dir, ImportLimits::default())
}

/// Limits for importing an untrusted archive (M-11).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ImportLimits {
    pub(crate) archive_bytes: u64,
    pub(crate) members: usize,
    pub(crate) unpacked_bytes: u64,
}

impl Default for ImportLimits {
    fn default() -> Self {
        Self {
            archive_bytes: 64 * 1024 * 1024,
            members: 4096,
            unpacked_bytes: 256 * 1024 * 1024,
        }
    }
}

pub(crate) fn import_config_with_limits(
    src: &Path,
    config_dir: &Path,
    limits: ImportLimits,
) -> io::Result<()> {
    // Untrusted archive: validate *and* extract from one decoder into an
    // isolated staging dir, reject symlinks, then atomically swap. Validating a
    // member list separately and unpacking it afterwards decoded the archive
    // twice and left a TOCTOU window between the checks and the writes.
    let parent = config_dir.parent().unwrap_or(config_dir);
    fs::create_dir_all(parent)?;
    let temp_staging = staging_dir(parent, ".zeshicast-import-")?;
    let staging = temp_staging.path();

    extract_archive(src, staging, limits)?;

    // Members are only ever extracted under `zeshicast/`
    // (`member_is_extractable`), whatever the config dir itself is called.
    let imported = staging.join(ARCHIVE_ROOT);
    if !imported.is_dir() {
        return Err(io::Error::other("archive missing zeshicast/ directory"));
    }
    reject_symlinks(&imported)?;

    // Swap into place: move the old config aside and promote the import. The
    // old config is kept as a `.zeshicast-backup-*` sibling: a "safe" export
    // carries no history, so deleting it here used to destroy `zeshicast.db`
    // and the rest of the local state (N-8). On failure, restore it.
    let backup = free_backup_path(parent, unix_now());
    let had_old = config_dir.exists();
    // The storage worker keeps one long-lived connection per config dir
    // (R4.2): close it before the swap, so the old database is flushed and no
    // handle follows the renamed directory into the backup.
    crate::services::storage::invalidate_connection(config_dir);
    if had_old {
        // Into the staged import, so the config appears with its history:
        // restored after the swap, a running daemon could create an empty
        // database first and the restore was skipped. What is written after
        // this snapshot stays in the backup.
        restore_local_history(config_dir, &imported);
        fs::rename(config_dir, &backup)?;
    }
    match fs::rename(&imported, config_dir) {
        Ok(()) => {
            if had_old {
                prune_old_backups(parent, BACKUPS_TO_KEEP);
            }
            // Anything opened meanwhile saw a half-swapped dir: start over.
            crate::services::storage::invalidate_connection(config_dir);
            Ok(())
        }
        Err(err) => {
            if had_old && let Err(rollback) = fs::rename(&backup, config_dir) {
                // The old config is intact, only not where it belongs: say
                // where it is, or the user has no way to find it again.
                log::error!(
                    "the import failed ({err}) and the old config could not be moved back \
                     ({rollback}); it is kept at {}",
                    backup.display()
                );
            }
            Err(err)
        }
    }
}

const BACKUPS_TO_KEEP: usize = 3;

/// A `.zeshicast-backup-<stamp>` path that does not exist yet. The stamp is
/// in seconds, so a second import within the same second takes the next
/// number instead of failing to move the config onto the first backup.
fn free_backup_path(parent: &Path, mut stamp: i64) -> PathBuf {
    loop {
        let path = parent.join(format!(".zeshicast-backup-{stamp}"));
        if !path.exists() {
            return path;
        }
        stamp += 1;
    }
}

/// Keep only the newest `.zeshicast-backup-*` siblings: each one holds the
/// old database and possibly its key (R1.9).
fn prune_old_backups(parent: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    let mut backups: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".zeshicast-backup-")
        })
        .map(|entry| entry.path())
        .collect();
    let stamp = |path: &Path| -> i64 {
        path.file_name()
            .and_then(|name| {
                name.to_string_lossy()
                    .strip_prefix(".zeshicast-backup-")
                    .map(str::to_owned)
            })
            .and_then(|value| value.parse().ok())
            .unwrap_or(0)
    };
    backups.sort_by_key(|path| std::cmp::Reverse(stamp(path)));
    for old in backups.into_iter().skip(keep) {
        if old.is_dir() {
            let _ = fs::remove_dir_all(&old);
        }
    }
}

/// Copy the history files the import does not carry from `old` into it.
///
/// A safe export excludes history by design, so importing one left the user
/// with an empty clipboard history even though their old one was right there in
/// the backup. If the archive *did* include history, that explicit choice wins.
///
/// The database is snapshotted, not copied with its `-wal`/`-shm` (L6): a
/// running daemon may still be writing to it, and three separate copies of a
/// live WAL set can tear.
fn restore_local_history(old: &Path, imported: &Path) {
    if imported.join("zeshicast.db").exists() {
        return;
    }
    let migrated = LEGACY_HISTORY_FILES.map(|name| format!("{name}.migrated"));
    let legacy = LEGACY_HISTORY_FILES
        .into_iter()
        .chain(migrated.iter().map(String::as_str));
    for name in HISTORY_FILES.into_iter().chain(legacy) {
        let source = old.join(name);
        if !source.exists() {
            continue;
        }
        let dest = imported.join(name);
        let restored = match name {
            "zeshicast.db" => snapshot_database(&source, &dest),
            // The snapshot already holds what the WAL had.
            "zeshicast.db-wal" | "zeshicast.db-shm" => continue,
            KEY_FILE => fs::copy(&source, &dest).and_then(|_| set_owner_only(&dest)),
            _ => fs::copy(&source, &dest).map(drop),
        };
        if let Err(error) = restored {
            // No half-written file in the new config.
            let _ = fs::remove_file(&dest);
            log::warn!(
                "could not restore {name}, it stays in the replaced config's backup: {error}"
            );
        }
    }
}

/// Check one archive member for safety (path traversal, absolute paths, links).
/// Returns `Ok(false)` for members that should be skipped entirely.
fn member_is_extractable(path: &Path, entry_type: tar::EntryType) -> io::Result<()> {
    use std::path::Component;

    let raw = path.to_string_lossy();
    let member = raw.trim_end_matches('/').trim().to_string();
    if member.is_empty() {
        return Ok(());
    }
    if entry_type.is_symlink() || entry_type.is_hard_link() {
        return Err(io::Error::other(format!(
            "archive contains a symlink/hardlink: {member}"
        )));
    }
    if path.is_absolute() {
        return Err(io::Error::other(format!("unsafe absolute path: {member}")));
    }
    let mut components = path.components();
    match components.next() {
        Some(Component::Normal(root)) if root == ARCHIVE_ROOT => {}
        _ => {
            return Err(io::Error::other(format!(
                "member outside zeshicast/: {member}"
            )));
        }
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::RootDir))
    {
        return Err(io::Error::other(format!("unsafe path component: {member}")));
    }
    Ok(())
}

/// Tar framing allowed on top of `unpacked_bytes`, per member: header,
/// padding and a long-name or PAX header for the longest path.
const MEMBER_OVERHEAD: u64 = 8 * 1024;
/// End-of-archive blocks and the padding to a full tar record.
const ARCHIVE_OVERHEAD: u64 = 64 * 1024;

/// A reader that fails, rather than ends, once `left` bytes have been read:
/// a silent end of stream would look like a shorter archive.
struct LimitedReader<R> {
    inner: R,
    left: u64,
    exceeded: bool,
}

impl<R: Read> Read for LimitedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 && !buf.is_empty() {
            if self.inner.read(&mut [0])? == 0 {
                return Ok(0);
            }
            self.exceeded = true;
            return Err(io::Error::other("decompressed size limit reached"));
        }
        let want = self.left.min(buf.len() as u64) as usize;
        let read = self.inner.read(&mut buf[..want])?;
        self.left -= read as u64;
        Ok(read)
    }
}

fn unpacks_too_large(limits: ImportLimits) -> io::Error {
    io::Error::other(format!(
        "archive unpacks to more than {} bytes",
        limits.unpacked_bytes
    ))
}

/// Validate and write every member of `src` in one pass, bounded by `limits`.
///
/// The whole *decompressed* stream is limited, not only file contents: tar
/// decompresses the data of members we skip and loads long-name and PAX headers
/// into memory, so either could carry a decompression bomb. File contents are
/// also counted against `unpacked_bytes` itself.
fn extract_archive(src: &Path, staging: &Path, limits: ImportLimits) -> io::Result<()> {
    let compressed = fs::metadata(src)?.len();
    if compressed > limits.archive_bytes {
        return Err(io::Error::other(format!(
            "archive is too large: {compressed} bytes > {} bytes",
            limits.archive_bytes
        )));
    }

    let file = fs::File::open(src)?;
    let framing = (limits.members as u64)
        .saturating_mul(MEMBER_OVERHEAD)
        .saturating_add(ARCHIVE_OVERHEAD);
    let mut stream = LimitedReader {
        inner: flate2::read::GzDecoder::new(file),
        left: limits.unpacked_bytes.saturating_add(framing),
        exceeded: false,
    };
    let unpacked = unpack_members(&mut stream, staging, limits);
    // Whatever tar made of the failed read, say what actually happened.
    if stream.exceeded {
        return Err(unpacks_too_large(limits));
    }
    unpacked
}

fn unpack_members(stream: impl Read, staging: &Path, limits: ImportLimits) -> io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let mut archive = tar::Archive::new(stream);
    let mut members = 0usize;
    let mut unpacked: u64 = 0;

    for entry in archive.entries()? {
        let mut entry = entry?;
        members += 1;
        if members > limits.members {
            return Err(io::Error::other(format!(
                "archive has more than {} members",
                limits.members
            )));
        }

        let path = entry.path()?.into_owned();
        let entry_type = entry.header().entry_type();
        member_is_extractable(&path, entry_type)?;
        if path
            .to_string_lossy()
            .trim_end_matches('/')
            .trim()
            .is_empty()
        {
            continue;
        }

        let out_path = staging.join(&path);
        if entry_type.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }
        if !entry_type.is_file() {
            // Devices, FIFOs and sockets are not part of our format.
            continue;
        }
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let remaining = limits.unpacked_bytes.saturating_sub(unpacked);
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&out_path)?;
        let written = io::copy(&mut (&mut entry).take(remaining + 1), &mut out)?;
        unpacked += written;
        if unpacked > limits.unpacked_bytes {
            return Err(unpacks_too_large(limits));
        }
        let mode = imported_mode(&out_path, entry.header().mode()?);
        fs::set_permissions(&out_path, fs::Permissions::from_mode(mode))?;
    }

    if members == 0 {
        return Err(io::Error::other("empty archive"));
    }
    Ok(())
}

/// The mode an imported file ends with. The header is untrusted: it never
/// grants group or other write, nor any access to the key, the database or
/// the preferences (they hold API keys).
fn imported_mode(path: &Path, header_mode: u32) -> u32 {
    let secret = path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        name == KEY_FILE || name == "preferences.toml" || name.starts_with("zeshicast.db")
    });
    match header_mode & 0o755 {
        0 => 0o600,
        _ if secret => 0o600,
        mode => mode,
    }
}

/// Defense in depth: refuse any symlink in the extracted tree (our exports never
/// contain symlinks, and a symlink could redirect writes outside config_dir).
fn reject_symlinks(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            return Err(io::Error::other(format!(
                "archive contains a symlink: {}",
                entry.path().display()
            )));
        }
        if file_type.is_dir() {
            reject_symlinks(&entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::unix_now;

    #[test]
    fn a_second_backup_in_the_same_second_gets_its_own_name() {
        let dir = test_dir("backup-name");
        fs::create_dir_all(dir.join(".zeshicast-backup-100")).unwrap();
        assert_eq!(
            free_backup_path(&dir, 100),
            dir.join(".zeshicast-backup-101")
        );
        assert_eq!(
            free_backup_path(&dir, 200),
            dir.join(".zeshicast-backup-200")
        );
        let _ = fs::remove_dir_all(dir);
    }

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "zeshicast-{name}-{}-{}",
            std::process::id(),
            unix_now()
        ))
    }

    #[test]
    fn the_safe_export_leaves_out_copies_of_files_with_secrets() {
        let root = test_dir("export-stray-copies");
        let config = root.join("zeshicast");
        fs::create_dir_all(config.join("commands")).unwrap();
        let copies = [
            "preferences.toml.bad-1766500000",
            ".preferences.toml.tmp-1",
            "commands/deploy.toml.bak",
            "commands/deploy.toml~",
            "preferences-old.toml",
        ];
        for copy in copies {
            fs::write(config.join(copy), "ai_api_key = \"sk-secret\"\n").unwrap();
        }
        for include_secrets in [false, true] {
            let archive = root.join("export.tar.gz");
            export_config_with_options(&config, &archive, include_secrets, false).unwrap();
            let unpacked = tempfile::tempdir().unwrap();
            extract_archive(&archive, unpacked.path(), ImportLimits::default()).unwrap();
            for copy in copies {
                let exported = unpacked.path().join(ARCHIVE_ROOT).join(copy).exists();
                assert_eq!(exported, include_secrets, "{copy}");
            }
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn export_preferences_sanitizer_removes_secret_keys() {
        let dir = test_dir("export-sanitize");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preferences.toml");
        write_preferences(
            &path,
            &HashMap::from([
                ("ai_api_key".to_string(), "sk-secret".to_string()),
                ("custom_token".to_string(), "token".to_string()),
                ("db_password".to_string(), "password".to_string()),
                ("ai_model".to_string(), "llama".to_string()),
                ("export_include_secrets".to_string(), "true".to_string()),
            ]),
        )
        .unwrap();

        sanitize_export_preferences(&path).unwrap();
        let preferences = load_preferences(&path).expect("exported preferences parse");

        assert_eq!(
            preferences.get("ai_model").map(String::as_str),
            Some("llama")
        );
        assert!(!preferences.contains_key("ai_api_key"));
        assert!(!preferences.contains_key("custom_token"));
        assert!(!preferences.contains_key("db_password"));
        assert!(!preferences.contains_key("export_include_secrets"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn strip_env_table_covers_all_spellings() {
        let spellings = [
            "[env]\nA = \"SECRET\"\n",
            "[ env ]\nA = \"SECRET\"\n",
            "[env.sub]\nA = \"SECRET\"\n",
            "[[env]]\nA = \"SECRET\"\n",
            "[\"env\"]\nA = \"SECRET\"\n",
            "['env']\nA = \"SECRET\"\n",
            "[ \"env\" . sub ]\nA = \"SECRET\"\n",
            "[\"\\u0065nv\"]\nA = \"SECRET\"\n",
            "env = { A = \"SECRET\" }\n",
            "\"env\" = { A = \"SECRET\" }\n",
            "'env' = { A = \"SECRET\" }\n",
            "\"\\u0065nv\" = { A = \"SECRET\" }\n",
            "env.A = \"SECRET\"\n",
            "\"env\".TOKEN = \"SECRET\"\n",
            "env = {\n  A = \"SECRET\"\n}\n",
            "env = { # }\n  A = \"SECRET\",\n}\n",
            "env = { B = \"\"\"\n}\n\"\"\", A = \"SECRET\" }\n",
            "env = { B = '''\n}\n''', A = \"SECRET\" }\n",
            "[[commands]]\nenv = { A = \"SECRET\" }\n",
            "[commands.env]\nA = \"SECRET\"\n",
        ];
        for spelling in spellings {
            let content = format!("name = \"keep\"\n{spelling}");
            let stripped = strip_env_table(&content).expect(spelling);
            assert!(!stripped.contains("SECRET"), "{spelling:?}: {stripped}");
            let table: toml::Table = stripped.parse().expect(spelling);
            assert_eq!(table["name"].as_str(), Some("keep"), "{spelling:?}");
        }
    }

    #[test]
    fn a_command_without_env_keeps_its_text() {
        let content = "# my note\nname = 'x'   # env = secret?\n\n[[arguments]]\nname = \"env\"\n";
        assert_eq!(strip_env_table(content).unwrap(), content);
    }

    #[test]
    fn a_command_keeps_its_preferences_without_their_secrets() {
        let content = "[preferences]\nenv = \"prod\"\ndeploy_token = \"SECRET\"\n";
        let table: toml::Table = strip_env_table(content).unwrap().parse().unwrap();
        assert_eq!(table["preferences"]["env"].as_str(), Some("prod"));
        assert_eq!(table["preferences"]["deploy_token"].as_str(), Some(""));
    }

    #[test]
    fn an_unparseable_command_stops_the_safe_export() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("zeshicast");
        fs::create_dir_all(config.join("commands")).unwrap();
        fs::write(
            config.join("commands/broken.toml"),
            "[env]\nTOKEN = \"SECRET\n",
        )
        .unwrap();

        let dest = dir.path().join("safe.tar.gz");
        let error = export_config_with_options(&config, &dest, false, false).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("broken.toml"), "{message}");
        assert!(!message.contains("SECRET"), "{message}");
        assert!(!dest.exists());

        // With secrets asked for, the file goes in as it is.
        export_config_with_options(&config, &dest, true, false).unwrap();
    }

    /// Build a `.tar.gz` from `(member path, content)` pairs.
    fn write_archive(path: &Path, members: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut builder = tar::Builder::new(enc);
        for (name, content) in members {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append_data(&mut header, name, *content).unwrap();
        }
        builder.finish().unwrap();
    }

    fn archive_members(path: &Path) -> Vec<(String, Vec<u8>)> {
        let file = fs::File::open(path).unwrap();
        let gz = flate2::read::GzDecoder::new(file);
        let mut archive = tar::Archive::new(gz);
        let mut members = Vec::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let name = entry.path().unwrap().to_string_lossy().into_owned();
            let mut content = Vec::new();
            entry.read_to_end(&mut content).unwrap();
            members.push((name, content));
        }
        members
    }

    fn archive_names(path: &Path) -> Vec<String> {
        archive_members(path)
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }

    #[test]
    fn import_rejects_oversized_archive() {
        let dir = test_dir("import-size");
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("big.tar.gz");
        write_archive(
            &src,
            &[("zeshicast/preferences.toml", b"ai_model = \"llama\"\n")],
        );

        let limits = ImportLimits {
            archive_bytes: 10,
            members: 100,
            unpacked_bytes: 1 << 20,
        };
        let target = dir.join("config");
        let error = import_config_with_limits(&src, &target, limits).unwrap_err();
        assert!(
            error.to_string().contains("archive is too large"),
            "{error}"
        );
        assert!(
            !target.exists(),
            "nothing may be swapped in after a failure"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn import_rejects_too_many_members() {
        let dir = test_dir("import-members");
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("many.tar.gz");
        write_archive(
            &src,
            &[("zeshicast/one.txt", b"1"), ("zeshicast/two.txt", b"2")],
        );

        let limits = ImportLimits {
            archive_bytes: 1 << 20,
            members: 1,
            unpacked_bytes: 1 << 20,
        };
        let error = import_config_with_limits(&src, &dir.join("config"), limits).unwrap_err();
        assert!(error.to_string().contains("members"), "{error}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn import_rejects_bomb() {
        let dir = test_dir("import-bomb");
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("bomb.tar.gz");
        // Compresses to a few bytes but unpacks to far more than the budget the
        // caller allows (M-11).
        let payload = vec![b'a'; 8192];
        write_archive(&src, &[("zeshicast/huge.txt", &payload)]);

        let limits = ImportLimits {
            archive_bytes: 1 << 20,
            members: 16,
            unpacked_bytes: 1024,
        };
        let error = import_config_with_limits(&src, &dir.join("config"), limits).unwrap_err();
        assert!(
            error.to_string().contains("unpacks to more than"),
            "{error}"
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// Import an archive made of one hand-built entry followed by a small
    /// file, under limits that entry's data exceeds.
    fn import_with_entry(name: &str, entry_type: tar::EntryType, data: &[u8]) -> io::Error {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("bomb.tar.gz");
        let enc = flate2::write::GzEncoder::new(
            fs::File::create(&src).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = tar::Builder::new(enc);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(entry_type);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        builder.append_data(&mut header, name, data).unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_mode(0o644);
        builder
            .append_data(&mut header, "zeshicast/one.txt", &b"1"[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();

        let limits = ImportLimits {
            archive_bytes: 1 << 20,
            members: 16,
            unpacked_bytes: 1024,
        };
        let target = dir.path().join("config");
        let error = import_config_with_limits(&src, &target, limits).unwrap_err();
        assert!(!target.exists());
        error
    }

    #[test]
    fn a_bomb_in_a_skipped_member_is_stopped() {
        let data = vec![0; 1 << 20];
        let error = import_with_entry("zeshicast/pipe", tar::EntryType::Fifo, &data);
        assert_eq!(error.to_string(), "archive unpacks to more than 1024 bytes");
    }

    #[test]
    fn a_huge_extension_header_is_stopped() {
        let data = vec![b'a'; 1 << 20];
        for entry_type in [tar::EntryType::GNULongName, tar::EntryType::XHeader] {
            let error = import_with_entry("zeshicast/long", entry_type, &data);
            assert_eq!(error.to_string(), "archive unpacks to more than 1024 bytes");
        }
    }

    #[test]
    fn an_archive_exactly_at_the_limits_imports() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("full.tar.gz");
        // Long names cost an extra header each.
        let names: Vec<String> = (0..16)
            .map(|i| format!("zeshicast/{}{i}", "n".repeat(200)))
            .collect();
        let content = [b'a'; 64];
        let members: Vec<(&str, &[u8])> = names
            .iter()
            .map(|name| (name.as_str(), &content[..]))
            .collect();
        write_archive(&src, &members);

        let limits = ImportLimits {
            archive_bytes: 1 << 20,
            members: 16,
            unpacked_bytes: 16 * 64,
        };
        import_config_with_limits(&src, &dir.path().join("config"), limits).unwrap();
    }

    #[test]
    fn import_rejects_traversal_and_unsafe_members() {
        let dir = test_dir("import-unsafe");
        fs::create_dir_all(&dir).unwrap();
        let limits = ImportLimits::default();

        // A member outside the single `zeshicast/` root.
        let outside = dir.join("outside.tar.gz");
        write_archive(&outside, &[("other/preferences.toml", b"x = 1")]);
        let error = import_config_with_limits(&outside, &dir.join("config-b"), limits).unwrap_err();
        assert!(error.to_string().contains("outside zeshicast/"), "{error}");
        assert!(!dir.join("config-b").exists());

        // Path traversal, absolute paths and links never get that far: the tar
        // crate refuses to *write* such a member, so validate the check itself.
        use tar::EntryType;
        assert!(member_is_extractable(Path::new("zeshicast/p.toml"), EntryType::Regular).is_ok());
        assert!(member_is_extractable(Path::new("zeshicast/"), EntryType::Directory).is_ok());
        for bad in [
            "/etc/passwd",
            "zeshicast/../../escape.txt",
            "../zeshicast/preferences.toml",
            "other/preferences.toml",
        ] {
            let error = member_is_extractable(Path::new(bad), EntryType::Regular)
                .expect_err("unsafe member must be rejected");
            assert!(
                error.to_string().contains("unsafe") || error.to_string().contains("outside"),
                "{bad}: {error}"
            );
        }
        assert!(member_is_extractable(Path::new("zeshicast/link"), EntryType::Symlink).is_err());
        assert!(member_is_extractable(Path::new("zeshicast/link"), EntryType::Link).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_safe_import_keeps_the_local_history() {
        let dir = test_dir("import-history");
        let config = dir.join("zeshicast");
        fs::create_dir_all(&config).unwrap();
        make_sqlite_db(&config.join("zeshicast.db"), "local history");
        fs::write(config.join("preferences.toml"), "ai_model = \"old\"\n").unwrap();

        // A safe export carries preferences but no history (N-8).
        let src = dir.join("safe.tar.gz");
        write_archive(
            &src,
            &[("zeshicast/preferences.toml", b"ai_model = \"imported\"\n")],
        );

        import_config(&src, &config).unwrap();

        assert_eq!(
            clipboard_texts(&config.join("zeshicast.db")),
            ["local history"],
            "a safe import must not wipe the local clipboard history"
        );
        assert_eq!(
            fs::read_to_string(config.join("preferences.toml")).unwrap(),
            "ai_model = \"imported\"\n"
        );

        // The replaced config is kept as a backup, not deleted.
        let backup = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".zeshicast-backup-")
            })
            .expect("the replaced config must be kept as a backup");
        assert_eq!(
            clipboard_texts(&backup.path().join("zeshicast.db")),
            ["local history"]
        );
        let _ = fs::remove_dir_all(dir);
    }

    /// L6: the old history comes back as one consistent snapshot, with what
    /// a still-open connection (a daemon) left only in its WAL, and without
    /// the live `-wal`/`-shm` files beside it.
    #[test]
    fn a_safe_import_restores_the_history_from_a_snapshot() {
        let dir = test_dir("import-history-snapshot");
        let config = dir.join("zeshicast");
        fs::create_dir_all(&config).unwrap();
        let live = rusqlite::Connection::open(config.join("zeshicast.db")).unwrap();
        live.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             CREATE TABLE clipboard (text TEXT);
             INSERT INTO clipboard (text) VALUES ('only in the wal');",
        )
        .unwrap();
        assert!(config.join("zeshicast.db-wal").exists());
        let src = dir.join("safe.tar.gz");
        write_archive(&src, &[("zeshicast/preferences.toml", b"x = \"1\"\n")]);

        import_config(&src, &config).unwrap();

        assert!(!config.join("zeshicast.db-wal").exists());
        assert!(!config.join("zeshicast.db-shm").exists());
        assert_eq!(
            clipboard_texts(&config.join("zeshicast.db")),
            ["only in the wal"]
        );
        drop(live);
        let _ = fs::remove_dir_all(dir);
    }

    /// A tiny valid SQLite database so `VACUUM INTO` has something to copy.
    fn make_sqlite_db(path: &Path, text: &str) {
        let connection = rusqlite::Connection::open(path).unwrap();
        connection
            .execute_batch("CREATE TABLE clipboard (text TEXT);")
            .unwrap();
        connection
            .execute("INSERT INTO clipboard (text) VALUES (?1)", [text])
            .unwrap();
    }

    fn clipboard_texts(path: &Path) -> Vec<String> {
        let connection = rusqlite::Connection::open(path).unwrap();
        let mut statement = connection.prepare("SELECT text FROM clipboard").unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn file_mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn safe_export_excludes_clipboard_db() {
        let dir = test_dir("export-safe");
        let config = dir.join("zeshicast");
        fs::create_dir_all(config.join("commands")).unwrap();
        make_sqlite_db(&config.join("zeshicast.db"), "clipboard history");
        fs::write(config.join("zeshicast.db-wal"), b"wal").unwrap();
        fs::write(config.join("calc_history.json"), b"[]").unwrap();
        fs::write(config.join("db.key"), [3u8; 32]).unwrap();
        fs::write(
            config.join("preferences.toml"),
            "ai_model = \"llama\"\nai_api_key = \"sk-secret\"\n",
        )
        .unwrap();
        fs::write(
            config.join("commands/deploy.toml"),
            "name = \"Deploy\"\ncommand = \"deploy\"\n\n[env]\nDEPLOY_TOKEN = \"tok\"\n",
        )
        .unwrap();

        let dest = dir.join("safe.tar.gz");
        export_config_with_options(&config, &dest, false, false).unwrap();

        let names = archive_names(&dest);
        assert!(
            names.iter().any(|name| name.ends_with("preferences.toml")),
            "{names:?}"
        );
        // The database key travels with the database only (Q6.3).
        for excluded in [
            "zeshicast.db",
            "zeshicast.db-wal",
            "calc_history.json",
            "db.key",
        ] {
            assert!(
                !names.iter().any(|name| name.ends_with(excluded)),
                "{excluded} must not be exported: {names:?}"
            );
        }
        let deploy = archive_members(&dest)
            .into_iter()
            .find(|(name, _)| name.ends_with("deploy.toml"))
            .expect("command TOML is exported")
            .1;
        let deploy = String::from_utf8(deploy).unwrap();
        assert!(deploy.contains("name = \"Deploy\""), "{deploy}");
        assert!(!deploy.contains("DEPLOY_TOKEN"), "env leaked: {deploy}");
        assert!(!deploy.contains("[env]"), "env table leaked: {deploy}");

        // `--include-history` keeps the history but still strips secrets.
        let dest_all = dir.join("all.tar.gz");
        export_config_with_options(&config, &dest_all, false, true).unwrap();
        let names = archive_names(&dest_all);
        assert!(
            names.iter().any(|name| name.ends_with("zeshicast.db")),
            "{names:?}"
        );
        assert!(
            names.iter().any(|name| name.ends_with("db.key")),
            "the key goes with the encrypted history: {names:?}"
        );
        assert!(
            !names.iter().any(|name| name.ends_with("zeshicast.db-wal")),
            "the snapshot replaces the live WAL: {names:?}"
        );
        let prefs = archive_members(&dest_all)
            .into_iter()
            .find(|(name, _)| name.ends_with("preferences.toml"))
            .expect("preferences are exported")
            .1;
        assert!(!String::from_utf8_lossy(&prefs).contains("sk-secret"));

        // Both exports are owner-only files.
        assert_eq!(file_mode(&dest), 0o600);
        assert_eq!(file_mode(&dest_all), 0o600);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_secrets_export_without_history_carries_neither_history_nor_key() {
        let dir = test_dir("export-secrets-no-history");
        let config = dir.join("zeshicast");
        fs::create_dir_all(&config).unwrap();
        make_sqlite_db(&config.join("zeshicast.db"), "clipboard history");
        fs::write(config.join("zeshicast.db-wal"), b"wal").unwrap();
        fs::write(config.join("calc_history.json"), b"[]").unwrap();
        fs::write(config.join("db.key"), [3u8; 32]).unwrap();
        fs::write(
            config.join("preferences.toml"),
            "ai_model = \"llama\"\nai_api_key = \"sk-secret\"\n",
        )
        .unwrap();

        let dest = dir.join("secrets-only.tar.gz");
        export_config_with_options(&config, &dest, true, false).unwrap();

        let names = archive_names(&dest);
        for excluded in [
            "zeshicast.db",
            "zeshicast.db-wal",
            "calc_history.json",
            "db.key",
        ] {
            assert!(
                !names.iter().any(|name| name.ends_with(excluded)),
                "{excluded} must follow --include-history even with --include-secrets: {names:?}"
            );
        }
        let prefs = archive_members(&dest)
            .into_iter()
            .find(|(name, _)| name.ends_with("preferences.toml"))
            .expect("preferences are exported")
            .1;
        assert!(
            String::from_utf8_lossy(&prefs).contains("sk-secret"),
            "--include-secrets keeps the API key"
        );
        assert_eq!(file_mode(&dest), 0o600);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_history_export_imports_with_a_readable_clipboard() {
        let dir = test_dir("export-history-roundtrip");
        let source = dir.join("source/zeshicast");
        fs::create_dir_all(&source).unwrap();
        crate::services::storage::clipboard_insert_entry(&source, "round trip text", None, 10)
            .unwrap();
        assert!(source.join("zeshicast.db").exists());
        assert!(source.join("db.key").exists());

        let archive = dir.join("history.tar.gz");
        export_config_with_options(&source, &archive, false, true).unwrap();
        let names = archive_names(&archive);
        assert!(
            names.iter().any(|name| name.ends_with("zeshicast.db")),
            "{names:?}"
        );
        assert!(
            names.iter().any(|name| name.ends_with("db.key")),
            "{names:?}"
        );

        // Import into a brand-new config dir and read the clipboard back: the
        // snapshot and its key must restore together.
        let target = dir.join("target/zeshicast");
        import_config(&archive, &target).unwrap();
        let entries = crate::services::storage::clipboard_load_with_limit(&target, 10).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "round trip text");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn import_over_an_open_store_reads_the_imported_history() {
        let dir = test_dir("import-over-open-store");
        let source = dir.join("source/zeshicast");
        fs::create_dir_all(&source).unwrap();
        crate::services::storage::clipboard_insert_entry(&source, "imported text", None, 10)
            .unwrap();
        let archive = dir.join("history.tar.gz");
        export_config_with_options(&source, &archive, false, true).unwrap();

        // The target already has a live worker connection and a cached key.
        let target = dir.join("target/zeshicast");
        fs::create_dir_all(&target).unwrap();
        crate::services::storage::clipboard_insert_entry(&target, "old text", None, 10).unwrap();
        assert_eq!(
            crate::services::storage::clipboard_load_with_limit(&target, 10).unwrap()[0].0,
            "old text"
        );

        import_config(&archive, &target).unwrap();
        let entries = crate::services::storage::clipboard_load_with_limit(&target, 10).unwrap();
        let texts: Vec<&str> = entries.iter().map(|(text, _)| text.as_str()).collect();
        assert_eq!(texts, ["imported text"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn old_import_backups_are_rotated() {
        let dir = test_dir("import-backup-rotation");
        let config = dir.join("zeshicast");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("preferences.toml"), "ai_model = \"old\"\n").unwrap();
        for stamp in 1..=5 {
            fs::create_dir_all(dir.join(format!(".zeshicast-backup-{stamp}"))).unwrap();
        }

        let src = dir.join("safe.tar.gz");
        write_archive(
            &src,
            &[("zeshicast/preferences.toml", b"ai_model = \"imported\"\n")],
        );
        import_config(&src, &config).unwrap();

        let backups: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".zeshicast-backup-"))
            .collect();
        assert_eq!(backups.len(), BACKUPS_TO_KEEP, "{backups:?}");
        // The newest backups survive; the oldest are dropped.
        for stamp in 1..=3 {
            assert!(
                !backups.contains(&format!(".zeshicast-backup-{stamp}")),
                "old backup {stamp} was not pruned: {backups:?}"
            );
        }
        assert!(
            backups.contains(&".zeshicast-backup-4".to_string()),
            "{backups:?}"
        );
        assert!(
            backups.contains(&".zeshicast-backup-5".to_string()),
            "{backups:?}"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn staging_is_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let staging = staging_dir(dir.path(), ".staging-").unwrap();
        assert_eq!(file_mode(staging.path()), 0o700);
    }

    #[test]
    fn header_modes_do_not_widen_imported_files() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("modes.tar.gz");
        let enc = flate2::write::GzEncoder::new(
            fs::File::create(&src).unwrap(),
            flate2::Compression::fast(),
        );
        let mut builder = tar::Builder::new(enc);
        let members = [
            ("db.key", 0o666, 0o600),
            ("zeshicast.db", 0o644, 0o600),
            ("zeshicast.db-wal", 0o777, 0o600),
            ("preferences.toml", 0o644, 0o600),
            ("script.sh", 0o777, 0o755),
            ("notes.txt", 0o664, 0o644),
            ("unset", 0, 0o600),
        ];
        for (name, mode, _) in members {
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(mode);
            builder
                .append_data(&mut header, format!("zeshicast/{name}"), &b"1"[..])
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();

        let config = dir.path().join("zeshicast");
        import_config(&src, &config).unwrap();

        for (name, _, expected) in members {
            assert_eq!(file_mode(&config.join(name)), expected, "{name}");
        }
    }

    #[test]
    fn restored_history_and_key_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("zeshicast");
        fs::create_dir_all(&config).unwrap();
        make_sqlite_db(&config.join("zeshicast.db"), "local history");
        fs::write(config.join("db.key"), [3u8; 32]).unwrap();
        for name in ["zeshicast.db", "db.key"] {
            fs::set_permissions(config.join(name), fs::Permissions::from_mode(0o644)).unwrap();
        }
        let src = dir.path().join("safe.tar.gz");
        write_archive(&src, &[("zeshicast/quicklinks.txt", b"")]);

        import_config(&src, &config).unwrap();

        assert_eq!(file_mode(&config.join("zeshicast.db")), 0o600);
        assert_eq!(file_mode(&config.join("db.key")), 0o600);
        assert_eq!(
            clipboard_texts(&config.join("zeshicast.db")),
            ["local history"]
        );
    }

    #[test]
    fn export_does_not_follow_symlinks() {
        let dir = test_dir("export-symlink");
        let config = dir.join("zeshicast");
        fs::create_dir_all(&config).unwrap();
        let secret = dir.join("outside-secret.txt");
        fs::write(&secret, b"TOP SECRET").unwrap();
        std::os::unix::fs::symlink(&secret, config.join("link-to-secret")).unwrap();
        fs::write(
            config.join("quicklinks.txt"),
            "Docs = https://example.com\n",
        )
        .unwrap();

        // The `--include-secrets` path archives the tree directly (M-12).
        let dest = dir.join("with-secrets.tar.gz");
        export_config_with_options(&config, &dest, true, true).unwrap();

        let members = archive_members(&dest);
        let names: Vec<String> = members.iter().map(|(name, _)| name.clone()).collect();
        assert!(
            !names.iter().any(|name| name.ends_with("link-to-secret")),
            "symlink entry archived: {names:?}"
        );
        assert!(
            !members.iter().any(|(_, content)| content == b"TOP SECRET"),
            "symlink target content leaked into the archive"
        );
        assert!(
            names.iter().any(|name| name.ends_with("quicklinks.txt")),
            "regular files are still exported: {names:?}"
        );
        let _ = fs::remove_dir_all(dir);
    }
}

//! R9.1: privacy invariants checked on the bytes at rest.
//!
//! The per-feature tests ask the API ("is this row gone?"). These open the
//! files themselves (`zeshicast.db`, its WAL, an export archive) and look for
//! the plaintext, so a leak through a path the API does not show (a freed
//! page, a WAL frame, a stray copy) still fails a test.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::action::{Action, ActionKind, SecondaryActionKind};
use crate::app::tests::test_app;
use crate::search::file_index::load_or_build;
use crate::search::files::Excludes;
use crate::services::clipboard_store::with_clipboard_cache_dir;
use crate::services::storage;

/// A fixed key written up front, so no test asks the real Secret Service.
const KEY: [u8; 32] = [0x5A; 32];

struct Sandbox {
    root: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("zeshicast-privacy-")
            .tempdir()
            .unwrap();
        let sandbox = Self { root };
        fs::create_dir_all(sandbox.config()).unwrap();
        fs::write(sandbox.config().join("db.key"), KEY).unwrap();
        sandbox
    }

    fn config(&self) -> PathBuf {
        self.root.path().join("zeshicast")
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }
}

/// Move the WAL into the main file, so the deleted state is what is on disk.
fn checkpoint(config_dir: &Path) {
    let db = config_dir.join("zeshicast.db");
    if !db.exists() {
        return;
    }
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Every regular file under `dir`, with its bytes.
fn all_files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(all_files(&path));
        } else if let Ok(bytes) = fs::read(&path) {
            found.push((path, bytes));
        }
    }
    found
}

/// Files under `dir` whose bytes contain `needle`; empty means it is nowhere.
fn files_containing(dir: &Path, needle: &str) -> Vec<PathBuf> {
    all_files(dir)
        .into_iter()
        .filter(|(_, bytes)| contains(bytes, needle.as_bytes()))
        .map(|(path, _)| path)
        .collect()
}

fn archive_members(archive: &Path) -> Vec<(String, Vec<u8>)> {
    let file = fs::File::open(archive).unwrap();
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let mut members = Vec::new();
    for entry in tar.entries().unwrap() {
        let mut entry = entry.unwrap();
        let name = entry.path().unwrap().to_string_lossy().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        members.push((name, bytes));
    }
    members
}

fn members_containing(archive: &Path, needle: &[u8]) -> Vec<String> {
    archive_members(archive)
        .into_iter()
        .filter(|(_, bytes)| contains(bytes, needle))
        .map(|(name, _)| name)
        .collect()
}

fn clipboard_action(value: &str) -> Action {
    Action::new("Clipboard", value, ActionKind::Copy(value.to_string()), 1)
}

const CLIP_SECRET: &str = "hunter2-R91-CLIPBOARD-PLAINTEXT";
const API_KEY: &str = "sk-R91-API-KEY-PLAINTEXT";

/// A config dir with a stored clipboard entry, its usage row, and a
/// preferences file holding an API key: what a long-time user has.
fn populated(sandbox: &Sandbox) {
    let config = sandbox.config();
    let mut app = test_app(config.clone(), HashMap::new());
    assert!(app.add_clipboard_text(CLIP_SECRET).unwrap());
    app.record_recent(&clipboard_action(CLIP_SECRET)).unwrap();
    assert_eq!(storage::usage_recent(&config, 10).len(), 1);
    fs::write(
        config.join("preferences.toml"),
        format!("ai_model = \"llama\"\nai_api_key = \"{API_KEY}\"\n"),
    )
    .unwrap();
    checkpoint(&config);
}

/// R1.7: the text is sealed in `clipboard` and not in `usage`, in the main
/// file or the WAL, and Clear history leaves neither a row nor a trace.
#[test]
fn clipboard_text_is_not_on_disk_in_plaintext() {
    let sandbox = Sandbox::new();
    let config = sandbox.config();
    let mut app = test_app(config.clone(), HashMap::new());
    assert!(app.add_clipboard_text(CLIP_SECRET).unwrap());
    app.record_recent(&clipboard_action(CLIP_SECRET)).unwrap();
    assert_eq!(
        storage::usage_recent(&config, 10).len(),
        1,
        "the usage row exists, so the check below is not vacuous"
    );

    // Before the checkpoint the bytes are in the WAL; after it, in the file.
    assert_eq!(
        files_containing(&config, CLIP_SECRET),
        Vec::<PathBuf>::new()
    );
    checkpoint(&config);
    assert!(config.join("zeshicast.db").exists());
    assert_eq!(
        files_containing(&config, CLIP_SECRET),
        Vec::<PathBuf>::new()
    );

    let cache = sandbox.path("image-cache");
    with_clipboard_cache_dir(&cache, || app.clear_clipboard_history().unwrap());
    assert!(storage::usage_recent(&config, 10).is_empty());
    checkpoint(&config);
    assert_eq!(
        files_containing(&config, CLIP_SECRET),
        Vec::<PathBuf>::new()
    );
}

/// Private mode (`clipboard_private_mode`): nothing about a copy is written,
/// neither the text, its other formats, nor a usage row.
#[test]
fn private_mode_writes_nothing_to_disk() {
    let sandbox = Sandbox::new();
    let config = sandbox.config();
    let mut app = test_app(
        config.clone(),
        HashMap::from([("clipboard_private_mode".to_string(), "true".to_string())]),
    );
    let html = b"<b>PRIVATE-R91-HTML</b>";

    assert!(!app.add_clipboard_text(CLIP_SECRET).unwrap());
    assert!(
        !app.add_clipboard_entry(CLIP_SECRET, Some(("text/html", html)))
            .unwrap()
    );
    app.record_recent(&clipboard_action(CLIP_SECRET)).unwrap();

    assert!(
        !config.join("zeshicast.db").exists(),
        "no database was even created"
    );
    for needle in [CLIP_SECRET, "PRIVATE-R91-HTML"] {
        assert_eq!(files_containing(&config, needle), Vec::<PathBuf>::new());
    }
    assert!(storage::usage_recent(&config, 10).is_empty());
}

/// R1.8: a path that `files_exclude` now covers is gone from the `files`
/// table and from the bytes of the database once the WAL is folded in.
#[test]
fn excluded_paths_leave_the_files_table_and_the_database_bytes() {
    let sandbox = Sandbox::new();
    let config = sandbox.config();
    let home = sandbox.path("home");
    let secret_file = "tax-return-R91-confidential.pdf";
    for relative in [
        format!("Private/{secret_file}"),
        "Documents/notes.md".to_string(),
    ] {
        let path = home.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }
    let roots = vec![home.clone()];

    let first = load_or_build(&config, roots.clone(), Excludes::default());
    assert!(first.snapshot().iter().any(|f| f.name == secret_file));
    checkpoint(&config);
    assert_eq!(
        files_containing(&config, secret_file),
        vec![config.join("zeshicast.db")],
        "the path is stored before it is excluded, so the check below can fail"
    );

    let second = load_or_build(&config, roots, Excludes::parse("Private", &home));
    assert!(!second.snapshot().iter().any(|f| f.name == secret_file));
    checkpoint(&config);

    let stored: Vec<String> = storage::files_load(&config)
        .into_iter()
        .map(|row| row.path.display().to_string())
        .collect();
    assert!(stored.iter().any(|path| path.ends_with("notes.md")));
    assert!(!stored.iter().any(|path| path.contains("Private")));
    assert_eq!(
        files_containing(&config, secret_file),
        Vec::<PathBuf>::new()
    );
    assert_eq!(files_containing(&config, "Private/"), Vec::<PathBuf>::new());
}

/// R1.9: the default export carries neither history, the key, nor secrets.
#[test]
fn a_safe_export_has_no_history_key_or_secrets() {
    let sandbox = Sandbox::new();
    populated(&sandbox);
    for name in [
        "clipboard.txt",
        "recent.txt.migrated",
        "snippets.txt.migrated",
    ] {
        fs::write(sandbox.config().join(name), CLIP_SECRET).unwrap();
    }
    let archive = sandbox.path("safe.tar.gz");

    crate::export_config_with_options(&sandbox.config(), &archive, false, false).unwrap();

    let names: Vec<String> = archive_members(&archive)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert!(names.iter().any(|n| n.ends_with("preferences.toml")));
    for name in &names {
        assert!(
            !name.contains("zeshicast.db") && !name.ends_with("db.key"),
            "{name} is history or key material"
        );
    }
    for needle in [CLIP_SECRET.as_bytes(), API_KEY.as_bytes(), &KEY[..]] {
        assert_eq!(
            members_containing(&archive, needle),
            Vec::<String>::new(),
            "{}",
            String::from_utf8_lossy(needle)
        );
    }
}

/// R1.9: a history export holds the database snapshot sealed. The text is in
/// no member in plaintext (the key travels beside it, by design), and the
/// API key stays out unless secrets are asked for too.
#[test]
fn a_history_export_carries_the_database_only_sealed() {
    let sandbox = Sandbox::new();
    populated(&sandbox);
    let archive = sandbox.path("history.tar.gz");

    crate::export_config_with_options(&sandbox.config(), &archive, false, true).unwrap();

    let members = archive_members(&archive);
    let db = members
        .iter()
        .find(|(name, _)| name.ends_with("zeshicast.db"))
        .expect("the snapshot is in the archive");
    assert!(!db.1.is_empty());
    assert!(
        !members.iter().any(|(name, _)| name.ends_with("-wal")),
        "the snapshot replaces the live WAL"
    );
    assert_eq!(
        members_containing(&archive, CLIP_SECRET.as_bytes()),
        Vec::<String>::new()
    );
    assert_eq!(
        members_containing(&archive, API_KEY.as_bytes()),
        Vec::<String>::new()
    );
    // Without the key the snapshot is useless: it is the key file that opens
    // it, and only a history export puts that file in.
    assert!(members.iter().any(|(name, _)| name.ends_with("db.key")));
}

/// P2-3: without a key file the archive's history opens only next to this
/// keyring, and the user is told so.
#[test]
fn a_history_export_without_its_key_is_noticed() {
    let sandbox = Sandbox::new();
    let config = sandbox.config();
    assert!(!crate::history_export_lacks_key(&config, false), "no data");
    populated(&sandbox);
    assert!(!crate::history_export_lacks_key(&config, false));
    fs::remove_file(config.join("db.key")).unwrap();
    assert!(crate::history_export_lacks_key(&config, false));
}

/// P2-2: what the user typed is private too, and is not in `usage`.
#[test]
fn typed_text_is_not_in_the_usage_history() {
    for category in ["Shell", "AI", "Translate", "Web search"] {
        let sandbox = Sandbox::new();
        let config = sandbox.config();
        let mut app = test_app(config.clone(), HashMap::new());
        let action = Action::new(
            category,
            CLIP_SECRET,
            ActionKind::Copy(CLIP_SECRET.into()),
            0,
        );
        app.record_recent(&action).unwrap();
        let recent = storage::usage_recent(&config, 10);
        assert_eq!(recent.len(), 1, "{category}");
        let secret = CLIP_SECRET.to_lowercase();
        assert!(!recent[0].to_lowercase().contains(&secret), "{category}");
    }
}

/// The same holds when secrets are included: they relax the preference
/// filter, never the history one.
#[test]
fn a_secrets_export_keeps_history_sealed_or_absent() {
    let sandbox = Sandbox::new();
    populated(&sandbox);

    let without = sandbox.path("secrets.tar.gz");
    crate::export_config_with_options(&sandbox.config(), &without, true, false).unwrap();
    assert!(
        !archive_members(&without)
            .iter()
            .any(|(name, _)| name.contains("zeshicast.db") || name.ends_with("db.key"))
    );
    assert_eq!(
        members_containing(&without, CLIP_SECRET.as_bytes()),
        Vec::<String>::new()
    );

    let with = sandbox.path("everything.tar.gz");
    crate::export_config_with_options(&sandbox.config(), &with, true, true).unwrap();
    assert_eq!(
        members_containing(&with, CLIP_SECRET.as_bytes()),
        Vec::<String>::new()
    );
}

/// Deleting one entry also keeps its text out of the file (secure delete plus
/// a checkpoint), the case the Delete action relies on.
#[test]
fn a_deleted_clipboard_entry_is_gone_from_the_bytes() {
    let sandbox = Sandbox::new();
    let config = sandbox.config();
    let mut app = test_app(config.clone(), HashMap::new());
    assert!(app.add_clipboard_text(CLIP_SECRET).unwrap());
    app.record_recent(&clipboard_action(CLIP_SECRET)).unwrap();

    app.run_secondary_action_confirmed(
        &clipboard_action(CLIP_SECRET),
        SecondaryActionKind::DeleteClipboardItem,
    )
    .unwrap();

    assert!(!storage::clipboard_has_data(&config));
    checkpoint(&config);
    assert_eq!(
        files_containing(&config, CLIP_SECRET),
        Vec::<PathBuf>::new()
    );
}

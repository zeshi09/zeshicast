use super::*;

fn test_dir(name: &str) -> std::path::PathBuf {
    tempfile::Builder::new()
        .prefix(&format!("zeshicast-{name}-"))
        .tempdir()
        .unwrap()
        .keep()
}

#[cfg(unix)]
#[test]
fn sqlite_database_file_is_0600() {
    use std::os::unix::fs::PermissionsExt;

    let dir = test_dir("sqlite-mode");
    clipboard_insert_with_limit(&dir, "secret", 100).unwrap();

    let mode = std::fs::metadata(dir.join("zeshicast.db"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);

    // WAL/SHM sidecars (created while the connection is open) must match.
    let conn = open(&dir).unwrap();
    conn.execute(
        "INSERT INTO clipboard (text, added_at) VALUES (?1, ?2)",
        params!["sidecar-secret", now()],
    )
    .unwrap();
    for suffix in ["-wal", "-shm"] {
        let path = dir.join(format!("zeshicast.db{suffix}"));
        let meta =
            std::fs::metadata(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        assert_eq!(
            meta.permissions().mode() & 0o777,
            0o600,
            "{}",
            path.display()
        );
    }
    drop(conn);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn fresh_db_has_current_schema_version() {
    let dir = test_dir("fresh-schema");
    let conn = open(&dir).unwrap();

    assert_eq!(schema_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
    assert!(index_exists(&conn, "idx_clipboard_added_at"));
    assert!(index_exists(&conn, "idx_usage_last_used"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn old_db_migrates_to_current_schema() {
    let dir = test_dir("old-schema");
    std::fs::create_dir_all(&dir).unwrap();
    {
        let conn = Connection::open(dir.join("zeshicast.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE clipboard (
                id       INTEGER PRIMARY KEY AUTOINCREMENT,
                text     TEXT    NOT NULL UNIQUE,
                added_at INTEGER NOT NULL
            );
            CREATE TABLE usage (
                identity  TEXT    NOT NULL PRIMARY KEY,
                last_used INTEGER NOT NULL,
                count     INTEGER NOT NULL DEFAULT 1
            );
            INSERT INTO clipboard (text, added_at) VALUES ('old', 1);
            INSERT INTO usage (identity, last_used, count) VALUES ('app:old', 1, 2);",
        )
        .unwrap();
        assert_eq!(schema_version(&conn).unwrap(), 0);
    }

    let conn = open(&dir).unwrap();

    assert_eq!(schema_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
    assert!(index_exists(&conn, "idx_clipboard_added_at"));
    let migrated_text = conn
        .query_row("SELECT text FROM clipboard", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(migrated_text, "old");
    let _ = std::fs::remove_dir_all(dir);
}

/// Every byte of the database and its sidecars, as someone who copied
/// the files (but not the key) would see them.
fn raw_database(dir: &Path) -> Vec<u8> {
    ["zeshicast.db", "zeshicast.db-wal", "zeshicast.db-shm"]
        .iter()
        .flat_map(|name| std::fs::read(dir.join(name)).unwrap_or_default())
        .collect()
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn the_database_file_does_not_reveal_clipboard_or_snippets() {
    let dir = test_dir("sealed");
    clipboard_insert_with_limit(&dir, "token-ghp_SECRETCLIP", 100).unwrap();
    snippet_insert(
        &dir,
        "Bank PIN",
        ":pin",
        "SECRETSNIPPET 4821",
        &["private".into()],
    )
    .unwrap();
    assert_eq!(
        clipboard_load_with_limit(&dir, 10).unwrap()[0].0,
        "token-ghp_SECRETCLIP"
    );
    assert_eq!(
        snippets_load(&dir).unwrap()[0].content,
        "SECRETSNIPPET 4821"
    );

    let raw = raw_database(&dir);
    for secret in ["SECRETCLIP", "SECRETSNIPPET", "Bank PIN", ":pin", "private"] {
        assert!(
            !contains(&raw, secret),
            "`{secret}` is readable in the file"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_clipboard_entry_keeps_its_original_format_sealed() {
    let dir = test_dir("extra-format");
    let html = "<b>QUARTERLYHTML</b>";
    clipboard_insert_entry(&dir, "QUARTERLY", Some(("text/html", html.as_bytes())), 100).unwrap();
    clipboard_insert_with_limit(&dir, "plain only", 100).unwrap();
    assert_eq!(
        clipboard_extra(&dir, "QUARTERLY").unwrap(),
        Some(("text/html".to_string(), html.as_bytes().to_vec()))
    );
    assert_eq!(clipboard_extra(&dir, "plain only").unwrap(), None);
    assert!(!contains(&raw_database(&dir), "QUARTERLYHTML"));

    // Copied again as plain text: the old format does not stick.
    clipboard_insert_with_limit(&dir, "QUARTERLY", 100).unwrap();
    assert_eq!(clipboard_extra(&dir, "QUARTERLY").unwrap(), None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn notification_history_is_kept_sealed_and_bounded() {
    let dir = test_dir("notifications");
    let row = |id: u32, at: u64, body: Option<&str>| NotificationRow {
        id,
        app_name: "Telegram".to_string(),
        summary: format!("SUMMARY{id}"),
        body: body.map(str::to_string),
        received_at: at,
        critical: false,
    };
    for id in 1..=5 {
        notification_save(&dir, &row(id, 100 + u64::from(id), Some("CODE 482913")), 3).unwrap();
    }
    notification_save(&dir, &row(9, 200, None), 3).unwrap();
    let loaded = notifications_load(&dir, 10).unwrap();
    assert_eq!(
        loaded.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![9, 5, 4],
        "newest first, three kept"
    );
    assert_eq!(loaded[0].body, None);
    assert_eq!(loaded[1].body.as_deref(), Some("CODE 482913"));
    let raw = raw_database(&dir);
    assert!(!contains(&raw, "482913") && !contains(&raw, "SUMMARY5"));

    notification_delete(&dir, 5).unwrap();
    assert_eq!(notifications_load(&dir, 10).unwrap().len(), 2);
    notifications_clear(&dir).unwrap();
    assert!(notifications_load(&dir, 10).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn duplicates_and_deletes_work_on_sealed_text() {
    let dir = test_dir("sealed-dedupe");
    clipboard_insert_with_limit(&dir, "same", 100).unwrap();
    clipboard_insert_with_limit(&dir, "other", 100).unwrap();
    clipboard_insert_with_limit(&dir, "same", 100).unwrap();
    let texts: Vec<_> = clipboard_load_with_limit(&dir, 10)
        .unwrap()
        .into_iter()
        .map(|(text, _)| text)
        .collect();
    assert_eq!(texts.len(), 2, "{texts:?}");
    clipboard_delete(&dir, "same").unwrap();
    assert_eq!(clipboard_load_with_limit(&dir, 10).unwrap().len(), 1);

    let id = snippet_insert(&dir, "t", "", "c", &[]).unwrap();
    snippet_insert(&dir, "keep", "", "c", &[]).unwrap();
    snippet_delete_by_title_and_content(&dir, "t", "c").unwrap();
    let left = snippets_load(&dir).unwrap();
    assert_eq!(left.len(), 1);
    assert_ne!(left[0].id, id);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn plaintext_rows_from_before_encryption_are_read_and_sealed() {
    let dir = test_dir("sealed-legacy");
    std::fs::create_dir_all(&dir).unwrap();
    {
        // A schema-4 database: clipboard and snippets in plaintext.
        let conn = Connection::open(dir.join("zeshicast.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE clipboard (id INTEGER PRIMARY KEY AUTOINCREMENT,
                 text TEXT NOT NULL UNIQUE, added_at INTEGER NOT NULL);
             CREATE TABLE usage (identity TEXT NOT NULL PRIMARY KEY,
                 last_used INTEGER NOT NULL, count INTEGER NOT NULL DEFAULT 1);
             CREATE TABLE snippets (id INTEGER PRIMARY KEY AUTOINCREMENT,
                 title TEXT NOT NULL, prefix TEXT NOT NULL DEFAULT '',
                 content TEXT NOT NULL, tags TEXT NOT NULL DEFAULT '',
                 created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
             CREATE TABLE extension_audit (id INTEGER PRIMARY KEY AUTOINCREMENT,
                 extension TEXT NOT NULL, capability TEXT NOT NULL,
                 detail TEXT NOT NULL DEFAULT '', outcome TEXT NOT NULL, at INTEGER NOT NULL);
             CREATE TABLE files (path BLOB NOT NULL PRIMARY KEY, name_lower TEXT NOT NULL,
                 is_dir INTEGER NOT NULL, mtime INTEGER NOT NULL DEFAULT 0);
             INSERT INTO clipboard (text, added_at) VALUES ('OLDCLIPVALUE', 1);
             INSERT INTO snippets (title, prefix, content, tags, created_at, updated_at)
                 VALUES ('Old', ':o', 'OLDSNIPVALUE', 'a, b', 1, 1);
             PRAGMA user_version = 4;",
        )
        .unwrap();
    }
    assert_eq!(
        clipboard_load_with_limit(&dir, 10).unwrap()[0].0,
        "OLDCLIPVALUE"
    );
    let snippet = &snippets_load(&dir).unwrap()[0];
    assert_eq!(
        (snippet.content.as_str(), snippet.tags.len()),
        ("OLDSNIPVALUE", 2)
    );

    let raw = raw_database(&dir);
    assert!(
        !contains(&raw, "OLDCLIPVALUE"),
        "the old plaintext is gone from the file"
    );
    assert!(!contains(&raw, "OLDSNIPVALUE"));
    // Still de-duplicated against the sealed copy.
    clipboard_insert_with_limit(&dir, "OLDCLIPVALUE", 100).unwrap();
    assert_eq!(clipboard_load_with_limit(&dir, 10).unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn without_its_key_the_database_gives_nothing_back() {
    let dir = test_dir("sealed-lost");
    clipboard_insert_with_limit(&dir, "secret", 100).unwrap();
    snippet_insert(&dir, "s", "", "secret", &[]).unwrap();
    super::super::db_key::forget(&dir);
    std::fs::remove_file(dir.join(super::super::db_key::KEY_FILE)).unwrap();

    let error = clipboard_load_with_limit(&dir, 10).unwrap_err().to_string();
    assert!(error.contains("--reset-encrypted-data"), "{error}");
    assert!(snippets_load(&dir).is_err());
    assert!(
        clipboard_insert_with_limit(&dir, "new", 100).is_err(),
        "no new key is made over data sealed with the old one"
    );
    assert!(!dir.join(super::super::db_key::KEY_FILE).exists());

    reset_encrypted_data(&dir).unwrap();
    clipboard_insert_with_limit(&dir, "fresh start", 100).unwrap();
    assert_eq!(
        clipboard_load_with_limit(&dir, 10).unwrap()[0].0,
        "fresh start"
    );
    assert!(snippets_load(&dir).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn file_rows_round_trip_including_non_utf8_names() {
    use std::os::unix::ffi::OsStrExt;
    let dir = test_dir("files-rows");
    let odd = std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"/home/u/caf\xe9.txt"));
    let rows = vec![
        FileRow {
            path: "/home/u/Downloads".into(),
            is_dir: true,
            mtime: 42,
        },
        FileRow {
            path: odd.clone(),
            is_dir: false,
            mtime: 0,
        },
    ];
    files_apply(&dir, &rows, &[], true).unwrap();
    let mut loaded = files_load(&dir);
    loaded.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(loaded.len(), 2);
    assert!(loaded.iter().any(|row| row.path == odd));

    files_apply(&dir, &[], &[odd], false).unwrap();
    assert_eq!(files_load(&dir).len(), 1);
    files_apply(&dir, &[], &[], true).unwrap();
    assert!(files_load(&dir).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn audit_log_keeps_the_newest_rows_per_retention() {
    let dir = test_dir("audit-retention");
    for i in 0..7 {
        audit_insert(&dir, "ext.a", "shell", &format!("run {i}"), "granted", 5).unwrap();
    }
    audit_insert(&dir, "ext.b", "open_url", "https://x", "denied", 5).unwrap();

    let all = audit_recent(&dir, None, 100);
    assert_eq!(all.len(), 5, "pruned to the limit");
    assert_eq!(all[0].extension, "ext.b", "newest first");
    assert_eq!(all[0].outcome, "denied");
    assert_eq!(all[4].detail, "run 3", "the oldest rows went first");

    let only_a = audit_recent(&dir, Some("ext.a"), 100);
    assert_eq!(only_a.len(), 4);
    assert!(only_a.iter().all(|row| row.extension == "ext.a"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn clipboard_added_at_index_exists() {
    let dir = test_dir("clipboard-index");
    let conn = open(&dir).unwrap();

    assert!(index_exists(&conn, "idx_clipboard_added_at"));
    let _ = std::fs::remove_dir_all(dir);
}

fn index_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1",
        params![name],
        |_| Ok(()),
    )
    .is_ok()
}

fn clipboard_count(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
        .unwrap()
}

/// Retention contract: pruning keeps only the newest `limit` rows and
/// drops the older ones, so the table stays bounded.
#[test]
fn clipboard_prune_keeps_only_newest_rows_within_limit() {
    let dir = test_dir("prune-newest");
    {
        let conn = open(&dir).unwrap();
        for i in 1..=105 {
            conn.execute(
                "INSERT INTO clipboard (text, added_at) VALUES (?1, ?2)",
                params![format!("item-{i}"), i],
            )
            .unwrap();
        }
    }

    clipboard_prune(&dir, 100).unwrap();

    let conn = open(&dir).unwrap();
    assert_eq!(clipboard_count(&conn), 100);
    // Rows 1..=5 (the oldest by added_at) were dropped; the newest 100,
    // added_at 6..=105, survive.
    let oldest: i64 = conn
        .query_row("SELECT MIN(added_at) FROM clipboard", [], |row| row.get(0))
        .unwrap();
    assert_eq!(oldest, 6);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn clipboard_prune_with_limit_above_row_count_removes_nothing() {
    let dir = test_dir("prune-noop");
    clipboard_insert_with_limit(&dir, "only", 100).unwrap();

    clipboard_prune(&dir, 100).unwrap();

    let conn = open(&dir).unwrap();
    assert_eq!(clipboard_count(&conn), 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// Legacy txt→SQLite migration deduplicates repeated entries via the
/// UNIQUE constraint on `clipboard.text` (INSERT OR IGNORE skips them).
#[test]
fn migrate_clipboard_deduplicates_duplicate_entries() {
    let dir = test_dir("migrate-clipboard-dedup");
    migrate_clipboard(&dir, &["a".to_string(), "a".to_string(), "b".to_string()]).unwrap();

    let conn = open(&dir).unwrap();
    assert_eq!(clipboard_count(&conn), 2);
    let _ = std::fs::remove_dir_all(dir);
}

/// Same dedup contract for `usage`: `identity` is the PRIMARY KEY, so a
/// duplicated recent identity is ignored and keeps its first count.
#[test]
fn migrate_usage_deduplicates_duplicate_recent_identities() {
    let dir = test_dir("migrate-usage-dedup");
    let mut frequencies = HashMap::new();
    frequencies.insert("x".to_string(), 3u32);
    migrate_usage(
        &dir,
        &["x".to_string(), "x".to_string(), "y".to_string()],
        &frequencies,
    )
    .unwrap();

    let conn = open(&dir).unwrap();
    let (count, x_count): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(MAX(count), 0) FROM usage WHERE identity = 'x'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(x_count, 3);
    assert_eq!(usage_recent(&dir, 10).len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn snippets_crud_operations() {
    let dir = test_dir("snippets-crud");
    assert!(!snippet_has_data(&dir));

    let id = snippet_insert(
        &dir,
        "Greeting",
        ":hi",
        "Hello, world!",
        &["welcome".to_string(), "intro".to_string()],
    )
    .unwrap();
    assert!(snippet_has_data(&dir));

    let loaded = snippets_load(&dir).unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, id);
    assert_eq!(loaded[0].title, "Greeting");
    assert_eq!(loaded[0].prefix, ":hi");
    assert_eq!(loaded[0].content, "Hello, world!");
    assert_eq!(loaded[0].tags, vec!["welcome", "intro"]);

    snippet_update(
        &dir,
        id,
        "Greeting Updated",
        ":hello",
        "Hello, updated world!",
        &["greeting".to_string()],
    )
    .unwrap();

    let updated = snippets_load(&dir).unwrap();
    assert_eq!(updated[0].title, "Greeting Updated");
    assert_eq!(updated[0].prefix, ":hello");
    assert_eq!(updated[0].content, "Hello, updated world!");
    assert_eq!(updated[0].tags, vec!["greeting"]);

    snippet_delete(&dir, id).unwrap();
    assert!(!snippet_has_data(&dir));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn migrate_snippets_creates_valid_rows() {
    let dir = test_dir("snippets-migrate");
    let entries = vec![
        (
            "Snippet 1".to_string(),
            "echo 1".to_string(),
            vec!["tag1".to_string()],
        ),
        ("Snippet 2".to_string(), "echo 2".to_string(), vec![]),
    ];

    migrate_snippets(&dir, &entries).unwrap();
    assert!(snippet_has_data(&dir));

    let loaded = snippets_load(&dir).unwrap();
    assert_eq!(loaded.len(), 2);
    assert_eq!(loaded[0].title, "Snippet 1");
    assert_eq!(loaded[0].content, "echo 1");
    assert_eq!(loaded[0].tags, vec!["tag1"]);
    assert_eq!(loaded[1].title, "Snippet 2");
    assert_eq!(loaded[1].content, "echo 2");
    assert!(loaded[1].tags.is_empty());

    let _ = std::fs::remove_dir_all(dir);
}

/// R1.7: schema 7 stored `Clipboard:<text>`-style identities in plaintext.
/// The 7→8 migration drops those rows and keeps the rest.
#[test]
fn migrate_7_to_8_drops_legacy_private_usage_rows() {
    let dir = test_dir("migrate-7-8");
    std::fs::create_dir_all(&dir).unwrap();
    {
        let conn = Connection::open(dir.join("zeshicast.db")).unwrap();
        open(&dir).unwrap();
        let conn2 = open(&dir).unwrap();
        conn2
            .execute_batch(
                "INSERT INTO usage (identity, last_used, count) VALUES
                    ('clipboard:secret text', 1, 1),
                    ('Clipboard:secret text', 2, 1),
                    ('snippet:Bank PIN', 3, 1),
                    ('calculator:1+1 = 2', 4, 1),
                    ('app:firefox', 5, 1);",
            )
            .unwrap();
        // Pretend to be a version-7 database: no urgency column yet.
        conn.execute_batch("ALTER TABLE notifications DROP COLUMN urgency;")
            .unwrap();
        conn.execute_batch("PRAGMA user_version = 7;").unwrap();
        drop(conn);
    }
    let conn = open(&dir).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
    let rows: Vec<String> = conn
        .prepare("SELECT identity FROM usage ORDER BY last_used")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    assert_eq!(rows, vec!["app:firefox".to_string()]);
    let _ = std::fs::remove_dir_all(dir);
}

/// P2-2: typed text from schema 10 is dropped, with no trace in the files.
#[test]
fn migrate_10_to_11_drops_typed_text() {
    let dir = test_dir("migrate-10-11");
    std::fs::create_dir_all(&dir).unwrap();
    {
        let conn = open(&dir).unwrap();
        conn.execute_batch(
            "INSERT INTO usage (identity, last_used, count) VALUES
                ('shell:curl -H topsecret', 1, 1),
                ('ai:ask ai: topsecret', 2, 1),
                ('translate:translate: topsecret', 3, 1),
                ('web search:search web for \"topsecret\"', 4, 1),
                ('app:firefox', 5, 1);
             PRAGMA user_version = 10;",
        )
        .unwrap();
    }
    let conn = open(&dir).unwrap();
    let rows: Vec<String> = conn
        .prepare("SELECT identity FROM usage")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_>>()
        .unwrap();
    assert_eq!(rows, vec!["app:firefox".to_string()]);
    for entry in std::fs::read_dir(&dir).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(!bytes.windows(9).any(|window| window == b"topsecret"));
    }
    drop(conn);
    let _ = std::fs::remove_dir_all(dir);
}

/// P2-11: the import of `recent.txt` leaves private identities out.
#[test]
fn migrate_usage_skips_private_identities() {
    let dir = test_dir("migrate-usage-private");
    let recent = ["Clipboard:secret".to_string(), "App:Firefox".to_string()];
    migrate_usage(&dir, &recent, &HashMap::new()).unwrap();
    assert_eq!(usage_recent(&dir, 10), vec!["App:Firefox".to_string()]);
    let _ = std::fs::remove_dir_all(dir);
}

/// R1.7: `usage` is capped (LRU) so it cannot grow without bound.
#[test]
fn usage_record_drops_the_oldest_rows_beyond_the_cap() {
    let dir = test_dir("usage-cap");
    let conn = open(&dir).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    for i in 0..MAX_USAGE_ROWS + 5 {
        tx.execute(
            "INSERT INTO usage (identity, last_used, count) VALUES (?1, ?2, 1)",
            params![format!("app:{i}"), i],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    drop(conn);

    usage_record(&dir, "app:newest").unwrap();
    let conn = open(&dir).unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM usage", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, MAX_USAGE_ROWS);
    let dropped: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM usage WHERE identity = 'app:0'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(dropped, 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// R1.7: clearing clipboard history also clears its `usage` rows.
#[test]
fn clipboard_clear_removes_clipboard_usage_rows() {
    let dir = test_dir("clipboard-clear-usage");
    clipboard_insert_with_limit(&dir, "secret", 100).unwrap();
    let (_, cipher) = open_keyed(&dir).unwrap();
    let identity =
        super::super::crypto::usage_identity("Clipboard", "secret", Some(&cipher)).unwrap();
    usage_record(&dir, &identity).unwrap();
    usage_record(&dir, "app:firefox").unwrap();
    assert!(usage_recent(&dir, 10).iter().any(|id| id == &identity));

    clipboard_clear(&dir).unwrap();
    let recent = usage_recent(&dir, 10);
    assert!(!recent.iter().any(|id| id == &identity));
    assert!(recent.iter().any(|id| id == "app:firefox"));
    let _ = std::fs::remove_dir_all(dir);
}

fn file_rows(count: usize, tag: &str) -> Vec<FileRow> {
    (0..count)
        .map(|i| FileRow {
            path: format!("/{tag}/{i}").into(),
            is_dir: false,
            mtime: i as i64,
        })
        .collect()
}

fn raw_connection(dir: &Path) -> Connection {
    Connection::open(dir.join(DB_FILE)).unwrap()
}

fn clipboard_texts(dir: &Path) -> Vec<String> {
    clipboard_load_with_limit(dir, 100)
        .unwrap()
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

#[test]
fn a_file_index_rebuild_counts_only_once_its_last_chunk_lands() {
    let dir = test_dir("files-chunks");
    let rows = file_rows(FILE_WRITE_BATCH * 2 + 7, "a");

    let mut interleaved = false;
    files_apply_paced(&dir, &rows, &[], true, |_| {
        // Other jobs get the worker between chunks of a long rebuild.
        clipboard_insert_with_limit(&dir, "copied mid-rebuild", 10).unwrap();
        interleaved = true;
        // ...and the daemon dies here.
        ControlFlow::Break(())
    })
    .unwrap();
    assert!(interleaved);
    let stored: i64 = raw_connection(&dir)
        .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        usize::try_from(stored).unwrap(),
        FILE_WRITE_BATCH,
        "only the first chunk landed"
    );
    assert!(files_load(&dir).is_empty(), "a partial index is rebuilt");

    files_apply(&dir, &rows, &[], true).unwrap();
    assert_eq!(files_load(&dir).len(), rows.len());

    // A one-transaction incremental write keeps the table complete.
    files_apply(&dir, &file_rows(3, "b"), &[], false).unwrap();
    assert_eq!(files_load(&dir).len(), rows.len() + 3);

    // One that spans chunks and dies midway does not.
    files_apply_paced(
        &dir,
        &file_rows(FILE_WRITE_BATCH + 1, "c"),
        &[],
        false,
        |_| ControlFlow::Break(()),
    )
    .unwrap();
    assert!(files_load(&dir).is_empty());
    // Nor does a later incremental write mark a partial table complete.
    files_apply(&dir, &file_rows(FILE_WRITE_BATCH + 1, "d"), &[], false).unwrap();
    assert!(files_load(&dir).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_file_index_written_before_the_marker_existed_is_complete() {
    let dir = test_dir("files-marker-migration");
    {
        let conn = open(&dir).unwrap();
        conn.execute_batch(
            "INSERT INTO files (path, name_lower, is_dir, mtime) VALUES (X'2F61', 'a', 0, 0);
             DELETE FROM meta WHERE key = 'files_complete';
             PRAGMA user_version = 9;",
        )
        .unwrap();
    }
    assert_eq!(files_load(&dir).len(), 1);

    let empty = test_dir("files-marker-migration-empty");
    open(&empty)
        .unwrap()
        .execute_batch("PRAGMA user_version = 9;")
        .unwrap();
    let conn = open(&empty).unwrap();
    assert_eq!(schema_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
    assert!(meta_get(&conn, FILES_COMPLETE_KEY).is_none());
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(empty);
}

#[test]
fn a_panicking_job_is_an_error_and_resets_the_connection() {
    let dir = test_dir("job-panic");
    let error = run_job(&dir, |store| -> Result<()> {
        store.connection()?;
        panic!("a job failed on purpose");
    })
    .unwrap_err();
    assert!(error.to_string().contains("storage worker"), "{error}");
    assert!(run_job(&dir, |store| Ok(store.conn.is_none())).unwrap());
    clipboard_insert_with_limit(&dir, "still works", 10).unwrap();
    assert_eq!(clipboard_texts(&dir), ["still works"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn storage_called_from_a_storage_job_fails_instead_of_deadlocking() {
    let dir = test_dir("reentrant");
    let inner = dir.clone();
    let outcome = run_job(&dir, move |_| Ok(run_job(&inner, |_| Ok(())).is_err()));
    if cfg!(debug_assertions) {
        // The debug_assert fires on the worker and fails the outer job.
        assert!(outcome.is_err());
    } else {
        assert!(outcome.unwrap(), "the inner call returned an error");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn closing_a_busy_worker_connection_reports_the_timeout() {
    let dir = test_dir("busy-worker");
    let sender = worker_for(&dir).unwrap();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    sender
        .send(Box::new(move |_: &mut Store| {
            let _ = release_rx.recv();
        }))
        .unwrap();
    assert!(!close_connection(&sender, Duration::from_millis(20)));
    release_tx.send(()).unwrap();
    assert!(close_connection(&sender, Duration::from_secs(5)));
    let _ = std::fs::remove_dir_all(dir);
}

/// A CLI import renames the config dir under the daemon: the worker must
/// write to the new database, not follow the old file into the backup.
#[test]
fn a_config_dir_swapped_underneath_is_reopened() {
    let dir = test_dir("swapped");
    clipboard_insert_with_limit(&dir, "before", 100).unwrap();

    for round in 1..=2_i64 {
        let backup = dir.with_extension(format!("backup-{round}"));
        std::fs::rename(&dir, &backup).unwrap();
        // The imported config: a database (plaintext row) without a key.
        raw_connection_after_open(&dir)
            .execute(
                "INSERT INTO clipboard (text, added_at) VALUES (?1, 1)",
                params![format!("imported-{round}")],
            )
            .unwrap();

        clipboard_insert_with_limit(&dir, &format!("after-{round}"), 100).unwrap();

        let mut texts = clipboard_texts(&dir);
        texts.sort();
        assert_eq!(
            texts,
            [format!("after-{round}"), format!("imported-{round}")]
        );
        assert!(
            dir.join(super::super::db_key::KEY_FILE).exists(),
            "the new database got its own key, not the cached old one"
        );
        let in_backup: i64 = raw_connection(&backup)
            .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
            .unwrap();
        // Round 1 moved "before" aside, round 2 "imported-1" and "after-1".
        assert_eq!(in_backup, round, "nothing new was written to the backup");
        let _ = std::fs::remove_dir_all(backup);
    }
    let _ = std::fs::remove_dir_all(dir);
}

fn raw_connection_after_open(dir: &Path) -> Connection {
    drop(open(dir).unwrap());
    raw_connection(dir)
}

#[test]
fn a_recopied_text_is_the_newest_even_within_one_second() {
    let dir = test_dir("recopy-order");
    for text in ["A", "B", "A"] {
        clipboard_insert_with_limit(&dir, text, 100).unwrap();
    }
    // Copied A, B, A within the same second.
    raw_connection(&dir)
        .execute("UPDATE clipboard SET added_at = 1000", [])
        .unwrap();
    assert_eq!(clipboard_texts(&dir), ["A", "B"]);
    clipboard_prune(&dir, 1).unwrap();
    assert_eq!(
        clipboard_texts(&dir),
        ["A"],
        "prune kept the re-copied text"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_unreadable_clipboard_row_is_skipped_not_fatal() {
    let dir = test_dir("clipboard-corrupt");
    for text in ["one", "two", "three"] {
        clipboard_insert_with_limit(&dir, text, 100).unwrap();
    }
    raw_connection(&dir)
        .execute_batch(
            "UPDATE clipboard SET text = X'00' WHERE id = (SELECT id FROM clipboard ORDER BY id LIMIT 1 OFFSET 1);
             INSERT INTO clipboard (text, text_hash, added_at) VALUES (X'01', X'02', 'not a time');",
        )
        .unwrap();
    assert_eq!(clipboard_texts(&dir), ["three", "one"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_unreadable_notification_row_is_skipped_not_fatal() {
    let dir = test_dir("notifications-corrupt");
    for id in 1..=3 {
        let row = NotificationRow {
            id,
            app_name: "App".to_string(),
            summary: format!("summary {id}"),
            body: None,
            received_at: u64::from(id),
            critical: false,
        };
        notification_save(&dir, &row, 10).unwrap();
    }
    raw_connection(&dir)
        .execute_batch(
            "UPDATE notifications SET summary = X'00' WHERE id = 2;
             UPDATE notifications SET app_name = X'FF' WHERE id = 3;",
        )
        .unwrap();
    let loaded = notifications_load(&dir, 10).unwrap();
    assert_eq!(loaded.iter().map(|row| row.id).collect::<Vec<_>>(), [1]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn legacy_rows_migrated_after_a_keyed_job_are_still_sealed() {
    let dir = test_dir("migrate-after-keyed");
    clipboard_insert_with_limit(&dir, "first", 100).unwrap();
    migrate_clipboard(&dir, &["LEGACYCLIP".to_string()]).unwrap();
    assert!(
        clipboard_texts(&dir)
            .iter()
            .any(|text| text == "LEGACYCLIP")
    );

    migrate_snippets(
        &dir,
        &[("Old".to_string(), "LEGACYSNIP".to_string(), Vec::new())],
    )
    .unwrap();
    assert_eq!(snippets_load(&dir).unwrap()[0].content, "LEGACYSNIP");

    let raw = raw_database(&dir);
    assert!(!contains(&raw, "LEGACYCLIP") && !contains(&raw, "LEGACYSNIP"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn marking_the_legacy_migration_checkpoints_the_wal() {
    let dir = test_dir("legacy-checkpoint");
    mark_legacy_migrated(&dir).unwrap();
    // Only the main file, not the WAL: the row reached it.
    let main = std::fs::read(dir.join(DB_FILE)).unwrap();
    assert!(contains(&main, LEGACY_MIGRATED_KEY));
    assert!(legacy_migrated(&dir));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn failing_to_restrict_the_database_is_reported_not_swallowed() {
    // The failure used to disappear into `let _ =`; now it reaches the
    // caller, which logs it.
    assert!(
        secure_database_permissions(Path::new("/nonexistent/zeshicast.db")).is_err(),
        "a missing file is an error"
    );

    let dir = test_dir("db-permissions");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("zeshicast.db");
    std::fs::write(&file, b"").unwrap();
    assert!(secure_database_permissions(&file).is_ok());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    std::fs::remove_dir_all(&dir).ok();
}

fn usage_event(category: &str, value: &str, identity: Option<&str>) -> UsageEvent {
    UsageEvent {
        identity: identity.map(str::to_string),
        category: category.to_string(),
        value: value.to_string(),
        fallback: format!("{}:{value}", category.to_lowercase()),
    }
}

/// R4.2: a queued write goes through the same worker queue as the reads,
/// so the next blocking read for that config dir already sees it.
#[test]
fn a_queued_write_is_visible_to_the_next_blocking_read() {
    let dir = test_dir("queued-visible");
    clipboard_insert_entry_in_background(&dir, "queued copy", Some(("text/html", b"<b>q</b>")), 10)
        .unwrap();
    usage_record_event_in_background(&dir, usage_event("App", "firefox", Some("app:firefox")))
        .unwrap();
    let row = NotificationRow {
        id: 4,
        app_name: "Mail".to_string(),
        summary: "queued".to_string(),
        body: Some("body".to_string()),
        received_at: 10,
        critical: false,
    };
    notification_save_in_background(&dir, &row, 10).unwrap();

    assert_eq!(
        clipboard_load_with_limit(&dir, 10).unwrap()[0].0,
        "queued copy"
    );
    assert_eq!(
        clipboard_extra(&dir, "queued copy").unwrap(),
        Some(("text/html".to_string(), b"<b>q</b>".to_vec()))
    );
    assert_eq!(usage_recent(&dir, 10), vec!["app:firefox".to_string()]);
    assert_eq!(notifications_load(&dir, 10).unwrap(), vec![row]);

    notification_delete_in_background(&dir, 4).unwrap();
    assert!(notifications_load(&dir, 10).unwrap().is_empty());
    notification_save_in_background(
        &dir,
        &NotificationRow {
            id: 5,
            ..notifications_row()
        },
        10,
    )
    .unwrap();
    notifications_clear_in_background(&dir).unwrap();
    assert!(notifications_load(&dir, 10).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

fn notifications_row() -> NotificationRow {
    NotificationRow {
        id: 1,
        app_name: "App".to_string(),
        summary: "s".to_string(),
        body: None,
        received_at: 1,
        critical: false,
    }
}

/// R4.2: queueing never waits for the worker, even while it is stuck in
/// a long job (here one that waits for the test to let it go).
#[test]
fn queueing_a_write_does_not_wait_for_a_busy_worker() {
    let dir = test_dir("queued-busy");
    let (release_tx, release_rx) = mpsc::channel::<()>();
    submit(&dir, "hold the worker", move |_| {
        let _ = release_rx.recv();
        Ok(())
    })
    .unwrap();

    let (done_tx, done_rx) = mpsc::channel();
    let queuing_dir = dir.clone();
    std::thread::spawn(move || {
        let queued = clipboard_insert_entry_in_background(&queuing_dir, "while busy", None, 10)
            .and_then(|()| {
                usage_record_event_in_background(
                    &queuing_dir,
                    usage_event("App", "x", Some("app:x")),
                )
            })
            .and_then(|()| notifications_clear_in_background(&queuing_dir));
        let _ = done_tx.send(queued.is_ok());
    });
    // A generous bound only so a regression fails instead of hanging; the
    // worker stays blocked the whole time.
    assert_eq!(done_rx.recv_timeout(Duration::from_secs(10)), Ok(true));

    release_tx.send(()).unwrap();
    assert_eq!(
        clipboard_load_with_limit(&dir, 10).unwrap()[0].0,
        "while busy"
    );
    assert_eq!(usage_recent(&dir, 10), vec!["app:x".to_string()]);
    let _ = std::fs::remove_dir_all(dir);
}

/// R4.2: a queued write that fails is logged on the worker; the queue
/// carries on with the next job.
#[test]
fn a_failing_queued_write_does_not_stop_the_queue() {
    let dir = test_dir("queued-failure");
    submit(&dir, "fail on purpose", |_| {
        Err(rusqlite::Error::InvalidParameterName("test".to_string()))
    })
    .unwrap();
    usage_record_event_in_background(&dir, usage_event("App", "y", Some("app:y"))).unwrap();
    assert_eq!(usage_recent(&dir, 10), vec!["app:y".to_string()]);
    let _ = std::fs::remove_dir_all(dir);
}

/// R4.2 + R1.7: a private row whose identity the caller could not name is
/// keyed on the worker: the key lookup (the keyring, in the app) never
/// runs on the calling thread, and the key it found is then known
/// without I/O.
#[test]
fn a_usage_identity_needing_the_key_is_derived_on_the_worker() {
    let dir = test_dir("usage-key-on-worker");
    let cipher = Arc::new(Cipher::new(&[9; super::super::crypto::KEY_LEN]));
    let expected =
        super::super::crypto::usage_identity("Clipboard", "secret", Some(&cipher)).unwrap();
    assert!(usage_cipher(&dir).is_none());

    let caller = std::thread::current().id();
    let (looked_up_tx, looked_up_rx) = mpsc::channel();
    let found = Arc::clone(&cipher);
    usage_record_event_in_background_with(
        &dir,
        usage_event("Clipboard", "secret", None),
        move |_, _| {
            let _ = looked_up_tx.send(std::thread::current().id());
            Some(found)
        },
    )
    .unwrap();

    assert_eq!(usage_recent(&dir, 10), vec![expected]);
    assert_ne!(looked_up_rx.recv().unwrap(), caller);
    assert!(usage_cipher(&dir).is_some_and(|known| Arc::ptr_eq(&known, &cipher)));
    let _ = std::fs::remove_dir_all(dir);
}

/// Without a key the private row keeps only its category, never the
/// value (R1.7), and nothing is published.
#[test]
fn a_usage_identity_without_a_key_keeps_only_the_category() {
    let dir = test_dir("usage-no-key");
    let identity = usage_record_event(&dir, usage_event("Snippet", "secret body", None)).unwrap();
    // The test key store is the file; a fresh dir has none.
    assert_eq!(identity, "snippet");
    assert!(usage_cipher(&dir).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// The worker publishes the key a keyed job found, and drops it with the
/// connection, so the main thread never uses a key of a replaced file.
#[test]
fn the_usage_key_follows_the_open_connection() {
    let dir = test_dir("usage-key-published");
    clipboard_insert_with_limit(&dir, "x", 10).unwrap();
    assert!(usage_cipher(&dir).is_some());
    invalidate_connection(&dir);
    assert!(usage_cipher(&dir).is_none());
    let _ = std::fs::remove_dir_all(dir);
}

/// M1: shutdown waits for the queued writes, and gives up on a stuck worker
/// instead of hanging the exit.
#[test]
fn flush_waits_for_queued_writes_and_gives_up_on_a_stuck_worker() {
    let dir = test_dir("flush");
    assert!(flush(&dir, Duration::ZERO), "no worker, nothing queued");

    let (release_tx, release_rx) = mpsc::channel::<()>();
    submit(&dir, "hold the worker", move |_| {
        let _ = release_rx.recv();
        Ok(())
    })
    .unwrap();
    clipboard_insert_entry_in_background(&dir, "before exit", None, 10).unwrap();
    assert!(!flush(&dir, Duration::from_millis(20)));

    release_tx.send(()).unwrap();
    assert!(flush(&dir, Duration::from_secs(10)));
    // Read the file directly, not through the worker queue, as the next
    // process would.
    let conn = Connection::open(dir.join(DB_FILE)).unwrap();
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM clipboard", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    invalidate_connection(&dir);
    let _ = std::fs::remove_dir_all(dir);
}

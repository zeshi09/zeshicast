use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const EXPORT_SECRETS_PREFERENCE_KEY: &str = "export_include_secrets";
const EXPORT_HISTORY_PREFERENCE_KEY: &str = "export_include_history";

/// Resolve the `--include-history` CLI flag against the global preferences.
///
/// Clipboard/usage history (`zeshicast.db`, `calc_history.json`) is *not*
/// exported by default: a "safe" export is meant to be shareable (M-12).
pub fn resolve_include_history(
    cli_flag: Option<bool>,
    preferences: &HashMap<String, String>,
) -> bool {
    cli_flag.unwrap_or_else(|| {
        preference_enabled_value(preferences, EXPORT_HISTORY_PREFERENCE_KEY, false)
    })
}

/// Resolve the `--include-secrets` CLI flag against the global preferences.
/// An explicit CLI value wins; without one the `export_include_secrets`
/// preference decides (missing/unparseable preference means secrets excluded).
pub fn resolve_include_secrets(
    cli_flag: Option<bool>,
    preferences: &HashMap<String, String>,
) -> bool {
    cli_flag.unwrap_or_else(|| {
        preference_enabled_value(preferences, EXPORT_SECRETS_PREFERENCE_KEY, false)
    })
}

/// Load the global preferences.toml used by CLI export resolution.
pub fn load_global_preferences(config_dir: &Path) -> HashMap<String, String> {
    load_preferences_or_default(&config_dir.join("preferences.toml"))
}

/// Whether the boolean preference `key` is on; `default_value` when it is
/// missing or not a recognisable boolean.
pub(crate) fn preference_enabled_value(
    preferences: &HashMap<String, String>,
    key: &str,
    default_value: bool,
) -> bool {
    preferences
        .get(key)
        .and_then(|value| match value.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Some(true),
            "false" | "no" | "off" | "0" => Some(false),
            _ => None,
        })
        .unwrap_or(default_value)
}

pub(crate) fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Changes one of the files the daemon keeps a copy of. The file is read again
/// right before the write, so an import or a hand edit made since the last load
/// survives: only `change` is applied on top of it. Returns what was written,
/// which the caller takes as its new copy; on an error it keeps the old one.
pub(crate) fn update_stored<T>(
    path: &Path,
    read: fn(&Path) -> io::Result<T>,
    write: fn(&Path, &T) -> io::Result<()>,
    change: impl FnOnce(&mut T),
) -> io::Result<T> {
    let mut content = read(path)?;
    change(&mut content);
    write(path, &content)?;
    Ok(content)
}

pub(crate) fn load_aliases(path: &Path) -> HashMap<String, String> {
    read_aliases(path).unwrap_or_default()
}

pub(crate) fn read_aliases(path: &Path) -> io::Result<HashMap<String, String>> {
    Ok(read_lines(path)?
        .into_iter()
        .filter_map(|line| {
            let (alias, target) = line.split_once('=')?;
            let alias = normalize_alias(alias.trim());
            if alias.is_empty() {
                return None;
            }
            Some((alias, target.trim().to_string()))
        })
        .collect())
}

/// Rewrite aliases.txt from the in-memory map. A whole-file write is what makes
/// alias edits (replace, remove) durable without leaving duplicate lines behind.
pub(crate) fn save_aliases(path: &Path, aliases: &HashMap<String, String>) -> io::Result<()> {
    let mut entries: Vec<(&String, &String)> = aliases.iter().collect();
    entries.sort();
    let mut content = String::new();
    for (alias, target) in entries {
        content.push_str(&format!(
            "{alias} = {target}
"
        ));
    }
    write_file_atomic(path, content.as_bytes(), 0o600)
}

pub(crate) fn load_pins(path: &Path) -> HashSet<String> {
    read_pins(path).unwrap_or_default()
}

pub(crate) fn read_pins(path: &Path) -> io::Result<HashSet<String>> {
    Ok(read_lines(path)?
        .into_iter()
        .map(|line| line.to_lowercase())
        .collect())
}

pub(crate) fn save_pins(path: &Path, pins: &HashSet<String>) -> io::Result<()> {
    let mut lines: Vec<String> = pins.iter().cloned().collect();
    lines.sort();
    write_lines(path, &lines)
}

/// A command, script or extension binary the user can switch off. The name as
/// written, not the `--cmd` slug, and the extension it came from: two
/// extensions may each bring a "Status".
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryKey {
    /// The extension's id; empty for the user's own entries.
    extension: String,
    /// `Command`, `Script` or `Binary`.
    kind: String,
    name: String,
}

impl EntryKey {
    pub(crate) fn new(extension: Option<&str>, kind: &str, name: &str) -> Self {
        Self {
            extension: extension.unwrap_or_default().to_string(),
            kind: kind.to_string(),
            name: name.to_string(),
        }
    }
}

/// `disabled.txt`: one `["extension","kind","name"]` array per line, so no
/// character in a name can be mistaken for a separator.
pub(crate) fn load_disabled(path: &Path) -> HashSet<EntryKey> {
    read_disabled(path).unwrap_or_default()
}

pub(crate) fn read_disabled(path: &Path) -> io::Result<HashSet<EntryKey>> {
    Ok(read_lines(path)?
        .into_iter()
        .filter_map(|line| {
            let [extension, kind, name] = serde_json::from_str::<[String; 3]>(&line).ok()?;
            Some(EntryKey {
                extension,
                kind,
                name,
            })
        })
        .collect())
}

pub(crate) fn save_disabled(path: &Path, disabled: &HashSet<EntryKey>) -> io::Result<()> {
    let mut keys: Vec<&EntryKey> = disabled.iter().collect();
    keys.sort();
    let lines: Vec<String> = keys
        .into_iter()
        .map(|key| serde_json::json!([key.extension, key.kind, key.name]).to_string())
        .collect();
    write_lines(path, &lines)
}

pub(crate) fn normalize_alias(alias: &str) -> String {
    alias
        .trim()
        .to_lowercase()
        .chars()
        .filter(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch.is_ascii_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn write_preferences(
    path: &Path,
    preferences: &HashMap<String, String>,
) -> io::Result<()> {
    let mut content = String::new();
    let mut keys: Vec<&str> = preferences.keys().map(|k| k.as_str()).collect();
    keys.sort();
    for key in keys {
        let value = &preferences[key];
        let escaped = escape_toml_string(value);
        content.push_str(&format!("{} = \"{escaped}\"\n", toml_key(key)));
    }
    write_file_atomic(path, content.as_bytes(), 0o600)
}

/// A key as it should be written: bare when it can be, quoted and escaped
/// otherwise. A key containing a newline or `"` used to be written raw, so it
/// either produced an invalid file or spilled into a second assignment
/// (N-10).
fn toml_key(key: &str) -> String {
    let is_bare = !key.is_empty()
        && key.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        });
    if is_bare {
        key.to_string()
    } else {
        format!("\"{}\"", escape_toml_string(key))
    }
}

/// Escape a value for a TOML basic string (M-10).
///
/// Writing a bare newline, carriage return or control byte used to produce an
/// invalid file, and the next load then saw *no* preferences at all.
fn escape_toml_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            control if (control as u32) < 0x20 || control == '\u{7f}' => {
                escaped.push_str(&format!("\\u{:04X}", control as u32));
            }
            other => escaped.push(other),
        }
    }
    escaped
}

/// Load `preferences.toml`, reporting corruption instead of silently ignoring it.
///
/// A missing file is not an error (first run). Anything else — unreadable or
/// unparseable — is returned to the caller so it can refuse to overwrite a file
/// it could not read (M-10).
pub(crate) fn load_preferences(path: &Path) -> io::Result<HashMap<String, String>> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(HashMap::new()),
        Err(error) => return Err(error),
    };
    let table = content.parse::<toml::Table>().map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {error}", path.display()),
        )
    })?;

    Ok(table
        .iter()
        .filter_map(|(key, value)| toml_value_string(value).map(|value| (key.clone(), value)))
        .collect())
}

/// Best-effort variant for callers that only want a view of the preferences
/// (fonts, CLI defaults): log and fall back to the defaults.
pub(crate) fn load_preferences_or_default(path: &Path) -> HashMap<String, String> {
    match load_preferences(path) {
        Ok(preferences) => preferences,
        Err(error) => {
            log::warn!("failed to read preferences: {error}");
            HashMap::new()
        }
    }
}

/// Load preferences and, when the file is corrupt, keep a timestamped copy
/// before returning the defaults.
///
/// The bool is `false` when the file was corrupt: the caller must then refuse to
/// write, so a single bad edit cannot erase every preference (M-10).
pub(crate) fn load_preferences_with_backup(path: &Path) -> (HashMap<String, String>, bool) {
    match load_preferences(path) {
        Ok(preferences) => (preferences, true),
        Err(error) => {
            let backup = back_up_corrupt_file(path);
            match backup {
                Ok(Some(backup)) => log::warn!(
                    "failed to read preferences: {error}; using defaults and refusing to write (backup: {})",
                    backup.display()
                ),
                Ok(None) => log::warn!(
                    "failed to read preferences: {error}; using defaults and refusing to write (backup not needed)"
                ),
                Err(backup_error) => log::warn!(
                    "failed to read preferences: {error}; using defaults and refusing to write (backup failed: {backup_error})"
                ),
            }
            (HashMap::new(), false)
        }
    }
}

/// Copy a corrupt file aside as `<name>.bad-<ts>`, leaving the original in place
/// so the user can repair it. Returns `None` when the file is already gone, and
/// keeps only the first backup per file to avoid piling up snapshots.
pub(crate) fn back_up_corrupt_file(path: &Path) -> io::Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "preferences.toml".to_string());
    let prefix = format!("{name}.bad-");
    if let Ok(entries) = fs::read_dir(parent)
        && entries.flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(prefix.as_str())
        })
    {
        return Ok(None);
    }

    let backup = path.with_file_name(format!("{name}.bad-{}", unix_now()));
    fs::copy(path, &backup)?;
    Ok(Some(backup))
}

pub(crate) fn load_frequencies(path: &Path) -> HashMap<String, u32> {
    load_lines(path)
        .into_iter()
        .filter_map(|line| {
            let (identity, count) = line.rsplit_once(':')?;
            let count = count.parse::<u32>().ok()?;
            Some((identity.to_string(), count))
        })
        .collect()
}

pub(crate) fn toml_value_string(value: &toml::Value) -> Option<String> {
    match value {
        toml::Value::String(value) => Some(value.trim().to_string()),
        toml::Value::Integer(value) => Some(value.to_string()),
        toml::Value::Float(value) => Some(value.to_string()),
        toml::Value::Boolean(value) => Some(value.to_string()),
        _ => None,
    }
}

pub(crate) fn load_lines(path: &Path) -> Vec<String> {
    read_lines(path).unwrap_or_default()
}

/// Like [`load_lines`], for a caller about to rewrite the file: only a missing
/// file is empty, an unreadable one must not be replaced.
fn read_lines(path: &Path) -> io::Result<Vec<String>> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };

    Ok(content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect())
}

pub(crate) fn write_lines(path: &Path, lines: &[String]) -> io::Result<()> {
    let mut content = Vec::new();
    for line in lines {
        writeln!(&mut content, "{line}")?;
    }
    write_file_atomic(path, &content, 0o600)
}

pub(crate) fn write_file_atomic(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::other("path has no file name"))?
        .to_string_lossy();

    let mut temp_file = tempfile::Builder::new()
        .prefix(&format!(".{file_name}.tmp-"))
        .tempfile_in(parent)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temp_file
            .as_file_mut()
            .set_permissions(fs::Permissions::from_mode(mode))?;
    }

    temp_file.write_all(content)?;
    temp_file.as_file_mut().sync_all()?;
    temp_file.persist(path).map_err(|e| e.error)?;
    sync_parent_dir(parent)?;
    Ok(())
}

fn sync_parent_dir(parent: &Path) -> io::Result<()> {
    fs::File::open(parent)?.sync_all()
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(feature = "gui")]
pub(crate) fn format_time_ago(ts: i64) -> String {
    let now = unix_now();
    let delta = now.saturating_sub(ts);
    if delta < 60 {
        "just now".to_string()
    } else if delta < 3600 {
        format!("{} min ago", delta / 60)
    } else if delta < 86400 {
        format!("{} h ago", delta / 3600)
    } else {
        format!("{} d ago", delta / 86400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "zeshicast-{name}-{}-{}",
            std::process::id(),
            unix_now()
        ))
    }

    #[test]
    fn preference_keys_are_escaped_not_injected() {
        let dir = test_dir("preferences-keys");
        let path = dir.join("preferences.toml");
        let injected = "evil\nai_model".to_string();
        let quoted = "we\"ird".to_string();
        write_preferences(
            &path,
            &HashMap::from([
                (injected.clone(), "x".to_string()),
                (quoted.clone(), "y".to_string()),
                ("plain_key".to_string(), "z".to_string()),
            ]),
        )
        .unwrap();

        let loaded = load_preferences(&path).expect("escaped keys must parse");
        assert_eq!(loaded.len(), 3, "a key must not inject another assignment");
        assert_eq!(loaded.get(&injected).map(String::as_str), Some("x"));
        assert_eq!(loaded.get(&quoted).map(String::as_str), Some("y"));
        assert_eq!(loaded.get("plain_key").map(String::as_str), Some("z"));
        assert!(!loaded.contains_key("ai_model"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn resolve_include_secrets_preference_true_without_flag_includes_secrets() {
        let preferences = HashMap::from([(
            EXPORT_SECRETS_PREFERENCE_KEY.to_string(),
            "true".to_string(),
        )]);
        assert!(resolve_include_secrets(None, &preferences));
    }

    #[test]
    fn resolve_include_secrets_explicit_flag_overrides_preference() {
        let preferences = HashMap::from([(
            EXPORT_SECRETS_PREFERENCE_KEY.to_string(),
            "true".to_string(),
        )]);
        assert!(!resolve_include_secrets(Some(false), &preferences));
        assert!(resolve_include_secrets(Some(true), &preferences));
    }

    #[test]
    fn resolve_include_secrets_defaults_to_excluded() {
        assert!(!resolve_include_secrets(None, &HashMap::new()));
        // Unparseable preference values fall back to excluded as well.
        let garbage = HashMap::from([(
            EXPORT_SECRETS_PREFERENCE_KEY.to_string(),
            "maybe".to_string(),
        )]);
        assert!(!resolve_include_secrets(None, &garbage));
    }

    #[cfg(unix)]
    #[test]
    fn write_preferences_creates_0600_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = test_dir("preferences-mode");
        let path = dir.join("preferences.toml");
        write_preferences(
            &path,
            &HashMap::from([("ai_api_key".to_string(), "secret".to_string())]),
        )
        .unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn preference_value_with_newline_round_trips() {
        let dir = test_dir("preferences-escape");
        let path = dir.join("preferences.toml");
        let value = "one\ntwo\ttabbed\rreturn \"quoted\" \\ backslash \u{7}\u{8}".to_string();
        write_preferences(
            &path,
            &HashMap::from([("ai_prompt".to_string(), value.clone())]),
        )
        .unwrap();

        // The raw file must stay single-line: a literal newline used to make the
        // whole file invalid TOML, and the next load then saw no preferences at
        // all (M-10).
        let raw = fs::read_to_string(&path).unwrap();
        assert_eq!(raw.lines().count(), 1, "raw file: {raw:?}");
        assert!(raw.contains("\\n") && raw.contains("\\t") && raw.contains("\\r"));
        assert!(raw.contains("\\u0007") && raw.contains("\\u0008"));

        let loaded = load_preferences(&path).expect("escaped file must parse");
        assert_eq!(loaded.get("ai_prompt"), Some(&value));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_preferences_are_backed_up_not_overwritten() {
        let dir = test_dir("preferences-corrupt");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("preferences.toml");
        let corrupt = "ai_model = \"llama\nbroken";
        fs::write(&path, corrupt).unwrap();

        let (preferences, writable) = load_preferences_with_backup(&path);
        assert!(preferences.is_empty(), "corrupt values must not be used");
        assert!(!writable, "a corrupt file must not be writable");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            corrupt,
            "the original file must stay in place so the user can fix it"
        );

        let backups: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("preferences.toml.bad-"))
            .collect();
        assert_eq!(backups.len(), 1, "expected one backup, got {backups:?}");
        assert_eq!(fs::read_to_string(dir.join(&backups[0])).unwrap(), corrupt);

        // Reading again must neither add backups nor start writing again.
        let (_, writable_again) = load_preferences_with_backup(&path);
        assert!(!writable_again);
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            2,
            "original + one backup"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_preferences_file_is_not_an_error() {
        let dir = test_dir("preferences-missing");
        let path = dir.join("preferences.toml");

        let (preferences, writable) = load_preferences_with_backup(&path);
        assert!(preferences.is_empty());
        assert!(writable, "a first run may write preferences");
        assert!(!path.exists(), "nothing to back up yet");
    }

    #[test]
    fn write_lines_atomic_replaces_existing_content() {
        let dir = test_dir("atomic-lines");
        let path = dir.join("pins.txt");
        write_lines(&path, &["old".to_string()]).unwrap();
        write_lines(&path, &["new".to_string(), "other".to_string()]).unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), "new\nother\n");
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_does_not_follow_symlink_target() {
        use std::os::unix::fs::symlink;

        let dir = test_dir("atomic-symlink");
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target.txt");
        let link = dir.join("preferences.toml");
        fs::write(&target, b"old-secret").unwrap();
        symlink(&target, &link).unwrap();

        write_file_atomic(&link, b"new-value", 0o600).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"old-secret");
        assert_eq!(fs::read(&link).unwrap(), b"new-value");
        assert!(
            !fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let _ = fs::remove_dir_all(dir);
    }
}

//! Preferences, pins, aliases and the recently-used list: what `Zeshicast`
//! keeps between runs besides the clipboard and the snippets (P5.3).

use super::*;
use crate::config::save_disabled;
use crate::extensions::ExtensionOrigin;

/// Commands, scripts and extension manifests, as search gets them.
pub(super) type SwitchedOn = (
    Arc<Vec<CommandEntry>>,
    Arc<Vec<ScriptEntry>>,
    Arc<Vec<ExtensionManifest>>,
);

/// Tips shown under the empty search, one per palette opening (Q3.1).
pub(crate) const LAUNCHER_HINTS: &[&str] = &[
    "Bind zeshicast-gtk --toggle to a key: one press shows the palette, the next hides it",
    "Ctrl+K opens actions for the selected row: paste, pin, alias, hotkey binding",
    "Prefixes narrow the search: file · calc · clip · win · proc · shell · ai",
    "Enter on a clipboard or snippet row pastes it; Ctrl+Enter only copies",
    "Ctrl+D dashboard · Ctrl+T system monitor · Ctrl+H clipboard · Ctrl+U notifications",
    "Typed in the wrong layout? ашкуащч still finds Firefox",
];

/// How many openings show a tip before they stop for good.
pub(crate) const MAX_HINT_SHOWS: u32 = 30;

/// The tip for the `shown`-th opening, cycling through the list, or `None`
/// once the budget is spent.
pub(crate) fn hint_for(shown: u32) -> Option<&'static str> {
    if shown >= MAX_HINT_SHOWS {
        return None;
    }
    let index = usize::try_from(shown).ok()? % LAUNCHER_HINTS.len();
    LAUNCHER_HINTS.get(index).copied()
}

pub(crate) fn load_calc_history(path: &std::path::Path) -> Vec<CalcHistoryEntry> {
    let Ok(content) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(array) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Vec::new();
    };
    let Some(items) = array.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let expr = item.get("e")?.as_str()?.to_string();
            let result = item.get("r")?.as_str()?.to_string();
            Some(CalcHistoryEntry { expr, result })
        })
        .collect()
}

fn save_calc_history(path: &std::path::Path, history: &[CalcHistoryEntry]) {
    let array: Vec<serde_json::Value> = history
        .iter()
        .map(|e| serde_json::json!({"e": e.expr, "r": e.result}))
        .collect();
    if let Ok(json) = serde_json::to_string(&array) {
        crate::config::write_file_atomic(path, json.as_bytes(), 0o600).ok();
    }
}

pub(crate) fn preference_script_dirs(
    preferences: &HashMap<String, String>,
    config_dir: &std::path::Path,
) -> Vec<std::path::PathBuf> {
    let custom = preferences.get("script_dirs").map(|value| {
        value
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(expand_home_dir)
            .collect::<Vec<_>>()
    });
    custom.unwrap_or_else(|| vec![config_dir.join("scripts")])
}

/// Expand a leading `~` in a user-provided script directory (N-14). Without
/// this, `~/scripts` is read as a literal directory named `~` under the process
/// CWD — never the one the user meant.
fn expand_home_dir(path: &str) -> std::path::PathBuf {
    if path == "~" {
        return crate::config::home_dir();
    }
    match path.strip_prefix("~/") {
        Some(rest) => crate::config::home_dir().join(rest),
        None => std::path::PathBuf::from(path),
    }
}

/// Side effects a preference change asks the orchestrator to run after the
/// value is written (D1.2: `set_preference` never touches the clipboard
/// module itself).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PreferenceEffect {
    pub prune_clipboard: bool,
    pub refresh_notification_bodies: bool,
}

pub(crate) const CLIPBOARD_RETENTION_MIN: usize = 1;
pub(crate) const CLIPBOARD_RETENTION_MAX: usize = 1000;

/// Validates a value before it is stored and returns what should be written
/// (trimmed for numeric keys), or a message for the user.
pub(crate) fn validated_preference_value(key: &str, value: &str) -> Result<String, String> {
    if key != "clipboard_retention" || value.trim().is_empty() {
        return Ok(value.to_string());
    }
    let message = format!(
        "Clipboard retention must be a whole number between {CLIPBOARD_RETENTION_MIN} and {CLIPBOARD_RETENTION_MAX}"
    );
    let parsed = value.trim().parse::<usize>().map_err(|_| message.clone())?;
    if !(CLIPBOARD_RETENTION_MIN..=CLIPBOARD_RETENTION_MAX).contains(&parsed) {
        return Err(message);
    }
    Ok(parsed.to_string())
}

/// Preferences the clipboard watcher thread depends on.
const CAPTURE_KEYS: [&str; 4] = [
    "clipboard_capture_images",
    "clipboard_ignore_apps",
    "clipboard_private_mode",
    "clipboard_history_enabled",
];

impl Zeshicast {
    pub fn record_calc(&mut self, expr: &str, result: &str) {
        self.calc_history.retain(|e| e.expr != expr);
        self.calc_history.insert(
            0,
            CalcHistoryEntry {
                expr: expr.to_string(),
                result: result.to_string(),
            },
        );
        self.calc_history.truncate(20);
        save_calc_history(
            &self.config_dir.join("calc_history.json"),
            &self.calc_history,
        );
    }

    /// The `usage` identity of `action`: a keyed HMAC of the value for
    /// clipboard, snippet and calculator rows (R1.7), the plain
    /// `category:title` otherwise. Matches what `record_recent` stores.
    ///
    /// R4.2: called per result row on the GTK main thread, so it only uses
    /// the key the storage worker already found and never reads the key file
    /// or asks the keyring; before that, a private row gets the bare
    /// category.
    pub fn usage_identity_for(&self, action: &Action) -> String {
        let cipher = storage::usage_cipher(&self.config_dir);
        crate::services::crypto::usage_identity(
            &action.category,
            &action.value(),
            cipher.as_deref(),
        )
        .unwrap_or_else(|| action.identity().to_lowercase())
    }

    /// [`Self::usage_identity_for`] when it is final: `None` for a private
    /// row while the key is not known yet, whose identity the storage worker
    /// then derives (R4.2).
    pub(crate) fn known_usage_identity(&self, action: &Action) -> Option<String> {
        let private = crate::services::crypto::usage_identity(&action.category, "", None).is_some();
        if private && storage::usage_cipher(&self.config_dir).is_none() {
            return None;
        }
        Some(self.usage_identity_for(action))
    }

    pub fn is_recent(&self, action: &Action) -> bool {
        let identity = self.usage_identity_for(action);
        self.recent.iter().any(|entry| entry == &identity)
    }

    pub fn recent_top_identities(&self, count: usize) -> Vec<String> {
        self.recent
            .iter()
            .filter(|id| !self.pins.contains(*id))
            .take(count)
            .cloned()
            .collect()
    }

    /// R2.11: the alias currently bound to this action, if any, so the alias
    /// panel can prefill it.
    pub fn alias_for_action(&self, action: &Action) -> Option<String> {
        let target = action.title.to_lowercase();
        self.aliases
            .iter()
            .find(|(_, value)| value.to_lowercase() == target)
            .map(|(alias, _)| alias.clone())
    }

    pub fn set_alias_for_action(&mut self, alias: &str, action: &Action) -> io::Result<String> {
        let alias = normalize_alias(alias);
        if alias.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "alias is empty",
            ));
        }

        let target = action.title.clone();
        let target_lower = target.to_lowercase();
        // An action has a single alias: setting a new one replaces the old.
        self.aliases
            .retain(|existing, value| existing != &alias && value.to_lowercase() != target_lower);
        self.aliases.insert(alias.clone(), target);
        save_aliases(&self.config_dir, &self.aliases)?;
        Ok(alias)
    }

    pub fn remove_alias_for_action(&mut self, action: &Action) -> io::Result<()> {
        let target_lower = action.title.to_lowercase();
        self.aliases
            .retain(|_, value| value.to_lowercase() != target_lower);
        save_aliases(&self.config_dir, &self.aliases)
    }

    pub fn is_pinned(&self, action: &Action) -> bool {
        let title = action.title.to_lowercase();
        let identity = action.identity().to_lowercase();
        self.pins.contains(&title) || self.pins.contains(&identity)
    }

    pub fn pin_action(&mut self, action: &Action) -> io::Result<()> {
        self.pins.insert(action.identity().to_lowercase());
        self.write_pins()
    }

    pub fn unpin_action(&mut self, action: &Action) -> io::Result<()> {
        let title = action.title.to_lowercase();
        let identity = action.identity().to_lowercase();
        self.pins.remove(&title);
        self.pins.remove(&identity);
        self.write_pins()
    }

    /// Whether the entry is switched on in the Extensions view.
    pub(crate) fn is_entry_enabled(&self, key: &EntryKey) -> bool {
        !self.disabled.contains(key)
    }

    /// Switches a command, script or binary on or off and remembers it. A
    /// failed write changes nothing, so the switch can be put back.
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub(crate) fn set_entry_enabled(&mut self, key: &EntryKey, enabled: bool) -> io::Result<()> {
        let mut disabled = self.disabled.clone();
        if enabled {
            disabled.remove(key);
        } else {
            disabled.insert(key.clone());
        }
        save_disabled(&self.config_dir.join("disabled.txt"), &disabled)?;
        self.disabled = disabled;
        Ok(())
    }

    /// The commands, scripts and binaries search may offer: the ones not
    /// switched off, shared as they are while nothing is. Pins and aliases of
    /// a switched-off entry are kept and work again when it is switched on.
    pub(super) fn switched_on(&self) -> SwitchedOn {
        let mut on = (
            self.commands.clone(),
            self.scripts.clone(),
            self.extensions.clone(),
        );
        if self.disabled.is_empty() {
            return on;
        }
        let enabled = |origin: Option<&ExtensionOrigin>, kind: &str, name: &str| {
            let origin = origin.map(|origin| origin.id.as_str());
            self.is_entry_enabled(&EntryKey::new(origin, kind, name))
        };
        Arc::make_mut(&mut on.0)
            .retain(|entry| enabled(entry.origin.as_ref(), "Command", &entry.name));
        Arc::make_mut(&mut on.1)
            .retain(|script| enabled(script.origin.as_ref(), "Script", &script.title));
        for manifest in Arc::make_mut(&mut on.2) {
            let origin = &manifest.origin;
            manifest.binaries.retain(|binary| {
                let name = binary.file_name().unwrap_or_default().to_string_lossy();
                enabled(Some(origin), "Binary", &name)
            });
        }
        on
    }

    fn preference_enabled(&self, key: &str, default_value: bool) -> bool {
        preference_enabled_value(&self.preferences, key, default_value)
    }

    pub fn clipboard_history_enabled(&self) -> bool {
        self.preference_enabled("clipboard_history_enabled", true)
    }

    pub fn clipboard_private_mode(&self) -> bool {
        self.preference_enabled("clipboard_private_mode", false)
    }

    pub fn clipboard_capture_images(&self) -> bool {
        self.preference_enabled("clipboard_capture_images", true)
            && self.clipboard_history_enabled()
            && !self.clipboard_private_mode()
    }

    /// Apps whose copies are not recorded (`clipboard_ignore_apps`, Q6.4);
    /// password managers when the preference is not set.
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub(crate) fn clipboard_ignored_apps(&self) -> Vec<String> {
        crate::services::clipboard_formats::parse_ignored_apps(
            self.preferences
                .get("clipboard_ignore_apps")
                .map(String::as_str)
                .unwrap_or(crate::services::clipboard_formats::DEFAULT_IGNORED_APPS),
        )
    }

    /// The tip for this palette opening, counting it (Q3.1). `None` when tips
    /// are off (`ui_hints = false`) or all have been shown enough. The count
    /// is state, so it lives in `hints_shown`, not in `preferences.toml`.
    pub fn next_launcher_hint(&mut self) -> Option<&'static str> {
        if !self.preference_enabled("ui_hints", true) {
            return None;
        }
        let path = self.config_dir.join("hints_shown");
        let shown = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let hint = hint_for(shown)?;
        if let Err(error) =
            crate::config::write_file_atomic(&path, (shown + 1).to_string().as_bytes(), 0o600)
        {
            log::warn!("could not record the shown tip: {error}");
        }
        Some(hint)
    }

    pub fn notifications_history_enabled(&self) -> bool {
        self.preference_enabled("notifications_enabled", true)
            && self.preference_enabled("notifications_history_enabled", true)
    }

    pub fn get_preferences(&self) -> &HashMap<String, String> {
        &self.preferences
    }

    /// R3.3: the directory holding `preferences.toml` and the rest of the
    /// config, so UI error messages can name the file that failed.
    #[cfg(feature = "gui")]
    pub(crate) fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    /// Hand the watcher thread the capture preferences (H2).
    pub(crate) fn publish_capture_settings(&self) {
        crate::services::clipboard_formats::publish_capture_settings(
            self.clipboard_capture_images(),
            self.clipboard_ignored_apps(),
        );
    }

    /// Validates and writes one preference. Side effects (pruning the
    /// clipboard, refreshing notification-body persistence) are returned for
    /// the orchestrator to run, never executed here (D1.2).
    pub fn set_preference(&mut self, key: String, value: String) -> io::Result<PreferenceEffect> {
        if !self.preferences_writable {
            // M-10: the file on disk is corrupt; writing now would erase it.
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} is not valid TOML; fix or remove it before changing preferences",
                    self.config_dir.join("preferences.toml").display()
                ),
            ));
        }
        let value = validated_preference_value(&key, &value)
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
        // R3.3: write the candidate map first, so a failed write leaves the
        // in-memory preferences exactly as they were on disk.
        let mut candidate = HashMap::clone(&self.preferences);
        if value.is_empty() {
            candidate.remove(&key);
        } else {
            candidate.insert(key.clone(), value);
        }
        let path = self.config_dir.join("preferences.toml");
        write_preferences(&path, &candidate).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        self.preferences = Arc::new(candidate);
        if CAPTURE_KEYS.contains(&key.as_str()) {
            self.publish_capture_settings();
        }
        let retention = clipboard_retention_value(&self.preferences);
        Ok(PreferenceEffect {
            prune_clipboard: key == "clipboard_retention"
                && self.clipboard_history.len() > retention,
            refresh_notification_bodies: key == "clipboard_private_mode",
        })
    }

    fn write_pins(&self) -> io::Result<()> {
        let mut pins = self.pins.iter().cloned().collect::<Vec<_>>();
        pins.sort();
        write_lines(&self.config_dir.join("pins.txt"), &pins)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// H2: a saved ignore list reaches the watcher thread's static.
    #[test]
    fn a_saved_ignore_list_reaches_the_watcher() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        app.set_preference(
            "clipboard_ignore_apps".to_string(),
            "h2-test-app".to_string(),
        )
        .unwrap();
        assert_eq!(
            crate::services::clipboard_formats::published_ignored_apps(),
            vec!["h2-test-app".to_string()]
        );
    }

    fn extension_command(name: &str, extension: &str) -> CommandEntry {
        crate::search::commands::parse_command_entry(&format!(
            "name = \"{name}\"\ncommand = \"true\"\npermissions = [\"shell\"]\n"
        ))
        .expect("valid command")
        .with_extension_origin(ExtensionOrigin {
            id: extension.to_string(),
            name: extension.to_string(),
            version: "1".to_string(),
            capabilities: vec!["shell".to_string()],
        })
    }

    #[test]
    fn a_switched_off_command_leaves_every_search_path_and_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        let command = crate::search::commands::parse_command_entry(
            "name = \"Zeta Deploy\"\nkeyword = \"zd\"\ncommand = \"true\"\n\
             permissions = [\"shell\"]\n",
        )
        .expect("valid command");
        app.commands = vec![command].into();
        app.aliases
            .insert("qq".to_string(), "Zeta Deploy".to_string());
        app.pins.insert("command:zeta deploy".to_string());
        let shown = |app: &Zeshicast| {
            // Default actions, name, keyword, alias and the wrong layout.
            ["", "zeta", "zd", "qq", "яуеф"].map(|query| {
                app.search(query)
                    .iter()
                    .any(|row| row.title == "Zeta Deploy")
            })
        };
        assert_eq!(shown(&app), [true; 5]);

        let key = EntryKey::new(None, "Command", "Zeta Deploy");
        app.set_entry_enabled(&key, false).unwrap();
        assert_eq!(shown(&app), [false; 5]);
        assert!(!app.list_commands()[0].enabled, "the row stays in the list");
        assert!(app.command_refs().is_empty());
        let refusal = app
            .resolve_command("command/zeta-deploy")
            .expect_err("switched off");
        assert!(refusal.contains("switched off"), "{refusal}");

        // It survives a restart, in a file only the owner can read.
        let path = dir.path().join("disabled.txt");
        assert!(crate::config::load_disabled(&path).contains(&key));
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        app.set_entry_enabled(&key, true).unwrap();
        assert_eq!(shown(&app), [true; 5]);
        assert!(crate::config::load_disabled(&path).is_empty());
    }

    #[test]
    fn switching_one_extension_off_leaves_its_namesake_on() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        app.commands = vec![
            extension_command("Status", "one.ext"),
            extension_command("Status", "two.ext"),
        ]
        .into();
        app.set_entry_enabled(&EntryKey::new(Some("one.ext"), "Command", "Status"), false)
            .unwrap();
        let origins: Vec<_> = app
            .search("status")
            .into_iter()
            .filter(|row| row.title == "Status")
            .filter_map(|row| row.origin)
            .collect();
        assert_eq!(origins, vec!["two.ext"]);
        // With one of the two off, the id names a single entry again.
        assert!(app.resolve_command("command/status").is_ok());
    }

    #[test]
    fn a_failed_switch_write_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("disabled.txt")).unwrap();
        let mut app = super::super::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        let key = EntryKey::new(None, "Command", "Status");
        assert!(app.set_entry_enabled(&key, false).is_err());
        assert!(app.is_entry_enabled(&key));
    }

    #[test]
    fn script_dirs_expand_a_leading_tilde() {
        let preferences = HashMap::from([(
            "script_dirs".to_string(),
            "~/scripts, /absolute/dir, ~".to_string(),
        )]);

        let dirs = preference_script_dirs(&preferences, std::path::Path::new("/cfg"));
        let home = crate::config::home_dir();

        assert_eq!(dirs[0], home.join("scripts"));
        assert_eq!(dirs[1], std::path::PathBuf::from("/absolute/dir"));
        assert_eq!(dirs[2], home);
    }

    /// R2.11: an action carries one alias at a time, the panel can prefill it,
    /// and removing it leaves the file empty instead of appending a tombstone.
    #[test]
    fn an_action_keeps_one_alias_and_removing_it_clears_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        let action = Action::new(
            "App",
            "Firefox Nightly",
            ActionKind::OpenUrl("https://example.com".to_string()),
            1,
        );

        app.set_alias_for_action("ff", &action).unwrap();
        assert_eq!(app.alias_for_action(&action).as_deref(), Some("ff"));
        assert_eq!(
            app.aliases.get("ff").map(String::as_str),
            Some("Firefox Nightly")
        );

        app.set_alias_for_action("web", &action).unwrap();
        assert_eq!(app.alias_for_action(&action).as_deref(), Some("web"));
        assert!(!app.aliases.contains_key("ff"));
        let text = std::fs::read_to_string(dir.path().join("aliases.txt")).unwrap();
        assert_eq!(text, "web = Firefox Nightly\n");

        app.remove_alias_for_action(&action).unwrap();
        assert_eq!(app.alias_for_action(&action), None);
        assert!(app.aliases.is_empty());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("aliases.txt")).unwrap(),
            ""
        );
    }

    /// R3.3: a failed write names the file and leaves the in-memory map as it
    /// was, so the panel reverts the control to the stored value.
    #[test]
    fn a_failed_preferences_write_names_the_path_and_keeps_the_old_value() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the file belongs makes the atomic persist fail
        // without depending on file permissions or the user id.
        std::fs::create_dir(dir.path().join("preferences.toml")).unwrap();
        let mut app = super::super::tests::test_app(
            dir.path().to_path_buf(),
            HashMap::from([("ai_model".to_string(), "old".to_string())]),
        );

        let error = app
            .set_preference("ai_model".to_string(), "new".to_string())
            .expect_err("the write must fail");
        let message = error.to_string();
        assert!(
            message.contains("preferences.toml"),
            "the error must name the file: {message}"
        );
        assert!(
            message.contains(&dir.path().display().to_string()),
            "the error must name the directory: {message}"
        );
        assert_eq!(
            app.get_preferences().get("ai_model").map(String::as_str),
            Some("old"),
            "a failed write must not change the in-memory preferences"
        );
    }
}

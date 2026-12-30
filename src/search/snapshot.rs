//! The search inputs, detached from the running application (M-1).
//!
//! `Zeshicast` lives in an `Rc<RefCell<..>>` shared with the widgets, so it can
//! never cross a thread boundary. Search only *reads* its inputs, so
//! [`SearchData`] takes a snapshot of exactly those (plain `Vec`/`HashMap`
//! clones) and owns the whole search path. That lets the palette run a search on
//! a worker thread and keep the main loop responsive while providers fork
//! processes.
//!
//! Kept in sync with the fields of `Zeshicast` by construction: `search_data()`
//! builds it, and a missing field would not compile.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use crate::action::{Action, ActionKind, LauncherCommand, ShellCommand};
use crate::config::normalize_alias;
use crate::config::preference_enabled_value;
use crate::extensions::ExtensionManifest;
use crate::placeholders::PlaceholderContext;
use crate::search::apps::{AppEntry, TerminalPick, app_action};
use crate::search::calculator::CalcHistoryEntry;
use crate::search::clipboard::ClipboardSnapshot;
use crate::search::commands::{CommandEntry, search_commands};
#[cfg(feature = "gui")]
use crate::search::emoji::{emoji_action, emoji_data};
use crate::search::files;
use crate::search::files::FileEntry;
use crate::search::layout;
use crate::search::media::search_media_actions;
use crate::search::named_values::{ActionTarget, NamedValue};
use crate::search::notifications::search_notification_actions;
use crate::search::scripts::{ScriptEntry, search_scripts};
use crate::search::system::{search_audio_actions, search_network_actions, search_system_actions};
use crate::search::windows::{search_hyprland_actions, search_niri_actions, search_sway_actions};
use crate::search::{
    AppsProvider, AudioProvider, BluetoothProvider, BrowserTabsProvider, ClipboardProvider,
    CommandsProvider, EmojiProvider, ExtensionsProvider, FilesProvider, HyprlandProvider,
    MAX_RESULTS, MediaProvider, NamedValuesProvider, NetworkProvider, NiriProvider,
    NotificationsProvider, PowerProfilesProvider, ProcessesProvider, QuickAiProvider,
    ScriptsProvider, SearchContext, SearchProvider, SwayProvider, SystemProvider, UnitsProvider,
    WebProvider, WindowsProvider, fuzzy_score,
};

/// Score handicap for results found by reading a Cyrillic query as QWERTY.
const WRONG_LAYOUT_PENALTY: i32 = 50;

/// Everything `search` reads from the application.
#[derive(Debug, Clone)]
pub(crate) struct SearchData {
    pub apps: Arc<Vec<AppEntry>>,
    pub quicklinks: Vec<NamedValue>,
    pub snippets: Arc<Vec<NamedValue>>,
    pub commands: Arc<Vec<CommandEntry>>,
    pub scripts: Arc<Vec<ScriptEntry>>,
    /// Shared and pre-lowercased (R4.8).
    pub clipboard_history: std::sync::Arc<ClipboardSnapshot>,
    pub preferences: Arc<HashMap<String, String>>,
    pub aliases: HashMap<String, String>,
    pub pins: HashSet<String>,
    pub recent: Vec<String>,
    pub frequencies: Arc<HashMap<String, u32>>,
    /// The database cipher, for the keyed `usage` identity of clipboard,
    /// snippet and calculator rows (R1.7); `None` without a key.
    pub usage_cipher: Option<std::sync::Arc<crate::services::crypto::Cipher>>,
    pub extensions: Arc<Vec<ExtensionManifest>>,
    pub files: std::sync::Arc<Vec<FileEntry>>,
    pub calc_history: Vec<CalcHistoryEntry>,
}

impl SearchData {
    fn preference_enabled(&self, key: &str, default_value: bool) -> bool {
        preference_enabled_value(&self.preferences, key, default_value)
    }

    fn notifications_history_enabled(&self) -> bool {
        self.preference_enabled("notifications_enabled", true)
            && self.preference_enabled("notifications_history_enabled", true)
    }

    pub fn search(&self, query: &str) -> Vec<Action> {
        self.search_in_phases(query, Duration::MAX, |_| {})
    }

    /// Searches everything and returns the complete list. If the providers
    /// that ask other programs take longer than `patience`, `quick` first gets
    /// the rows of the others, so one slow extension does not hold back the
    /// whole list (P3-1). It is not called with an empty list: "No results"
    /// is not known yet.
    pub(crate) fn search_in_phases(
        &self,
        query: &str,
        patience: Duration,
        quick: impl FnOnce(Vec<Action>),
    ) -> Vec<Action> {
        // Q1.1: a Cyrillic query may have been typed with the wrong layout
        // active (`ашкуащч` → `firefox`). "Nothing found as typed" is not a
        // usable signal: long Russian clipboard texts almost always contain
        // a weak subsequence match. So both readings compete; the remapped
        // one pays a penalty and wins only with a clearly better match.
        let qwerty = layout::qwerty_from_jcuken(query.trim());
        let readings: Vec<&str> = std::iter::once(query.trim())
            .chain(qwerty.as_deref())
            .collect();

        std::thread::scope(|scope| {
            let (done, answers) = std::sync::mpsc::channel();
            let asked = readings.clone();
            // Started first: the others are searched while it waits.
            scope.spawn(move || {
                let rows: Vec<Vec<Action>> = asked
                    .iter()
                    .map(|reading| self.slow_rows(reading))
                    .collect();
                let _ = done.send(rows);
            });
            let rows: Vec<Vec<Action>> = readings
                .iter()
                .map(|reading| self.quick_rows(reading))
                .collect();

            let slow = if patience == Duration::MAX {
                answers.recv().ok()
            } else {
                answers.recv_timeout(patience).ok().or_else(|| {
                    let list = self.merge_readings(&readings, rows.clone());
                    if !list.is_empty() {
                        quick(list);
                    }
                    answers.recv().ok()
                })
            };
            let mut rows = rows;
            // Nothing arrives if a provider panicked: the rest still counts.
            for (rows, slow) in rows.iter_mut().zip(slow.unwrap_or_default()) {
                rows.extend(slow);
            }
            self.merge_readings(&readings, rows)
        })
    }

    /// The final list from the rows of every reading of the query, the one as
    /// typed first.
    fn merge_readings(&self, readings: &[&str], rows: Vec<Vec<Action>>) -> Vec<Action> {
        let mut ranked = readings.iter().zip(rows).map(|(reading, mut rows)| {
            if asks_everything(reading) {
                self.add_alias_targets(&mut rows, reading);
            }
            self.rank(rows, reading)
        });
        let mut merged = ranked.next().unwrap_or_default();
        let Some(remapped) = ranked.next() else {
            return merged;
        };
        let mut seen: HashSet<String> = merged.iter().map(Action::identity).collect();
        for mut action in remapped {
            if seen.insert(action.identity()) {
                action.score -= WRONG_LAYOUT_PENALTY;
                merged.push(action);
            }
        }
        merged.sort_by(|left, right| {
            right
                .score
                .cmp(&left.score)
                .then_with(|| left.title.cmp(&right.title))
        });
        merged.truncate(MAX_RESULTS);
        merged
    }

    /// Rows of the providers that ask another program or service and may wait
    /// for it, all asked at once.
    fn slow_rows(&self, trimmed: &str) -> Vec<Action> {
        if !asks_everything(trimmed) {
            return Vec::new();
        }
        let bluetooth = self.preference_enabled("bluetooth_enabled", true);
        let search = |provider: &dyn SearchProvider| {
            let placeholders = PlaceholderContext::new(trimmed, self.clipboard_history.first())
                .with_preferences(&self.preferences);
            provider.search(&SearchContext {
                query: trimmed,
                placeholders: &placeholders,
            })
        };
        std::thread::scope(|scope| {
            let asked = [
                scope.spawn(|| {
                    if bluetooth {
                        search(&BluetoothProvider)
                    } else {
                        Vec::new()
                    }
                }),
                scope.spawn(|| search(&WindowsProvider)),
                scope.spawn(|| search(&BrowserTabsProvider)),
                scope.spawn(|| {
                    search(&ExtensionsProvider {
                        manifests: &self.extensions,
                    })
                }),
            ];
            asked
                .into_iter()
                .flat_map(|provider| provider.join().unwrap_or_default())
                .collect()
        })
    }

    /// Rows of everything that answers from memory or the local system.
    fn quick_rows(&self, trimmed: &str) -> Vec<Action> {
        let mut actions = Vec::new();
        let lower = trimmed.to_lowercase();
        let context = PlaceholderContext::new(trimmed, self.clipboard_history.first())
            .with_preferences(&self.preferences);

        if trimmed.is_empty() {
            actions.extend(self.default_actions(&context));
            return actions;
        }

        // Q0.3: `file `/`find ` asks for files only. Without this the
        // clipboard, apps and every other fuzzy provider answered too, and could
        // push the files the user asked for out of the list.
        if files::is_file_query(trimmed) {
            let search_context = SearchContext {
                query: trimmed,
                placeholders: &context,
            };
            return FilesProvider {
                files: &self.files,
                in_root: true,
            }
            .search(&search_context);
        }

        actions.extend(self.launcher_actions(trimmed));

        if lower.starts_with("calc ") || crate::search::calculator::looks_like_expression(trimmed) {
            let expr = strip_prefix_ignore_case(trimmed, "calc ")
                .unwrap_or(trimmed)
                .trim();
            match crate::search::calculator::Calculator::new(expr).parse() {
                Ok(_) => actions.extend(crate::search::calculator::calc_action(expr)),
                Err(error) if lower.starts_with("calc ") => actions.push(
                    Action::new(
                        "Calculator",
                        format!("Invalid expression: {error}"),
                        ActionKind::None,
                        1,
                    )
                    .with_subtitle(expr)
                    .with_icon("dialog-warning-symbolic"),
                ),
                Err(_) => {}
            }
        }

        let search_context = SearchContext {
            query: trimmed,
            placeholders: &context,
        };

        let mut providers: Vec<Box<dyn SearchProvider + '_>> = vec![
            Box::new(AppsProvider {
                apps: &self.apps,
                terminal: self.preferences.get("default_terminal").map(String::as_str),
            }),
            Box::new(NamedValuesProvider {
                category: "Quicklink",
                entries: &self.quicklinks,
                target: ActionTarget::OpenUrl,
            }),
            Box::new(NamedValuesProvider {
                category: "Snippet",
                entries: &self.snippets,
                target: ActionTarget::CopyText,
            }),
            Box::new(CommandsProvider {
                commands: &self.commands,
            }),
            Box::new(SystemProvider),
            Box::new(AudioProvider),
        ];

        if self.preference_enabled("network_enabled", true) {
            providers.push(Box::new(NetworkProvider));
        }
        providers.push(Box::new(PowerProfilesProvider));
        providers.push(Box::new(UnitsProvider));
        if self.preference_enabled("media_enabled", true) {
            providers.push(Box::new(MediaProvider));
        }
        if self.notifications_history_enabled() {
            providers.push(Box::new(NotificationsProvider));
        }

        providers.push(Box::new(NiriProvider));
        providers.push(Box::new(HyprlandProvider));
        providers.push(Box::new(SwayProvider));

        if self.preference_enabled("ai_enabled", true) {
            providers.push(Box::new(WebProvider));
            providers.push(Box::new(QuickAiProvider));
        }

        providers.push(Box::new(ScriptsProvider {
            entries: &self.scripts,
        }));
        providers.push(Box::new(EmojiProvider));
        providers.push(Box::new(ClipboardProvider {
            entries: &self.clipboard_history,
        }));
        // M-6: the file index is the most expensive provider, so skip it for a
        // query another provider already owns.
        if !files::is_dedicated_query(trimmed) {
            providers.push(Box::new(FilesProvider {
                files: &self.files,
                in_root: self.preference_enabled("files_in_root", true),
            }));
        }
        providers.push(Box::new(ProcessesProvider));

        for provider in providers {
            actions.extend(provider.search(&search_context));
        }

        if lower.starts_with("shell ") {
            let command = strip_prefix_ignore_case(trimmed, "shell ")
                .unwrap_or_default()
                .trim();
            if !command.is_empty() {
                actions.push(
                    Action::new(
                        "Shell",
                        command,
                        ActionKind::Shell(ShellCommand::new(command)),
                        500,
                    )
                    .with_subtitle("Run with sh -c")
                    .with_icon("utilities-terminal-symbolic")
                    .with_risk(crate::action::ActionRisk::Shell),
                );
            }
        }

        actions
    }

    /// The row of one command or script as if picked with an empty query, so
    /// its name is never its own argument. No search by that name: `file …`
    /// asks for files, and a one-letter script name matches nothing.
    pub(crate) fn entry_action(&self, kind: &str, category: &str, name: &str) -> Option<Action> {
        if kind == "Script" {
            let script = self.scripts.iter().find(|script| script.title == name)?;
            return script_row(script);
        }
        let entry = self
            .commands
            .iter()
            .find(|entry| entry.name == name && entry.category == category)?;
        let context = PlaceholderContext::new("", self.clipboard_history.first())
            .with_preferences(&self.preferences);
        search_commands(std::slice::from_ref(entry), "", &context).pop()
    }

    /// The providers above match their own names, so what an alias points at
    /// is usually not among their rows yet (`mail` → Thunderbird).
    fn add_alias_targets(&self, actions: &mut Vec<Action>, query: &str) {
        for (target, exact) in self.alias_targets(query) {
            let found = actions
                .iter_mut()
                .find(|row| row.identity() == target.identity() && row.origin == target.origin);
            match found {
                // The word typed is the alias, not an argument: a row that
                // also matched by name must not carry it into the command.
                Some(row) if exact => {
                    let score = row.score;
                    *row = target;
                    row.score = score;
                }
                Some(_) => {}
                None => actions.push(target),
            }
        }
    }

    /// The rows behind the aliases `query` matches, by the rule of
    /// [`Self::config_score`], and whether the match is exact. Each comes from
    /// its provider as for an empty query. Only what has a fixed name can be
    /// found: processes, windows, tabs and the like are left out.
    fn alias_targets(&self, query: &str) -> Vec<(Action, bool)> {
        let normalized = normalize_alias(query);
        let wanted: Vec<(String, bool)> = self
            .aliases
            .iter()
            .filter_map(|(alias, target)| {
                let exact = alias == &normalized;
                (exact || fuzzy_score(alias, query).is_some())
                    .then(|| (target.to_lowercase(), exact))
            })
            .collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        // A target is stored as a title or as `category:title`; this narrows
        // the catalogs before any row is built from them.
        let named = |name: &str| {
            let name = name.to_lowercase();
            wanted.iter().any(|(target, _)| {
                target
                    .strip_suffix(&name)
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with(':'))
            })
        };

        let context = PlaceholderContext::new("", self.clipboard_history.first())
            .with_preferences(&self.preferences);
        let search_context = SearchContext {
            query: "",
            placeholders: &context,
        };

        let terminal =
            TerminalPick::new(self.preferences.get("default_terminal").map(String::as_str));
        let mut rows: Vec<Action> = self
            .apps
            .iter()
            .filter(|app| named(&app.name))
            .map(|app| app_action(app, 20, &terminal))
            .collect();
        rows.extend(self.launcher_actions(""));
        rows.extend(search_system_actions("system"));
        rows.extend(search_audio_actions("audio"));
        if self.preference_enabled("network_enabled", true) {
            rows.extend(search_network_actions("network"));
        }
        if self.preference_enabled("media_enabled", true) {
            rows.extend(search_media_actions("media"));
        }
        if self.notifications_history_enabled() {
            rows.extend(search_notification_actions("notify"));
        }
        rows.extend(search_niri_actions("niri"));
        rows.extend(search_hyprland_actions("hypr"));
        rows.extend(search_sway_actions("sway"));
        rows.extend(
            NamedValuesProvider {
                category: "Quicklink",
                entries: &self.quicklinks,
                target: ActionTarget::OpenUrl,
            }
            .search(&search_context),
        );
        rows.extend(
            NamedValuesProvider {
                category: "Snippet",
                entries: &self.snippets,
                target: ActionTarget::CopyText,
            }
            .search(&search_context),
        );
        for command in self.commands.iter().filter(|entry| named(&entry.name)) {
            rows.extend(search_commands(std::slice::from_ref(command), "", &context));
        }
        for script in self.scripts.iter().filter(|entry| named(&entry.title)) {
            rows.extend(script_row(script));
        }
        // The emoji table is only built in with the palette.
        #[cfg(feature = "gui")]
        rows.extend(
            emoji_data()
                .iter()
                .filter(|(emoji, _, _)| named(emoji))
                .map(|(emoji, name, category)| emoji_action(emoji, name, category, 0)),
        );
        for file in self.files.iter().filter(|file| named(&file.name_lower)) {
            rows.extend(
                files::search_files(std::slice::from_ref(file), &file.name, true)
                    .into_iter()
                    .map(|mut row| {
                        row.score = 15;
                        row
                    }),
            );
        }

        rows.into_iter()
            .filter_map(|row| {
                let title = row.title.to_lowercase();
                let identity = row.identity().to_lowercase();
                let mut hits = wanted
                    .iter()
                    .filter(|(target, _)| *target == title || *target == identity)
                    .peekable();
                hits.peek()?;
                let exact = hits.any(|(_, exact)| *exact);
                Some((row, exact))
            })
            .collect()
    }

    /// Apply aliases/pins/usage scoring, sort best-first and keep the top
    /// `MAX_RESULTS`.
    fn is_pinned(&self, action: &Action) -> bool {
        self.pins.contains(&action.title.to_lowercase())
            || self.pins.contains(&action.identity().to_lowercase())
    }

    fn rank(&self, mut actions: Vec<Action>, query: &str) -> Vec<Action> {
        for action in &mut actions {
            action.score += self.config_score(action, query);
        }
        actions.sort_by(|left, right| {
            right
                .score
                .cmp(&left.score)
                .then_with(|| left.title.cmp(&right.title))
        });
        if !query.is_empty() {
            lift_pinned(&mut actions, query, |action| self.is_pinned(action));
        }
        actions.truncate(MAX_RESULTS);
        actions
    }

    fn default_actions(&self, context: &PlaceholderContext<'_>) -> Vec<Action> {
        let mut actions = Vec::new();
        let search_context = SearchContext {
            query: "",
            placeholders: context,
        };

        let terminal =
            TerminalPick::new(self.preferences.get("default_terminal").map(String::as_str));
        actions.extend(self.apps.iter().map(|app| app_action(app, 20, &terminal)));
        actions.extend(self.launcher_actions(""));
        actions.extend(search_system_actions("system"));
        actions.extend(search_audio_actions("audio"));
        if self.preference_enabled("network_enabled", true) {
            actions.extend(search_network_actions("network"));
        }
        if self.preference_enabled("media_enabled", true) {
            actions.extend(search_media_actions("media"));
        }
        if self.notifications_history_enabled() {
            actions.extend(search_notification_actions("notify"));
        }
        actions.extend(
            NamedValuesProvider {
                category: "Quicklink",
                entries: &self.quicklinks,
                target: ActionTarget::OpenUrl,
            }
            .search(&search_context),
        );
        actions.extend(
            NamedValuesProvider {
                category: "Snippet",
                entries: &self.snippets,
                target: ActionTarget::CopyText,
            }
            .search(&search_context),
        );
        actions.extend(
            CommandsProvider {
                commands: &self.commands,
            }
            .search(&search_context),
        );

        for (i, entry) in self.calc_history.iter().enumerate() {
            actions.push(
                Action::new(
                    "Calculator",
                    format!("{} = {}", entry.expr, entry.result),
                    ActionKind::Copy(entry.result.clone()),
                    15 - i as i32,
                )
                .with_subtitle("Recent calculation · copy result")
                .with_icon("accessories-calculator-symbolic"),
            );
        }

        actions
    }

    fn launcher_actions(&self, query: &str) -> Vec<Action> {
        let candidates = [
            (
                "AI chat",
                "Ask a local Ollama-compatible model",
                "system-search-symbolic",
                "ai chat assistant ollama local model",
                LauncherCommand::AiChat,
                "ai_enabled",
            ),
            (
                "Audio mixer",
                "Open output, input and application volumes",
                "audio-volume-high-symbolic",
                "audio mixer volume output input microphone applications pipewire wpctl",
                LauncherCommand::Audio,
                "audio_enabled",
            ),
            (
                "Dashboard",
                "Open system dashboard",
                "view-dashboard-symbolic",
                "dashboard system monitor status control center",
                LauncherCommand::Dashboard,
                "dashboard_enabled",
            ),
            (
                "System monitor",
                "Open detailed system status",
                "utilities-system-monitor-symbolic",
                "system monitor processes cpu memory disk load status",
                LauncherCommand::SystemMonitor,
                "dashboard_enabled",
            ),
            (
                "Media",
                "Open media status",
                "media-playback-start-symbolic",
                "media music player mpris playback",
                LauncherCommand::Media,
                "media_enabled",
            ),
            (
                "Network",
                "Open network status",
                "network-wireless-symbolic",
                "network wifi ethernet internet ip",
                LauncherCommand::Network,
                "network_enabled",
            ),
            (
                "Notifications",
                "Open notification status",
                "preferences-system-notifications-symbolic",
                "notifications notification center dnd history alerts",
                LauncherCommand::Notifications,
                "notifications_enabled",
            ),
            (
                "Emoji picker",
                "Browse and copy emoji by category",
                "face-smile-symbolic",
                "emoji picker emoticons symbols faces",
                LauncherCommand::Emoji,
                "dashboard_enabled",
            ),
            (
                "Font browser",
                "Browse installed system fonts with live preview",
                "applications-fonts-symbolic",
                "fonts typography typeface preview system",
                LauncherCommand::Fonts,
                "dashboard_enabled",
            ),
            (
                "Window grid",
                "Tile and snap active window across monitor",
                "view-grid-symbolic",
                "window grid tile snap split resize left right fullscreen thirds",
                LauncherCommand::WindowGrid,
                "dashboard_enabled",
            ),
        ];

        candidates
            .iter()
            .filter_map(|(title, subtitle, icon, text, command, preference)| {
                if !self.preference_enabled(preference, true) {
                    return None;
                }
                let score = if query.trim().is_empty() {
                    90
                } else {
                    fuzzy_score(text, query)? + 120
                };
                Some(
                    Action::new(
                        "Zeshicast",
                        *title,
                        ActionKind::Launcher(command.clone()),
                        score,
                    )
                    .with_subtitle(*subtitle)
                    .with_icon(*icon),
                )
            })
            .collect()
    }

    fn config_score(&self, action: &Action, query: &str) -> i32 {
        let mut score = 0;
        let title_lower = action.title.to_lowercase();
        let identity_lower = action.identity().to_lowercase();
        let usage_lower = match crate::services::crypto::usage_identity(
            &action.category,
            &action.value(),
            self.usage_cipher.as_deref(),
        ) {
            Some(identity) => identity.to_lowercase(),
            None => identity_lower.clone(),
        };

        // With a query a pin only reorders rows of one match level, which
        // [`lift_pinned`] does once every score is known.
        if query.is_empty() && self.is_pinned(action) {
            score += 700;
        }

        if let Some(index) = self.recent.iter().position(|entry| entry == &usage_lower) {
            score += if query.is_empty() {
                650 - index as i32
            } else {
                60
            };
        }

        if let Some(&count) = self.frequencies.get(&usage_lower) {
            let freq_score = ((count as f32).ln() * 15.0).min(100.0) as i32;
            score += if query.is_empty() {
                freq_score
            } else {
                freq_score / 2
            };
        }

        for (alias, target) in &self.aliases {
            let target = target.to_lowercase();
            if target == title_lower || target == identity_lower {
                if alias == &normalize_alias(query) {
                    score += 900;
                } else if fuzzy_score(alias, query).is_some() {
                    score += 250;
                }
            }
        }

        score
    }
}

/// Whether `query` is searched everywhere: an empty one has its own list and
/// `file …` asks for files only (Q0.3).
fn asks_everything(query: &str) -> bool {
    !query.is_empty() && !files::is_file_query(query)
}

/// The row of `script`. Scripts answer no empty query, so it is asked for by
/// its own title; nothing in the row but the score depends on the query.
fn script_row(script: &ScriptEntry) -> Option<Action> {
    let all = format!("script {}", script.title);
    let mut row = search_scripts(std::slice::from_ref(script), &all).pop()?;
    row.score = 20;
    Some(row)
}

/// `text` without an ASCII `prefix` in any case: the keyword is matched on the
/// lowercased query ("CALC 2+2"), so it must be cut off the same way.
fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// How far behind a row a pin still overtakes it. Past this the difference is
/// not match quality but something the user asked for, such as an alias.
const PIN_REACH: i32 = 200;

/// The tier of [`fuzzy_score`] the title matches in, higher is better; 0 when
/// only something else about the row matched.
fn match_level(title: &str, query: &str) -> u8 {
    match fuzzy_score(title, query) {
        None => 0,
        Some(..200) => 1,
        Some(..=300) => 2,
        Some(..340) => 3,
        Some(..=360) => 4,
        Some(..500) => 5,
        Some(_) => 6,
    }
}

/// Moves every pinned row of the sorted `actions` above the unpinned rows of
/// its match level directly before it, so a pin never passes a better match.
/// The score follows, because later merges sort by it again.
fn lift_pinned(actions: &mut [Action], query: &str, is_pinned: impl Fn(&Action) -> bool) {
    for at in 0..actions.len() {
        if !is_pinned(&actions[at]) {
            continue;
        }
        let level = match_level(&actions[at].title, query);
        let score = actions[at].score;
        let passed = actions[..at]
            .iter()
            .rev()
            .take_while(|above| {
                !is_pinned(above)
                    && above.score - score <= PIN_REACH
                    && match_level(&above.title, query) == level
            })
            .count();
        if passed == 0 {
            continue;
        }
        let top = at - passed;
        let mut lifted = actions[top].score + 1;
        if let Some(before) = top.checked_sub(1) {
            lifted = lifted.min(actions[before].score);
        }
        actions[at].score = lifted;
        actions[top..=at].rotate_right(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_are_cut_off_in_any_case() {
        assert_eq!(strip_prefix_ignore_case("CALC 2+2", "calc "), Some("2+2"));
        assert_eq!(
            strip_prefix_ignore_case("Shell ls -l", "shell "),
            Some("ls -l")
        );
        assert_eq!(strip_prefix_ignore_case("calculator", "calc "), None);
        assert_eq!(strip_prefix_ignore_case("ca", "calc "), None);
        assert_eq!(strip_prefix_ignore_case("caлc 1", "calc "), None);
    }
    use std::path::PathBuf;
    use std::sync::Arc;

    fn data_matching_everywhere() -> SearchData {
        let app = crate::search::apps::parse_desktop_content(
            "[Desktop Entry]\nType=Application\nName=Invoice Maker\nExec=invoice-maker\n",
        )
        .expect("valid desktop entry");
        SearchData {
            apps: Arc::new(vec![app]),
            quicklinks: Vec::new(),
            snippets: Arc::default(),
            commands: Arc::default(),
            scripts: Arc::default(),
            clipboard_history: Arc::new(ClipboardSnapshot::new(vec![
                "invoice for march".to_string(),
            ])),
            preferences: Arc::default(),
            aliases: HashMap::new(),
            pins: HashSet::new(),
            recent: Vec::new(),
            frequencies: Arc::default(),
            usage_cipher: None,
            extensions: Arc::default(),
            files: std::sync::Arc::new(vec![FileEntry::new(
                "invoice.pdf",
                PathBuf::from("/home/user/Downloads/invoice.pdf"),
                false,
            )]),
            calc_history: Vec::new(),
        }
    }

    #[test]
    fn file_prefix_returns_only_files() {
        let data = data_matching_everywhere();

        for query in ["file invoice", "find invoice", "  FILE invoice"] {
            let results = data.search(query);
            assert!(!results.is_empty(), "{query}: the file is found");
            assert!(
                results
                    .iter()
                    .all(|action| matches!(action.category.as_str(), "File" | "Folder")),
                "{query}: only files, got {:?}",
                results.iter().map(|a| &a.category).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn unprefixed_queries_still_mix_providers() {
        let data = data_matching_everywhere();

        let categories: HashSet<String> = data
            .search("invoice")
            .into_iter()
            .map(|action| action.category)
            .collect();

        for category in ["File", "Clipboard"] {
            assert!(
                categories.contains(category),
                "{category} in {categories:?}"
            );
        }
    }

    fn titles(data: &SearchData, query: &str) -> Vec<(String, String)> {
        data.search(query)
            .into_iter()
            .map(|action| (action.category, action.title))
            .collect()
    }

    #[test]
    fn an_app_ranks_above_a_file_with_the_same_name() {
        let mut data = data_matching_everywhere();
        data.files = std::sync::Arc::new(vec![FileEntry::new(
            "Invoice Maker",
            PathBuf::from("/home/user/Downloads/Invoice Maker"),
            false,
        )]);
        let results = titles(&data, "invoice maker");
        let app = results.iter().position(|(category, _)| category == "App");
        let file = results.iter().position(|(category, _)| category == "File");
        assert!(
            app.unwrap() < file.expect("the file is shown too"),
            "{results:?}"
        );
    }

    #[test]
    fn weak_file_matches_stay_out_of_root_search() {
        let mut data = data_matching_everywhere();
        data.files = std::sync::Arc::new(vec![
            FileEntry::new("invoice.pdf", PathBuf::from("/h/invoice.pdf"), false),
            // `inv` as a scattered subsequence and as an acronym only.
            FileEntry::new(
                "ink-and-vellum.txt",
                PathBuf::from("/h/ink-and-vellum.txt"),
                false,
            ),
            FileEntry::new(
                "in_new_version.md",
                PathBuf::from("/h/in_new_version.md"),
                false,
            ),
        ]);
        let root: Vec<_> = titles(&data, "inv")
            .into_iter()
            .filter(|(category, _)| category == "File")
            .map(|(_, title)| title)
            .collect();
        assert_eq!(root, vec!["invoice.pdf"]);
        // Asked for files: the weak matches are there.
        let explicit = titles(&data, "file inv");
        assert!(explicit.len() >= 2, "{explicit:?}");
    }

    #[test]
    fn files_in_root_can_be_turned_off() {
        let mut data = data_matching_everywhere();
        Arc::make_mut(&mut data.preferences)
            .insert("files_in_root".to_string(), "false".to_string());
        assert!(
            !titles(&data, "invoice")
                .iter()
                .any(|(category, _)| category == "File")
        );
        assert!(
            !titles(&data, "file invoice").is_empty(),
            "file … still works"
        );
    }

    /// Two extensions that each answer `invoice` after a third of a second.
    fn with_slow_extensions(data: &mut SearchData, dir: &std::path::Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).unwrap();
        let manifests = ["one", "two"].map(|name| {
            let binary = dir.join(name);
            std::fs::write(
                &binary,
                "#!/bin/sh\nread line\nsleep 0.3\necho '{\"jsonrpc\":\"2.0\",\"id\":1,\
                 \"result\":[{\"id\":\"x\",\"title\":\"Slow row\"}]}'\n",
            )
            .unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
            ExtensionManifest {
                origin: crate::extensions::ExtensionOrigin {
                    id: name.to_string(),
                    name: name.to_string(),
                    version: "1".to_string(),
                    capabilities: vec!["shell".to_string()],
                },
                commands: Vec::new(),
                scripts: Vec::new(),
                binaries: vec![binary.clone()],
                binaries_blocked: None,
                declared_binaries: vec![binary],
            }
        });
        data.extensions = Arc::new(manifests.to_vec());
    }

    #[test]
    fn a_slow_extension_does_not_hold_back_the_other_rows() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/tmp-slow-extensions-{}", std::process::id()));
        let mut data = data_matching_everywhere();
        with_slow_extensions(&mut data, &dir);
        let is_slow = |action: &Action| action.title == "Slow row";

        let quick = std::cell::RefCell::new(None);
        let complete = data.search_in_phases("invoice", Duration::from_millis(30), |list| {
            *quick.borrow_mut() = Some(list);
        });
        let _ = std::fs::remove_dir_all(&dir);

        let quick = quick.into_inner().expect("the quick list came first");
        assert!(quick.iter().any(|action| action.category == "App"));
        assert!(!quick.iter().any(is_slow));
        assert_eq!(
            complete.iter().filter(|action| is_slow(action)).count(),
            2,
            "both extensions answered within their time limit"
        );
        assert!(complete.iter().any(|action| action.category == "App"));
    }

    #[test]
    fn a_quick_search_delivers_one_list() {
        let data = data_matching_everywhere();
        for query in ["", "file invoice"] {
            let list = data.search_in_phases(query, Duration::from_secs(5), |_| {
                panic!("{query:?} has no slow providers to wait for")
            });
            assert!(!list.is_empty(), "{query:?}");
        }
    }

    #[test]
    fn nothing_found_yet_is_not_reported_as_no_results() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/tmp-slow-only-{}", std::process::id()));
        let mut data = data_matching_everywhere();
        with_slow_extensions(&mut data, &dir);
        let list = data.search_in_phases("qqzzxxqq", Duration::from_millis(1), |list| {
            assert!(!list.is_empty(), "an empty quick list is not shown");
        });
        let _ = std::fs::remove_dir_all(&dir);
        assert!(list.iter().any(|action| action.title == "Slow row"));
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use std::sync::Arc;

    fn data(apps: &[&str], clipboard: &[&str]) -> SearchData {
        SearchData {
            apps: apps
                .iter()
                .map(|name| {
                    crate::search::apps::parse_desktop_content(&format!(
                        "[Desktop Entry]\nType=Application\nName={name}\nExec={}\n",
                        name.to_lowercase()
                    ))
                    .expect("valid desktop entry")
                })
                .collect::<Vec<_>>()
                .into(),
            quicklinks: Vec::new(),
            snippets: Arc::default(),
            commands: Arc::default(),
            scripts: Arc::default(),
            clipboard_history: Arc::new(ClipboardSnapshot::new(
                clipboard.iter().map(|text| (*text).to_string()).collect(),
            )),
            preferences: Arc::default(),
            aliases: HashMap::new(),
            pins: HashSet::new(),
            recent: Vec::new(),
            frequencies: Arc::default(),
            usage_cipher: None,
            extensions: Arc::default(),
            files: Default::default(),
            calc_history: Vec::new(),
        }
    }

    fn pinned(apps: &[&str], pin: &str, query: &str) -> Vec<String> {
        let mut data = data(apps, &[]);
        data.pins.insert(format!("app:{}", pin.to_lowercase()));
        data.search(query)
            .into_iter()
            .filter(|action| action.category == "App")
            .map(|action| action.title)
            .collect()
    }

    #[test]
    fn a_pin_does_not_beat_a_prefix_or_exact_match() {
        let apps = ["LibreOffice Writer", "Firefox"];
        assert_eq!(
            pinned(&apps, "LibreOffice Writer", "fi"),
            ["Firefox", "LibreOffice Writer"]
        );
        assert_eq!(
            pinned(&["Code", "Codeblocks"], "Codeblocks", "code")[0],
            "Code"
        );
    }

    #[test]
    fn a_pin_decides_within_one_match_level_and_leads_the_empty_query() {
        let apps = ["Files", "Firefox"];
        assert_eq!(pinned(&apps, "Firefox", "fi"), ["Firefox", "Files"]);
        assert_eq!(pinned(&apps, "Files", "fi"), ["Files", "Firefox"]);
        assert_eq!(
            pinned(&["Alpha", "LibreOffice Writer"], "LibreOffice Writer", "")[0],
            "LibreOffice Writer"
        );
    }

    #[test]
    fn match_levels_follow_the_fuzzy_tiers() {
        let levels: Vec<_> = [
            "fi", "firefox", "my files", "foo ink", "office", "f_xxi", "zzz",
        ]
        .iter()
        .map(|title| match_level(title, "fi"))
        .collect();
        assert_eq!(levels[..5], [6, 5, 4, 3, 2]);
        assert_eq!(levels[6], 0);
    }

    #[test]
    fn a_query_typed_in_the_russian_layout_finds_the_app() {
        let results = data(&["Firefox"], &[]).search("ашкуащч");
        assert_eq!(results.first().map(|a| a.title.as_str()), Some("Firefox"));
    }

    #[test]
    fn the_wrong_layout_beats_weak_matches_in_russian_text() {
        // "еуду" is "tele" on the Russian layout. The clipboard text contains
        // е…у…д…у as a weak subsequence, which must not hide Telegram.
        let results = data(&["Telegram"], &["перед ужином думаю у окна"]).search("еуду");
        assert_eq!(results.first().map(|a| a.title.as_str()), Some("Telegram"));
    }

    #[test]
    fn a_cyrillic_query_that_matches_is_not_remapped() {
        let results = data(&["Firefox"], &["привет мир"]).search("привет");
        assert!(results.iter().any(|a| a.category == "Clipboard"));
        assert!(results.iter().all(|a| a.title != "Firefox"));
    }
}

#[cfg(test)]
mod alias_tests {
    use super::*;
    use std::sync::Arc;

    fn data(aliases: &[(&str, &str)]) -> SearchData {
        let apps = ["Ghostty", "Thunderbird"]
            .iter()
            .map(|name| {
                crate::search::apps::parse_desktop_content(&format!(
                    "[Desktop Entry]\nType=Application\nName={name}\nExec={}\n",
                    name.to_lowercase()
                ))
                .expect("valid desktop entry")
            })
            .collect::<Vec<_>>();
        let commands = [
            "name = \"Docker PS\"\ncommand = \"echo [{{query}}]\"\npermissions = [\"shell\"]\n",
            "name = \"Greet\"\ncommand = \"echo {{arg:who}}\"\npermissions = [\"shell\"]\n\
             [[arguments]]\nname = \"who\"\nrequired = true\n",
        ]
        .iter()
        .map(|toml| crate::search::commands::parse_command_entry(toml).expect("valid command"))
        .collect::<Vec<_>>();
        SearchData {
            apps: Arc::new(apps),
            quicklinks: Vec::new(),
            snippets: Arc::default(),
            commands: Arc::new(commands),
            scripts: Arc::default(),
            clipboard_history: Arc::new(ClipboardSnapshot::new(Vec::new())),
            preferences: Arc::default(),
            aliases: aliases
                .iter()
                .map(|(alias, target)| ((*alias).to_string(), (*target).to_string()))
                .collect(),
            pins: HashSet::new(),
            recent: Vec::new(),
            frequencies: Arc::default(),
            usage_cipher: None,
            extensions: Arc::default(),
            files: Default::default(),
            calc_history: Vec::new(),
        }
    }

    fn found<'a>(results: &'a [Action], title: &str) -> Vec<&'a Action> {
        results.iter().filter(|row| row.title == title).collect()
    }

    #[test]
    fn an_alias_finds_an_app_its_name_does_not_match() {
        for target in ["Ghostty", "App:Ghostty"] {
            let data = data(&[("term", target)]);
            let results = data.search("term");
            assert_eq!(results[0].title, "Ghostty", "{target}");
            assert_eq!(found(&results, "Ghostty").len(), 1);
            // The fuzzy rule of the score bonus brings it in too.
            assert_eq!(found(&data.search("ter"), "Ghostty").len(), 1);
            assert!(found(&data.search("zzz"), "Ghostty").is_empty());
        }
    }

    #[test]
    fn an_alias_runs_a_command_as_if_picked_with_an_empty_query() {
        let data = data(&[("dk", "Docker PS"), ("hi", "Command:Greet")]);
        let results = data.search("dk");
        let row = &results[0];
        assert_eq!(row.title, "Docker PS");
        assert!(matches!(row.risk, crate::action::ActionRisk::Shell));
        let ActionKind::Shell(shell) = &row.kind else {
            panic!("a shell command: {:?}", row.kind);
        };
        assert_eq!(shell.command, "echo ['']");

        let greet = data.search("hi");
        let ActionKind::Form(form) = &greet[0].kind else {
            panic!("the argument is asked for: {:?}", greet[0].kind);
        };
        assert_eq!(form.partial_query, "");
        assert_eq!(form.fields.len(), 1);
    }

    #[test]
    fn an_alias_that_is_part_of_the_name_gives_one_row_without_the_argument() {
        let results = data(&[("docker", "Docker PS")]).search("docker");
        let rows = found(&results, "Docker PS");
        assert_eq!(rows.len(), 1);
        let ActionKind::Shell(shell) = &rows[0].kind else {
            panic!("a shell command: {:?}", rows[0].kind);
        };
        assert_eq!(shell.command, "echo ['']");
    }

    #[test]
    fn an_alias_to_nothing_adds_nothing() {
        let with = data(&[("qq", "Removed App")]).search("qq");
        let without = data(&[]).search("qq");
        let titles = |rows: &[Action]| rows.iter().map(Action::identity).collect::<Vec<_>>();
        assert_eq!(titles(&with), titles(&without));
    }

    #[test]
    fn an_alias_typed_in_the_russian_layout_is_found() {
        // "еукь" is "term" on the Russian layout.
        let results = data(&[("term", "Ghostty")]).search("еукь");
        assert_eq!(found(&results, "Ghostty").len(), 1);
    }
}

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(any(feature = "gui", test))]
use std::time::SystemTime;

use crate::action::{Action, ActionKind, ProcessCommand};
use crate::search::{fuzzy_score, fuzzy_score_lower};

/// A match in `GenericName`, `Keywords` or a localized name ranks below every
/// word-start match of the name itself (340 and up).
const ALSO_KNOWN_AS_SCORE: i32 = 320;
/// The least [`fuzzy_score_lower`] of a match that starts at a word.
const WORD_START_SCORE: i32 = 340;

#[derive(Debug, Clone)]
pub(crate) struct AppEntry {
    pub(crate) name: String,
    /// `Exec` with its `%`-codes stripped, for display.
    exec: String,
    /// `Exec` exactly as written, for the argv parser: stripping `%`-codes for
    /// display also destroys the quoting, and the quoting is what keeps an
    /// argument one argument.
    exec_raw: String,
    exec_name: String,
    comment: Option<String>,
    /// Lowercased `GenericName`, `Keywords` and localized names, one per line,
    /// prepared at load so a keystroke allocates nothing for them.
    also_lower: String,
    icon_name: String,
    /// Where this entry was read from, for the `%k` field code.
    desktop_path: Option<String>,
    /// `Terminal=true`: the app needs a terminal to run in.
    terminal: bool,
}

/// What the host contributes to deciding whether a `.desktop` entry is listed.
/// Injected so the rules are testable without the host's PATH and desktop.
pub(crate) struct HostEnv<'a> {
    /// `XDG_CURRENT_DESKTOP`, already split on `:`.
    pub(crate) current_desktops: Vec<String>,
    /// Locale keys to read, best first (see [`locale_candidates`]).
    pub(crate) locales: Vec<String>,
    /// Whether a `TryExec` value names an executable file.
    pub(crate) is_executable: &'a dyn Fn(&str) -> bool,
}

/// One `.desktop` file in precedence order (earlier wins) with its id.
pub(crate) struct DesktopSource {
    pub(crate) id: String,
    pub(crate) path: String,
    pub(crate) content: String,
}

/// The `applications` folders, in precedence order.
pub(crate) fn application_dirs(home: &Path) -> Vec<PathBuf> {
    let xdg_data_home = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));

    let xdg_data_dirs_raw = env::var_os("XDG_DATA_DIRS")
        .unwrap_or_else(|| std::ffi::OsString::from("/usr/local/share:/usr/share"));
    let mut dirs = vec![xdg_data_home.join("applications")];
    dirs.extend(
        env::split_paths(&xdg_data_dirs_raw)
            .map(|dir| dir.join("applications"))
            .collect::<Vec<_>>(),
    );

    let flatpak_user = home.join(".local/share/flatpak/exports/share/applications");
    if flatpak_user.exists() {
        dirs.push(flatpak_user);
    }

    let flatpak_system = PathBuf::from("/var/lib/flatpak/exports/share/applications");
    if flatpak_system.exists() {
        dirs.push(flatpak_system);
    }
    dirs
}

pub(crate) fn load_apps(dirs: &[PathBuf]) -> Vec<AppEntry> {
    let mut sources = Vec::new();
    for dir in dirs {
        collect_desktop_files(dir, &mut sources);
    }

    let current_desktops = env::var("XDG_CURRENT_DESKTOP")
        .map(|value| split_list(&value, ':'))
        .unwrap_or_default();
    // The first of these that is set decides the language of messages.
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default();
    resolve_apps(
        sources,
        &HostEnv {
            current_desktops,
            locales: locale_candidates(&locale),
            is_executable: &executable_on_path,
        },
    )
}

/// The `[locale]` suffixes that apply to `locale`
/// (`lang_COUNTRY.ENCODING@MODIFIER`), in the Desktop Entry Specification's
/// order of preference.
fn locale_candidates(locale: &str) -> Vec<String> {
    let (rest, modifier) = match locale.split_once('@') {
        Some((rest, modifier)) => (rest, Some(modifier)),
        None => (locale, None),
    };
    let rest = rest.split('.').next().unwrap_or_default();
    let (lang, country) = match rest.split_once('_') {
        Some((lang, country)) => (lang, Some(country)),
        None => (rest, None),
    };
    if matches!(lang, "" | "C" | "POSIX") {
        return Vec::new();
    }
    let mut candidates = Vec::new();
    if let (Some(country), Some(modifier)) = (country, modifier) {
        candidates.push(format!("{lang}_{country}@{modifier}"));
    }
    if let Some(country) = country {
        candidates.push(format!("{lang}_{country}"));
    }
    if let Some(modifier) = modifier {
        candidates.push(format!("{lang}@{modifier}"));
    }
    candidates.push(lang.to_string());
    candidates
}

/// Calls `visit` for every `.desktop` file (`true`) and folder (`false`) under
/// `dir`, recursively, in a stable order. Symlinked directories are followed
/// (NixOS profiles are made of them), but each real directory once: a link back
/// up the tree read it again for every level the kernel allowed and listed its
/// apps under ever longer ids.
fn walk_applications(
    dir: &Path,
    visited: &mut HashSet<PathBuf>,
    visit: &mut dyn FnMut(&Path, bool),
) {
    let Ok(real) = fs::canonicalize(dir) else {
        return;
    };
    if !visited.insert(real) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    visit(dir, false);
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    // A stable order keeps which duplicate wins within one directory the same
    // from run to run.
    paths.sort();
    for path in paths {
        if path.is_dir() {
            walk_applications(&path, visited, visit);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("desktop") {
            visit(&path, true);
        }
    }
}

/// Reads every `.desktop` file under `root`. The desktop-file id is the path
/// relative to `root` with `/` turned into `-`.
fn collect_desktop_files(root: &Path, out: &mut Vec<DesktopSource>) {
    walk_applications(root, &mut HashSet::new(), &mut |path, is_file| {
        if !is_file {
            return;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            return;
        };
        let Ok(content) = fs::read_to_string(path) else {
            return;
        };
        out.push(DesktopSource {
            id: desktop_file_id(relative),
            path: path.display().to_string(),
            content,
        });
    });
}

/// What tells one state of the `applications` folders from another: for every
/// folder and `.desktop` file, where it really is and when it changed.
#[cfg(any(feature = "gui", test))]
pub(crate) type AppsStamp = Vec<(PathBuf, Option<SystemTime>)>;

/// The resolved path matters as much as the time: a NixOS profile switch only
/// repoints a symlink, and everything in `/nix/store` has the mtime 1.
#[cfg(any(feature = "gui", test))]
pub(crate) fn apps_stamp(dirs: &[PathBuf]) -> AppsStamp {
    let mut stamp = Vec::new();
    for dir in dirs {
        walk_applications(dir, &mut HashSet::new(), &mut |path, _| {
            let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let modified = fs::metadata(path).and_then(|meta| meta.modified()).ok();
            stamp.push((real, modified));
        });
    }
    stamp
}

/// Desktop-file id: the path under `applications/` with `/` replaced by `-`.
fn desktop_file_id(relative: &Path) -> String {
    relative.to_string_lossy().replace('/', "-")
}

/// Applies the specification's listing rules to files given in precedence
/// order. The first file with an id decides it, listed or not: a user's
/// `Hidden=true` or `NoDisplay=true` copy masks the system entry of that id.
pub(crate) fn resolve_apps(sources: Vec<DesktopSource>, host: &HostEnv<'_>) -> Vec<AppEntry> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for source in sources {
        if !seen.insert(source.id) {
            continue;
        }
        let Some(raw) = parse_desktop_raw(&source.content, &host.locales) else {
            continue;
        };
        if !raw.is_listed(host) {
            continue;
        }
        if let Some(mut app) = raw.into_entry() {
            app.desktop_path = Some(source.path);
            apps.push(app);
        }
    }
    apps
}

fn executable_on_path(binary: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let is_exec = |path: &Path| {
        fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    };
    if binary.contains('/') {
        return is_exec(Path::new(binary));
    }
    env::var_os("PATH")
        .map(|path| env::split_paths(&path).any(|dir| is_exec(&dir.join(binary))))
        .unwrap_or(false)
}

fn split_list(value: &str, separator: char) -> Vec<String> {
    value
        .split(separator)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(ToString::to_string)
        .collect()
}

/// The `[Desktop Entry]` keys that decide listing and launching.
#[derive(Debug, Default)]
struct RawDesktop {
    name: Option<String>,
    exec: Option<String>,
    comment: Option<String>,
    generic_name: Option<String>,
    keywords: Option<String>,
    /// Name, GenericName and Keywords for the current locale, each with the
    /// rank of the locale key it came from (lower is better).
    localized: [Option<(usize, String)>; 3],
    icon: Option<String>,
    no_display: bool,
    hidden: bool,
    terminal: bool,
    try_exec: Option<String>,
    only_show_in: Vec<String>,
    not_show_in: Vec<String>,
}

impl RawDesktop {
    fn is_listed(&self, host: &HostEnv<'_>) -> bool {
        if self.no_display || self.hidden {
            return false;
        }
        let on_desktop = |list: &[String]| {
            list.iter()
                .any(|name| host.current_desktops.iter().any(|current| current == name))
        };
        if !self.only_show_in.is_empty() && !on_desktop(&self.only_show_in) {
            return false;
        }
        if on_desktop(&self.not_show_in) {
            return false;
        }
        match self.try_exec.as_deref() {
            Some(binary) if !binary.is_empty() => (host.is_executable)(binary),
            _ => true,
        }
    }

    /// The other words the app can be found by.
    fn also_lower(&self) -> String {
        let localized = self.localized.iter().flatten().map(|(_, value)| value);
        [&self.generic_name, &self.keywords]
            .into_iter()
            .flatten()
            .chain(localized)
            .flat_map(|value| value.split(';'))
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
            .to_lowercase()
    }

    fn into_entry(self) -> Option<AppEntry> {
        let also_lower = self.also_lower();
        let exec_raw = self.exec?;
        let exec = clean_desktop_exec(&exec_raw);
        let icon_name = self
            .icon
            .unwrap_or_else(|| "application-x-executable-symbolic".to_string());
        let exec_name = exec
            .split_whitespace()
            .next()
            .map(|bin| {
                Path::new(bin)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(bin)
                    .to_string()
            })
            .unwrap_or_default();

        Some(AppEntry {
            name: self.name?,
            exec,
            exec_raw,
            exec_name,
            comment: self.comment,
            also_lower,
            icon_name,
            desktop_path: None,
            terminal: self.terminal,
        })
    }
}

fn parse_desktop_raw(content: &str, locales: &[String]) -> Option<RawDesktop> {
    let mut raw = RawDesktop::default();
    // Only the `[Desktop Entry]` group describes the app itself. Later
    // `[Desktop Action …]` groups carry their own Name=/Exec= which must not
    // overwrite the app's (otherwise e.g. LibreWolf becomes "Profile Manager").
    let mut in_desktop_entry = false;
    let mut found_group = false;

    for line in content.lines().map(str::trim) {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            found_group |= in_desktop_entry;
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        // Whitespace around `=` is tolerated even though the specification
        // does not write it: real files have `Name = Foo`.
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if let Some((base, locale)) = key.strip_suffix(']').and_then(|key| key.split_once('[')) {
            let slot = ["Name", "GenericName", "Keywords"]
                .iter()
                .position(|known| *known == base);
            let rank = locales.iter().position(|wanted| wanted == locale);
            if let (Some(slot), Some(rank)) = (slot, rank)
                && raw.localized[slot]
                    .as_ref()
                    .is_none_or(|(best, _)| rank < *best)
            {
                raw.localized[slot] = Some((rank, value.to_string()));
            }
            continue;
        }
        match key {
            "Name" => raw.name = Some(value.to_string()),
            "Exec" => raw.exec = Some(value.to_string()),
            "Comment" => raw.comment = Some(value.to_string()),
            "GenericName" => raw.generic_name = Some(value.to_string()),
            "Keywords" => raw.keywords = Some(value.to_string()),
            "Icon" => raw.icon = Some(value.to_string()),
            "NoDisplay" => raw.no_display = value == "true",
            "Hidden" => raw.hidden = value == "true",
            "Terminal" => raw.terminal = value == "true",
            "TryExec" => raw.try_exec = Some(value.to_string()),
            "OnlyShowIn" => raw.only_show_in = split_list(value, ';'),
            "NotShowIn" => raw.not_show_in = split_list(value, ';'),
            _ => {}
        }
    }
    found_group.then_some(raw)
}

#[cfg(test)]
/// A single entry parsed on its own, ignoring host-dependent rules
/// (`TryExec`, `OnlyShowIn`/`NotShowIn`); `Hidden`/`NoDisplay` still hide it.
pub(crate) fn parse_desktop_content(content: &str) -> Option<AppEntry> {
    let raw = parse_desktop_raw(content, &[])?;
    if raw.no_display || raw.hidden {
        return None;
    }
    raw.into_entry()
}

/// Program and arguments from a `.desktop` `Exec` value (P4.2).
///
/// Implements the Desktop Entry Specification's rules for quoting, backslash
/// escaping and field codes, because the result is handed to `execve` directly.
/// Field codes that would name files (`%f`, `%F`, `%u`, `%U`) are dropped: the
/// palette launches an application, it has no file arguments to pass. Codes the
/// specification marks deprecated are dropped as well.
///
/// `env VAR=value app` needs no special treatment: `env` is a real program, and
/// with a direct exec it receives `VAR=value` as its own argument and applies it
/// to the child itself.
pub(crate) fn desktop_exec_argv(
    exec: &str,
    name: &str,
    icon: Option<&str>,
    desktop_path: Option<&str>,
) -> Option<(String, Vec<String>)> {
    let tokens = split_desktop_exec(exec);

    let mut argv: Vec<String> = Vec::new();
    for token in tokens {
        match token.as_str() {
            // %i expands to two arguments, and only when an icon is known.
            "%i" => {
                if let Some(icon) = icon {
                    argv.push("--icon".to_string());
                    argv.push(icon.to_string());
                }
            }
            "%c" => argv.push(name.to_string()),
            "%k" => {
                if let Some(path) = desktop_path {
                    argv.push(path.to_string());
                }
            }
            // No file arguments, and the deprecated codes.
            "%f" | "%F" | "%u" | "%U" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            other => {
                let (expanded, removed_code) = expand_field_codes(other, name, desktop_path);
                // A token that was nothing but a dropped code disappears; one
                // that was explicitly quoted empty stays an empty argument.
                if !expanded.is_empty() || !removed_code {
                    argv.push(expanded);
                }
            }
        }
    }

    let program = argv.first()?.clone();
    argv.remove(0);
    Some((program, argv))
}

/// Split an `Exec` value into arguments, honouring double quotes and the
/// backslash escapes the specification defines.
fn split_desktop_exec(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut token = String::new();
    let mut in_token = false;
    let mut quoted = false;
    let mut chars = exec.chars();

    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                // "\\" is a backslash, "\"" a quote and so on: the escaped
                // character stands for itself.
                if let Some(escaped) = chars.next() {
                    token.push(escaped);
                }
                in_token = true;
            }
            '"' => {
                quoted = !quoted;
                // `""` is one empty argument, not no argument.
                in_token = true;
            }
            c if c.is_whitespace() && !quoted => {
                if in_token {
                    args.push(std::mem::take(&mut token));
                    in_token = false;
                }
            }
            c => {
                token.push(c);
                in_token = true;
            }
        }
    }

    if in_token {
        args.push(token);
    }
    args
}

/// Expand `%`-codes inside one argument. Returns the expansion and whether a
/// code was removed, so a token that was only a code can be dropped.
fn expand_field_codes(token: &str, name: &str, desktop_path: Option<&str>) -> (String, bool) {
    let mut out = String::with_capacity(token.len());
    let mut removed = false;
    let mut chars = token.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some('c') => out.push_str(name),
            Some('k') => {
                if let Some(path) = desktop_path {
                    out.push_str(path);
                } else {
                    removed = true;
                }
            }
            // Every other code, including the documented ones: dropped.
            Some(_) => removed = true,
            // A trailing `%` is not a code.
            None => out.push('%'),
        }
    }

    (out, removed)
}

pub(crate) fn clean_desktop_exec(exec: &str) -> String {
    exec.split_whitespace()
        .filter(|part| !part.starts_with('%'))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The terminal for `Terminal=true` apps, found on first use: scanning PATH is
/// wasted work on the many searches that match no such app.
pub(crate) struct TerminalPick<'a> {
    preferred: Option<&'a str>,
    resolved: std::cell::OnceCell<String>,
}

impl<'a> TerminalPick<'a> {
    pub(crate) fn new(preferred: Option<&'a str>) -> Self {
        Self {
            preferred,
            resolved: std::cell::OnceCell::new(),
        }
    }

    fn get(&self) -> &str {
        self.resolved.get_or_init(|| {
            crate::services::terminal::detect_terminal(self.preferred)
                .or_else(|| self.preferred.map(ToString::to_string))
                .unwrap_or_else(|| "xterm".to_string())
        })
    }
}

pub(crate) fn search_apps(
    apps: &[AppEntry],
    query: &str,
    terminal: &TerminalPick<'_>,
) -> Vec<Action> {
    let query_lower = query.trim().to_lowercase();
    apps.iter()
        .filter_map(|app| {
            let also = fuzzy_score_lower(&app.also_lower, &query_lower)
                .filter(|score| *score >= WORD_START_SCORE)
                .map(|_| ALSO_KNOWN_AS_SCORE);
            let haystack = {
                let mut h = app.name.clone();
                if !app.exec_name.is_empty() && app.exec_name != app.name {
                    h.push(' ');
                    h.push_str(&app.exec_name);
                }
                if let Some(c) = &app.comment {
                    h.push(' ');
                    h.push_str(c);
                }
                h
            };
            // The name alone, too: the exec name and comment appended to it
            // turned an exact name into a mere prefix (361 instead of 500),
            // so a file with the same name outranked the app (Q6.2).
            let score = fuzzy_score(&haystack, query)
                .max(fuzzy_score(&app.name, query))
                .max(also)?;
            Some(app_action(app, score + 100, terminal))
        })
        .collect()
}

pub(crate) fn app_action(app: &AppEntry, score: i32, terminal: &TerminalPick<'_>) -> Action {
    // P4.2: the app's own argv, not its `Exec` line handed to a shell. `sh -c`
    // made every quoted argument and every `%`-code a place where a `.desktop`
    // file's contents could become a second command.
    let kind = match desktop_exec_argv(
        &app.exec_raw,
        &app.name,
        Some(app.icon_name.as_str()),
        app.desktop_path.as_deref(),
    ) {
        Some((program, args)) => {
            let command = ProcessCommand::new(program, args);
            ActionKind::Command(if app.terminal {
                command.in_terminal(terminal.get(), false)
            } else {
                command
            })
        }
        None => ActionKind::None,
    };

    let detail = app
        .comment
        .as_deref()
        .filter(|comment| !comment.trim().is_empty())
        .unwrap_or(&app.exec);
    // Pins, aliases and the fallback usage key are `App:<title>`, and stored
    // ones must keep matching, so the identity is left alone; the packaging
    // marker in the subtitle is what tells a Flatpak copy from the native one.
    let subtitle = match packaging_label(app.desktop_path.as_deref()) {
        Some(label) => format!("{label} · {detail}"),
        None => detail.to_string(),
    };
    let mut action = Action::new("App", &app.name, kind, score)
        .with_subtitle(subtitle)
        .with_icon(&app.icon_name);
    action.runs_in_terminal = app.terminal;
    action
}

/// "Flatpak" or "Snap" when the `.desktop` file comes from that packaging.
fn packaging_label(desktop_path: Option<&str>) -> Option<&'static str> {
    let path = desktop_path?;
    if path.contains("/flatpak/exports/") {
        Some("Flatpak")
    } else if path.contains("/snapd/desktop/") {
        Some("Snap")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_symlink_loop_lists_each_app_once() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        fs::create_dir_all(apps.join("sub")).unwrap();
        fs::write(apps.join("sub/foo.desktop"), "[Desktop Entry]\nName=Foo\n").unwrap();
        std::os::unix::fs::symlink(&apps, apps.join("sub/loop")).unwrap();

        let mut sources = Vec::new();
        collect_desktop_files(&apps, &mut sources);
        let ids: Vec<&str> = sources.iter().map(|source| source.id.as_str()).collect();
        assert_eq!(ids, ["sub-foo.desktop"]);
    }

    #[test]
    fn desktop_actions_do_not_override_main_entry() {
        // Mirrors librewolf.desktop: a [Desktop Entry] followed by action groups
        // whose Name=/Exec= must not leak into the app itself.
        let app = parse_desktop_content(
            "[Desktop Entry]\n\
             Name=LibreWolf\n\
             Exec=librewolf --name librewolf %U\n\
             Type=Application\n\
             \n\
             [Desktop Action new-private-window]\n\
             Exec=librewolf --private-window %U\n\
             Name=New Private Window\n\
             \n\
             [Desktop Action profile-manager-window]\n\
             Exec=librewolf --ProfileManager\n\
             Name=Profile Manager\n",
        )
        .expect("desktop entry parses");

        assert_eq!(app.name, "LibreWolf");
        assert_eq!(app.exec, "librewolf --name librewolf");
        assert!(fuzzy_score("LibreWolf librewolf", "librewolf").is_some());
    }

    fn app(name: &str, exec: &str) -> AppEntry {
        AppEntry {
            name: name.to_string(),
            exec: clean_desktop_exec(exec),
            exec_raw: exec.to_string(),
            exec_name: "app".to_string(),
            comment: None,
            also_lower: String::new(),
            icon_name: "icon".to_string(),
            desktop_path: Some("/usr/share/applications/app.desktop".to_string()),
            terminal: false,
        }
    }

    #[test]
    fn desktop_exec_with_quotes_splits_like_the_spec() {
        let (program, args) = desktop_exec_argv(
            "app \"an argument with spaces\" --flag \"\" --quoted=\"a b\"",
            "App",
            None,
            None,
        )
        .expect("an executable");

        assert_eq!(program, "app");
        assert_eq!(
            args,
            vec![
                "an argument with spaces".to_string(),
                // An explicitly empty argument stays an argument.
                "--flag".to_string(),
                String::new(),
                "--quoted=a b".to_string(),
            ]
        );
    }

    #[test]
    fn backslash_escapes_are_undone_before_exec() {
        // The value as it appears in a .desktop file: one argument containing
        // backslashes, written with `\\` escapes.
        let (_, args) = desktop_exec_argv(r#"app "C:\\Program Files\\""#, "App", None, None)
            .expect("an executable");
        assert_eq!(args[0], r"C:\Program Files\");

        // And a quote inside an argument, escaped with a backslash, is a quote
        // and not the end of the argument.
        let (_, args) =
            desktop_exec_argv(r#"app say\"hi\""#, "App", None, None).expect("an executable");
        assert_eq!(args[0], "say\"hi\"");
    }

    #[test]
    fn field_codes_are_expanded_or_dropped() {
        let (program, args) = desktop_exec_argv(
            "app %U --name %c --desktop %k %i %% done",
            "My App",
            Some("my-icon"),
            Some("/usr/share/applications/my.desktop"),
        )
        .expect("an executable");

        assert_eq!(program, "app");
        assert_eq!(
            args,
            vec![
                // %U: no file arguments to pass, so it disappears entirely.
                "--name".to_string(),
                "My App".to_string(),
                "--desktop".to_string(),
                "/usr/share/applications/my.desktop".to_string(),
                "--icon".to_string(),
                "my-icon".to_string(),
                "%".to_string(),
                "done".to_string(),
            ]
        );
    }

    #[test]
    fn env_prefixed_exec_keeps_env_as_the_program() {
        // The `env VAR=value cmd` form needs no rewriting: with a direct exec,
        // `env` gets its own argument and applies it to the child itself.
        let (program, args) =
            desktop_exec_argv("env FOO=bar app --flag", "App", None, None).expect("env exists");

        assert_eq!(program, "env");
        assert_eq!(
            args,
            vec![
                "FOO=bar".to_string(),
                "app".to_string(),
                "--flag".to_string()
            ]
        );
    }

    #[test]
    fn an_app_action_carries_argv_instead_of_a_shell_line() {
        // The regression: this used to be `ActionKind::Launch(exec)`, which ran
        // the whole `Exec` value through `sh -c`.
        let action = app_action(&app("App", "app --flag %U"), 100, &TerminalPick::new(None));

        match action.kind {
            ActionKind::Command(command) => {
                assert_eq!(command.program, "app");
                assert_eq!(command.args, vec!["--flag".to_string()]);
            }
            other => panic!("expected an argv command, got {other:?}"),
        }
    }

    #[test]
    fn an_exec_without_a_program_does_not_become_a_shell_command() {
        // `Exec=%U` names no program at all: there is nothing to run, and
        // inventing a shell line here is exactly what this change removed.
        let action = app_action(&app("App", "%U"), 100, &TerminalPick::new(None));
        assert!(matches!(action.kind, ActionKind::None));
    }

    fn src(id: &str, content: &str) -> DesktopSource {
        DesktopSource {
            id: id.to_string(),
            path: format!("/apps/{id}"),
            content: content.to_string(),
        }
    }

    fn entry(name: &str, extra: &str) -> String {
        format!("[Desktop Entry]\nType=Application\nName={name}\nExec={name}\n{extra}")
    }

    fn resolve(sources: Vec<DesktopSource>, desktops: &[&str], on_path: &[&str]) -> Vec<String> {
        let on_path: Vec<String> = on_path.iter().map(|s| (*s).to_string()).collect();
        let is_executable = move |bin: &str| on_path.iter().any(|p| p == bin);
        let host = HostEnv {
            current_desktops: desktops.iter().map(|s| (*s).to_string()).collect(),
            locales: Vec::new(),
            is_executable: &is_executable,
        };
        resolve_apps(sources, &host)
            .into_iter()
            .map(|app| app.name)
            .collect()
    }

    #[test]
    fn desktop_file_ids_replace_slashes() {
        assert_eq!(
            desktop_file_id(Path::new("kde/org.kde.app.desktop")),
            "kde-org.kde.app.desktop"
        );
        assert_eq!(desktop_file_id(Path::new("a.desktop")), "a.desktop");
    }

    #[test]
    fn the_first_file_with_an_id_wins() {
        let names = resolve(
            vec![
                src("a.desktop", &entry("User A", "")),
                src("a.desktop", &entry("System A", "")),
                src("b.desktop", &entry("Same Name", "")),
                src("c.desktop", &entry("Same Name", "")),
            ],
            &[],
            &[],
        );
        // Same id dedupes; different ids with equal names are different apps.
        assert_eq!(names, vec!["User A", "Same Name", "Same Name"]);
    }

    #[test]
    fn a_masking_override_hides_the_system_entry() {
        for mask in ["Hidden=true\n", "NoDisplay=true\n"] {
            let names = resolve(
                vec![
                    src("x.desktop", &entry("User X", mask)),
                    src("x.desktop", &entry("System X", "")),
                    src("y.desktop", &entry("Y", "")),
                ],
                &[],
                &[],
            );
            assert_eq!(names, vec!["Y"], "{mask}");
        }
    }

    #[test]
    fn try_exec_must_be_found() {
        let files = || {
            vec![
                src("a.desktop", &entry("Has", "TryExec=present\n")),
                src("b.desktop", &entry("Lacks", "TryExec=absent\n")),
                src("c.desktop", &entry("None", "")),
            ]
        };
        assert_eq!(resolve(files(), &[], &["present"]), vec!["Has", "None"]);
    }

    #[test]
    fn only_show_in_and_not_show_in_follow_the_current_desktop() {
        let files = || {
            vec![
                src("a.desktop", &entry("OnlyGnome", "OnlyShowIn=GNOME;KDE;\n")),
                src("b.desktop", &entry("NotNiri", "NotShowIn=niri;\n")),
                src("c.desktop", &entry("Plain", "")),
            ]
        };
        assert_eq!(resolve(files(), &["niri"], &[]), vec!["Plain"]);
        // XDG_CURRENT_DESKTOP is a list: any match counts.
        assert_eq!(
            resolve(files(), &["ubuntu", "GNOME"], &[]),
            vec!["OnlyGnome", "NotNiri", "Plain"]
        );
        assert_eq!(resolve(files(), &["sway"], &[]), vec!["NotNiri", "Plain"]);
    }

    #[test]
    fn spaces_around_equals_are_tolerated_and_localized_keys_ignored() {
        let app = parse_desktop_content(
            "[Desktop Entry]\nName = Foo\nName[ru] = Фу\nExec = foo --bar\nIcon = foo-icon\n",
        )
        .expect("parses");
        assert_eq!(app.name, "Foo");
        assert_eq!(app.exec_raw, "foo --bar");
        assert_eq!(app.icon_name, "foo-icon");
    }

    #[test]
    fn same_named_flatpak_and_native_apps_are_told_apart_by_subtitle() {
        let pick = TerminalPick::new(Some("foot"));
        let mut native = app("Firefox", "firefox");
        native.desktop_path = Some("/usr/share/applications/firefox.desktop".to_string());
        let mut flatpak = app("Firefox", "flatpak run org.mozilla.firefox");
        flatpak.desktop_path = Some(
            "/var/lib/flatpak/exports/share/applications/org.mozilla.firefox.desktop".to_string(),
        );
        let native = app_action(&native, 1, &pick);
        let flatpak = app_action(&flatpak, 1, &pick);
        assert!(flatpak.subtitle.starts_with("Flatpak · "));
        assert!(!native.subtitle.contains("Flatpak"));
        assert_ne!(native.subtitle, flatpak.subtitle);
    }

    #[test]
    fn a_terminal_app_is_marked_as_running_in_a_terminal() {
        let pick = TerminalPick::new(Some("foot"));
        assert!(app_action(&terminal_app("htop"), 1, &pick).runs_in_terminal);
        assert!(!app_action(&app("Firefox", "firefox"), 1, &pick).runs_in_terminal);
    }

    #[test]
    fn terminal_true_is_parsed() {
        let app = parse_desktop_content(&entry("htop", "Terminal=true\n")).unwrap();
        assert!(app.terminal);
        let app = parse_desktop_content(&entry("gui", "Terminal=false\n")).unwrap();
        assert!(!app.terminal);
    }

    fn terminal_app(exec: &str) -> AppEntry {
        AppEntry {
            terminal: true,
            ..app("htop", exec)
        }
    }

    fn command_of(action: Action) -> ProcessCommand {
        match action.kind {
            ActionKind::Command(command) => command,
            other => panic!("expected a command, got {other:?}"),
        }
    }

    fn pick(terminal: &str) -> TerminalPick<'_> {
        TerminalPick::new(Some(terminal))
    }

    #[test]
    fn a_terminal_app_launches_through_the_terminal() {
        // `foot` may not be installed on the host; `kitty` resolution falls
        // back to the preferred name, so the template is still checked.
        let pick = TerminalPick {
            preferred: None,
            resolved: std::cell::OnceCell::from("foot".to_string()),
        };
        let command = command_of(app_action(&terminal_app("htop"), 1, &pick));
        assert_eq!(command.program, "foot");
        assert_eq!(command.args, vec!["-e", "htop"]);
    }

    #[test]
    fn terminal_launch_keeps_awkward_exec_arguments_intact() {
        let pick = TerminalPick {
            preferred: None,
            resolved: std::cell::OnceCell::from("foot".to_string()),
        };
        let command = command_of(app_action(
            &terminal_app("\"/opt/my tools/run it\" x;reboot.sh"),
            1,
            &pick,
        ));
        assert_eq!(
            command.args,
            vec!["-e", "/opt/my tools/run it", "x;reboot.sh"]
        );

        let command = command_of(app_action(&terminal_app("sh -c \"a; b\""), 1, &pick));
        assert_eq!(command.args, vec!["-e", "sh", "-c", "a; b"]);
    }

    #[test]
    fn a_gui_app_is_not_wrapped() {
        let command = command_of(app_action(&app("App", "app"), 1, &pick("foot")));
        assert_eq!(command.program, "app");
    }

    #[test]
    fn locale_keys_are_tried_in_the_specified_order() {
        assert_eq!(
            locale_candidates("sr_RS.UTF-8@latin"),
            ["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
        assert_eq!(locale_candidates("ru_RU.UTF-8"), ["ru_RU", "ru"]);
        for none in ["", "C", "C.UTF-8", "POSIX"] {
            assert!(locale_candidates(none).is_empty(), "{none}");
        }
    }

    fn resolve_in(locale: &str, content: &str) -> AppEntry {
        let host = HostEnv {
            current_desktops: Vec::new(),
            locales: locale_candidates(locale),
            is_executable: &|_| true,
        };
        resolve_apps(vec![src("a.desktop", content)], &host)
            .pop()
            .expect("listed")
    }

    const FIREFOX: &str = "[Desktop Entry]\n\
        Name=Firefox\n\
        Name[ru]=Огнелис\n\
        GenericName[ru_RU]=Веб-браузер\n\
        GenericName[ru]=Обозреватель\n\
        GenericName=Web Browser\n\
        Keywords=Internet;WWW;pdf;\n\
        Keywords[ru]=интернет;сеть;\n\
        Keywords[de]=Netz;\n\
        Comment=Browse the World Wide Web\n\
        Exec=firefox %u\n";

    #[test]
    fn an_app_is_found_by_generic_name_keywords_and_localized_name() {
        let apps = [resolve_in("ru_RU.UTF-8", FIREFOX)];
        let found = |query: &str| {
            search_apps(&apps, query, &TerminalPick::new(Some("foot")))
                .first()
                .map(|action| (action.title.clone(), action.score))
        };
        let below_name = Some(("Firefox".to_string(), ALSO_KNOWN_AS_SCORE + 100));
        for query in ["browser", "PDF", "огнелис", "браузер", "сеть"] {
            assert_eq!(found(query), below_name, "{query}");
        }
        // `ru_RU` beats `ru`, another language is not read, and a match inside
        // a word is not enough.
        for query in ["обозреватель", "netz", "рнет"] {
            assert_eq!(found(query), None, "{query}");
        }
        assert!(found("fire").expect("by name").1 > ALSO_KNOWN_AS_SCORE + 100);
    }

    #[test]
    fn without_a_locale_only_the_plain_keys_are_searched() {
        let app = resolve_in("C", FIREFOX);
        assert_eq!(app.also_lower, "web browser\ninternet\nwww\npdf");
        assert_eq!(app.name, "Firefox");
    }

    #[test]
    fn a_replaced_profile_link_changes_the_stamp_even_with_equal_mtimes() {
        let dir = tempfile::tempdir().unwrap();
        let generation = |name: &str| {
            let apps = dir.path().join(name).join("applications");
            fs::create_dir_all(&apps).unwrap();
            fs::write(apps.join("a.desktop"), "x").unwrap();
            for path in [apps.join("a.desktop"), apps.clone()] {
                fs::File::open(path)
                    .unwrap()
                    .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
                    .unwrap();
            }
            dir.path().join(name)
        };
        let (first, second) = (generation("gen1"), generation("gen2"));
        let profile = dir.path().join("profile");
        std::os::unix::fs::symlink(&first, &profile).unwrap();
        let dirs = [profile.join("applications")];
        let before = apps_stamp(&dirs);
        assert_eq!(before, apps_stamp(&dirs));

        fs::remove_file(&profile).unwrap();
        std::os::unix::fs::symlink(&second, &profile).unwrap();
        assert_ne!(before, apps_stamp(&dirs));
    }

    #[test]
    fn a_file_added_to_a_nested_or_new_folder_changes_the_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let apps = dir.path().join("applications");
        let dirs = [apps.clone()];
        let missing = apps_stamp(&dirs);
        fs::create_dir_all(apps.join("kde")).unwrap();
        let empty = apps_stamp(&dirs);
        assert_ne!(missing, empty);
        fs::write(apps.join("kde/a.desktop"), "x").unwrap();
        assert_ne!(empty, apps_stamp(&dirs));
    }
}

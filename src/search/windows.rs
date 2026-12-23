use std::collections::HashMap;
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::action::{Action, ActionKind, ProcessCommand, ShellCommand};
use crate::search::fuzzy_score;
use crate::search::system::SystemActionEntry;

/// A cold compositor client (spawning `niri msg`/`hyprctl` for the first time)
/// regularly needs more than 200 ms, which used to look like a hang (M-5).
const WINDOW_QUERY_TIMEOUT: Duration = Duration::from_millis(500);
const WINDOW_CACHE_TTL: Duration = Duration::from_secs(2);
/// How old a list may be and still stand in for a compositor that stopped
/// answering: long enough to ride out one slow reply, no longer.
const WINDOW_STALE_LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowBackend {
    Niri,
    Hyprland,
    Sway,
}

#[derive(Debug, Clone)]
struct WindowSnapshot {
    backend: WindowBackend,
    windows: Vec<serde_json::Value>,
}

/// What the compositor last said, and when. Times count from [`uptime`].
#[derive(Debug, Default)]
struct WindowCache {
    /// The last successful answer; an empty list is one.
    answered: Option<(WindowSnapshot, Duration)>,
    /// Set while no backend answers, so none is spawned on every keystroke.
    failed_at: Option<Duration>,
}

impl WindowCache {
    /// The list to show without asking again: `None` when it is time to ask.
    fn cached(&self, now: Duration) -> Option<Option<WindowSnapshot>> {
        let within = |at: Duration, limit: Duration| now.saturating_sub(at) <= limit;
        if self
            .failed_at
            .is_some_and(|at| within(at, WINDOW_CACHE_TTL))
        {
            return Some(self.stale(now));
        }
        self.answered
            .as_ref()
            .filter(|(_, at)| within(*at, WINDOW_CACHE_TTL))
            .map(|(snapshot, _)| Some(snapshot.clone()))
    }

    fn stale(&self, now: Duration) -> Option<WindowSnapshot> {
        self.answered
            .as_ref()
            .filter(|(_, at)| now.saturating_sub(*at) <= WINDOW_STALE_LIMIT)
            .map(|(snapshot, _)| snapshot.clone())
    }

    fn store(&mut self, answer: Option<WindowSnapshot>, now: Duration) -> Option<WindowSnapshot> {
        match answer {
            Some(snapshot) => {
                self.answered = Some((snapshot.clone(), now));
                self.failed_at = None;
                Some(snapshot)
            }
            None => {
                self.failed_at = Some(now);
                self.stale(now)
            }
        }
    }
}

/// The cached list, or a new one from `load`. The lock is not held while
/// loading, so a slow compositor never queues searches behind each other.
fn window_snapshot(
    cache: &Mutex<WindowCache>,
    clock: impl Fn() -> Duration,
    load: impl FnOnce() -> Option<WindowSnapshot>,
) -> Option<WindowSnapshot> {
    if let Some(cached) = cache.lock().ok()?.cached(clock()) {
        return cached;
    }
    let answer = load();
    // Read again: the query itself may have taken most of the TTL.
    cache.lock().ok()?.store(answer, clock())
}

fn uptime() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

fn window_snapshot_cache() -> &'static Mutex<WindowCache> {
    static CACHE: OnceLock<Mutex<WindowCache>> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

pub(crate) fn search_niri_actions(query: &str) -> Vec<Action> {
    let lower = query.trim().to_lowercase();
    let matches_prefix = lower == "niri" || lower.starts_with("niri ");
    if !matches_prefix {
        return Vec::new();
    }

    let needle = lower
        .strip_prefix("niri")
        .unwrap_or_default()
        .trim()
        .to_string();

    niri_action_entries()
        .into_iter()
        .filter_map(|entry| {
            let haystack = format!("{} {}", entry.title, entry.subtitle);
            let score = if needle.is_empty() {
                Some(0)
            } else {
                fuzzy_score(&haystack, &needle)
            }?;
            Some(
                Action::new(
                    "Niri",
                    entry.title,
                    ActionKind::Shell(ShellCommand::new(entry.command)),
                    score + 260,
                )
                .with_subtitle(entry.subtitle)
                .with_icon(entry.icon_name),
            )
        })
        .collect()
}

fn niri_action_entries() -> Vec<SystemActionEntry> {
    vec![
        SystemActionEntry {
            title: "Screenshot",
            subtitle: "Interactive screenshot with region selection",
            command: "niri msg action screenshot",
            icon_name: "camera-photo-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Screenshot screen",
            subtitle: "Capture the entire screen",
            command: "niri msg action screenshot-screen",
            icon_name: "camera-photo-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Screenshot window",
            subtitle: "Capture the focused window",
            command: "niri msg action screenshot-window",
            icon_name: "camera-photo-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Fullscreen window",
            subtitle: "Toggle fullscreen for the focused window",
            command: "niri msg action fullscreen-window",
            icon_name: "view-fullscreen-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Close window",
            subtitle: "Close the focused window",
            command: "niri msg action close-window",
            icon_name: "window-close-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Next workspace",
            subtitle: "Focus workspace below",
            command: "niri msg action focus-workspace-down",
            icon_name: "go-down-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Previous workspace",
            subtitle: "Focus workspace above",
            command: "niri msg action focus-workspace-up",
            icon_name: "go-up-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Move window to next workspace",
            subtitle: "Move focused window to workspace below",
            command: "niri msg action move-window-to-workspace-down",
            icon_name: "go-down-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Move window to previous workspace",
            subtitle: "Move focused window to workspace above",
            command: "niri msg action move-window-to-workspace-up",
            icon_name: "go-up-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Power off monitors",
            subtitle: "Turn off all monitors",
            command: "niri msg action power-off-monitors",
            icon_name: "system-shutdown-symbolic",
            hazardous: false,
        },
    ]
}

pub(crate) fn search_hyprland_actions(query: &str) -> Vec<Action> {
    let lower = query.trim().to_lowercase();
    let matches_prefix = lower == "hypr"
        || lower == "hyprland"
        || lower.starts_with("hypr ")
        || lower.starts_with("hyprland ");
    if !matches_prefix {
        return Vec::new();
    }

    let needle = if lower.starts_with("hyprland") {
        lower
            .strip_prefix("hyprland")
            .unwrap_or_default()
            .trim()
            .to_string()
    } else {
        lower
            .strip_prefix("hypr")
            .unwrap_or_default()
            .trim()
            .to_string()
    };

    hyprland_action_entries()
        .into_iter()
        .filter_map(|entry| {
            let haystack = format!("{} {}", entry.title, entry.subtitle);
            let score = if needle.is_empty() {
                Some(0)
            } else {
                fuzzy_score(&haystack, &needle)
            }?;
            Some(
                Action::new(
                    "Hyprland",
                    entry.title,
                    ActionKind::Shell(ShellCommand::new(entry.command)),
                    score + 260,
                )
                .with_subtitle(entry.subtitle)
                .with_icon(entry.icon_name),
            )
        })
        .collect()
}

fn hyprland_action_entries() -> Vec<SystemActionEntry> {
    vec![
        SystemActionEntry {
            title: "Screenshot",
            subtitle: "Interactive screenshot with region selection",
            command: "grim -g \"$(slurp)\" ~/Pictures/screenshot-$(date +%Y%m%d-%H%M%S).png",
            icon_name: "camera-photo-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Fullscreen",
            subtitle: "Toggle fullscreen for the focused window",
            command: "hyprctl dispatch fullscreen 0",
            icon_name: "view-fullscreen-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Float toggle",
            subtitle: "Toggle floating mode for the focused window",
            command: "hyprctl dispatch togglefloating",
            icon_name: "window-pop-out-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Close window",
            subtitle: "Close the active window",
            command: "hyprctl dispatch killactive",
            icon_name: "window-close-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Reload config",
            subtitle: "Reload Hyprland configuration",
            command: "hyprctl reload",
            icon_name: "view-refresh-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Next workspace",
            subtitle: "Focus the next workspace",
            command: "hyprctl dispatch workspace e+1",
            icon_name: "go-next-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Previous workspace",
            subtitle: "Focus the previous workspace",
            command: "hyprctl dispatch workspace e-1",
            icon_name: "go-previous-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Move to next workspace",
            subtitle: "Move focused window to next workspace",
            command: "hyprctl dispatch movetoworkspace e+1",
            icon_name: "go-next-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Move to previous workspace",
            subtitle: "Move focused window to previous workspace",
            command: "hyprctl dispatch movetoworkspace e-1",
            icon_name: "go-previous-symbolic",
            hazardous: false,
        },
    ]
}

pub(crate) fn search_sway_actions(query: &str) -> Vec<Action> {
    let lower = query.trim().to_lowercase();
    let matches_prefix = lower == "sway" || lower.starts_with("sway ");
    if !matches_prefix {
        return Vec::new();
    }

    let needle = lower
        .strip_prefix("sway")
        .unwrap_or_default()
        .trim()
        .to_string();

    sway_action_entries()
        .into_iter()
        .filter_map(|entry| {
            let haystack = format!("{} {}", entry.title, entry.subtitle);
            let score = if needle.is_empty() {
                Some(0)
            } else {
                fuzzy_score(&haystack, &needle)
            }?;
            Some(
                Action::new(
                    "Sway",
                    entry.title,
                    ActionKind::Shell(ShellCommand::new(entry.command)),
                    score + 260,
                )
                .with_subtitle(entry.subtitle)
                .with_icon(entry.icon_name),
            )
        })
        .collect()
}

fn sway_action_entries() -> Vec<SystemActionEntry> {
    vec![
        SystemActionEntry {
            title: "Screenshot",
            subtitle: "Capture the entire screen",
            command: "grim ~/Pictures/screenshot-$(date +%Y%m%d-%H%M%S).png",
            icon_name: "camera-photo-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Fullscreen",
            subtitle: "Toggle fullscreen for the focused window",
            command: "swaymsg fullscreen toggle",
            icon_name: "view-fullscreen-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Float toggle",
            subtitle: "Toggle floating mode for the focused window",
            command: "swaymsg floating toggle",
            icon_name: "window-pop-out-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Close window",
            subtitle: "Close the focused window",
            command: "swaymsg kill",
            icon_name: "window-close-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Reload config",
            subtitle: "Reload sway configuration",
            command: "swaymsg reload",
            icon_name: "view-refresh-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Next workspace",
            subtitle: "Focus the next workspace",
            command: "swaymsg workspace next",
            icon_name: "go-next-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Previous workspace",
            subtitle: "Focus the previous workspace",
            command: "swaymsg workspace prev",
            icon_name: "go-previous-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Move to next workspace",
            subtitle: "Move focused window to next workspace",
            command: "swaymsg move container to workspace next",
            icon_name: "go-next-symbolic",
            hazardous: false,
        },
        SystemActionEntry {
            title: "Move to previous workspace",
            subtitle: "Move focused window to previous workspace",
            command: "swaymsg move container to workspace prev",
            icon_name: "go-previous-symbolic",
            hazardous: false,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowSearchQuery {
    Explicit(String),
    Global(String),
}

pub(crate) fn parse_window_query(query: &str) -> Option<WindowSearchQuery> {
    let trimmed = query.trim();
    let lower = trimmed.to_lowercase();
    if let Some(rest) = lower
        .strip_prefix("windows ")
        .or_else(|| lower.strip_prefix("window "))
        .or_else(|| lower.strip_prefix("win "))
    {
        Some(WindowSearchQuery::Explicit(rest.trim().to_string()))
    } else if lower == "win" || lower == "window" || lower == "windows" {
        Some(WindowSearchQuery::Explicit(String::new()))
    } else if trimmed.len() >= 2 {
        Some(WindowSearchQuery::Global(trimmed.to_string()))
    } else {
        None
    }
}

pub(crate) fn search_windows(query: &str) -> Vec<Action> {
    let Some(search_mode) = parse_window_query(query) else {
        return Vec::new();
    };

    window_snapshot(window_snapshot_cache(), uptime, load_window_snapshot)
        .map(|snapshot| window_snapshot_actions(&snapshot, &search_mode))
        .unwrap_or_default()
}

fn load_window_snapshot() -> Option<WindowSnapshot> {
    // Unit tests must not see the windows open on the machine running them:
    // a live window title once outranked the result a search test expected.
    if cfg!(test) {
        return None;
    }
    for backend in window_backend_candidates() {
        if let Some(snapshot) = load_backend_snapshot(backend) {
            return Some(snapshot);
        }
    }
    None
}

/// The running compositor's name (`niri`, `hyprland`, `sway`) when the
/// environment identifies exactly one (Q1.6).
pub(crate) fn detected_compositor() -> Option<&'static str> {
    match window_backend_candidates().as_slice() {
        [WindowBackend::Niri] => Some("niri"),
        [WindowBackend::Hyprland] => Some("hyprland"),
        [WindowBackend::Sway] => Some("sway"),
        _ => None,
    }
}

fn window_backend_candidates() -> Vec<WindowBackend> {
    let env = std::env::vars().collect::<HashMap<_, _>>();
    window_backend_candidates_from_env(&env)
}

fn window_backend_candidates_from_env(env: &HashMap<String, String>) -> Vec<WindowBackend> {
    if env
        .get("NIRI_SOCKET")
        .is_some_and(|value| !value.is_empty())
        || env
            .get("XDG_CURRENT_DESKTOP")
            .is_some_and(|value| value.to_lowercase().contains("niri"))
    {
        return vec![WindowBackend::Niri];
    }
    if env
        .get("HYPRLAND_INSTANCE_SIGNATURE")
        .is_some_and(|value| !value.is_empty())
        || env
            .get("XDG_CURRENT_DESKTOP")
            .is_some_and(|value| value.to_lowercase().contains("hyprland"))
    {
        return vec![WindowBackend::Hyprland];
    }
    if env.get("SWAYSOCK").is_some_and(|value| !value.is_empty())
        || env
            .get("XDG_CURRENT_DESKTOP")
            .is_some_and(|value| value.to_lowercase().contains("sway"))
    {
        return vec![WindowBackend::Sway];
    }

    vec![
        WindowBackend::Niri,
        WindowBackend::Hyprland,
        WindowBackend::Sway,
    ]
}

fn load_backend_snapshot(backend: WindowBackend) -> Option<WindowSnapshot> {
    let windows = match backend {
        WindowBackend::Niri => command_json_value("niri", &["msg", "--json", "windows"])
            .and_then(|value| value.as_array().cloned())?,
        WindowBackend::Hyprland => command_json_value("hyprctl", &["clients", "-j"])
            .and_then(|value| value.as_array().cloned())?,
        WindowBackend::Sway => {
            let tree = command_json_value("swaymsg", &["-t", "get_tree"])?;
            let mut nodes = Vec::new();
            collect_sway_windows(&tree, &mut nodes, 0);
            nodes.into_iter().cloned().collect()
        }
    };

    // No windows is an answer too: caching nothing for it left the last
    // closed window listed for good.
    Some(WindowSnapshot { backend, windows })
}

fn command_json_value(program: &str, args: &[&str]) -> Option<serde_json::Value> {
    let output = command_output_with_timeout(program, args, WINDOW_QUERY_TIMEOUT)?;
    if !output.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&output.stdout).ok()?;
    serde_json::from_str(text).ok()
}

/// The most a compositor reply may be: a busy session's `get_tree` is a few
/// hundred KiB; a reply past this is not read into memory.
const WINDOW_QUERY_STDOUT_CAP: usize = 16 << 20;

/// Run a compositor query under a deadline. `process::run_capped` drains the
/// pipe on a thread (M-5: a big `swaymsg -t get_tree` would otherwise block
/// in `write` and look like a hang), caps what it keeps, and kills and reaps
/// the child on every path; the hand-rolled loop here read without a cap and
/// left the child unreaped when `try_wait` failed.
fn command_output_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Option<crate::process::CappedRun> {
    let run = crate::process::run_capped(
        Command::new(program).args(args),
        timeout,
        WINDOW_QUERY_STDOUT_CAP,
        0,
    )
    .ok()?;
    // A cut-off reply is not valid JSON; better none than a parse error.
    (!run.timed_out && !run.stdout_truncated).then_some(run)
}

fn window_snapshot_actions(snapshot: &WindowSnapshot, mode: &WindowSearchQuery) -> Vec<Action> {
    let (needle, is_explicit) = match mode {
        WindowSearchQuery::Explicit(n) => (n.as_str(), true),
        WindowSearchQuery::Global(n) => (n.as_str(), false),
    };
    match snapshot.backend {
        WindowBackend::Niri => niri_window_actions(&snapshot.windows, needle, is_explicit),
        WindowBackend::Hyprland => hyprland_window_actions(&snapshot.windows, needle, is_explicit),
        WindowBackend::Sway => {
            let windows = snapshot.windows.iter().collect::<Vec<_>>();
            sway_window_actions(&windows, needle, is_explicit)
        }
    }
}

fn niri_window_actions(
    windows: &[serde_json::Value],
    needle: &str,
    is_explicit: bool,
) -> Vec<Action> {
    windows
        .iter()
        .filter_map(|w| {
            let id = w.get("id").and_then(|v| v.as_u64())?;
            let title = w
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("(no title)");
            let app_id = w.get("app_id").and_then(|v| v.as_str()).unwrap_or("");
            let haystack = format!("{title} {app_id}");
            let score = if needle.is_empty() {
                Some(0)
            } else {
                fuzzy_score(&haystack, needle)
            }?;
            let final_score = if is_explicit {
                score + 280
            } else {
                score + 140
            };
            Some(
                Action::new(
                    "Window",
                    title,
                    ActionKind::Command(ProcessCommand::new(
                        "niri",
                        vec![
                            "msg".to_string(),
                            "action".to_string(),
                            "focus-window".to_string(),
                            "--id".to_string(),
                            id.to_string(),
                        ],
                    )),
                    final_score,
                )
                .with_subtitle(app_id)
                .with_icon("window-symbolic"),
            )
        })
        .collect()
}

fn hyprland_window_actions(
    windows: &[serde_json::Value],
    needle: &str,
    is_explicit: bool,
) -> Vec<Action> {
    windows
        .iter()
        .filter_map(|w| {
            let addr = w.get("address").and_then(|v| v.as_str())?;
            let title = w
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("(no title)");
            let class = w.get("class").and_then(|v| v.as_str()).unwrap_or("");
            let haystack = format!("{title} {class}");
            let score = if needle.is_empty() {
                Some(0)
            } else {
                fuzzy_score(&haystack, needle)
            }?;
            let final_score = if is_explicit {
                score + 280
            } else {
                score + 140
            };
            Some(
                Action::new(
                    "Window",
                    title,
                    ActionKind::Command(ProcessCommand::new(
                        "hyprctl",
                        vec![
                            "dispatch".to_string(),
                            "focuswindow".to_string(),
                            format!("address:{addr}"),
                        ],
                    )),
                    final_score,
                )
                .with_subtitle(class)
                .with_icon("window-symbolic"),
            )
        })
        .collect()
}

const MAX_SWAY_TREE_DEPTH: usize = 32;

fn collect_sway_windows<'a>(
    node: &'a serde_json::Value,
    out: &mut Vec<&'a serde_json::Value>,
    depth: usize,
) {
    if depth > MAX_SWAY_TREE_DEPTH {
        return;
    }
    if node.get("type").and_then(|t| t.as_str()) == Some("con")
        && node
            .get("name")
            .and_then(|n| n.as_str())
            .is_some_and(|n| !n.is_empty())
    {
        out.push(node);
    }
    if let Some(nodes) = node.get("nodes").and_then(|n| n.as_array()) {
        for child in nodes {
            collect_sway_windows(child, out, depth + 1);
        }
    }
    if let Some(nodes) = node.get("floating_nodes").and_then(|n| n.as_array()) {
        for child in nodes {
            collect_sway_windows(child, out, depth + 1);
        }
    }
}

fn sway_window_actions(
    windows: &[&serde_json::Value],
    needle: &str,
    is_explicit: bool,
) -> Vec<Action> {
    windows
        .iter()
        .filter_map(|w| {
            let id = w.get("id").and_then(|v| v.as_u64())?;
            let title = w
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("(no title)");
            let app_id = w.get("app_id").and_then(|v| v.as_str()).unwrap_or("");
            let haystack = format!("{title} {app_id}");
            let score = if needle.is_empty() {
                Some(0)
            } else {
                fuzzy_score(&haystack, needle)
            }?;
            let final_score = if is_explicit {
                score + 280
            } else {
                score + 140
            };
            Some(
                Action::new(
                    "Window",
                    title,
                    ActionKind::Command(ProcessCommand::new(
                        "swaymsg",
                        vec![format!("[con_id={id}] focus")],
                    )),
                    final_score,
                )
                .with_subtitle(app_id)
                .with_icon("window-symbolic"),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(titles: &[&str]) -> WindowSnapshot {
        WindowSnapshot {
            backend: WindowBackend::Niri,
            windows: titles
                .iter()
                .map(|title| serde_json::json!({"id": 1, "title": title}))
                .collect(),
        }
    }

    /// One lookup at `second`; the flag says whether the backend was asked.
    fn ask(
        cache: &Mutex<WindowCache>,
        second: u64,
        answer: Option<WindowSnapshot>,
    ) -> (Option<usize>, bool) {
        let mut asked = false;
        let found = window_snapshot(
            cache,
            || Duration::from_secs(second),
            || {
                asked = true;
                answer
            },
        );
        (found.map(|snapshot| snapshot.windows.len()), asked)
    }

    #[test]
    fn closing_the_last_window_empties_the_list() {
        let cache = Mutex::default();
        assert_eq!(ask(&cache, 0, Some(snapshot(&["a"]))), (Some(1), true));
        assert_eq!(ask(&cache, 1, None), (Some(1), false));
        assert_eq!(ask(&cache, 3, Some(snapshot(&[]))), (Some(0), true));
        // The empty answer is cached like any other.
        assert_eq!(ask(&cache, 4, None), (Some(0), false));
    }

    #[test]
    fn a_silent_compositor_is_not_asked_on_every_keystroke() {
        let cache = Mutex::default();
        assert_eq!(ask(&cache, 0, None), (None, true));
        assert_eq!(ask(&cache, 1, None), (None, false));
        assert_eq!(ask(&cache, 3, Some(snapshot(&["a"]))), (Some(1), true));
    }

    #[test]
    fn a_stale_list_stands_in_only_for_a_while_after_an_error() {
        let cache = Mutex::default();
        ask(&cache, 0, Some(snapshot(&["a"])));
        assert_eq!(ask(&cache, 3, None), (Some(1), true));
        assert_eq!(ask(&cache, 4, None), (Some(1), false));
        assert_eq!(ask(&cache, 11, None), (None, true));
        assert_eq!(ask(&cache, 12, None), (None, false));
    }

    #[test]
    fn parse_window_query_modes() {
        assert_eq!(
            parse_window_query("win firefox"),
            Some(WindowSearchQuery::Explicit("firefox".to_string()))
        );
        assert_eq!(
            parse_window_query("window Code"),
            Some(WindowSearchQuery::Explicit("code".to_string()))
        );
        assert_eq!(
            parse_window_query("windows"),
            Some(WindowSearchQuery::Explicit(String::new()))
        );
        assert_eq!(
            parse_window_query("win"),
            Some(WindowSearchQuery::Explicit(String::new()))
        );
        assert_eq!(
            parse_window_query("firefox"),
            Some(WindowSearchQuery::Global("firefox".to_string()))
        );
        assert_eq!(parse_window_query("f"), None);
        assert_eq!(parse_window_query(""), None);
    }

    #[test]
    fn test_niri_json_windows_parsing() {
        let sample_json = r#"[
            {
                "id": 42,
                "title": "Terminal — fish",
                "app_id": "com.mitchellh.ghostty",
                "workspace_id": 1,
                "is_focused": true
            },
            {
                "id": 99,
                "title": "GitHub — Mozilla Firefox",
                "app_id": "firefox",
                "workspace_id": 2,
                "is_focused": false
            }
        ]"#;
        let windows: Vec<serde_json::Value> = serde_json::from_str(sample_json).unwrap();
        let actions = niri_window_actions(&windows, "fish", true);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].title, "Terminal — fish");
        assert_eq!(actions[0].subtitle, "com.mitchellh.ghostty");
        assert_eq!(actions[0].category, "Window");
        assert!(actions[0].score >= 280);

        let global_actions = niri_window_actions(&windows, "fire", false);
        assert_eq!(global_actions.len(), 1);
        assert_eq!(global_actions[0].title, "GitHub — Mozilla Firefox");
        assert_eq!(global_actions[0].category, "Window");
    }

    #[test]
    fn backend_candidates_prefer_detected_compositor() {
        let mut env = HashMap::new();
        env.insert("HYPRLAND_INSTANCE_SIGNATURE".to_string(), "abc".to_string());
        assert_eq!(
            window_backend_candidates_from_env(&env),
            vec![WindowBackend::Hyprland]
        );

        env.clear();
        env.insert("XDG_CURRENT_DESKTOP".to_string(), "sway".to_string());
        assert_eq!(
            window_backend_candidates_from_env(&env),
            vec![WindowBackend::Sway]
        );
    }

    #[test]
    fn backend_candidates_probe_all_without_compositor_env() {
        let env = HashMap::new();
        assert_eq!(
            window_backend_candidates_from_env(&env),
            vec![
                WindowBackend::Niri,
                WindowBackend::Hyprland,
                WindowBackend::Sway,
            ]
        );
    }

    #[test]
    fn command_output_with_timeout_stops_slow_process() {
        let output = command_output_with_timeout("sleep", &["1"], Duration::from_millis(50));
        assert!(output.is_none());
    }

    #[test]
    fn large_output_is_not_lost() {
        // 1 MiB is far more than the 64 KiB pipe buffer: the child blocks in
        // `write` until somebody drains the pipe (M-5).
        let output = command_output_with_timeout(
            "sh",
            &["-c", "yes 0123456789abcdef | head -c 1048576"],
            Duration::from_secs(10),
        )
        .expect("the command finishes and its output is captured");

        assert_eq!(output.stdout.len(), 1_048_576);
        assert!(output.status.success());
    }
}

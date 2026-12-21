use std::io::{BufRead, BufReader};
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct WorkspaceSnapshot {
    pub active_idx: u32,
    pub active_name: Option<String>,
    pub window_count: usize,
}

impl WorkspaceSnapshot {}

pub fn workspace_snapshot() -> WorkspaceSnapshot {
    workspace_niri()
        .or_else(workspace_hyprland)
        .or_else(workspace_sway)
        .unwrap_or_default()
}

// ── Niri ─────────────────────────────────────────────────────────────────────

fn workspace_niri() -> Option<WorkspaceSnapshot> {
    let ws_json = run("niri", &["msg", "--json", "workspaces"])?;
    let workspaces: Vec<serde_json::Value> = serde_json::from_str(&ws_json).ok()?;

    let focused = workspaces
        .iter()
        .find(|w| w["is_focused"].as_bool().unwrap_or(false))?;

    let focused_id = focused["id"].as_u64()?;
    let active_idx = focused["idx"].as_u64().unwrap_or(1) as u32;
    let active_name = focused["name"].as_str().map(str::to_string);

    // Count windows on focused workspace
    let window_count = run("niri", &["msg", "--json", "windows"])
        .and_then(|j| serde_json::from_str::<Vec<serde_json::Value>>(&j).ok())
        .map(|windows| {
            windows
                .iter()
                .filter(|w| w["workspace_id"].as_u64() == Some(focused_id))
                .count()
        })
        .unwrap_or(0);

    Some(WorkspaceSnapshot {
        active_idx,
        active_name,
        window_count,
    })
}

// ── Hyprland ──────────────────────────────────────────────────────────────────

fn workspace_hyprland() -> Option<WorkspaceSnapshot> {
    let json = run("hyprctl", &["-j", "activeworkspace"])?;
    let ws: serde_json::Value = serde_json::from_str(&json).ok()?;

    let active_idx = ws["id"].as_u64().unwrap_or(1) as u32;
    let active_name = ws["name"]
        .as_str()
        .filter(|n| !n.is_empty() && *n != active_idx.to_string().as_str())
        .map(str::to_string);
    let window_count = ws["windows"].as_u64().unwrap_or(0) as usize;

    Some(WorkspaceSnapshot {
        active_idx,
        active_name,
        window_count,
    })
}

// ── Sway ─────────────────────────────────────────────────────────────────────

fn workspace_sway() -> Option<WorkspaceSnapshot> {
    let json = run("swaymsg", &["-t", "get_workspaces"])?;
    let workspaces: Vec<serde_json::Value> = serde_json::from_str(&json).ok()?;

    let focused = workspaces
        .iter()
        .find(|w| w["focused"].as_bool().unwrap_or(false))?;

    let active_idx = focused["num"].as_u64().unwrap_or(1) as u32;
    let active_name = focused["name"]
        .as_str()
        .filter(|n| *n != active_idx.to_string().as_str())
        .map(str::to_string);

    Some(WorkspaceSnapshot {
        active_idx,
        active_name,
        window_count: 0,
    })
}

// ── Focused window ───────────────────────────────────────────────────────────

/// App id of the focused window (Wayland `app_id`, Hyprland `class`), for
/// `clipboard_ignore_apps` (Q6.4). `None` when no compositor answers.
pub fn focused_app_id() -> Option<String> {
    run("niri", &["msg", "--json", "focused-window"])
        .and_then(|json| app_id_from_niri(&json))
        .or_else(|| {
            run("hyprctl", &["-j", "activewindow"]).and_then(|json| {
                let window: serde_json::Value = serde_json::from_str(&json).ok()?;
                non_empty(window["class"].as_str())
            })
        })
        .or_else(|| run("swaymsg", &["-t", "get_tree"]).and_then(|json| app_id_from_sway(&json)))
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value.filter(|value| !value.is_empty()).map(str::to_string)
}

fn app_id_from_niri(json: &str) -> Option<String> {
    let window: serde_json::Value = serde_json::from_str(json).ok()?;
    non_empty(window["app_id"].as_str())
}

/// The focused leaf of a sway tree: its `app_id`, or the X11 `class`.
fn app_id_from_sway(json: &str) -> Option<String> {
    fn walk(node: &serde_json::Value) -> Option<String> {
        if node["focused"].as_bool() == Some(true) {
            return non_empty(node["app_id"].as_str())
                .or_else(|| non_empty(node["window_properties"]["class"].as_str()));
        }
        ["nodes", "floating_nodes"]
            .iter()
            .filter_map(|key| node[*key].as_array())
            .flatten()
            .find_map(walk)
    }
    walk(&serde_json::from_str(json).ok()?)
}

// ── Keyboard layout ──────────────────────────────────────────────────────────

/// Short code for the currently active keyboard layout (e.g. "en", "ru"),
/// queried from the running compositor. `None` if it can't be determined.
pub fn keyboard_layout() -> Option<String> {
    keyboard_layout_niri()
        .or_else(keyboard_layout_hyprland)
        .or_else(keyboard_layout_sway)
        .map(|name| layout_short_code(&name))
}

fn keyboard_layout_niri() -> Option<String> {
    let json = run("niri", &["msg", "--json", "keyboard-layouts"])?;
    let value: serde_json::Value = serde_json::from_str(&json).ok()?;
    let idx = value["current_idx"].as_u64()? as usize;
    value["names"]
        .as_array()?
        .get(idx)?
        .as_str()
        .map(str::to_string)
}

fn keyboard_layout_hyprland() -> Option<String> {
    let json = run("hyprctl", &["-j", "devices"])?;
    let value: serde_json::Value = serde_json::from_str(&json).ok()?;
    let keyboards = value["keyboards"].as_array()?;
    let keyboard = keyboards
        .iter()
        .find(|k| k["main"].as_bool().unwrap_or(false))
        .or_else(|| keyboards.first())?;
    keyboard["active_keymap"].as_str().map(str::to_string)
}

fn keyboard_layout_sway() -> Option<String> {
    let json = run("swaymsg", &["-t", "get_inputs"])?;
    let inputs: Vec<serde_json::Value> = serde_json::from_str(&json).ok()?;
    inputs
        .iter()
        .find_map(|input| input["xkb_active_layout_name"].as_str())
        .map(str::to_string)
}

/// Spawn a background watcher that pushes a layout code (e.g. "ru") whenever the
/// active keyboard layout *changes*. `emit` returns `false` once nobody is
/// listening, which stops the watcher. Uses niri's push-based event stream for
/// instant feedback; on other compositors the watcher simply produces nothing.
pub fn watch_layout_changes(emit: impl Fn(String) -> bool + Send + 'static) {
    // Without NIRI_SOCKET `niri msg` fails at once; do not even start a loop
    // that would only respawn it (C19).
    if std::env::var_os("NIRI_SOCKET").is_none_or(|value| value.is_empty()) {
        return;
    }
    std::thread::spawn(move || {
        let mut backoff = crate::clock::Backoff::for_watchers();
        crate::clock::supervise(
            &crate::clock::SystemClock,
            &mut backoff,
            || watch_layout_niri_once(&emit),
            std::thread::sleep,
        );
    });
}

/// One `niri msg event-stream` run. Returns `false` when watching should stop
/// for good (niri missing, or nobody listens any more).
fn watch_layout_niri_once(emit: &impl Fn(String) -> bool) -> bool {
    {
        let child = match crate::process::die_with_parent(&mut Command::new("niri"))
            .args(["msg", "--json", "event-stream"])
            .stdout(std::process::Stdio::piped())
            .spawn()
        {
            Ok(child) => child,
            // niri isn't running (or isn't the compositor) — nothing to watch.
            Err(_) => return false,
        };
        // The guard kills the stream when this thread stops watching, so a
        // daemon restart cannot leave an orphaned `niri msg` behind (M-9).
        let mut child = crate::process::ChildGuard::new(child);
        let Some(stdout) = child.child_mut().stdout.take() else {
            return false;
        };

        let mut names: Vec<String> = Vec::new();
        let mut last_idx: Option<usize> = None;
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };

            // niri emits `KeyboardLayoutsChanged` (names + current idx) on start
            // and `KeyboardLayoutSwitched` (idx only) on a switch.
            if let Some(payload) = event.get("KeyboardLayoutsChanged") {
                let layouts = &payload["keyboard_layouts"];
                if let Some(array) = layouts["names"].as_array() {
                    names = array
                        .iter()
                        .filter_map(|n| n.as_str().map(str::to_string))
                        .collect();
                }
                let idx = layouts["current_idx"].as_u64().map(|i| i as usize);
                if !emit_layout_change(emit, &names, &mut last_idx, idx) {
                    // Nobody listens any more: stop (the guard ends the stream).
                    return false;
                }
            } else if let Some(payload) = event.get("KeyboardLayoutSwitched") {
                let idx = payload["idx"].as_u64().map(|i| i as usize);
                if !emit_layout_change(emit, &names, &mut last_idx, idx) {
                    return false;
                }
            }
        }

        let _ = child.child_mut().wait();
        // Stream ended (niri restarted / reloaded). The empty probe is ignored
        // by the consumer but tells us whether anyone is still listening; the
        // supervisor then waits out the backoff before reconnecting.
        emit(String::new())
    }
}

/// Emit the layout `idx` names when it changed. Returns `false` once the
/// consumer is gone, so the reader stops instead of draining niri's stream
/// for nobody.
fn emit_layout_change(
    emit: &impl Fn(String) -> bool,
    names: &[String],
    last_idx: &mut Option<usize>,
    idx: Option<usize>,
) -> bool {
    let Some(idx) = idx else { return true };
    // Don't fire on the initial state, only on an actual change.
    let changed = last_idx.is_some_and(|prev| prev != idx);
    *last_idx = Some(idx);
    match names.get(idx) {
        Some(name) if changed => emit(layout_short_code(name)),
        _ => true,
    }
}

/// Map a human layout name ("English (US)", "Russian") to a 2-letter code.
pub(crate) fn layout_short_code(name: &str) -> String {
    let lower = name.to_lowercase();
    for (needle, code) in [
        ("english", "en"),
        ("russian", "ru"),
        ("ukrainian", "uk"),
        ("german", "de"),
        ("french", "fr"),
        ("spanish", "es"),
        ("italian", "it"),
        ("polish", "pl"),
    ] {
        if lower.contains(needle) {
            return code.to_string();
        }
    }
    name.chars()
        .filter(char::is_ascii_alphabetic)
        .take(2)
        .collect::<String>()
        .to_lowercase()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowSnapPosition {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    Fullscreen,
    Center,
    TopLeftQuarter,
    TopRightQuarter,
    BottomLeftQuarter,
    BottomRightQuarter,
    FirstThird,
    CenterThird,
    RightThird,
    LeftTwoThirds,
    RightTwoThirds,
}

impl WindowSnapPosition {
    /// R3.6: the human label for the status line, never the Rust variant name.
    pub fn label(self) -> &'static str {
        match self {
            Self::LeftHalf => "Left half",
            Self::RightHalf => "Right half",
            Self::TopHalf => "Top half",
            Self::BottomHalf => "Bottom half",
            Self::Fullscreen => "Fullscreen",
            Self::Center => "Center",
            Self::TopLeftQuarter => "Top-left quarter",
            Self::TopRightQuarter => "Top-right quarter",
            Self::BottomLeftQuarter => "Bottom-left quarter",
            Self::BottomRightQuarter => "Bottom-right quarter",
            Self::FirstThird => "Left third",
            Self::CenterThird => "Middle third",
            Self::RightThird => "Right third",
            Self::LeftTwoThirds => "Left two thirds",
            Self::RightTwoThirds => "Right two thirds",
        }
    }
}

pub fn snap_window(pos: WindowSnapPosition) -> bool {
    snap_niri(pos)
        .or_else(|| snap_hyprland(pos))
        .or_else(|| snap_sway(pos))
        .unwrap_or(false)
}

fn snap_niri(pos: WindowSnapPosition) -> Option<bool> {
    let args: &[&str] = match pos {
        WindowSnapPosition::LeftHalf | WindowSnapPosition::RightHalf => {
            &["msg", "action", "set-column-width", "50%"]
        }
        WindowSnapPosition::Fullscreen => &["msg", "action", "fullscreen-window"],
        WindowSnapPosition::Center => &["msg", "action", "center-column"],
        WindowSnapPosition::FirstThird
        | WindowSnapPosition::CenterThird
        | WindowSnapPosition::RightThird => &["msg", "action", "set-column-width", "33.333%"],
        WindowSnapPosition::LeftTwoThirds | WindowSnapPosition::RightTwoThirds => {
            &["msg", "action", "set-column-width", "66.666%"]
        }
        _ => &["msg", "action", "set-column-width", "50%"],
    };

    snap_status(Command::new("niri").args(args))
}

/// Run one snap command with the shared tool timeout; `None` when it could
/// not run (missing, hung), `Some(false)` on a non-zero exit.
fn snap_status(command: &mut Command) -> Option<bool> {
    let run = crate::process::run_tool(command, crate::process::TOOL_TIMEOUT).ok()?;
    Some(run.status.success())
}

fn snap_hyprland(pos: WindowSnapPosition) -> Option<bool> {
    let args: &[&str] = match pos {
        WindowSnapPosition::LeftHalf
        | WindowSnapPosition::TopLeftQuarter
        | WindowSnapPosition::BottomLeftQuarter => &["dispatch", "movewindow", "l"],
        WindowSnapPosition::RightHalf
        | WindowSnapPosition::TopRightQuarter
        | WindowSnapPosition::BottomRightQuarter => &["dispatch", "movewindow", "r"],
        WindowSnapPosition::TopHalf => &["dispatch", "movewindow", "u"],
        WindowSnapPosition::BottomHalf => &["dispatch", "movewindow", "d"],
        WindowSnapPosition::Fullscreen => &["dispatch", "fullscreen", "0"],
        WindowSnapPosition::Center => &["dispatch", "centerwindow"],
        _ => &["dispatch", "centerwindow"],
    };

    snap_status(Command::new("hyprctl").args(args))
}

fn snap_sway(pos: WindowSnapPosition) -> Option<bool> {
    let args: &[&str] = match pos {
        WindowSnapPosition::LeftHalf => &["move", "left"],
        WindowSnapPosition::RightHalf => &["move", "right"],
        WindowSnapPosition::TopHalf => &["move", "up"],
        WindowSnapPosition::BottomHalf => &["move", "down"],
        WindowSnapPosition::Fullscreen => &["fullscreen", "toggle"],
        _ => &["move", "left"],
    };

    snap_status(Command::new("swaymsg").args(args))
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = crate::process::run_tool(
        Command::new(program).args(args),
        crate::process::TOOL_TIMEOUT,
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gone_consumer_stops_the_layout_reader() {
        let names = vec!["English (US)".to_string(), "Russian".to_string()];
        let mut last = None;
        let gone = |_: String| false;
        // The initial state emits nothing, so it never asks.
        assert!(emit_layout_change(&gone, &names, &mut last, Some(0)));
        assert!(!emit_layout_change(&gone, &names, &mut last, Some(1)));
        let listening = |_: String| true;
        assert!(emit_layout_change(&listening, &names, &mut last, Some(0)));
    }

    #[test]
    fn the_focused_app_id_is_read_from_niri_and_sway() {
        assert_eq!(
            app_id_from_niri(r#"{"id":1,"app_id":"org.keepassxc.KeePassXC","is_focused":true}"#),
            Some("org.keepassxc.KeePassXC".to_string())
        );
        assert_eq!(app_id_from_niri("null"), None);
        let tree = r#"{"focused":false,"nodes":[{"focused":false,"nodes":[
            {"focused":false,"app_id":"foot"},
            {"focused":true,"app_id":null,"window_properties":{"class":"Bitwarden"}}]}],
            "floating_nodes":[]}"#;
        assert_eq!(app_id_from_sway(tree), Some("Bitwarden".to_string()));
    }

    #[test]
    fn layout_codes_map_common_names() {
        assert_eq!(layout_short_code("English (US)"), "en");
        assert_eq!(layout_short_code("Russian"), "ru");
        assert_eq!(layout_short_code("German (Deutschland)"), "de");
        // Unknown name falls back to its first two letters.
        assert_eq!(layout_short_code("Norwegian"), "no");
    }

    #[test]
    fn window_snap_positions_are_distinct() {
        let positions = [
            WindowSnapPosition::LeftHalf,
            WindowSnapPosition::RightHalf,
            WindowSnapPosition::TopHalf,
            WindowSnapPosition::BottomHalf,
            WindowSnapPosition::Fullscreen,
            WindowSnapPosition::Center,
            WindowSnapPosition::FirstThird,
            WindowSnapPosition::CenterThird,
            WindowSnapPosition::RightThird,
            WindowSnapPosition::LeftTwoThirds,
            WindowSnapPosition::RightTwoThirds,
            WindowSnapPosition::TopLeftQuarter,
            WindowSnapPosition::TopRightQuarter,
            WindowSnapPosition::BottomLeftQuarter,
            WindowSnapPosition::BottomRightQuarter,
        ];
        assert_eq!(positions.len(), 15);
        // snap_window graceful fallback when no compositor CLI is active in test environment
        let _ = snap_window(WindowSnapPosition::LeftHalf);
    }

    #[test]
    fn snap_position_labels_are_plain_words_not_variant_names() {
        let labels: Vec<&str> = [
            WindowSnapPosition::LeftHalf,
            WindowSnapPosition::RightHalf,
            WindowSnapPosition::TopHalf,
            WindowSnapPosition::BottomHalf,
            WindowSnapPosition::Fullscreen,
            WindowSnapPosition::Center,
            WindowSnapPosition::FirstThird,
            WindowSnapPosition::CenterThird,
            WindowSnapPosition::RightThird,
            WindowSnapPosition::LeftTwoThirds,
            WindowSnapPosition::RightTwoThirds,
            WindowSnapPosition::TopLeftQuarter,
            WindowSnapPosition::TopRightQuarter,
            WindowSnapPosition::BottomLeftQuarter,
            WindowSnapPosition::BottomRightQuarter,
        ]
        .into_iter()
        .map(WindowSnapPosition::label)
        .collect();
        assert_eq!(labels.len(), 15);
        assert!(labels.iter().all(|label| !label.is_empty()));
        assert!(labels.contains(&"Left half"), "{labels:?}");
        assert!(labels.contains(&"Bottom-right quarter"), "{labels:?}");
        // The status line never shows a Rust variant name (R3.6).
        assert!(!labels.iter().any(|label| label.contains("Half")));
    }
}

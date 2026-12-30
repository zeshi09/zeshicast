mod a11y;
mod action_panel_controller;
mod clipboard_capture;
mod dmenu;
mod empty_state;
mod fonts;
mod forms;
mod keybindings;
mod launcher;
mod launcher_helpers;
mod launcher_views;
mod layer_shell;
mod markdown;
mod navigation;
mod notify_server;
mod osd;
mod panels;
mod preferences;
mod search_flow;
pub(crate) mod shortcuts;
mod status_strip;
mod style;
mod theme_colors;
mod thumbnails;
mod undo;
mod views;
mod widgets;
mod worker;

pub use dmenu::run_dmenu;
pub use forms::show_form_panel;
pub use launcher::{
    GuiState, LauncherToggle, check_command_id, command_list_lines, ensure_ui,
    launcher_toggle_action, open_deep_link, present_launcher, present_launcher_view,
    present_launcher_with_query, run_command_by_id, toggle_launcher,
};
pub use layer_shell::configure_launcher;
pub use navigation::{LauncherView, NavigationStack, set_footer_context, set_header_status};
pub(crate) use navigation::{show_footer_context_for, show_header_status_for};
pub use osd::{
    Level, LevelKind, NotificationToast, ToastKind, change_brightness, change_volume,
    destroy_cached_windows, dismiss_notification_osd, exit_deadline, exit_is_due,
    hide_notification_toast, install_audio_watcher, install_brightness_watcher, show_layout_osd,
    show_level_osd, show_notification_osd, show_notification_toast, show_toast_for, show_toast_osd,
};
pub(crate) use panels::confirm_action_panel;
pub use panels::{show_alias_panel, show_confirmation_panel, show_snippet_editor_panel};
pub use shortcuts::keyboard_help;
pub use status_strip::StatusStrip;
pub use style::{install_css, preferred_renderer};

/// Route action feedback (error toasts, notice OSDs) to the OSD widgets. The
/// action layer cannot import `ui`, so it calls whatever sink is registered
/// here; call once on the main thread at startup.
pub fn install_action_feedback() {
    use crate::action::feedback::{Feedback, set_feedback_sink};

    // Callable from any thread: hop onto the GTK main context first, since the
    // OSD widgets are not `Send`. On the main thread `invoke` runs inline.
    set_feedback_sink(|feedback| match feedback {
        Feedback::ErrorToast(message) => {
            let message = message.to_string();
            glib::MainContext::default().invoke(move || {
                show_toast_osd(None, ToastKind::Error, &message);
            });
        }
        Feedback::Notice { summary, body } => {
            let (summary, body) = (summary.to_string(), body.to_string());
            glib::MainContext::default().invoke(move || {
                show_notification_osd(None, "Zeshicast", &summary, &body, "", 4500);
            });
        }
    });
}

/// Whether the palette window is visible (P3.3).
static UI_VISIBLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// `true` while the palette is hidden.
///
/// Recurring timers check this first: a hidden palette must not repaint views,
/// re-read clocks or fork anything. Deliberate exceptions: the clipboard monitor
/// (it has to notice copies while hidden), the child reaper (it only calls
/// `waitpid`), the keyboard-layout OSD drain (a separate layer-shell surface)
/// and the in-flight result pollers, which stop on their own.
pub(crate) fn hidden() -> bool {
    !UI_VISIBLE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Keeps [`hidden`] and the background pollers in step with the window (P3.3):
/// hiding the palette pauses `poll_cache`, showing it resumes the poller and the
/// timers on their next tick.
pub(crate) fn track_window_visibility(window: &gtk::ApplicationWindow) {
    use gtk::prelude::WidgetExt;

    let update = |window: &gtk::ApplicationWindow| {
        let visible = window.is_visible();
        UI_VISIBLE.store(visible, std::sync::atomic::Ordering::Relaxed);
        crate::services::poll_cache::set_active(visible);
    };
    update(window);
    window.connect_visible_notify(update);
}

/// Periodic housekeeping for the GTK main loop.
///
/// The launcher spawns applications and shell commands fire-and-forget; this
/// sweep reaps the ones that have exited so they do not stay `<defunct>` in the
/// process table for the lifetime of the daemon (M-9).
pub fn install_child_reaper() {
    gtk::glib::timeout_add_seconds_local(1, || {
        crate::reap_finished_children();
        gtk::glib::ControlFlow::Continue
    });
}
pub(crate) use views::row_process;
pub use views::{
    ActionPanelDisplayItem, ActionPanelView, AiChatView, AudioView, ClipboardHistoryView,
    DashboardView, EmojiPickerView, ExtensionBrowserView, FontBrowserView, MediaView, NetworkView,
    NotificationsView, PreferencesView, ScriptOutputView, SnippetManagerView, SystemMonitorView,
    WifiIntent, WindowGridView, action_panel_view, activate_focused_dashboard_card,
    activate_notification_row, activate_selected_audio_device, ai_chat_view,
    audio_device_list_has_focus, audio_view, begin_script_output, clipboard_history_view,
    dashboard_nav_move, dashboard_view, dismiss_notification_row, emoji_picker_view,
    extension_browser_view, fail_script_output, finish_script_output, font_browser_view,
    media_view, move_audio_device_selection, move_audio_device_selection_by_page,
    move_audio_device_selection_to_edge, network_view, notifications_view, preferences_view,
    reset_dashboard_focus, script_output_run_is, script_output_view, set_action_panel_items,
    set_action_panel_list, set_audio_snapshot, set_clipboard_detail, set_clipboard_history_items,
    set_dashboard_audio_snapshot, set_dashboard_battery_snapshot, set_dashboard_media_snapshot,
    set_dashboard_network_snapshot, set_dashboard_notification_snapshot, set_dashboard_snapshot,
    set_dashboard_thermal, set_media_snapshot, set_network_snapshot, set_notification_snapshot,
    set_snippet_items, set_system_monitor_snapshot, set_system_monitor_thermal_snapshot,
    show_extension_detail_panel, show_wifi_password_panel, snippet_manager_view,
    start_wifi_connect, start_wifi_disconnect, system_monitor_view, toggle_audio_device_list_focus,
    toggle_default_mute, update_active_summary, wifi_intent, wifi_pending, window_grid_view,
};
pub use widgets::{
    EDGE, GUTTER, ICON_SLOT, action_panel, icon_slot, keycaps, letter_icon, letter_icon_with,
    move_selection, move_selection_by_page, move_selection_to_edge, panel_root, panel_title,
    result_row, results_list, scrollable_list, secondary_action_row, section_header,
    select_row_clamped, selection_target,
};

/// R3.6: UI labels are sentence case -- no Title Case words after the first
/// one, apart from proper nouns and names that are always spelled that way.
#[cfg(test)]
mod sentence_case_tests {
    fn source_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                source_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    // Words that are proper nouns, acronyms or fixed names in this product.
    const ALLOWED: &[&str] = &[
        "AI",
        "Assistant",
        "JSON",
        "HTTP",
        "HTTPS",
        "URL",
        "URI",
        "HTML",
        "CSS",
        "GTK",
        "Wayland",
        "Niri",
        "Hyprland",
        "Sway",
        "Rust",
        "Linux",
        "NixOS",
        "Zeshicast",
        "Ollama",
        "Google",
        "YouTube",
        "Spotify",
        "Firefox",
        "Chrome",
        "Chromium",
        "Brave",
        "BraveSoftware",
        "Brave-Browser",
        "Default",
        "Bookmarks",
        "D-Bus",
        "Wi-Fi",
        "WiFi",
        "Bluetooth",
        "WPA",
        "WPA2",
        "WPA3",
        "VPN",
        "IP",
        "MAC",
        "PID",
        "DNS",
        "GNOME",
        "KDE",
        "X11",
        "Windows",
        "macOS",
        "Unix",
        "Raycast",
        "NetworkManager",
        "PipeWire",
        "PulseAudio",
        "MPRIS",
        "Cairo",
        "Pango",
        "Noto",
        "Inter",
        "Outfit",
        "Sans",
        "Serif",
        "Mono",
        "JetBrainsMono",
        "German",
        "Russian",
        "English",
        "French",
        "Spanish",
        "Japanese",
        "Chinese",
        "Preferences",
        "German",
        "Python",
        "Nix",
        "Flake",
        "Q",
        "P",
        "R",
        "V",
        "T",
        "M",
        "B",
        "G",
        "X",
        "K",
        "Ctrl",
        "Shift",
        "Alt",
        "Super",
        "Enter",
        "Esc",
        "Tab",
        "Dmenu",
        "Entry",
        "Ollama-compatible",
    ];

    fn is_title_case(word: &str) -> bool {
        let mut chars = word.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !first.is_uppercase() {
            return false;
        }
        let Some(second) = chars.next() else {
            return false;
        };
        second.is_lowercase() && chars.any(|c| c.is_lowercase())
    }

    fn literals(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut current = String::new();
        let mut in_string = false;
        let mut escaped = false;
        for ch in line.chars() {
            if in_string {
                if escaped {
                    current.push(ch);
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    out.push(std::mem::take(&mut current));
                    in_string = false;
                } else {
                    current.push(ch);
                }
            } else if ch == '"' {
                in_string = true;
                current.clear();
            } else if ch == '/' && line.contains("//") {
                break;
            }
        }
        out
    }

    #[test]
    fn labels_are_sentence_case_not_title_case() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        source_files(&root.join("ui"), &mut files);
        source_files(&root.join("search"), &mut files);
        files.push(root.join("action.rs"));
        files.push(root.join("app").join("launch.rs"));
        assert!(!files.is_empty(), "expected to scan src");
        let mut offenders = Vec::new();
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            if text.contains("sentence_case_tests") {
                continue;
            }
            let body = text.split("#[cfg(test)]").next().unwrap_or("");
            for (number, line) in body.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.starts_with("//") {
                    continue;
                }
                for literal in literals(trimmed) {
                    if literal.contains('/') || literal.contains("org.") || literal.is_empty() {
                        continue;
                    }
                    let cleaned: String = literal
                        .chars()
                        .map(|c| if c == '{' || c == '}' { ' ' } else { c })
                        .collect();
                    // A new sentence or clause may start with a capital, so
                    // only the words after the first one of each segment count.
                    for sentence in cleaned.split(['.', ':', '!', '?']) {
                        let words: Vec<&str> = sentence
                            .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '\'')
                            .filter(|word| !word.is_empty())
                            .collect();
                        for word in words.iter().skip(1) {
                            if ALLOWED.contains(word) {
                                continue;
                            }
                            if is_title_case(word) {
                                offenders.push(format!(
                                    "{}:{}: {word:?} in {literal:?}",
                                    file.display(),
                                    number + 1
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "Title Case words in UI labels:\n{}",
            offenders.join("\n")
        );
    }
}

/// R3.2: every runtime failure in the UI goes through the toast channel; only
/// the notification daemon's startup registration is allowed to write to
/// stderr (there may be no GTK loop yet, and nobody to toast).
#[cfg(test)]
mod no_silent_errors_tests {
    fn source_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                source_files(&path, out);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                out.push(path);
            }
        }
    }

    #[test]
    fn eprintln_is_limited_to_startup_paths() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
        let mut files = Vec::new();
        source_files(&root, &mut files);
        assert!(!files.is_empty(), "expected to scan src/ui");
        let mut offenders = Vec::new();
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            // The scanner's own literal must not trip it.
            if text.contains("no_silent_errors_tests") {
                continue;
            }
            for (number, line) in text.lines().enumerate() {
                let trimmed = line.trim();
                if trimmed.starts_with("//") || !trimmed.contains("eprintln!(") {
                    continue;
                }
                let startup = file
                    .file_name()
                    .is_some_and(|name| name == "notify_server.rs")
                    && trimmed.contains("notifications: ");
                if !startup {
                    offenders.push(format!("{}:{}: {trimmed}", file.display(), number + 1));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "errors written to stderr instead of a toast:\n{}",
            offenders.join("\n")
        );
    }

    /// Words that mark a call whose failure the user must hear about (R9.4):
    /// running, copying, saving, launching and the like.
    const ACTION_WORDS: &[&str] = &[
        "execute", "copy", "save", "paste", "launch", "spawn", "insert", "delete", "clear",
        "write", "type", "open", "run", "status", "output",
    ];

    /// `let _ = …;` statements that may drop an action result on purpose:
    /// (file name, text the statement contains, why). Keep it short.
    const DISCARD_ALLOWLIST: &[(&str, &str, &str)] = &[];

    /// The names called in a statement: every identifier right before `(`.
    fn called_names(statement: &str) -> Vec<&str> {
        let bytes = statement.as_bytes();
        let mut names = Vec::new();
        for (index, byte) in bytes.iter().enumerate() {
            if *byte != b'(' {
                continue;
            }
            let end = index;
            let mut start = end;
            while start > 0
                && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_')
            {
                start -= 1;
            }
            if start < end {
                names.push(&statement[start..end]);
            }
        }
        names
    }

    fn drops_an_action_result(statement: &str) -> bool {
        called_names(statement).iter().any(|name| {
            name.split('_')
                .any(|word| ACTION_WORDS.contains(&word.to_ascii_lowercase().as_str()))
        })
    }

    #[test]
    fn the_discard_check_reads_calls_not_text() {
        assert!(drops_an_action_result(
            "let _ = Command::new(\"wpctl\").args([\"x\"]).status();"
        ));
        assert!(drops_an_action_result(
            "let _ = launcher.execute_action(a);"
        ));
        assert!(!drops_an_action_result("let _ = cr.fill();"));
        assert!(!drops_an_action_result(
            "let _ = std::fs::remove_dir_all(&dir);"
        ));
        // A word inside a string literal is not a call.
        assert!(!drops_an_action_result("let _ = tx.send(\"copy\");"));
    }

    #[test]
    fn action_results_are_not_dropped_silently() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
        let mut files = Vec::new();
        source_files(&root, &mut files);
        let mut offenders = Vec::new();
        for file in files {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            if text.contains("no_silent_errors_tests") {
                continue;
            }
            let name = file.file_name().unwrap_or_default().to_string_lossy();
            let code: Vec<&str> = text
                .lines()
                .map(|line| {
                    if line.trim().starts_with("//") {
                        ""
                    } else {
                        line
                    }
                })
                .collect();
            for (number, line) in code.iter().enumerate() {
                let Some(at) = line.find("let _ = ") else {
                    continue;
                };
                // The statement runs to the first `;`, possibly lines later.
                let mut statement = line[at..].to_string();
                for next in code.iter().skip(number + 1) {
                    if statement.contains(';') {
                        break;
                    }
                    statement.push_str(next.trim());
                }
                let statement = statement.split(';').next().unwrap_or_default();
                let allowed = DISCARD_ALLOWLIST
                    .iter()
                    .any(|(file, needle, _)| *file == name && statement.contains(needle));
                if drops_an_action_result(statement) && !allowed {
                    offenders.push(format!("{}:{}: {statement}", file.display(), number + 1));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "an action's result is dropped with `let _ =` instead of reaching a toast:\n{}",
            offenders.join("\n")
        );
    }
}

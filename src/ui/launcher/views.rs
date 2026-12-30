//! Switching between the launcher's sub-views (clipboard, snippets, network,
//! processes, preferences, extensions) and filling them (P5.2).

use super::*;

/// Fetch the Ollama model list off the main thread and fill the AI model bar.
pub(crate) fn populate_ai_models(launcher: &Rc<RefCell<Zeshicast>>, view: &crate::ui::AiChatView) {
    let endpoint = {
        let app = launcher.borrow();
        let prefs = app.get_preferences();
        prefs
            .get("ollama_endpoint")
            .or_else(|| prefs.get("local_ai_endpoint"))
            .cloned()
            .unwrap_or_else(|| "http://localhost:11434".to_string())
    };

    let launcher = Rc::clone(launcher);
    let view = view.clone();
    crate::ui::worker::spawn_blocking_then(
        move || crate::services::local_ai::list_models(&endpoint),
        move |models| fill_ai_model_bar(&launcher, &view, &models),
    );
}

/// Rebuild the model buttons; clicking one switches the active model live and
/// persists it to the `ollama_model` preference (no config editing needed).
fn fill_ai_model_bar(
    launcher: &Rc<RefCell<Zeshicast>>,
    view: &crate::ui::AiChatView,
    models: &[String],
) {
    let list = &view.model_list;
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    if models.is_empty() {
        let note = gtk::Label::new(Some("No models — is Ollama running?"));
        note.add_css_class("result-subtitle");
        note.set_valign(gtk::Align::Center);
        list.append(&note);
        return;
    }

    let current = {
        let app = launcher.borrow();
        let prefs = app.get_preferences();
        prefs
            .get("ollama_model")
            .or_else(|| prefs.get("local_ai_model"))
            .or_else(|| prefs.get("ai_model"))
            .cloned()
            .unwrap_or_default()
    };
    // Fall back to the first model if the configured one isn't installed, and
    // persist it so the next query uses something real.
    let active = if models.contains(&current) {
        current
    } else {
        let first = models[0].clone();
        if let Err(error) = launcher
            .borrow_mut()
            .update_preference("ollama_model".to_string(), first.clone())
        {
            log::warn!("failed to set default model: {error}");
            crate::ui::show_toast_osd(
                None,
                crate::ui::ToastKind::Error,
                &format!("Could not save the AI model preference: {error}"),
            );
        }
        first
    };

    for model in models {
        let btn = Button::with_label(model);
        btn.add_css_class("ai-model-btn");
        // R3.8: the current model carries a text marker, not only colour.
        crate::ui::a11y::set_active_button(&btn, model, *model == active);
        let launcher = Rc::clone(launcher);
        let siblings = list.clone();
        let model = model.clone();
        btn.connect_clicked(move |btn| {
            let mut sibling = siblings.first_child();
            while let Some(widget) = sibling {
                if let Some(other) = widget.downcast_ref::<Button>() {
                    let base = other.label().unwrap_or_default();
                    crate::ui::a11y::set_active_button(
                        other,
                        crate::ui::a11y::active_base(base.as_str()),
                        false,
                    );
                }
                sibling = widget.next_sibling();
            }
            crate::ui::a11y::set_active_button(btn, &model, true);
            if let Err(error) = launcher
                .borrow_mut()
                .update_preference("ollama_model".to_string(), model.clone())
            {
                log::warn!("failed to switch model: {error}");
                crate::ui::show_toast_osd(
                    None,
                    crate::ui::ToastKind::Error,
                    &format!("Could not switch the AI model: {error}"),
                );
            }
        });
        list.append(&btn);
    }
}

pub(crate) fn show_clipboard_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    clipboard_view: &crate::ui::ClipboardHistoryView,
    clipboard_items: &Rc<RefCell<Vec<ClipboardSummary>>>,
    launcher: &Rc<RefCell<Zeshicast>>,
) {
    refresh_clipboard_view(launcher, clipboard_view, clipboard_items);
    navigation.push(crate::ui::LauncherView::Clipboard);
    if let Some(row) = clipboard_view.list.row_at_index(0) {
        clipboard_view.list.select_row(Some(&row));
    }
    clipboard_view.list.grab_focus();
}

pub(crate) fn refresh_clipboard_view(
    launcher: &Rc<RefCell<Zeshicast>>,
    clipboard_view: &crate::ui::ClipboardHistoryView,
    clipboard_items: &Rc<RefCell<Vec<ClipboardSummary>>>,
) {
    let filter = selected_clipboard_filter(clipboard_view);
    let previous_selected = clipboard_view
        .list
        .selected_row()
        .and_then(|row| clipboard_items.borrow().get(row.index() as usize).cloned());
    let previous_value = previous_selected.as_ref().map(|item| item.value.clone());
    let previous_index = clipboard_view
        .list
        .selected_row()
        .map(|row| row.index().max(0) as usize)
        .unwrap_or(0);
    let items = launcher
        .borrow()
        .list_clipboard_history()
        .into_iter()
        .filter(|item| clipboard_filter_matches(filter, item))
        .collect::<Vec<_>>();
    // Stored before the list changes: rebuilding it fires
    // selected_rows_changed, which reads these by row index.
    clipboard_items.borrow_mut().clone_from(&items);
    crate::ui::set_clipboard_history_items(&clipboard_view.list, &items);
    let values = items
        .iter()
        .map(|item| item.value.clone())
        .collect::<Vec<_>>();
    if let Some(index) =
        crate::ui::selection_target(previous_value.as_deref(), &values, previous_index)
    {
        crate::ui::select_row_clamped(&clipboard_view.list, index);
    }
    let selected_item = clipboard_view
        .list
        .selected_row()
        .and_then(|row| clipboard_items.borrow().get(row.index() as usize).cloned());
    crate::ui::set_clipboard_detail(clipboard_view, selected_item.as_ref());
}

fn selected_clipboard_filter(view: &crate::ui::ClipboardHistoryView) -> ClipboardFilter {
    match view.filter.selected() {
        1 => ClipboardFilter::Kind(ClipboardKind::Text),
        2 => ClipboardFilter::Kind(ClipboardKind::Url),
        3 => ClipboardFilter::Kind(ClipboardKind::Command),
        4 => ClipboardFilter::Kind(ClipboardKind::Code),
        5 => ClipboardFilter::Kind(ClipboardKind::Image),
        _ => ClipboardFilter::All,
    }
}

fn clipboard_filter_matches(filter: ClipboardFilter, item: &ClipboardSummary) -> bool {
    match filter {
        ClipboardFilter::All => true,
        ClipboardFilter::Kind(kind) => item.kind == kind,
    }
}

pub(crate) fn terminate_selected_system_process_or_confirm<F>(
    window: &ApplicationWindow,
    system_monitor_view: &crate::ui::SystemMonitorView,
    on_done: F,
) where
    F: Fn() + 'static,
{
    let Some(row) = system_monitor_view.list.selected_row() else {
        return;
    };
    // M-7: the row's own process, not `cached_top_processes()[row.index()]` --
    // the poller may have reordered the list since the row was painted.
    let Some(process) = crate::ui::row_process(
        &system_monitor_view.displayed_processes.borrow(),
        row.index() as usize,
    ) else {
        return;
    };

    confirm_and_kill_process(window, process, on_done);
}

/// Confirmation panel for killing `process`. Once confirmed the signal is sent
/// only if the process still has the same start time, so a reused PID cannot
/// make us kill a stranger.
pub(crate) fn confirm_and_kill_process<F>(
    window: &ApplicationWindow,
    process: crate::services::system_stats::ProcessSummary,
    on_done: F,
) where
    F: Fn() + 'static,
{
    let detail = format!("Kill process {} ({})", process.name, process.pid);
    crate::ui::show_confirmation_panel(
        window,
        &format!("{}?", ActionRisk::ProcessKill.label()),
        &detail,
        ActionRisk::ProcessKill.confirm_label(),
        move || {
            match process.start_time {
                Some(start_time) => {
                    if !crate::services::system_stats::kill_process_if_start_time_matches(
                        process.pid,
                        start_time,
                    ) {
                        crate::ui::show_notification_osd(
                            None,
                            "Zeshicast",
                            "Process exited",
                            &format!("{} ({}) is already gone", process.name, process.pid),
                            "",
                            3000,
                        );
                    }
                }
                None => run_command_request("kill", [process.pid.to_string()]),
            }
            on_done();
        },
    );
}

/// The interface a network row stands for, or `None` for other rows (M-7).
fn row_interface_name(row: &gtk::ListBoxRow) -> Option<String> {
    row.widget_name().strip_prefix("iface:").map(str::to_string)
}

/// The SSID a Wi-Fi row stands for, or `None` for other rows.
fn row_wifi_ssid(row: &gtk::ListBoxRow) -> Option<String> {
    row.widget_name().strip_prefix("wifi:").map(str::to_string)
}

pub(crate) fn copy_selected_network_value(list: &ListBox, value: NetworkCopyValue) {
    let Some(row) = list.selected_row() else {
        return;
    };
    // The list holds section headers and Wi-Fi rows, so a row index is not an
    // index into `interfaces` (M-7).
    let Some(name) = row_interface_name(&row) else {
        return;
    };
    let snapshot = crate::services::poll_cache::cached_network_snapshot();
    let Some(interface) = snapshot
        .interfaces
        .iter()
        .find(|interface| interface.name == name)
        .cloned()
    else {
        return;
    };

    let value = match value {
        NetworkCopyValue::Ip => interface
            .ipv4_addresses
            .first()
            .or_else(|| interface.ipv6_addresses.first())
            .cloned(),
        NetworkCopyValue::Mac => interface.mac_address,
    };

    if let Some(value) = value {
        if crate::action::copy_text(&value) {
            crate::ui::show_toast_osd(None, crate::ui::ToastKind::Success, "✓ Copied to clipboard");
        } else {
            crate::ui::show_toast_osd(
                None,
                crate::ui::ToastKind::Error,
                "Could not copy to the clipboard — install wl-clipboard or xclip",
            );
        }
    }
}

/// R3.4: the Wi-Fi row for `ssid`, read from the last polled snapshot, so
/// decisions come from the model rather than from the row's CSS classes.
fn wifi_network_for(ssid: &str) -> Option<crate::services::network::WifiNetworkSnapshot> {
    crate::services::poll_cache::cached_network_snapshot()
        .wifi_networks
        .into_iter()
        .find(|network| network.ssid == ssid)
}

/// What Enter does on a network row, for the footer hint: the same branches
/// as [`activate_network_row`].
pub(crate) fn network_enter_label(row: &gtk::ListBoxRow) -> Option<&'static str> {
    if let Some(ssid) = row_wifi_ssid(row) {
        wifi_network_for(&ssid).map(|network| crate::ui::views::network::wifi_enter_hint(&network))
    } else if row_interface_name(row).is_some() {
        Some("Copy IP")
    } else if row.widget_name().starts_with("vpn:") {
        Some("Disconnect")
    } else {
        None
    }
}

/// R3.4: what Enter / a click does on a Wi-Fi row. Decided by `wifi_intent`
/// from the snapshot and the pending operation — a row's CSS class only
/// paints it.
fn activate_wifi_row(window: &ApplicationWindow, ssid: &str) {
    let Some(network) = wifi_network_for(ssid) else {
        return;
    };
    let pending = crate::ui::wifi_pending();
    match crate::ui::wifi_intent(&network, pending.as_ref()) {
        crate::ui::WifiIntent::Connecting { .. } | crate::ui::WifiIntent::Disconnecting { .. } => {}
        crate::ui::WifiIntent::ConfirmDisconnect { ssid } => {
            let target = ssid.clone();
            crate::ui::show_confirmation_panel(
                window,
                &format!("Disconnect from {ssid}?"),
                "The connection is dropped and you go offline until you reconnect.",
                "Disconnect",
                move || crate::ui::start_wifi_disconnect(&target),
            );
        }
        crate::ui::WifiIntent::ConnectSaved { ssid } => {
            crate::ui::start_wifi_connect(&ssid, None);
        }
        crate::ui::WifiIntent::ConnectOpen { ssid } => {
            crate::ui::start_wifi_connect(&ssid, None);
        }
        crate::ui::WifiIntent::AskPassword { ssid } => {
            let target = ssid.clone();
            crate::ui::show_wifi_password_panel(window, &ssid, move |password| {
                crate::ui::start_wifi_connect(&target, Some(&password));
            });
        }
    }
}

pub(crate) fn activate_selected_network_row(window: &ApplicationWindow, list: &ListBox) {
    if let Some(row) = list.selected_row() {
        activate_network_row(window, list, &row);
    }
}

pub(crate) fn activate_network_row(
    window: &ApplicationWindow,
    list: &ListBox,
    row: &gtk::ListBoxRow,
) {
    if let Some(ssid) = row_wifi_ssid(row) {
        activate_wifi_row(window, &ssid);
    } else if row_interface_name(row).is_some() {
        copy_selected_network_value(list, NetworkCopyValue::Ip);
    } else if let Some(vpn) = row.widget_name().strip_prefix("vpn:") {
        run_command_request("nmcli", ["connection", "down", "id", vpn]);
    }
}

pub(crate) fn run_selected_network_command(
    window: &ApplicationWindow,
    list: &ListBox,
    value: NetworkCommandValue,
) {
    let Some(row) = list.selected_row() else {
        return;
    };
    match value {
        NetworkCommandValue::DisconnectInterface => {
            if let Some(name) = row_interface_name(&row) {
                let name = name.clone();
                let busy = crate::busy::busy();
                std::thread::spawn(move || {
                    let result = crate::services::network::disconnect_interface(&name);
                    glib::idle_add_once(move || {
                        let _busy = busy;
                        match result {
                            Ok(()) => crate::ui::show_toast_osd(
                                None,
                                crate::ui::ToastKind::Success,
                                &format!("✓ Disconnected {name}"),
                            ),
                            Err(reason) => crate::ui::show_toast_osd(
                                None,
                                crate::ui::ToastKind::Error,
                                &format!("Could not disconnect {name}: {reason}"),
                            ),
                        }
                        crate::services::poll_cache::mark_dirty(
                            crate::services::poll_cache::Dirty::Network,
                        );
                    });
                });
            } else if let Some(ssid) = row_wifi_ssid(&row) {
                activate_wifi_row(window, &ssid);
            }
        }
        NetworkCommandValue::ConnectWifi => {
            let Some(ssid) = row_wifi_ssid(&row) else {
                return;
            };
            activate_wifi_row(window, &ssid);
        }
    }
}

pub(crate) fn copy_clipboard_row(
    list: &ListBox,
    index: usize,
    clipboard_items: &Rc<RefCell<Vec<ClipboardSummary>>>,
) {
    let Some(row) = list.row_at_index(index as i32) else {
        return;
    };
    let index = row.index() as usize;
    if let Some(item) = clipboard_items.borrow().get(index) {
        // M-15: only a validated cache path may be read as an image; anything
        // else (including forged `\x01zeshicast-image:` text) is plain text.
        let copied = if let Some(path) =
            crate::services::clipboard_store::validated_clipboard_image(&item.value)
        {
            crate::services::clipboard_store::copy_clipboard_image(&path.to_string_lossy())
        } else {
            crate::action::copy_text(&item.value)
        };
        if copied {
            crate::ui::show_toast_osd(None, crate::ui::ToastKind::Success, "✓ Copied to clipboard");
        } else {
            crate::ui::show_toast_osd(
                None,
                crate::ui::ToastKind::Error,
                "Could not copy to the clipboard — install wl-clipboard or xclip",
            );
        }
    }
}

pub(crate) fn show_snippet_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    snippet_list: &ListBox,
    snippet_items: &Rc<RefCell<Vec<SnippetSummary>>>,
    launcher: &Rc<RefCell<Zeshicast>>,
) {
    refresh_snippet_view(launcher, snippet_list, snippet_items);
    navigation.push(crate::ui::LauncherView::Snippets);
    if let Some(row) = snippet_list.row_at_index(0) {
        snippet_list.select_row(Some(&row));
    }
    snippet_list.grab_focus();
}

pub(crate) fn refresh_snippet_view(
    launcher: &Rc<RefCell<Zeshicast>>,
    snippet_list: &ListBox,
    snippet_items: &Rc<RefCell<Vec<SnippetSummary>>>,
) {
    let previous_id = snippet_list.selected_row().and_then(|row| {
        snippet_items
            .borrow()
            .get(row.index() as usize)
            .map(|item| item.id)
    });
    let previous_index = snippet_list
        .selected_row()
        .map(|row| row.index().max(0) as usize)
        .unwrap_or(0);
    let items = launcher.borrow().list_snippets();
    crate::ui::set_snippet_items(snippet_list, &items);
    let ids = items
        .iter()
        .map(|item| item.id.to_string())
        .collect::<Vec<_>>();
    if let Some(index) = crate::ui::selection_target(
        previous_id.map(|id| id.to_string()).as_deref(),
        &ids,
        previous_index,
    ) && let Some(row) = snippet_list.row_at_index(index as i32)
    {
        snippet_list.select_row(Some(&row));
    }
    *snippet_items.borrow_mut() = items;
}

pub(crate) fn copy_snippet_row(index: usize, snippet_items: &Rc<RefCell<Vec<SnippetSummary>>>) {
    if let Some(item) = snippet_items.borrow().get(index) {
        if crate::action::copy_text(&item.value) {
            crate::ui::show_toast_osd(None, crate::ui::ToastKind::Success, "✓ Copied to clipboard");
        } else {
            crate::ui::show_toast_osd(
                None,
                crate::ui::ToastKind::Error,
                "Could not copy to the clipboard — install wl-clipboard or xclip",
            );
        }
    }
}

pub(crate) fn show_preferences_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
) {
    navigation.push(crate::ui::LauncherView::Preferences);
}

pub(crate) fn show_extension_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
    extension_list: &ListBox,
) {
    navigation.push(crate::ui::LauncherView::Extensions);
    // The first row is a group header, which cannot be selected.
    super::select_first_action_row(extension_list);
    extension_list.grab_focus();
}

pub(crate) fn show_root_view(
    navigation: &crate::ui::NavigationStack,
    _entry: &Entry,
    _action_bar: &GtkBox,
) {
    navigation.reset();
}

pub(crate) fn apply_status_strip_preferences(
    status_strip: &crate::ui::StatusStrip,
    launcher: &Rc<RefCell<Zeshicast>>,
) {
    status_strip.set_shown(preference_enabled(launcher, "show_status_strip", true));
    let items = preference_list(
        launcher,
        "status_items",
        &[
            "clock", "date", "network", "battery", "audio", "media", "layout",
        ],
    );
    status_strip.set_items(&items);
}

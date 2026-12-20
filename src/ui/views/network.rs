use std::cell::RefCell;
use std::rc::Rc;

use crate::services::network::{NetworkInterfaceSnapshot, NetworkSnapshot, WifiNetworkSnapshot};
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    ApplicationWindow, Box as GtkBox, Button, Entry, EventControllerKey, Label, ListBox,
    Orientation,
};

/// R3.4: an in-flight Wi-Fi operation, shown as "Connecting…" / "Disconnecting…"
/// on the row and used by wifi_intent to decide what Enter does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiPendingKind {
    Connecting,
    Disconnecting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WifiPending {
    pub ssid: String,
    pub kind: WifiPendingKind,
}

/// What activating a Wi-Fi row should do, decided from the snapshot model
/// (active, saved, security) and the pending operation — never from a CSS
/// class (R3.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WifiIntent {
    Connecting { ssid: String },
    Disconnecting { ssid: String },
    ConfirmDisconnect { ssid: String },
    ConnectSaved { ssid: String },
    AskPassword { ssid: String },
    ConnectOpen { ssid: String },
}

pub fn wifi_intent(network: &WifiNetworkSnapshot, pending: Option<&WifiPending>) -> WifiIntent {
    if let Some(pending) = pending
        && pending.ssid == network.ssid
    {
        let ssid = network.ssid.clone();
        return match pending.kind {
            WifiPendingKind::Connecting => WifiIntent::Connecting { ssid },
            WifiPendingKind::Disconnecting => WifiIntent::Disconnecting { ssid },
        };
    }
    let ssid = network.ssid.clone();
    if network.active {
        WifiIntent::ConfirmDisconnect { ssid }
    } else if network.saved {
        WifiIntent::ConnectSaved { ssid }
    } else if network.security.is_some() {
        WifiIntent::AskPassword { ssid }
    } else {
        WifiIntent::ConnectOpen { ssid }
    }
}

thread_local! {
    static PENDING: RefCell<Option<WifiPending>> = const { RefCell::new(None) };
    /// The network list currently on screen, so a finished operation can
    /// repaint its row without waiting for the poller.
    static NETWORK_LIST: RefCell<Option<glib::WeakRef<ListBox>>> = const { RefCell::new(None) };
}

pub fn wifi_pending() -> Option<WifiPending> {
    PENDING.with(|pending| pending.borrow().clone())
}

fn set_wifi_pending(pending: Option<WifiPending>) {
    PENDING.with(|slot| *slot.borrow_mut() = pending);
    repaint_network_list();
}

fn repaint_network_list() {
    let list = NETWORK_LIST.with(|slot| slot.borrow().as_ref().and_then(glib::WeakRef::upgrade));
    let Some(list) = list else {
        return;
    };
    // A state change repaints the same rows; keep the user's selection where it
    // was instead of jumping back to the first row.
    let selected = list.selected_row().map(|row| row.widget_name());
    let snapshot = crate::services::poll_cache::cached_network_snapshot();
    set_network_snapshot(&list, &snapshot);
    if let Some(name) = selected {
        let mut index = 0;
        while let Some(row) = list.row_at_index(index) {
            if row.widget_name() == name {
                list.select_row(Some(&row));
                break;
            }
            index += 1;
        }
    }
}

/// R3.4: connects in the background and reports through a toast. The password
/// is moved into the worker and never logged or passed in argv.
pub fn start_wifi_connect(ssid: &str, password: Option<&str>) {
    let ssid = ssid.to_string();
    set_wifi_pending(Some(WifiPending {
        ssid: ssid.clone(),
        kind: WifiPendingKind::Connecting,
    }));
    let password = password.map(str::to_string);
    let worker_ssid = ssid.clone();
    std::thread::spawn(move || {
        let result = crate::services::network::connect_wifi(&worker_ssid, password.as_deref());
        glib::idle_add_once(move || {
            set_wifi_pending(None);
            match result {
                Ok(()) => {
                    crate::ui::show_toast_osd(
                        None,
                        crate::ui::ToastKind::Success,
                        &format!("✓ Connected to {ssid}"),
                    );
                    crate::services::poll_cache::mark_dirty(
                        crate::services::poll_cache::Dirty::Network,
                    );
                }
                Err(reason) => {
                    crate::ui::show_toast_osd(
                        None,
                        crate::ui::ToastKind::Error,
                        &format!("Could not connect to {ssid}: {reason}"),
                    );
                }
            }
        });
    });
}

pub fn start_wifi_disconnect(ssid: &str) {
    let ssid = ssid.to_string();
    set_wifi_pending(Some(WifiPending {
        ssid: ssid.clone(),
        kind: WifiPendingKind::Disconnecting,
    }));
    let worker_ssid = ssid.clone();
    std::thread::spawn(move || {
        let result = crate::services::network::disconnect_wifi(&worker_ssid);
        glib::idle_add_once(move || {
            set_wifi_pending(None);
            match result {
                Ok(()) => {
                    crate::ui::show_toast_osd(
                        None,
                        crate::ui::ToastKind::Success,
                        &format!("✓ Disconnected from {ssid}"),
                    );
                    crate::services::poll_cache::mark_dirty(
                        crate::services::poll_cache::Dirty::Network,
                    );
                }
                Err(reason) => {
                    crate::ui::show_toast_osd(
                        None,
                        crate::ui::ToastKind::Error,
                        &format!("Could not disconnect from {ssid}: {reason}"),
                    );
                }
            }
        });
    });
}

/// R3.4: form panel for a secured network without a saved profile. The entry
/// is a password field; the value is only passed on to on_submit.
pub fn show_wifi_password_panel<F>(parent: &ApplicationWindow, ssid: &str, on_submit: F)
where
    F: Fn(String) + 'static,
{
    let title = format!("Connect to {ssid}");
    let Some(panel) = crate::ui::action_panel(parent, &title, 420, 180) else {
        return;
    };
    let root = crate::ui::panel_root(10, 12);
    root.append(&crate::ui::panel_title(&title));

    let entry = Entry::builder()
        .placeholder_text("Password")
        .visibility(false)
        .input_purpose(gtk::InputPurpose::Password)
        .hexpand(true)
        .build();
    entry.add_css_class("search-entry");
    root.append(&entry);

    let error = crate::ui::panels::panel_error_label();
    root.append(&error);

    let buttons = GtkBox::new(Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = Button::with_label("Cancel");
    let connect = Button::with_label("Connect");
    connect.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&connect);
    root.append(&buttons);
    panel.set_child(Some(&root));

    let on_submit: Rc<dyn Fn(String)> = Rc::new(on_submit);
    let submit: Rc<dyn Fn()> = {
        let panel = panel.clone();
        let entry = entry.clone();
        let error = error.clone();
        let on_submit = Rc::clone(&on_submit);
        Rc::new(move || {
            let value = entry.text().to_string();
            if value.is_empty() {
                crate::ui::panels::show_panel_error(&error, "Enter the password");
                return;
            }
            on_submit(value);
            panel.close();
        })
    };
    {
        let submit = Rc::clone(&submit);
        connect.connect_clicked(move |_| submit());
    }
    {
        let submit = Rc::clone(&submit);
        entry.connect_activate(move |_| submit());
    }
    {
        let panel = panel.clone();
        cancel.connect_clicked(move |_| panel.close());
    }
    {
        let panel_keys = panel.clone();
        let submit = Rc::clone(&submit);
        let key_controller = EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        key_controller.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                panel_keys.close();
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                submit();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        panel.add_controller(key_controller);
    }
    entry.grab_focus();
    panel.present();
}

#[derive(Clone)]
pub struct NetworkView {
    pub root: GtkBox,
    pub list: ListBox,
    pub connect_wifi: Button,
    pub disconnect: Button,
    pub copy_ip: Button,
    pub copy_mac: Button,
}

pub fn network_view(snapshot: &NetworkSnapshot) -> NetworkView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);

    // Section headers ("Ethernet", "Wi-Fi") live inside the list so their order
    // is data-driven (Ethernet is shown first when a wired link is present).
    let list = super::results_list();
    set_network_snapshot(&list, snapshot);

    let scroller = super::scrollable_list(&list);
    root.append(&scroller);

    // Action buttons (reachable from keyboard shortcuts)
    let connect_wifi = Button::new();
    let disconnect = Button::new();
    let copy_ip = Button::new();
    let copy_mac = Button::new();
    connect_wifi.set_visible(false);
    disconnect.set_visible(false);
    copy_ip.set_visible(false);
    copy_mac.set_visible(false);

    NetworkView {
        root,
        list,
        connect_wifi,
        disconnect,
        copy_ip,
        copy_mac,
    }
}

pub fn set_network_snapshot(list: &ListBox, snapshot: &NetworkSnapshot) {
    NETWORK_LIST.with(|slot| *slot.borrow_mut() = Some(list.downgrade()));
    let pending = wifi_pending();
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    // ── Ethernet section (shown first when a wired link exists) ───────────────
    // Not in the mockup, but requested: surface wired interfaces in the same
    // style above Wi-Fi. `snapshot.interfaces` is already filtered to physical
    // en*/eth*/wl* devices, so we just keep the non-wireless ones here.
    let wired: Vec<&NetworkInterfaceSnapshot> = snapshot
        .interfaces
        .iter()
        .filter(|iface| !iface.is_wireless)
        .collect();

    if !wired.is_empty() {
        list.append(&super::section_header("Ethernet"));
        for iface in wired {
            list.append(&ethernet_row(iface));
        }
    }

    // ── Wi-Fi section ─────────────────────────────────────────────────────────
    list.append(&super::section_header("Wi-Fi"));
    for network in &snapshot.wifi_networks {
        let row = gtk::ListBoxRow::new();
        row.add_css_class("result-row");
        row.set_widget_name(&format!("wifi:{}", network.ssid));
        // No stripe or tint for the connected row: the leading edge means
        // "selected" only. The accent status text and the trailing check say
        // "connected".

        let layout = GtkBox::new(Orientation::Horizontal, 12);
        layout.set_margin_start(crate::ui::GUTTER);
        layout.set_margin_end(crate::ui::GUTTER);
        // The same breathing room as the ethernet row and the palette's
        // results: networks used to touch one another.
        layout.set_margin_top(7);
        layout.set_margin_bottom(7);
        layout.set_valign(gtk::Align::Center);

        let sig = network.signal_percent.unwrap_or(0);
        layout.append(&crate::ui::icon_slot(&signal_bars(sig as u32)));

        let text = GtkBox::new(Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(gtk::Align::Center);

        let title = Label::new(Some(&network.ssid));
        title.add_css_class("result-title");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let subtitle = Label::new(None);
        subtitle.set_xalign(0.0);
        subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
        // R3.4: the row's state comes from the model (pending operation, then
        // active), never from a CSS class.
        let pending_here = pending.as_ref().filter(|p| p.ssid == network.ssid);
        if let Some(pending) = pending_here {
            let label = match pending.kind {
                WifiPendingKind::Connecting => "Connecting…",
                WifiPendingKind::Disconnecting => "Disconnecting…",
            };
            subtitle.set_text(label);
            subtitle.add_css_class("network-status-connecting");
        } else if network.active {
            subtitle.set_text("Connected");
            subtitle.add_css_class("network-status-connected");
        } else {
            subtitle.set_text(wifi_security_label(network.security.as_deref()));
            subtitle.add_css_class("result-subtitle");
        }

        text.append(&title);
        text.append(&subtitle);
        layout.append(&text);

        // Signal strength as its own right-aligned column, not a "·" suffix.
        let signal = Label::new(Some(&signal_label(network.signal_percent)));
        signal.add_css_class("meta-text");
        signal.add_css_class("tabular");
        signal.set_xalign(1.0);
        signal.set_valign(gtk::Align::Center);
        layout.append(&signal);
        if network.active && pending_here.is_none() {
            layout.append(&connected_check());
        }

        let btn = Button::with_label(if network.active {
            "Disconnect"
        } else {
            "Connect"
        });
        btn.add_css_class(if network.active {
            "network-disconnect-btn"
        } else {
            "network-connect-btn"
        });
        btn.set_sensitive(pending_here.is_none());
        btn.set_valign(gtk::Align::Center);
        let row_weak = row.downgrade();
        btn.connect_clicked(move |_| {
            if let Some(r) = row_weak.upgrade() {
                r.activate();
            }
        });
        layout.append(&btn);

        row.set_child(Some(&layout));
        list.append(&row);
    }

    if snapshot.wifi_networks.is_empty() {
        list.append(&super::secondary_action_row(
            "network-wireless-offline-symbolic",
            "No Wi-Fi networks found",
        ));
    }

    if !snapshot.vpn_connections.is_empty() {
        list.append(&super::secondary_action_row(
            "network-vpn-symbolic",
            "Active VPN",
        ));
    }

    for vpn in &snapshot.vpn_connections {
        let row = gtk::ListBoxRow::new();
        row.add_css_class("result-row");
        row.set_widget_name(&format!("vpn:{}", vpn.name));

        let layout = GtkBox::new(Orientation::Horizontal, 12);
        layout.set_margin_top(8);
        layout.set_margin_bottom(8);
        layout.set_margin_start(crate::ui::GUTTER);
        layout.set_margin_end(crate::ui::GUTTER);

        let icon = gtk::Image::from_icon_name("network-vpn-symbolic");
        icon.set_pixel_size(20);
        icon.add_css_class("result-icon");

        let text = GtkBox::new(Orientation::Vertical, 2);
        text.set_hexpand(true);

        let title = Label::new(Some(&vpn.name));
        title.add_css_class("result-title");
        title.set_xalign(0.0);
        title.set_hexpand(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let subtitle = Label::new(Some(&format!("{} active", vpn.kind)));
        subtitle.add_css_class("result-subtitle");
        subtitle.set_xalign(0.0);
        subtitle.set_hexpand(true);

        text.append(&title);
        text.append(&subtitle);
        layout.append(&crate::ui::icon_slot(&icon));
        layout.append(&text);
        row.set_child(Some(&layout));
        list.append(&row);
    }

    // Index 0 is a section header, which cannot hold the cursor.
    let mut selectable = Vec::new();
    let mut index = 0;
    while let Some(row) = list.row_at_index(index) {
        selectable.push(row.is_selectable());
        index += 1;
    }
    if let Some(row) = first_selectable(&selectable).and_then(|i| list.row_at_index(i as i32)) {
        list.select_row(Some(&row));
    }
}

/// Index of the first row that can hold the cursor.
fn first_selectable(selectable: &[bool]) -> Option<usize> {
    selectable.iter().position(|&s| s)
}

fn ethernet_row(iface: &NetworkInterfaceSnapshot) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("result-row");
    // The row carries its identity: the list also holds section headers and
    // Wi-Fi rows, so a row index is not an index into `interfaces` (M-7).
    row.set_widget_name(&format!("iface:{}", iface.name));

    let connected = iface.state.eq_ignore_ascii_case("up") && !iface.ipv4_addresses.is_empty();
    if connected {
        row.add_css_class("network-active");
    }

    let layout = GtkBox::new(Orientation::Horizontal, 12);
    layout.set_margin_start(crate::ui::GUTTER);
    layout.set_margin_end(crate::ui::GUTTER);
    layout.set_margin_top(8);
    layout.set_margin_bottom(8);
    layout.set_valign(gtk::Align::Center);

    let icon = gtk::Image::from_icon_name("network-wired-symbolic");
    icon.set_pixel_size(16);
    icon.add_css_class("network-wired-icon");
    layout.append(&crate::ui::icon_slot(&icon));

    let text = GtkBox::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);

    let title = Label::new(Some(&iface.name));
    title.add_css_class("result-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let subtitle = Label::new(None);
    subtitle.set_xalign(0.0);
    subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let mut address = None;
    if connected {
        let ip = iface.ipv4_addresses[0]
            .split('/')
            .next()
            .unwrap_or(&iface.ipv4_addresses[0]);
        subtitle.set_text("Connected");
        subtitle.add_css_class("network-status-connected");
        address = Some(ip.to_string());
    } else {
        subtitle.set_text("Disconnected");
        subtitle.add_css_class("result-subtitle");
    }

    text.append(&title);
    text.append(&subtitle);
    layout.append(&text);

    if let Some(address) = address {
        let ip = Label::new(Some(&address));
        ip.add_css_class("meta-text");
        ip.add_css_class("tabular");
        ip.set_xalign(1.0);
        ip.set_valign(gtk::Align::Center);
        layout.append(&ip);
        layout.append(&connected_check());
    }

    row.set_child(Some(&layout));
    row
}

/// Trailing "connected" mark; accent, no stripe or tint on the row itself.
fn connected_check() -> gtk::Image {
    let check = gtk::Image::from_icon_name("object-select-symbolic");
    check.set_pixel_size(16);
    check.add_css_class("network-connected-check");
    check.set_valign(gtk::Align::Center);
    check
}

/// Security shown as the Wi-Fi subtitle; an unsecured network says so.
fn wifi_security_label(security: Option<&str>) -> &str {
    security.filter(|s| !s.is_empty()).unwrap_or("Open")
}

fn signal_label(signal_percent: Option<u8>) -> String {
    signal_percent.map(|p| format!("{p}%")).unwrap_or_default()
}

/// What Enter does on a Wi-Fi row, for the footer hint (the hint text itself
/// lives in shortcuts.rs): "Connect" or "Disconnect".
pub fn wifi_enter_hint(network: &WifiNetworkSnapshot) -> &'static str {
    if network.active {
        "Disconnect"
    } else {
        "Connect"
    }
}

fn signal_bars(signal_percent: u32) -> GtkBox {
    let container = GtkBox::new(Orientation::Horizontal, 2);
    container.set_valign(gtk::Align::Center);
    container.set_height_request(14);
    let filled = ((signal_percent as f64 / 100.0) * 4.0).round() as usize;
    for (i, &h) in [4i32, 7, 10, 13].iter().enumerate() {
        let bar = GtkBox::new(Orientation::Vertical, 0);
        bar.set_width_request(3);
        bar.set_height_request(h);
        bar.set_valign(gtk::Align::End);
        bar.add_css_class(if i < filled {
            "signal-bar-filled"
        } else {
            "signal-bar-empty"
        });
        container.append(&bar);
    }
    container
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(active: bool, saved: bool, security: Option<&str>) -> WifiNetworkSnapshot {
        WifiNetworkSnapshot {
            ssid: "Home".to_string(),
            signal_percent: Some(80),
            security: security.map(str::to_string),
            active,
            saved,
        }
    }

    #[test]
    fn cursor_skips_section_headers() {
        assert_eq!(first_selectable(&[false, true, true]), Some(1));
        assert_eq!(first_selectable(&[false, false, true]), Some(2));
        assert_eq!(first_selectable(&[false]), None);
        assert_eq!(first_selectable(&[]), None);
    }

    #[test]
    fn wifi_meta_has_no_dot_joined_text() {
        assert_eq!(wifi_security_label(Some("WPA2")), "WPA2");
        assert_eq!(wifi_security_label(None), "Open");
        assert_eq!(signal_label(Some(80)), "80%");
        assert_eq!(signal_label(None), "");
        assert_eq!(wifi_enter_hint(&network(true, true, None)), "Disconnect");
        assert_eq!(wifi_enter_hint(&network(false, true, None)), "Connect");
    }

    #[test]
    fn wifi_intent_asks_only_for_a_secured_network_without_a_profile() {
        assert_eq!(
            wifi_intent(&network(false, false, Some("WPA2")), None),
            WifiIntent::AskPassword {
                ssid: "Home".to_string()
            }
        );
        assert_eq!(
            wifi_intent(&network(false, true, Some("WPA2")), None),
            WifiIntent::ConnectSaved {
                ssid: "Home".to_string()
            }
        );
        assert_eq!(
            wifi_intent(&network(false, false, None), None),
            WifiIntent::ConnectOpen {
                ssid: "Home".to_string()
            }
        );
    }

    #[test]
    fn wifi_intent_confirms_before_disconnecting_an_active_network() {
        assert_eq!(
            wifi_intent(&network(true, true, Some("WPA2")), None),
            WifiIntent::ConfirmDisconnect {
                ssid: "Home".to_string()
            }
        );
    }

    #[test]
    fn wifi_intent_reports_an_in_flight_operation_for_that_row_only() {
        let connecting = WifiPending {
            ssid: "Home".to_string(),
            kind: WifiPendingKind::Connecting,
        };
        assert_eq!(
            wifi_intent(&network(false, true, Some("WPA2")), Some(&connecting)),
            WifiIntent::Connecting {
                ssid: "Home".to_string()
            }
        );
        let disconnecting = WifiPending {
            ssid: "Home".to_string(),
            kind: WifiPendingKind::Disconnecting,
        };
        assert_eq!(
            wifi_intent(&network(true, true, Some("WPA2")), Some(&disconnecting)),
            WifiIntent::Disconnecting {
                ssid: "Home".to_string()
            }
        );
        let mut other = network(false, true, Some("WPA2"));
        other.ssid = "Cafe".to_string();
        assert_eq!(
            wifi_intent(&other, Some(&connecting)),
            WifiIntent::ConnectSaved {
                ssid: "Cafe".to_string()
            }
        );
    }
}

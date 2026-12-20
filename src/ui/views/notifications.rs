use crate::services::notifications::NotificationSnapshot;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Label, ListBox, ListBoxRow, Orientation};

#[derive(Clone)]
pub struct NotificationsView {
    pub root: GtkBox,
    pub backend: Label,
    pub count: Label,
    pub history: ListBox,
    /// Do not disturb as a switch (direction C): its position is the state.
    pub toggle_dnd: gtk::Switch,
    pub close_all: Button,
    pub open_panel: Button,
}

pub fn notifications_view(snapshot: &NotificationSnapshot) -> NotificationsView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);

    // Top bar: the Do not disturb switch on the left, Clear all on the right.
    let top_bar = GtkBox::new(Orientation::Horizontal, 10);
    top_bar.add_css_class("action-bar");

    let dnd_label = Label::new(Some("Do not disturb"));
    dnd_label.add_css_class("dnd-label");
    let toggle_dnd = gtk::Switch::new();
    toggle_dnd.set_valign(gtk::Align::Center);
    crate::ui::a11y::name(&toggle_dnd, "Do not disturb", None);
    top_bar.append(&dnd_label);
    top_bar.append(&toggle_dnd);

    let backend = Label::new(None);
    backend.add_css_class("result-subtitle");
    backend.set_hexpand(true);
    backend.set_xalign(0.0);
    top_bar.append(&backend);

    let close_all = Button::with_label("Clear all");
    close_all.add_css_class("action-bar-more");
    // We're the notification daemon ourselves — there's no external panel to
    // open, so the Settings button is kept (struct compat) but hidden.
    let open_panel = Button::with_label("Settings");
    open_panel.add_css_class("action-bar-more");
    open_panel.set_visible(false);

    // DND / Clear All are wired in launcher.rs (so they can refresh the view).

    top_bar.append(&close_all);
    top_bar.append(&open_panel);
    root.append(&top_bar);

    // Notification list
    let history = ListBox::new();
    history.add_css_class("results-list");
    history.set_vexpand(true);
    history.set_activate_on_single_click(false);
    // Enter/click invokes the default action; dismissing is Delete or the
    // row's close button, so the default key is never destructive.
    history.connect_row_activated(|_, row| {
        activate_notification_row(row);
    });

    // The empty state is the list's placeholder: centred in the list area,
    // instead of a second expanding widget pushed below an empty list.
    // (set_notification_snapshot fills the placeholder.)

    let scroller = super::scrollable_list(&history);
    root.append(&scroller);

    // Compat labels
    let count = Label::new(None);
    count.set_visible(false);

    let view = NotificationsView {
        root,
        backend,
        count,
        history,
        toggle_dnd,
        close_all,
        open_panel,
    };
    set_notification_snapshot(&view, snapshot);
    view
}

/// Header status for the history: "1 notification", "3 notifications", or
/// nothing when empty.
fn notification_count_text(count: usize) -> String {
    match count {
        0 => String::new(),
        1 => "1 notification".to_string(),
        n => format!("{n} notifications"),
    }
}

pub fn set_notification_snapshot(view: &NotificationsView, snapshot: &NotificationSnapshot) {
    // The back chip names the view; the count rides in the header status.
    let count = snapshot.history.len();
    crate::ui::set_header_status(
        crate::ui::LauncherView::Notifications,
        &notification_count_text(count),
    );
    view.backend.set_text("");
    view.close_all.set_sensitive(count > 0);

    // Matching the service state never re-toggles it: the switch handler only
    // acts when the two differ.
    let dnd_on = snapshot.dnd.unwrap_or(false);
    if view.toggle_dnd.is_active() != dnd_on {
        view.toggle_dnd.set_active(dnd_on);
    }

    set_notification_history_rows(&view.history, snapshot);

    if snapshot.history.is_empty() {
        let (title, hint) = if snapshot.is_available() {
            ("No notifications", "")
        } else {
            (
                "No history here",
                "Notifications go to another daemon, so there is no history here.",
            )
        };
        view.history
            .set_placeholder(Some(&crate::ui::empty_state::empty_state(
                "preferences-system-notifications-symbolic",
                title,
                hint,
            )));
    }
}

fn set_notification_history_rows(list: &ListBox, snapshot: &NotificationSnapshot) {
    // R2.12: keep the highlight on the same notification across a poll-driven
    // rebuild instead of jumping back to the top.
    let previous_name = list
        .selected_row()
        .map(|row| row.widget_name().to_string())
        .filter(|name| !name.is_empty());
    let previous_index = list
        .selected_row()
        .map(|row| row.index().max(0) as usize)
        .unwrap_or(0);
    // Rows only: removing every child also took the empty-state placeholder.
    while let Some(row) = list.row_at_index(0) {
        list.remove(&row);
    }

    for entry in snapshot.history.iter().take(12) {
        list.append(&notification_history_row(entry));
    }

    let names = snapshot
        .history
        .iter()
        .take(12)
        .map(|entry| entry.id.map(|id| format!("notif:{id}")).unwrap_or_default())
        .collect::<Vec<_>>();
    if let Some(index) = super::selection_target(previous_name.as_deref(), &names, previous_index) {
        super::select_row_clamped(list, index);
    }
}

fn notification_history_row(
    entry: &crate::services::notifications::NotificationEntrySnapshot,
) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.add_css_class("result-row");
    // R3.7: a critical notification keeps its red marker in the history too.
    // The leading edge belongs to selection, so the marker is a red-tinted
    // tile plus a trailing warning icon (the tile takes ac_red in letter_icon_with).
    let marker = critical_marker(entry.critical);

    let layout = GtkBox::new(Orientation::Horizontal, 10);
    layout.set_margin_top(10);
    layout.set_margin_bottom(10);
    layout.set_margin_start(crate::ui::GUTTER);
    layout.set_margin_end(crate::ui::GUTTER);

    // App icon 32×32 — colored letter square
    let app_str = entry.app_name.as_deref().unwrap_or("App");
    let icon_area = crate::ui::letter_icon_with(app_str, 32, marker.tinted_tile);
    icon_area.set_valign(gtk::Align::Start);
    layout.append(&icon_area);

    let text = GtkBox::new(Orientation::Vertical, 2);
    text.set_hexpand(true);

    // App name + timestamp row
    let meta_row = GtkBox::new(Orientation::Horizontal, 6);
    let app_name = Label::new(entry.app_name.as_deref().or(Some("App")));
    app_name.add_css_class("clipboard-time");
    app_name.set_xalign(0.0);
    app_name.set_hexpand(true);
    meta_row.append(&app_name);
    // Before the time label, so "now" lines up on critical and normal rows.
    if marker.warning_icon {
        let warn = gtk::Image::from_icon_name("dialog-warning-symbolic");
        warn.set_pixel_size(16);
        warn.add_css_class("notif-critical-icon");
        warn.set_valign(gtk::Align::Center);
        warn.set_tooltip_text(Some("Critical"));
        crate::ui::a11y::name(&warn, "Critical notification", None);
        meta_row.append(&warn);
    }
    if let Some(ts) = &entry.timestamp {
        let ts_lbl = Label::new(Some(ts.as_str()));
        ts_lbl.add_css_class("notif-time");
        ts_lbl.set_xalign(1.0);
        meta_row.append(&ts_lbl);
    }
    text.append(&meta_row);

    // Summary (title)
    let title = Label::new(Some(&entry.summary));
    title.add_css_class("result-title");
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_xalign(0.0);
    text.append(&title);

    // Body
    if let Some(body) = &entry.body
        && !body.is_empty()
    {
        let body_lbl = Label::new(Some(body));
        body_lbl.add_css_class("result-subtitle");
        body_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        body_lbl.set_xalign(0.0);
        text.append(&body_lbl);
    }

    layout.append(&text);

    // Dismiss button — closes the notification by id when available
    let dismiss = Button::from_icon_name("window-close-symbolic");
    dismiss.add_css_class("action-bar-btn");
    dismiss.add_css_class("kill-btn");
    dismiss.set_valign(gtk::Align::Start);
    dismiss.set_tooltip_text(Some("Dismiss notification"));
    // R3.8: an icon-only button needs a name a screen reader can read.
    crate::ui::a11y::name(&dismiss, "Dismiss notification", None);
    if let Some(id) = entry.id {
        row.set_widget_name(&format!("notif:{id}"));
        let row_weak = row.downgrade();
        dismiss.connect_clicked(move |_| {
            if let Some(row) = row_weak.upgrade() {
                dismiss_notification_row(&row);
            }
        });
    }
    layout.append(&dismiss);

    row.set_child(Some(&layout));
    row
}

/// How a critical notification is marked in the list. Never on the leading
/// edge (that is the selection cue): a tinted tile and a trailing warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CriticalMarker {
    tinted_tile: bool,
    warning_icon: bool,
}

fn critical_marker(critical: bool) -> CriticalMarker {
    CriticalMarker {
        tinted_tile: critical,
        warning_icon: critical,
    }
}

/// What Enter does on a notification row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationEnter {
    InvokeDefaultAction,
    Nothing,
}

/// Enter invokes the notification's default action when it has one and does
/// nothing otherwise; it never dismisses (that is Delete).
pub fn notification_enter(has_default_action: bool) -> NotificationEnter {
    if has_default_action {
        NotificationEnter::InvokeDefaultAction
    } else {
        NotificationEnter::Nothing
    }
}

/// Enter / double-click on a row: invoke the notification's `default`
/// action (an `ActionInvoked` signal to its client) when it has one.
pub fn activate_notification_row(row: &ListBoxRow) {
    let Some(id) = row
        .widget_name()
        .strip_prefix("notif:")
        .and_then(|id| id.parse::<u32>().ok())
    else {
        return;
    };
    let has_default_action = crate::services::notifications::notification_has_default_action(id);
    match notification_enter(has_default_action) {
        NotificationEnter::InvokeDefaultAction => {
            crate::services::notifications::invoke_default_action(id);
        }
        NotificationEnter::Nothing => {}
    }
}

pub fn dismiss_notification_row(row: &ListBoxRow) {
    if let Some(id_str) = row.widget_name().strip_prefix("notif:")
        && let Ok(id) = id_str.parse::<u32>()
    {
        // R3.1: remember what the row said before the history loses it, so
        // Ctrl+Z can put the notification back.
        {
            let snapshot = crate::services::notifications::notification_snapshot();
            if let Some(entry) = snapshot.history.iter().find(|entry| entry.id == Some(id)) {
                let undo = crate::ui::undo::UndoAction::RestoreNotification {
                    app_name: entry.app_name.clone().unwrap_or_default(),
                    summary: entry.summary.clone(),
                    body: entry.body.clone().unwrap_or_default(),
                };
                let toast = undo.toast_label();
                crate::ui::undo::remember(undo);
                crate::ui::show_toast_for(
                    None,
                    crate::ui::ToastKind::Success,
                    &format!("✓ {toast} — Ctrl+Z to undo"),
                    Some(5000),
                );
            }
        }
        crate::services::notifications::close_notification(id);
        let list = row
            .parent()
            .and_then(|parent| parent.downcast::<ListBox>().ok());
        let index = row.index().max(0) as usize;
        row.set_visible(false);
        if let Some(list) = list {
            super::select_row_clamped(&list, index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn count_text_is_empty_for_zero_and_pluralises() {
        assert_eq!(notification_count_text(0), "");
        assert_eq!(notification_count_text(1), "1 notification");
        assert_eq!(notification_count_text(3), "3 notifications");
    }

    #[test]
    fn enter_never_dismisses() {
        assert_eq!(
            notification_enter(true),
            NotificationEnter::InvokeDefaultAction
        );
        assert_eq!(notification_enter(false), NotificationEnter::Nothing);
    }

    #[test]
    fn critical_is_marked_by_tile_and_icon_only_when_critical() {
        let critical = critical_marker(true);
        assert!(critical.tinted_tile && critical.warning_icon);
        let normal = critical_marker(false);
        assert!(!normal.tinted_tile && !normal.warning_icon);
    }
}

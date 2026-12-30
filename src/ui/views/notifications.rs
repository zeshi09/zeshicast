use crate::services::notifications::NotificationSnapshot;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Label, ListBox, ListBoxRow, Orientation};

#[derive(Clone)]
pub struct NotificationsView {
    pub root: GtkBox,
    pub backend: Label,
    pub count: Label,
    pub history: ListBox,
    /// The switch and Clear all, shown in the launcher header.
    pub header_tools: GtkBox,
    /// Do not disturb as a switch (direction C): its position is the state.
    pub toggle_dnd: gtk::Switch,
    pub close_all: Button,
    pub open_panel: Button,
}

pub fn notifications_view(snapshot: &NotificationSnapshot) -> NotificationsView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);

    // Header tools (direction C): the Do not disturb switch and Clear all
    // sit in the view's header, right of the count; the launcher puts
    // `header_tools` there.
    let header_tools = GtkBox::new(Orientation::Horizontal, 10);
    header_tools.set_valign(gtk::Align::Center);

    let dnd_label = Label::new(Some("Do not disturb"));
    dnd_label.add_css_class("dnd-label");
    let toggle_dnd = gtk::Switch::new();
    toggle_dnd.set_valign(gtk::Align::Center);
    crate::ui::a11y::name(&toggle_dnd, "Do not disturb", None);
    header_tools.append(&dnd_label);
    header_tools.append(&toggle_dnd);

    let backend = Label::new(None);
    backend.set_visible(false);

    let close_all = Button::with_label("Clear all");
    close_all.add_css_class("action-bar-more");
    close_all.set_margin_start(6);
    // We're the notification daemon ourselves — there's no external panel to
    // open, so the Settings button is kept (struct compat) but hidden.
    let open_panel = Button::with_label("Settings");
    open_panel.add_css_class("action-bar-more");
    open_panel.set_visible(false);

    // DND / Clear All are wired in launcher.rs (so they can refresh the view).

    header_tools.append(&close_all);
    header_tools.append(&open_panel);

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
    // Today / Earlier as list headers: they are not rows, so selection and
    // the row indices stay the notifications' own.
    history.set_header_func(|row, before| {
        let group = row_group(row);
        if before.map(row_group) == Some(group) {
            row.set_header(None::<&gtk::Widget>);
        } else {
            let label = Label::new(Some(group));
            label.add_css_class("section-header");
            label.set_xalign(0.0);
            label.set_margin_start(crate::ui::GUTTER + 8);
            row.set_header(Some(&label));
        }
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
        header_tools,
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

    let today_secs = seconds_since_local_midnight();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    for entry in snapshot.history.iter().take(12) {
        let row = notification_history_row(entry);
        let age = entry.received_at.map(|at| now.saturating_sub(at));
        row.add_css_class(group_class(notification_group(age, today_secs)));
        list.append(&row);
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

    // Up to four lines: its own padding, still following density.
    row.add_css_class("notif-row");

    let layout = crate::ui::widgets::row_layout();

    // App icon 32×32 — colored letter square
    let app_str = entry.app_name.as_deref().unwrap_or("App");
    // The app's own icon when the theme has it ("firefox"), else its letter;
    // a critical one keeps the red letter tile.
    let icon_area: gtk::Widget = if marker.tinted_tile {
        crate::ui::letter_icon_with(app_str, 32, true).upcast()
    } else {
        crate::ui::widgets::row_icon(&app_str.to_lowercase(), app_str, 32)
    };
    icon_area.set_valign(gtk::Align::Start);
    layout.append(&icon_area);

    let text = crate::ui::widgets::row_text_column();

    // App name + timestamp row
    let meta_row = GtkBox::new(Orientation::Horizontal, 6);
    let app_name = Label::new(entry.app_name.as_deref().or(Some("App")));
    app_name.add_css_class("clipboard-time");
    app_name.set_xalign(0.0);
    app_name.set_hexpand(true);
    app_name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    meta_row.append(&app_name);
    // A critical one says so in red beside its time ("Critical, 1 h ago").
    let time_text = critical_time_text(
        marker.warning_icon,
        entry.timestamp.as_deref().unwrap_or(""),
    );
    if !time_text.is_empty() {
        let ts_lbl = Label::new(Some(&time_text));
        ts_lbl.add_css_class("notif-time");
        if marker.warning_icon {
            ts_lbl.add_css_class("notif-critical-time");
        }
        ts_lbl.set_xalign(1.0);
        meta_row.append(&ts_lbl);
    }
    text.append(&meta_row);

    // Summary (title)
    let title = Label::new(Some(&one_paragraph(&entry.summary)));
    title.add_css_class("result-title");
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_xalign(0.0);
    text.append(&title);

    // Body
    if let Some(body) = &entry.body
        && !body.is_empty()
    {
        let body_lbl = Label::new(Some(&one_paragraph(body)));
        body_lbl.add_css_class("result-subtitle");
        body_lbl.set_wrap(true);
        body_lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        body_lbl.set_lines(2);
        body_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
        body_lbl.set_xalign(0.0);
        text.append(&body_lbl);
    }

    layout.append(&text);
    // The row cuts the message off; the tooltip is the way to the rest.
    row.set_tooltip_text(Some(&full_text(&entry.summary, entry.body.as_deref())));

    // Dismiss button — closes the notification by id when available
    let dismiss = Button::from_icon_name("window-close-symbolic");
    dismiss.add_css_class("notif-dismiss");
    dismiss.set_valign(gtk::Align::Center);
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

/// Line breaks collapsed into spaces. GTK counts `set_lines` per paragraph,
/// so a chat message of thirty short lines made a thirty-line row.
fn one_paragraph(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Longest tooltip, in characters and lines: more than a screen holds, while
/// a body may be 64 KiB.
const TOOLTIP_CHARS: usize = 2000;
const TOOLTIP_LINES: usize = 40;

/// The notification as sent, line breaks kept, for the row's tooltip.
fn full_text(summary: &str, body: Option<&str>) -> String {
    let text = match body {
        Some(body) if !body.is_empty() => format!("{summary}\n{body}"),
        _ => summary.to_string(),
    }
    .replace("\r\n", "\n");
    let lines = text
        .lines()
        .take(TOOLTIP_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    let mut shown: String = lines.chars().take(TOOLTIP_CHARS).collect();
    if shown.len() < text.trim_end().len() {
        shown.push('…');
    }
    shown
}

/// The list group a notification belongs to: arrived since local midnight,
/// or before (an unknown arrival time counts as today).
fn notification_group(age_secs: Option<u64>, secs_since_midnight: u64) -> &'static str {
    match age_secs {
        Some(age) if age > secs_since_midnight => "Earlier",
        _ => "Today",
    }
}

fn group_class(group: &str) -> &'static str {
    if group == "Earlier" {
        "notif-earlier"
    } else {
        "notif-today"
    }
}

fn row_group(row: &ListBoxRow) -> &'static str {
    if row.has_css_class("notif-earlier") {
        "Earlier"
    } else {
        "Today"
    }
}

fn seconds_since_local_midnight() -> u64 {
    gtk::glib::DateTime::now_local()
        .map(|now| (now.hour() * 3600 + now.minute() * 60 + now.second()) as u64)
        .unwrap_or(0)
}

/// The text on the right of a notification: its age, prefixed with
/// "Critical" for a critical one.
fn critical_time_text(critical: bool, age: &str) -> String {
    match (critical, age.is_empty()) {
        (true, true) => "Critical".to_string(),
        (true, false) => format!("Critical, {age}"),
        (false, _) => age.to_string(),
    }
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
        if let Some(dismissal) = crate::services::notifications::dismiss_for_undo(id) {
            crate::ui::undo::offer_notification_restore(dismissal, false);
        }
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
    fn notifications_group_by_local_day() {
        // 10:00 local: 36000 s since midnight.
        assert_eq!(notification_group(Some(60), 36_000), "Today");
        assert_eq!(notification_group(Some(36_001), 36_000), "Earlier");
        assert_eq!(notification_group(None, 0), "Today");
    }

    #[test]
    fn a_critical_age_says_critical() {
        assert_eq!(critical_time_text(true, "1 h ago"), "Critical, 1 h ago");
        assert_eq!(critical_time_text(false, "now"), "now");
        assert_eq!(critical_time_text(true, ""), "Critical");
    }

    #[test]
    fn a_row_shows_one_paragraph() {
        assert_eq!(one_paragraph("a\n\nb  c\n"), "a b c");
    }

    #[test]
    fn the_tooltip_keeps_lines_and_marks_a_cut() {
        assert_eq!(full_text("Title", Some("one\ntwo\n")), "Title\none\ntwo");
        assert_eq!(full_text("Title", None), "Title");
        let long = "x".repeat(TOOLTIP_CHARS + 1);
        let shown = full_text("Title", Some(&long));
        assert_eq!(shown.chars().count(), TOOLTIP_CHARS + 1);
        assert!(shown.ends_with('…'));
        let many = "l\n".repeat(TOOLTIP_LINES * 2);
        assert_eq!(full_text("T", Some(&many)).lines().count(), TOOLTIP_LINES);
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

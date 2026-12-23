use std::rc::Rc;

use crate::app::{CommandSummary, ExtensionDetail, ExtensionSummary};
use crate::config::EntryKey;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Label, ListBox, Orientation};

#[derive(Clone)]
pub struct ExtensionBrowserView {
    pub root: GtkBox,
    pub list: ListBox,
    /// Extension id behind each list row (`None`: a header or a built-in
    /// command), so Enter can open that extension's screen (Q5.5).
    pub row_extensions: Rc<Vec<Option<String>>>,
    /// Each row's switch and the entry it turns on and off.
    pub toggles: Rc<Vec<(EntryKey, gtk::Switch)>>,
    /// "N of M active".
    pub summary: Label,
}

impl ExtensionBrowserView {
    /// Flip the selected row's switch, unless it is blocked.
    pub fn toggle_selected(&self) {
        let Some(row) = self.list.selected_row() else {
            return;
        };
        let selected = self
            .toggles
            .iter()
            .map(|(_, switch)| switch)
            .find(|switch| switch.is_ancestor(&row) && switch.is_sensitive());
        if let Some(switch) = selected {
            switch.set_active(!switch.is_active());
        }
    }
}

/// Recount the summary from the switches.
pub fn update_active_summary(summary: &Label, toggles: &[(EntryKey, gtk::Switch)]) {
    let active = toggles
        .iter()
        .filter(|(_, switch)| switch.is_active())
        .count();
    summary.set_text(&active_summary(active, toggles.len()));
}

pub fn extension_browser_view(
    commands: &[CommandSummary],
    details: &[ExtensionDetail],
    is_enabled: impl Fn(&EntryKey) -> bool,
) -> ExtensionBrowserView {
    let root = super::panel_root(8, 12);
    root.set_vexpand(true);

    // Binaries have no command of their own; list them so a binary-only
    // extension is visible too.
    let mut commands = commands.to_vec();
    commands.extend(details.iter().flat_map(binary_summaries).map(|mut binary| {
        binary.enabled = is_enabled(&binary.key());
        binary
    }));
    crate::app::sort_command_summaries(&mut commands);
    let commands = commands.as_slice();

    let active_count = commands.iter().filter(|c| c.enabled && !c.blocked).count();
    // The back chip already names the view; only the count is new, and it
    // sits at the right edge instead of in a dot-joined title.
    let summary = Label::new(Some(&active_summary(active_count, commands.len())));
    summary.add_css_class("result-subtitle");
    summary.set_halign(gtk::Align::End);
    summary.set_visible(!commands.is_empty());
    root.append(&summary);

    let list = super::results_list();
    let mut row_extensions = Vec::new();
    let mut toggles = Vec::new();
    let mut current_group = String::new();
    for command in commands {
        let group = command.extension_group();
        if group != current_group {
            current_group = group.clone();
            list.append(&extension_section_header(
                &group,
                &command.extension_detail(),
                crate::ui::GUTTER,
            ));
            row_extensions.push(None);
        }
        let (row, toggle) = extension_row(command);
        list.append(&row);
        toggles.push((command.key(), toggle));
        row_extensions.push(command.extension.as_ref().map(|e| e.id.clone()));
    }

    if let Some(row) = list.row_at_index(0) {
        list.select_row(Some(&row));
    }

    let scroller = super::scrollable_list(&list);
    scroller.set_visible(!commands.is_empty());
    root.append(&scroller);
    let empty = crate::ui::empty_state::empty_state(
        "application-x-addon-symbolic",
        "No extensions installed",
        EXTENSIONS_HINT,
    );
    empty.set_visible(commands.is_empty());
    root.append(&empty);

    // Q5.4: what extensions asked to do. Re-read whenever the view is shown,
    // so a run that just happened is already there.
    let audit_title = super::panel_title("Permission log");
    root.append(&audit_title);
    let audit_list = super::results_list();
    audit_list.set_selection_mode(gtk::SelectionMode::None);
    let audit_scroller = super::scrollable_list(&audit_list);
    audit_scroller.set_min_content_height(120);
    audit_scroller.set_vexpand(false);
    root.append(&audit_scroller);
    root.connect_map(move |_| fill_audit_list(&audit_list));

    ExtensionBrowserView {
        root,
        list,
        row_extensions: Rc::new(row_extensions),
        toggles: Rc::new(toggles),
        summary,
    }
}

/// Where extensions live; shown when none is installed.
const EXTENSIONS_HINT: &str =
    "Put one folder per extension, with an extension.toml, in ~/.config/zeshicast/extensions";

/// "3 of 5 active"; empty when there is nothing to count.
fn active_summary(active: usize, total: usize) -> String {
    if total == 0 {
        String::new()
    } else {
        format!("{active} of {total} active")
    }
}

fn binary_summaries(detail: &ExtensionDetail) -> Vec<CommandSummary> {
    detail
        .items
        .iter()
        .filter(|item| item.kind == "Binary")
        .map(|item| CommandSummary {
            kind: "Binary".to_string(),
            name: item.name.clone(),
            category: "Binary".to_string(),
            description: item.blocked.clone().unwrap_or_default(),
            keyword: None,
            icon_name: "application-x-executable-symbolic".to_string(),
            tags: Vec::new(),
            permissions: item.granted.clone(),
            capabilities: item.granted.clone(),
            extension: Some(ExtensionSummary {
                id: detail.id.clone(),
                name: detail.name.clone(),
                version: detail.version.clone(),
                capabilities: detail.manifest.clone(),
            }),
            enabled: true,
            blocked: item.blocked.is_some(),
        })
        .collect()
}

/// The extension screen (Q5.5): the manifest ceiling, what each item asked
/// for and was granted, why it is blocked, and its latest permission log.
pub fn show_extension_detail_panel(parent: &gtk::ApplicationWindow, detail: &ExtensionDetail) {
    let title = format!("{} {}", detail.name, detail.version);
    let Some(panel) = super::action_panel(parent, &title, 620, 520) else {
        return;
    };
    let root = super::panel_root(8, 14);
    root.append(&super::panel_title(&title));

    let manifest = if detail.manifest.is_empty() {
        "nothing".to_string()
    } else {
        detail.manifest.join(", ")
    };
    let summary = Label::new(Some(&format!("{}\nManifest allows: {manifest}", detail.id)));
    summary.add_css_class("result-subtitle");
    summary.set_xalign(0.0);
    summary.set_wrap(true);
    root.append(&summary);

    let list = super::results_list();
    list.set_selection_mode(gtk::SelectionMode::None);
    for item in &detail.items {
        let mut text = item.grant_line();
        if let Some(reason) = &item.blocked {
            text.push('\n');
            text.push_str(reason);
        }
        list.append(&extension_section_header(
            &format!("{}: {}", item.kind, item.name),
            &text,
            0,
        ));
    }
    list.append(&extension_section_header("Permission log", "", 0));
    // The log is a SQLite read: off the main thread, appended when it comes
    // (the list belongs to this panel alone, so it cannot be stale).
    {
        let list = list.downgrade();
        let id = detail.id.clone();
        crate::ui::worker::spawn_blocking_then(
            move || crate::audit::recent(Some(&id), 20),
            move |rows| {
                let Some(list) = list.upgrade() else { return };
                if rows.is_empty() {
                    list.append(&extension_section_header("No requests yet", "", 0));
                }
                for row in &rows {
                    let (title, subtitle) =
                        crate::audit::describe(row, &crate::config::format_time_ago(row.at));
                    list.append(&extension_section_header(&title, &subtitle, 0));
                }
            },
        );
    }
    root.append(&super::scrollable_list(&list));
    panel.set_child(Some(&root));

    let key_controller = gtk::EventControllerKey::new();
    {
        let panel = panel.clone();
        key_controller.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                panel.close();
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
    }
    panel.add_controller(key_controller);
    panel.present();
}

/// Rows shown in the permission log; older ones stay in the database.
const AUDIT_ROWS_SHOWN: usize = 50;

/// Reload the permission log. The read is a SQLite query, so it runs on a
/// worker; a result older than the latest reload is dropped.
fn fill_audit_list(list: &ListBox) {
    thread_local! {
        static GENERATION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    let generation = GENERATION.with(|g| {
        g.set(g.get().wrapping_add(1));
        g.get()
    });
    let list = list.downgrade();
    crate::ui::worker::spawn_blocking_then(
        || crate::audit::recent(None, AUDIT_ROWS_SHOWN),
        move |rows| {
            if GENERATION.with(|g| g.get()) != generation {
                return;
            }
            if let Some(list) = list.upgrade() {
                show_audit_rows(&list, &rows);
            }
        },
    );
}

fn show_audit_rows(list: &ListBox, rows: &[crate::services::storage::AuditRow]) {
    while let Some(row) = list.row_at_index(0) {
        list.remove(&row);
    }
    if rows.is_empty() {
        list.append(&extension_section_header(
            "No requests yet",
            "Extension commands, scripts and binaries are logged when they ask to run",
            crate::ui::GUTTER,
        ));
        return;
    }
    for row in rows {
        let (title, subtitle) =
            crate::audit::describe(row, &crate::config::format_time_ago(row.at));
        list.append(&extension_section_header(
            &title,
            &subtitle,
            crate::ui::GUTTER,
        ));
    }
}

fn extension_row(command: &CommandSummary) -> (gtk::ListBoxRow, gtk::Switch) {
    let on = command.enabled && !command.blocked;
    let row = gtk::ListBoxRow::new();
    row.add_css_class("result-row");
    if !on {
        row.add_css_class("extension-disabled");
    }

    let layout = GtkBox::new(Orientation::Horizontal, 10);
    layout.set_margin_start(crate::ui::GUTTER);
    layout.set_margin_end(crate::ui::GUTTER);
    layout.set_valign(gtk::Align::Center);

    // 32×32 icon box
    let icon_box = GtkBox::new(Orientation::Vertical, 0);
    icon_box.set_width_request(32);
    icon_box.set_height_request(32);
    // The icon's own hexpand would otherwise give this box half the row.
    icon_box.set_hexpand(false);
    icon_box.add_css_class("control-card-icon");
    if on {
        icon_box.add_css_class("active");
    }
    icon_box.set_valign(gtk::Align::Center);

    let icon = gtk::Image::from_icon_name(&command.icon_name);
    icon.set_pixel_size(18);
    icon.set_halign(gtk::Align::Center);
    icon.set_valign(gtk::Align::Center);
    icon.set_hexpand(true);
    icon.set_vexpand(true);
    icon_box.append(&icon);
    layout.append(&icon_box);

    let text = GtkBox::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);

    let title = Label::new(Some(&command.name));
    title.add_css_class("result-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);

    let mut meta = vec![command.kind.clone()];
    if command.category != command.kind {
        meta.push(command.category.clone());
    }
    if let Some(keyword) = &command.keyword {
        meta.push(format!("keyword: {keyword}"));
    }
    if !command.tags.is_empty() {
        meta.push(format!("tags: {}", command.tags.join(", ")));
    }
    let permission_text = if command.permissions.is_empty() {
        "permissions: none".to_string()
    } else {
        format!("permissions: {}", command.permissions.join(", "))
    };
    meta.push(permission_text);
    if command.blocked {
        meta.push("blocked, a permission is missing".to_string());
    }

    let meta_text = meta.join(" - ");
    let subtitle_text = if command.description.is_empty() {
        meta_text
    } else {
        format!("{} - {meta_text}", command.description)
    };
    let subtitle = Label::new(Some(&subtitle_text));
    subtitle.add_css_class("result-subtitle");
    subtitle.set_xalign(0.0);
    subtitle.set_hexpand(true);

    text.append(&title);
    text.append(&subtitle);
    layout.append(&text);

    // The row follows the switch; saving it is wired by the launcher.
    let toggle = gtk::Switch::new();
    toggle.set_active(on);
    toggle.set_sensitive(!command.blocked);
    toggle.set_valign(gtk::Align::Center);
    {
        // Weak: the switch lives inside the row, and strong references
        // back to it kept every rebuilt row alive.
        let row_ref = row.downgrade();
        let icon_box_ref = icon_box.downgrade();
        toggle.connect_active_notify(move |sw| {
            let (Some(row_ref), Some(icon_box_ref)) = (row_ref.upgrade(), icon_box_ref.upgrade())
            else {
                return;
            };
            if sw.is_active() {
                row_ref.remove_css_class("extension-disabled");
                icon_box_ref.add_css_class("active");
            } else {
                row_ref.add_css_class("extension-disabled");
                icon_box_ref.remove_css_class("active");
            }
        });
    }
    layout.append(&toggle);

    row.set_child(Some(&layout));
    (row, toggle)
}

/// `inset` is the row's own side margin: the gutter in a full-width list, 0
/// inside the detail panel whose root already carries the gutter.
fn extension_section_header(title: &str, detail: &str, inset: i32) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("action-section-row");
    row.set_selectable(false);
    row.set_activatable(false);

    let layout = GtkBox::new(Orientation::Vertical, 1);
    layout.set_margin_start(inset);
    layout.set_margin_end(inset);
    layout.set_margin_top(6);
    layout.set_margin_bottom(4);

    let title_label = Label::new(Some(title));
    title_label.add_css_class("action-section-label");
    title_label.set_xalign(0.0);

    let detail_label = Label::new(Some(detail));
    detail_label.add_css_class("result-subtitle");
    detail_label.set_xalign(0.0);

    layout.append(&title_label);
    layout.append(&detail_label);
    row.set_child(Some(&layout));
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_active_count_reads_without_a_dot_and_hides_when_empty() {
        assert_eq!(active_summary(3, 5), "3 of 5 active");
        assert_eq!(active_summary(0, 0), "");
        assert!(!active_summary(1, 2).contains('·'));
    }
}

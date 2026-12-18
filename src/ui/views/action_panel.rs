use crate::action::Action;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Entry, Label, ListBox, Orientation};

#[derive(Clone)]
pub struct ActionPanelDisplayItem {
    pub title: String,
    pub icon_name: String,
    pub is_section_header: bool,
    pub is_destructive: bool,
    /// R2.7: keyboard chord that runs the same action, shown right-aligned.
    pub shortcut: Option<String>,
}

#[derive(Clone)]
pub struct ActionPanelView {
    pub root: GtkBox,
    pub title: Label,
    pub subtitle: Label,
    pub search: Entry,
    pub list: ListBox,
}

pub fn action_panel_view() -> ActionPanelView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);

    // Header: the selected row's name + filter input ("Actions" is on the
    // back button above, like every other view's name)
    let header = GtkBox::new(Orientation::Horizontal, 8);
    header.add_css_class("action-panel-header");
    header.set_valign(gtk::Align::Center);

    let actions_label = Label::new(Some("Actions"));
    actions_label.add_css_class("action-panel-label");
    actions_label.set_valign(gtk::Align::Center);
    actions_label.set_visible(false);

    // Item title (selected action name)
    let title = Label::new(None);
    title.add_css_class("action-panel-title");
    title.set_hexpand(true);
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_valign(gtk::Align::Center);

    let subtitle = Label::new(None);
    subtitle.set_visible(false);

    let search = Entry::builder()
        .placeholder_text("Filter actions")
        .hexpand(false)
        .build();
    // A visible, bordered field (CSS: .action-panel-filter), not bare text.
    search.add_css_class("action-panel-filter");
    search.set_width_chars(16);
    search.set_valign(gtk::Align::Center);

    header.append(&actions_label);
    header.append(&title);
    header.append(&search);
    root.append(&header);

    let list = super::results_list();
    let scroller = super::scrollable_list(&list);
    root.append(&scroller);

    ActionPanelView {
        root,
        title,
        subtitle,
        search,
        list,
    }
}

pub fn set_action_panel_items(
    view: &ActionPanelView,
    action: &Action,
    items: &[ActionPanelDisplayItem],
) {
    view.title.set_text(&action.title);
    view.subtitle.set_text(&action.subtitle);

    set_action_panel_list(&view.list, items);
}

pub fn set_action_panel_list(list: &ListBox, items: &[ActionPanelDisplayItem]) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    let mut first_selectable: Option<gtk::ListBoxRow> = None;
    for item in items {
        if item.is_section_header {
            let row = action_section_header_row(&item.title);
            list.append(&row);
        } else {
            let row = action_row(&item.icon_name, &item.title, item.shortcut.as_deref());
            if item.is_destructive {
                row.add_css_class("danger");
            }
            if first_selectable.is_none() {
                first_selectable = Some(row.clone());
            }
            list.append(&row);
        }
    }

    if let Some(row) = first_selectable {
        list.select_row(Some(&row));
    }
}

/// The play triangle is drawn about half the size of the other symbolic
/// glyphs, so "Run" looked tiny next to "Copy"; an arrow has the same weight.
fn panel_icon_name(icon_name: &str) -> &str {
    match icon_name {
        "media-playback-start-symbolic" => "go-next-symbolic",
        other => other,
    }
}

/// One action: icon in the shared 28px slot (symbolic icon via `row_icon`,
/// letter tile as the fallback), title, and the chord as a right-aligned
/// keycap.
fn action_row(icon_name: &str, title: &str, shortcut: Option<&str>) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("result-row");

    let layout = GtkBox::new(Orientation::Horizontal, 12);
    layout.set_margin_top(7);
    layout.set_margin_bottom(7);
    layout.set_margin_start(14);
    layout.set_margin_end(14);

    layout.append(&super::row_icon(panel_icon_name(icon_name), title, 28));

    let label = Label::new(Some(title));
    label.add_css_class("result-title");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_valign(gtk::Align::Center);
    layout.append(&label);

    if let Some(shortcut) = shortcut {
        let keycap = Label::new(Some(shortcut));
        keycap.add_css_class("keycap");
        keycap.set_halign(gtk::Align::End);
        keycap.set_valign(gtk::Align::Center);
        layout.append(&keycap);
    }
    row.set_child(Some(&layout));
    row
}

fn action_section_header_row(title: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("action-section-row");
    row.set_selectable(false);
    row.set_activatable(false);

    let label = Label::new(Some(title));
    label.add_css_class("action-section-label");
    label.set_xalign(0.0);
    label.set_margin_start(14);
    label.set_margin_end(14);
    row.set_child(Some(&label));
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_uses_a_glyph_as_heavy_as_its_neighbours() {
        assert_eq!(
            panel_icon_name("media-playback-start-symbolic"),
            "go-next-symbolic"
        );
        assert_eq!(panel_icon_name("edit-copy-symbolic"), "edit-copy-symbolic");
    }
}

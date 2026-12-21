use crate::action::Action;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Entry, Label, ListBox, Orientation};

/// The floating Actions card's width (px).
const ACTION_POPOVER_WIDTH: i32 = 400;
/// The tallest the card's action list grows before it scrolls (px).
const ACTION_POPOVER_MAX_LIST_HEIGHT: i32 = 420;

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
    // Direction C: a card that floats over the results, bottom right above
    // the footer (the navigation stack puts it in its overlay).
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.add_css_class("action-popover");
    root.set_halign(gtk::Align::End);
    root.set_valign(gtk::Align::End);
    root.set_width_request(ACTION_POPOVER_WIDTH);
    root.set_margin_end(16);
    root.set_margin_bottom(12);
    root.set_margin_top(12);
    root.set_margin_start(16);

    // Header: only the filter (direction C); the selected row's name stays
    // in the list behind the card, the title label is kept for its text.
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
    title.set_xalign(1.0);
    title.set_max_width_chars(18);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_valign(gtk::Align::Center);
    title.set_visible(false);

    let subtitle = Label::new(None);
    subtitle.set_visible(false);

    let search = Entry::builder()
        .placeholder_text("Filter actions")
        .hexpand(true)
        .build();
    // Bare text like the main search (CSS: .action-panel-filter).
    search.add_css_class("action-panel-filter");
    search.set_valign(gtk::Align::Center);

    header.append(&actions_label);
    header.append(&search);
    header.append(&title);
    root.append(&header);

    let list = super::results_list();
    let scroller = super::scrollable_list(&list);
    // The card is as tall as its actions, up to a limit, then scrolls.
    scroller.set_vexpand(false);
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(ACTION_POPOVER_MAX_LIST_HEIGHT);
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
    layout.set_margin_start(crate::ui::GUTTER);
    layout.set_margin_end(crate::ui::GUTTER);

    // A bare 16px glyph in a 20px slot, no tile: the card is a menu.
    let glyph = panel_icon_name(icon_name);
    let theme_has = |name: &str| {
        gtk::gdk::Display::default()
            .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(name))
    };
    if crate::ui::widgets::row_icon_kind(glyph, theme_has) == crate::ui::widgets::RowIconKind::Glyph
    {
        let image = gtk::Image::from_icon_name(glyph);
        image.set_pixel_size(16);
        image.set_size_request(20, 20);
        image.add_css_class("action-row-glyph");
        image.set_valign(gtk::Align::Center);
        layout.append(&image);
    } else {
        layout.append(&super::row_icon(glyph, title, 20));
    }

    let label = Label::new(Some(title));
    label.add_css_class("result-title");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_valign(gtk::Align::Center);
    layout.append(&label);

    if let Some(shortcut) = shortcut {
        // The primary action's key is the accent one, as in the footer.
        let keycaps = crate::ui::keycaps(shortcut, shortcut == "Enter");
        keycaps.set_halign(gtk::Align::End);
        layout.append(&keycaps);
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
    label.set_margin_start(crate::ui::GUTTER);
    label.set_margin_end(crate::ui::GUTTER);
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

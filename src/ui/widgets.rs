use gtk::cairo;
use gtk::prelude::*;
use gtk::{
    ApplicationWindow, Box as GtkBox, DrawingArea, Label, ListBox, ListBoxRow, Orientation,
    PolicyType, ProgressBar, ScrolledWindow,
};

use crate::action::Action;

pub fn action_panel(
    parent: &ApplicationWindow,
    title: &str,
    default_width: i32,
    default_height: i32,
) -> Option<ApplicationWindow> {
    let app = parent.application()?;
    let panel = ApplicationWindow::builder()
        .application(&app)
        .title(title)
        .transient_for(parent)
        .default_width(default_width)
        .default_height(default_height)
        .resizable(false)
        .decorated(false)
        .build();
    panel.add_css_class("action-panel");
    super::layer_shell::configure_panel(&panel);
    Some(panel)
}

pub fn panel_root(spacing: i32, margin: i32) -> GtkBox {
    let root = GtkBox::new(Orientation::Vertical, spacing);
    root.set_margin_top(margin);
    root.set_margin_bottom(margin);
    root.set_margin_start(margin);
    root.set_margin_end(margin);
    root
}

pub fn panel_title(text: &str) -> Label {
    let label = Label::new(Some(text));
    label.add_css_class("action-panel-title");
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_xalign(0.0);
    label
}

pub fn results_list() -> ListBox {
    let list = ListBox::new();
    list.add_css_class("results-list");
    list.set_vexpand(true);
    list.set_activate_on_single_click(false);
    list
}

pub fn scrollable_list(list: &ListBox) -> ScrolledWindow {
    let scroller = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .propagate_natural_height(false)
        .child(list)
        .build();
    scroller.add_css_class("results-scroll");
    scroller.set_vexpand(true);
    scroller
}

pub fn move_selection(list: &ListBox, delta: i32) {
    if delta == 0 {
        // `next` would never advance below (`delta.signum()` is 0), so a row that
        // is not selectable made this loop run forever.
        return;
    }
    let current = list.selected_row().map(|row| row.index()).unwrap_or(0);
    let mut next = (current + delta).max(0);

    while let Some(row) = list.row_at_index(next) {
        if row.is_selectable() {
            list.select_row(Some(&row));
            scroll_row_into_view(list, &row);
            return;
        }
        if next == 0 && delta < 0 {
            return;
        }
        next = (next + delta.signum()).max(0);
    }
}

/// R2.13: how many rows fit in the list right now, so PageUp/PageDown move by
/// a screenful and never by a hard-coded number.
pub fn page_rows(list: &ListBox) -> usize {
    let row_height = list
        .row_at_index(0)
        .map(|row| row.height())
        .filter(|height| *height > 0)
        .unwrap_or(1);
    let visible = list.height().max(row_height) / row_height;
    (visible.max(2) as usize - 1).max(1)
}

/// R2.13: pure page jump used by PageUp/PageDown in every list. No wrapping:
/// a page step stops at the first/last row.
pub fn page_target(current: usize, total: usize, page: usize, direction: i32) -> usize {
    if total == 0 {
        return 0;
    }
    let step = page.max(1) as isize * direction.signum() as isize;
    let target = current as isize + step;
    target.clamp(0, total as isize - 1) as usize
}

pub fn move_selection_by_page(list: &ListBox, direction: i32) {
    let mut rows: Vec<i32> = Vec::new();
    let mut index = 0;
    while let Some(row) = list.row_at_index(index) {
        if row.is_selectable() && row.is_visible() {
            rows.push(index);
        }
        index += 1;
    }
    if rows.is_empty() {
        return;
    }
    let current = list
        .selected_row()
        .and_then(|selected| rows.iter().position(|row| *row == selected.index()))
        .unwrap_or(0);
    let target = page_target(current, rows.len(), page_rows(list), direction);
    if let Some(row) = list.row_at_index(rows[target]) {
        list.select_row(Some(&row));
        scroll_row_into_view(list, &row);
    }
}

pub fn move_selection_to_edge(list: &ListBox, last: bool) {
    let mut index = 0;
    let mut first: Option<gtk::ListBoxRow> = None;
    let mut last_row: Option<gtk::ListBoxRow> = None;
    while let Some(row) = list.row_at_index(index) {
        if row.is_selectable() && row.is_visible() {
            if first.is_none() {
                first = Some(row.clone());
            }
            last_row = Some(row);
        }
        index += 1;
    }
    let target = if last { last_row } else { first };
    if let Some(row) = target {
        list.select_row(Some(&row));
        scroll_row_into_view(list, &row);
    }
}

/// R2.12: where the selection should land after a list is rebuilt. Prefer the
/// previous identity (so Pin/Delete keeps the same action or snippet), fall
/// back to the same position clamped to the new list.
pub fn selection_target(
    previous: Option<&str>,
    candidates: &[String],
    fallback: usize,
) -> Option<usize> {
    if candidates.is_empty() {
        return None;
    }
    if let Some(previous) = previous
        && let Some(index) = candidates
            .iter()
            .position(|candidate| candidate == previous)
    {
        return Some(index);
    }
    Some(fallback.min(candidates.len() - 1))
}

/// R2.12: keep the selection at an index after a list is rebuilt. The index is
/// clamped to the last selectable, visible row: deleting the last row of a
/// list leaves the selection on the new last row instead of nowhere.
pub fn select_row_clamped(list: &ListBox, index: usize) {
    let mut positions: Vec<usize> = Vec::new();
    let mut cursor = 0;
    while let Some(row) = list.row_at_index(cursor) {
        if row.is_selectable() && row.is_visible() {
            positions.push(cursor as usize);
        }
        cursor += 1;
    }
    let Some(target) = positions
        .iter()
        .find(|position| **position >= index)
        .or_else(|| positions.last())
        .copied()
    else {
        return;
    };
    if let Some(row) = list.row_at_index(target as i32) {
        list.select_row(Some(&row));
        scroll_row_into_view(list, &row);
    }
}

/// Keep the selected row visible. The search entry keeps keyboard focus (so
/// typing still works), so the ScrolledWindow won't auto-scroll on focus — we
/// nudge its vertical adjustment manually instead.
fn scroll_row_into_view(list: &ListBox, row: &ListBoxRow) {
    let Some(scroller) = list
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_downcast::<gtk::ScrolledWindow>()
    else {
        return;
    };
    let Some(bounds) = row.compute_bounds(list) else {
        return;
    };
    let vadj = scroller.vadjustment();
    let row_top = bounds.y() as f64;
    let row_bottom = row_top + bounds.height() as f64;
    let view_top = vadj.value();
    let view_bottom = view_top + vadj.page_size();

    if row_top < view_top {
        vadj.set_value(row_top);
    } else if row_bottom > view_bottom {
        vadj.set_value(row_bottom - vadj.page_size());
    }
}

/// How a result row shows its icon (the design system's `[icon]`, 28 px).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowIconKind {
    /// The neutral letter tile: no icon, the generic default, or one the
    /// theme lacks.
    Letter,
    /// A symbolic icon (commands): a glyph in secondary text on the tile.
    Glyph,
    /// An app's own icon at full size: the only colour in the list, and it
    /// is the app's.
    Picture,
}

pub(crate) fn row_icon_kind(icon_name: &str, theme_has: impl FnOnce(&str) -> bool) -> RowIconKind {
    // Every action starts with this one; it says nothing about the row.
    const GENERIC: &str = "system-run-symbolic";
    if icon_name.is_empty() || icon_name == GENERIC || !theme_has(icon_name) {
        RowIconKind::Letter
    } else if icon_name.ends_with("-symbolic") {
        RowIconKind::Glyph
    } else {
        RowIconKind::Picture
    }
}

/// An image of `icon_name` at `size` sharing one loaded icon per name and
/// size. `Image::from_icon_name` loaded the icon again for every row on
/// every keystroke, and the daemon grew by megabytes per query.
fn cached_icon_image(icon_name: &str, size: i32) -> gtk::Image {
    thread_local! {
        static ICONS: std::cell::RefCell<std::collections::HashMap<(String, i32), gtk::IconPaintable>> =
            std::cell::RefCell::new(std::collections::HashMap::new());
    }
    let Some(display) = gtk::gdk::Display::default() else {
        return gtk::Image::from_icon_name(icon_name);
    };
    // Crisp on the sharpest monitor; GTK scales it down elsewhere.
    let scale = display
        .monitors()
        .iter::<gtk::gdk::Monitor>()
        .flatten()
        .map(|monitor| monitor.scale_factor())
        .max()
        .unwrap_or(1)
        .max(1);
    let paintable = ICONS.with(|icons| {
        icons
            .borrow_mut()
            .entry((icon_name.to_string(), size))
            .or_insert_with(|| {
                gtk::IconTheme::for_display(&display).lookup_icon(
                    icon_name,
                    &[],
                    size,
                    scale,
                    gtk::TextDirection::None,
                    gtk::IconLookupFlags::empty(),
                )
            })
            .clone()
    });
    gtk::Image::from_paintable(Some(&paintable))
}

pub fn row_icon(icon_name: &str, title: &str, size: i32) -> gtk::Widget {
    let kind = row_icon_kind(icon_name, |name| {
        gtk::gdk::Display::default()
            .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(name))
    });
    match kind {
        RowIconKind::Letter => letter_icon(title, size).upcast(),
        RowIconKind::Glyph => {
            let image = cached_icon_image(icon_name, 16);
            image.set_pixel_size(16);
            image.set_size_request(size, size);
            image.set_halign(gtk::Align::Center);
            image.set_valign(gtk::Align::Center);
            let tile = GtkBox::new(Orientation::Horizontal, 0);
            tile.add_css_class("row-icon-tile");
            tile.set_size_request(size, size);
            tile.set_hexpand(false);
            tile.set_valign(gtk::Align::Center);
            tile.append(&image);
            tile.upcast()
        }
        RowIconKind::Picture => {
            let image = cached_icon_image(icon_name, size);
            image.set_pixel_size(size);
            image.set_valign(gtk::Align::Center);
            image.upcast()
        }
    }
}

pub fn letter_icon(title: &str, size: i32) -> DrawingArea {
    use gtk::prelude::*;
    let first = title.chars().next().unwrap_or('?').to_ascii_uppercase();
    let letter_str = first.to_string();

    let area = DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_size_request(size, size);
    area.set_valign(gtk::Align::Center);

    area.set_draw_func(move |area, cr, w, h| {
        let wf = w as f64;
        let hf = h as f64;
        let r = (wf.min(hf) * 0.22).round(); // corner radius ≈ 7px for 28px square
        #[allow(deprecated)] // `WidgetExt::color` needs GTK 4.10
        let fg = area.style_context().color();
        let (fr, fg_, fb) = (fg.red() as f64, fg.green() as f64, fg.blue() as f64);

        // Rounded rect background
        cr.new_sub_path();
        cr.arc(wf - r, r, r, -std::f64::consts::FRAC_PI_2, 0.0);
        cr.arc(wf - r, hf - r, r, 0.0, std::f64::consts::FRAC_PI_2);
        cr.arc(
            r,
            hf - r,
            r,
            std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        );
        cr.arc(
            r,
            r,
            r,
            std::f64::consts::PI,
            3.0 * std::f64::consts::FRAC_PI_2,
        );
        cr.close_path();
        // Neutral like the rest of the chrome: a faint tile with a hairline
        // and the letter in secondary text. A hue per name turned every list
        // into a rainbow that meant nothing.
        cr.set_source_rgba(fr, fg_, fb, 0.06);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(fr, fg_, fb, 0.12);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        cr.set_source_rgba(fr, fg_, fb, 0.72);
        let font_size = wf * 0.48;
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(font_size);
        let (tx, ty) = if let Ok(extents) = cr.text_extents(&letter_str) {
            (
                (wf - extents.width()) / 2.0 - extents.x_bearing(),
                (hf - extents.height()) / 2.0 - extents.y_bearing(),
            )
        } else {
            (wf * 0.15, hf * 0.75)
        };
        cr.move_to(tx, ty);
        let _ = cr.show_text(&letter_str);
    });

    area
}

pub fn result_row(action: &Action) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.add_css_class("result-row");

    let layout = GtkBox::new(Orientation::Horizontal, 12);
    layout.set_margin_top(8);
    layout.set_margin_bottom(8);
    layout.set_margin_start(14);
    layout.set_margin_end(14);

    let icon = row_icon(&action.icon_name, &action.title, 28);

    // Title above subtitle (stacked), matching the mockup.
    let text = GtkBox::new(Orientation::Vertical, 1);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);

    let title = Label::new(Some(&action.title));
    title.add_css_class("result-title");
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_xalign(0.0);
    title.set_hexpand(true);

    let subtitle = Label::new(Some(&action.subtitle));
    subtitle.add_css_class("result-subtitle");
    subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);
    subtitle.set_xalign(0.0);
    subtitle.set_hexpand(true);
    subtitle.set_visible(!action.subtitle.is_empty());

    text.append(&title);
    text.append(&subtitle);

    let category = Label::new(Some(&action.category));
    category.add_css_class("result-badge");
    category.set_xalign(0.5);
    category.set_valign(gtk::Align::Center);
    category.set_margin_top(1);
    category.set_margin_bottom(1);

    layout.append(&icon);
    layout.append(&text);
    layout.append(&category);
    row.set_child(Some(&layout));
    row
}

/// Metric card: small uppercase label → large value + unit → progress bar.
/// Layout matches design: CPU\n23 %\n[====...]
pub fn metric_card(title: &str, _icon_name: &str) -> (GtkBox, Label, Label, ProgressBar) {
    let card = GtkBox::new(Orientation::Vertical, 6);
    card.add_css_class("metric-card");
    card.set_hexpand(true);

    // Title row (uppercase label)
    let title_label = Label::new(Some(title));
    title_label.add_css_class("metric-label");
    title_label.set_xalign(0.0);
    card.append(&title_label);

    // Value row: big number + small unit
    let value_row = GtkBox::new(Orientation::Horizontal, 3);
    value_row.set_valign(gtk::Align::Baseline);

    let value_label = Label::new(Some("—"));
    value_label.add_css_class("metric-value");
    value_label.set_xalign(0.0);
    value_row.append(&value_label);

    let subtitle_label = Label::new(None);
    subtitle_label.add_css_class("metric-unit");
    subtitle_label.set_xalign(0.0);
    subtitle_label.set_valign(gtk::Align::End);
    subtitle_label.set_margin_bottom(2);
    value_row.append(&subtitle_label);

    card.append(&value_row);

    let bar = ProgressBar::new();
    bar.add_css_class("dashboard-metric-bar");
    card.append(&bar);

    (card, value_label, subtitle_label, bar)
}

/// Control card: icon box + label header → value (bold) → sub text → action buttons.
/// Layout matches: [icon] NETWORK / Connected / wlo1 · 94 Mbps
pub fn control_card(title: &str, icon_name: &str) -> (GtkBox, Label, GtkBox) {
    let card = GtkBox::new(Orientation::Vertical, 6);
    card.add_css_class("control-card");
    card.set_hexpand(true);

    // Header: small icon box + label (left-aligned, like the mockup)
    let header = GtkBox::new(Orientation::Horizontal, 8);

    let icon_box = GtkBox::new(Orientation::Vertical, 0);
    icon_box.set_size_request(26, 26);
    icon_box.set_halign(gtk::Align::Start);
    icon_box.set_valign(gtk::Align::Center);
    icon_box.set_hexpand(false);
    // Explicit false on BOTH axes so the inner image's expand (used to centre
    // the glyph) can't propagate up and stretch the header / card.
    icon_box.set_vexpand(false);
    icon_box.add_css_class("control-card-icon");
    // Real Adwaita symbolic icon (recoloured by the theme/CSS) instead of a
    // Font Awesome glyph — FA isn't installed, so the PUA codepoints fell back
    // to whatever font happened to have them and rendered broken.
    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(15);
    icon.add_css_class("control-card-glyph");
    // Fill the 26×26 box so the icon is centred: a vertical GtkBox ignores a
    // child's valign on its main (vertical) axis and would pin the image to the
    // top. Letting the image expand to fill makes Gtk.Image draw the glyph
    // centred within its allocation. The box has hexpand(false) + a fixed
    // size_request, so this expansion can't propagate out and stretch it.
    icon.set_halign(gtk::Align::Fill);
    icon.set_valign(gtk::Align::Fill);
    icon.set_hexpand(true);
    icon.set_vexpand(true);
    icon_box.append(&icon);

    let title_label = Label::new(Some(title));
    title_label.add_css_class("control-card-heading");
    title_label.set_xalign(0.0);
    title_label.set_hexpand(true);
    title_label.set_valign(gtk::Align::Center);

    header.append(&icon_box);
    header.append(&title_label);
    card.append(&header);

    // Value (bold, primary)
    let state_label = Label::new(None);
    state_label.add_css_class("control-card-value");
    state_label.set_xalign(0.0);
    state_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    card.append(&state_label);

    // Actions row (sub text or buttons)
    let actions_row = GtkBox::new(Orientation::Horizontal, 4);
    actions_row.add_css_class("control-card-actions");
    card.append(&actions_row);

    (card, state_label, actions_row)
}

pub fn section_header(title: &str) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.add_css_class("section-header-row");
    row.set_selectable(false);
    row.set_activatable(false);

    let label = Label::new(Some(title));
    label.add_css_class("section-header");
    label.set_xalign(0.0);
    label.set_margin_top(8);
    label.set_margin_bottom(4);
    label.set_margin_start(16);
    label.set_margin_end(16);
    row.set_child(Some(&label));
    row
}

pub fn secondary_action_row(icon_name: &str, title: &str) -> ListBoxRow {
    secondary_action_row_with_shortcut(icon_name, title, None)
}

pub fn secondary_action_row_with_shortcut(
    icon_name: &str,
    title: &str,
    shortcut: Option<&str>,
) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.add_css_class("result-row");

    let layout = GtkBox::new(Orientation::Horizontal, 10);
    layout.set_margin_top(10);
    layout.set_margin_bottom(10);
    layout.set_margin_start(10);
    layout.set_margin_end(10);

    let icon = super::icons::fa_icon(icon_name, 20);

    let label = Label::new(Some(title));
    label.add_css_class("result-title");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_margin_top(1);
    label.set_margin_bottom(1);

    layout.append(&icon);
    layout.append(&label);
    if let Some(shortcut) = shortcut {
        let badge = Label::new(Some(shortcut));
        badge.add_css_class("hotkey-badge");
        badge.set_valign(gtk::Align::Center);
        layout.append(&badge);
    }
    row.set_child(Some(&layout));
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_show_the_theme_icon_and_fall_back_to_the_letter() {
        let has = |_: &str| true;
        let lacks = |_: &str| false;
        assert_eq!(
            row_icon_kind("org.telegram.desktop", has),
            RowIconKind::Picture
        );
        assert_eq!(
            row_icon_kind("audio-volume-muted-symbolic", has),
            RowIconKind::Glyph
        );
        assert_eq!(
            row_icon_kind("vlc", lacks),
            RowIconKind::Letter,
            "not in the theme"
        );
        assert_eq!(row_icon_kind("", has), RowIconKind::Letter);
        assert_eq!(
            row_icon_kind("system-run-symbolic", has),
            RowIconKind::Letter,
            "the generic default says nothing"
        );
    }
}

#[cfg(test)]
mod selection_tests {
    use super::selection_target;

    #[test]
    fn selection_follows_the_previous_item_and_clamps_when_it_is_gone() {
        let items = vec!["a".to_string(), "b".to_string(), "c".to_string()];
        assert_eq!(selection_target(Some("b"), &items, 0), Some(1));
        assert_eq!(selection_target(Some("gone"), &items, 2), Some(2));
        assert_eq!(selection_target(Some("gone"), &items, 9), Some(2));
        assert_eq!(selection_target(None, &items, 0), Some(0));
        assert_eq!(selection_target(Some("a"), &[], 0), None);
    }
}

#[cfg(test)]
mod page_tests {
    use super::page_target;

    #[test]
    fn page_jumps_stop_at_the_edges() {
        assert_eq!(page_target(0, 20, 5, 1), 5);
        assert_eq!(page_target(18, 20, 5, 1), 19);
        assert_eq!(page_target(3, 20, 5, -1), 0);
        assert_eq!(page_target(0, 0, 5, 1), 0);
        assert_eq!(
            page_target(4, 10, 0, 1),
            5,
            "a zero page still moves one row"
        );
    }
}

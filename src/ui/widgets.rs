use gtk::cairo;
use gtk::prelude::*;
use gtk::{
    ApplicationWindow, Box as GtkBox, DrawingArea, Label, ListBox, ListBoxRow, Orientation,
    PolicyType, ScrolledWindow,
};

use crate::action::Action;

/// R7.1: the row layout's left/right margin, in px. Rows are inset 8px (CSS)
/// so the selection reads as a pill; 8 + 12 puts the content on the 20px
/// edge the search text and the footer start on (direction C).
pub const GUTTER: i32 = 12;
/// The window's content edge, in px: where the search text, the footer and
/// any block that is not a list row (a view's toolbar, a slider row) start.
pub const EDGE: i32 = 20;
/// Every row icon occupies one slot this wide, so titles line up whether the
/// row shows an app icon, a letter avatar or a glyph on its tile.
pub const ICON_SLOT: i32 = 32;
/// A symbolic glyph's size inside the slot.
const GLYPH_SIZE: i32 = 18;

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

/// Closes `panel` from a handler of one of its own widgets. The handle is
/// weak: a strong one is a cycle that keeps every closed panel in memory. GTK
/// itself holds an open window, so the panel does not go early.
pub fn panel_closer(panel: &ApplicationWindow) -> impl Fn() + Clone + 'static {
    let panel = panel.downgrade();
    move || {
        if let Some(panel) = panel.upgrade() {
            panel.close();
        }
    }
}

pub fn close_on_escape(panel: &ApplicationWindow) {
    let close = panel_closer(panel);
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gtk::gdk::Key::Escape {
            close();
            gtk::glib::Propagation::Stop
        } else {
            gtk::glib::Propagation::Proceed
        }
    });
    panel.add_controller(keys);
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

/// Whether the focus sits in an open popover. A drop-down's list takes its keys
/// before the window's capture controller; a popover without autohide does not.
pub(crate) fn focus_in_popover(window: &impl IsA<gtk::Root>) -> bool {
    window
        .focus()
        .is_some_and(|focused| focused.ancestor(gtk::Popover::static_type()).is_some())
}

/// Whether the keyboard focus is on `widget` or inside it: a list just opened
/// has the focus itself, before any of its rows does.
pub(crate) fn holds_focus(widget: &impl IsA<gtk::Widget>) -> bool {
    widget.has_focus() || widget.focus_child().is_some()
}

/// Selects a row and keeps it on screen. UI3-16: when the keyboard focus is in
/// this list it moves along, so the focus ring never stays on the old row.
fn select_and_follow(list: &ListBox, row: &ListBoxRow) {
    list.select_row(Some(row));
    if holds_focus(list) {
        row.grab_focus();
    }
    scroll_row_into_view(list, row);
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
        // A hidden row (a dismissed notification until the list is rebuilt)
        // is skipped like a header.
        if row.is_selectable() && row.is_visible() {
            select_and_follow(list, &row);
            return;
        }
        if next == 0 && delta < 0 {
            return;
        }
        next = (next + delta.signum()).max(0);
    }
}

/// R2.13: how many rows fit on screen right now, so PageUp/PageDown move by
/// a screenful and never by a hard-coded number.
pub fn page_rows(list: &ListBox) -> usize {
    // The list is as tall as its content inside a ScrolledWindow: the page is
    // what the viewport shows.
    let viewport = list
        .ancestor(ScrolledWindow::static_type())
        .and_downcast::<ScrolledWindow>()
        .map(|scroller| scroller.vadjustment().page_size())
        .filter(|size| *size > 0.0)
        .unwrap_or_else(|| f64::from(list.height()));
    let mut heights = Vec::new();
    let mut index = 0;
    while let Some(row) = list.row_at_index(index) {
        if row.is_selectable() && row.is_visible() {
            heights.push(row.height());
        }
        index += 1;
    }
    rows_per_page(viewport, &mut heights)
}

/// One row less than fits, so a row of context stays. The row measured is the
/// median selectable one: headers are thin and one row may be unusually tall.
fn rows_per_page(viewport: f64, heights: &mut Vec<i32>) -> usize {
    heights.retain(|height| *height > 0);
    heights.sort_unstable();
    let Some(&row) = heights.get(heights.len() / 2) else {
        return 1;
    };
    let fits = (viewport / f64::from(row)).max(0.0) as usize;
    fits.saturating_sub(1).max(1)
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
        select_and_follow(list, &row);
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
        select_and_follow(list, &row);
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
        select_and_follow(list, &row);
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

/// Centres any leading glyph in the shared icon slot so every view's titles
/// start at the same x as the root list's.
pub fn icon_slot(child: &impl IsA<gtk::Widget>) -> GtkBox {
    let slot = GtkBox::new(Orientation::Horizontal, 0);
    slot.set_size_request(ICON_SLOT, -1);
    slot.set_hexpand(false);
    slot.set_valign(gtk::Align::Center);
    child.set_halign(gtk::Align::Center);
    child.set_hexpand(true);
    slot.append(child);
    slot
}

pub fn row_icon(icon_name: &str, title: &str, size: i32) -> gtk::Widget {
    let kind = row_icon_kind(icon_name, |name| {
        gtk::gdk::Display::default()
            .is_some_and(|display| gtk::IconTheme::for_display(&display).has_icon(name))
    });
    match kind {
        RowIconKind::Letter => letter_icon(title, size).upcast(),
        // Direction C: a symbolic icon sits at 18px on a neutral 32px tile,
        // the slot a letter avatar or an app icon fills.
        RowIconKind::Glyph => {
            let image = cached_icon_image(icon_name, GLYPH_SIZE);
            image.set_pixel_size(GLYPH_SIZE);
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

/// Alpha of the tile fill, its hairline and the letter. A critical tile is
/// tinted strongly enough to read as red at a glance; a normal one stays a
/// faint neutral tile.
pub fn tile_alphas(critical: bool) -> (f64, f64, f64) {
    if critical {
        (0.18, 0.55, 1.0)
    } else {
        (0.06, 0.12, 0.72)
    }
}

pub fn letter_icon(title: &str, size: i32) -> DrawingArea {
    letter_icon_with(title, size, false)
}

pub fn letter_icon_with(title: &str, size: i32, critical: bool) -> DrawingArea {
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
        // The hue is a theme token, not the widget's `color`: that CSS
        // property never reached a drawing area's style here, so a rule on the
        // tile could not turn it red. `ac_red` follows the active theme.
        #[allow(deprecated)] // StyleContext is the GTK 4.6 way to read it
        let hue = if critical {
            area.style_context().lookup_color("ac_red")
        } else {
            None
        }
        .unwrap_or(fg);
        let (fr, fg_, fb) = (hue.red() as f64, hue.green() as f64, hue.blue() as f64);
        let (fill_a, line_a, glyph_a) = tile_alphas(critical);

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
        cr.set_source_rgba(fr, fg_, fb, fill_a);
        let _ = cr.fill_preserve();
        cr.set_source_rgba(fr, fg_, fb, line_a);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        cr.set_source_rgba(fr, fg_, fb, glyph_a);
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

/// The inside of a list row: icon slot, text column, accessories. No vertical
/// margins: the row's height is the density token in the stylesheet.
pub fn row_layout() -> GtkBox {
    let layout = GtkBox::new(Orientation::Horizontal, 12);
    layout.set_margin_start(GUTTER);
    layout.set_margin_end(GUTTER);
    layout.set_valign(gtk::Align::Center);
    layout
}

/// The text column of a [`row_layout`]: a title over its second line.
pub fn row_text_column() -> GtkBox {
    let text = GtkBox::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    text
}

/// A result row; `pastes` is whether Enter pastes it into the other window.
pub fn result_row(action: &Action, pastes: bool) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.add_css_class("result-row");

    // R7.1/R7.2: the row's 14px gutter is this margin (the row has no
    // horizontal CSS padding); its height and vertical padding come from the
    // density in CSS, so no vertical margin here.
    let layout = GtkBox::new(Orientation::Horizontal, 12);
    layout.set_margin_start(GUTTER);
    layout.set_margin_end(GUTTER);

    let icon = row_icon(&action.icon_name, &action.title, ICON_SLOT);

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

    let category = Label::new(Some(kind_label(&action.category)));
    category.add_css_class("result-badge");
    category.set_xalign(0.5);
    category.set_valign(gtk::Align::Center);
    category.set_margin_top(1);
    category.set_margin_bottom(1);

    layout.append(&icon);
    layout.append(&text);
    // Calculator mode already shows its own pill in the search bar.
    if action.category != "Calculator" {
        // The kind, or on the selected row what Enter does: "Open ↵", "Run ↵".
        let accessory = gtk::Stack::new();
        accessory.set_widget_name(ROW_ACCESSORY);
        accessory.set_hhomogeneous(false);
        accessory.set_valign(gtk::Align::Center);
        accessory.add_named(&category, Some("kind"));
        let open = GtkBox::new(Orientation::Horizontal, 8);
        let open_label = Label::new(Some(action.primary_verb(pastes)));
        open_label.add_css_class("row-primary-label");
        open.append(&open_label);
        open.append(&keycaps("Enter", true));
        accessory.add_named(&open, Some("open"));
        accessory.set_visible_child_name("kind");
        layout.append(&accessory);
    }
    row.set_child(Some(&layout));
    row
}

/// The widget name of a result row's trailing kind / Enter hint switch.
const ROW_ACCESSORY: &str = "row-accessory";

/// Show what Enter does on the selected result row, the kind on the others.
pub(crate) fn show_row_selected(row: &ListBoxRow, selected: bool) {
    let accessory = row
        .child()
        .and_then(|layout| layout.last_child())
        .filter(|widget| widget.widget_name() == ROW_ACCESSORY)
        .and_then(|widget| widget.downcast::<gtk::Stack>().ok());
    if let Some(accessory) = accessory {
        accessory.set_visible_child_name(if selected { "open" } else { "kind" });
    }
}

/// The row's kind as the trailing word: Application, Command, or the
/// category's own name (Snippet, Clipboard, an extension's kind).
pub(crate) fn kind_label(category: &str) -> &str {
    match category {
        "App" => "Application",
        "Zeshicast" | "System" | "Audio" | "Network" | "Media" | "Notifications" => "Command",
        other => other,
    }
}

/// A `size`px magnifier in the text colour of `.search-glyph`, drawn rather
/// than taken from the icon theme so it is the same outline everywhere.
pub(crate) fn search_glyph(size: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(size)
        .content_height(size)
        .valign(gtk::Align::Center)
        .build();
    area.add_css_class("search-glyph");
    area.set_draw_func(|area, cr, width, height| {
        #[allow(deprecated)] // the GTK 4.8 way to read the CSS colour
        let color = area.style_context().color();
        let scale = f64::from(width.min(height)) / 24.0;
        cr.scale(scale, scale);
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        cr.set_line_width(2.0);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.arc(11.0, 11.0, 7.0, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();
        cr.move_to(16.5, 16.5);
        cr.line_to(20.0, 20.0);
        let _ = cr.stroke();
    });
    area
}

/// A `size`px check mark in the text colour of its CSS class, drawn so its
/// weight matches the magnifier whatever the icon theme (Colloid's is a
/// hairline that read as grey).
pub(crate) fn check_glyph(size: i32, css_class: &str) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .content_width(size)
        .content_height(size)
        .valign(gtk::Align::Center)
        .build();
    area.add_css_class(css_class);
    area.set_draw_func(|area, cr, width, height| {
        #[allow(deprecated)] // the GTK 4.8 way to read the CSS colour
        let color = area.style_context().color();
        let scale = f64::from(width.min(height)) / 24.0;
        cr.scale(scale, scale);
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        cr.set_line_width(2.4);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        cr.move_to(5.0, 12.5);
        cr.line_to(10.0, 17.5);
        cr.line_to(19.5, 7.0);
        let _ = cr.stroke();
    });
    area
}

/// A Wi-Fi network's tile: a dot and the `bars` arcs (0 to 3) the signal
/// reaches, drawn in the tile's colour. Theme icons draw the missing arcs
/// too, and in Colloid the lit ones barely stand out from them.
pub(crate) fn wifi_tile(bars: u8, size: i32) -> gtk::Widget {
    let area = gtk::DrawingArea::builder()
        .content_width(GLYPH_SIZE)
        .content_height(GLYPH_SIZE)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    area.set_draw_func(move |area, cr, width, height| {
        #[allow(deprecated)] // the GTK 4.8 way to read the CSS colour
        let color = area.style_context().color();
        let scale = f64::from(width.min(height)) / 24.0;
        cr.scale(scale, scale);
        cr.set_source_rgba(
            f64::from(color.red()),
            f64::from(color.green()),
            f64::from(color.blue()),
            f64::from(color.alpha()),
        );
        let (cx, cy) = (12.0, 19.0);
        cr.arc(cx, cy, 1.8, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        cr.set_line_width(2.2);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        let quarter = std::f64::consts::FRAC_PI_4;
        for bar in 1..=bars.min(3) {
            let radius = 1.0 + 4.5 * f64::from(bar);
            cr.new_sub_path();
            cr.arc(cx, cy, radius, -3.0 * quarter, -quarter);
            let _ = cr.stroke();
        }
    });
    let tile = GtkBox::new(Orientation::Horizontal, 0);
    tile.add_css_class("row-icon-tile");
    tile.set_size_request(size, size);
    tile.set_hexpand(false);
    tile.set_valign(gtk::Align::Center);
    tile.append(&area);
    tile.upcast()
}

pub fn section_header(title: &str) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.add_css_class("section-header-row");
    row.set_selectable(false);
    row.set_activatable(false);
    // Also used outside a ListBox (Audio), where a Tab landing on such a row
    // trips an assertion in GTK (it asks `can-focus`, not `focusable`).
    row.set_can_focus(false);

    let label = Label::new(Some(title));
    label.add_css_class("section-header");
    label.set_xalign(0.0);
    label.set_margin_start(GUTTER);
    label.set_margin_end(GUTTER);
    row.set_child(Some(&label));
    row
}

pub fn secondary_action_row(icon_name: &str, title: &str) -> ListBoxRow {
    let row = ListBoxRow::new();
    row.add_css_class("result-row");

    let layout = row_layout();

    let label = Label::new(Some(title));
    label.add_css_class("result-title");
    label.set_xalign(0.0);
    label.set_hexpand(true);

    layout.append(&row_icon(icon_name, title, ICON_SLOT));
    layout.append(&label);
    row.set_child(Some(&layout));
    row
}

/// The caps a key string is drawn as: one cap per key, as on a keyboard.
/// "Ctrl+K" is Ctrl and K, "↑ / ↓" is ↑ and ↓, "h/j/k/l, arrows" is five
/// caps; Enter is drawn as its glyph ↵ and Delete as Del (direction C).
pub(crate) fn key_caps(keys: &str) -> Vec<&str> {
    keys.split(", ")
        .flat_map(|part| part.split(" / "))
        .flat_map(|part| part.split(' '))
        .flat_map(|part| split_keys(part, '+'))
        .flat_map(|part| split_keys(part, '/'))
        .filter(|cap| !cap.is_empty())
        .map(|cap| match cap {
            "Enter" | "Return" => "↵",
            "Delete" => "Del",
            other => other,
        })
        .collect()
}

/// Split on `sep`, except where `sep` is itself the key ("Ctrl++", "/").
fn split_keys(part: &str, sep: char) -> Vec<&str> {
    if part.len() <= sep.len_utf8() {
        return vec![part];
    }
    let mut caps = Vec::new();
    let mut rest = part;
    // The first character is never a separator: it is the key ("+", "/").
    let skip = |s: &str| s.chars().next().map_or(0, char::len_utf8);
    while let Some(at) = rest[skip(rest)..].find(sep).map(|i| i + skip(rest)) {
        caps.push(&rest[..at]);
        rest = &rest[at + sep.len_utf8()..];
        if rest.is_empty() {
            // A trailing separator was the key itself: "Ctrl++".
            caps.push(&part[part.len() - sep.len_utf8()..]);
            return caps;
        }
    }
    caps.push(rest);
    caps
}

/// A key string drawn as its caps, 4px apart. `primary` gives the accent
/// fill to the key that runs the view's main action: the first of
/// comma-separated alternatives ("hjkl, arrows": hjkl), as in the mock.
pub fn keycaps(keys: &str, primary: bool) -> GtkBox {
    let caps = GtkBox::new(Orientation::Horizontal, 4);
    caps.set_valign(gtk::Align::Center);
    let accented = keys
        .split(", ")
        .next()
        .map_or(0, |first| key_caps(first).len());
    for (index, cap) in key_caps(keys).into_iter().enumerate() {
        let label = Label::new(Some(cap));
        label.add_css_class("keycap");
        if primary && index < accented {
            label.add_css_class("primary");
        }
        caps.append(&label);
    }
    caps.update_property(&[gtk::accessible::Property::Label(keys)]);
    caps
}

#[cfg(test)]
mod key_cap_tests {
    use super::key_caps;

    #[test]
    fn a_key_string_becomes_one_cap_per_key() {
        assert_eq!(key_caps("Ctrl+K"), ["Ctrl", "K"]);
        assert_eq!(key_caps("Ctrl+Shift+F"), ["Ctrl", "Shift", "F"]);
        assert_eq!(key_caps("↑ / ↓"), ["↑", "↓"]);
        assert_eq!(key_caps("PgUp / PgDn"), ["PgUp", "PgDn"]);
        assert_eq!(key_caps("h/j/k/l, arrows"), ["h", "j", "k", "l", "arrows"]);
        assert_eq!(key_caps("Enter / Space"), ["↵", "Space"]);
        assert_eq!(key_caps("Ctrl+Enter"), ["Ctrl", "↵"]);
        assert_eq!(key_caps("Delete"), ["Del"]);
        assert_eq!(key_caps("Esc"), ["Esc"]);
    }

    #[test]
    fn a_separator_that_is_the_key_stays_a_cap() {
        assert_eq!(key_caps("Ctrl+,"), ["Ctrl", ","]);
        assert_eq!(key_caps("Ctrl++"), ["Ctrl", "+"]);
        assert_eq!(key_caps("Ctrl+/"), ["Ctrl", "/"]);
        assert_eq!(key_caps("/"), ["/"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critical_tile_is_tinted_harder_than_a_normal_one() {
        let (nf, nl, ng) = tile_alphas(false);
        let (cf, cl, cg) = tile_alphas(true);
        assert!(cf > nf * 2.0 && cl > nl && cg > ng);
    }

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
    use super::{page_target, rows_per_page};

    #[test]
    fn a_page_is_one_viewport_of_typical_rows() {
        // A thin header row first does not count as the row height.
        let mut rows = vec![20, 52, 52, 52, 52];
        assert_eq!(rows_per_page(520.0, &mut rows), 9);
        // Unallocated rows are ignored, and a page is never less than one row.
        assert_eq!(rows_per_page(520.0, &mut vec![0, 52, 52]), 9);
        assert_eq!(rows_per_page(30.0, &mut vec![52]), 1);
        assert_eq!(rows_per_page(520.0, &mut Vec::new()), 1);
        assert_eq!(rows_per_page(0.0, &mut vec![52]), 1);
    }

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

#[cfg(test)]
mod panel_tests {
    use gtk::prelude::*;

    fn tree(widget: &gtk::Widget, into: &mut Vec<gtk::Widget>) {
        into.push(widget.clone());
        let mut child = widget.first_child();
        while let Some(current) = child {
            tree(&current, into);
            child = current.next_sibling();
        }
    }

    /// Runs the main loop long enough for windows to map and go.
    fn drain() {
        let main_loop = gtk::glib::MainLoop::new(None, false);
        let quit = main_loop.clone();
        gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
            quit.quit();
        });
        main_loop.run();
    }

    /// Whether a panel's own key handlers leave Return to the focused widget.
    fn return_is_left_alone(panel: &gtk::Window) -> bool {
        let controllers = panel.observe_controllers();
        (0..controllers.n_items())
            .filter_map(|i| controllers.item(i))
            .filter_map(|c| c.downcast::<gtk::EventControllerKey>().ok())
            .all(|keys| {
                !keys.emit_by_name::<bool>(
                    "key-pressed",
                    &[
                        &gtk::glib::translate::IntoGlib::into_glib(gtk::gdk::Key::Return),
                        &0u32,
                        &gtk::gdk::ModifierType::empty(),
                    ],
                )
            })
    }

    /// Opens a panel, closes it by its Cancel button (or `close`) and checks
    /// that nothing of it is left.
    fn assert_freed(name: &str, open: impl FnOnce()) {
        let panels = || {
            gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .filter(|w| w.transient_for().is_some())
                .collect::<Vec<_>>()
        };
        open();
        drain();
        let panel = panels().pop().unwrap_or_else(|| panic!("{name}: no panel"));
        assert!(panel.is_visible(), "{name}: closed early");
        let mut widgets = Vec::new();
        tree(panel.upcast_ref(), &mut widgets);
        let cancel = widgets
            .iter()
            .filter_map(|w| w.downcast_ref::<gtk::Button>())
            .find(|b| b.label().as_deref() == Some("Cancel"))
            .cloned();
        if name == "password" {
            let cancel = cancel.as_ref().expect("Cancel");
            cancel.grab_focus();
            assert!(return_is_left_alone(&panel), "Return was taken from Cancel");
            assert!(panel.is_visible(), "Return on Cancel submitted");
        }
        let weak: Vec<_> = widgets.iter().map(|w| w.downgrade()).collect();
        match &cancel {
            Some(cancel) => cancel.emit_clicked(),
            None => panel.close(),
        }
        drop((cancel, widgets, panel));
        drain();
        assert!(panels().is_empty(), "{name}: still open");
        let alive: Vec<_> = weak
            .iter()
            .filter_map(|w| w.upgrade())
            .map(|w| w.type_().name().to_string())
            .collect();
        assert!(alive.is_empty(), "{name}: leaked {alive:?}");
    }

    /// Needs a display, so run it in a nested headless compositor with a
    /// temporary HOME: `cargo test --features gui -- --ignored closed_panels`.
    #[test]
    #[ignore = "needs a display"]
    fn closed_panels_are_freed() {
        use std::cell::RefCell;
        use std::rc::Rc;

        use crate::action::{Action, ActionForm, ActionFormCommand, ActionFormField, ActionKind};

        gtk::init().expect("a display");
        let app = gtk::Application::builder()
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(gtk::gio::Cancellable::NONE).expect("register");
        let parent = gtk::ApplicationWindow::builder().application(&app).build();
        parent.present();

        assert_freed("confirmation", || {
            crate::ui::show_confirmation_panel(&parent, "Sure?", "Really", "Do it", || {});
        });
        assert_freed("password", || {
            crate::ui::show_wifi_password_panel(&parent, "Cafe", |_| {});
        });
        assert_freed("snippet", || {
            let dir = tempfile::tempdir().expect("dir");
            let app = crate::app::tests::test_app(dir.path().into(), Default::default());
            crate::ui::panels::show_snippet_editor_panel(
                &parent,
                &Rc::new(RefCell::new(app)),
                None,
                "",
                "",
                "",
                || {},
            );
        });
        assert_freed("alias", || {
            let dir = tempfile::tempdir().expect("dir");
            let app = crate::app::tests::test_app(dir.path().into(), Default::default());
            crate::ui::panels::show_alias_panel(
                &parent,
                &Rc::new(RefCell::new(app)),
                &Action::new("Command", "x", ActionKind::None, 0),
            );
        });
        assert_freed("form", || {
            let field = |name: &str, kind| ActionFormField {
                name: name.to_string(),
                kind,
                required: false,
                default: String::new(),
                options: vec!["a".to_string()],
                current_value: String::new(),
                percent_encoded: false,
            };
            use crate::action::CommandArgumentKind as Kind;
            let form = ActionForm {
                name: "Form".to_string(),
                fields: vec![
                    field("text", Kind::Text),
                    field("flag", Kind::Bool),
                    field("choice", Kind::Enum),
                ],
                command: ActionFormCommand::Shell("true".to_string()),
                env: Default::default(),
                preferences: Default::default(),
                current_args: Default::default(),
                partial_query: String::new(),
                capabilities: Default::default(),
                risk: crate::action::ActionRisk::Shell,
            };
            let action = Action::new("Command", "x", ActionKind::Form(form), 0);
            crate::ui::forms::show_form_panel(&parent, action, |_, _| {});
        });
        assert_freed("extension", || {
            crate::ui::show_extension_detail_panel(
                &parent,
                &crate::app::ExtensionDetail {
                    id: "x".to_string(),
                    name: "X".to_string(),
                    version: "1".to_string(),
                    manifest: Vec::new(),
                    items: Vec::new(),
                },
            );
        });
    }
}

use crate::services::clipboard_store::ClipboardSummary;
use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, DropDown, Label, ListBox, Orientation, StringList};

#[derive(Clone)]
pub struct ClipboardHistoryView {
    pub root: GtkBox,
    pub list: ListBox,
    pub filter: DropDown,
    pub detail_title: Label,
    pub detail_preview: Label,
    pub detail_image: gtk::Picture,
    pub detail_kind: Label,
    pub detail_size: Label,
    pub detail_mime: Label,
    pub copy: Button,
    /// The kind filter, shown in the launcher header (direction C).
    pub header_tools: GtkBox,
    empty: GtkBox,
    /// The history has entries, but none of the kind the filter shows.
    nothing_of_kind: GtkBox,
}

pub fn clipboard_history_view(items: &[ClipboardSummary]) -> ClipboardHistoryView {
    let root = GtkBox::new(Orientation::Horizontal, 0);
    root.set_vexpand(true);

    // ── Left panel: list (280px, wide enough for a readable first line) ─────────────────────────────────
    let left_panel = GtkBox::new(Orientation::Vertical, 0);
    left_panel.set_width_request(280);

    // filter bar at top
    let filters = StringList::new(&["All", "Text", "URL", "Command", "Code", "Image"]);
    let filter = DropDown::new(Some(filters), gtk::Expression::NONE);
    filter.set_selected(0);
    // A 12px control chip (CSS: .clipboard-filter), not a heading.
    filter.add_css_class("clipboard-filter");
    filter.set_valign(gtk::Align::Center);
    let header_tools = GtkBox::new(Orientation::Horizontal, 0);
    header_tools.append(&filter);

    let list = ListBox::new();
    list.add_css_class("results-list");
    list.set_vexpand(true);
    list.set_activate_on_single_click(false);
    set_clipboard_history_items(&list, items);

    let left_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .child(&list)
        .build();
    left_panel.append(&left_scroll);

    // ── Right panel: preview ──────────────────────────────────────────────────
    // Direction C: the preview is the one fill step beside the list, no
    // separator lines.
    let right_panel = GtkBox::new(Orientation::Vertical, 0);
    right_panel.add_css_class("preview-pane");
    right_panel.set_hexpand(true);
    right_panel.set_vexpand(true);

    // Meta bar (type badge + char count + time)
    let meta_bar = GtkBox::new(Orientation::Horizontal, 6);
    meta_bar.add_css_class("ai-model-bar");

    let detail_kind = Label::new(Some("Text"));
    detail_kind.add_css_class("preview-kind");
    detail_kind.set_valign(gtk::Align::Center);

    let meta_spacer = GtkBox::new(Orientation::Horizontal, 0);
    meta_spacer.set_hexpand(true);

    let detail_size = Label::new(None);
    detail_size.add_css_class("clipboard-time");
    detail_size.set_valign(gtk::Align::Center);

    let detail_mime = Label::new(None);
    detail_mime.add_css_class("clipboard-time");
    detail_mime.set_valign(gtk::Align::Center);

    // "31 characters, just now": the size and the age read as one line.
    let meta_right = GtkBox::new(Orientation::Horizontal, 0);
    meta_right.append(&detail_size);
    meta_right.append(&detail_mime);
    meta_bar.append(&detail_kind);
    meta_bar.append(&meta_spacer);
    meta_bar.append(&meta_right);
    right_panel.append(&meta_bar);

    // Content area
    let content_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .build();

    // Content area holds either the text label or an image preview.
    let content_box = GtkBox::new(Orientation::Vertical, 0);

    let detail_preview = Label::new(None);
    detail_preview.add_css_class("clipboard-text");
    detail_preview.set_xalign(0.0);
    detail_preview.set_yalign(0.0);
    detail_preview.set_wrap(true);
    // A hash or a minified line has no space to break at.
    detail_preview.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    detail_preview.set_selectable(true);
    detail_preview.set_valign(gtk::Align::Start);
    detail_preview.set_margin_top(10);
    detail_preview.set_margin_bottom(10);
    // The kind above it is padded 16px.
    detail_preview.set_margin_start(16);
    detail_preview.set_margin_end(16);
    content_box.append(&detail_preview);

    // Fills the preview pane width; height follows the image aspect ratio.
    let detail_image = gtk::Picture::new();
    detail_image.set_can_shrink(true);
    detail_image.set_hexpand(true);
    detail_image.set_halign(gtk::Align::Fill);
    detail_image.set_valign(gtk::Align::Start);
    detail_image.add_css_class("clipboard-image");
    detail_image.set_visible(false);
    content_box.append(&detail_image);

    let empty = crate::ui::empty_state::empty_state(
        "edit-paste-symbolic",
        "Nothing copied yet",
        "Copied text and images appear here.",
    );
    empty.set_visible(false);
    content_box.append(&empty);
    let nothing_of_kind = crate::ui::empty_state::empty_state(
        "edit-paste-symbolic",
        "Nothing of this kind",
        "The filter hides the rest of the history.",
    );
    nothing_of_kind.set_visible(false);
    content_box.append(&nothing_of_kind);

    content_scroll.set_child(Some(&content_box));
    right_panel.append(&content_scroll);

    // Invisible compat label for detail_title
    let detail_title = Label::new(None);
    detail_title.set_visible(false);
    right_panel.append(&detail_title);

    // Enter copies (the footer says so); the button is kept for its wiring
    // but not shown (direction C has no button in the preview).
    let copy = Button::with_label("Copy");

    root.append(&left_panel);
    root.append(&right_panel);

    let view = ClipboardHistoryView {
        root,
        list,
        filter,
        detail_title,
        detail_preview,
        detail_image,
        detail_kind,
        detail_size,
        detail_mime,
        copy,
        header_tools,
        empty,
        nothing_of_kind,
    };
    set_clipboard_detail(&view, items.first());
    view
}

pub fn set_clipboard_history_items(list: &ListBox, items: &[ClipboardSummary]) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    for item in items {
        list.append(&clipboard_row(item));
    }
    crate::ui::set_footer_context(
        crate::ui::LauncherView::Clipboard,
        &entries_text(items.len()),
    );

    if let Some(row) = list.row_at_index(0) {
        list.select_row(Some(&row));
    }
}

thread_local! {
    /// Image the detail pane is waiting for, so a slow decode of an entry that
    /// is no longer selected cannot overwrite the current one.
    static PREVIEW_PATH: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

pub fn set_clipboard_detail(view: &ClipboardHistoryView, item: Option<&ClipboardSummary>) {
    PREVIEW_PATH.with(|current| *current.borrow_mut() = None);
    let Some(item) = item else {
        // An empty history is a state to explain, not a selection: no
        // selectable text, no kind badge, nothing to copy.
        view.detail_preview.set_visible(false);
        view.detail_image.set_visible(false);
        let filtered = view.filter.selected() != 0;
        view.empty.set_visible(!filtered);
        view.nothing_of_kind.set_visible(filtered);
        view.detail_kind.set_visible(false);
        view.detail_size.set_text("");
        view.detail_mime.set_text("");
        view.copy.set_visible(false);
        return;
    };

    view.empty.set_visible(false);
    view.nothing_of_kind.set_visible(false);
    view.detail_preview.set_selectable(true);
    view.detail_kind.set_visible(true);
    view.copy.set_sensitive(true);
    view.detail_kind.set_text(item.kind.label());
    if let Some(ts) = item.timestamp {
        view.detail_mime
            .set_text(&format!(", {}", crate::config::format_time_ago(ts)));
    } else {
        view.detail_mime.set_text("");
    }

    // Image entry → show the picture; otherwise the text label. Only a
    // validated cache path is ever loaded (M-15).
    if let Some(path) = crate::services::clipboard_store::validated_clipboard_image(&item.value) {
        view.detail_preview.set_visible(false);
        view.detail_image.set_visible(true);
        // Decoded off the main thread; clear the old picture meanwhile and drop
        // the result if the selection moved on before it arrived.
        view.detail_image.set_paintable(gtk::gdk::Paintable::NONE);
        view.detail_size.set_text("loading");
        PREVIEW_PATH.with(|current| *current.borrow_mut() = Some(path.clone()));
        let image = view.detail_image.clone();
        let size = view.detail_size.clone();
        let wanted = path.clone();
        crate::ui::thumbnails::load_file_async(
            path,
            crate::ui::thumbnails::MAX_CLIPBOARD_IMAGE_BYTES,
            true,
            move |loaded| {
                let still_selected = PREVIEW_PATH
                    .with(|current| current.borrow().as_deref() == Some(wanted.as_path()));
                if !still_selected {
                    return;
                }
                match loaded {
                    Some(loaded) => {
                        image.set_paintable(Some(&loaded.texture));
                        size.set_text(&format!(
                            "{}×{}",
                            loaded.source_size.0, loaded.source_size.1
                        ));
                    }
                    None => size.set_text("missing"),
                }
            },
        );
        return;
    }

    view.detail_preview.set_visible(true);
    view.detail_image.set_visible(false);
    view.detail_preview
        .set_text(&clipboard_detail_text(&item.value));
    // Character count (matches the mockup's "N ch"), not raw byte size.
    view.detail_size
        .set_text(&character_count_text(item.value.chars().count()));

    // Code/URL → monospace style
    let is_code = matches!(
        item.kind,
        crate::services::clipboard_store::ClipboardKind::Code
            | crate::services::clipboard_store::ClipboardKind::Command
    );
    if is_code {
        view.detail_preview.add_css_class("code");
    } else {
        view.detail_preview.remove_css_class("code");
    }
}

fn clipboard_row(item: &ClipboardSummary) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("result-row");

    let layout = GtkBox::new(Orientation::Horizontal, 12);
    layout.set_margin_start(crate::ui::GUTTER);
    layout.set_margin_end(crate::ui::GUTTER);
    layout.set_valign(gtk::Align::Center);

    // The kind's glyph on the shared 32px tile.
    let icon = crate::ui::widgets::row_icon(item.kind.icon_name(), item.kind.label(), 32);

    let text = GtkBox::new(Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);

    // First line of preview (truncated)
    let first_line = item.preview.lines().next().unwrap_or(&item.preview);
    let title = Label::new(Some(first_line));
    let is_code = matches!(
        item.kind,
        crate::services::clipboard_store::ClipboardKind::Code
            | crate::services::clipboard_store::ClipboardKind::Command
    );
    if is_code {
        title.add_css_class("clipboard-text");
        title.add_css_class("code");
    } else {
        title.add_css_class("clipboard-text");
    }
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_xalign(0.0);
    title.set_hexpand(true);
    text.append(&title);

    // "Text, just now": the kind and the age.
    let ago = item.timestamp.map(crate::config::format_time_ago);
    let sub = Label::new(Some(&row_subtitle(item.kind.label(), ago.as_deref())));
    sub.add_css_class("result-subtitle");
    sub.set_xalign(0.0);
    text.append(&sub);

    layout.append(&icon);
    layout.append(&text);
    row.set_child(Some(&layout));
    row
}

/// A row's second line: "Text, just now", or the kind alone.
fn row_subtitle(kind: &str, ago: Option<&str>) -> String {
    match ago {
        Some(ago) if !ago.is_empty() => format!("{kind}, {ago}"),
        _ => kind.to_string(),
    }
}

/// "1 character", "31 characters".
/// The footer's count of the entries in the list: "1 entry", "2 entries".
fn entries_text(count: usize) -> String {
    match count {
        1 => "1 entry".to_string(),
        n => format!("{n} entries"),
    }
}

fn character_count_text(count: usize) -> String {
    if count == 1 {
        "1 character".to_string()
    } else {
        format!("{count} characters")
    }
}

fn clipboard_detail_text(value: &str) -> String {
    const MAX_DETAIL_CHARS: usize = 1400;
    if value.chars().count() <= MAX_DETAIL_CHARS {
        return value.to_string();
    }

    let mut detail = value.chars().take(MAX_DETAIL_CHARS).collect::<String>();
    detail.push_str("\n...");
    detail
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_names_its_kind_and_age() {
        assert_eq!(row_subtitle("Text", Some("just now")), "Text, just now");
        assert_eq!(row_subtitle("Code", None), "Code");
    }

    #[test]
    fn the_footer_counts_entries() {
        assert_eq!(entries_text(1), "1 entry");
        assert_eq!(entries_text(2), "2 entries");
        assert_eq!(entries_text(0), "0 entries");
    }

    #[test]
    fn the_size_counts_characters() {
        assert_eq!(character_count_text(1), "1 character");
        assert_eq!(character_count_text(31), "31 characters");
    }
}

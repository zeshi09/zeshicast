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
    empty: GtkBox,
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
    filter.set_halign(gtk::Align::Start);
    filter.set_margin_top(8);
    filter.set_margin_bottom(6);
    filter.set_margin_start(14);
    filter.set_margin_end(14);
    left_panel.append(&filter);

    // separator
    let sep = gtk::Separator::new(Orientation::Horizontal);
    left_panel.append(&sep);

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
    let right_panel = GtkBox::new(Orientation::Vertical, 0);
    right_panel.set_hexpand(true);
    right_panel.set_vexpand(true);

    // Meta bar (type badge + char count + time)
    let meta_bar = GtkBox::new(Orientation::Horizontal, 6);
    meta_bar.add_css_class("ai-model-bar");

    let detail_kind = Label::new(Some("Text"));
    // Data is neutral: the kind chip carries no accent (CSS: .kind-chip).
    detail_kind.add_css_class("ai-model-btn");
    detail_kind.add_css_class("kind-chip");
    detail_kind.set_valign(gtk::Align::Center);

    let meta_spacer = GtkBox::new(Orientation::Horizontal, 0);
    meta_spacer.set_hexpand(true);

    let detail_size = Label::new(None);
    detail_size.add_css_class("clipboard-time");
    detail_size.set_valign(gtk::Align::Center);

    let detail_mime = Label::new(None);
    detail_mime.add_css_class("clipboard-time");
    detail_mime.set_valign(gtk::Align::Center);

    meta_bar.append(&detail_kind);
    meta_bar.append(&meta_spacer);
    meta_bar.append(&detail_size);
    meta_bar.append(&detail_mime);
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
    detail_preview.set_selectable(true);
    detail_preview.set_valign(gtk::Align::Start);
    detail_preview.set_margin_top(10);
    detail_preview.set_margin_bottom(10);
    detail_preview.set_margin_start(12);
    detail_preview.set_margin_end(12);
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

    content_scroll.set_child(Some(&content_box));
    right_panel.append(&content_scroll);

    // Invisible compat label for detail_title
    let detail_title = Label::new(None);
    detail_title.set_visible(false);
    right_panel.append(&detail_title);

    // Copy button: Enter already copies, so this is a small right-aligned
    // widget button rather than a full-width bar.
    let copy_row = GtkBox::new(Orientation::Horizontal, 0);
    copy_row.add_css_class("ai-input-row");

    let copy = Button::with_label("Copy");
    copy.add_css_class("widget-btn");
    copy.set_halign(gtk::Align::End);
    copy.set_hexpand(true);
    copy_row.append(&copy);
    right_panel.append(&copy_row);

    // Vertical separator between panels
    let vsep = gtk::Separator::new(Orientation::Vertical);
    root.append(&left_panel);
    root.append(&vsep);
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
        empty,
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
        view.empty.set_visible(true);
        view.detail_kind.set_visible(false);
        view.detail_size.set_text("");
        view.detail_mime.set_text("");
        view.copy.set_visible(false);
        return;
    };

    view.empty.set_visible(false);
    view.detail_preview.set_selectable(true);
    view.detail_kind.set_visible(true);
    view.copy.set_visible(true);
    view.copy.set_sensitive(true);
    view.detail_kind.set_text(item.kind.label());
    if let Some(ts) = item.timestamp {
        view.detail_mime
            .set_text(&crate::config::format_time_ago(ts));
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
        .set_text(&format!("{} ch", item.value.chars().count()));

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
    layout.set_margin_start(14);
    layout.set_margin_end(14);
    layout.set_valign(gtk::Align::Center);

    // Type icon (16×16; image entries use the generic image icon).
    let icon = gtk::Image::from_icon_name(item.kind.icon_name());
    icon.set_pixel_size(16);
    icon.add_css_class("result-icon");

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

    // Timestamp
    if let Some(ts) = item.timestamp {
        let ago = Label::new(Some(&crate::config::format_time_ago(ts)));
        ago.add_css_class("clipboard-time");
        ago.set_xalign(0.0);
        text.append(&ago);
    }

    layout.append(&crate::ui::icon_slot(&icon));
    layout.append(&text);
    row.set_child(Some(&layout));
    row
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

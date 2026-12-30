pub(crate) const PREFERENCE_DEFAULTS: &[(&str, &str)] = &[
    ("ui_font_family", "Outfit, Inter, Noto Sans, sans-serif"),
    ("ui_font_size", "15"),
    ("ui_density", "comfortable"),
    ("ui_theme", "system"),
    ("ui_renderer", "cairo"),
    ("show_status_strip", "true"),
    ("ui_hints", "true"),
    (
        "status_items",
        "clock,date,network,battery,audio,media,layout",
    ),
    ("dashboard_enabled", "true"),
    ("dashboard_poll_interval_ms", "1000"),
    ("network_enabled", "true"),
    ("media_enabled", "true"),
    ("bluetooth_enabled", "true"),
    ("gpu_nvidia_smi", "false"),
    ("notifications_enabled", "true"),
    ("notifications_history_enabled", "true"),
    ("clipboard_history_enabled", "true"),
    ("clipboard_private_mode", "false"),
    ("clipboard_retention", "100"),
    ("clipboard_capture_images", "true"),
    ("clipboard_enter_action", "paste"),
    (
        "clipboard_ignore_apps",
        crate::services::clipboard_formats::DEFAULT_IGNORED_APPS,
    ),
    ("export_include_secrets", "false"),
    ("ai_enabled", "true"),
    ("ai_provider", "ollama"),
    ("ollama_endpoint", "http://localhost:11434"),
    ("ollama_model", "llama3.2:3b"),
    ("ai_endpoint", "https://api.openai.com/v1"),
    ("ai_model", "gpt-4o-mini"),
    ("ai_api_key", ""),
    ("translate_endpoint", "http://localhost:5000"),
    ("translate_api_key", ""),
    ("translate_target", "en"),
    ("script_dirs", "~/.config/zeshicast/scripts"),
    ("files_in_root", "true"),
    ("files_exclude", ""),
];

pub(crate) struct PrefSection {
    pub(crate) name: &'static str,
    pub(crate) keys: &'static [(&'static str, &'static str)],
}

pub(crate) const PREFERENCE_SECTIONS: &[PrefSection] = &[
    PrefSection {
        name: "General",
        keys: &[
            ("show_status_strip", "Status strip"),
            ("ui_hints", "Tips under the search"),
            ("status_items", "Status items"),
            ("dashboard_enabled", "Dashboard"),
            ("dashboard_poll_interval_ms", "Refresh interval"),
            (
                "clipboard_enter_action",
                "Enter on clipboard, snippet and emoji results",
            ),
        ],
    },
    PrefSection {
        name: "Appearance",
        keys: &[
            ("ui_font_family", "Font family"),
            ("ui_font_size", "Font size"),
            ("ui_density", "Row density"),
            ("ui_theme", "Theme"),
            ("ui_renderer", "Renderer (after restart)"),
        ],
    },
    PrefSection {
        name: "Keyboard",
        keys: &[],
    },
    PrefSection {
        name: "Features",
        keys: &[
            ("network_enabled", "Network"),
            ("media_enabled", "Media"),
            ("bluetooth_enabled", "Bluetooth"),
            ("gpu_nvidia_smi", "NVIDIA GPU load (runs nvidia-smi)"),
            ("notifications_enabled", "Notifications"),
            ("script_dirs", "Script directories"),
            ("translate_endpoint", "Translate endpoint"),
            ("translate_api_key", "Translate API key"),
            ("translate_target", "Translate target language"),
        ],
    },
    PrefSection {
        name: "AI",
        keys: &[
            ("ai_enabled", "AI features"),
            ("ai_provider", "AI provider"),
            ("ollama_endpoint", "Ollama endpoint"),
            ("ollama_model", "Ollama model"),
            ("ai_endpoint", "AI/OpenAI endpoint"),
            ("ai_model", "AI model"),
            ("ai_api_key", "AI API key"),
        ],
    },
    PrefSection {
        name: "Privacy",
        keys: &[
            ("clipboard_history_enabled", "Clipboard history"),
            (
                "clipboard_private_mode",
                "Private mode (no clipboard, no notification text)",
            ),
            ("clipboard_retention", "Clipboard retention"),
            ("clipboard_capture_images", "Clipboard images"),
            ("clipboard_ignore_apps", "Never record copies from"),
            ("notifications_history_enabled", "Notification history"),
            ("files_in_root", "Files in root search"),
            ("files_exclude", "Exclude from file search"),
            ("export_include_secrets", "Export secrets"),
        ],
    },
    PrefSection {
        name: "About",
        keys: &[],
    },
];

use crate::ui::a11y::{Urgency, announce};
use gtk::prelude::*;
use gtk::{Box as GtkBox, Entry, Label, Orientation, Stack};
use std::collections::HashMap;

/// The settings sidebar's width in px (≈170, R7.8); style.css matches it.
const SIDEBAR_WIDTH: i32 = 216;

#[derive(Clone)]
pub struct PreferencesView {
    pub root: GtkBox,
    pub fields: Vec<(String, Entry)>,
}

/// A linked segmented toggle (radio) for a fixed set of `(value, label)`
/// choices, writing the chosen value into the bound preference `entry`.
fn segmented_choice(options: &[(&str, &str)], current: &str, entry: &Entry) -> GtkBox {
    // A group, so its buttons are read under the setting's name.
    let btn_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    btn_box.add_css_class("linked");
    btn_box.set_valign(gtk::Align::Center);

    let has_match = options.iter().any(|(value, _)| *value == current);
    let mut anchor: Option<gtk::ToggleButton> = None;

    for (i, (value, label)) in options.iter().enumerate() {
        let btn = gtk::ToggleButton::with_label(label);
        match &anchor {
            Some(group) => btn.set_group(Some(group)),
            None => anchor = Some(btn.clone()),
        }
        let entry_c = entry.clone();
        let value_owned = value.to_string();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                entry_c.set_text(&value_owned);
            }
        });
        // Activate the matching option (or the first when the stored value is
        // unknown). Done after wiring so the entry reflects the selection.
        btn.set_active(*value == current || (!has_match && i == 0));
        btn_box.append(&btn);
    }

    btn_box
}

/// Render one preference key as a field row bound to an auto-saving entry.
/// Boolean defaults get a switch; known enum/numeric keys get specialized
/// widgets; everything else is a text entry. Shared by the generic sections
/// and special sections (Privacy) that also carry dynamic keys.
fn preference_field_row(
    key: &str,
    description: &str,
    current: &HashMap<String, String>,
    fields_box: &GtkBox,
    fields: &mut Vec<(String, Entry)>,
) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 10);
    row.add_css_class("pref-field-row");

    let label = Label::new(Some(description));
    label.add_css_class("pref-field-label");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    label.set_valign(gtk::Align::Center);
    // A unit or a hint goes under the name ("Milliseconds"), not in it.
    if let Some(note) = field_note(key) {
        let text = GtkBox::new(Orientation::Vertical, 2);
        text.set_valign(gtk::Align::Center);
        text.append(&label);
        let note_label = Label::new(Some(note));
        note_label.add_css_class("pref-field-note");
        note_label.set_xalign(0.0);
        text.append(&note_label);
        label
            .bind_property("hexpand", &text, "hexpand")
            .sync_create()
            .build();
        row.append(&text);
    } else {
        row.append(&label);
    }

    let default_val = PREFERENCE_DEFAULTS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
        .unwrap_or("");
    let effective_val = current.get(key).map(String::as_str).unwrap_or(default_val);

    // A preference is boolean when its default is true/false.
    let is_bool = matches!(default_val, "true" | "false");
    let is_numeric = key.contains("_ms") || key.contains("_size");

    let entry = Entry::new();
    entry.add_css_class("pref-entry");
    if pref_value_is_code(key) {
        entry.add_css_class("mono");
    }
    entry.set_width_chars(if is_bool { 0 } else { 14 });
    entry.set_valign(gtk::Align::Center);
    entry.set_text(effective_val);
    entry.set_placeholder_text(Some(default_val));

    let control: gtk::Widget = if is_bool {
        let current_val = effective_val;
        let sw = gtk::Switch::new();
        sw.set_active(current_val != "false");
        sw.set_valign(gtk::Align::Center);
        let entry_c = entry.clone();
        sw.connect_active_notify(move |sw| {
            entry_c.set_text(if sw.is_active() { "true" } else { "false" });
        });
        sw.upcast()
    } else if key == "ui_font_size" {
        let scale = gtk::Scale::with_range(Orientation::Horizontal, 12.0, 22.0, 1.0);
        scale.set_hexpand(true);
        scale.set_draw_value(true);
        scale.set_value_pos(gtk::PositionType::Right);
        scale.set_value(effective_val.parse::<f64>().unwrap_or(15.0));
        scale.set_valign(gtk::Align::Center);
        let entry_c = entry.clone();
        scale.connect_value_changed(move |s| {
            entry_c.set_text(&format!("{}", s.value() as u32));
        });
        scale.upcast()
    } else if key == "ui_density" {
        segmented_choice(
            &[("compact", "Compact"), ("comfortable", "Comfortable")],
            effective_val,
            &entry,
        )
        .upcast()
    } else if key == "ui_theme" {
        segmented_choice(
            &[("system", "System"), ("dark", "Dark"), ("light", "Light")],
            effective_val,
            &entry,
        )
        .upcast()
    } else if key == "ui_renderer" {
        segmented_choice(&[("cairo", "Cairo"), ("gl", "GL")], effective_val, &entry).upcast()
    } else if key == "clipboard_enter_action" {
        segmented_choice(
            &[("paste", "Paste"), ("copy", "Copy")],
            effective_val,
            &entry,
        )
        .upcast()
    } else if key == "ai_provider" {
        segmented_choice(
            &[("ollama", "Ollama"), ("openai", "OpenAI")],
            effective_val,
            &entry,
        )
        .upcast()
    } else if key == "dashboard_poll_interval_ms" {
        let value = effective_val.parse::<i32>().unwrap_or(1000);
        stepper(description, value, (500, 5000), 100, &entry).upcast()
    } else if is_numeric {
        entry.set_input_purpose(gtk::InputPurpose::Digits);
        entry.clone().upcast()
    } else {
        // Text values (lists, endpoints…) get a wide field of one fixed
        // width, so the fields line up down the page (direction C); a longer
        // value scrolls inside it.
        entry.set_hexpand(false);
        entry.set_width_chars(0);
        entry.set_size_request(TEXT_FIELD_WIDTH, -1);
        // Mask secrets.
        if key.ends_with("_api_key") {
            entry.set_visibility(false);
            entry.set_input_purpose(gtk::InputPurpose::Password);
        }
        entry.clone().upcast()
    };
    row.append(&control);
    crate::ui::a11y::labelled_by(&control, &label);

    fields.push((key.to_string(), entry));
    fields_box.append(&row);
    row
}

/// The width of a text setting's field (px).
const TEXT_FIELD_WIDTH: i32 = 380;

/// "− 1000 +": a number between `bounds`, stepped by `step`, mirrored into
/// the setting's `entry` (which the auto-save watches).
fn stepper(name: &str, value: i32, bounds: (i32, i32), step: i32, entry: &Entry) -> GtkBox {
    let (min, max) = bounds;
    let current = std::rc::Rc::new(std::cell::Cell::new(value.clamp(min, max)));
    let stepper = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    stepper.add_css_class("pref-stepper");
    stepper.set_valign(gtk::Align::Center);
    let minus = gtk::Button::with_label("−");
    let shown = Label::new(Some(&current.get().to_string()));
    let plus = gtk::Button::with_label("+");
    minus.set_tooltip_text(Some("Decrease"));
    plus.set_tooltip_text(Some("Increase"));
    // "−" alone is read as a dash, or not at all.
    let name = name.to_lowercase();
    crate::ui::a11y::name(&minus, &format!("Decrease {name}"), None);
    crate::ui::a11y::name(&plus, &format!("Increase {name}"), None);
    for button in [&minus, &plus] {
        button.add_css_class("pref-stepper-button");
    }
    shown.add_css_class("pref-stepper-value");
    shown.set_width_chars(5);
    let set_bounds = {
        let (minus, plus) = (minus.clone(), plus.clone());
        move |value: i32| {
            // An insensitive button drops the focus: hand it over first.
            if value <= min && minus.has_focus() {
                plus.set_sensitive(true);
                plus.grab_focus();
            } else if value >= max && plus.has_focus() {
                minus.set_sensitive(true);
                minus.grab_focus();
            }
            minus.set_sensitive(value > min);
            plus.set_sensitive(value < max);
        }
    };
    set_bounds(current.get());
    for (button, delta) in [(&minus, -step), (&plus, step)] {
        let current = current.clone();
        let shown = shown.clone();
        let entry = entry.clone();
        let set_bounds = set_bounds.clone();
        button.connect_clicked(move |_| {
            let value = step_value(current.get(), delta, bounds);
            current.set(value);
            shown.set_text(&value.to_string());
            entry.set_text(&value.to_string());
            set_bounds(value);
            announce(&value.to_string(), Urgency::Polite);
        });
    }
    stepper.append(&minus);
    stepper.append(&shown);
    stepper.append(&plus);
    stepper
}

/// One step of a [`stepper`], kept within its bounds.
fn step_value(value: i32, delta: i32, (min, max): (i32, i32)) -> i32 {
    value.saturating_add(delta).clamp(min, max)
}

/// The line under a setting's name, when it has a unit or a hint.
fn field_note(key: &str) -> Option<&'static str> {
    match key {
        "dashboard_poll_interval_ms" => Some("Milliseconds"),
        _ => None,
    }
}

/// Whether a setting holds code, a path, a URL or an identifier (set in the
/// monospace face); prose-like and numeric values stay in the body face.
fn pref_value_is_code(key: &str) -> bool {
    key.ends_with("_endpoint")
        || key.ends_with("_model")
        || key.ends_with("_api_key")
        || matches!(
            key,
            "script_dirs" | "files_exclude" | "clipboard_ignore_apps" | "status_items"
        )
}

/// Whether a settings row matches the search (Q3.3): every word of `query`
/// appears, case-insensitively, in the section name or the row's text. An
/// empty query matches everything.
pub(crate) fn settings_row_matches(query: &str, section: &str, text: &str) -> bool {
    let haystack = format!("{section} {text}").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

/// Search text of a preference field: its label, its key, and the key with
/// underscores as spaces (`clipboard_enter_action` → "clipboard enter action").
fn field_search_text(key: &str, description: &str) -> String {
    format!("{description} {key} {}", key.replace('_', " "))
}

/// One section's sidebar row and its searchable rows.
struct SearchableSection {
    name: &'static str,
    sidebar_row: gtk::ListBoxRow,
    rows: Vec<(gtk::Widget, String)>,
}

/// Stack page shown when no setting matches the search.
const NO_MATCH_PAGE: &str = "no-match";

/// Show only matching rows and sections, open the first matching section,
/// or explain that nothing matched. An empty query restores everything.
fn filter_settings(
    query: &str,
    sections: &[SearchableSection],
    sidebar: &gtk::ListBox,
    stack: &Stack,
    no_match: &Label,
) {
    let mut first_match: Option<&SearchableSection> = None;
    for section in sections {
        let mut any = false;
        for (row, text) in &section.rows {
            let matches = settings_row_matches(query, section.name, text);
            row.set_visible(matches);
            any |= matches;
        }
        // Sections without rows (none today) stay listed for an empty query.
        let shown = any || query.trim().is_empty();
        section.sidebar_row.set_visible(shown);
        if shown && first_match.is_none() {
            first_match = Some(section);
        }
    }

    match first_match {
        Some(section) => {
            if query.trim().is_empty() {
                // Back to the section the user had selected.
                let selected = sidebar
                    .selected_row()
                    .and_then(|row| usize::try_from(row.index()).ok())
                    .and_then(|index| sections.get(index))
                    .unwrap_or(section);
                stack.set_visible_child_name(selected.name);
            } else {
                sidebar.select_row(Some(&section.sidebar_row));
                stack.set_visible_child_name(section.name);
            }
        }
        None => {
            no_match.set_text(&format!(
                "No preference matches “{}”. Try a shorter word, or a key such as clipboard_retention.",
                query.trim()
            ));
            stack.set_visible_child_name(NO_MATCH_PAGE);
        }
    }
}

/// A section's widgets and the text a search matches each one against.
type SearchRows = Vec<(gtk::Widget, String)>;

/// The About section: version, OS and architecture.
fn append_about(fields_box: &GtkBox, rows: &mut SearchRows) {
    let about_text = format!(
        "zeshicast  v{}\nRaycast-inspired launcher for Wayland / Niri\n\nBuilt with Rust + GTK4\nOS: {}\nArch: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::var("PRETTY_NAME")
            .or_else(|_| std::fs::read_to_string("/etc/os-release")
                .ok()
                .and_then(|s| s
                    .lines()
                    .find(|l| l.starts_with("PRETTY_NAME"))
                    .and_then(|l| l.split('=').nth(1))
                    .map(|v| v.trim_matches('"').to_string()))
                .ok_or(std::env::VarError::NotPresent))
            .unwrap_or_else(|_| "Linux".to_string()),
        std::env::consts::ARCH,
    );
    let lbl = Label::new(Some(&about_text));
    lbl.add_css_class("meta-text");
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    lbl.set_selectable(true);
    lbl.set_margin_start(crate::ui::GUTTER);
    lbl.set_margin_top(14);
    fields_box.append(&lbl);
    rows.push((lbl.upcast(), format!("about version {about_text}")));
}

/// The Keyboard section.
fn append_keyboard_cheat_sheet(fields_box: &GtkBox, rows: &mut SearchRows) {
    // R2.14: generated from the shortcut table, not written by hand.
    for (key, desc) in crate::ui::shortcuts::cheat_sheet() {
        let row = GtkBox::new(Orientation::Horizontal, 10);
        row.add_css_class("pref-field-row");
        let lbl = Label::new(Some(desc));
        lbl.add_css_class("pref-field-label");
        lbl.set_xalign(0.0);
        lbl.set_hexpand(true);
        row.append(&lbl);
        row.append(&crate::ui::keycaps(key, false));
        fields_box.append(&row);
        rows.push((row.upcast(), format!("{desc} {key} shortcut")));
    }
}

/// The Privacy note on how much clipboard history is kept.
fn retention_note(retention: &str) -> String {
    let preferences = HashMap::from([("clipboard_retention".to_string(), retention.to_string())]);
    let kept = crate::services::clipboard_store::clipboard_retention_value(&preferences);
    let noun = if kept == 1 { "entry" } else { "entries" };
    format!("Keeps up to {kept} clipboard {noun} on this computer")
}

/// The Privacy section's fixed notes; its keys follow as ordinary fields.
/// Returns the retention note, which follows its field.
fn append_privacy_notes(
    fields_box: &GtkBox,
    rows: &mut SearchRows,
    current: &HashMap<String, String>,
) -> Option<Label> {
    let retention = retention_note(
        current
            .get("clipboard_retention")
            .map_or("", String::as_str),
    );
    let mut retention_label = None;
    let privacy_rows = [
        ("Clipboard history", retention.as_str()),
        (
            "Usage frequency",
            "Tracks launch frequency for frecency scoring",
        ),
        ("No telemetry", "Zero data sent to remote servers"),
        ("Config location", "~/.config/zeshicast/"),
    ];
    for (name, detail) in privacy_rows {
        let row = GtkBox::new(Orientation::Horizontal, 10);
        row.add_css_class("pref-field-row");
        let text = GtkBox::new(Orientation::Vertical, 2);
        text.set_hexpand(true);
        let name_lbl = Label::new(Some(name));
        name_lbl.add_css_class("pref-field-label");
        name_lbl.set_xalign(0.0);
        let detail_lbl = Label::new(Some(detail));
        detail_lbl.add_css_class("meta-text");
        detail_lbl.set_xalign(0.0);
        if name == "Clipboard history" {
            retention_label = Some(detail_lbl.clone());
        }
        text.append(&name_lbl);
        text.append(&detail_lbl);
        row.append(&text);
        fields_box.append(&row);
        rows.push((row.upcast(), format!("{name} {detail}")));
    }
    retention_label
}

pub fn preferences_view(current: &HashMap<String, String>) -> PreferencesView {
    let outer = super::panel_root(0, 0);
    outer.set_vexpand(true);
    outer.set_hexpand(true);

    // No in-view title/search: the nav header already shows "‹ Preferences",
    // and the design goes straight to the sidebar + content panes.
    // The sidebar and the fields share the window: a plain row, no handle
    // (a Paned always draws its separator line).
    let panes = GtkBox::new(Orientation::Horizontal, 0);
    panes.set_vexpand(true);
    panes.set_hexpand(true);

    let sidebar = super::results_list();
    sidebar.add_css_class("pref-sidebar");
    sidebar.set_vexpand(true);
    sidebar.set_activate_on_single_click(true);

    let content_stack = Stack::new();
    content_stack.set_vexpand(true);
    content_stack.set_hexpand(true);

    let mut fields = Vec::new();
    let mut retention_label = None;
    let mut searchable: Vec<SearchableSection> = Vec::new();

    for section in PREFERENCE_SECTIONS {
        let mut rows: SearchRows = Vec::new();
        let sidebar_row = gtk::ListBoxRow::new();
        sidebar_row.add_css_class("pref-sidebar-row");
        let sidebar_label = Label::new(Some(section.name));
        sidebar_label.add_css_class("pref-sidebar-label");
        sidebar_label.set_xalign(0.0);
        sidebar_label.set_margin_start(crate::ui::GUTTER);
        sidebar_label.set_margin_end(crate::ui::GUTTER);
        sidebar_row.set_child(Some(&sidebar_label));
        sidebar.append(&sidebar_row);

        let fields_box = GtkBox::new(Orientation::Vertical, 6);
        fields_box.add_css_class("pref-content");
        fields_box.set_vexpand(true);
        // The section's name heads its page (direction C).
        let heading = Label::new(Some(section.name));
        heading.add_css_class("pref-section-title");
        heading.set_xalign(0.0);
        fields_box.append(&heading);

        // Special static sections
        match section.name {
            "About" => append_about(&fields_box, &mut rows),
            "Keyboard" => append_keyboard_cheat_sheet(&fields_box, &mut rows),
            "Privacy" => {
                retention_label = append_privacy_notes(&fields_box, &mut rows, current);
                // Dynamic keys of this section (e.g. export_include_secrets)
                // render through the same auto-saving field mechanism as the
                // generic sections so the toggle actually exists in the UI.
                for (key, description) in section.keys {
                    let row =
                        preference_field_row(key, description, current, &fields_box, &mut fields);
                    rows.push((row.upcast(), field_search_text(key, description)));
                }
            }
            _ => {
                for (key, description) in section.keys {
                    let row =
                        preference_field_row(key, description, current, &fields_box, &mut fields);
                    rows.push((row.upcast(), field_search_text(key, description)));
                }
            }
        }

        let content_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .child(&fields_box)
            .build();
        content_scroller.set_vexpand(true);
        content_stack.add_named(&content_scroller, Some(section.name));
        searchable.push(SearchableSection {
            name: section.name,
            sidebar_row,
            rows,
        });
    }

    if let Some(label) = retention_label
        && let Some((_, entry)) = fields.iter().find(|(key, _)| key == "clipboard_retention")
    {
        entry.connect_changed(move |entry| label.set_text(&retention_note(&entry.text())));
    }

    let no_match = Label::new(None);
    no_match.add_css_class("meta-text");
    no_match.set_wrap(true);
    no_match.set_margin_top(24);
    content_stack.add_named(&no_match, Some(NO_MATCH_PAGE));

    let sidebar_scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .child(&sidebar)
        .build();
    sidebar_scroller.add_css_class("pref-sidebar");
    sidebar_scroller.set_vexpand(true);

    let stack_clone = content_stack.clone();
    // Selected, not only activated: the arrows change the page as well.
    sidebar.connect_row_selected(move |_, row| {
        let Some(row) = row else { return };
        let index = row.index() as usize;
        if let Some(section) = PREFERENCE_SECTIONS.get(index) {
            stack_clone.set_visible_child_name(section.name);
        }
    });

    if let Some(row) = sidebar.row_at_index(0) {
        sidebar.select_row(Some(&row));
    }
    if let Some(first) = PREFERENCE_SECTIONS.first() {
        content_stack.set_visible_child_name(first.name);
    }

    // Bare text after the drawn magnifier, like the main search (the theme's
    // search icon drew as "O-" in some icon themes).
    let search = Entry::new();
    search.set_placeholder_text(Some("Search preferences"));
    crate::ui::a11y::name(&search, "Search preferences", None);
    search.set_hexpand(true);
    let search_row = GtkBox::new(Orientation::Horizontal, 0);
    search_row.add_css_class("pref-search");
    search_row.append(&crate::ui::widgets::search_glyph(14));
    search_row.append(&search);
    search.set_width_chars(1);
    let start_pane = GtkBox::new(Orientation::Vertical, 6);
    // R7.8: wide enough for "Search preferences" and every section name. It
    // keeps that width: the search's hexpand used to spread to it, and the
    // sidebar took half the window.
    start_pane.set_size_request(SIDEBAR_WIDTH, -1);
    start_pane.set_hexpand(false);
    start_pane.append(&search_row);
    start_pane.append(&sidebar_scroller);

    {
        let sidebar = sidebar.clone();
        let content_stack = content_stack.clone();
        search.connect_changed(move |search| {
            filter_settings(
                search.text().as_str(),
                &searchable,
                &sidebar,
                &content_stack,
                &no_match,
            );
        });
    }

    panes.append(&start_pane);
    panes.append(&content_stack);
    outer.append(&panes);

    // No Save/Cancel buttons (not in the mockup): changes auto-save, wired in
    // ui/launcher/wire/preferences.rs against each field's `changed` signal.
    PreferencesView {
        root: outer,
        fields,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_retention_note_names_the_real_number() {
        assert_eq!(
            retention_note("250"),
            "Keeps up to 250 clipboard entries on this computer"
        );
        assert!(retention_note("1").contains(" 1 clipboard entry "));
    }

    #[test]
    fn ai_errors_point_at_a_section_that_holds_the_ai_keys() {
        let ai = PREFERENCE_SECTIONS
            .iter()
            .find(|section| section.name == "AI")
            .expect("Preferences → AI");
        for key in ["ai_endpoint", "ai_model", "ollama_model", "ai_provider"] {
            assert!(ai.keys.iter().any(|(listed, _)| *listed == key), "{key}");
        }
    }

    /// `services::notifications` sends people to Preferences → Features.
    #[test]
    fn the_features_section_holds_the_notifications_switch() {
        let features = PREFERENCE_SECTIONS
            .iter()
            .find(|section| section.name == "Features")
            .expect("Preferences → Features");
        assert!(
            features
                .keys
                .iter()
                .any(|(_, label)| *label == "Notifications")
        );
    }

    #[test]
    fn a_step_stays_within_bounds() {
        assert_eq!(step_value(1000, 100, (500, 5000)), 1100);
        assert_eq!(step_value(500, -100, (500, 5000)), 500);
        assert_eq!(step_value(4950, 100, (500, 5000)), 5000);
    }

    #[test]
    fn only_code_like_settings_use_the_mono_face() {
        for key in ["ollama_endpoint", "ai_model", "ai_api_key", "script_dirs"] {
            assert!(pref_value_is_code(key), "{key}");
        }
        for key in ["ui_font_family", "clipboard_retention", "translate_target"] {
            assert!(!pref_value_is_code(key), "{key}");
        }
    }

    #[test]
    fn settings_match_on_label_key_section_and_every_word() {
        let text = field_search_text("clipboard_retention", "Clipboard retention");
        assert!(settings_row_matches("retention", "Privacy", &text));
        assert!(settings_row_matches(
            "CLIPBOARD_RETENTION",
            "Privacy",
            &text
        ));
        // Every word must appear, in any order.
        assert!(settings_row_matches(
            "retention clipboard",
            "Privacy",
            &text
        ));
        assert!(!settings_row_matches("retention ollama", "Privacy", &text));
        // The section name matches all of its rows.
        assert!(settings_row_matches("privacy", "Privacy", "Export secrets"));
        // An empty query matches everything.
        assert!(settings_row_matches("", "General", "anything"));
        assert!(settings_row_matches("   ", "General", "anything"));
    }

    #[test]
    fn every_preference_key_is_findable_by_its_key() {
        for section in PREFERENCE_SECTIONS {
            for (key, description) in section.keys {
                let text = field_search_text(key, description);
                assert!(
                    settings_row_matches(key, section.name, &text),
                    "{key} in {}",
                    section.name
                );
                assert!(
                    settings_row_matches(&key.replace('_', " "), section.name, &text),
                    "{key} by words"
                );
            }
        }
    }

    #[test]
    fn every_listed_preference_has_a_default() {
        for section in PREFERENCE_SECTIONS {
            for (key, _) in section.keys {
                assert!(
                    PREFERENCE_DEFAULTS
                        .iter()
                        .any(|(default, _)| default == key),
                    "{key} has no default"
                );
            }
        }
    }
}

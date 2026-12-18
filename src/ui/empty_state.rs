//! One empty state for every view: icon, title, hint, centred in the space
//! the content would have filled. Replaces rows and controls that looked
//! operable with nothing to operate on.

use gtk::prelude::*;

/// Builds an empty state. `hint` may be empty (no third line).
pub(crate) fn empty_state(icon_name: &str, title: &str, hint: &str) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.add_css_class("empty-state");
    root.set_halign(gtk::Align::Center);
    root.set_valign(gtk::Align::Center);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(32);
    icon.add_css_class("empty-state-icon");
    icon.set_accessible_role(gtk::AccessibleRole::Presentation);
    root.append(&icon);

    let title_label = gtk::Label::new(Some(title));
    title_label.add_css_class("empty-state-title");
    title_label.set_wrap(true);
    title_label.set_justify(gtk::Justification::Center);
    root.append(&title_label);

    if !hint.is_empty() {
        let hint_label = gtk::Label::new(Some(hint));
        hint_label.add_css_class("empty-state-hint");
        hint_label.set_wrap(true);
        hint_label.set_justify(gtk::Justification::Center);
        hint_label.set_max_width_chars(48);
        root.append(&hint_label);
    }

    crate::ui::a11y::name(&root, &accessible_text(title, hint), None);
    root
}

/// What a screen reader announces for the whole block.
fn accessible_text(title: &str, hint: &str) -> String {
    if hint.is_empty() {
        title.to_string()
    } else {
        format!("{title}. {hint}")
    }
}

#[cfg(test)]
mod tests {
    use super::accessible_text;

    #[test]
    fn the_accessible_text_joins_title_and_hint() {
        assert_eq!(
            accessible_text("No player", "Start one"),
            "No player. Start one"
        );
        assert_eq!(accessible_text("No player", ""), "No player");
    }
}

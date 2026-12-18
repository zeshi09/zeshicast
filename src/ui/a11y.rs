//! R3.8: accessible names and state for icon-only controls and cards, and
//! visible text markers for "active" items (colour is never the only cue).

use gtk::prelude::*;

/// The human part of a tooltip that also names a shortcut:
/// `"Show in files  Ctrl+Shift+F"` → `"Show in files"`.
pub(crate) fn label_from_tooltip(tooltip: &str) -> &str {
    tooltip.split("  ").next().unwrap_or(tooltip).trim()
}

/// R3.8: the visible label of an item that carries its state as text, so the
/// active network, model or category is readable without seeing colour.
pub(crate) fn active_label(label: &str, active: bool) -> String {
    if active {
        format!("{label} ✓")
    } else {
        label.to_string()
    }
}

/// The marker [`active_label`] appends.
const ACTIVE_MARK: &str = " ✓";

/// The label of a button without the [`active_label`] marker, so a button can
/// be deactivated without knowing which item it stood for.
pub(crate) fn active_base(label: &str) -> &str {
    label.strip_suffix(ACTIVE_MARK).unwrap_or(label)
}

/// Gives an icon-only (or multi-part) widget its accessible name and, when
/// present, a longer description. Tooltips alone are not read by screen
/// readers on buttons with no text.
pub(crate) fn name<W: IsA<gtk::Accessible>>(widget: &W, label: &str, description: Option<&str>) {
    widget.update_property(&[gtk::accessible::Property::Label(label)]);
    if let Some(description) = description {
        widget.update_property(&[gtk::accessible::Property::Description(description)]);
    }
}

/// R3.8: marks a row/card/toggle as active in the accessibility tree, not
/// only with a CSS class.
pub(crate) fn set_selected<W: IsA<gtk::Accessible>>(widget: &W, selected: bool) {
    widget.update_state(&[gtk::accessible::State::Selected(Some(selected))]);
}

/// R3.8: a button whose active state shows as text (a trailing tick), so the
/// current model or category is readable without seeing colour.
pub(crate) fn set_active_button(button: &gtk::Button, base: &str, active: bool) {
    button.set_label(&active_label(base, active));
    if active {
        button.add_css_class("active");
    } else {
        button.remove_css_class("active");
    }
    set_selected(button, active);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tooltip_with_a_shortcut_gives_the_plain_name() {
        assert_eq!(
            label_from_tooltip("Show in files  Ctrl+Shift+F"),
            "Show in files"
        );
        assert_eq!(label_from_tooltip("Pin / Unpin  Ctrl+P"), "Pin / Unpin");
        assert_eq!(label_from_tooltip("Run  Enter"), "Run");
        assert_eq!(
            label_from_tooltip("Dismiss notification"),
            "Dismiss notification"
        );
    }

    #[test]
    fn the_active_item_carries_a_text_marker() {
        assert_eq!(active_label("zeshi", true), "zeshi ✓");
        assert_eq!(active_label("zeshi", false), "zeshi");
        assert_ne!(
            active_label("Smileys", true),
            active_label("Smileys", false)
        );
        assert_eq!(active_base("zeshi ✓"), "zeshi");
        assert_eq!(active_base("zeshi"), "zeshi");
    }
}

//! R3.8: accessible names and state for icon-only controls and cards, and
//! visible text markers for "active" items (colour is never the only cue).

use gtk::prelude::*;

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
    // GTK names a button after the label inside it, and that wins over the
    // property: "−" would stay a dash.
    widget.reset_relation(gtk::AccessibleRelation::LabelledBy);
    widget.update_property(&[gtk::accessible::Property::Label(label)]);
    if let Some(description) = description {
        widget.update_property(&[gtk::accessible::Property::Description(description)]);
    }
}

/// The visible `label` is the name of `widget`: a control next to its label
/// reads as "Theme, Dark", not as a bare "Dark".
pub(crate) fn labelled_by<W: IsA<gtk::Accessible>>(widget: &W, label: &gtk::Label) {
    widget.update_relation(&[gtk::accessible::Relation::LabelledBy(&[label
        .upcast_ref::<gtk::Accessible>(
    )])]);
}

/// How an announcement treats what is being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Urgency {
    /// After the current sentence.
    Polite,
    /// Before anything else that waits: errors.
    Important,
}

/// Has the screen reader say `message`, for what happens without moving the
/// focus. The active window speaks (a reader ignores the others), else the
/// first one on screen, such as a toast's.
pub(crate) fn announce(message: &str, urgency: Urgency) {
    if message.is_empty() {
        return;
    }
    let windows: Vec<gtk::Window> = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|widget| widget.downcast::<gtk::Window>().ok())
        .filter(|window| window.is_mapped())
        .collect();
    let Some(speaker) = windows
        .iter()
        .find(|window| window.is_active())
        .or(windows.first())
    else {
        return;
    };
    let priority = match urgency {
        Urgency::Polite => gtk::AccessibleAnnouncementPriority::Low,
        Urgency::Important => gtk::AccessibleAnnouncementPriority::Medium,
    };
    speaker.announce(message, priority);
}

/// What the search says of the selected row: its title and kind, then the
/// count when it is news. Moving through the same results names only the row.
fn result_message(title: &str, kind: &str, count: Option<&str>) -> String {
    let mut message = title.to_string();
    // "Firefox, Application", but not "Applications, Applications".
    for part in [Some(kind), count].into_iter().flatten() {
        if !part.is_empty() && part != title {
            message.push_str(", ");
            message.push_str(part);
        }
    }
    message
}

/// Long enough for a typed word and the late rows to settle (P3-1).
const RESULTS_SETTLE: std::time::Duration = std::time::Duration::from_millis(400);

/// The focus stays in the search field while the arrows move through the
/// results, so the reader has to be told what is selected.
pub(crate) fn announce_results(
    list: &gtk::ListBox,
    counter: &gtk::Label,
    selected: impl Fn(&gtk::ListBoxRow) -> Option<(String, String)> + 'static,
) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    let selected = Rc::new(selected);
    // The row and the count said last; nothing for a palette just opened.
    let last = Rc::new(RefCell::new(None::<(String, String, String)>));
    let generation = Rc::new(Cell::new(0u64));
    let counter = counter.downgrade();
    list.connect_row_selected(move |list, row| {
        generation.set(generation.get().wrapping_add(1));
        // A palette that is being prepared while hidden says nothing.
        if !list.is_mapped() {
            last.take();
            return;
        }
        if row.is_none() {
            return;
        }
        let mine = generation.get();
        let (generation, selected) = (Rc::clone(&generation), Rc::clone(&selected));
        let (last, counter) = (Rc::clone(&last), counter.clone());
        let list = list.downgrade();
        gtk::glib::timeout_add_local_once(RESULTS_SETTLE, move || {
            if generation.get() != mine {
                return;
            }
            let Some(list) = list.upgrade().filter(|list| list.is_mapped()) else {
                return;
            };
            let Some((title, kind)) = list.selected_row().and_then(|row| selected(&row)) else {
                return;
            };
            let count = counter
                .upgrade()
                .filter(|counter| counter.is_visible())
                .map(|counter| counter.text().to_string())
                .unwrap_or_default();
            let said = last.replace(Some((title.clone(), kind.clone(), count.clone())));
            // A refresh renders the same row again.
            if said
                .as_ref()
                .is_some_and(|(t, k, c)| (t, k, c) == (&title, &kind, &count))
            {
                return;
            }
            let news = said.is_none_or(|(_, _, last_count)| last_count != count);
            announce(
                &result_message(&title, &kind, news.then_some(count.as_str())),
                Urgency::Polite,
            );
        });
    });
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
    fn the_selected_result_is_named_and_counted_once() {
        assert_eq!(
            result_message("Firefox", "Application", Some("3 results")),
            "Firefox, Application, 3 results"
        );
        assert_eq!(
            result_message("Firefox", "Application", None),
            "Firefox, Application"
        );
        assert_eq!(result_message("Dashboard", "", Some("")), "Dashboard");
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

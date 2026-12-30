//! The toast: a short line about what just happened, in its own focus-less
//! surface at the center of the screen.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{Align, Application, Box as GtkBox, Label, Orientation, Revealer, Window};
use gtk::{gio, glib};

use crate::ui::a11y::{Urgency, announce};

use super::{FADE_MS, cached_if, drop_cached, keep_cached, update_cached};

/// Lines a toast may wrap to, and the width of one.
const MAX_LINES: i32 = 3;
const LINE_CHARS: i32 = 60;
/// A longer message loses its middle: three lines hold this much, with room
/// for breaking at word boundaries.
const MAX_CHARS: usize = 160;
/// How much of its beginning such a message keeps; the rest is its end,
/// where the cause and what to do about it are.
const HEAD_CHARS: usize = 60;
/// An error is never shown for less than this.
const MIN_ERROR_MS: u64 = 5000;
/// How long a toast stays after the pointer leaves it.
const AFTER_HOVER_MS: u64 = 1800;

#[derive(Clone)]
pub(super) struct ToastOsd {
    pub(super) window: Window,
    label: Label,
    revealer: Revealer,
    hovered: Rc<Cell<bool>>,
    /// Until when it is shown at least, whatever the pointer does.
    shown_until: Rc<Cell<Instant>>,
    generation: u64,
}

/// R3.1: how a toast reads at a glance: neutral information, a success, or an
/// error (the last one is drawn in `@ac_red`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Neutral,
    Success,
    Error,
}

/// R3.1: how long a toast stays fully shown: 1.2 s plus 50 ms per character.
/// Capped at 5 s, except for an error, which gets at least that.
pub(crate) fn toast_duration_ms(kind: ToastKind, text: &str) -> u64 {
    let by_length = 1200 + 50 * text.chars().count() as u64;
    match kind {
        ToastKind::Error => by_length.max(MIN_ERROR_MS),
        ToastKind::Neutral | ToastKind::Success => by_length.min(5000),
    }
}

/// `message` as the toast shows it: one paragraph, so the line limit counts
/// wrapped lines only, and short enough to fit them.
pub(crate) fn toast_text(message: &str) -> String {
    let flat = message.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().collect();
    if chars.len() <= MAX_CHARS {
        return flat;
    }
    let head: String = chars[..HEAD_CHARS].iter().collect();
    let tail: String = chars[chars.len() - (MAX_CHARS - HEAD_CHARS - 1)..]
        .iter()
        .collect();
    format!("{head}…{tail}")
}

/// The text with its kind's mark: success is told by "✓", added here so
/// that no caller writes it (UI3-17).
fn marked(kind: ToastKind, message: &str) -> String {
    match kind {
        ToastKind::Success => format!("✓ {message}"),
        ToastKind::Neutral | ToastKind::Error => message.to_string(),
    }
}

thread_local! {
    pub(super) static TOAST_OSD: RefCell<Option<ToastOsd>> = const { RefCell::new(None) };
}

/// R3.1: show a toast with a kind; a default duration derived from its length.
pub fn show_toast_osd(app: Option<&Application>, kind: ToastKind, message: &str) {
    show_toast_for(app, kind, message, None);
}

/// R3.1: like [`show_toast_osd`], with a fixed duration (e.g. 5 s for a toast
/// that offers Ctrl+Z undo).
pub fn show_toast_for(
    app: Option<&Application>,
    kind: ToastKind,
    message: &str,
    duration_ms: Option<u64>,
) {
    // The reader says all of it, without the mark.
    let spoken = message.trim();
    let mut message = toast_text(message);
    if message.is_empty() {
        return;
    }
    message = toast_text(&marked(kind, &message));
    let Some(app) = app
        .cloned()
        .or_else(|| gio::Application::default().and_then(|a| a.downcast::<Application>().ok()))
    else {
        return;
    };

    let visible_ms = duration_ms.unwrap_or_else(|| toast_duration_ms(kind, &message));
    let Some(osd) = update_cached(
        &TOAST_OSD,
        || build_toast_osd(&app),
        |osd| osd.generation = osd.generation.wrapping_add(1),
    ) else {
        return;
    };
    osd.label.set_text(&message);
    osd.label.remove_css_class("success");
    osd.label.remove_css_class("error");
    match kind {
        ToastKind::Neutral => {}
        ToastKind::Success => osd.label.add_css_class("success"),
        ToastKind::Error => osd.label.add_css_class("error"),
    }
    osd.window.set_visible(true);
    osd.revealer.set_reveal_child(true);
    osd.shown_until
        .set(Instant::now() + Duration::from_millis(visible_ms));
    dismiss_after(osd.generation, visible_ms);
    let urgency = match kind {
        ToastKind::Error => Urgency::Important,
        ToastKind::Neutral | ToastKind::Success => Urgency::Polite,
    };
    announce(spoken, urgency);
}

/// How long a toast stays once the pointer left it with `left` of its own
/// time to go.
fn after_hover_ms(left: Duration) -> u64 {
    AFTER_HOVER_MS.max(left.as_millis() as u64)
}

/// Fade the toast of `generation` out after `delay_ms`, unless a newer one
/// took its place or the pointer is on it (leaving it starts this again).
fn dismiss_after(generation: u64, delay_ms: u64) {
    glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
        let Some(osd) = cached_if(&TOAST_OSD, |osd| osd.generation == generation) else {
            return;
        };
        if osd.hovered.get() {
            return;
        }
        osd.revealer.set_reveal_child(false);
        glib::timeout_add_local_once(Duration::from_millis(FADE_MS as u64 + 40), move || {
            if let Some(osd) = cached_if(&TOAST_OSD, |osd| osd.generation == generation) {
                osd.window.set_visible(false);
            }
        });
    });
}

fn build_toast_osd(app: &Application) -> ToastOsd {
    let window = Window::builder()
        .application(app)
        .decorated(false)
        .resizable(false)
        .build();
    window.add_css_class("osd-window");
    keep_cached(&window, || TOAST_OSD.with(drop_cached));
    super::super::layer_shell::configure_osd(&window);

    let label = Label::new(None);
    label.add_css_class("osd-toast-label");
    label.set_wrap(true);
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    label.set_lines(MAX_LINES);
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(LINE_CHARS);
    label.set_justify(gtk::Justification::Center);

    let pill = GtkBox::new(Orientation::Horizontal, 0);
    pill.add_css_class("osd-toast-pill");
    pill.set_halign(Align::Center);
    pill.set_valign(Align::Center);
    pill.append(&label);

    let hovered = Rc::new(Cell::new(false));
    let shown_until = Rc::new(Cell::new(Instant::now()));
    let motion = gtk::EventControllerMotion::new();
    {
        let hovered = Rc::clone(&hovered);
        motion.connect_enter(move |_, _, _| hovered.set(true));
    }
    {
        let hovered = Rc::clone(&hovered);
        let shown_until = Rc::clone(&shown_until);
        motion.connect_leave(move |_| {
            hovered.set(false);
            // `try_borrow`: GTK can emit this from inside another call.
            let shown = TOAST_OSD.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|slot| slot.as_ref().map(|osd| osd.generation))
            });
            if let Some(generation) = shown {
                let left = shown_until.get().saturating_duration_since(Instant::now());
                dismiss_after(generation, after_hover_ms(left));
            }
        });
    }
    pill.add_controller(motion);

    let revealer = Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::Crossfade)
        .transition_duration(FADE_MS)
        .reveal_child(false)
        .child(&pill)
        .build();

    window.set_child(Some(&revealer));

    ToastOsd {
        window,
        label,
        revealer,
        hovered,
        shown_until,
        generation: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toast_stays_longer_for_longer_text() {
        assert_eq!(marked(ToastKind::Success, "Copied"), "✓ Copied");
        assert_eq!(marked(ToastKind::Error, "No"), "No");
        let success = |text: &str| toast_duration_ms(ToastKind::Success, text);
        assert_eq!(success("short"), 1450);
        assert_eq!(success(&"x".repeat(10)), 1700);
        assert_eq!(success(&"x".repeat(200)), 5000);

        let error = |len: usize| toast_duration_ms(ToastKind::Error, &"x".repeat(len));
        assert_eq!(error(5), 5000, "an error gets at least five seconds");
        assert_eq!(error(160), 9200, "and more when it is long");
    }

    #[test]
    fn a_long_toast_keeps_both_ends() {
        let short = "Could not copy to the clipboard — install wl-clipboard or xclip";
        assert_eq!(toast_text(short), short);
        assert_eq!(toast_text("  two\n lines  "), "two lines");
        assert_eq!(toast_text(" \n "), "");

        let long = format!(
            "Could not save the key to /home/{}: permission denied",
            "deep/".repeat(60)
        );
        let shown = toast_text(&long);
        assert_eq!(shown.chars().count(), MAX_CHARS);
        assert!(shown.starts_with("Could not save the key to"), "{shown}");
        assert!(shown.ends_with(": permission denied"), "{shown}");
        assert!(shown.contains('…'));
    }

    #[test]
    fn crossing_a_toast_does_not_cut_its_time_short() {
        assert_eq!(after_hover_ms(Duration::from_millis(4200)), 4200);
        assert_eq!(after_hover_ms(Duration::ZERO), AFTER_HOVER_MS);
    }
}

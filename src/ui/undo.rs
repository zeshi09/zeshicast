//! R3.1: one-slot undo for the reversible quick actions (pin/unpin, delete a
//! clipboard row, delete a snippet, dismiss or clear notifications). The toast says
//! "Ctrl+Z to undo" for five seconds; after that the slot is stale and does
//! nothing, so an old Ctrl+Z can never delete or restore something surprising.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use gtk::gio::prelude::*;

use crate::action::Action;
use crate::app::Zeshicast;

/// How long an undo stays available after the action.
pub(crate) const UNDO_TTL: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(crate) enum UndoAction {
    /// Pin or Unpin: `was_pinned` is the state before the action, so undo
    /// restores exactly that state.
    TogglePin {
        action: Box<Action>,
        was_pinned: bool,
    },
    /// A clipboard row deleted from the history.
    RestoreClipboard { value: String },
    /// A snippet deleted from the store.
    RestoreSnippet {
        title: String,
        prefix: String,
        content: String,
        tags: Vec<String>,
    },
    /// Notifications dismissed from the history (one, or all of them); the
    /// store keeps them under `token` until the undo runs out.
    RestoreNotifications { token: u64, cleared: bool },
}

impl UndoAction {
    /// The line the toast shows next to "Ctrl+Z to undo".
    pub(crate) fn toast_label(&self) -> &'static str {
        match self {
            Self::TogglePin { was_pinned, .. } => {
                if *was_pinned {
                    "Unpinned"
                } else {
                    "Pinned"
                }
            }
            Self::RestoreClipboard { .. } => "Deleted from clipboard history",
            Self::RestoreSnippet { .. } => "Deleted snippet",
            Self::RestoreNotifications { cleared: false, .. } => "Dismissed notification",
            Self::RestoreNotifications { cleared: true, .. } => "Cleared notifications",
        }
    }
}

struct UndoEntry {
    action: UndoAction,
    at: Instant,
}

thread_local! {
    static LAST_UNDO: RefCell<Option<UndoEntry>> = const { RefCell::new(None) };
}

/// Remember `action` as the one Ctrl+Z will undo.
pub(crate) fn remember(action: UndoAction) {
    remember_at(action, Instant::now());
}

/// [`remember`] with the time it happened passed in.
fn remember_at(action: UndoAction, at: Instant) {
    LAST_UNDO.with(|cell| *cell.borrow_mut() = Some(UndoEntry { action, at }));
}

/// Offer to undo a dismissal from the notification history, and tell the
/// store when the offer is over: its clients hear `NotificationClosed` then.
pub(crate) fn offer_notification_restore(
    dismissal: crate::services::notifications::Dismissal,
    cleared: bool,
) {
    let token = dismissal.token;
    // A card still up or waiting must not show what was just dismissed.
    for id in dismissal.ids {
        crate::ui::hide_notification_toast(id);
    }
    let undo = UndoAction::RestoreNotifications { token, cleared };
    let toast = undo.toast_label();
    remember(undo);
    crate::ui::show_toast_for(
        None,
        crate::ui::ToastKind::Success,
        &format!("{toast} — Ctrl+Z to undo"),
        Some(UNDO_TTL.as_millis() as u64),
    );
    // Without a daemon the closed palette is the only thing keeping the
    // process; hold it so the clients still hear about it.
    let hold = gtk::gio::Application::default().map(|app| app.hold());
    // Just after the undo expires, never before it.
    gtk::glib::timeout_add_local_once(UNDO_TTL + Duration::from_millis(100), move || {
        crate::services::notifications::commit_dismissal(token);
        drop(hold);
    });
}

/// Take the remembered action if it is still fresh at `now`. Tests pass a
/// synthetic clock; the UI passes [`Instant::now`].
pub(crate) fn take_if_fresh(now: Instant) -> Option<UndoAction> {
    LAST_UNDO.with(|cell| {
        let mut slot = cell.borrow_mut();
        let entry = slot.as_ref()?;
        if now.duration_since(entry.at) > UNDO_TTL {
            *slot = None;
            return None;
        }
        slot.take().map(|entry| entry.action)
    })
}

/// Forget any remembered undo (tests, or another action replacing it).
#[cfg(test)]
pub(crate) fn clear() {
    LAST_UNDO.with(|cell| *cell.borrow_mut() = None);
}

/// The undo for a deleted clipboard entry. `None` for an image: its cached
/// file goes with the entry, so there is nothing to bring back. Told by the
/// prefix, because the file is already gone when this is asked.
pub(crate) fn clipboard_restore(value: &str) -> Option<UndoAction> {
    if value.starts_with(crate::services::clipboard_store::CLIPBOARD_IMAGE_PREFIX) {
        return None;
    }
    Some(UndoAction::RestoreClipboard {
        value: value.to_string(),
    })
}

/// Apply `action` to `launcher`. Returns the toast line on success, or the
/// reason it failed.
pub(crate) fn apply(action: UndoAction, launcher: &mut Zeshicast) -> Result<String, String> {
    match action {
        UndoAction::TogglePin { action, was_pinned } => {
            let result = if was_pinned {
                launcher.pin_action(&action)
            } else {
                launcher.unpin_action(&action)
            };
            result
                .map(|()| {
                    if was_pinned {
                        "Pinned again".to_string()
                    } else {
                        "Unpinned again".to_string()
                    }
                })
                .map_err(|error| format!("Could not undo pin: {error}"))
        }
        UndoAction::RestoreClipboard { value } => match launcher.add_clipboard_text(&value) {
            Ok(true) => Ok("Clipboard entry restored".to_string()),
            // Private mode or a history switched off keeps it out.
            Ok(false) => Err(
                "Could not restore the clipboard entry: clipboard history is not recording"
                    .to_string(),
            ),
            Err(error) => Err(format!("Could not restore the clipboard entry: {error}")),
        },
        UndoAction::RestoreSnippet {
            title,
            prefix,
            content,
            tags,
        } => launcher
            .save_snippet(None, &title, &prefix, &content, &tags)
            .map(|()| "Snippet restored".to_string())
            .map_err(|error| format!("Could not restore the snippet: {error}")),
        UndoAction::RestoreNotifications { token, .. } => {
            match crate::services::notifications::restore_dismissed(token) {
                0 => Err("Could not restore the notification: it is already gone".to_string()),
                1 => Ok("Notification restored".to_string()),
                count => Ok(format!("{count} notifications restored")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clipboard_undo(value: &str) -> UndoAction {
        UndoAction::RestoreClipboard {
            value: value.to_string(),
        }
    }

    #[test]
    fn an_undo_is_available_for_five_seconds_and_then_expires() {
        clear();
        let t0 = crate::clock::origin();
        remember_at(clipboard_undo("secret"), t0);
        assert!(take_if_fresh(t0 + UNDO_TTL).is_some());

        clear();
        remember_at(clipboard_undo("secret"), t0);
        assert!(take_if_fresh(t0 + UNDO_TTL + Duration::from_millis(1)).is_none());
    }

    #[test]
    fn taking_an_undo_consumes_it() {
        clear();
        let now = crate::clock::origin();
        remember_at(clipboard_undo("secret"), now);
        assert!(take_if_fresh(now).is_some());
        assert!(take_if_fresh(now).is_none(), "a second Ctrl+Z does nothing");
    }

    #[test]
    fn undo_labels_name_what_will_come_back() {
        assert_eq!(
            UndoAction::TogglePin {
                action: Box::new(Action::new(
                    "App",
                    "Files",
                    crate::action::ActionKind::None,
                    0,
                )),
                was_pinned: true,
            }
            .toast_label(),
            "Unpinned"
        );
        assert_eq!(
            clipboard_undo("x").toast_label(),
            "Deleted from clipboard history"
        );
    }

    /// UI3-11: why deleting a clipboard entry still asks first. Undo brings
    /// back the text only, not the format it was copied in (nor, for an
    /// image, the cached file).
    #[test]
    fn a_restored_clipboard_entry_loses_its_original_format() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::tests::test_app(dir.path().into(), Default::default());
        app.add_clipboard_entry("bold", Some(("text/html", b"<b>bold</b>")))
            .unwrap();
        assert!(app.clipboard_format("bold").is_some());

        app.delete_clipboard_value("bold").unwrap();
        apply(clipboard_undo("bold"), &mut app).unwrap();

        assert_eq!(app.list_clipboard_history()[0].value, "bold");
        assert!(app.clipboard_format("bold").is_none());
    }

    #[test]
    fn a_deleted_image_offers_no_undo() {
        let image = format!(
            "{}/cache/shot.png",
            crate::services::clipboard_store::CLIPBOARD_IMAGE_PREFIX
        );
        assert!(clipboard_restore(&image).is_none());
        assert!(clipboard_restore("text").is_some());
    }

    #[test]
    fn an_entry_kept_out_by_private_mode_is_not_called_restored() {
        let dir = tempfile::tempdir().unwrap();
        let private = [("clipboard_private_mode".to_string(), "true".to_string())];
        let mut app = crate::app::tests::test_app(dir.path().into(), private.into());
        assert!(apply(clipboard_undo("x"), &mut app).is_err());
        assert!(app.list_clipboard_history().is_empty());
    }

    /// UI3-11: why deleting a snippet still asks first. Undo saves a new
    /// snippet, at the end of the list, and only one of two identical ones.
    #[test]
    fn a_restored_snippet_is_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::tests::test_app(dir.path().into(), Default::default());
        for (name, value) in [("A", "one"), ("A", "one"), ("B", "two")] {
            app.save_snippet(None, name, ":a", value, &[]).unwrap();
        }

        app.delete_snippet("A", "one").unwrap();
        let undo = UndoAction::RestoreSnippet {
            title: "A".to_string(),
            prefix: ":a".to_string(),
            content: "one".to_string(),
            tags: Vec::new(),
        };
        apply(undo, &mut app).unwrap();

        let names: Vec<_> = app.list_snippets().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["B", "A"]);
    }
}

//! The root footer's actions: Open (the primary action, Enter) and Actions
//! (Ctrl+K). Show in files, Pin and Copy stay on their keys and in the
//! action panel (direction C: one quiet footer, no icon row).

use super::*;

/// The footer's buttons, built before the context that their handlers need.
pub(crate) struct ActionBarButtons {
    run: Button,
    actions: Button,
}

/// The footer's action half and its (not yet wired) buttons; the result
/// counter goes to the end of the search bar.
pub(crate) fn build() -> (GtkBox, Label, ActionBarButtons) {
    let bar = GtkBox::new(Orientation::Horizontal, 2);
    bar.set_valign(gtk::Align::Center);
    bar.set_halign(gtk::Align::End);

    // "8 of 24", hidden while it says nothing (one result, or none).
    let counter = Label::new(None);
    counter.add_css_class("result-counter");
    counter.set_valign(gtk::Align::Center);
    counter.set_visible(false);

    let run = footer_button("Open", "Enter", true);
    let actions = footer_button("Actions", "Ctrl+K", false);
    bar.append(&run);
    bar.append(&actions);
    let buttons = ActionBarButtons { run, actions };
    (bar, counter, buttons)
}

pub(crate) fn wire(ctx: &LauncherContext, buttons: &ActionBarButtons) {
    {
        let ctx = ctx.clone();
        buttons.run.connect_clicked(move |_| run_selected(&ctx));
    }

    {
        let ctx = ctx.clone();
        buttons.actions.connect_clicked(move |_| {
            show_action_panel_view(&ctx);
        });
    }
}

/// The Pin button and Ctrl+P: pins or unpins the selected row and offers
/// Ctrl+Z (R3.1).
pub(crate) fn toggle_pin_selected(
    launcher: &Rc<RefCell<Zeshicast>>,
    list: &ListBox,
    results: &Rc<RefCell<Results>>,
    entry: &Entry,
) {
    if let Some(action) = selected_action(list, results) {
        let kind = if launcher.borrow().is_pinned(&action) {
            SecondaryActionKind::Unpin
        } else {
            SecondaryActionKind::Pin
        };
        let was_pinned = kind == SecondaryActionKind::Unpin;
        match launcher
            .borrow_mut()
            .run_secondary_action_outcome(&action, kind)
        {
            Ok(crate::app::SecondaryOutcome::Ran(crate::action::Outcome::Ok(_))) => {
                let undo = crate::ui::undo::UndoAction::TogglePin {
                    action: Box::new(action.clone()),
                    was_pinned,
                };
                let toast = undo.toast_label();
                crate::ui::undo::remember(undo);
                crate::ui::show_toast_for(
                    None,
                    crate::ui::ToastKind::Success,
                    &format!("✓ {toast} — Ctrl+Z to undo"),
                    Some(5000),
                );
            }
            Ok(crate::app::SecondaryOutcome::Ran(crate::action::Outcome::Failed(reason)))
            | Ok(crate::app::SecondaryOutcome::Ran(crate::action::Outcome::Denied(reason))) => {
                crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &reason);
            }
            Ok(crate::app::SecondaryOutcome::NeedsConfirmation(_)) => {}
            Err(error) => {
                crate::ui::show_toast_osd(
                    None,
                    crate::ui::ToastKind::Error,
                    &format!("Could not update the pin: {error}"),
                );
            }
        }
        refresh_results(launcher, results, list, entry.text().as_str(), None);
    }
}

/// A label and its keycap in one button; the primary one carries the amber
/// key (direction C).
fn footer_button(label: &str, keys: &str, primary: bool) -> Button {
    let content = GtkBox::new(Orientation::Horizontal, 8);
    let text = Label::new(Some(label));
    let keycap = Label::new(Some(keys));
    keycap.add_css_class("keycap");
    content.append(&text);
    content.append(&keycap);
    let button = Button::new();
    button.set_child(Some(&content));
    button.add_css_class("footer-action");
    if primary {
        button.add_css_class("primary");
        keycap.add_css_class("primary");
    }
    button.set_tooltip_text(Some(&format!("{label}  {keys}")));
    crate::ui::a11y::name(&button, label, Some(&format!("{label}  {keys}")));
    button
}

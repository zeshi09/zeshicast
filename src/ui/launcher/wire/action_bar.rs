//! The footer: Show in files, Pin, Copy, Run and Actions.

use super::*;

/// The footer's buttons, built before the context that their handlers need.
pub(crate) struct ActionBarButtons {
    folder: Button,
    pin: Button,
    copy: Button,
    run: Button,
    actions: Button,
}

/// The footer bar, its result counter and its (not yet wired) buttons.
pub(crate) fn build() -> (GtkBox, Label, ActionBarButtons) {
    let bar = GtkBox::new(Orientation::Horizontal, 6);
    bar.add_css_class("action-bar");
    bar.set_valign(gtk::Align::Center);

    // Left icon buttons
    let folder = icon_bar_button("folder-open-symbolic", "Show in files  Ctrl+Shift+F");
    let pin = icon_bar_button("view-pin-symbolic", "Pin / Unpin  Ctrl+P");
    let copy = icon_bar_button("edit-copy-symbolic", "Copy  Ctrl+Enter");
    let run = icon_bar_button("system-run-symbolic", "Run  Enter");

    // Center: result counter (hidden when no results)
    let counter = Label::new(None);
    counter.add_css_class("result-counter");
    counter.set_halign(gtk::Align::Center);
    counter.set_visible(false);

    // Right: Actions button
    // The shortcut is on the keycap in the search field already.
    let actions = footer_button("Actions");
    actions.set_tooltip_text(Some("Actions  Ctrl+K"));

    // R7.4: three fixed slots, so hiding the counter (one result, or none)
    // no longer lets the Actions button slide left next to the icons.
    let icons = GtkBox::new(Orientation::Horizontal, 6);
    icons.append(&folder);
    icons.append(&pin);
    icons.append(&copy);
    icons.append(&run);
    let slots = gtk::CenterBox::new();
    slots.set_hexpand(true);
    slots.set_start_widget(Some(&icons));
    slots.set_center_widget(Some(&counter));
    slots.set_end_widget(Some(&actions));
    bar.append(&slots);
    let buttons = ActionBarButtons {
        folder,
        pin,
        copy,
        run,
        actions,
    };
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

    {
        let launcher = Rc::clone(&ctx.launcher);
        let list = ctx.list.clone();
        let results = Rc::clone(&ctx.results);
        buttons.copy.connect_clicked(move |_| {
            run_secondary_for_selected(&launcher, &list, &results, SecondaryActionKind::CopyValue)
        });
    }

    {
        let launcher = Rc::clone(&ctx.launcher);
        let list = ctx.list.clone();
        let results = Rc::clone(&ctx.results);
        buttons.folder.connect_clicked(move |_| {
            run_secondary_for_selected(&launcher, &list, &results, SecondaryActionKind::OpenParent)
        });
    }

    {
        let launcher = Rc::clone(&ctx.launcher);
        let list = ctx.list.clone();
        let results = Rc::clone(&ctx.results);
        let entry = ctx.entry.clone();
        buttons.pin.connect_clicked(move |_| {
            toggle_pin_selected(&launcher, &list, &results, &entry);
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

fn footer_button(label: &str) -> Button {
    let button = Button::with_label(label);
    button.add_css_class("action-bar-more");
    button
}

/// A footer button with a theme icon: the Unicode glyphs it used to show
/// (⊟ ◈ ⎘ ↵) did not say what they did.
fn icon_bar_button(icon: &str, tooltip: &str) -> Button {
    let button = Button::from_icon_name(icon);
    button.add_css_class("action-bar-btn");
    button.set_tooltip_text(Some(tooltip));
    // R3.8: an icon-only button has no text for a screen reader; the tooltip
    // carries the name and the shortcut, the accessible label carries the name.
    crate::ui::a11y::name(
        &button,
        crate::ui::a11y::label_from_tooltip(tooltip),
        Some(tooltip),
    );
    button
}

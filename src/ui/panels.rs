use std::cell::RefCell;
use std::rc::Rc;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    ApplicationWindow, Box as GtkBox, Button, Entry, EventControllerKey, Label, Orientation,
};

use crate::action::Action;
use crate::app::Zeshicast;

pub fn show_confirmation_panel<F>(
    parent: &ApplicationWindow,
    title: &str,
    subtitle: &str,
    confirm_label: &str,
    on_confirm: F,
) where
    F: Fn() + 'static,
{
    show_confirmation_panel_inner(parent, title, subtitle, confirm_label, on_confirm, || {});
}

/// Like [`show_confirmation_panel`] for an action that may come from an
/// extension: closing the panel without confirming goes to the audit log as
/// `cancelled` (Q5.4).
pub(crate) fn confirm_action_panel<F>(
    parent: &ApplicationWindow,
    action: &Action,
    title: &str,
    subtitle: &str,
    confirm_label: &str,
    on_confirm: F,
) where
    F: Fn() + 'static,
{
    let cancelled = action.clone();
    show_confirmation_panel_inner(
        parent,
        title,
        subtitle,
        confirm_label,
        on_confirm,
        move || cancelled.audit_cancelled(),
    );
}

fn show_confirmation_panel_inner<F, C>(
    parent: &ApplicationWindow,
    title: &str,
    subtitle: &str,
    confirm_label: &str,
    on_confirm: F,
    on_cancel: C,
) where
    F: Fn() + 'static,
    C: Fn() + 'static,
{
    let Some(panel) = super::action_panel(parent, title, 460, 170) else {
        return;
    };
    // Every way out that is not the confirm button (Cancel, Escape, the
    // compositor closing the panel) counts as a cancel.
    let confirmed = Rc::new(std::cell::Cell::new(false));
    {
        let confirmed = Rc::clone(&confirmed);
        panel.connect_close_request(move |_| {
            if !confirmed.get() {
                on_cancel();
            }
            glib::Propagation::Proceed
        });
    }
    let root = super::panel_root(12, 14);
    let header = super::panel_title(title);
    root.append(&header);

    let detail = Label::new(Some(subtitle));
    detail.add_css_class("result-subtitle");
    detail.set_wrap(true);
    detail.set_xalign(0.0);
    detail.set_margin_bottom(8);
    root.append(&detail);

    let buttons = GtkBox::new(Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);

    let cancel = Button::with_label("Cancel");
    let confirm = Button::with_label(confirm_label);
    confirm.add_css_class("destructive-action");

    buttons.append(&cancel);
    buttons.append(&confirm);
    root.append(&buttons);
    panel.set_child(Some(&root));

    let on_confirm: Rc<dyn Fn()> = Rc::new(on_confirm);
    {
        let panel = panel.clone();
        cancel.connect_clicked(move |_| panel.close());
    }
    {
        let panel = panel.clone();
        let on_confirm = Rc::clone(&on_confirm);
        let confirmed = Rc::clone(&confirmed);
        confirm.connect_clicked(move |_| {
            confirmed.set(true);
            on_confirm();
            panel.close();
        });
    }
    {
        let panel_keys = panel.clone();
        let cancel_c = cancel.clone();
        let confirm_c = confirm.clone();
        let key_controller = EventControllerKey::new();
        key_controller.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                panel_keys.close();
                glib::Propagation::Stop
            }
            gdk::Key::Left | gdk::Key::h | gdk::Key::H => {
                cancel_c.grab_focus();
                glib::Propagation::Stop
            }
            gdk::Key::Right | gdk::Key::l | gdk::Key::L => {
                confirm_c.grab_focus();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        panel.add_controller(key_controller);
    }

    cancel.grab_focus();
    panel.present();
}

/// R2.11: one inline error line for a panel, hidden until there is something
/// to say (the old code printed to the terminal where nobody sees it).
pub(crate) fn panel_error_label() -> Label {
    let label = Label::new(None);
    label.add_css_class("panel-error");
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_visible(false);
    label
}

pub(crate) fn show_panel_error(label: &Label, message: &str) {
    label.set_text(message);
    label.set_visible(true);
}

pub fn show_alias_panel(
    parent: &ApplicationWindow,
    launcher: &Rc<RefCell<Zeshicast>>,
    action: &Action,
) {
    let Some(panel) = super::action_panel(parent, "Set alias", 420, 170) else {
        return;
    };
    let root = super::panel_root(10, 12);
    let label = super::panel_title(&format!("Alias for {}", action.title));

    let existing_alias = launcher.borrow().alias_for_action(action);
    let entry = Entry::builder()
        .placeholder_text("Alias")
        .text(existing_alias.as_deref().unwrap_or(""))
        .hexpand(true)
        .build();
    entry.add_css_class("search-entry");

    let error = panel_error_label();

    let buttons = GtkBox::new(Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let remove = Button::with_label("Remove alias");
    remove.set_visible(existing_alias.is_some());
    let cancel = Button::with_label("Cancel");
    let save = Button::with_label("Save");
    save.add_css_class("suggested-action");
    buttons.append(&remove);
    buttons.append(&cancel);
    buttons.append(&save);

    let save_alias: Rc<dyn Fn()> = {
        let launcher = Rc::clone(launcher);
        let action = action.clone();
        let entry = entry.clone();
        let error = error.clone();
        let panel = panel.clone();
        Rc::new(move || {
            // Bound first: a match on the borrow would hold it through the
            // arms, and whatever they trigger that reads the launcher panics.
            let saved = launcher
                .borrow_mut()
                .set_alias_for_action(entry.text().as_str(), &action);
            match saved {
                Ok(_) => panel.close(),
                Err(error_message) => {
                    show_panel_error(&error, &format!("Could not save alias: {error_message}"))
                }
            }
        })
    };
    {
        let save_alias = Rc::clone(&save_alias);
        entry.connect_activate(move |_| save_alias());
    }
    {
        let panel = panel.clone();
        cancel.connect_clicked(move |_| panel.close());
    }
    {
        let save_alias = Rc::clone(&save_alias);
        save.connect_clicked(move |_| save_alias());
    }
    {
        let panel = panel.clone();
        let launcher = Rc::clone(launcher);
        let action = action.clone();
        let error = error.clone();
        remove.connect_clicked(move |_| {
            let removed = launcher.borrow_mut().remove_alias_for_action(&action);
            match removed {
                Ok(()) => panel.close(),
                Err(error_message) => {
                    show_panel_error(&error, &format!("Could not remove alias: {error_message}"))
                }
            }
        });
    }

    {
        let panel_for_keys = panel.clone();
        let key_controller = EventControllerKey::new();
        key_controller.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                panel_for_keys.close();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        panel.add_controller(key_controller);
    }

    root.append(&label);
    root.append(&entry);
    root.append(&error);
    root.append(&buttons);
    panel.set_child(Some(&root));
    entry.grab_focus();
    panel.present();
}

pub fn show_snippet_editor_panel<F>(
    parent: &ApplicationWindow,
    launcher: &Rc<RefCell<Zeshicast>>,
    snippet_id: Option<i64>,
    initial_title: &str,
    initial_prefix: &str,
    initial_content: &str,
    on_saved: F,
) where
    F: Fn() + 'static,
{
    let panel_title = if snippet_id.is_some() {
        "Edit snippet"
    } else {
        "New snippet"
    };
    let Some(panel) = super::action_panel(parent, panel_title, 480, 340) else {
        return;
    };
    let root = super::panel_root(10, 12);
    let title_label = super::panel_title(panel_title);
    root.append(&title_label);

    let title_entry = Entry::builder()
        .placeholder_text("Name")
        .text(initial_title)
        .hexpand(true)
        .build();
    title_entry.add_css_class("search-entry");

    let prefix_entry = Entry::builder()
        .placeholder_text("Keyword, like :shrug:")
        .text(initial_prefix)
        .hexpand(true)
        .build();
    prefix_entry.add_css_class("search-entry");

    // R2.11: snippet bodies can span lines, so the editor uses a TextView in a
    // scrolled box instead of a single-line Entry.
    let content_view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .hexpand(true)
        .vexpand(true)
        .build();
    content_view.set_size_request(-1, 120);
    content_view.buffer().set_text(initial_content);
    let content_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .min_content_height(120)
        .child(&content_view)
        .build();
    let content_hint = Label::new(Some(
        "{{clipboard}} and {{date}} are filled in when the snippet runs",
    ));
    content_hint.add_css_class("result-subtitle");
    content_hint.set_xalign(0.0);

    root.append(&title_entry);
    root.append(&prefix_entry);
    root.append(&content_scroll);
    root.append(&content_hint);

    let error = panel_error_label();

    let buttons = GtkBox::new(Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    buttons.set_margin_top(8);

    let cancel = Button::with_label("Cancel");
    let save = Button::with_label("Save");
    save.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&save);

    root.append(&error);
    root.append(&buttons);

    let on_saved: Rc<dyn Fn()> = Rc::new(on_saved);
    {
        let panel = panel.clone();
        cancel.connect_clicked(move |_| panel.close());
    }
    let save_snippet: Rc<dyn Fn()> = {
        let panel = panel.clone();
        let launcher = Rc::clone(launcher);
        let on_saved = Rc::clone(&on_saved);
        let title_entry = title_entry.clone();
        let prefix_entry = prefix_entry.clone();
        let content_view = content_view.clone();
        let error = error.clone();
        Rc::new(move || {
            let title = title_entry.text();
            let prefix = prefix_entry.text();
            let buffer = content_view.buffer();
            let content = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            if title.trim().is_empty() || content.trim().is_empty() {
                show_panel_error(&error, "Name and content are both required");
                return;
            }
            // Bound first: `on_saved` refreshes the list and reads the
            // launcher, which panicked while the match still held the borrow.
            let saved = launcher.borrow_mut().save_snippet(
                snippet_id,
                title.as_str(),
                prefix.as_str(),
                content.as_str(),
                &[],
            );
            match saved {
                Ok(()) => {
                    on_saved();
                    panel.close();
                }
                Err(error_message) => {
                    show_panel_error(&error, &format!("Could not save snippet: {error_message}"))
                }
            }
        })
    };
    {
        let save_snippet = Rc::clone(&save_snippet);
        save.connect_clicked(move |_| save_snippet());
    }
    {
        let save_snippet = Rc::clone(&save_snippet);
        title_entry.connect_activate(move |_| save_snippet());
    }
    {
        let save_snippet = Rc::clone(&save_snippet);
        prefix_entry.connect_activate(move |_| save_snippet());
    }
    {
        // Ctrl+Enter saves from anywhere in the panel, including the body;
        // plain Enter in the body inserts a newline as usual.
        let save_snippet = Rc::clone(&save_snippet);
        let key_controller = EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        key_controller.connect_key_pressed(move |_, key, _, state| {
            if matches!(key, gdk::Key::Return | gdk::Key::KP_Enter)
                && state.contains(gdk::ModifierType::CONTROL_MASK)
            {
                save_snippet();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        panel.add_controller(key_controller);
    }
    {
        let panel_for_keys = panel.clone();
        let key_controller = EventControllerKey::new();
        key_controller.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                panel_for_keys.close();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        panel.add_controller(key_controller);
    }

    panel.set_child(Some(&root));
    title_entry.grab_focus();
    panel.present();
}

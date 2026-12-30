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
    detail.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    detail.set_xalign(0.0);
    // A very long command scrolls: the buttons stay on the screen.
    let detail_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(360)
        .child(&detail)
        .build();
    detail_scroll.set_margin_bottom(8);
    root.append(&detail_scroll);

    let buttons = GtkBox::new(Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);

    let cancel = Button::with_label("Cancel");
    let confirm = Button::with_label(confirm_label);
    confirm.add_css_class("destructive-action");

    buttons.append(&cancel);
    buttons.append(&confirm);
    root.append(&buttons);
    panel.set_child(Some(&root));

    let close = super::widgets::panel_closer(&panel);
    {
        let close = close.clone();
        cancel.connect_clicked(move |_| close());
    }
    {
        let close = close.clone();
        let confirmed = Rc::clone(&confirmed);
        confirm.connect_clicked(move |_| {
            confirmed.set(true);
            on_confirm();
            close();
        });
    }
    {
        let cancel_c = cancel.downgrade();
        let confirm_c = confirm.downgrade();
        let key_controller = EventControllerKey::new();
        key_controller.connect_key_pressed(move |_, key, _, _| {
            let target = match key {
                gdk::Key::Left | gdk::Key::h | gdk::Key::H => &cancel_c,
                gdk::Key::Right | gdk::Key::l | gdk::Key::L => &confirm_c,
                _ => return glib::Propagation::Proceed,
            };
            if let Some(button) = target.upgrade() {
                button.grab_focus();
            }
            glib::Propagation::Stop
        });
        panel.add_controller(key_controller);
    }
    super::widgets::close_on_escape(&panel);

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
    label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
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

    let close = super::widgets::panel_closer(&panel);
    let save_alias: Rc<dyn Fn()> = {
        let launcher = Rc::clone(launcher);
        let action = action.clone();
        let entry = entry.downgrade();
        let error = error.clone();
        let close = close.clone();
        Rc::new(move || {
            let Some(entry) = entry.upgrade() else {
                return;
            };
            // Bound first: a match on the borrow would hold it through the
            // arms, and whatever they trigger that reads the launcher panics.
            let saved = launcher
                .borrow_mut()
                .set_alias_for_action(entry.text().as_str(), &action);
            match saved {
                Ok(_) => close(),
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
        let close = close.clone();
        cancel.connect_clicked(move |_| close());
    }
    {
        let save_alias = Rc::clone(&save_alias);
        save.connect_clicked(move |_| save_alias());
    }
    {
        let launcher = Rc::clone(launcher);
        let action = action.clone();
        let error = error.clone();
        remove.connect_clicked(move |_| {
            let removed = launcher.borrow_mut().remove_alias_for_action(&action);
            match removed {
                Ok(()) => close(),
                Err(error_message) => {
                    show_panel_error(&error, &format!("Could not remove alias: {error_message}"))
                }
            }
        });
    }
    super::widgets::close_on_escape(&panel);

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
    let Some(panel) = super::action_panel(parent, panel_title, 480, 430) else {
        return;
    };
    let root = super::panel_root(10, 12);
    let title_label = super::panel_title(panel_title);
    root.append(&title_label);

    let title_entry = Entry::builder()
        .placeholder_text("Signature")
        .text(initial_title)
        .hexpand(true)
        .build();
    title_entry.add_css_class("search-entry");

    let prefix_entry = Entry::builder()
        .placeholder_text(":sig")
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

    // Named above the fields: a placeholder is gone once there is text.
    let fields: [(&str, &gtk::Widget, &gtk::Widget); 3] = [
        ("Name", title_entry.upcast_ref(), title_entry.upcast_ref()),
        (
            "Keyword (optional)",
            prefix_entry.upcast_ref(),
            prefix_entry.upcast_ref(),
        ),
        (
            "Text",
            content_scroll.upcast_ref(),
            content_view.upcast_ref(),
        ),
    ];
    for (name, shown, control) in fields {
        let label = Label::new(Some(name));
        label.add_css_class("pref-field-label");
        label.set_xalign(0.0);
        crate::ui::a11y::labelled_by(control, &label);
        root.append(&label);
        root.append(shown);
    }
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
    let close = super::widgets::panel_closer(&panel);
    {
        let close = close.clone();
        cancel.connect_clicked(move |_| close());
    }
    let save_snippet: Rc<dyn Fn()> = {
        let launcher = Rc::clone(launcher);
        let on_saved = Rc::clone(&on_saved);
        // Weak: these widgets' own handlers call this closure.
        let title_entry = title_entry.downgrade();
        let prefix_entry = prefix_entry.downgrade();
        let content_view = content_view.downgrade();
        let error = error.clone();
        Rc::new(move || {
            let (Some(title_entry), Some(prefix_entry), Some(content_view)) = (
                title_entry.upgrade(),
                prefix_entry.upgrade(),
                content_view.upgrade(),
            ) else {
                return;
            };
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
                    close();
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
    super::widgets::close_on_escape(&panel);

    panel.set_child(Some(&root));
    title_entry.grab_focus();
    panel.present();
}

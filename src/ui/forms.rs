use std::collections::HashMap;
use std::rc::Rc;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    ApplicationWindow, Box as GtkBox, Button, CheckButton, DropDown, Entry, EventControllerKey,
    Label, Orientation, StringList,
};

use crate::action::{Action, ActionFormField, CommandArgumentKind};

pub fn show_form_panel<F>(parent: &ApplicationWindow, action: Action, on_submit: F)
where
    F: Fn(Action, HashMap<String, String>) + 'static,
{
    let Some(form) = action.form_data() else {
        return;
    };
    let Some(panel) = super::action_panel(
        parent,
        &format!("{} — fill arguments", form.name),
        480,
        124 + form.fields.len() as i32 * 60,
    ) else {
        return;
    };
    let root = super::panel_root(10, 14);
    let header = super::panel_title(&form.name);
    root.append(&header);

    let mut field_widgets: Vec<(String, gtk::Widget)> = Vec::new();
    let mut first_widget: Option<gtk::Widget> = None;

    for field in &form.fields {
        let row = GtkBox::new(Orientation::Horizontal, 8);

        let label = Label::new(Some(&field_label(field)));
        label.set_width_chars(14);
        label.set_xalign(1.0);
        row.append(&label);

        let widget = form_widget(field);

        if first_widget.is_none() {
            first_widget = Some(widget.clone());
        }

        crate::ui::a11y::labelled_by(&widget, &label);
        row.append(&widget);
        root.append(&row);
        field_widgets.push((field.name.clone(), widget));
    }

    if form.fields.iter().any(|field| field.required) {
        let note = Label::new(Some("* required"));
        note.add_css_class("result-subtitle");
        note.set_xalign(1.0);
        root.append(&note);
    }

    let error = crate::ui::panels::panel_error_label();
    root.append(&error);

    let btn_row = GtkBox::new(Orientation::Horizontal, 8);
    btn_row.set_halign(gtk::Align::End);
    btn_row.set_margin_top(8);
    let cancel_btn = Button::with_label("Cancel");
    let submit_btn = Button::builder().label("Run").build();
    submit_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&submit_btn);
    root.append(&btn_row);

    panel.set_child(Some(&root));

    let on_submit: Rc<dyn Fn(Action, HashMap<String, String>)> = Rc::new(on_submit);
    let form_fields = form.fields.clone();

    let close = super::widgets::panel_closer(&panel);
    let submit: Rc<dyn Fn()> = {
        let close = close.clone();
        let action = action.clone();
        let field_widgets = field_widgets.clone();
        let form_fields = form_fields.clone();
        let on_submit = Rc::clone(&on_submit);
        let error = error.clone();
        Rc::new(move || {
            let values = collect_form_values(&field_widgets, &form_fields);
            if let Some(missing) = missing_required(&form_fields, &values) {
                crate::ui::panels::show_panel_error(&error, &format!("{missing} is required"));
                if let Some((_, widget)) = field_widgets.iter().find(|(name, _)| *name == missing) {
                    widget.grab_focus();
                }
                return;
            }
            on_submit(action.clone(), values);
            close();
        })
    };

    {
        let submit = Rc::clone(&submit);
        submit_btn.connect_clicked(move |_| submit());
    }
    {
        let close = close.clone();
        cancel_btn.connect_clicked(move |_| close());
    }

    {
        let panel_keys = panel.downgrade();
        let submit = Rc::clone(&submit);
        let key_controller = EventControllerKey::new();
        key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        key_controller.connect_key_pressed(move |_, key, _, _| {
            let panel = panel_keys.upgrade();
            let focused = panel.as_ref().and_then(gtk::prelude::RootExt::focus);
            let on_control = focused.is_some_and(|focused| {
                focused.is::<DropDown>() || focused.is::<CheckButton>() || focused.is::<Button>()
            });
            let in_popover = panel
                .as_ref()
                .is_some_and(crate::ui::widgets::focus_in_popover);
            match form_key(key, on_control, in_popover) {
                FormKey::Close => {
                    close();
                    glib::Propagation::Stop
                }
                FormKey::Submit => {
                    submit();
                    glib::Propagation::Stop
                }
                FormKey::Pass => glib::Propagation::Proceed,
            }
        });
        panel.add_controller(key_controller);
    }

    if let Some(w) = first_widget {
        w.grab_focus();
    }
    panel.present();
}

/// A required field says so where the eye and the screen reader are.
fn field_label(field: &ActionFormField) -> String {
    if field.required {
        format!("{} *", field.name)
    } else {
        field.name.clone()
    }
}

/// What the form's own key handler does with a key.
#[derive(Debug, PartialEq, Eq)]
enum FormKey {
    Close,
    Submit,
    /// Left to the focused widget.
    Pass,
}

/// R2.2 / UI3-4: a focused toggle, drop-down or button gets Return itself, and
/// an open drop-down list also gets Esc, so it closes before the form does.
fn form_key(key: gdk::Key, on_control: bool, in_popover: bool) -> FormKey {
    match key {
        _ if in_popover => FormKey::Pass,
        gdk::Key::Escape => FormKey::Close,
        gdk::Key::Return | gdk::Key::KP_Enter if !on_control => FormKey::Submit,
        _ => FormKey::Pass,
    }
}

fn missing_required(
    form_fields: &[ActionFormField],
    values: &HashMap<String, String>,
) -> Option<String> {
    form_fields.iter().find_map(|field| {
        if !field.required {
            return None;
        }
        match field.kind {
            CommandArgumentKind::Bool => None,
            _ => {
                let value = values.get(&field.name).map(String::as_str).unwrap_or("");
                value.trim().is_empty().then(|| field.name.clone())
            }
        }
    })
}

fn form_widget(field: &ActionFormField) -> gtk::Widget {
    match field.kind {
        CommandArgumentKind::Bool => {
            // The row already prints the field name; a labelled checkbox would
            // repeat it.
            CheckButton::builder()
                .active(
                    field.current_value == "true"
                        || field.current_value == "1"
                        || field.current_value == "yes",
                )
                .build()
                .upcast()
        }
        CommandArgumentKind::Enum if !field.options.is_empty() => {
            let options: Vec<&str> = field.options.iter().map(String::as_str).collect();
            let string_list = StringList::new(&options);
            let selected = field
                .options
                .iter()
                .position(|o| o == &field.current_value)
                .unwrap_or(0) as u32;
            let dropdown = DropDown::new(Some(string_list), gtk::Expression::NONE);
            dropdown.set_selected(selected);
            dropdown.set_hexpand(true);
            dropdown.upcast()
        }
        _ => {
            let entry = Entry::builder()
                .placeholder_text(&field.name)
                .text(&field.current_value)
                .hexpand(true)
                .build();
            entry.add_css_class("search-entry");
            entry.upcast()
        }
    }
}

fn collect_form_values(
    field_widgets: &[(String, gtk::Widget)],
    form_fields: &[ActionFormField],
) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for (name, widget) in field_widgets {
        let value = if let Some(checkbox) = widget.downcast_ref::<CheckButton>() {
            if checkbox.is_active() {
                "true"
            } else {
                "false"
            }
            .to_string()
        } else if let Some(dropdown) = widget.downcast_ref::<DropDown>() {
            form_fields
                .iter()
                .find(|field| &field.name == name)
                .and_then(|field| field.options.get(dropdown.selected() as usize))
                .cloned()
                .unwrap_or_default()
        } else if let Some(entry) = widget.downcast_ref::<Entry>() {
            entry.text().to_string()
        } else {
            String::new()
        };
        values.insert(name.clone(), value);
    }
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::CommandArgumentKind;

    fn field(name: &str, kind: CommandArgumentKind, required: bool) -> ActionFormField {
        ActionFormField {
            name: name.to_string(),
            kind,
            required,
            default: String::new(),
            options: Vec::new(),
            current_value: String::new(),
            percent_encoded: false,
        }
    }

    #[test]
    fn an_open_drop_down_list_gets_return_and_escape_before_the_form() {
        for key in [gdk::Key::Return, gdk::Key::Escape] {
            assert_eq!(form_key(key, false, true), FormKey::Pass, "{key:?}");
        }
        assert_eq!(form_key(gdk::Key::Return, false, false), FormKey::Submit);
        assert_eq!(form_key(gdk::Key::Return, true, false), FormKey::Pass);
        assert_eq!(form_key(gdk::Key::Escape, true, false), FormKey::Close);
    }

    #[test]
    fn a_required_argument_that_is_missing_is_named() {
        let fields = vec![
            field("target", CommandArgumentKind::Text, true),
            field("verbose", CommandArgumentKind::Bool, true),
        ];
        let mut values = HashMap::new();
        values.insert("target".to_string(), "  ".to_string());
        values.insert("verbose".to_string(), "false".to_string());
        assert_eq!(
            missing_required(&fields, &values),
            Some("target".to_string())
        );

        values.insert("target".to_string(), "example.com".to_string());
        assert_eq!(missing_required(&fields, &values), None);
    }
}

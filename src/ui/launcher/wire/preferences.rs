//! The preferences view auto-saves (R1.1): a field is committed on Enter, on
//! focus-out or after a short pause, never on every keystroke.

use super::*;

/// How long a preference field waits after the last edit before saving.
const PREFERENCE_COMMIT_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(600);

/// What a saved preference needs for the running app to follow it. Any other
/// key is read where it is used, or says in its label that it needs a restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveApply {
    Stylesheet,
    NvidiaSmi,
}

fn live_apply(key: &str) -> Option<LiveApply> {
    match key {
        "ui_theme" | "ui_font_size" | "ui_density" | "ui_font_family" => {
            Some(LiveApply::Stylesheet)
        }
        "gpu_nvidia_smi" => Some(LiveApply::NvidiaSmi),
        _ => None,
    }
}

/// Call only once `value` is saved: the stylesheet is built from the file.
fn apply_live(key: &str, value: &str) {
    match live_apply(key) {
        Some(LiveApply::Stylesheet) => crate::ui::install_css(),
        Some(LiveApply::NvidiaSmi) => {
            crate::services::poll_cache::set_nvidia_smi(value == "true");
        }
        None => {}
    }
}

/// Commits one preference field's edits: marks it dirty on `changed`, writes
/// the value on Enter, on focus-out or after `PREFERENCE_COMMIT_DEBOUNCE`.
struct PreferenceFieldCommit {
    key: String,
    field: Entry,
    window: ApplicationWindow,
    launcher: Rc<RefCell<Zeshicast>>,
    status_strip: crate::ui::StatusStrip,
    dirty: std::cell::Cell<bool>,
    suppress: std::cell::Cell<bool>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl PreferenceFieldCommit {
    fn disarm(&self) {
        if let Some(timer) = self.timer.borrow_mut().take() {
            timer.remove();
        }
    }

    /// Puts the stored value back without arming another commit.
    fn revert_to(&self, value: &str) {
        self.suppress.set(true);
        self.field.set_text(value);
        self.suppress.set(false);
    }

    fn arm_debounce(self: &Rc<Self>) {
        self.disarm();
        let state = Rc::clone(self);
        let id = glib::timeout_add_local_once(PREFERENCE_COMMIT_DEBOUNCE, move || {
            // A one-shot source is already gone when it fires; only forget it.
            state.timer.borrow_mut().take();
            state.commit();
        });
        *self.timer.borrow_mut() = Some(id);
    }

    fn commit(self: &Rc<Self>) {
        self.disarm();
        self.dirty.set(false);
        let key = self.key.clone();
        let current = self
            .launcher
            .borrow()
            .get_preferences()
            .get(&key)
            .cloned()
            .unwrap_or_default();
        let typed = self.field.text().to_string();
        let value = match crate::app::validated_preference_value(&key, &typed) {
            Ok(value) => value,
            Err(message) => {
                self.revert_to(&current);
                crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &message);
                return;
            }
        };
        if value == current {
            if typed != value {
                self.revert_to(&value);
            }
            return;
        }
        if key == "clipboard_retention"
            && let Ok(retention) = value.parse::<usize>()
        {
            let entries = self.launcher.borrow().clipboard_history.len();
            if retention < entries {
                // Ask first; Cancel leaves the stored value (and the field,
                // which is reverted before the panel opens) untouched.
                self.revert_to(&current);
                let key = key.clone();
                let value = value.clone();
                let launcher = Rc::clone(&self.launcher);
                let status_strip = self.status_strip.clone();
                let state = Rc::clone(self);
                crate::ui::show_confirmation_panel(
                    &self.window,
                    &format!(
                        "Delete {} oldest clipboard {}?",
                        entries - retention,
                        if entries - retention == 1 {
                            "entry"
                        } else {
                            "entries"
                        }
                    ),
                    &format!(
                        "Lowering the retention keeps {retention} of {entries}; the rest cannot be restored."
                    ),
                    "Delete entries",
                    move || {
                        let outcome = launcher
                            .borrow_mut()
                            .update_preference(key.clone(), value.clone());
                        match outcome {
                            // The field was reverted before the panel opened;
                            // it shows the confirmed value again.
                            Ok(_) => state.revert_to(&value),
                            Err(error) => {
                                let path = launcher.borrow().config_dir().join("preferences.toml");
                                crate::ui::show_toast_osd(
                                    None,
                                    crate::ui::ToastKind::Error,
                                    &format!("Could not save {key} to {}: {error}", path.display()),
                                );
                            }
                        }
                        apply_status_strip_preferences(&status_strip, &launcher);
                    },
                );
                return;
            }
        }
        // Bound first: the Err arm reads the launcher's config dir, which
        // panicked while the match still held the mutable borrow.
        let outcome = self
            .launcher
            .borrow_mut()
            .update_preference(key.clone(), value.clone());
        match outcome {
            Ok(_) => {
                if typed != value {
                    self.revert_to(&value);
                }
                apply_live(&key, &value);
            }
            Err(error) => {
                self.revert_to(&current);
                let path = self.launcher.borrow().config_dir().join("preferences.toml");
                crate::ui::show_toast_osd(
                    None,
                    crate::ui::ToastKind::Error,
                    &format!("Could not save {key} to {}: {error}", path.display()),
                );
            }
        }
        apply_status_strip_preferences(&self.status_strip, &self.launcher);
    }
}

/// Commits every field still waiting on its debounce. Closing the palette in
/// the 600 ms window would otherwise drop the edit (a non-daemon window exits).
fn flush_pending(fields: &[Rc<PreferenceFieldCommit>]) {
    for state in fields {
        if state.dirty.get() {
            state.commit();
        }
    }
}

fn wire_preference_field(
    key: &str,
    field: &Entry,
    window: &ApplicationWindow,
    launcher: &Rc<RefCell<Zeshicast>>,
    status_strip: &crate::ui::StatusStrip,
) -> Rc<PreferenceFieldCommit> {
    let state = Rc::new(PreferenceFieldCommit {
        key: key.to_string(),
        field: field.clone(),
        window: window.clone(),
        launcher: Rc::clone(launcher),
        status_strip: status_strip.clone(),
        dirty: std::cell::Cell::new(false),
        suppress: std::cell::Cell::new(false),
        timer: RefCell::new(None),
    });
    {
        let state = Rc::clone(&state);
        field.connect_changed(move |_| {
            if state.suppress.get() {
                return;
            }
            state.dirty.set(true);
            state.arm_debounce();
        });
    }
    {
        let state = Rc::clone(&state);
        field.connect_activate(move |_| {
            if state.dirty.get() {
                state.commit();
            }
        });
    }
    {
        let focus = gtk::EventControllerFocus::new();
        let state = Rc::clone(&state);
        focus.connect_leave(move |_| {
            if state.dirty.get() {
                state.commit();
            }
        });
        field.add_controller(focus);
    }
    state
}

pub(crate) fn wire(ctx: &LauncherContext) {
    let pending = Rc::new(RefCell::new(Vec::<Rc<PreferenceFieldCommit>>::new()));
    // Auto-save (R1.1): no Save button, but a field is not written on every
    // keystroke. `changed` only marks it dirty; the value is committed on
    // Enter, on focus-out, or after a short pause. Otherwise typing "500" over
    // "100" saves "5" on the way and prunes the clipboard history.
    // Controls (Switch/Scale/Spin/toggle pills) all funnel their value into the
    // bound entry, so the debounce covers every control type. Initial values
    // are set before this wiring, so no spurious save on open.
    for (key, field) in &ctx.views.preferences_view.fields {
        pending.borrow_mut().push(wire_preference_field(
            key,
            field,
            &ctx.window,
            &ctx.launcher,
            &ctx.status_strip,
        ));
    }
    // Hiding (daemon mode) and closing (one-shot mode) both flush: the
    // debounce timer would not survive the process exit.
    {
        let pending = Rc::clone(&pending);
        ctx.window
            .connect_hide(move |_| flush_pending(&pending.borrow()));
    }
    ctx.window.connect_close_request(move |_| {
        flush_pending(&pending.borrow());
        glib::Propagation::Proceed
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appearance_keys_and_the_gpu_switch_apply_without_a_restart() {
        for key in ["ui_theme", "ui_font_size", "ui_density", "ui_font_family"] {
            assert_eq!(live_apply(key), Some(LiveApply::Stylesheet), "{key}");
        }
        assert_eq!(live_apply("gpu_nvidia_smi"), Some(LiveApply::NvidiaSmi));
        // The renderer is chosen before GTK starts; its label says so.
        for key in ["ui_renderer", "ui_hints", "clipboard_retention"] {
            assert_eq!(live_apply(key), None, "{key}");
        }
    }
}

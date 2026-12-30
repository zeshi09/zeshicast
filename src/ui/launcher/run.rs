//! Running a selected action: confirmation, the JSON-command round trip, the
//! secondary actions and the form panel (P5.2).

use super::*;

pub(crate) fn show_form_for_action(ctx: &LauncherContext, action: Action) {
    // P1.2: confirm *before* showing the form, so the user does not fill in
    // arguments only to have the submission refused afterwards.
    if action.risk.requires_confirmation() {
        let risk = action.risk;
        let words = confirm_words(&action, risk);
        let detail = action_confirmation_detail(&action);
        let form_ctx = ctx.clone();
        let audited = action.clone();
        crate::ui::confirm_action_panel(
            &ctx.window,
            &audited,
            &words.title,
            &detail,
            &words.button,
            move || {
                present_form_panel(&form_ctx, action.clone());
            },
        );
        return;
    }

    present_form_panel(ctx, action);
}

fn present_form_panel(ctx: &LauncherContext, action: Action) {
    let parent_window = ctx.window.clone();
    let ctx = ctx.clone();

    crate::ui::show_form_panel(&parent_window, action, move |action, values| {
        if action.category == "Script" || action.script_mode().is_some() {
            let args: Vec<String> = if let Some(form) = action.form_data() {
                form.fields
                    .iter()
                    .map(|f| {
                        let val = values.get(&f.name).cloned().unwrap_or_default();
                        if f.percent_encoded {
                            crate::action::percent_encode(&val)
                        } else {
                            val
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            execute_script_action(&ctx, action, args);
        } else {
            let outcome = ctx
                .launcher
                .borrow_mut()
                .run_form_action_confirmed_outcome(&action, values);
            refresh_results(
                &ctx.launcher,
                &ctx.results,
                &ctx.list,
                ctx.entry.text().as_str(),
                Some(&ctx.result_counter),
            );
            finish_interaction(&ctx.window, &ctx.hold);
            report_outcome(outcome);
        }
    });
}

pub(crate) fn run_json_command_action_or_confirm(
    window: &ApplicationWindow,
    entry: &Entry,
    list: &ListBox,
    results: &Rc<RefCell<Results>>,
    launcher: &Rc<RefCell<Zeshicast>>,
    action: Action,
) {
    if !action.risk.requires_confirmation() {
        run_json_command_action_async(entry, list, results, launcher, action);
        return;
    }

    let risk = action.risk;
    let words = confirm_words(&action, risk);
    let detail = action_confirmation_detail(&action);
    let entry = entry.clone();
    let list = list.clone();
    let results = Rc::clone(results);
    let launcher = Rc::clone(launcher);
    let audited = action.clone();
    crate::ui::confirm_action_panel(
        window,
        &audited,
        &words.title,
        &detail,
        &words.button,
        move || {
            run_json_command_action_async(&entry, &list, &results, &launcher, action.clone());
        },
    );
}

thread_local! {
    /// The newest JSON command run: two runs of the same query look alike, and
    /// a slower older one must not replace the newer one's results.
    static JSON_RUNS: crate::ui::worker::Generation = Default::default();
}

fn run_json_command_action_async(
    entry: &Entry,
    list: &ListBox,
    results: &Rc<RefCell<Results>>,
    launcher: &Rc<RefCell<Zeshicast>>,
    action: Action,
) {
    let Some(command) = action.json_command_data().cloned() else {
        return;
    };
    // The command runs here, not through `action::execute`, so log it here.
    action.audit_ran();
    let query = entry.text().to_string();
    set_raw_result_actions(
        results,
        list,
        vec![
            Action::new(
                &action.category,
                format!("Running {}…", action.title),
                ActionKind::None,
                action.score,
            )
            .with_icon("view-refresh-symbolic"),
        ],
        &query,
        "No JSON results",
        launcher,
    );

    let entry = entry.clone();
    let list = list.clone();
    let results = Rc::clone(results);
    let launcher = Rc::clone(launcher);
    let run = JSON_RUNS.with(crate::ui::worker::Generation::begin);
    crate::ui::worker::spawn_blocking_then(
        move || crate::search::commands::run_json_command_actions(&command),
        move |actions| {
            let latest = JSON_RUNS.with(|runs| runs.is_current(run));
            if latest && entry.text().as_str() == query {
                set_raw_result_actions(
                    &results,
                    &list,
                    actions,
                    &query,
                    "No JSON results",
                    &launcher,
                );
            }
        },
    );
}

pub(crate) fn run_action_or_confirm(
    window: &ApplicationWindow,
    launcher: &Rc<RefCell<Zeshicast>>,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    action: Action,
) {
    // Q1.3: Enter on a clipboard/snippet row pastes into the window the
    // palette was opened over. Hide first so focus can return to it.
    if launcher.borrow().enter_pastes(&action) {
        paste_clipboard_row(window, hold, launcher, &action, false);
        return;
    }

    if !action.risk.requires_confirmation() {
        finish_interaction(window, hold);
        if action.category == "Window" {
            let action_clone = action.clone();
            let launcher_clone = Rc::clone(launcher);
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(50), move || {
                let outcome = launcher_clone
                    .borrow_mut()
                    .run_action_outcome(&action_clone);
                report_outcome(outcome);
            });
        } else {
            let outcome = launcher.borrow_mut().run_action_outcome(&action);
            report_outcome(outcome);
        }
        return;
    }

    let risk = action.risk;
    let words = confirm_words(&action, risk);
    let detail = action_confirmation_detail(&action);
    let launcher = Rc::clone(launcher);
    let hold = Rc::clone(hold);
    let finish_window = window.clone();
    let audited = action.clone();
    crate::ui::confirm_action_panel(
        window,
        &audited,
        &words.title,
        &detail,
        &words.button,
        move || {
            finish_interaction(&finish_window, &hold);
            if action.category == "Window" {
                let action_clone = action.clone();
                let launcher_clone = Rc::clone(&launcher);
                gtk::glib::timeout_add_local_once(
                    std::time::Duration::from_millis(50),
                    move || {
                        let outcome = launcher_clone
                            .borrow_mut()
                            .run_action_confirmed_outcome(&action_clone);
                        report_outcome(outcome);
                    },
                );
            } else {
                let outcome = launcher.borrow_mut().run_action_confirmed_outcome(&action);
                report_outcome(outcome);
            }
        },
    );
}

// R3.1: runs a fixed helper command and reports a failure as an error toast
// instead of dropping it.
pub(crate) fn run_command_request<I, S>(program: &str, args: I)
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    report_outcome(crate::action::execute_outcome(
        crate::action::ExecutionRequest::Command(crate::action::ProcessCommand::new(
            program,
            args.into_iter()
                .map(|arg| arg.as_ref().to_string())
                .collect(),
        )),
        &crate::action::ExecutionTicket::confirmed(),
    ));
}

// R3.1: shell counterpart of run_command_request.
pub(crate) fn run_shell_request(command: &str) {
    report_outcome(crate::action::execute_outcome(
        crate::action::ExecutionRequest::Shell {
            command: crate::action::ShellCommand::new(command),
        },
        &crate::action::ExecutionTicket::confirmed(),
    ));
}

/// R2.7: like `run_secondary_action_or_confirm`, but for secondary actions
/// that leave the palette (Run, Open Containing Folder, Run in Terminal):
/// the palette hides before the action runs, exactly as `run_action_or_confirm`
/// does for Enter on a result row, so focus returns to the previous window.
pub(crate) fn run_secondary_action_and_close(
    window: &ApplicationWindow,
    launcher: &Rc<RefCell<Zeshicast>>,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    action: Action,
    kind: SecondaryActionKind,
) {
    let risk = secondary_action_risk(&action, kind);
    if !risk.requires_confirmation() {
        finish_interaction(window, hold);
        run_secondary_action(launcher, &action, kind);
        return;
    }

    let words = confirm_words(&action, risk);
    let detail = secondary_action_confirmation_detail(&action, kind);
    let launcher = Rc::clone(launcher);
    let hold = Rc::clone(hold);
    let finish_window = window.clone();
    let audited = action.clone();
    crate::ui::confirm_action_panel(
        window,
        &audited,
        &words.title,
        &detail,
        &words.button,
        move || {
            finish_interaction(&finish_window, &hold);
            run_secondary_action_confirmed(&launcher, &action, kind);
        },
    );
}

pub(crate) fn run_secondary_action_or_confirm<F>(
    window: &ApplicationWindow,
    launcher: &Rc<RefCell<Zeshicast>>,
    action: Action,
    kind: SecondaryActionKind,
    on_done: F,
) where
    F: Fn() + 'static,
{
    let risk = secondary_action_risk(&action, kind);
    if !risk.requires_confirmation() {
        run_secondary_action(launcher, &action, kind);
        on_done();
        return;
    }

    let words = confirm_words(&action, risk);
    let detail = secondary_action_confirmation_detail(&action, kind);
    let launcher = Rc::clone(launcher);
    let audited = action.clone();
    crate::ui::confirm_action_panel(
        window,
        &audited,
        &words.title,
        &detail,
        &words.button,
        move || {
            run_secondary_action_confirmed(&launcher, &action, kind);
            on_done();
        },
    );
}

// R3.1: secondary-action counterpart of report_outcome.
pub(crate) fn report_secondary_outcome(outcome: std::io::Result<crate::app::SecondaryOutcome>) {
    match outcome {
        Ok(crate::app::SecondaryOutcome::Ran(outcome)) => report_outcome(outcome),
        Ok(crate::app::SecondaryOutcome::NeedsConfirmation(_)) => {}
        Err(error) => {
            crate::ui::show_toast_osd(
                None,
                crate::ui::ToastKind::Error,
                &format!("Could not run the action: {error}"),
            );
        }
    }
}

// R3.1: runs a secondary action and reports its outcome (used by the and_close
// path that already hid the palette).
pub(crate) fn run_secondary_action(
    launcher: &Rc<RefCell<Zeshicast>>,
    action: &Action,
    kind: SecondaryActionKind,
) {
    let outcome = launcher
        .borrow_mut()
        .run_secondary_action_outcome(action, kind);
    if let Some(message) = secondary_success_message(kind, &outcome) {
        crate::ui::show_toast_osd(None, crate::ui::ToastKind::Success, message);
    }
    report_secondary_outcome(outcome);
}

/// The success toast a secondary action earns, decided by what it did: the
/// caller's `on_done` runs after a failure too and must not claim anything.
fn secondary_success_message(
    kind: SecondaryActionKind,
    outcome: &std::io::Result<crate::app::SecondaryOutcome>,
) -> Option<&'static str> {
    let ran = matches!(
        outcome,
        Ok(crate::app::SecondaryOutcome::Ran(
            crate::action::Outcome::Ok(_)
        ))
    );
    (ran && kind == SecondaryActionKind::CopyHotkeyBinding).then_some("Hotkey binding copied")
}

fn run_secondary_action_confirmed(
    launcher: &Rc<RefCell<Zeshicast>>,
    action: &Action,
    kind: SecondaryActionKind,
) {
    let outcome = launcher
        .borrow_mut()
        .run_secondary_action_confirmed_outcome(action, kind);
    report_secondary_outcome(outcome);
}

fn secondary_action_confirmation_detail(action: &Action, kind: SecondaryActionKind) -> String {
    match kind {
        SecondaryActionKind::DeleteClipboardItem => {
            // A preview: an image entry's value is its cache path.
            let value = action.value();
            let preview =
                if crate::services::clipboard_store::clipboard_image_path(&value).is_some() {
                    "Image".to_string()
                } else {
                    crate::search::clipboard::clipboard_preview(&value)
                };
            format!("Removes this entry from the clipboard history:\n{preview}")
        }
        SecondaryActionKind::ClearClipboardHistory => {
            "This clears all local clipboard history stored by Zeshicast.".to_string()
        }
        _ => action_confirmation_detail(action),
    }
}

pub(crate) fn clear_clipboard_history_or_confirm<F>(
    window: &ApplicationWindow,
    launcher: &Rc<RefCell<Zeshicast>>,
    on_done: F,
) where
    F: Fn() + 'static,
{
    run_secondary_action_or_confirm(
        window,
        launcher,
        clipboard_item_action(""),
        SecondaryActionKind::ClearClipboardHistory,
        on_done,
    );
}

/// Builds a synthetic Clipboard-category action so clipboard secondary kinds
/// route through the shared confirmation panel and app-level choke point.
pub(crate) fn clipboard_item_action(value: &str) -> Action {
    Action::new(
        "Clipboard",
        value.to_string(),
        ActionKind::Copy(value.to_string()),
        0,
    )
}

/// Paste a clipboard or snippet row into the window the palette was opened
/// over. A clipboard entry with a stored original format (HTML, files) goes
/// back in it, offered while our window still has focus; `plain_only`, or a
/// refused offer, pastes the text (Q6.4).
pub(crate) fn paste_clipboard_row(
    window: &ApplicationWindow,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    launcher: &Rc<RefCell<Zeshicast>>,
    action: &Action,
    plain_only: bool,
) {
    let offered = !plain_only
        && action.category == "Clipboard"
        && launcher
            .borrow()
            .clipboard_format(&action.value())
            .is_some_and(|(mime, data)| {
                crate::ui::clipboard_capture::offer_rich_clipboard(&mime, &data, &action.value())
            });
    finish_interaction(window, hold);
    let outcome = if offered {
        launcher.borrow_mut().paste_offered(action)
    } else {
        launcher.borrow_mut().paste_action(action)
    };
    match outcome {
        crate::app::PasteOutcome::Pasted => {}
        crate::app::PasteOutcome::CopiedOnly => {
            crate::ui::show_toast_osd(
                None,
                crate::ui::ToastKind::Success,
                "Copied — install wtype to paste automatically",
            );
        }
        crate::app::PasteOutcome::Failed(reason) => {
            crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &reason);
        }
    }
}

pub(crate) fn copy_selected(list: &ListBox, results: &Rc<RefCell<Results>>) {
    if let Some(action) = selected_action(list, results) {
        match action.copy_value() {
            crate::action::Outcome::Ok(_) => {
                crate::ui::show_toast_osd(
                    None,
                    crate::ui::ToastKind::Success,
                    "Copied to clipboard",
                );
            }
            crate::action::Outcome::Failed(reason) | crate::action::Outcome::Denied(reason) => {
                crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &reason);
            }
        }
    }
}

pub(crate) fn run_secondary_for_selected(
    launcher: &Rc<RefCell<Zeshicast>>,
    list: &ListBox,
    results: &Rc<RefCell<Results>>,
    kind: SecondaryActionKind,
) {
    if let Some(action) = selected_action(list, results) {
        let available = launcher
            .borrow()
            .available_secondary_actions(&action)
            .into_iter()
            .any(|secondary| secondary.kind == kind);
        if !available {
            return;
        }

        let outcome = launcher
            .borrow_mut()
            .run_secondary_action_outcome(&action, kind);
        if kind == SecondaryActionKind::CopyValue
            && let Ok(crate::app::SecondaryOutcome::Ran(crate::action::Outcome::Ok(_))) = outcome
        {
            crate::ui::show_toast_osd(None, crate::ui::ToastKind::Success, "Copied to clipboard");
            return;
        }
        report_secondary_outcome(outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::Outcome;
    use crate::app::SecondaryOutcome;

    #[test]
    fn a_copied_binding_is_claimed_only_when_it_was_copied() {
        let kind = SecondaryActionKind::CopyHotkeyBinding;
        let ran = |outcome| Ok(SecondaryOutcome::Ran(outcome));
        assert_eq!(
            secondary_success_message(kind, &ran(Outcome::Ok(String::new()))),
            Some("Hotkey binding copied")
        );
        assert_eq!(
            secondary_success_message(kind, &ran(Outcome::Failed(String::new()))),
            None
        );
        assert_eq!(
            secondary_success_message(kind, &Err(std::io::Error::other("no command id"))),
            None
        );
        assert_eq!(
            secondary_success_message(SecondaryActionKind::Pin, &ran(Outcome::Ok(String::new()))),
            None
        );
    }
}

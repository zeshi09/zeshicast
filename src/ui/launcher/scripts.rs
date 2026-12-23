//! Script actions: capturing their stdout and dispatching the run (P5.2).

use super::*;

/// R3.5: what one script run produced beyond its stdout. A non-zero exit
/// code, stderr or a timeout is a failure the user must see, not a silent
/// close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptCapture {
    pub(crate) stdout: String,
    pub(crate) stderr: String,
    pub(crate) exit_code: Option<i32>,
    pub(crate) timed_out: bool,
}

impl ScriptCapture {
    pub(crate) fn from_run(run: crate::search::scripts::ScriptRun) -> Self {
        Self {
            stdout: run.stdout,
            stderr: run.stderr,
            exit_code: run.exit_code,
            timed_out: run.timed_out,
        }
    }

    /// A failed spawn (no exit code), a timeout, a non-zero exit or any
    /// stderr output means the run needs the result view instead of a silent
    /// close.
    pub(crate) fn failed(&self) -> bool {
        self.timed_out || self.exit_code != Some(0) || !self.stderr.trim().is_empty()
    }
}

/// Outcome of the capture path for a Script action. Distinguishes "the script
/// already ran" (must never be spawned again — that was the P0-3
/// double-execution bug) from "nothing was ever executed" (the caller may fall
/// back to a plain confirmed spawn).
pub(crate) enum ScriptCaptureOutcome {
    NotCapturable,
    Ran(ScriptCapture),
}

/// Apply the outcome of an off-thread script capture run. Only the run that
/// still owns the view may change it or close the window (R3.5 token).
fn finish_script_run(
    outcome: ScriptCaptureOutcome,
    token: u64,
    script_output_view: &crate::ui::ScriptOutputView,
    action: &Action,
    launcher: &Rc<RefCell<Zeshicast>>,
    window: &ApplicationWindow,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
) {
    match outcome {
        ScriptCaptureOutcome::Ran(capture) => {
            let owned = if capture.failed() {
                crate::ui::fail_script_output(
                    script_output_view,
                    token,
                    &action.title,
                    capture.exit_code,
                    capture.timed_out,
                    &capture.stderr,
                    &capture.stdout,
                )
            } else if capture.stdout.trim().is_empty() {
                // The script already executed once; spawning it again would
                // run it twice. Close only when this run still owns the view.
                if !crate::ui::script_output_run_is(script_output_view, token) {
                    return;
                }
                finish_interaction(window, hold);
                true
            } else {
                crate::ui::finish_script_output(
                    script_output_view,
                    token,
                    &action.title,
                    &capture.stdout,
                )
            };
            let _ = owned;
        }
        ScriptCaptureOutcome::NotCapturable => {
            // The script vanished after the check in `dispatch_script_run`.
            run_uncaptured(launcher, action);
            if crate::ui::script_output_run_is(script_output_view, token) {
                finish_interaction(window, hold);
            }
        }
    }
}

/// Run a Script action's executable synchronously (call from a worker thread)
/// and classify its result for the capture path.
#[cfg(test)]
pub(crate) fn run_script_capture(action: &Action) -> ScriptCaptureOutcome {
    run_script_capture_with_args(action, &[])
}

/// What the capture path would run for a Script action, with the arguments the
/// action brings itself. `None`: there is nothing to capture (a shell line, a
/// script that is gone) and the action runs the ordinary way.
fn capture_target(action: &Action) -> Option<(&std::path::Path, &[String])> {
    // A program with its own arguments (a unit's journal, Q7.4): run it from
    // PATH as given instead of treating it as a script file.
    if let ActionKind::Command(cmd) = &action.kind
        && !cmd.args.is_empty()
    {
        return Some((std::path::Path::new(&cmd.program), &cmd.args));
    }
    let program = match &action.kind {
        ActionKind::Shell(cmd) => &cmd.command,
        ActionKind::Form(form) => match &form.command {
            ActionFormCommand::Argv { program, .. } => program,
            ActionFormCommand::Shell(cmd) => cmd,
        },
        ActionKind::Command(cmd) => &cmd.program,
        _ => return None,
    };
    let path = std::path::Path::new(program);
    path.exists().then_some((path, &[]))
}

fn run_script_capture_with_args(action: &Action, args: &[String]) -> ScriptCaptureOutcome {
    let Some((path, own_args)) = capture_target(action) else {
        return ScriptCaptureOutcome::NotCapturable;
    };
    let mut all = own_args.to_vec();
    all.extend_from_slice(args);
    match crate::search::scripts::run_script_with_args(path, &all) {
        Ok(run) => ScriptCaptureOutcome::Ran(ScriptCapture::from_run(run)),
        // Executed with empty stdout (or the spawn failed after we attempted
        // it): the script was tried, so callers must never respawn it.
        Err(error) => ScriptCaptureOutcome::Ran(ScriptCapture {
            stdout: String::new(),
            stderr: error.to_string(),
            exit_code: None,
            timed_out: false,
        }),
    }
}

/// Run a Script action that has nothing to capture, and say why if it cannot.
fn run_uncaptured(launcher: &Rc<RefCell<Zeshicast>>, action: &Action) {
    // Bound first: showing the outcome must not happen under the borrow.
    let outcome = launcher.borrow_mut().run_action_confirmed_outcome(action);
    report_outcome(outcome);
}

/// Whether running a script asks for confirmation here. A script reached
/// through its form was already confirmed before the form opened, so only the
/// direct route (no form) asks.
fn script_run_needs_confirmation(requires_confirmation: bool, already_confirmed: bool) -> bool {
    requires_confirmation && !already_confirmed
}

/// Run a script reached directly (no form): confirm first when its risk asks.
pub(crate) fn execute_script_action_gated(ctx: &LauncherContext, action: Action) {
    if !script_run_needs_confirmation(action.risk.requires_confirmation(), false) {
        execute_script_action(ctx, action, Vec::new());
        return;
    }
    let mode = action
        .script_mode()
        .unwrap_or(crate::action::ScriptMode::FullOutput);
    let risk = action.risk;
    let title = format!("{}?", risk.label());
    let detail = action_confirmation_detail(&action);
    let run_ctx = ctx.clone();
    let audited = action.clone();
    crate::ui::confirm_action_panel(
        &ctx.window,
        &audited,
        &title,
        &detail,
        risk.confirm_label(),
        move || {
            dispatch_script_run(&run_ctx, &action, &[], mode);
        },
    );
}

/// Run a script whose confirmation (if any) already happened, for instance
/// before its form opened. A form with zero fields used to be confirmed again
/// here because its argument list was empty.
pub(crate) fn execute_script_action(ctx: &LauncherContext, action: Action, args: Vec<String>) {
    let mode = action
        .script_mode()
        .unwrap_or(crate::action::ScriptMode::FullOutput);
    dispatch_script_run(ctx, &action, &args, mode);
}

fn dispatch_script_run(
    ctx: &LauncherContext,
    action: &Action,
    args: &[String],
    mode: crate::action::ScriptMode,
) {
    let LauncherContext {
        window,
        launcher,
        hold,
        navigation,
        entry,
        action_bar,
        ..
    } = ctx;
    let script_output_view = &ctx.views.script_output_view;
    // In every mode: the capture threads below would just do nothing. This
    // path records the run and audits it itself.
    if capture_target(action).is_none() {
        run_uncaptured(launcher, action);
        finish_interaction(window, hold);
        return;
    }
    if let Err(error) = launcher.borrow_mut().record_recent(action) {
        log::warn!("failed to record recent script: {error}");
    }
    // Scripts run here rather than through `action::execute`; log them here.
    action.audit_ran();

    match mode {
        crate::action::ScriptMode::Silent => {
            let worker_action = action.clone();
            let worker_args = args.to_vec();
            let script_title = action.title.clone();
            std::thread::spawn(move || {
                if let ScriptCaptureOutcome::Ran(capture) =
                    run_script_capture_with_args(&worker_action, &worker_args)
                    && capture.failed()
                {
                    // Silent scripts still owe the user a reason for a
                    // non-zero exit (R3.5).
                    let message = script_failure_message(&script_title, &capture);
                    glib::idle_add_once(move || {
                        crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &message);
                    });
                }
            });
            finish_interaction(window, hold);
        }
        crate::action::ScriptMode::Compact => {
            let worker_action = action.clone();
            let worker_args = args.to_vec();
            let script_title = action.title.clone();
            std::thread::spawn(move || {
                let outcome = run_script_capture_with_args(&worker_action, &worker_args);
                let ScriptCaptureOutcome::Ran(capture) = outcome else {
                    return;
                };
                if capture.failed() {
                    let message = script_failure_message(&script_title, &capture);
                    glib::idle_add_once(move || {
                        crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &message);
                    });
                    return;
                }
                let trimmed = capture.stdout.trim();
                if trimmed.is_empty() {
                    return;
                }
                let text = trimmed.to_string();
                glib::idle_add_once(move || {
                    crate::services::notifications::push_notification(&script_title, &text, "", 0);
                    if !crate::services::notifications::is_dnd_enabled() {
                        crate::ui::show_notification_osd(None, &script_title, &text, "", "", 4500);
                    }
                });
            });
            finish_interaction(window, hold);
        }
        crate::action::ScriptMode::FullOutput | crate::action::ScriptMode::Inline => {
            let worker_action = action.clone();
            let worker_args = args.to_vec();
            // R3.5: the token marks this run as the owner of the view; a
            // result from an earlier run must not overwrite it.
            let token = show_script_output_view(
                navigation,
                entry,
                action_bar,
                script_output_view,
                &action.title,
            );
            let script_output_view = script_output_view.clone();
            let action = action.clone();
            let launcher = Rc::clone(launcher);
            let window = window.clone();
            let hold = Rc::clone(hold);
            crate::ui::worker::spawn_blocking_then(
                move || run_script_capture_with_args(&worker_action, &worker_args),
                move |outcome| {
                    finish_script_run(
                        outcome,
                        token,
                        &script_output_view,
                        &action,
                        &launcher,
                        &window,
                        &hold,
                    );
                },
            );
        }
    }
}

/// Short human reason for a failed run, used in toasts.
fn script_failure_message(title: &str, capture: &ScriptCapture) -> String {
    let reason = if capture.timed_out {
        "timed out".to_string()
    } else {
        match capture.exit_code {
            Some(code) => format!("exited with code {code}"),
            None => "could not run".to_string(),
        }
    };
    let stderr = capture.stderr.trim().lines().next().unwrap_or("");
    if stderr.is_empty() {
        format!("✗ {title} {reason}")
    } else {
        format!("✗ {title} {reason}: {stderr}")
    }
}

#[cfg(test)]
mod confirmation_tests {
    use super::*;

    #[test]
    fn only_a_program_that_can_be_captured_is() {
        let shell = |line: &str| {
            Action::new(
                "Script",
                "s",
                ActionKind::Shell(crate::action::ShellCommand::new(line)),
                0,
            )
        };
        assert!(capture_target(&shell("echo hello")).is_none());
        assert!(capture_target(&shell("/nonexistent/script.sh")).is_none());
        assert!(capture_target(&shell("/")).is_some());
        let journal = Action::new(
            "Script",
            "s",
            ActionKind::Command(crate::action::ProcessCommand::new(
                "journalctl",
                vec!["--user".to_string()],
            )),
            0,
        );
        assert!(capture_target(&journal).is_some(), "found on PATH");
    }

    #[test]
    fn a_confirmed_script_is_not_confirmed_again() {
        assert!(script_run_needs_confirmation(true, false));
        assert!(!script_run_needs_confirmation(true, true));
        assert!(!script_run_needs_confirmation(false, false));
    }
}

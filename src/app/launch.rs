//! Running an action and applying its consequences -- the policy from the
//! user's preferences, confirmation, and recording what the action did. The
//! execution point itself is `action.rs` (`execute`, `ExecutionTicket`); this is
//! what the model does around it (P5.3).

use super::*;

impl Zeshicast {
    pub fn run_action(&mut self, action: &Action) -> ExecutionDecision {
        self.run_action_with_policy(action, ExecutionPolicy::interactive())
    }

    pub fn run_action_confirmed(&mut self, action: &Action) -> ExecutionDecision {
        self.run_action_with_policy(action, ExecutionPolicy::confirmed())
    }

    fn run_action_with_policy(
        &mut self,
        action: &Action,
        policy: ExecutionPolicy,
    ) -> ExecutionDecision {
        let decision = action.run_with_policy(policy);
        if !matches!(decision, ExecutionDecision::RunNow) {
            return decision;
        }
        self.after_action_ran(action);
        decision
    }

    /// R3.1: like [`Self::run_action`], reporting what execution did as an
    /// [`Outcome`] the UI can show.
    pub fn run_action_outcome(&mut self, action: &Action) -> Outcome {
        self.run_action_outcome_with_policy(action, ExecutionPolicy::interactive())
    }

    /// R3.1: confirmed counterpart of [`Self::run_action_outcome`].
    pub fn run_action_confirmed_outcome(&mut self, action: &Action) -> Outcome {
        self.run_action_outcome_with_policy(action, ExecutionPolicy::confirmed())
    }

    fn run_action_outcome_with_policy(
        &mut self,
        action: &Action,
        policy: ExecutionPolicy,
    ) -> Outcome {
        let outcome = action.run_with_policy_outcome(policy);
        if matches!(outcome, Outcome::Ok(_)) {
            self.after_action_ran(action);
        }
        outcome
    }

    fn after_action_ran(&mut self, action: &Action) {
        if action.category == "Calculator"
            && let Some((expr, result)) = action.title.split_once(" = ")
        {
            self.record_calc(expr.trim(), result.trim());
        }
        if let Err(error) = self.record_recent(action) {
            log::warn!("failed to record recent action: {error}");
        }
    }

    /// Whether Enter on `action` should paste it into the previous window
    /// rather than only copy it (Q1.3): clipboard and snippet rows, unless
    /// the `clipboard_enter_action` preference says `copy`.
    pub fn enter_pastes(&self, action: &Action) -> bool {
        enter_pastes_value(&self.preferences, action)
    }

    /// Put `action`'s value on the clipboard and paste it with Ctrl+V into
    /// the window that regains focus. Without `wtype` the value is still
    /// copied and the caller is told so it can explain the missing step.
    pub fn paste_action(&mut self, action: &Action) -> PasteOutcome {
        // R3.1: a failed copy must not be reported as "Copied".
        if let Outcome::Failed(reason) = action.copy_value() {
            return PasteOutcome::Failed(reason);
        }
        let outcome = if is_wtype_available() && paste_via_wtype() {
            PasteOutcome::Pasted
        } else {
            PasteOutcome::CopiedOnly
        };
        if let Err(error) = self.record_recent(action) {
            log::warn!("failed to record recent action: {error}");
        }
        outcome
    }

    /// Send Ctrl+V for content the caller already put on the clipboard (a
    /// rich clipboard entry, Q6.4); [`Self::paste_action`] copies first.
    pub fn paste_offered(&mut self, action: &Action) -> PasteOutcome {
        let outcome = if is_wtype_available() && paste_via_wtype() {
            PasteOutcome::Pasted
        } else {
            PasteOutcome::CopiedOnly
        };
        if let Err(error) = self.record_recent(action) {
            log::warn!("failed to record recent action: {error}");
        }
        outcome
    }

    pub fn available_secondary_actions(&self, action: &Action) -> Vec<SecondaryAction> {
        use crate::action::ActionPanelSection as S;
        let can_type = is_wtype_available();
        let is_text_action = matches!(action.category.as_str(), "Snippet" | "Clipboard");
        let mut actions = vec![
            SecondaryAction::new(
                SecondaryActionKind::Run,
                action.primary_verb(self.enter_pastes(action)),
                "media-playback-start-symbolic",
                S::Primary,
            ),
            SecondaryAction::new(
                SecondaryActionKind::CopyValue,
                "Copy value",
                "edit-copy-symbolic",
                S::Primary,
            ),
        ];

        if is_text_action {
            // Offered without `wtype` too: it then degrades to a copy and
            // says why, instead of silently missing from the panel.
            actions.push(SecondaryAction::new(
                SecondaryActionKind::Paste,
                "Paste to active window",
                "edit-paste-symbolic",
                S::Primary,
            ));
        }

        // Q6.4: a rich copy (HTML, files) pastes in its original format; this
        // is the way to get only its text.
        if action.category == "Clipboard" && self.clipboard_format(&action.value()).is_some() {
            actions.push(SecondaryAction::new(
                SecondaryActionKind::PasteAsPlainText,
                "Paste as plain text",
                "edit-paste-symbolic",
                S::Primary,
            ));
        }

        if can_type && is_text_action {
            actions.push(SecondaryAction::new(
                SecondaryActionKind::TypeText,
                "Expand (type text)",
                "input-keyboard-symbolic",
                S::Primary,
            ));
        }

        if offers_run_in_terminal(action) {
            actions.push(SecondaryAction::new(
                SecondaryActionKind::RunInTerminal,
                "Run in terminal",
                "utilities-terminal-symbolic",
                S::Primary,
            ));
        }

        if self.command_ref_for(action).is_some() {
            actions.push(SecondaryAction::new(
                SecondaryActionKind::CopyHotkeyBinding,
                "Copy hotkey binding",
                "input-keyboard-symbolic",
                S::Manage,
            ));
        }

        if action.parent_dir().is_some() {
            actions.push(SecondaryAction::new(
                SecondaryActionKind::OpenParent,
                "Open containing folder",
                "folder-open-symbolic",
                S::Primary,
            ));
        }

        if action.category == "Clipboard" {
            actions.push(SecondaryAction::new(
                SecondaryActionKind::DeleteClipboardItem,
                "Delete clipboard entry",
                "edit-delete-symbolic",
                S::Clipboard,
            ));
            actions.push(SecondaryAction::new(
                SecondaryActionKind::ClearClipboardHistory,
                "Clear clipboard history",
                "edit-clear-symbolic",
                S::Danger,
            ));
        }

        if self.is_pinned(action) {
            actions.push(SecondaryAction::new(
                SecondaryActionKind::Unpin,
                "Unpin",
                "view-pin-symbolic",
                S::Manage,
            ));
        } else {
            actions.push(SecondaryAction::new(
                SecondaryActionKind::Pin,
                "Pin",
                "view-pin-symbolic",
                S::Manage,
            ));
        }

        actions
    }

    /// Runs a secondary action under an interactive policy. Risky secondary
    /// operations (`DeleteClipboardItem`, `ClearClipboardHistory`) are not
    /// executed and return `ExecutionDecision::NeedsConfirmation` instead.
    pub fn run_secondary_action(
        &mut self,
        action: &Action,
        secondary: SecondaryActionKind,
    ) -> io::Result<ExecutionDecision> {
        Ok(
            match self.run_secondary_action_outcome(action, secondary)? {
                SecondaryOutcome::NeedsConfirmation(risk) => {
                    ExecutionDecision::NeedsConfirmation(risk)
                }
                SecondaryOutcome::Ran(Outcome::Denied(reason)) => ExecutionDecision::Denied(reason),
                SecondaryOutcome::Ran(_) => ExecutionDecision::RunNow,
            },
        )
    }

    /// Runs a secondary action after the caller has obtained user
    /// confirmation for its risk.
    pub fn run_secondary_action_confirmed(
        &mut self,
        action: &Action,
        secondary: SecondaryActionKind,
    ) -> io::Result<ExecutionDecision> {
        Ok(
            match self.run_secondary_action_confirmed_outcome(action, secondary)? {
                SecondaryOutcome::NeedsConfirmation(risk) => {
                    ExecutionDecision::NeedsConfirmation(risk)
                }
                SecondaryOutcome::Ran(Outcome::Denied(reason)) => ExecutionDecision::Denied(reason),
                SecondaryOutcome::Ran(_) => ExecutionDecision::RunNow,
            },
        )
    }

    /// R3.1: what a secondary action actually did, for the UI to report.
    pub fn run_secondary_action_outcome(
        &mut self,
        action: &Action,
        secondary: SecondaryActionKind,
    ) -> io::Result<SecondaryOutcome> {
        self.run_secondary_action_outcome_with_confirmation(action, secondary, false)
    }

    /// R3.1: confirmed counterpart of [`Self::run_secondary_action_outcome`].
    pub fn run_secondary_action_confirmed_outcome(
        &mut self,
        action: &Action,
        secondary: SecondaryActionKind,
    ) -> io::Result<SecondaryOutcome> {
        self.run_secondary_action_outcome_with_confirmation(action, secondary, true)
    }

    fn run_secondary_action_outcome_with_confirmation(
        &mut self,
        action: &Action,
        secondary: SecondaryActionKind,
        confirmed: bool,
    ) -> io::Result<SecondaryOutcome> {
        let risk = crate::action::secondary_action_risk(action, secondary);
        if risk.requires_confirmation() && !confirmed {
            return Ok(SecondaryOutcome::NeedsConfirmation(risk));
        }
        let outcome = match secondary {
            SecondaryActionKind::Run => {
                let policy = if confirmed {
                    ExecutionPolicy::confirmed()
                } else {
                    ExecutionPolicy::interactive()
                };
                self.run_action_outcome_with_policy(action, policy)
            }
            SecondaryActionKind::CopyValue => action.copy_value(),
            SecondaryActionKind::CopyHotkeyBinding => {
                let entry = self.command_ref_for(action).ok_or_else(|| {
                    io::Error::other(format!("`{}` has no unique command id", action.title))
                })?;
                let compositor = crate::search::windows::detected_compositor();
                if crate::action::copy_text(&crate::deeplink::hotkey_binding(compositor, &entry.id))
                {
                    Outcome::Ok("Copied hotkey binding".to_string())
                } else {
                    Outcome::Failed(
                        "Could not copy to the clipboard — install wl-clipboard or xclip"
                            .to_string(),
                    )
                }
            }
            SecondaryActionKind::Paste | SecondaryActionKind::PasteAsPlainText => {
                match self.paste_action(action) {
                    PasteOutcome::Pasted => Outcome::Ok("Pasted".to_string()),
                    PasteOutcome::CopiedOnly => {
                        Outcome::Ok("Copied — install wtype to paste automatically".to_string())
                    }
                    PasteOutcome::Failed(reason) => Outcome::Failed(reason),
                }
            }
            SecondaryActionKind::TypeText => {
                if type_text_via_wtype(&action.value()) {
                    Outcome::Ok("Typed".to_string())
                } else {
                    Outcome::Failed("Could not type the text — install wtype".to_string())
                }
            }
            SecondaryActionKind::OpenParent => action.open_parent_dir().unwrap_or_else(|| {
                Outcome::Denied("This item has no containing folder".to_string())
            }),
            SecondaryActionKind::Pin => {
                self.pin_action(action)?;
                Outcome::Ok("Pinned".to_string())
            }
            SecondaryActionKind::Unpin => {
                self.unpin_action(action)?;
                Outcome::Ok("Unpinned".to_string())
            }
            SecondaryActionKind::DeleteClipboardItem => {
                self.delete_clipboard_item(action)?;
                Outcome::Ok("Deleted from clipboard history".to_string())
            }
            SecondaryActionKind::ClearClipboardHistory => {
                self.clear_clipboard_history()?;
                Outcome::Ok("Clipboard history cleared".to_string())
            }
            SecondaryActionKind::RunInTerminal => {
                // A terminal launch is gated exactly like a command:
                // capabilities from the action, Shell risk, and the decision
                // returned upward instead of spawning directly (P1.1).
                let pref = self
                    .get_preferences()
                    .get("default_terminal")
                    .map(String::as_str);
                // The panel does not offer it for other kinds; do not rely
                // on that here.
                let Some(command) = terminal_command_for(action, pref) else {
                    return Ok(SecondaryOutcome::Ran(Outcome::Denied(
                        "This item cannot run in a terminal".to_string(),
                    )));
                };
                let ticket = ExecutionTicket {
                    policy: if confirmed {
                        ExecutionPolicy::confirmed()
                    } else {
                        ExecutionPolicy::interactive()
                    },
                    capabilities: action.capabilities.clone(),
                    risk: ActionRisk::Shell,
                    origin: action.origin.clone(),
                };
                crate::action::execute_outcome(ExecutionRequest::Command(command), &ticket)
            }
        };
        Ok(SecondaryOutcome::Ran(outcome))
    }

    /// Submits a form under the interactive policy: the manifest capability
    /// ceiling carried by the form is checked first, and a risky form returns
    /// [`ExecutionDecision::NeedsConfirmation`] instead of executing.
    pub fn run_form_action(
        &mut self,
        action: &Action,
        values: HashMap<String, String>,
    ) -> ExecutionDecision {
        self.run_form_action_with_policy(action, values, ExecutionPolicy::interactive())
    }

    /// Submits a form after the caller obtained user confirmation.
    pub fn run_form_action_confirmed(
        &mut self,
        action: &Action,
        values: HashMap<String, String>,
    ) -> ExecutionDecision {
        self.run_form_action_with_policy(action, values, ExecutionPolicy::confirmed())
    }

    /// R3.1: interactive form submission reporting what happened.
    pub fn run_form_action_outcome(
        &mut self,
        action: &Action,
        values: HashMap<String, String>,
    ) -> Outcome {
        self.run_form_action_outcome_with_policy(action, values, ExecutionPolicy::interactive())
    }

    /// R3.1: confirmed form submission reporting what happened.
    pub fn run_form_action_confirmed_outcome(
        &mut self,
        action: &Action,
        values: HashMap<String, String>,
    ) -> Outcome {
        self.run_form_action_outcome_with_policy(action, values, ExecutionPolicy::confirmed())
    }

    fn run_form_action_with_policy(
        &mut self,
        action: &Action,
        values: HashMap<String, String>,
        policy: ExecutionPolicy,
    ) -> ExecutionDecision {
        let (request, ticket) = match self.form_request(action, values, policy) {
            Ok(pair) => pair,
            Err(denied) => return denied,
        };
        let decision = execute(request, &ticket);
        if matches!(decision, ExecutionDecision::RunNow)
            && let Err(e) = self.record_recent(action)
        {
            log::warn!("failed to record recent action: {e}");
        }
        decision
    }

    fn run_form_action_outcome_with_policy(
        &mut self,
        action: &Action,
        values: HashMap<String, String>,
        policy: ExecutionPolicy,
    ) -> Outcome {
        let (request, ticket) = match self.form_request(action, values, policy) {
            Ok(pair) => pair,
            Err(ExecutionDecision::Denied(reason)) => return Outcome::Denied(reason),
            Err(ExecutionDecision::NeedsConfirmation(risk)) => {
                return Outcome::Denied(format!("{}: confirmation required", risk.label()));
            }
            Err(ExecutionDecision::RunNow) => {
                return Outcome::Failed("the form could not be prepared".to_string());
            }
        };
        let outcome = crate::action::execute_outcome(request, &ticket);
        if matches!(outcome, Outcome::Ok(_))
            && let Err(e) = self.record_recent(action)
        {
            log::warn!("failed to record recent action: {e}");
        }
        outcome
    }

    fn form_request(
        &self,
        action: &Action,
        values: HashMap<String, String>,
        policy: ExecutionPolicy,
    ) -> Result<(ExecutionRequest, ExecutionTicket), ExecutionDecision> {
        let ActionKind::Form(form) = &action.kind else {
            return Err(ExecutionDecision::Denied(
                "action is not a form".to_string(),
            ));
        };
        let ticket = ExecutionTicket {
            policy,
            capabilities: form.capabilities.clone(),
            risk: form.risk,
            origin: action.origin.clone(),
        };
        let mut args = form.current_args.clone();
        args.extend(values);
        let context = PlaceholderContext {
            query: form.partial_query.clone(),
            clipboard: self.clipboard_history.first().cloned().unwrap_or_default(),
            args,
            preferences: Cow::Owned(form.preferences.clone()),
            now: SystemTime::now(),
        };
        let env: HashMap<String, String> = form
            .env
            .iter()
            .map(|(k, v)| (k.clone(), expand_placeholders(v, &context)))
            .collect();
        let request = match &form.command {
            ActionFormCommand::Shell(command) => ExecutionRequest::Shell {
                command: ShellCommand::with_env(expand_placeholders_shell(command, &context), env)
                    .with_template(command),
            },
            ActionFormCommand::Argv { program, args } => ExecutionRequest::Command(
                ProcessCommand::with_env(
                    expand_placeholders(program, &context),
                    args.iter()
                        .map(|arg| expand_placeholders(arg, &context))
                        .collect(),
                    env,
                )
                .with_template(form.command.display()),
            ),
        };
        Ok((request, ticket))
    }

    pub(crate) fn record_recent(&mut self, action: &Action) -> io::Result<()> {
        // R1.7: private mode keeps clipboard usage out of `usage` too.
        if action.category == "Clipboard" && self.clipboard_private_mode() {
            return Ok(());
        }
        // R4.2: no key lookup here. When the key is not known yet the worker
        // derives the identity, where waiting on the keyring blocks nobody.
        let event = storage::UsageEvent {
            identity: self.known_usage_identity(action),
            category: action.category.clone(),
            value: action.value(),
            fallback: action.identity().to_lowercase(),
        };
        let recorded = if storage::history_writes_queued(&self.config_dir) {
            // The GUI: queued, so the GTK main thread never waits on SQLite.
            let known = event.identity.clone();
            storage::usage_record_event_in_background(&self.config_dir, event)
                .map_err(|e| io::Error::other(e.to_string()))?;
            known
        } else {
            Some(
                storage::usage_record_event(&self.config_dir, event)
                    .map_err(|e| io::Error::other(e.to_string()))?,
            )
        };
        // An identity only the worker could name shows up in `recent` after
        // the next load.
        if let Some(identity) = recorded {
            self.remember_recent(identity);
        }
        Ok(())
    }

    fn remember_recent(&mut self, identity: String) {
        self.recent.retain(|e| e != &identity);
        self.recent.insert(0, identity.clone());
        self.recent.truncate(50);
        *Arc::make_mut(&mut self.frequencies)
            .entry(identity)
            .or_insert(0) += 1;
    }
}

/// Result of [`Zeshicast::paste_action`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteOutcome {
    /// Copied and Ctrl+V sent.
    Pasted,
    /// Copied only: `wtype` is not installed.
    CopiedOnly,
    /// The copy itself failed (R3.1); nothing was pasted.
    Failed(String),
}

/// Result of [`Zeshicast::run_secondary_action_outcome`]: either the risk gate
/// still wants confirmation, or the action ran and reports what happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecondaryOutcome {
    NeedsConfirmation(crate::action::ActionRisk),
    Ran(Outcome),
}

/// [`Zeshicast::enter_pastes`] over a preference map, for tests and callers
/// that hold a snapshot.
pub(crate) fn enter_pastes_value(preferences: &HashMap<String, String>, action: &Action) -> bool {
    let pastes_by_preference = !preferences
        .get("clipboard_enter_action")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("copy"));
    pastes_by_preference
        && matches!(action.category.as_str(), "Clipboard" | "Snippet" | "Emoji")
        && matches!(action.kind, ActionKind::Copy(_))
}

/// Whether "Run in terminal" makes sense: for apps, scripts and commands, but
/// not for a `Terminal=true` app, which already launches in a terminal
/// (`foot --hold -e foot -e htop` would nest two).
fn offers_run_in_terminal(action: &Action) -> bool {
    // R2.7: applications carry the category "App" (src/search/apps.rs),
    // not "Application"; the old name never matched.
    matches!(
        action.category.as_str(),
        "App" | "Script" | "Command" | "System"
    ) && !action.runs_in_terminal
        && terminal_inner_command(action).is_some()
}

/// What "Run in Terminal" runs: a command's argv as it is, or a shell line as
/// one `sh -c` argument with its environment. `None` for every other kind:
/// a URL, path or copied text is not a command, and a form's arguments are not
/// filled in yet.
fn terminal_inner_command(action: &Action) -> Option<ProcessCommand> {
    let shell = |command: &ShellCommand| {
        ProcessCommand::with_env(
            "sh",
            vec!["-c".to_string(), command.command.clone()],
            command.env.clone(),
        )
        .with_template(format!("sh -c {}", command.audit_text()))
    };
    match &action.kind {
        ActionKind::Command(command) => Some(command.clone()),
        ActionKind::Shell(command) => Some(shell(command)),
        ActionKind::JsonCommand(json) => Some(shell(&json.command)),
        _ => None,
    }
}

/// The terminal launch for "Run in Terminal", if the action has one.
fn terminal_command_for(action: &Action, preferred: Option<&str>) -> Option<ProcessCommand> {
    let terminal = crate::services::terminal::detect_terminal(preferred)
        .or_else(|| preferred.map(ToString::to_string))
        .unwrap_or_else(|| "xterm".to_string());
    terminal_command_with(action, &terminal)
}

fn terminal_command_with(action: &Action, terminal: &str) -> Option<ProcessCommand> {
    Some(terminal_inner_command(action)?.in_terminal(terminal, true))
}

#[cfg(test)]
mod terminal_tests {
    use super::*;

    #[test]
    fn a_terminal_app_does_not_offer_run_in_terminal() {
        let command = ProcessCommand::new("htop", vec![]);
        let mut action = Action::new("App", "htop", ActionKind::Command(command), 0);
        assert!(offers_run_in_terminal(&action));
        action.runs_in_terminal = true;
        assert!(!offers_run_in_terminal(&action));
    }

    #[test]
    fn an_argv_action_reaches_the_terminal_as_argv() {
        let command = ProcessCommand::new("/opt/my tools/run", vec!["x;reboot.sh".to_string()]);
        let action = Action::new("Command", "c", ActionKind::Command(command), 0);
        let wrapped = terminal_command_with(&action, "foot").unwrap();
        assert_eq!(wrapped.program, "foot");
        assert_eq!(
            wrapped.args,
            vec!["--hold", "-e", "/opt/my tools/run", "x;reboot.sh"]
        );
    }

    #[test]
    fn a_shell_action_stays_one_sh_c_argument() {
        let action = Action::new(
            "Script",
            "s",
            ActionKind::Shell(ShellCommand::new("echo hi; rm -rf /tmp/x")),
            0,
        );
        let wrapped = terminal_command_with(&action, "foot").unwrap();
        assert_eq!(
            wrapped.args,
            vec!["--hold", "-e", "sh", "-c", "echo hi; rm -rf /tmp/x"]
        );
    }

    fn env() -> HashMap<String, String> {
        HashMap::from([("TOKEN".to_string(), "t".to_string())])
    }

    #[test]
    fn a_command_keeps_its_env_in_a_terminal() {
        let shell = ShellCommand::with_env("deploy", env());
        let json = crate::action::JsonCommandAction {
            category: "Command".to_string(),
            command: shell.clone(),
            capabilities: Vec::new(),
            score: 0,
            origin: None,
        };
        let argv = ProcessCommand::with_env("deploy", vec![], env());
        for kind in [
            ActionKind::Command(argv),
            ActionKind::Shell(shell),
            ActionKind::JsonCommand(json),
        ] {
            let action = Action::new("Command", "c", kind, 0);
            assert!(offers_run_in_terminal(&action));
            let wrapped = terminal_command_with(&action, "foot").unwrap();
            assert_eq!(wrapped.env, env());
        }
    }

    #[test]
    fn what_is_not_a_command_never_reaches_a_shell() {
        let form = crate::action::ActionForm {
            name: "f".to_string(),
            fields: Vec::new(),
            command: ActionFormCommand::Argv {
                program: "/scripts/x;reboot.sh".to_string(),
                args: Vec::new(),
            },
            env: HashMap::new(),
            preferences: HashMap::new(),
            current_args: HashMap::new(),
            partial_query: String::new(),
            capabilities: crate::action::CapabilitySet::trusted(),
            risk: ActionRisk::Shell,
        };
        for kind in [
            ActionKind::Form(form),
            ActionKind::OpenUrl("https://example.com/$(reboot)".to_string()),
            ActionKind::OpenPath("/tmp/x;reboot".into()),
            ActionKind::Copy("reboot".to_string()),
            ActionKind::None,
        ] {
            let action = Action::new("Command", "reboot", kind, 0);
            assert!(!offers_run_in_terminal(&action), "{:?}", action.kind);
            assert!(terminal_command_with(&action, "foot").is_none());

            // Asked for anyway, the confirmed run is refused too.
            let dir = tempfile::tempdir().unwrap();
            let mut app = crate::app::tests::test_app(dir.path().to_path_buf(), HashMap::new());
            let _ = crate::action::take_exec_count();
            let decision = app
                .run_secondary_action_confirmed(&action, SecondaryActionKind::RunInTerminal)
                .unwrap();
            assert!(
                matches!(decision, ExecutionDecision::Denied(_)),
                "{decision:?}"
            );
            assert_eq!(crate::action::take_exec_count(), 0);
        }
    }
}

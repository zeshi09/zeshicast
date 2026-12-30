use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use crate::services::http::HttpRequest;
pub mod feedback;
pub(crate) mod intent;
pub(crate) mod quick_ai;

use crate::services::http::execute_http_request;

#[cfg(test)]
thread_local! {
    /// Per-thread count of requests that actually reached [`execute`]'s tail.
    /// Thread-local so parallel tests cannot observe each other's executions.
    pub(crate) static EXEC_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn take_exec_count() -> usize {
    EXEC_COUNT.with(std::cell::Cell::take)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandArgumentKind {
    Text,
    Number,
    Path,
    Bool,
    Enum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScriptMode {
    #[default]
    FullOutput,
    Compact,
    Silent,
    Inline,
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn percent_encode(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(encoded, "%{:02X}", byte);
            }
        }
    }
    encoded
}

#[derive(Debug, Clone)]
pub struct ActionFormField {
    pub name: String,
    pub kind: CommandArgumentKind,
    pub required: bool,
    pub default: String,
    pub options: Vec<String>,
    pub current_value: String,
    pub percent_encoded: bool,
}

#[derive(Debug, Clone)]
pub struct ActionForm {
    pub name: String,
    pub fields: Vec<ActionFormField>,
    pub(crate) command: ActionFormCommand,
    pub(crate) env: HashMap<String, String>,
    pub(crate) preferences: HashMap<String, String>,
    pub(crate) current_args: HashMap<String, String>,
    pub(crate) partial_query: String,
    /// Capability ceiling inherited from the manifest that produced the form.
    pub(crate) capabilities: CapabilitySet,
    /// Risk of submitting this form; a form is never more trusted than the
    /// action it came from.
    pub(crate) risk: ActionRisk,
}

#[derive(Debug, Clone)]
pub(crate) enum ActionFormCommand {
    Shell(String),
    Argv { program: String, args: Vec<String> },
}

impl ActionFormCommand {
    pub(crate) fn display(&self) -> String {
        match self {
            Self::Shell(command) => command.clone(),
            Self::Argv { program, args } => {
                ProcessCommand::new(program.clone(), args.clone()).display()
            }
        }
    }
}

/// A JSON command's deferred action. Its producer is `search/commands.rs`, which
/// is `gui` (a command's stdout becomes palette rows), so the headless build has
/// the type but never fills it in.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Debug, Clone)]
pub struct JsonCommandAction {
    pub(crate) category: String,
    pub(crate) command: ShellCommand,
    pub(crate) capabilities: Vec<Capability>,
    pub(crate) score: i32,
    /// Extension that owns the command; its result rows carry it too.
    pub(crate) origin: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum ExecutionRequest {
    Shell {
        command: ShellCommand,
    },
    Command(ProcessCommand),
    OpenPath(PathBuf),
    OpenUrl(String),
    Copy(String),
    Http(HttpRequest),
    /// Read the selection, ask the AI endpoint, paste the answer (Q8.1).
    QuickAi {
        task: crate::action::quick_ai::QuickAiTask,
        request: HttpRequest,
    },
    Media(crate::services::media::MediaControl),
    Notification(crate::services::notifications::NotificationAction),
    /// Terminate `pid` only when its start time still matches (PID reuse).
    KillProcess {
        pid: u32,
        start_time: u64,
    },
    /// Run one item of an extension through that extension's own JSON-RPC
    /// `execute` method (P1.5c). The id names an item *in that extension*, so it
    /// is not a command line and never reaches a shell.
    ExtensionExec {
        binary: PathBuf,
        id: String,
        /// What the producing extension was granted. The reply's effects are
        /// checked against this, so a reply cannot ask for more than the
        /// manifest declared.
        granted: CapabilitySet,
    },
}

impl ExecutionRequest {
    /// What the audit log shows for this request. Clipboard text is not
    /// stored, only its length, and a command is stored as its template: the
    /// log must not become a second history.
    fn audit_detail(&self) -> String {
        match self {
            Self::Shell { command } => command.audit_text(),
            Self::Command(command) => command.audit_text(),
            Self::OpenPath(path) => path.display().to_string(),
            Self::OpenUrl(url) => url.clone(),
            Self::Copy(text) => format!("{} characters", text.chars().count()),
            Self::Http(_) => "HTTP request".to_string(),
            Self::QuickAi { .. } => "AI on the selection".to_string(),
            Self::ExtensionExec { id, .. } => format!("execute {id}"),
            Self::KillProcess { pid, .. } => format!("kill {pid}"),
            Self::Media(_) | Self::Notification(_) => String::new(),
        }
    }

    /// Capabilities this request needs. An empty set means "in-process effect
    /// only" (media keys, notification toggles).
    pub(crate) fn required_capabilities(&self) -> CapabilitySet {
        match self {
            Self::Shell { .. } | Self::Command(_) => CapabilitySet::new(vec![Capability::Shell]),
            Self::KillProcess { .. } => CapabilitySet::new(vec![Capability::Shell]),
            // An extension item may do anything the extension itself could; it
            // stays behind the manifest's `shell` capability (no relaxation).
            Self::ExtensionExec { .. } => CapabilitySet::new(vec![Capability::Shell]),
            Self::OpenPath(_) => CapabilitySet::new(vec![Capability::OpenPath]),
            // A `file://` URL or a bare path opens the filesystem: it needs
            // what the gate let it through with (`open_path`), not `open_url`,
            // which refused every such action an extension was allowed.
            Self::OpenUrl(url) if intent::url_opens_a_path(url) => {
                CapabilitySet::new(vec![Capability::OpenPath])
            }
            Self::OpenUrl(_) => CapabilitySet::new(vec![Capability::OpenUrl]),
            Self::Copy(_) => CapabilitySet::new(vec![Capability::ClipboardWrite]),
            Self::Http(_) => CapabilitySet::new(vec![Capability::Network]),
            Self::QuickAi { .. } => CapabilitySet::new(vec![
                Capability::Network,
                Capability::ClipboardRead,
                Capability::ClipboardWrite,
            ]),
            Self::Media(_) | Self::Notification(_) => CapabilitySet::empty(),
        }
    }
}

/// R3.1: what actually happened when a request ran, so the UI can tell the
/// user the truth (done, failed, or refused) instead of assuming success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Ran; the text is the line a toast shows.
    Ok(String),
    /// Tried and failed; the text says why.
    Failed(String),
    /// Refused before anything ran.
    Denied(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionDecision {
    RunNow,
    NeedsConfirmation(ActionRisk),
    Denied(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionPolicy {
    confirmed: bool,
}

impl ExecutionPolicy {
    pub fn interactive() -> Self {
        Self { confirmed: false }
    }

    pub fn confirmed() -> Self {
        Self { confirmed: true }
    }

    fn is_confirmed(self) -> bool {
        self.confirmed
    }

    /// Preflight decision for `action`: capability ceiling, then confirmation.
    /// Does not execute anything — execution always goes through [`execute`].
    pub fn decide(self, action: &Action) -> ExecutionDecision {
        ExecutionTicket::for_action(self, action).preflight(action.execution_request().as_ref())
    }
}

/// Everything an execution path must present before a request may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ExecutionTicket {
    pub(crate) policy: ExecutionPolicy,
    /// Capabilities granted to the action that produced the request.
    pub(crate) capabilities: CapabilitySet,
    /// Risk of the originating action; drives the confirmation gate.
    pub(crate) risk: ActionRisk,
    /// Extension that asked; set, the decision is written to the audit log.
    pub(crate) origin: Option<String>,
}

impl ExecutionTicket {
    fn for_action(policy: ExecutionPolicy, action: &Action) -> Self {
        Self {
            policy,
            capabilities: action.capabilities.clone(),
            risk: action.risk,
            origin: action.origin.clone(),
        }
    }

    /// Ticket for built-in launcher code that acts with the daemon's own
    /// authority and whose confirmation the caller already obtained.
    pub(crate) fn confirmed() -> Self {
        Self {
            policy: ExecutionPolicy::confirmed(),
            capabilities: CapabilitySet::trusted(),
            risk: ActionRisk::Normal,
            origin: None,
        }
    }

    /// The single gate: capability ceiling first, then confirmation. Fails
    /// closed — an unknown/absent request is denied, not run.
    pub(crate) fn preflight(&self, request: Option<&ExecutionRequest>) -> ExecutionDecision {
        let Some(request) = request else {
            return ExecutionDecision::Denied("action has no executable request".to_string());
        };
        let required = request.required_capabilities();
        if !self.capabilities.covers(&required) {
            return ExecutionDecision::Denied(missing_capabilities(&required, &self.capabilities));
        }
        if self.risk.requires_confirmation() && !self.policy.is_confirmed() {
            return ExecutionDecision::NeedsConfirmation(self.risk);
        }
        ExecutionDecision::RunNow
    }
}

fn capability_labels(capabilities: &CapabilitySet) -> String {
    capabilities
        .iter()
        .map(Capability::label)
        .collect::<Vec<_>>()
        .join(",")
}

fn missing_capabilities(required: &CapabilitySet, granted: &CapabilitySet) -> String {
    let missing = required
        .iter()
        .filter(|capability| !granted.allows(*capability))
        .map(Capability::label)
        .collect::<Vec<_>>()
        .join(", ");
    format!("missing capability: {missing}")
}

#[derive(Debug, Clone)]
pub struct Action {
    pub category: String,
    pub title: String,
    pub subtitle: String,
    pub icon_name: String,
    pub risk: ActionRisk,
    pub(crate) kind: ActionKind,
    pub score: i32,
    pub(crate) script_mode: Option<ScriptMode>,
    /// Capability ceiling for this action. Built-in actions are `trusted`;
    /// actions derived from commands/scripts/manifests narrow it to what the
    /// manifest declared.
    pub(crate) capabilities: CapabilitySet,
    /// Id of the extension that produced this action; its permission requests
    /// go to the audit log (Q5.4). `None` for the user's own and built-in rows.
    pub(crate) origin: Option<String>,
    /// Database id and trigger prefix of the snippet row this action came from
    /// (R2.4), so the edit panel updates that row instead of inserting a copy.
    pub(crate) snippet_id: Option<i64>,
    pub(crate) snippet_prefix: String,
    /// The command already runs inside a terminal (a `Terminal=true` app), so
    /// "Run in terminal" would nest a second one.
    pub(crate) runs_in_terminal: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionRisk {
    Normal,
    Shell,
    Destructive,
    SystemPower,
    ProcessKill,
    ClipboardClear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Capability {
    Shell,
    Network,
    Filesystem,
    ClipboardRead,
    ClipboardWrite,
    OpenUrl,
    OpenPath,
}

impl Capability {
    pub fn label(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Network => "network",
            Self::Filesystem => "filesystem",
            Self::ClipboardRead => "clipboard_read",
            Self::ClipboardWrite => "clipboard_write",
            Self::OpenUrl => "open_url",
            Self::OpenPath => "open_path",
        }
    }
}

/// Capability ceiling attached to one execution path.
///
/// Capabilities are enforced in exactly one place — [`execute`] — so a new
/// call site cannot skip the check by forgetting to ask for one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CapabilitySet {
    capabilities: Vec<Capability>,
}

impl CapabilitySet {
    pub(crate) fn new(capabilities: Vec<Capability>) -> Self {
        let mut set = Self::empty();
        for capability in capabilities {
            set.grant(capability);
        }
        set
    }

    /// Add one capability to the set (idempotent).
    pub(crate) fn grant(&mut self, capability: Capability) {
        if !self.capabilities.contains(&capability) {
            self.capabilities.push(capability);
        }
    }

    /// No capability at all: only in-process effects (media keys,
    /// notification toggles) may run with this set.
    pub(crate) fn empty() -> Self {
        Self {
            capabilities: Vec::new(),
        }
    }

    /// Everything the daemon itself may do. Reserved for code paths that are
    /// not derived from user-authored manifests (built-in launcher rows,
    /// internal helpers); manifests must never grant this.
    pub(crate) fn trusted() -> Self {
        Self::new(vec![
            Capability::Shell,
            Capability::Network,
            Capability::Filesystem,
            Capability::ClipboardRead,
            Capability::ClipboardWrite,
            Capability::OpenUrl,
            Capability::OpenPath,
        ])
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = Capability> + '_ {
        self.capabilities.iter().copied()
    }

    /// Like [`Self::iter`]-membership, but `network` also grants `open_url` and
    /// `filesystem` also grants `open_path`, matching the documented manifest
    /// semantics.
    pub(crate) fn allows(&self, required: Capability) -> bool {
        self.capabilities.iter().any(|capability| {
            *capability == required
                || matches!(
                    (*capability, required),
                    (Capability::Network, Capability::OpenUrl)
                        | (Capability::Filesystem, Capability::OpenPath)
                )
        })
    }

    pub(crate) fn covers(&self, required: &CapabilitySet) -> bool {
        required.iter().all(|capability| self.allows(capability))
    }
}

impl From<Vec<Capability>> for CapabilitySet {
    fn from(capabilities: Vec<Capability>) -> Self {
        Self::new(capabilities)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_url_needs_open_path_not_open_url() {
        let file = ExecutionRequest::OpenUrl("file:///home/u/notes.txt".to_string());
        let required = file.required_capabilities();
        assert!(CapabilitySet::new(vec![Capability::Filesystem]).covers(&required));
        assert!(!CapabilitySet::new(vec![Capability::Network]).covers(&required));

        let web = ExecutionRequest::OpenUrl("https://example.org".to_string());
        let required = web.required_capabilities();
        assert!(CapabilitySet::new(vec![Capability::Network]).covers(&required));
        assert!(!CapabilitySet::new(vec![Capability::Filesystem]).covers(&required));
    }

    /// A no-op request: `media_control` does nothing in tests, so the counters
    /// below stay deterministic and no real player is touched.
    fn media_action(risk: ActionRisk) -> Action {
        Action::new(
            "Media",
            "Play/pause",
            ActionKind::Media(crate::services::media::MediaControl::PlayPause),
            0,
        )
        .with_risk(risk)
    }

    #[test]
    fn confirmation_labels_are_sentence_case_with_a_verb_button() {
        let risks = [
            ActionRisk::Normal,
            ActionRisk::Shell,
            ActionRisk::Destructive,
            ActionRisk::SystemPower,
            ActionRisk::ProcessKill,
            ActionRisk::ClipboardClear,
        ];
        for risk in risks {
            let label = risk.label();
            let title = format!("{label}?");
            assert!(title.ends_with('?'), "{title}");
            assert!(
                !label.contains("Confirm"),
                "the panel title asks, not announces: {label}"
            );
            let first = label.chars().next().expect("label");
            assert!(first.is_uppercase(), "{label}");
            assert!(
                label.chars().skip(1).all(|c| !c.is_uppercase()),
                "sentence case, not Title Case: {label}"
            );
            let button = risk.confirm_label();
            assert!(!button.is_empty(), "{label}");
            assert_ne!(button, "Confirm", "{label}");
            assert_eq!(
                button.chars().next(),
                Some(
                    button
                        .chars()
                        .next()
                        .unwrap()
                        .to_uppercase()
                        .next()
                        .unwrap()
                )
            );
        }
    }

    #[test]
    fn every_extension_request_is_logged_with_its_outcome() {
        use crate::audit::{Outcome, take_test_log};
        let _ = take_test_log();

        // Granted: no confirmation needed, nothing missing.
        let media = media_action(ActionRisk::Normal)
            .with_capabilities(CapabilitySet::empty())
            .with_origin("ext.media");
        assert_eq!(
            media.run_with_policy(ExecutionPolicy::interactive()),
            ExecutionDecision::RunNow
        );

        // Asking first writes nothing; the confirmed run does.
        let shell = Action::new(
            "Ext",
            "run",
            ActionKind::Shell(ShellCommand::new("true")),
            0,
        )
        .with_risk(ActionRisk::Shell)
        .with_capabilities(CapabilitySet::new(vec![Capability::Shell]))
        .with_origin("ext.shell");
        assert!(matches!(
            shell.run_with_policy(ExecutionPolicy::interactive()),
            ExecutionDecision::NeedsConfirmation(_)
        ));
        assert_eq!(
            shell.run_with_policy(ExecutionPolicy::confirmed()),
            ExecutionDecision::RunNow
        );

        // Denied: the capability is missing, even after a confirmation.
        let denied = Action::new(
            "Ext",
            "run",
            ActionKind::Shell(ShellCommand::new("true")),
            0,
        )
        .with_risk(ActionRisk::Shell)
        .with_capabilities(CapabilitySet::empty())
        .with_origin("ext.denied");
        assert!(matches!(
            denied.run_with_policy(ExecutionPolicy::confirmed()),
            ExecutionDecision::Denied(_)
        ));
        let _ = take_exec_count();

        let log = take_test_log();
        let summary: Vec<_> = log
            .iter()
            .map(|r| (r.extension.as_str(), r.capability.as_str(), r.outcome))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("ext.media", "", Outcome::Granted),
                ("ext.shell", "shell", Outcome::Confirmed),
                ("ext.denied", "shell", Outcome::Denied),
            ]
        );
        assert_eq!(log[1].detail, "true");
    }

    #[test]
    fn built_in_actions_are_not_logged() {
        let _ = crate::audit::take_test_log();
        let action = media_action(ActionRisk::Normal);
        assert_eq!(
            action.run_with_policy(ExecutionPolicy::interactive()),
            ExecutionDecision::RunNow
        );
        let _ = take_exec_count();
        assert!(crate::audit::take_test_log().is_empty());
    }

    #[test]
    fn trying_a_blocked_extension_row_is_logged_as_denied() {
        let _ = crate::audit::take_test_log();
        let row = Action::new("Extension: Demo", "Docs", ActionKind::None, 0)
            .with_subtitle(
                "Blocked: JSON action requires permissions = [\"network\"] or [\"open_url\"]",
            )
            .with_capabilities(CapabilitySet::empty())
            .with_origin("ext.demo");
        assert!(matches!(
            row.run_with_policy(ExecutionPolicy::interactive()),
            ExecutionDecision::Denied(_)
        ));
        let log = crate::audit::take_test_log();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].capability, "network");
        assert_eq!(log[0].outcome, crate::audit::Outcome::Denied);
    }

    #[test]
    fn a_dismissed_confirmation_is_logged_as_cancelled() {
        let _ = crate::audit::take_test_log();
        let action = Action::new(
            "Ext",
            "deploy",
            ActionKind::Shell(ShellCommand::new("deploy prod")),
            0,
        )
        .with_risk(ActionRisk::Shell)
        .with_origin("ext.deploy");
        action.audit_cancelled();
        let log = crate::audit::take_test_log();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].outcome, crate::audit::Outcome::Cancelled);
        assert_eq!(log[0].capability, "shell");
        assert_eq!(log[0].detail, "deploy prod");
    }

    #[test]
    fn a_dropped_reply_effect_is_logged_as_denied() {
        let _ = crate::audit::take_test_log();
        let reply = crate::services::extension_protocol::ExtensionExecuteResult {
            success: true,
            output: None,
            open_url: Some("https://example.com".to_string()),
            copy_text: Some("token".to_string()),
            notify: None,
        };
        let granted = CapabilitySet::new(vec![Capability::ClipboardWrite]);
        assert_eq!(
            extension_reply_effects(&reply, &granted, Some("ext.reply")).len(),
            1
        );
        let log = crate::audit::take_test_log();
        assert_eq!(log.len(), 1, "only the refused effect is logged here");
        assert_eq!(log[0].capability, "network");
        assert_eq!(log[0].detail, "reply open_url https://example.com");
    }

    #[test]
    fn quick_ai_reads_the_selection_only_when_it_runs_and_reports_why_not() {
        use crate::action::quick_ai::QuickAiTask;
        let template = HttpRequest::LocalAiGenerate {
            endpoint: "http://localhost:11434".to_string(),
            model: "m".to_string(),
            query: String::new(),
        };
        let asked = std::cell::Cell::new(false);
        let nothing = quick_ai_answer(
            &QuickAiTask::Fix,
            &template,
            || Some("  ".into()),
            |_| {
                asked.set(true);
                Some("x".into())
            },
        );
        assert!(nothing.unwrap_err().contains("Nothing is selected"));
        assert!(!asked.get(), "no request without a selection");

        let answer = quick_ai_answer(
            &QuickAiTask::Fix,
            &template,
            || Some("teh cat".into()),
            |request| match request {
                HttpRequest::LocalAiGenerate { query, .. } if query.ends_with("teh cat") => {
                    Some("  the cat\n".into())
                }
                _ => None,
            },
        );
        assert_eq!(answer.unwrap(), "the cat");
        assert!(
            quick_ai_answer(
                &QuickAiTask::Summarize,
                &template,
                || Some("x".into()),
                |_| None
            )
            .unwrap_err()
            .contains("did not answer")
        );
    }

    #[test]
    fn quick_ai_needs_network_and_the_clipboard() {
        let request = ExecutionRequest::QuickAi {
            task: crate::action::quick_ai::QuickAiTask::Fix,
            request: HttpRequest::LocalAiGenerate {
                endpoint: String::new(),
                model: String::new(),
                query: String::new(),
            },
        };
        let needed = request.required_capabilities();
        assert!(needed.allows(Capability::Network));
        assert!(needed.allows(Capability::ClipboardRead));
        assert!(!CapabilitySet::new(vec![Capability::Network]).covers(&needed));
    }

    #[test]
    fn copied_text_is_not_written_to_the_log() {
        let request = ExecutionRequest::Copy("hunter2".to_string());
        assert_eq!(request.audit_detail(), "7 characters");
    }

    #[test]
    fn gateway_denies_shell_without_capability() {
        let _ = take_exec_count();
        let action = Action::new(
            "Ext",
            "run",
            ActionKind::Shell(ShellCommand::new("true")),
            0,
        )
        .with_capabilities(CapabilitySet::empty());

        let decision = action.run_with_policy(ExecutionPolicy::confirmed());
        assert!(
            matches!(decision, ExecutionDecision::Denied(_)),
            "expected denial, got {decision:?}"
        );
        assert_eq!(take_exec_count(), 0, "a denied request must not execute");
    }

    #[test]
    fn gateway_requires_confirmation_for_risk() {
        let _ = take_exec_count();
        let action = media_action(ActionRisk::Shell);

        assert_eq!(
            action.run_with_policy(ExecutionPolicy::interactive()),
            ExecutionDecision::NeedsConfirmation(ActionRisk::Shell)
        );
        assert_eq!(take_exec_count(), 0);

        assert_eq!(
            action.run_with_policy(ExecutionPolicy::confirmed()),
            ExecutionDecision::RunNow
        );
        assert_eq!(take_exec_count(), 1);
    }

    #[test]
    fn gateway_is_the_only_execution_point() {
        let _ = take_exec_count();
        let action = media_action(ActionRisk::Normal);
        assert_eq!(
            action.run_with_policy(ExecutionPolicy::interactive()),
            ExecutionDecision::RunNow
        );
        assert_eq!(take_exec_count(), 1);

        assert_eq!(
            execute(
                ExecutionRequest::Media(crate::services::media::MediaControl::PlayPause),
                &ExecutionTicket::confirmed()
            ),
            ExecutionDecision::RunNow
        );
        assert_eq!(take_exec_count(), 1);

        let denied = execute(
            ExecutionRequest::Shell {
                command: ShellCommand::new("true"),
            },
            &ExecutionTicket {
                policy: ExecutionPolicy::confirmed(),
                capabilities: CapabilitySet::empty(),
                risk: ActionRisk::Normal,
                origin: None,
            },
        );
        assert!(matches!(denied, ExecutionDecision::Denied(_)));
        assert_eq!(take_exec_count(), 0);
    }

    #[test]
    fn secondary_actions_share_single_risk_table() {
        let shell = Action::new(
            "Script",
            "s",
            ActionKind::Shell(ShellCommand::new("true")),
            0,
        )
        .with_risk(ActionRisk::Shell);
        let clipboard = Action::new("Clipboard", "c", ActionKind::Copy("x".to_string()), 0);

        assert_eq!(
            secondary_action_risk(&shell, SecondaryActionKind::Run),
            ActionRisk::Shell
        );
        assert_eq!(
            secondary_action_risk(&shell, SecondaryActionKind::RunInTerminal),
            ActionRisk::Shell
        );
        assert_eq!(
            secondary_action_risk(&clipboard, SecondaryActionKind::Run),
            ActionRisk::Normal
        );
        assert_eq!(
            secondary_action_risk(&clipboard, SecondaryActionKind::CopyValue),
            ActionRisk::Normal
        );
        assert_eq!(
            secondary_action_risk(&clipboard, SecondaryActionKind::Paste),
            ActionRisk::Normal
        );
        assert_eq!(
            secondary_action_risk(&clipboard, SecondaryActionKind::DeleteClipboardItem),
            ActionRisk::Destructive
        );
        assert_eq!(
            secondary_action_risk(&clipboard, SecondaryActionKind::ClearClipboardHistory),
            ActionRisk::ClipboardClear
        );
    }

    #[test]
    fn an_extension_item_never_becomes_a_shell_command() {
        // The regression this guards: the item id used to be handed to `sh -c`
        // as if it were a command line.
        let action = Action::new(
            "Extension: demo",
            "Deploy",
            ActionKind::ExtensionItem {
                binary: PathBuf::from("/usr/bin/demo-extension"),
                id: "deploy".to_string(),
            },
            100,
        )
        .with_capabilities(CapabilitySet::new(vec![Capability::Shell]));

        match action.execution_request() {
            Some(ExecutionRequest::ExtensionExec { binary, id, .. }) => {
                assert_eq!(binary, PathBuf::from("/usr/bin/demo-extension"));
                assert_eq!(id, "deploy");
            }
            other => panic!("expected an extension exec request, got {other:?}"),
        }
    }

    #[test]
    fn an_extension_reply_effect_needs_the_capability_it_asks_for() {
        let reply = crate::services::extension_protocol::ExtensionExecuteResult {
            success: true,
            output: None,
            open_url: Some("https://example.com".to_string()),
            copy_text: Some("secret".to_string()),
            notify: None,
        };

        assert!(
            extension_reply_effects(&reply, &CapabilitySet::empty(), None).is_empty(),
            "an empty ceiling must neither open a URL nor copy text"
        );

        let granted = CapabilitySet::new(vec![Capability::OpenUrl, Capability::ClipboardWrite]);
        assert_eq!(extension_reply_effects(&reply, &granted, None).len(), 2);
    }

    #[test]
    fn a_reply_cannot_reach_the_filesystem_through_a_file_url() {
        let reply = crate::services::extension_protocol::ExtensionExecuteResult {
            success: true,
            output: None,
            open_url: Some("file:///etc/shadow".to_string()),
            copy_text: None,
            notify: None,
        };

        // `open_url` alone must not open local paths, exactly as for search
        // results.
        let granted = CapabilitySet::new(vec![Capability::OpenUrl]);
        assert!(extension_reply_effects(&reply, &granted, None).is_empty());

        // R1.4: every local form is refused the same way, and so is an
        // unknown scheme even when every capability is granted.
        let everything = CapabilitySet::new(vec![
            Capability::OpenUrl,
            Capability::OpenPath,
            Capability::Network,
            Capability::Filesystem,
        ]);
        for local in ["file:/etc/passwd", "/home/u/x.desktop", "FILE:///x"] {
            let reply = crate::services::extension_protocol::ExtensionExecuteResult {
                success: true,
                output: None,
                open_url: Some(local.to_string()),
                copy_text: None,
                notify: None,
            };
            assert!(
                extension_reply_effects(&reply, &granted, None).is_empty(),
                "{local} must not pass with open_url alone"
            );
            assert!(
                !extension_reply_effects(&reply, &everything, None).is_empty(),
                "{local} is a local path, open_path may open it"
            );
        }
        let unknown = crate::services::extension_protocol::ExtensionExecuteResult {
            success: true,
            output: None,
            open_url: Some("foo://bar".to_string()),
            copy_text: None,
            notify: None,
        };
        assert!(
            extension_reply_effects(&unknown, &everything, None).is_empty(),
            "unknown schemes are never handed to xdg-open"
        );
    }
}

impl ActionRisk {
    pub fn requires_confirmation(self) -> bool {
        !matches!(self, Self::Normal)
    }

    /// R3.6: sentence-case name of what the confirmation asks about; a
    /// confirmation panel title is this plus a question mark.
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Run action",
            Self::Shell => "Run shell command",
            Self::Destructive => "Destructive action",
            Self::SystemPower => "System power action",
            Self::ProcessKill => "Kill process",
            Self::ClipboardClear => "Clear clipboard history",
        }
    }

    /// R3.6: the confirm button is a verb, not "OK" or "Confirm".
    pub fn confirm_label(self) -> &'static str {
        match self {
            Self::Normal => "Run",
            Self::Shell => "Run",
            Self::Destructive => "Continue",
            Self::SystemPower => "Continue",
            Self::ProcessKill => "Kill process",
            Self::ClipboardClear => "Clear",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecondaryActionKind {
    Run,
    RunInTerminal,
    CopyValue,
    /// Copy, then send Ctrl+V to the window that regains focus (Q1.3).
    Paste,
    /// Paste only the text of a rich clipboard entry (Q6.4).
    PasteAsPlainText,
    /// Copy a compositor key binding that runs this command by id (Q1.6).
    CopyHotkeyBinding,
    TypeText,
    OpenParent,
    Pin,
    Unpin,
    DeleteClipboardItem,
    ClearClipboardHistory,
}

/// Risk of a secondary action. Single source of truth: both the model
/// (`Zeshicast`) and the launcher UI ask this function, so the two tables can
/// never drift apart (P1.1).
pub(crate) fn secondary_action_risk(action: &Action, kind: SecondaryActionKind) -> ActionRisk {
    match kind {
        SecondaryActionKind::Run => action.risk,
        // Running an action in a terminal hands its text to a shell, so it is
        // always at least Shell risk — even for an action that is otherwise
        // blocked (whose `value()` falls back to manifest-controlled text).
        SecondaryActionKind::RunInTerminal => ActionRisk::Shell,
        SecondaryActionKind::DeleteClipboardItem => ActionRisk::Destructive,
        SecondaryActionKind::ClearClipboardHistory => ActionRisk::ClipboardClear,
        _ => ActionRisk::Normal,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionPanelSection {
    Primary,
    Manage,
    Clipboard,
    Danger,
}

impl ActionPanelSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::Primary => "Primary",
            Self::Manage => "Manage",
            Self::Clipboard => "Clipboard",
            Self::Danger => "Danger",
        }
    }

    pub fn is_danger(self) -> bool {
        matches!(self, Self::Danger)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LauncherCommand {
    AiChat,
    AiChatWithPrompt(String),
    Audio,
    Dashboard,
    Emoji,
    Fonts,
    Media,
    Network,
    Notifications,
    SystemMonitor,
    WindowGrid,
    CreateSnippet(String),
}

#[derive(Debug, Clone)]
pub struct SecondaryAction {
    pub kind: SecondaryActionKind,
    pub title: String,
    pub icon_name: String,
    pub section: ActionPanelSection,
}

impl SecondaryAction {
    pub(crate) fn new(
        kind: SecondaryActionKind,
        title: impl Into<String>,
        icon_name: impl Into<String>,
        section: ActionPanelSection,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            icon_name: icon_name.into(),
            section,
        }
    }
}

impl Action {
    pub(crate) fn new(
        category: impl Into<String>,
        title: impl Into<String>,
        kind: ActionKind,
        score: i32,
    ) -> Self {
        Self {
            category: category.into(),
            title: title.into(),
            subtitle: String::new(),
            icon_name: "system-run-symbolic".to_string(),
            risk: ActionRisk::Normal,
            kind,
            score,
            script_mode: None,
            capabilities: CapabilitySet::trusted(),
            origin: None,
            snippet_id: None,
            snippet_prefix: String::new(),
            runs_in_terminal: false,
        }
    }

    pub(crate) fn with_snippet_origin(
        mut self,
        id: Option<i64>,
        prefix: impl Into<String>,
    ) -> Self {
        self.snippet_id = id;
        self.snippet_prefix = prefix.into();
        self
    }

    pub(crate) fn with_origin(mut self, extension_id: impl Into<String>) -> Self {
        self.origin = Some(extension_id.into());
        self
    }

    /// The capabilities this action would ask for, as the audit log names them.
    pub(crate) fn audit_capability(&self) -> String {
        match &self.kind {
            ActionKind::Form(_) | ActionKind::JsonCommand(_) => {
                Capability::Shell.label().to_string()
            }
            _ => self
                .execution_request()
                .map(|request| capability_labels(&request.required_capabilities()))
                .unwrap_or_default(),
        }
    }

    /// [`value`](Self::value) without what must not reach the audit log; see
    /// [`ExecutionRequest::audit_detail`].
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    fn audit_detail(&self) -> String {
        match &self.kind {
            ActionKind::Shell(command) => command.audit_text(),
            ActionKind::JsonCommand(command) => command.command.audit_text(),
            ActionKind::Command(command) => command.audit_text(),
            ActionKind::Copy(text) => format!("{} characters", text.chars().count()),
            ActionKind::HttpCopy(_) => "HTTP request".to_string(),
            // A form's text is its template already.
            _ => self.value(),
        }
    }

    /// Log a run that does not pass through [`execute`] (scripts, JSON
    /// commands): confirmed when its risk asked first, granted otherwise.
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub(crate) fn audit_ran(&self) {
        if let Some(extension) = &self.origin {
            let outcome = if self.risk.requires_confirmation() {
                crate::audit::Outcome::Confirmed
            } else {
                crate::audit::Outcome::Granted
            };
            crate::audit::record(
                extension,
                &self.audit_capability(),
                &self.audit_detail(),
                outcome,
            );
        }
    }

    /// Log that the user dismissed this action's confirmation.
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub(crate) fn audit_cancelled(&self) {
        if let Some(extension) = &self.origin {
            crate::audit::record(
                extension,
                &self.audit_capability(),
                &self.audit_detail(),
                crate::audit::Outcome::Cancelled,
            );
        }
    }

    pub(crate) fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = subtitle.into();
        self
    }

    pub(crate) fn with_icon(mut self, icon_name: impl Into<String>) -> Self {
        self.icon_name = icon_name.into();
        self
    }

    pub(crate) fn with_risk(mut self, risk: ActionRisk) -> Self {
        self.risk = risk;
        self
    }

    pub(crate) fn with_capabilities(mut self, capabilities: impl Into<CapabilitySet>) -> Self {
        self.capabilities = capabilities.into();
        self
    }

    pub fn with_script_mode(mut self, mode: ScriptMode) -> Self {
        self.script_mode = Some(mode);
        self
    }

    pub fn script_mode(&self) -> Option<ScriptMode> {
        self.script_mode
    }

    pub fn run(&self) {
        let _ = self.run_with_policy(ExecutionPolicy::interactive());
    }

    pub fn execution_decision(&self) -> ExecutionDecision {
        ExecutionPolicy::interactive().decide(self)
    }

    pub(crate) fn execution_request(&self) -> Option<ExecutionRequest> {
        match &self.kind {
            ActionKind::OpenPath(path) => Some(ExecutionRequest::OpenPath(path.clone())),
            ActionKind::OpenUrl(url) => Some(ExecutionRequest::OpenUrl(url.clone())),
            ActionKind::Copy(text) => Some(ExecutionRequest::Copy(text.clone())),
            ActionKind::Shell(command) => Some(ExecutionRequest::Shell {
                command: command.clone(),
            }),
            ActionKind::Command(command) => Some(ExecutionRequest::Command(command.clone())),
            ActionKind::HttpCopy(req) => Some(ExecutionRequest::Http(req.clone())),
            ActionKind::QuickAi { task, request } => Some(ExecutionRequest::QuickAi {
                task: task.clone(),
                request: request.clone(),
            }),
            ActionKind::Media(control) => Some(ExecutionRequest::Media(*control)),
            ActionKind::Notification(action) => Some(ExecutionRequest::Notification(*action)),
            ActionKind::KillProcess { pid, start_time } => Some(ExecutionRequest::KillProcess {
                pid: *pid,
                start_time: *start_time,
            }),
            ActionKind::ExtensionItem { binary, id } => Some(ExecutionRequest::ExtensionExec {
                binary: binary.clone(),
                id: id.clone(),
                granted: self.capabilities.clone(),
            }),
            ActionKind::Launcher(_)
            | ActionKind::Form(_)
            | ActionKind::JsonCommand(_)
            | ActionKind::None => None,
        }
    }

    pub(crate) fn run_with_policy(&self, policy: ExecutionPolicy) -> ExecutionDecision {
        let ticket = ExecutionTicket::for_action(policy, self);
        let Some(request) = self.execution_request() else {
            self.audit_blocked_origin();
            return ExecutionDecision::Denied("action has no executable request".to_string());
        };
        execute(request, &ticket)
    }

    /// R3.1: [`Self::run_with_policy`] that also reports what execution did.
    pub(crate) fn run_with_policy_outcome(&self, policy: ExecutionPolicy) -> Outcome {
        let ticket = ExecutionTicket::for_action(policy, self);
        let Some(request) = self.execution_request() else {
            self.audit_blocked_origin();
            return Outcome::Denied("This action has nothing runnable".to_string());
        };
        execute_outcome(request, &ticket)
    }

    /// A row an extension produced but the gate blocked at build time
    /// (`Blocked: … requires …`): the user tried it, so log the refusal.
    fn audit_blocked_origin(&self) {
        if let Some(extension) = &self.origin
            && self.subtitle.contains("Blocked:")
        {
            crate::audit::record(
                extension,
                blocked_capability(&self.subtitle),
                &self.subtitle,
                crate::audit::Outcome::Denied,
            );
        }
    }

    pub fn launcher_command(&self) -> Option<LauncherCommand> {
        match &self.kind {
            ActionKind::Launcher(command) => Some(command.clone()),
            _ => None,
        }
    }

    pub fn form_data(&self) -> Option<&ActionForm> {
        match &self.kind {
            ActionKind::Form(f) => Some(f),
            _ => None,
        }
    }

    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub(crate) fn json_command_data(&self) -> Option<&JsonCommandAction> {
        match &self.kind {
            ActionKind::JsonCommand(command) => Some(command),
            _ => None,
        }
    }

    /// R3.1: copies the value and says whether it worked, so the caller does
    /// not show "Copied" when `wl-copy`/`xclip` is missing.
    pub fn copy_value(&self) -> Outcome {
        execute_outcome(
            ExecutionRequest::Copy(self.value()),
            &ExecutionTicket::confirmed(),
        )
    }

    pub fn value(&self) -> String {
        match &self.kind {
            ActionKind::OpenUrl(command) => command.clone(),
            ActionKind::Shell(command) => command.command.clone(),
            ActionKind::Command(command) => command.display(),
            ActionKind::OpenPath(path) => path.display().to_string(),
            ActionKind::Copy(text) => text.clone(),
            // The selection is not known until it runs.
            ActionKind::QuickAi { .. } => self.title.clone(),
            ActionKind::HttpCopy(req) => match req {
                HttpRequest::Translate { text, .. } => text.clone(),
                HttpRequest::LocalAiGenerate { query, .. } => query.clone(),
                HttpRequest::AiChat { query, .. } => query.clone(),
            },
            ActionKind::Launcher(_) => self.title.clone(),
            // The id is the value a row shows and copies; the binary is not.
            ActionKind::ExtensionItem { id, .. } => id.clone(),
            ActionKind::Form(form) => form.command.display(),
            ActionKind::JsonCommand(command) => command.command.command.clone(),
            ActionKind::Media(_) => self.title.clone(),
            ActionKind::Notification(_) => self.title.clone(),
            ActionKind::KillProcess { pid, .. } => pid.to_string(),
            ActionKind::None => self.title.clone(),
        }
    }

    pub fn parent_dir(&self) -> Option<PathBuf> {
        match &self.kind {
            ActionKind::OpenPath(path) => path.parent().map(Path::to_path_buf),
            _ => None,
        }
    }

    pub fn open_parent_dir(&self) -> Option<Outcome> {
        let parent = self.parent_dir()?;
        Some(execute_outcome(
            ExecutionRequest::Command(ProcessCommand::new(
                "xdg-open",
                vec![parent.display().to_string()],
            )),
            &ExecutionTicket::confirmed(),
        ))
    }

    pub fn identity(&self) -> String {
        format!("{}:{}", self.category, self.title)
    }
}

/// **The** execution point of the daemon. Every path that can run a command,
/// open a URL or path, copy to the clipboard, or touch the network must go
/// through here: [`ExecutionTicket::preflight`] enforces the capability ceiling
/// and the confirmation gate before anything is spawned (fail-closed).
///
/// `run_verified_request` below is private and has exactly one caller — this
/// function; `grep -rn "run_execution_request" src/` is expected to stay empty.
pub(crate) fn execute(request: ExecutionRequest, ticket: &ExecutionTicket) -> ExecutionDecision {
    let decision = ticket.preflight(Some(&request));
    if let Some(extension) = &ticket.origin {
        audit_decision(extension, &request, ticket, &decision);
    }
    match decision {
        ExecutionDecision::RunNow => {
            let _ = run_verified_request(request, ticket.origin.clone());
            ExecutionDecision::RunNow
        }
        decision => decision,
    }
}

/// R3.1: like [`execute`], but reports what the execution did (or why it
/// refused) as an [`Outcome`] the caller can show to the user.
pub(crate) fn execute_outcome(request: ExecutionRequest, ticket: &ExecutionTicket) -> Outcome {
    let decision = ticket.preflight(Some(&request));
    if let Some(extension) = &ticket.origin {
        audit_decision(extension, &request, ticket, &decision);
    }
    match decision {
        ExecutionDecision::RunNow => run_verified_request(request, ticket.origin.clone()),
        ExecutionDecision::Denied(reason) => Outcome::Denied(reason),
        ExecutionDecision::NeedsConfirmation(risk) => {
            Outcome::Denied(format!("{}: confirmation required", risk.label()))
        }
    }
}

/// One audit row per decision on an extension's request. `NeedsConfirmation`
/// writes nothing: the confirmation panel that follows logs either the
/// confirmed run (back through here) or the cancel.
fn audit_decision(
    extension: &str,
    request: &ExecutionRequest,
    ticket: &ExecutionTicket,
    decision: &ExecutionDecision,
) {
    use crate::audit::Outcome as AuditOutcome;
    let outcome = match decision {
        ExecutionDecision::RunNow if ticket.policy.is_confirmed() => AuditOutcome::Confirmed,
        ExecutionDecision::RunNow => AuditOutcome::Granted,
        ExecutionDecision::Denied(_) => AuditOutcome::Denied,
        ExecutionDecision::NeedsConfirmation(_) => return,
    };
    crate::audit::record(
        extension,
        &capability_labels(&request.required_capabilities()),
        &request.audit_detail(),
        outcome,
    );
}

/// The capability a `Blocked: … requires … ["name"]` subtitle names first.
fn blocked_capability(subtitle: &str) -> &str {
    subtitle
        .split_once("[\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(name, _)| name)
        .unwrap_or(if subtitle.contains("protocol") {
            "protocol"
        } else {
            "unknown"
        })
}

/// Private tail of [`execute`]: only reached once a request passed preflight.
fn run_verified_request(request: ExecutionRequest, origin: Option<String>) -> Outcome {
    #[cfg(test)]
    EXEC_COUNT.with(|count| count.set(count.get() + 1));
    match request {
        ExecutionRequest::Shell { command } => spawn_shell(&command),
        ExecutionRequest::Command(command) => spawn_command(&command),
        ExecutionRequest::OpenPath(path) => spawn_command(&ProcessCommand::new(
            "xdg-open",
            vec![path.to_string_lossy().to_string()],
        )),
        ExecutionRequest::OpenUrl(url) => {
            spawn_command(&ProcessCommand::new("xdg-open", vec![url]))
        }
        ExecutionRequest::Copy(text) => copy_to_clipboard(&text),
        ExecutionRequest::Http(req) => {
            // Network round-trips (translate / OpenAI / Ollama) can take
            // seconds. Run them off the caller's thread so the GUI never
            // freezes; `copy_to_clipboard` shells out to wl-copy/xclip and is
            // safe to call from a worker thread.
            let busy = crate::busy::busy();
            std::thread::spawn(move || {
                let _busy = busy;
                if let Some(result) = execute_http_request(&req) {
                    if let Outcome::Failed(reason) | Outcome::Denied(reason) =
                        copy_to_clipboard(&result)
                    {
                        report_quick_ai_message(&reason);
                    }
                } else {
                    #[cfg(feature = "gui")]
                    glib::idle_add_once(move || {
                        crate::services::notifications::push_notification(
                            "Zeshicast",
                            "HTTP request failed",
                            "Check AI or translation endpoint configuration",
                            0,
                        );
                        if !crate::services::notifications::is_dnd_enabled() {
                            feedback::emit(feedback::Feedback::Notice {
                                summary: "HTTP request failed",
                                body: "Check AI or translation endpoint configuration",
                            });
                        }
                    });
                    log::warn!("HTTP request failed; there is no result to copy");
                }
            });
            Outcome::Ok("Request sent".to_string())
        }
        ExecutionRequest::QuickAi { task, request } => {
            // Seconds of model time: off the caller's thread. By the time it
            // answers, the palette is gone and the window with the selection
            // has focus again, so the paste lands there.
            let busy = crate::busy::busy();
            std::thread::spawn(move || {
                let _busy = busy;
                run_quick_ai(&task, &request);
            });
            Outcome::Ok("Asking the AI…".to_string())
        }
        ExecutionRequest::ExtensionExec {
            binary,
            id,
            granted,
        } => {
            // A JSON-RPC round trip with its own timeout: keep it off the
            // caller's thread, like the HTTP round trips above.
            let busy = crate::busy::busy();
            std::thread::spawn(move || {
                let _busy = busy;
                run_extension_item(&binary, &id, &granted, origin.as_deref())
            });
            Outcome::Ok("Running extension item".to_string())
        }
        ExecutionRequest::Media(control) => {
            crate::services::media::media_control(control);
            Outcome::Ok("Done".to_string())
        }
        ExecutionRequest::Notification(action) => {
            match action {
                crate::services::notifications::NotificationAction::ToggleDnd => {
                    crate::services::notifications::toggle_dnd();
                }
                crate::services::notifications::NotificationAction::ClearAll => {
                    crate::services::notifications::clear_by_command();
                }
            }
            Outcome::Ok("Done".to_string())
        }
        ExecutionRequest::KillProcess { pid, start_time } => {
            if crate::services::system_stats::kill_process_if_start_time_matches(pid, start_time) {
                Outcome::Ok(format!("Terminated process {pid}"))
            } else {
                log::warn!("not killing {pid}: it is no longer the process that was shown");
                Outcome::Failed(format!("Process {pid} is no longer running"))
            }
        }
    }
}

/// Quick AI's steps with the I/O passed in: the selection is read here and
/// only here; nothing is asked without one.
pub(crate) fn quick_ai_answer(
    task: &crate::action::quick_ai::QuickAiTask,
    template: &HttpRequest,
    read_selection: impl FnOnce() -> Option<String>,
    ask: impl FnOnce(&HttpRequest) -> Option<String>,
) -> Result<String, &'static str> {
    let selection = read_selection()
        .filter(|text| !text.trim().is_empty())
        .ok_or("Nothing is selected: select text in a window, then run it again")?;
    let request = crate::action::quick_ai::with_prompt(template, task.prompt(&selection));
    let answer = ask(&request).ok_or("The AI endpoint did not answer: check Settings → AI")?;
    let answer = answer.trim();
    if answer.is_empty() {
        return Err("The AI endpoint answered with nothing");
    }
    Ok(answer.to_string())
}

/// The Wayland PRIMARY selection: what is highlighted, without Ctrl+C.
#[cfg(feature = "gui")]
fn read_primary_selection() -> Option<String> {
    let mut command = Command::new("wl-paste");
    command.args(["--primary", "--no-newline", "--type", "text"]);
    let run = crate::process::run_capped(
        &mut command,
        std::time::Duration::from_secs(2),
        256 * 1024,
        4096,
    )
    .ok()?;
    run.status
        .success()
        .then(|| String::from_utf8_lossy(&run.stdout).into_owned())
}

#[cfg(not(feature = "gui"))]
fn read_primary_selection() -> Option<String> {
    None
}

fn run_quick_ai(task: &crate::action::quick_ai::QuickAiTask, template: &HttpRequest) {
    match quick_ai_answer(task, template, read_primary_selection, execute_http_request) {
        Ok(answer) => {
            if let Outcome::Failed(reason) | Outcome::Denied(reason) = copy_to_clipboard(&answer) {
                report_quick_ai_message(&reason);
                return;
            }
            if crate::services::text_input::is_wtype_available() {
                crate::services::text_input::paste_via_wtype();
            } else {
                report_quick_ai("The result is on the clipboard (install wtype to paste it)");
            }
        }
        Err(message) => report_quick_ai(message),
    }
}

fn report_quick_ai(message: &'static str) {
    log::warn!("quick AI: {message}");
    #[cfg(feature = "gui")]
    glib::idle_add_once(move || {
        crate::services::notifications::push_notification("Zeshicast", "Quick AI", message, 0);
        if !crate::services::notifications::is_dnd_enabled() {
            feedback::emit(feedback::Feedback::Notice {
                summary: "Quick AI",
                body: message,
            });
        }
    });
}

/// R3.2: a runtime failure line (not a compile-time prompt) still becomes an
/// error toast on the UI thread.
fn report_quick_ai_message(message: &str) {
    log::warn!("quick AI: {message}");
    #[cfg(feature = "gui")]
    {
        let message = message.to_string();
        glib::idle_add_once(move || {
            feedback::emit(feedback::Feedback::ErrorToast(&message));
        });
    }
}

/// How long one extension `execute` call may run before its child is killed.
const EXTENSION_EXEC_TIMEOUT_MS: u64 = 5_000;

/// How long `wl-copy`/`xclip` may take before it is killed (N-7).
const COPY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);
/// Run one extension item over the extension's own JSON-RPC protocol (P1.5c).
///
/// This is what an extension result does now: the *extension* decides what the
/// id means. Previously the id was handed to `sh -c` as if it were a command
/// line, so an item whose id happened to look like a command ran that command
/// instead of the item the user picked.
fn run_extension_item(binary: &Path, id: &str, granted: &CapabilitySet, origin: Option<&str>) {
    let reply = match crate::services::extension_protocol::execute(
        binary,
        id,
        None,
        EXTENSION_EXEC_TIMEOUT_MS,
    ) {
        Ok(reply) => reply,
        Err(error) => {
            report_extension_problem(&format!("'{id}' failed: {error}"));
            return;
        }
    };

    if !reply.success {
        let detail = reply
            .output
            .clone()
            .unwrap_or_else(|| "the extension refused the item".to_string());
        report_extension_problem(&format!("'{id}': {detail}"));
        return;
    }

    for effect in extension_reply_effects(&reply, granted, origin) {
        apply_extension_effect(effect);
    }

    if let Some(message) = reply.output.clone().or_else(|| reply.notify.clone()) {
        crate::services::notifications::push_notification("Zeshicast", "Extension", &message, 0);
    }
}

/// The effects an extension's reply may have, filtered through the same gate the
/// items themselves pass (fail closed): a reply asking for more than the
/// manifest granted is dropped, not applied.
fn extension_reply_effects(
    reply: &crate::services::extension_protocol::ExtensionExecuteResult,
    granted: &CapabilitySet,
    origin: Option<&str>,
) -> Vec<ActionKind> {
    use crate::action::intent::{ActionIntent, gate_action_intent};

    let granted: Vec<Capability> = granted.iter().collect();
    let requested = [
        reply.open_url.clone().map(ActionIntent::OpenUrl),
        reply.copy_text.clone().map(ActionIntent::Copy),
    ];

    requested
        .into_iter()
        .flatten()
        .filter_map(|intent| {
            // A denial here means "do not do this", never "do it anyway".
            let detail = match &intent {
                ActionIntent::OpenUrl(url) => format!("reply open_url {url}"),
                _ => "reply copy_text".to_string(),
            };
            let gated = gate_action_intent(intent, &granted);
            if let (Some(extension), Some(denial)) = (origin, &gated.denial) {
                crate::audit::record(
                    extension,
                    blocked_capability(denial),
                    &detail,
                    crate::audit::Outcome::Denied,
                );
            }
            gated.denial.is_none().then_some(gated.kind)
        })
        .collect()
}

/// Apply one effect an extension's reply asked for.
fn apply_extension_effect(effect: ActionKind) {
    match effect {
        ActionKind::OpenUrl(url) => {
            report_extension_outcome(spawn_command(&ProcessCommand::new("xdg-open", vec![url])));
        }
        ActionKind::OpenPath(path) => {
            report_extension_outcome(spawn_command(&ProcessCommand::new(
                "xdg-open",
                vec![path.to_string_lossy().to_string()],
            )));
        }
        ActionKind::Copy(text) => {
            report_extension_outcome(copy_to_clipboard(&text));
        }
        // `gate_action_intent` cannot let anything else through for the intents
        // above; doing nothing is the safe response if that ever changes.
        _ => {}
    }
}

/// Tell the user an extension item failed. The old path could not: it ran the id
/// as a shell command and whatever happened to stderr was invisible.
fn report_extension_problem(detail: &str) {
    log::warn!("extension item {detail}");
    crate::services::notifications::push_notification(
        "Zeshicast",
        "Extension item failed",
        detail,
        0,
    );
    feedback::emit(feedback::Feedback::ErrorToast(detail));
}

/// R3.2: an effect an extension's reply asked for used to be dropped without
/// a trace when its command failed to start or the copy failed.
fn report_extension_outcome(outcome: Outcome) {
    if let Outcome::Failed(reason) | Outcome::Denied(reason) = outcome {
        report_extension_problem(&reason);
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ActionKind {
    OpenPath(PathBuf),
    OpenUrl(String),
    Copy(String),
    Shell(ShellCommand),
    Command(ProcessCommand),
    HttpCopy(HttpRequest),
    /// Run an AI task on the selected text and paste the result (Q8.1).
    QuickAi {
        task: crate::action::quick_ai::QuickAiTask,
        request: HttpRequest,
    },
    Launcher(LauncherCommand),
    Form(ActionForm),
    JsonCommand(JsonCommandAction),
    /// Playback control routed to the active MPRIS player over D-Bus.
    Media(crate::services::media::MediaControl),
    /// Notification action routed to our own notification store.
    Notification(crate::services::notifications::NotificationAction),
    /// Terminate a process, but only if it is still the one the user saw: a PID
    /// can be reused, so the start time from `/proc/<pid>/stat` gates the kill.
    KillProcess {
        pid: u32,
        start_time: u64,
    },
    /// One item of an external extension, run over its own protocol.
    ExtensionItem {
        binary: PathBuf,
        id: String,
    },
    None,
}

#[derive(Debug, Clone)]
pub(crate) struct ShellCommand {
    pub(crate) command: String,
    pub(crate) env: HashMap<String, String>,
    /// See [`ShellCommand::with_template`].
    pub(crate) template: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ProcessCommand {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    pub(crate) env: HashMap<String, String>,
    /// See [`ProcessCommand::with_template`].
    pub(crate) template: Option<String>,
}

impl ProcessCommand {
    pub(crate) fn new(program: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            program: program.into(),
            args,
            env: HashMap::new(),
            template: None,
        }
    }

    pub(crate) fn with_env(
        program: impl Into<String>,
        args: Vec<String>,
        env: HashMap<String, String>,
    ) -> Self {
        Self {
            program: program.into(),
            args,
            env,
            template: None,
        }
    }

    /// Remember the text this command was expanded from. The audit log shows
    /// that instead of the values: they can be clipboard text or a secret
    /// preference, and the log is not encrypted.
    pub(crate) fn with_template(mut self, template: impl Into<String>) -> Self {
        self.template = Some(template.into());
        self
    }

    /// The command as the audit log shows it.
    fn audit_text(&self) -> String {
        self.template.clone().unwrap_or_else(|| self.display())
    }

    /// This command wrapped to run inside `terminal`. The terminal argv comes
    /// from the pure builder in `services::terminal`; wrapping it into a typed
    /// command happens here so `services` does not depend on `action`.
    pub(crate) fn in_terminal(&self, terminal: &str, hold: bool) -> ProcessCommand {
        let (program, args) =
            crate::services::terminal::terminal_argv(terminal, &self.program, &self.args, hold);
        let mut wrapped = ProcessCommand::with_env(program, args, self.env.clone());
        wrapped.template = self.template.clone();
        wrapped
    }

    pub(crate) fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

impl ShellCommand {
    pub(crate) fn new(command: impl Into<String>) -> Self {
        Self::with_env(command, HashMap::new())
    }

    pub(crate) fn with_env(command: impl Into<String>, env: HashMap<String, String>) -> Self {
        Self {
            command: command.into(),
            env,
            template: None,
        }
    }

    /// See [`ProcessCommand::with_template`].
    pub(crate) fn with_template(mut self, template: impl Into<String>) -> Self {
        self.template = Some(template.into());
        self
    }

    /// The command as the audit log shows it.
    pub(crate) fn audit_text(&self) -> String {
        self.template
            .clone()
            .unwrap_or_else(|| self.command.clone())
    }
}

fn spawn_shell(command: &ShellCommand) -> Outcome {
    let mut process = Command::new("sh");
    process.arg("-c").arg(&command.command).envs(&command.env);
    match crate::process::spawn_detached(&mut process) {
        // Deliberately no command text: the daemon's stdout may be read by
        // other processes and shell commands can embed secrets.
        Ok(child) => {
            log::info!("started: sh -c <command> (pid {})", child.pid());
            Outcome::Ok("Started shell command".to_string())
        }
        // No command text here either: placeholder-expanded commands can
        // carry secrets and the journal is not private.
        Err(error) => {
            log::warn!("failed to start shell command: {error}");
            Outcome::Failed(format!("Could not start the shell command: {error}"))
        }
    }
}

fn spawn_command(command: &ProcessCommand) -> Outcome {
    let mut process = Command::new(&command.program);
    process.args(&command.args).envs(&command.env);
    match crate::process::spawn_detached(&mut process) {
        Ok(child) => {
            log::info!("started: {} (pid {})", command.program, child.pid());
            Outcome::Ok(format!("Started {}", command.program))
        }
        Err(error) => {
            log::warn!("failed to start {}: {error}", command.program);
            Outcome::Failed(format!("Could not start {}: {error}", command.program))
        }
    }
}

fn copy_to_clipboard(text: &str) -> Outcome {
    if let Some(path) = crate::services::clipboard_store::clipboard_image_path(text) {
        if crate::services::clipboard_store::copy_clipboard_image(path) {
            log::info!("copied image to clipboard");
            return Outcome::Ok("Copied to clipboard".to_string());
        }
        log::warn!("copy failed; install wl-clipboard or xclip to copy images");
        return Outcome::Failed(
            "Could not copy the image — install wl-clipboard or xclip".to_string(),
        );
    }

    let copied =
        copy_with("wl-copy", &[], text) || copy_with("xclip", &["-selection", "clipboard"], text);

    if copied {
        log::info!("copied to clipboard");
        Outcome::Ok("Copied to clipboard".to_string())
    } else {
        // Never echo the copied value: it may be a secret and the journal is
        // not guaranteed to stay private either.
        log::warn!("copy failed; install wl-clipboard or xclip to copy automatically");
        Outcome::Failed(
            "Could not copy to the clipboard — install wl-clipboard or xclip".to_string(),
        )
    }
}

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn copy_text(text: &str) -> bool {
    matches!(copy_to_clipboard(text), Outcome::Ok(_))
}

fn copy_with(program: &str, args: &[&str], text: &str) -> bool {
    let Ok(child) = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
    else {
        return false;
    };
    // M-9: every early return below used to leave the writer running (and
    // unreaped). The guard kills and waits for it on all paths.
    let mut child = crate::process::ChildGuard::new(child);

    let Some(mut stdin) = child.child_mut().stdin.take() else {
        return false;
    };

    // The text is written from a thread: a writer that stops reading would
    // block `write_all` on a full pipe (64 KiB) with no deadline, on the main
    // thread for `ExecutionRequest::Copy`. Only the wait below can block,
    // and it gives up after COPY_TIMEOUT (N-7); the guard then kills the
    // child, which ends the write with a broken pipe.
    let bytes = text.as_bytes().to_vec();
    let (written_tx, written_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = written_tx.send(stdin.write_all(&bytes).is_ok());
    });

    let exited_ok = child
        .wait_timeout(COPY_TIMEOUT)
        .map(|status| status.success())
        .unwrap_or(false);
    // The writer has finished by the time the child exited (it read all of
    // stdin first); the short wait only guards against a forked helper that
    // kept the pipe open without reading.
    exited_ok
        && written_rx
            .recv_timeout(std::time::Duration::from_millis(500))
            .unwrap_or(false)
}

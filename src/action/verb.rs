//! The words for running an action (UI3-11, UI3-15): the result row, the
//! first row of Actions, its footer and the confirmation say the same verb.

#[cfg(feature = "gui")]
use super::SecondaryActionKind;
use super::{Action, ActionKind, ActionRisk};

impl Action {
    /// What Enter does, as one word. `pastes` is [`crate::app::Zeshicast::enter_pastes`].
    pub(crate) fn primary_verb(&self, pastes: bool) -> &'static str {
        if self.risk == ActionRisk::ProcessKill {
            return "Terminate";
        }
        if pastes {
            return "Paste";
        }
        // An application is opened, however its entry is started. A command
        // names its own category, so that alone does not make it a file.
        let runs_code = self.risk == ActionRisk::Shell
            || matches!(
                self.kind,
                ActionKind::JsonCommand(_) | ActionKind::ExtensionItem { .. }
            );
        if !runs_code && matches!(self.category.as_str(), "App" | "Window" | "File") {
            return "Open";
        }
        match &self.kind {
            ActionKind::OpenPath(_) | ActionKind::OpenUrl(_) | ActionKind::Launcher(_) => "Open",
            ActionKind::Copy(_) => "Copy",
            ActionKind::KillProcess { .. } => "Terminate",
            _ => "Run",
        }
    }
}

#[cfg(feature = "gui")]
/// What Enter on an Actions row does: the footer's word for the selected row.
/// `None` is "Set alias" and "Edit snippet", which are not secondary actions.
pub(crate) fn panel_verb(kind: Option<SecondaryActionKind>, primary: &'static str) -> &'static str {
    use SecondaryActionKind as Kind;
    match kind {
        None => "Edit",
        Some(Kind::Run) => primary,
        Some(Kind::RunInTerminal) => "Run",
        Some(Kind::CopyValue | Kind::CopyHotkeyBinding) => "Copy",
        Some(Kind::Paste | Kind::PasteAsPlainText) => "Paste",
        Some(Kind::TypeText) => "Type",
        Some(Kind::OpenParent) => "Open",
        Some(Kind::Pin) => "Pin",
        Some(Kind::Unpin) => "Unpin",
        Some(Kind::DeleteClipboardItem) => "Delete",
        Some(Kind::ClearClipboardHistory) => "Clear",
    }
}

#[cfg(any(test, feature = "gui"))]
/// The text of a confirmation panel: the question names the action and what
/// it acts on, the button repeats its verb.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfirmWords {
    pub(crate) title: String,
    pub(crate) button: String,
    /// What is lost, when the command itself does not say it.
    pub(crate) consequence: Option<&'static str>,
}

#[cfg(any(test, feature = "gui"))]
/// Words only: whether to ask is decided by the risk and the policy.
pub(crate) fn confirm_words(action: &Action, risk: ActionRisk) -> ConfirmWords {
    let words = |title: String, button: &str, consequence| ConfirmWords {
        title,
        button: button.to_string(),
        consequence,
    };
    match risk {
        // Power and unit rows are built in: their titles are ours to repeat.
        ActionRisk::SystemPower => words(
            format!("{}?", action.title),
            &action.title,
            Some("Work that is not saved in open applications is lost."),
        ),
        ActionRisk::Destructive if action.category == "Unit" => words(
            format!("{}?", action.title),
            action.title.split(' ').next().unwrap_or("Run"),
            Some("Whatever the service has not saved is lost."),
        ),
        ActionRisk::Destructive if action.category == "Clipboard" => {
            words("Delete clipboard entry?".to_string(), "Delete entry", None)
        }
        ActionRisk::ProcessKill => words(
            format!("{}?", action.title),
            "Terminate",
            Some("Work that it has not saved is lost."),
        ),
        ActionRisk::ClipboardClear => words(
            "Clear clipboard history?".to_string(),
            "Clear history",
            None,
        ),
        // A shell command's title may come from a manifest: it stays in the
        // body, under a question that says what kind of thing will run.
        ActionRisk::Shell | ActionRisk::Destructive | ActionRisk::Normal => {
            words(format!("{}?", risk.label()), "Run", None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{ProcessCommand, ShellCommand};

    fn action(category: &str, title: &str, kind: ActionKind) -> Action {
        Action::new(category, title, kind, 0)
    }

    fn shell() -> ActionKind {
        ActionKind::Shell(ShellCommand::new("true"))
    }

    #[test]
    fn open_for_things_run_for_commands_copy_and_paste_for_values() {
        let command = ActionKind::Command(ProcessCommand::new("x", Vec::new()));
        assert_eq!(action("App", "Files", command).primary_verb(false), "Open");
        let url = ActionKind::OpenUrl("https://example.com".to_string());
        assert_eq!(action("Web", "Example", url).primary_verb(false), "Open");
        assert_eq!(action("System", "Lock", shell()).primary_verb(false), "Run");
        let copy = ActionKind::Copy("x".to_string());
        assert_eq!(
            action("Calculator", "4", copy.clone()).primary_verb(false),
            "Copy"
        );
        assert_eq!(action("Clipboard", "x", copy).primary_verb(true), "Paste");
        let kill = action("Process", "Terminate x (1)", shell()).with_risk(ActionRisk::ProcessKill);
        assert_eq!(kill.primary_verb(false), "Terminate");
        let disguised = action("File", "notes.txt", shell()).with_risk(ActionRisk::Shell);
        assert_eq!(disguised.primary_verb(false), "Run");
    }

    #[test]
    fn the_confirmation_names_the_action_and_the_button_repeats_it() {
        let cases = [
            ("System", "Power off", ActionRisk::SystemPower, "Power off"),
            ("Unit", "Restart sync", ActionRisk::Destructive, "Restart"),
            ("Unit", "Stop sync", ActionRisk::Destructive, "Stop"),
            (
                "Process",
                "Terminate x (1)",
                ActionRisk::ProcessKill,
                "Terminate",
            ),
        ];
        for (category, title, risk, button) in cases {
            let words = confirm_words(&action(category, title, shell()), risk);
            assert_eq!(words.title, format!("{title}?"));
            assert_eq!(words.button, button, "{title}");
            assert!(words.consequence.is_some(), "{title}");
        }
        let entry = action("Clipboard", "x", ActionKind::Copy("x".to_string()));
        let words = confirm_words(&entry, ActionRisk::Destructive);
        assert_eq!(words.title, "Delete clipboard entry?");
        assert_eq!(words.button, "Delete entry");
    }

    #[test]
    fn a_manifest_title_never_names_the_button_of_a_shell_confirmation() {
        let hostile = action("Extension", "Cancel", shell());
        let words = confirm_words(&hostile, ActionRisk::Shell);
        assert_eq!(words.title, "Run shell command?");
        assert_eq!(words.button, "Run");
    }
}

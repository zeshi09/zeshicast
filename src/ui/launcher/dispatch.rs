//! One dispatch for "run this action" and one for "open this view" (R8.6).
//!
//! Enter, the Run button, a click on a row, the deferred Enter (R2.1) and
//! `--cmd run` (Q1.5) all run an action through [`dispatch_action`]; the row
//! click used to carry its own copy of the match. Views are opened through
//! [`show_view`], whatever named them: a launcher command, a global shortcut
//! or a view name from the command line or a deep link.

use super::*;
use crate::action::LauncherCommand;
use crate::services::notifications::NotificationAction;
use crate::ui::LauncherView;
use crate::ui::shortcuts::ShortcutAction;

/// Where an action goes when it is run as Enter runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ActionRoute {
    /// A launcher command: opens a view or the snippet editor.
    Launcher(LauncherCommand),
    /// Asks for its arguments in a form first.
    Form,
    /// A JSON command whose output replaces the results.
    JsonCommand,
    /// A script whose output is captured (R3.5).
    Script,
    /// Everything else: the risk gate, then `action::execute`.
    Direct,
}

pub(crate) fn action_route(action: &Action) -> ActionRoute {
    if let Some(command) = action.launcher_command() {
        ActionRoute::Launcher(command)
    } else if action.form_data().is_some() {
        ActionRoute::Form
    } else if action.json_command_data().is_some() {
        ActionRoute::JsonCommand
    } else if !matches!(action.kind, ActionKind::None)
        && (action.category == "Script" || action.script_mode().is_some())
    {
        // A blocked script (no kind) is not a run: the ordinary path refuses
        // it and audits the refusal.
        ActionRoute::Script
    } else {
        ActionRoute::Direct
    }
}

/// Run the selected result row, if there is one.
pub(crate) fn run_selected(ctx: &LauncherContext) {
    if let Some(action) = selected_action(&ctx.list, &ctx.results) {
        dispatch_action(ctx, action);
    }
}

/// Run `action` exactly as Enter runs a selected row: launcher commands open
/// their view, forms ask for arguments, JSON commands and scripts stream into
/// their views, everything else goes through `run_action_or_confirm` with
/// its risk gate. `--cmd run` uses this so it can never take a shortcut
/// (Q1.5).
pub(crate) fn dispatch_action(ctx: &LauncherContext, action: Action) {
    match action_route(&action) {
        ActionRoute::Launcher(LauncherCommand::CreateSnippet(content)) => {
            crate::ui::show_snippet_editor_panel(
                &ctx.window,
                &ctx.launcher,
                None,
                "",
                "",
                &content,
                || {},
            );
        }
        ActionRoute::Launcher(command @ LauncherCommand::AiChatWithPrompt(_)) => {
            run_launcher_command(ctx, command);
            ask_ai_from_view(&ctx.launcher, &ctx.views.ai_chat_view);
        }
        ActionRoute::Launcher(command) => run_launcher_command(ctx, command),
        ActionRoute::Form => show_form_for_action(ctx, action),
        ActionRoute::JsonCommand => {
            run_json_command_action_or_confirm(
                &ctx.window,
                &ctx.entry,
                &ctx.list,
                &ctx.results,
                &ctx.launcher,
                action,
            );
        }
        ActionRoute::Script => execute_script_action_gated(ctx, action),
        // Its undo is Ctrl+Z in the palette, so the palette stays open, on the
        // history it cleared.
        ActionRoute::Direct
            if ctx.window.is_visible()
                && matches!(
                    action.kind,
                    ActionKind::Notification(NotificationAction::ClearAll)
                ) =>
        {
            report_outcome(ctx.launcher.borrow_mut().run_action_outcome(&action));
            show_view(ctx, LauncherView::Notifications);
        }
        ActionRoute::Direct => run_action_or_confirm(&ctx.window, &ctx.launcher, &ctx.hold, action),
    }
}

/// The view a launcher command opens; `None` for the snippet editor, which
/// is a panel rather than a view.
pub(crate) fn launcher_command_view(command: &LauncherCommand) -> Option<LauncherView> {
    Some(match command {
        LauncherCommand::AiChat | LauncherCommand::AiChatWithPrompt(_) => LauncherView::AiChat,
        LauncherCommand::Audio => LauncherView::Audio,
        LauncherCommand::Dashboard => LauncherView::Dashboard,
        LauncherCommand::Emoji => LauncherView::Emoji,
        LauncherCommand::Fonts => LauncherView::Fonts,
        LauncherCommand::SystemMonitor => LauncherView::SystemMonitor,
        LauncherCommand::Media => LauncherView::Media,
        LauncherCommand::Network => LauncherView::Network,
        LauncherCommand::Notifications => LauncherView::Notifications,
        LauncherCommand::WindowGrid => LauncherView::WindowGrid,
        LauncherCommand::CreateSnippet(_) => return None,
    })
}

pub(crate) fn run_launcher_command(ctx: &LauncherContext, command: LauncherCommand) {
    if let Some(view) = launcher_command_view(&command) {
        show_view(ctx, view);
    }
    if let LauncherCommand::AiChatWithPrompt(prompt) = command {
        ctx.views.ai_chat_view.input.set_text(&prompt);
    }
}

/// The view a name from the command line or a `zeshicast://view/<name>` link
/// stands for.
pub(crate) fn view_by_name(name: &str) -> Option<LauncherView> {
    Some(match name {
        "dashboard" => LauncherView::Dashboard,
        "clipboard" => LauncherView::Clipboard,
        "network" => LauncherView::Network,
        "media" => LauncherView::Media,
        "audio" => LauncherView::Audio,
        "ai" => LauncherView::AiChat,
        "system" => LauncherView::SystemMonitor,
        "notifications" => LauncherView::Notifications,
        "emoji" => LauncherView::Emoji,
        "fonts" => LauncherView::Fonts,
        "grid" | "window-grid" => LauncherView::WindowGrid,
        _ => return None,
    })
}

/// Open a view by name (CLI flags, IPC, deep links). Returns false for an
/// unknown view name.
pub(crate) fn open_view_by_name(ctx: &LauncherContext, name: &str) -> bool {
    match view_by_name(name) {
        Some(view) => {
            show_view(ctx, view);
            true
        }
        None => false,
    }
}

/// The view a global "open" chord (R2.14) goes to.
pub(crate) fn shortcut_view(action: ShortcutAction) -> Option<LauncherView> {
    Some(match action {
        ShortcutAction::OpenActions => LauncherView::Actions,
        ShortcutAction::OpenSnippets => LauncherView::Snippets,
        ShortcutAction::OpenDashboard => LauncherView::Dashboard,
        ShortcutAction::OpenSystemMonitor => LauncherView::SystemMonitor,
        ShortcutAction::OpenAiChat => LauncherView::AiChat,
        ShortcutAction::OpenMedia => LauncherView::Media,
        ShortcutAction::OpenAudio => LauncherView::Audio,
        ShortcutAction::OpenNetwork => LauncherView::Network,
        ShortcutAction::OpenNotifications => LauncherView::Notifications,
        ShortcutAction::OpenClipboard => LauncherView::Clipboard,
        ShortcutAction::OpenExtensions => LauncherView::Extensions,
        ShortcutAction::OpenEmoji => LauncherView::Emoji,
        ShortcutAction::OpenFonts => LauncherView::Fonts,
        ShortcutAction::OpenPreferences => LauncherView::Preferences,
        _ => return None,
    })
}

/// Open `view`, filled and focused the way its own `show_*` function does.
pub(crate) fn show_view(ctx: &LauncherContext, view: LauncherView) {
    let LauncherContext {
        navigation,
        entry,
        action_bar,
        launcher,
        views,
        ..
    } = ctx;
    match view {
        LauncherView::Root => show_root_view(navigation, entry, action_bar),
        LauncherView::Actions => show_action_panel_view(ctx),
        LauncherView::AiChat => {
            show_ai_chat_view(navigation, entry, action_bar, &views.ai_chat_view)
        }
        LauncherView::Audio => show_audio_view(navigation, entry, action_bar, &views.audio_view),
        LauncherView::Clipboard => show_clipboard_view(
            navigation,
            entry,
            action_bar,
            &views.clipboard_view,
            &ctx.clipboard_items,
            launcher,
        ),
        LauncherView::Dashboard => {
            show_dashboard_view(navigation, entry, action_bar, &views.dashboard_view)
        }
        LauncherView::Emoji => show_emoji_view(navigation, entry, action_bar, &views.emoji_view),
        LauncherView::Fonts => {
            show_font_browser_view(navigation, entry, action_bar, &views.font_view)
        }
        LauncherView::Extensions => {
            show_extension_view(navigation, entry, action_bar, &views.extension_view.list)
        }
        LauncherView::Media => show_media_view(navigation, entry, action_bar, &views.media_view),
        LauncherView::Network => {
            show_network_view(navigation, entry, action_bar, &views.network_view.list)
        }
        LauncherView::Notifications => {
            show_notifications_view(navigation, entry, action_bar, &views.notifications_view)
        }
        LauncherView::Preferences => show_preferences_view(navigation, entry, action_bar),
        // Only a script run opens its output view: the run claims it with a
        // token (R3.5), see `show_script_output_view`.
        LauncherView::ScriptOutput => {}
        LauncherView::Snippets => show_snippet_view(
            navigation,
            entry,
            action_bar,
            &views.snippet_view.list,
            &ctx.snippet_items,
            launcher,
        ),
        LauncherView::SystemMonitor => {
            show_system_monitor_view(navigation, entry, action_bar, &views.system_monitor_view)
        }
        LauncherView::WindowGrid => {
            show_window_grid_view(navigation, entry, action_bar, &views.window_grid_view)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::ShellCommand;

    fn action(kind: ActionKind) -> Action {
        Action::new("Apps", "Item", kind, 0)
    }

    #[test]
    fn launcher_commands_route_to_their_view() {
        let routed = action_route(&action(ActionKind::Launcher(LauncherCommand::Dashboard)));
        assert_eq!(routed, ActionRoute::Launcher(LauncherCommand::Dashboard));
    }

    #[test]
    fn a_form_is_asked_for_before_anything_else_but_a_launcher_command() {
        let form = crate::action::ActionForm {
            name: "Form".into(),
            fields: Vec::new(),
            command: ActionFormCommand::Shell("true".into()),
            env: Default::default(),
            preferences: Default::default(),
            current_args: Default::default(),
            partial_query: String::new(),
            capabilities: Default::default(),
            risk: ActionRisk::Shell,
        };
        // Even a Script-category form asks for its arguments first.
        let mut scripted = action(ActionKind::Form(form));
        scripted.category = "Script".into();
        assert_eq!(action_route(&scripted), ActionRoute::Form);
    }

    #[test]
    fn json_commands_scripts_and_the_rest_are_told_apart() {
        let json = action(ActionKind::JsonCommand(crate::action::JsonCommandAction {
            category: "Ext".into(),
            command: ShellCommand::new("true"),
            capabilities: Vec::new(),
            score: 0,
            origin: None,
        }));
        assert_eq!(action_route(&json), ActionRoute::JsonCommand);

        let shell = || action(ActionKind::Shell(ShellCommand::new("/bin/true")));
        let mut by_category = shell();
        by_category.category = "Script".into();
        assert_eq!(action_route(&by_category), ActionRoute::Script);
        let by_mode = shell().with_script_mode(crate::action::ScriptMode::Silent);
        assert_eq!(action_route(&by_mode), ActionRoute::Script);

        // A script its manifest blocked must not be run or logged as run.
        let mut blocked = action(ActionKind::None).with_script_mode(by_mode.script_mode().unwrap());
        blocked.category = "Script".into();
        assert_eq!(action_route(&blocked), ActionRoute::Direct);

        assert_eq!(action_route(&shell()), ActionRoute::Direct);
        assert_eq!(
            action_route(&action(ActionKind::Copy("x".into()))),
            ActionRoute::Direct
        );
    }

    #[test]
    fn every_launcher_command_but_the_snippet_editor_opens_a_view() {
        let cases = [
            (LauncherCommand::AiChat, LauncherView::AiChat),
            (
                LauncherCommand::AiChatWithPrompt("hi".into()),
                LauncherView::AiChat,
            ),
            (LauncherCommand::Audio, LauncherView::Audio),
            (LauncherCommand::Dashboard, LauncherView::Dashboard),
            (LauncherCommand::Emoji, LauncherView::Emoji),
            (LauncherCommand::Fonts, LauncherView::Fonts),
            (LauncherCommand::SystemMonitor, LauncherView::SystemMonitor),
            (LauncherCommand::Media, LauncherView::Media),
            (LauncherCommand::Network, LauncherView::Network),
            (LauncherCommand::Notifications, LauncherView::Notifications),
            (LauncherCommand::WindowGrid, LauncherView::WindowGrid),
        ];
        for (command, view) in cases {
            assert_eq!(launcher_command_view(&command), Some(view), "{command:?}");
        }
        assert_eq!(
            launcher_command_view(&LauncherCommand::CreateSnippet("x".into())),
            None
        );
    }

    #[test]
    fn view_names_match_the_documented_set() {
        let cases = [
            ("dashboard", LauncherView::Dashboard),
            ("clipboard", LauncherView::Clipboard),
            ("network", LauncherView::Network),
            ("media", LauncherView::Media),
            ("audio", LauncherView::Audio),
            ("ai", LauncherView::AiChat),
            ("system", LauncherView::SystemMonitor),
            ("notifications", LauncherView::Notifications),
            ("emoji", LauncherView::Emoji),
            ("fonts", LauncherView::Fonts),
            ("grid", LauncherView::WindowGrid),
            ("window-grid", LauncherView::WindowGrid),
        ];
        for (name, view) in cases {
            assert_eq!(view_by_name(name), Some(view), "{name}");
        }
        for unknown in ["", "root", "snippets", "preferences", "Dashboard"] {
            assert_eq!(view_by_name(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn open_chords_go_to_their_view_and_nothing_else_opens_one() {
        let cases = [
            (ShortcutAction::OpenActions, LauncherView::Actions),
            (ShortcutAction::OpenSnippets, LauncherView::Snippets),
            (ShortcutAction::OpenDashboard, LauncherView::Dashboard),
            (
                ShortcutAction::OpenSystemMonitor,
                LauncherView::SystemMonitor,
            ),
            (ShortcutAction::OpenAiChat, LauncherView::AiChat),
            (ShortcutAction::OpenMedia, LauncherView::Media),
            (ShortcutAction::OpenAudio, LauncherView::Audio),
            (ShortcutAction::OpenNetwork, LauncherView::Network),
            (
                ShortcutAction::OpenNotifications,
                LauncherView::Notifications,
            ),
            (ShortcutAction::OpenClipboard, LauncherView::Clipboard),
            (ShortcutAction::OpenExtensions, LauncherView::Extensions),
            (ShortcutAction::OpenEmoji, LauncherView::Emoji),
            (ShortcutAction::OpenFonts, LauncherView::Fonts),
            (ShortcutAction::OpenPreferences, LauncherView::Preferences),
        ];
        for (action, view) in cases {
            assert_eq!(shortcut_view(action), Some(view), "{action:?}");
        }
        for action in [
            ShortcutAction::OpenLauncher,
            ShortcutAction::Undo,
            ShortcutAction::RunSelected,
            ShortcutAction::PinSelected,
        ] {
            assert_eq!(shortcut_view(action), None, "{action:?}");
        }
    }
}

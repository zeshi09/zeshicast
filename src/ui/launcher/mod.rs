use super::action_panel_controller::*;
use super::clipboard_capture::*;
use super::keybindings::*;
#[cfg(test)]
use crate::action::ActionRisk;
use crate::action::verb::{confirm_words, panel_verb};
use std::cell::RefCell;
use std::rc::Rc;

use crate::action::{
    Action, ActionFormCommand, ActionKind, SecondaryActionKind, secondary_action_risk,
};
use crate::app::{SnippetSummary, Zeshicast};
use crate::services::clipboard_store::{ClipboardKind, ClipboardSummary};
use crate::ui::launcher_helpers::{
    ai_snippet_name, ask_ai_from_view, preference_duration_ms, preference_enabled, preference_list,
};
use crate::ui::launcher_views::{
    show_ai_chat_view, show_audio_view, show_dashboard_view, show_emoji_view,
    show_font_browser_view, show_media_view, show_network_view, show_notifications_view,
    show_script_output_view, show_system_monitor_view, show_window_grid_view,
};
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, Box as GtkBox, Button, Entry, EventControllerKey, Label,
    ListBox, Orientation,
};

mod build;
mod context;
mod dispatch;
mod interaction;
mod results;
mod run;
mod scripts;
mod views;
mod wire;

pub(crate) use self::wire::action_bar::toggle_pin_selected;
/// The split modules (P5.2). Everything they define is re-exported at
/// `launcher::`, which is the path the rest of `ui` uses.
pub(crate) use self::{
    build::*, context::*, dispatch::*, interaction::*, results::*, run::*, scripts::*, views::*,
};

pub type WindowConfigurator = fn(&ApplicationWindow);

#[derive(Clone, Copy)]
pub(crate) enum NetworkCopyValue {
    Ip,
    Mac,
}

#[derive(Clone, Copy)]
pub(crate) enum NetworkCommandValue {
    ConnectWifi,
    DisconnectInterface,
}

#[derive(Clone, Copy)]
enum ClipboardFilter {
    All,
    Kind(ClipboardKind),
}

#[derive(Clone)]
pub struct GuiState {
    ctx: LauncherContext,
    /// R1.11: re-reads history and snippets after a key store that could not
    /// answer yet; returns whether the data became readable.
    retry_storage: Rc<dyn Fn() -> bool>,
}

pub fn ensure_ui(
    app: &Application,
    state: &Rc<RefCell<Option<GuiState>>>,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    daemon: bool,
    configure_window: WindowConfigurator,
) {
    // Only for this process's own command line: the caller refuses `--daemon`
    // from another process (P5-4), so a running launcher is never adopted.
    if daemon && hold.borrow().is_none() {
        *hold.borrow_mut() = Some(app.hold());
    }

    let built_before = UI_BUILT.with(std::cell::Cell::get);
    match ui_build_decision(state.borrow().is_some(), built_before) {
        UiBuild::Reuse => return,
        UiBuild::Refuse => {
            // R5.6 (M2): the palette of this process is gone and the process
            // is on its way out. Building it again would start a second
            // clipboard monitor, file index and layout watcher.
            log::warn!("the palette was closed and the process is exiting; not rebuilding it");
            return;
        }
        UiBuild::Build => {}
    }
    UI_BUILT.with(|built| built.set(true));
    let gui = build_ui(app, hold, configure_window);
    if daemon {
        gui.ctx.window.set_visible(false);
        warm_up_when_idle(&gui);
    } else {
        exit_when_closed(app, &gui.ctx.window, state, hold);
        present_launcher(&gui);
    }
    *state.borrow_mut() = Some(gui);
}

thread_local! {
    /// Whether this process has built its palette. The background services
    /// `build_ui` starts are process-wide and must start once (R5.6).
    static UI_BUILT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What `ensure_ui` does with the palette (R5.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UiBuild {
    /// There is a palette: use it.
    Reuse,
    /// The first palette of this process.
    Build,
    /// The palette was built and destroyed: the process is quitting.
    Refuse,
}

pub(crate) fn ui_build_decision(palette_exists: bool, built_before: bool) -> UiBuild {
    match (palette_exists, built_before) {
        (true, _) => UiBuild::Reuse,
        (false, false) => UiBuild::Build,
        (false, true) => UiBuild::Refuse,
    }
}

/// How often a closed non-daemon palette checks whether the process may go.
const EXIT_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// What a process without a daemon does after its palette was hidden (G5/G6,
/// R5.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AfterClose {
    /// The palette is back on screen, or the daemon holds the process: nothing
    /// to do.
    Stay,
    /// Still within the linger, a toast/OSD is on screen, or background work
    /// is unfinished: check again.
    Wait,
    /// Nothing is shown and the linger is over: quit.
    Quit,
}

pub(crate) fn after_close_decision(
    held: bool,
    palette_visible: bool,
    other_window_visible: bool,
    linger_over: bool,
    busy: bool,
) -> AfterClose {
    if held || palette_visible {
        AfterClose::Stay
    } else if other_window_visible || !linger_over || busy {
        AfterClose::Wait
    } else {
        AfterClose::Quit
    }
}

/// G5/G6 (R5.6, M2): without a daemon the palette is the process, but closing
/// it must not end the process under a toast that reports how the action went
/// (that toast's cached window used to keep the process alive, invisible,
/// and the next invocation was forwarded to it and built a second palette).
///
/// So closing only hides the palette; the process quits once the toast/OSD
/// linger ([`crate::ui::exit_deadline`]) is over and nothing is on screen. An
/// invocation in between finds the hidden palette and shows it again. If the
/// window is destroyed after all (shutdown), the state is cleared from an idle
/// callback, when no handler up the stack still borrows it.
fn exit_when_closed(
    app: &Application,
    window: &ApplicationWindow,
    state: &Rc<RefCell<Option<GuiState>>>,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
) {
    // Runs after `hide_on_close`, which lets the close proceed without a hold.
    window.connect_close_request(|window| {
        window.set_visible(false);
        glib::Propagation::Stop
    });
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
    {
        let app = app.clone();
        let hold = Rc::clone(hold);
        let timer = Rc::clone(&timer);
        window.connect_hide(move |window| {
            arm_exit_check(&app, &window.downgrade(), &hold, &timer);
        });
    }
    let app = app.clone();
    let state = Rc::downgrade(state);
    let hold = Rc::clone(hold);
    window.connect_destroy(move |window| {
        let weak_window = window.downgrade();
        let app = app.clone();
        let hold = Rc::clone(&hold);
        let timer = Rc::clone(&timer);
        let state = state.clone();
        glib::idle_add_local(move || {
            if let Some(state) = state.upgrade() {
                let Ok(mut slot) = state.try_borrow_mut() else {
                    return glib::ControlFlow::Continue;
                };
                slot.take();
            }
            arm_exit_check(&app, &weak_window, &hold, &timer);
            glib::ControlFlow::Break
        });
    });
}

/// (Re)starts the check behind [`after_close_decision`]; the latest close
/// sets the linger.
fn arm_exit_check(
    app: &Application,
    window: &glib::WeakRef<ApplicationWindow>,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    timer: &Rc<RefCell<Option<glib::SourceId>>>,
) {
    if let Some(previous) = timer.borrow_mut().take() {
        previous.remove();
    }
    let mut deadline = crate::ui::exit_deadline(std::time::Instant::now());
    let app = app.clone();
    let window = window.clone();
    let hold = Rc::clone(hold);
    let slot = Rc::clone(timer);
    let id = glib::timeout_add_local(EXIT_POLL, move || {
        let palette = window.upgrade();
        let busy = crate::busy::background_work_running();
        if busy {
            // The linger starts over once the work ends, so that what it
            // reports has time to appear.
            deadline = crate::ui::exit_deadline(std::time::Instant::now());
        }
        let decision = after_close_decision(
            hold.borrow().is_some(),
            palette.as_ref().is_some_and(|palette| palette.is_visible()),
            other_window_visible(palette.as_ref()),
            crate::ui::exit_is_due(deadline, std::time::Instant::now()),
            busy,
        );
        match decision {
            AfterClose::Wait => glib::ControlFlow::Continue,
            AfterClose::Stay => {
                // The source ends with this Break; forget it, not remove it.
                slot.borrow_mut().take();
                glib::ControlFlow::Break
            }
            AfterClose::Quit => {
                slot.borrow_mut().take();
                crate::ui::destroy_cached_windows();
                app.quit();
                glib::ControlFlow::Break
            }
        }
    });
    *timer.borrow_mut() = Some(id);
}

/// Whether a window other than the palette (a toast, a level OSD, a
/// notification) is on screen.
fn other_window_visible(palette: Option<&ApplicationWindow>) -> bool {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|toplevel| toplevel.downcast::<gtk::Window>().ok())
        .any(|window| {
            window.is_visible()
                && palette.is_none_or(|palette| window != *palette.upcast_ref::<gtk::Window>())
        })
}

/// The daemon's first show used to take ~190 ms against ~15 ms for every
/// later one: the first text layout initialises fontconfig and loads the
/// fallback fonts (130-odd font files on a typical NixOS setup), and the
/// first style pass resolves all the CSS — all on the main thread between
/// map and the first frame. Fill the hidden palette and measure it once
/// while the daemon is idle, so that work is done before anyone is waiting
/// (first show ~110 ms after this; the rest is spread over font face setup
/// and glyph rasterisation at the first paint, which drawing the labels into
/// an offscreen texture did not move).
fn warm_up_when_idle(state: &GuiState) {
    let launcher = Rc::clone(&state.ctx.launcher);
    let results = state.ctx.results.clone();
    let list = state.ctx.list.clone();
    let window = state.ctx.window.clone();
    glib::idle_add_local_once(move || {
        crate::trace::timed("warm up", || {
            render_results_blocking(&launcher.borrow(), &results, &list, "", None);
            // Realized, the pango context carries the display's font options
            // and scale; measured without them, the fonts are chosen again
            // at the first paint. A hidden palette is realized anyway after
            // its first show; realize alone gives the surface no role yet.
            WidgetExt::realize(&window);
            for orientation in [gtk::Orientation::Horizontal, gtk::Orientation::Vertical] {
                let _ = window.measure(orientation, -1);
            }
        });
    });
}

pub fn present_launcher(state: &GuiState) {
    present_launcher_view(state, None);
}

/// Present the window, optionally jumping straight to a named view
/// (e.g. "clipboard", "dashboard"). Falls back to the search view when
/// `view` is `None` or unrecognised. Returns whether `view` was opened.
pub fn present_launcher_view(state: &GuiState, view: Option<&str>) -> bool {
    let ctx = &state.ctx;
    // R1.11: the first show after the palette opens is a natural moment to
    // ask the key store again (the keyring may be unlocked by now).
    (state.retry_storage)();
    // R2.1: the reset to Root notifies the view change, which cancels an
    // Enter still waiting from before (wire/search.rs).
    show_root_view(&ctx.navigation, &ctx.entry, &ctx.action_bar);
    crate::trace::timed("show: results", || reset_to_empty_query(ctx));
    let opened = view.is_some_and(|name| open_view_by_name(ctx, name));
    if !opened {
        ctx.entry.grab_focus();
        // Q3.1: a fresh tip for every opening of the search, until spent.
        let hint = ctx.launcher.borrow_mut().next_launcher_hint();
        ctx.chrome.hint_label.set_text(hint.unwrap_or_default());
        ctx.chrome.hint_label.set_visible(hint.is_some());
    }
    crate::trace::timed("show: present", || ctx.window.present());
    crate::ui::worker::refresh_apps(&ctx.launcher);
    opened
}

/// R4.6: exactly one asynchronous render of the empty query. Clearing a
/// non-empty entry fires `changed`, whose handler queues the search; only an
/// already-empty entry needs an explicit refresh. Used on show and, while
/// hidden, after a hide (M3), so the list is already the root list on show.
pub(crate) fn reset_to_empty_query(ctx: &LauncherContext) {
    let plan = crate::ui::search_flow::show_refresh(ctx.entry.text().as_str());
    ctx.entry.set_text("");
    if plan == crate::ui::search_flow::ShowRefresh::Explicit {
        refresh_results(
            &ctx.launcher,
            &ctx.results,
            &ctx.list,
            "",
            Some(&ctx.result_counter),
        );
    }
}

/// Present the palette with `query` typed into the search (deep links).
pub fn present_launcher_with_query(state: &GuiState, query: &str) {
    present_launcher_view(state, None);
    state.ctx.entry.set_text(query);
    state.ctx.entry.set_position(-1);
}

/// `zeshicast-gtk --cmd run <id>` (Q1.5): resolve the id through the normal
/// search and run the action as Enter would, gates and forms included. The
/// palette is shown first so a confirmation or a form has somewhere to go.
pub fn run_command_by_id(state: &GuiState, id: &str) -> Result<(), String> {
    let (_, action) = state.ctx.launcher.borrow().resolve_command(id)?;
    present_launcher_view(state, None);
    dispatch_action(&state.ctx, action);
    Ok(())
}

/// Open a `zeshicast://` link (Q1.5). A link never runs anything: a command
/// link only puts that command in the search for the user to confirm with
/// Enter, because links can come from untrusted pages.
pub fn open_deep_link(state: &GuiState, link: &crate::deeplink::DeepLink) -> Result<(), String> {
    use crate::deeplink::DeepLink;

    match link {
        DeepLink::View { name } => {
            if !present_launcher_view(state, Some(name)) {
                return Err(format!("unknown view `{name}`"));
            }
        }
        DeepLink::Search { query } => present_launcher_with_query(state, query),
        DeepLink::Command { id } => {
            let (entry, _) = state.ctx.launcher.borrow().resolve_command(id)?;
            present_launcher_with_query(state, &entry.name);
        }
    }
    Ok(())
}

/// Check that `id` names exactly one available entry, from the invoking
/// process, so `--cmd run` and command links report a typo in the user's
/// terminal instead of the daemon's journal.
pub fn check_command_id(id: &str) -> Result<(), String> {
    Zeshicast::load_deferred_files()
        .resolve_command(id)
        .map(|_| ())
}

/// `id<TAB>name` for every runnable entry, for `zeshicast-gtk --cmd list`.
/// Loads the configuration without the file index, which ids never need.
pub fn command_list_lines() -> Vec<String> {
    Zeshicast::load_deferred_files()
        .command_refs()
        .into_iter()
        .map(|entry| format!("{}\t{}", entry.id, entry.name))
        .collect()
}

/// What `zeshicast-gtk --toggle` does to a palette that already exists (Q1.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherToggle {
    Show,
    Hide,
    /// The palette is shown with a panel (confirmation, form, ...) open on top
    /// of it: closing only the palette would leave the panel orphaned.
    HideWithPanels,
}

/// The same key shows the palette when it is hidden and hides it when it is
/// shown, so one compositor binding is enough.
pub fn launcher_toggle_action(window_visible: bool, panel_open: bool) -> LauncherToggle {
    match (window_visible, panel_open) {
        (false, _) => LauncherToggle::Show,
        (true, false) => LauncherToggle::Hide,
        (true, true) => LauncherToggle::HideWithPanels,
    }
}

/// Visible windows that are transient for the palette: its action panels.
fn open_panels(window: &ApplicationWindow) -> Vec<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|toplevel| toplevel.downcast::<gtk::Window>().ok())
        .filter(|panel| {
            panel.is_visible() && panel.transient_for().as_ref() == Some(window.upcast_ref())
        })
        .collect()
}

/// Show or hide the palette (Q1.2). Hiding takes the Escape path: the window is
/// hidden while the daemon holds the application, and closed otherwise. A panel
/// open on top of it is closed first, so it goes through its own cancel path.
pub fn toggle_launcher(
    state: &GuiState,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    view: Option<&str>,
) {
    let panels = open_panels(&state.ctx.window);
    match launcher_toggle_action(state.ctx.window.is_visible(), !panels.is_empty()) {
        LauncherToggle::Hide => finish_interaction(&state.ctx.window, hold),
        LauncherToggle::HideWithPanels => {
            for panel in panels {
                panel.close();
            }
            finish_interaction(&state.ctx.window, hold);
        }
        LauncherToggle::Show => {
            present_launcher_view(state, view);
        }
    }
}

// R3.1: the one place a run outcome becomes a toast. An Ok from an ordinary
// action is silent (the action itself is the feedback); failures and refusals
// are shown in the error style.
pub(crate) fn report_outcome(outcome: crate::action::Outcome) {
    match outcome {
        crate::action::Outcome::Ok(_) => {}
        crate::action::Outcome::Failed(reason) | crate::action::Outcome::Denied(reason) => {
            crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &reason);
        }
    }
}

fn select_first_action_row(list: &ListBox) {
    let mut index = 0;
    while let Some(row) = list.row_at_index(index) {
        if row.is_selectable() {
            list.select_row(Some(&row));
            return;
        }
        index += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ActionPanelItem, ActionPanelItemKind, DisplayedActionPanelRow, ScriptCaptureOutcome,
        action_index_from_tag, action_panel_display_items, action_panel_display_rows,
        calc_row_action, decode_clipboard_text, empty_state_fallback_actions, run_script_capture,
        secondary_action_risk, with_calc_row_first,
    };
    use crate::action::{
        Action, ActionKind, ActionPanelSection, ActionRisk, ExecutionDecision, ExecutionPolicy,
        SecondaryActionKind, ShellCommand,
    };
    use crate::app::Zeshicast;
    use crate::ui::ActionPanelDisplayItem;

    #[test]
    fn the_palette_is_built_once_per_process() {
        use super::{UiBuild, ui_build_decision};
        assert_eq!(ui_build_decision(false, false), UiBuild::Build);
        assert_eq!(ui_build_decision(true, true), UiBuild::Reuse);
        assert_eq!(
            ui_build_decision(false, true),
            UiBuild::Refuse,
            "a second build would start the clipboard monitor, file index and layout watcher again"
        );
    }

    #[test]
    fn a_closed_palette_lets_the_process_go_only_when_nothing_is_shown() {
        use super::{AfterClose, after_close_decision};
        // A failed action's toast is on screen: it must be readable.
        assert_eq!(
            after_close_decision(false, false, true, true, false),
            AfterClose::Wait
        );
        // Within the linger an invocation may still reuse the palette.
        assert_eq!(
            after_close_decision(false, false, false, false, false),
            AfterClose::Wait
        );
        assert_eq!(
            after_close_decision(false, false, false, true, false),
            AfterClose::Quit
        );
        // An AI answer or a script is still on its way.
        assert_eq!(
            after_close_decision(false, false, false, true, true),
            AfterClose::Wait
        );
        // Shown again by a later invocation, or held by the daemon.
        assert_eq!(
            after_close_decision(false, true, false, true, false),
            AfterClose::Stay
        );
        assert_eq!(
            after_close_decision(true, false, false, true, false),
            AfterClose::Stay
        );
    }

    #[test]
    fn script_activation_gates_execution_behind_confirmation() {
        // Row activation for Script actions must show the confirmation panel
        // before run_script_capture may spawn the script; the interactive
        // policy refuses to run an unconfirmed Shell-risk action.
        let action = Action::new(
            "Script",
            "Echo Test",
            ActionKind::Shell(ShellCommand::new("/bin/echo hello")),
            0,
        )
        .with_risk(ActionRisk::Shell);

        assert!(action.risk.requires_confirmation());
        assert!(action.execution_request().is_some());
        assert_eq!(
            ExecutionPolicy::interactive().decide(&action),
            ExecutionDecision::NeedsConfirmation(ActionRisk::Shell)
        );
        assert_eq!(
            ExecutionPolicy::confirmed().decide(&action),
            ExecutionDecision::RunNow
        );
    }

    /// Build a Shell-risk "Script" action whose command is a script path.
    fn script_path_action(path: &std::path::Path) -> Action {
        Action::new(
            "Script",
            "Capture Test",
            ActionKind::Shell(ShellCommand::new(path.to_string_lossy().into_owned())),
            0,
        )
        .with_risk(ActionRisk::Shell)
    }

    #[test]
    fn silent_script_run_is_not_confused_with_not_executed() {
        // P0-3 follow-up: a script that ran but printed nothing must be
        // reported as executed-without-output so the confirmation fallback
        // never spawns it a second time.
        let tmp = tempfile::Builder::new()
            .prefix("zeshicast-capture-test-")
            .tempdir()
            .unwrap();
        let dir = tmp.path().to_path_buf();

        let make_executable = |path: &std::path::Path| {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(path, perms).unwrap();
        };

        let silent = dir.join("silent.sh");
        std::fs::write(&silent, "#!/bin/sh\nexit 0\n").unwrap();
        make_executable(&silent);

        let loud = dir.join("loud.sh");
        std::fs::write(&loud, "#!/bin/sh\necho capture-test-output\n").unwrap();
        make_executable(&loud);

        // Executed but empty stdout: must NOT look like "not executed", and a
        // zero exit with no stderr is not a failure.
        match run_script_capture(&script_path_action(&silent)) {
            ScriptCaptureOutcome::Ran(capture) => {
                assert!(!capture.failed());
                assert!(capture.stdout.trim().is_empty());
                assert_eq!(capture.exit_code, Some(0));
            }
            ScriptCaptureOutcome::NotCapturable => panic!("silent script must be captured"),
        }
        // Executed with stdout: captured output, still not a failure.
        match run_script_capture(&script_path_action(&loud)) {
            ScriptCaptureOutcome::Ran(capture) => {
                assert!(!capture.failed());
                assert_eq!(capture.stdout.trim(), "capture-test-output");
            }
            ScriptCaptureOutcome::NotCapturable => panic!("loud script must be captured"),
        }
        // Missing path: nothing was ever executed — caller may fall back to
        // a plain confirmed spawn.
        assert!(matches!(
            run_script_capture(&script_path_action(&dir.join("missing.sh"))),
            ScriptCaptureOutcome::NotCapturable
        ));

        // R3.5: a non-zero exit is a failure even when the script printed
        // nothing.
        let failing = dir.join("failing.sh");
        std::fs::write(&failing, "#!/bin/sh\nexit 2\n").unwrap();
        make_executable(&failing);
        match run_script_capture(&script_path_action(&failing)) {
            ScriptCaptureOutcome::Ran(capture) => {
                assert!(capture.failed());
                assert_eq!(capture.exit_code, Some(2));
            }
            ScriptCaptureOutcome::NotCapturable => panic!("failing script must be captured"),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_text_accepts_plain_and_multiline() {
        assert_eq!(decode_clipboard_text(b"hello").as_deref(), Some("hello"));
        assert_eq!(
            decode_clipboard_text(b"line one\nline two").as_deref(),
            Some("line one\nline two")
        );
    }

    #[test]
    fn clipboard_text_rejects_blank_and_binary() {
        assert!(decode_clipboard_text(b"   \n").is_none());
        // Invalid UTF-8 (e.g. an image fragment).
        assert!(decode_clipboard_text(&[0xff, 0xfe, 0x00]).is_none());
        // Valid UTF-8 but carrying binary control bytes.
        assert!(decode_clipboard_text(b"PNG\x01\x02data").is_none());
        // Valid UTF-8 carrying PNG chunk identifiers or magic headers
        assert!(decode_clipboard_text(b"IHDR").is_none());
        assert!(decode_clipboard_text(b"IEND").is_none());
        assert!(decode_clipboard_text(b"\x89PNG\r\n\x1a\n").is_none());
        assert!(decode_clipboard_text(b"\xff\xd8\xff\xe0").is_none());
        assert!(decode_clipboard_text(b"GIF89a").is_none());
    }

    #[test]
    fn action_panel_row_index_ignores_section_headers() {
        let rows = action_panel_display_rows(&[
            action_panel_item(
                "Run",
                ActionPanelSection::Primary,
                ActionPanelItemKind::Secondary(SecondaryActionKind::Run),
            ),
            action_panel_item(
                "Copy value",
                ActionPanelSection::Primary,
                ActionPanelItemKind::Secondary(SecondaryActionKind::CopyValue),
            ),
            action_panel_item(
                "Set alias",
                ActionPanelSection::Manage,
                ActionPanelItemKind::SetAlias,
            ),
            action_panel_item(
                "Clear clipboard history",
                ActionPanelSection::Danger,
                ActionPanelItemKind::Secondary(SecondaryActionKind::ClearClipboardHistory),
            ),
        ]);

        assert!(matches!(
            rows.first(),
            Some(DisplayedActionPanelRow::Header(ActionPanelSection::Primary))
        ));
        assert_row_kind(
            &rows,
            1,
            ActionPanelItemKind::Secondary(SecondaryActionKind::Run),
        );
        assert_row_kind(
            &rows,
            2,
            ActionPanelItemKind::Secondary(SecondaryActionKind::CopyValue),
        );
        assert!(matches!(
            rows.get(3),
            Some(DisplayedActionPanelRow::Header(ActionPanelSection::Manage))
        ));
        assert_row_kind(&rows, 4, ActionPanelItemKind::SetAlias);
        assert!(matches!(
            rows.get(5),
            Some(DisplayedActionPanelRow::Header(ActionPanelSection::Danger))
        ));
        assert_row_kind(
            &rows,
            6,
            ActionPanelItemKind::Secondary(SecondaryActionKind::ClearClipboardHistory),
        );
    }

    #[test]
    fn action_panel_filter_preserves_row_mapping() {
        let filtered = vec![action_panel_item(
            "Copy value",
            ActionPanelSection::Primary,
            ActionPanelItemKind::Secondary(SecondaryActionKind::CopyValue),
        )];
        let rows = action_panel_display_rows(&filtered);
        let displays = action_panel_display_items(&rows);

        assert_eq!(displays.len(), 2);
        assert!(displays[0].is_section_header);
        assert_eq!(displays[0].title, "Primary");
        assert_eq!(displays[1].title, "Copy value");
        assert_row_kind(
            &rows,
            1,
            ActionPanelItemKind::Secondary(SecondaryActionKind::CopyValue),
        );
    }

    #[test]
    fn clipboard_clear_secondary_action_is_marked_clipboard_clear() {
        let action = Action::new(
            "Clipboard",
            "Item",
            ActionKind::Copy("value".to_string()),
            0,
        );
        assert_eq!(
            secondary_action_risk(&action, SecondaryActionKind::ClearClipboardHistory),
            ActionRisk::ClipboardClear
        );
        assert!(
            secondary_action_risk(&action, SecondaryActionKind::ClearClipboardHistory)
                .requires_confirmation()
        );
    }

    #[test]
    fn secondary_run_inherits_action_risk() {
        let action =
            Action::new("Shell", "Power", ActionKind::None, 0).with_risk(ActionRisk::SystemPower);

        assert_eq!(
            secondary_action_risk(&action, SecondaryActionKind::Run),
            ActionRisk::SystemPower
        );
    }

    #[test]
    fn clipboard_delete_secondary_path_is_gated_behind_confirmation() {
        // The Clipboard view Delete hotkey routes through the same gate as the
        // action panel entry: an unconfirmed DeleteClipboardItem must be
        // refused without touching the history.
        let mut app = Zeshicast {
            apps: Default::default(),
            quicklinks: Vec::new(),
            snippets: Default::default(),
            commands: Default::default(),
            scripts: Default::default(),
            clipboard_history: vec!["secret".to_string()],
            clipboard_timestamps: std::collections::HashMap::new(),
            calc_history: Vec::new(),
            preferences: Default::default(),
            preferences_writable: true,
            aliases: std::collections::HashMap::new(),
            pins: std::collections::HashSet::new(),
            disabled: std::collections::HashSet::new(),
            recent: Vec::new(),
            frequencies: Default::default(),
            extensions: Default::default(),
            files: Default::default(),
            storage_error: None,
            storage_error_retryable: false,
            config_dir: std::env::temp_dir().join("zeshicast-launcher-delete-gate-test"),
        };
        let hotkey_action = super::clipboard_item_action("secret");

        assert_eq!(
            secondary_action_risk(&hotkey_action, SecondaryActionKind::DeleteClipboardItem),
            ActionRisk::Destructive
        );
        assert_eq!(
            app.run_secondary_action(&hotkey_action, SecondaryActionKind::DeleteClipboardItem)
                .unwrap(),
            ExecutionDecision::NeedsConfirmation(ActionRisk::Destructive)
        );
        assert_eq!(app.clipboard_history, vec!["secret"]);
    }

    fn action_panel_item(
        title: &str,
        section: ActionPanelSection,
        kind: ActionPanelItemKind,
    ) -> ActionPanelItem {
        ActionPanelItem {
            display: ActionPanelDisplayItem {
                title: title.to_string(),
                icon_name: "system-run-symbolic".to_string(),
                is_section_header: false,
                is_destructive: section.is_danger(),
                shortcut: None,
            },
            section,
            kind,
        }
    }

    fn assert_row_kind(
        rows: &[DisplayedActionPanelRow],
        index: usize,
        expected: ActionPanelItemKind,
    ) {
        match rows.get(index) {
            Some(DisplayedActionPanelRow::Action(item)) => assert_eq!(item.kind, expected),
            Some(DisplayedActionPanelRow::Header(section)) => {
                panic!("expected action row at {index}, got {section:?} header")
            }
            None => panic!("expected action row at {index}, got no row"),
        }
    }

    #[test]
    fn test_empty_state_fallback_actions() {
        assert!(empty_state_fallback_actions("").is_empty());
        assert!(empty_state_fallback_actions("   ").is_empty());

        let actions = empty_state_fallback_actions("rust borrow checker");
        assert_eq!(actions.len(), 3);
        assert_eq!(actions[0].title, "Ask AI: \"rust borrow checker\"");
        assert_eq!(
            actions[0].launcher_command(),
            Some(crate::action::LauncherCommand::AiChatWithPrompt(
                "rust borrow checker".to_string()
            ))
        );
        assert_eq!(actions[1].title, "Search web for \"rust borrow checker\"");
        assert!(matches!(
            actions[1].kind,
            ActionKind::OpenUrl(ref url) if url.contains("rust") && url.contains("google.com")
        ));
        assert_eq!(
            actions[2].title,
            "Create snippet with \"rust borrow checker\""
        );
        assert_eq!(
            actions[2].launcher_command(),
            Some(crate::action::LauncherCommand::CreateSnippet(
                "rust borrow checker".to_string()
            ))
        );

        let long_query =
            "this is a very long query that definitely exceeds 36 characters in total length";
        let long_actions = empty_state_fallback_actions(long_query);
        assert_eq!(long_actions.len(), 3);
        assert!(long_actions[0].title.contains('…'));
        assert_eq!(
            long_actions[0].launcher_command(),
            Some(crate::action::LauncherCommand::AiChatWithPrompt(
                long_query.to_string()
            ))
        );
    }
    #[test]
    fn calc_row_is_the_first_action() {
        let calc = calc_row_action("=2+2").expect("2+2 is a valid expression");
        let rows = with_calc_row_first(
            Some(calc),
            vec![Action::new("Other", "other", ActionKind::None, 1)],
        );

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].category, "Calculator");
        assert_eq!(rows[0].title, "2+2 = 4");
        assert_eq!(rows[1].title, "other");
    }

    #[test]
    fn calc_row_copies_the_result() {
        let action = calc_row_action("=2+2").expect("2+2 is a valid expression");
        assert!(
            matches!(&action.kind, ActionKind::Copy(value) if value == "4"),
            "the row must copy the result, got {:?}",
            action.kind
        );
    }

    #[test]
    fn a_query_without_a_calculator_row_is_left_alone() {
        assert!(
            calc_row_action("2+2").is_none(),
            "only `=` asks for the row"
        );
        let rows = with_calc_row_first(
            None,
            vec![Action::new("Other", "other", ActionKind::None, 1)],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "other");
    }

    #[test]
    fn a_row_reports_the_action_that_was_registered_for_it() {
        // Rows are tagged in list order, and only selectable ones are tagged at
        // all: `[calculator, header, action, action]`.
        let tags = [
            "zeshicast-action-row:0",
            "",
            "zeshicast-action-row:1",
            "zeshicast-action-row:2",
        ];

        assert_eq!(action_index_from_tag(tags[0]), Some(0));
        assert_eq!(
            action_index_from_tag(tags[1]),
            None,
            "a header has no action"
        );
        assert_eq!(action_index_from_tag(tags[2]), Some(1));
        assert_eq!(action_index_from_tag(tags[3]), Some(2));
    }

    #[test]
    fn an_unregistered_row_never_runs_a_neighbour_action() {
        assert_eq!(action_index_from_tag(""), None, "a row nobody registered");
        assert_eq!(action_index_from_tag("zeshicast-action-row:x"), None);
        assert_eq!(
            action_index_from_tag("iface:eth0"),
            None,
            "an unrelated tag is not an action index"
        );
    }
}

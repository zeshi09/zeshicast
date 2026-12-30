use super::action_panel_controller::run_action_panel_row;
use super::launcher::{
    EnterGate, LauncherContext, clear_clipboard_history_or_confirm, clipboard_item_action,
    copy_clipboard_row, copy_selected, copy_snippet_row, finish_interaction,
    refresh_clipboard_view, refresh_results, refresh_snippet_view, run_secondary_action_or_confirm,
    run_secondary_for_selected, run_selected, shortcut_view, show_root_view, show_view,
    terminate_selected_system_process_or_confirm, toggle_pin_selected,
};
use crate::action::SecondaryActionKind;
use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::{ApplicationWindow, Box as GtkBox, Entry, ListBox};
use std::rc::Rc;

/// Resolve a hardware keycode to its keyval in the primary (Latin) layout group,
/// independent of the currently active keyboard layout. Lets Ctrl-shortcuts
/// match on e.g. a Cyrillic layout where the produced keyval would be Cyrillic.
pub(crate) fn latin_keyval(keycode: u32) -> Option<gdk::Key> {
    gdk::Display::default()
        .and_then(|display| display.translate_key(keycode, gdk::ModifierType::empty(), 0))
        .map(|(keyval, _, _, _)| keyval)
}

/// A key press in the palette. Everything it can act on comes from the
/// launcher's shared context (R8.6); `enter_gate` holds a deferred Enter
/// (R2.1), which only the root view's Enter uses.
pub(crate) fn handle_key(
    ctx: &LauncherContext,
    enter_gate: &Rc<EnterGate>,
    controller: &gtk::EventControllerKey,
    key: gdk::Key,
    state: gdk::ModifierType,
) -> glib::Propagation {
    let LauncherContext {
        window,
        launcher,
        hold,
        entry,
        list,
        results,
        action_bar,
        navigation,
        ..
    } = ctx;

    // UI3-4 / UI3-8: an open popover and a focused control come before the
    // launcher's own bindings, in every view.
    if key_belongs_to_focus(
        focus_kind(window),
        crate::ui::widgets::focus_in_popover(window),
        key,
    ) {
        return glib::Propagation::Proceed;
    }

    if navigation.current() != crate::ui::LauncherView::Root {
        return handle_view_key(ctx, key, state);
    }

    match key {
        gdk::Key::Escape => {
            // R2.14: Esc with a query in the entry clears it first; a second
            // Esc (or one on an empty entry) closes the palette. R2.1: either
            // way an Enter still waiting for its rows is dropped, or the empty
            // query's render would launch the top root row.
            enter_gate.cancel();
            match escape_decision(true, entry.text().is_empty(), false) {
                EscapeAction::ClearQuery => entry.set_text(""),
                _ => finish_interaction(window, hold),
            }
            glib::Propagation::Stop
        }
        // R2.14: Backspace on an empty query goes back: closes from Root,
        // pops a view from a sub-view; a text field inside a view keeps its
        // own Backspace to delete the character before the caret.
        gdk::Key::BackSpace if entry.text().is_empty() && backspace_goes_back(entry, window) => {
            finish_interaction(window, hold);
            glib::Propagation::Stop
        }
        gdk::Key::Return | gdk::Key::KP_Enter => {
            if state.contains(gdk::ModifierType::CONTROL_MASK) {
                copy_selected(list, results);
            } else {
                // R2.1 (T#3): the list may still be showing an older query.
                // Run it only when it matches what the entry holds now.
                let rendered = results.borrow().query().to_string();
                let entry_text = entry.text().to_string();
                match crate::ui::search_flow::enter_decision(
                    &rendered,
                    &entry_text,
                    enter_gate.waiting_for_entry(),
                ) {
                    crate::ui::search_flow::EnterDecision::Run => {
                        // An earlier Enter may still wait for the complete
                        // list; this one runs instead of it, not as well.
                        enter_gate.cancel();
                        run_selected(ctx);
                    }
                    crate::ui::search_flow::EnterDecision::Defer => {
                        enter_gate.defer();
                    }
                    crate::ui::search_flow::EnterDecision::KeepWaiting => {}
                }
            }
            glib::Propagation::Stop
        }
        // R2.14: Ctrl+Shift+F opens the containing folder (checked before the
        // global table, which ignores chords with Shift).
        gdk::Key::f | gdk::Key::F
            if state.contains(gdk::ModifierType::CONTROL_MASK)
                && state.contains(gdk::ModifierType::SHIFT_MASK) =>
        {
            run_secondary_for_selected(launcher, list, results, SecondaryActionKind::OpenParent);
            glib::Propagation::Stop
        }
        // R3.1: the same pin toggle (and undo toast) as the footer's Pin.
        gdk::Key::p | gdk::Key::P if state.contains(gdk::ModifierType::CONTROL_MASK) => {
            toggle_pin_selected(launcher, list, results, entry);
            glib::Propagation::Stop
        }
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
            let is_backward =
                key == gdk::Key::ISO_Left_Tab || state.contains(gdk::ModifierType::SHIFT_MASK);
            cycle_root_focus(window, entry, list, action_bar, is_backward);
            gtk::prelude::GtkWindowExt::set_focus_visible(window, true);
            glib::Propagation::Stop
        }
        gdk::Key::Down => {
            crate::ui::move_selection(list, 1);
            glib::Propagation::Stop
        }
        gdk::Key::Up => {
            crate::ui::move_selection(list, -1);
            glib::Propagation::Stop
        }
        // R2.13: a screenful at a time; no wrapping at the ends.
        gdk::Key::Page_Down => {
            crate::ui::move_selection_by_page(list, 1);
            glib::Propagation::Stop
        }
        gdk::Key::Page_Up => {
            crate::ui::move_selection_by_page(list, -1);
            glib::Propagation::Stop
        }
        // R2.13: Home/End jump in the list only while the query is empty;
        // with text in the entry they belong to the entry (line start/end).
        gdk::Key::Home if entry.text().is_empty() => {
            crate::ui::move_selection_to_edge(list, false);
            glib::Propagation::Stop
        }
        gdk::Key::End if entry.text().is_empty() => {
            crate::ui::move_selection_to_edge(list, true);
            glib::Propagation::Stop
        }
        _ => {
            // R2.14: Ctrl+O, Ctrl+D, Ctrl+, ... come from the shortcut table
            // and work the same in every view.
            if let Some(action) = crate::ui::shortcuts::global_shortcut(key, state) {
                return run_global_shortcut(ctx, action);
            }
            // R2.6: a printable key typed while the focus sits on a row or a
            // button goes back to the search entry and reaches it. The event
            // is on its way to the old widget, so it is handed over here.
            let search_has_focus = crate::ui::widgets::holds_focus(entry);
            if should_refocus_search(search_has_focus, key, state) {
                entry.grab_focus_without_selecting();
                if let Some(text) = entry.delegate()
                    && controller.forward(&text)
                {
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        }
    }
}

/// R2.14: executes a Ctrl-chord chosen by the shortcut table. Returns Stop
/// for an action that opened a view or changed state, Proceed when the action
/// belongs to a view's own keys.
fn run_global_shortcut(
    ctx: &LauncherContext,
    action: crate::ui::shortcuts::ShortcutAction,
) -> glib::Propagation {
    use crate::ui::shortcuts::ShortcutAction;
    let LauncherContext {
        launcher,
        entry,
        navigation,
        list,
        results,
        clipboard_items,
        snippet_items,
        views,
        ..
    } = ctx;
    match action {
        ShortcutAction::OpenLauncher => {}
        // R3.1: Ctrl+Z takes back the last pin, delete or dismiss while the
        // 5 s undo window is open, and refreshes the view the action came from.
        ShortcutAction::Undo => {
            // UI3-20: with nothing to take back, Ctrl+Z stays the text
            // field's own undo.
            let Some(undo) = crate::ui::undo::take_if_fresh(std::time::Instant::now()) else {
                return glib::Propagation::Proceed;
            };
            // Bound first: the refresh in the Ok arm reads the launcher, and a
            // match on the borrow would still hold it there (a panic).
            let outcome = crate::ui::undo::apply(undo, &mut launcher.borrow_mut());
            match outcome {
                Ok(message) => {
                    match navigation.current() {
                        crate::ui::LauncherView::Clipboard => {
                            refresh_clipboard_view(launcher, &views.clipboard_view, clipboard_items)
                        }
                        crate::ui::LauncherView::Snippets => {
                            refresh_snippet_view(launcher, &views.snippet_view.list, snippet_items)
                        }
                        crate::ui::LauncherView::Notifications => {
                            crate::ui::set_notification_snapshot(
                                &views.notifications_view,
                                &crate::services::notifications::notification_snapshot(),
                            );
                        }
                        _ => refresh_results(
                            launcher,
                            results,
                            list,
                            entry.text().as_str(),
                            Some(&ctx.result_counter),
                        ),
                    }
                    crate::ui::show_toast_osd(None, crate::ui::ToastKind::Success, &message);
                }
                Err(reason) => {
                    crate::ui::show_toast_osd(None, crate::ui::ToastKind::Error, &reason)
                }
            }
        }
        // R2.14: the "open" chords share the view dispatch with launcher
        // commands and view names (R8.6).
        other => match shortcut_view(other) {
            Some(view) => show_view(ctx, view),
            None => return glib::Propagation::Proceed,
        },
    }
    glib::Propagation::Stop
}

/// R2.14: whether Backspace on an empty query should go back. A text field
/// inside a view (emoji search, AI input, ...) keeps its own Backspace; a
/// focused button/switch/dropdown/scale is left to the widget.
fn backspace_goes_back(entry: &Entry, window: &ApplicationWindow) -> bool {
    let kind = if entry.has_focus() {
        FocusKind::TextField {
            empty: entry.text().is_empty(),
        }
    } else {
        focus_kind(window)
    };
    backspace_goes_back_for(kind)
}

/// Whether the root query lets Backspace go back. A sub-view hides the search
/// entry but keeps the query that opened it ("clip" → Clipboard): that hidden
/// text must not keep Backspace from going back.
fn query_lets_backspace_go_back(entry_visible: bool, query_empty: bool) -> bool {
    !entry_visible || query_empty
}

/// What holds the keyboard focus, reduced to what the key decisions need.
/// Plain data so the decisions below are unit-testable without GTK.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusKind {
    /// Nothing is focused.
    Nothing,
    /// A single-line text field (the search entry, a view's own entry).
    TextField {
        empty: bool,
    },
    /// A multi-line text view.
    TextView,
    /// A control Return presses itself.
    Button,
    Switch,
    DropDown,
    CheckButton,
    Scale,
    /// Anything else: list rows, labels, containers.
    Other,
}

/// Who should receive a Return press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReturnTarget {
    /// The focused control activates itself; the launcher stays out of it.
    FocusedControl,
    /// The launcher's own Enter handling (run the row, view-specific action).
    Launcher,
}

/// What Esc does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EscapeAction {
    /// Root view with a query: empty the entry first.
    ClearQuery,
    /// Root view with an empty query: close the palette.
    Close,
    /// Sub-view: go back one view.
    Pop,
    /// Nothing to do: let the event continue.
    Proceed,
}

fn focus_kind(window: &ApplicationWindow) -> FocusKind {
    let Some(focused) = gtk::prelude::RootExt::focus(window) else {
        return FocusKind::Nothing;
    };
    if let Some(text) = focused.downcast_ref::<gtk::Text>() {
        FocusKind::TextField {
            empty: text.text().is_empty(),
        }
    } else if focused.is::<gtk::TextView>() {
        FocusKind::TextView
    } else if focused.is::<gtk::Button>() {
        FocusKind::Button
    } else if focused.is::<gtk::Switch>() {
        FocusKind::Switch
    } else if focused.is::<gtk::DropDown>() {
        FocusKind::DropDown
    } else if focused.is::<gtk::CheckButton>() {
        FocusKind::CheckButton
    } else if focused.is::<gtk::Scale>() {
        FocusKind::Scale
    } else {
        FocusKind::Other
    }
}

/// R2.2 (T#4): a focused button, switch, dropdown, check button or scale is
/// pressed by Return itself; the search entry and list rows go to the launcher.
fn return_target(focus: FocusKind) -> ReturnTarget {
    match focus {
        FocusKind::Button
        | FocusKind::Switch
        | FocusKind::DropDown
        | FocusKind::CheckButton
        | FocusKind::Scale => ReturnTarget::FocusedControl,
        _ => ReturnTarget::Launcher,
    }
}

/// UI3-4 / UI3-8 / UI3-20: whether a key is the focused widget's and the
/// launcher must not act on it. An open popover takes every key; a control
/// takes Return and Space; a slider takes the movement keys; Home and End
/// belong to a text field that has text in it.
fn key_belongs_to_focus(focus: FocusKind, in_popover: bool, key: gdk::Key) -> bool {
    if in_popover {
        return true;
    }
    match key {
        gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
            return_target(focus) == ReturnTarget::FocusedControl
        }
        gdk::Key::Up
        | gdk::Key::Down
        | gdk::Key::Left
        | gdk::Key::Right
        | gdk::Key::Page_Up
        | gdk::Key::Page_Down => focus == FocusKind::Scale,
        gdk::Key::Home | gdk::Key::End => matches!(
            focus,
            FocusKind::Scale | FocusKind::TextView | FocusKind::TextField { empty: false }
        ),
        _ => false,
    }
}

/// R2.14: Backspace on an empty query goes back unless the focused widget
/// wants the key: a text field keeps it while it has text, a text view always.
fn backspace_goes_back_for(focus: FocusKind) -> bool {
    match focus {
        FocusKind::Nothing => true,
        FocusKind::TextField { empty } => empty,
        FocusKind::TextView => false,
        other => return_target(other) == ReturnTarget::Launcher,
    }
}

/// R2.3 / R2.14: Esc clears a non-empty query in the root view, closes from
/// an empty root, and pops one view from a sub-view (when there is one).
fn escape_decision(at_root: bool, query_empty: bool, can_pop: bool) -> EscapeAction {
    if at_root {
        if query_empty {
            EscapeAction::Close
        } else {
            EscapeAction::ClearQuery
        }
    } else if can_pop {
        EscapeAction::Pop
    } else {
        EscapeAction::Proceed
    }
}

/// R2.6: a printable key typed while the search field lacks focus (after a
/// click on a row) sends the focus back to it.
fn should_refocus_search(search_has_focus: bool, key: gdk::Key, state: gdk::ModifierType) -> bool {
    !search_has_focus && is_typing_key(key, state)
}

/// R2.6: a key that should land in the search box when focus is elsewhere.
/// Ctrl and Alt chords (shortcuts) are not typing; plain characters are.
pub(crate) fn is_typing_key(key: gdk::Key, state: gdk::ModifierType) -> bool {
    let shortcut = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK;
    !state.intersects(shortcut) && key.to_unicode().is_some_and(|c| !c.is_control())
}

/// R2.13: the list a page/edge key should move, if the current view has one.
fn view_list(ctx: &LauncherContext, _key: gdk::Key) -> Option<&ListBox> {
    let LauncherContext {
        navigation,
        list,
        views,
        window,
        ..
    } = ctx;
    match navigation.current() {
        crate::ui::LauncherView::Root => Some(list),
        crate::ui::LauncherView::Actions => Some(&views.action_panel_view.list),
        crate::ui::LauncherView::Clipboard => Some(&views.clipboard_view.list),
        crate::ui::LauncherView::Extensions => Some(&views.extension_view.list),
        crate::ui::LauncherView::SystemMonitor => Some(&views.system_monitor_view.list),
        crate::ui::LauncherView::Network => Some(&views.network_view.list),
        crate::ui::LauncherView::Notifications => Some(&views.notifications_view.history),
        crate::ui::LauncherView::Snippets => Some(&views.snippet_view.list),
        crate::ui::LauncherView::Audio => Some(
            if crate::ui::audio_device_list_has_focus(window, &views.audio_view) {
                &views.audio_view.input_devices
            } else {
                &views.audio_view.output_devices
            },
        ),
        _ => None,
    }
}

fn handle_view_key(
    ctx: &LauncherContext,
    key: gdk::Key,
    state: gdk::ModifierType,
) -> glib::Propagation {
    let LauncherContext {
        window,
        navigation,
        entry,
        action_bar,
        views,
        ..
    } = ctx;
    let crate::ui::launcher::LauncherViews {
        dashboard_view,
        emoji_view,
        system_monitor_view,
        media_view,
        notifications_view,
        ..
    } = views;

    match key {
        // UI3-4: GTK's Tab walks a list row by row, so the kind filter would be
        // hundreds of presses away from a long history.
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab
            if navigation.current() == crate::ui::LauncherView::Clipboard
                && crate::ui::widgets::holds_focus(&views.clipboard_view.list) =>
        {
            let backward =
                key == gdk::Key::ISO_Left_Tab || state.contains(gdk::ModifierType::SHIFT_MASK);
            if backward {
                ctx.chrome.back_btn.grab_focus();
            } else {
                views.clipboard_view.filter.grab_focus();
            }
            // The key is ours, so GTK does not turn the focus ring on itself.
            gtk::prelude::GtkWindowExt::set_focus_visible(window, true);
            glib::Propagation::Stop
        }
        gdk::Key::Tab | gdk::Key::ISO_Left_Tab
            if navigation.current() == crate::ui::LauncherView::Dashboard
                && !crate::ui::widgets::holds_focus(&views.dashboard_view.root) =>
        {
            crate::ui::focus_dashboard_selection(&views.dashboard_view);
            gtk::prelude::GtkWindowExt::set_focus_visible(window, true);
            glib::Propagation::Stop
        }
        gdk::Key::Escape => {
            // R2.3: visibility and focus are handled by the view-changed
            // callback and NavigationStack::pop, not manually here.
            if escape_decision(false, entry.text().is_empty(), true) == EscapeAction::Pop
                && navigation.pop().is_some()
            {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
        // R2.14: Backspace on an empty query goes back, like Esc.
        gdk::Key::BackSpace
            if query_lets_backspace_go_back(
                WidgetExt::is_visible(entry),
                entry.text().is_empty(),
            ) && backspace_goes_back(entry, window) =>
        {
            if navigation.pop().is_some() {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
        // R2.7: Ctrl+K opens the action panel from the root view; the same
        // chord inside the panel closes it again. Caps Lock makes it `K`
        // without Shift; Ctrl+Shift+K stays a different chord.
        gdk::Key::k | gdk::Key::K
            if state.contains(gdk::ModifierType::CONTROL_MASK)
                && !state.contains(gdk::ModifierType::SHIFT_MASK)
                && navigation.current() == crate::ui::LauncherView::Actions =>
        {
            show_root_view(navigation, entry, action_bar);
            glib::Propagation::Stop
        }
        gdk::Key::Return | gdk::Key::KP_Enter => view_return_key(ctx),
        gdk::Key::space
            if navigation.current() == crate::ui::LauncherView::Emoji
                && emoji_view.grid_focused(window) =>
        {
            // Space presses the focused emoji cell like a click; it must not
            // be taken for typing (the `_` branch below would focus search).
            glib::Propagation::Proceed
        }
        gdk::Key::space if navigation.current() == crate::ui::LauncherView::Dashboard => {
            crate::ui::activate_focused_dashboard_card(dashboard_view);
            glib::Propagation::Stop
        }
        gdk::Key::space if navigation.current() == crate::ui::LauncherView::Media => {
            media_view.play_pause.emit_clicked();
            glib::Propagation::Stop
        }
        gdk::Key::space if navigation.current() == crate::ui::LauncherView::Extensions => {
            views.extension_view.toggle_selected();
            glib::Propagation::Stop
        }
        // R2.13: every list view pages with PageUp/PageDown and jumps with
        // Home/End; views without a list fall through to the widget.
        gdk::Key::Page_Down => match view_list(ctx, key) {
            Some(target) => {
                crate::ui::move_selection_by_page(target, 1);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        },
        gdk::Key::Page_Up => match view_list(ctx, key) {
            Some(target) => {
                crate::ui::move_selection_by_page(target, -1);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        },
        gdk::Key::Home => match view_list(ctx, key) {
            Some(target) => {
                crate::ui::move_selection_to_edge(target, false);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        },
        gdk::Key::End => match view_list(ctx, key) {
            Some(target) => {
                crate::ui::move_selection_to_edge(target, true);
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        },
        gdk::Key::Down => view_down_key(ctx),
        gdk::Key::Up => view_up_key(ctx),
        gdk::Key::Left if navigation.current() == crate::ui::LauncherView::Dashboard => {
            crate::ui::dashboard_nav_move(dashboard_view, -1, 0);
            glib::Propagation::Stop
        }
        gdk::Key::Right if navigation.current() == crate::ui::LauncherView::Dashboard => {
            crate::ui::dashboard_nav_move(dashboard_view, 1, 0);
            glib::Propagation::Stop
        }
        gdk::Key::Left
            if navigation.current() == crate::ui::LauncherView::Emoji
                && emoji_view.grid_focused(window) =>
        {
            emoji_view.step_grid(-1, 0);
            glib::Propagation::Stop
        }
        gdk::Key::Right
            if navigation.current() == crate::ui::LauncherView::Emoji
                && emoji_view.grid_focused(window) =>
        {
            emoji_view.step_grid(1, 0);
            glib::Propagation::Stop
        }
        gdk::Key::Delete if navigation.current() == crate::ui::LauncherView::Clipboard => {
            delete_clipboard_item(ctx, state);
            glib::Propagation::Stop
        }
        gdk::Key::Delete if navigation.current() == crate::ui::LauncherView::Snippets => {
            delete_selected_snippet(ctx);
            glib::Propagation::Stop
        }
        gdk::Key::Delete if navigation.current() == crate::ui::LauncherView::Notifications => {
            if let Some(row) = notifications_view.history.selected_row() {
                crate::ui::dismiss_notification_row(&row);
            }
            glib::Propagation::Stop
        }
        gdk::Key::e | gdk::Key::E
            if navigation.current() == crate::ui::LauncherView::Snippets
                && state.contains(gdk::ModifierType::CONTROL_MASK) =>
        {
            edit_selected_snippet(ctx);
            glib::Propagation::Stop
        }
        gdk::Key::Delete if navigation.current() == crate::ui::LauncherView::SystemMonitor => {
            let system_monitor_view = system_monitor_view.clone();
            terminate_selected_system_process_or_confirm(
                window,
                &system_monitor_view.clone(),
                move || {
                    crate::ui::set_system_monitor_snapshot(
                        &system_monitor_view,
                        &crate::services::poll_cache::cached_system_snapshot(),
                        &crate::services::poll_cache::cached_top_processes(),
                    );
                },
            );
            glib::Propagation::Stop
        }
        _ => view_other_key(ctx, key, state),
    }
}

/// Enter in a sub-view: the view's own primary action.
fn view_return_key(ctx: &LauncherContext) -> glib::Propagation {
    let LauncherContext {
        window,
        launcher,
        navigation,
        entry,
        action_bar,
        views,
        clipboard_items,
        snippet_items,
        ..
    } = ctx;
    match navigation.current() {
        crate::ui::LauncherView::Emoji => {
            // R2.9: Enter in the emoji search picks the first result; a
            // grid button keeps its own activation (return_target).
            let emoji_view = &views.emoji_view;
            if !emoji_view.grid_focused(window)
                && let Some(action) = emoji_view.selected_action()
            {
                emoji_view.pick(action);
            }
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Actions => {
            if let Some(row) = views.action_panel_view.list.selected_row() {
                run_action_panel_row(ctx, row.index() as usize);
            }
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Clipboard => {
            let clipboard_view = &views.clipboard_view;
            if let Some(row) = clipboard_view.list.selected_row() {
                copy_clipboard_row(&clipboard_view.list, row.index() as usize, clipboard_items);
            }
            show_root_view(navigation, entry, action_bar);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Extensions => {
            // R2.5: Enter on an extension row explains its permissions,
            // the same thing a click does (wire/extensions.rs).
            let extension_view = &views.extension_view;
            let id = extension_view
                .list
                .selected_row()
                .and_then(|row| usize::try_from(row.index()).ok())
                .and_then(|index| extension_view.row_extensions.get(index).cloned().flatten());
            match id.and_then(|id| launcher.borrow().extension_detail(&id)) {
                Some(detail) => crate::ui::show_extension_detail_panel(window, &detail),
                None => show_root_view(navigation, entry, action_bar),
            }
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Dashboard => {
            crate::ui::activate_focused_dashboard_card(&views.dashboard_view);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::SystemMonitor => {
            let window = window.clone();
            let system_monitor_view = views.system_monitor_view.clone();
            let view_for_cb = system_monitor_view.clone();
            terminate_selected_system_process_or_confirm(
                &window,
                &system_monitor_view,
                move || {
                    crate::ui::set_system_monitor_snapshot(
                        &view_for_cb,
                        &crate::services::poll_cache::cached_system_snapshot(),
                        &crate::services::poll_cache::cached_top_processes(),
                    );
                },
            );
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::AiChat => {
            if views.ai_chat_view.input.text().is_empty() {
                show_root_view(navigation, entry, action_bar);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
        crate::ui::LauncherView::Audio => {
            crate::ui::activate_selected_audio_device(window, &views.audio_view);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Media => {
            views.media_view.play_pause.emit_clicked();
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Network => {
            crate::ui::launcher::activate_selected_network_row(window, &views.network_view.list);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Notifications => {
            if let Some(row) = views.notifications_view.history.selected_row() {
                crate::ui::activate_notification_row(&row);
            }
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Snippets => {
            if let Some(row) = views.snippet_view.list.selected_row() {
                copy_snippet_row(row.index() as usize, snippet_items);
            }
            show_root_view(navigation, entry, action_bar);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::WindowGrid => {
            show_root_view(navigation, entry, action_bar);
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    }
}

/// Down in a sub-view: the next row, cell or card.
fn view_down_key(ctx: &LauncherContext) -> glib::Propagation {
    let LauncherContext {
        window,
        navigation,
        views,
        ..
    } = ctx;
    match navigation.current() {
        crate::ui::LauncherView::Emoji => {
            if views.emoji_view.grid_focused(window) {
                views.emoji_view.step_grid(0, 1);
            } else {
                views.emoji_view.focus_grid();
            }
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Actions => {
            crate::ui::move_selection(&views.action_panel_view.list, 1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Clipboard => {
            crate::ui::move_selection(&views.clipboard_view.list, 1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Extensions => {
            crate::ui::move_selection(&views.extension_view.list, 1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Dashboard => {
            crate::ui::dashboard_nav_move(&views.dashboard_view, 0, 1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::SystemMonitor => {
            crate::ui::move_selection(&views.system_monitor_view.list, 1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Audio => move_in_audio(window, &views.audio_view, 1),
        crate::ui::LauncherView::Media => {
            crate::ui::set_media_snapshot(
                &views.media_view,
                &crate::services::poll_cache::cached_media_snapshot(),
            );
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Network => {
            crate::ui::move_selection(&views.network_view.list, 1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Notifications => {
            crate::ui::move_selection(&views.notifications_view.history, 1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Snippets => {
            crate::ui::move_selection(&views.snippet_view.list, 1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::WindowGrid => {
            apply_window_snap(
                &views.window_grid_view,
                crate::services::compositor::WindowSnapPosition::BottomHalf,
            );
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    }
}

/// Up in a sub-view: the previous row, cell or card.
fn view_up_key(ctx: &LauncherContext) -> glib::Propagation {
    let LauncherContext {
        window,
        navigation,
        views,
        ..
    } = ctx;
    match navigation.current() {
        crate::ui::LauncherView::Emoji => {
            if views.emoji_view.grid_focused(window) && !views.emoji_view.step_grid(0, -1) {
                views.emoji_view.search.grab_focus();
            }
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Actions => {
            crate::ui::move_selection(&views.action_panel_view.list, -1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Clipboard => {
            crate::ui::move_selection(&views.clipboard_view.list, -1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Extensions => {
            crate::ui::move_selection(&views.extension_view.list, -1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Dashboard => {
            crate::ui::dashboard_nav_move(&views.dashboard_view, 0, -1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::SystemMonitor => {
            crate::ui::move_selection(&views.system_monitor_view.list, -1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Audio => move_in_audio(window, &views.audio_view, -1),
        crate::ui::LauncherView::Media => {
            crate::ui::set_media_snapshot(
                &views.media_view,
                &crate::services::poll_cache::cached_media_snapshot(),
            );
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Network => {
            crate::ui::move_selection(&views.network_view.list, -1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Notifications => {
            crate::ui::move_selection(&views.notifications_view.history, -1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::Snippets => {
            crate::ui::move_selection(&views.snippet_view.list, -1);
            glib::Propagation::Stop
        }
        crate::ui::LauncherView::WindowGrid => {
            apply_window_snap(
                &views.window_grid_view,
                crate::services::compositor::WindowSnapPosition::TopHalf,
            );
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    }
}

/// Up and Down in the Audio view move through the device lists as if they
/// were one; on any other control they are left to GTK's focus movement.
fn move_in_audio(
    window: &ApplicationWindow,
    view: &crate::ui::AudioView,
    delta: i32,
) -> glib::Propagation {
    let focused = gtk::prelude::RootExt::focus(window);
    let holds_focus = |list: &ListBox| {
        focused
            .as_ref()
            .is_some_and(|w| w == list || w.is_ancestor(list))
    };
    let lists = [&view.output_devices, &view.input_devices];
    let Some(from) = lists.iter().position(|list| holds_focus(list)) else {
        return glib::Propagation::Proceed;
    };
    let selected = lists[from].selected_row().map(|row| row.index());
    let rows = |list: &ListBox| {
        std::iter::successors(Some(0), |i| Some(i + 1))
            .take_while(|i| list.row_at_index(*i).is_some())
            .count() as i32
    };
    let other = lists[1 - from];
    let target = audio_crossing(from == 1, selected, rows(lists[from]), rows(other), delta)
        .and_then(|index| other.row_at_index(index));
    match target {
        // GTK hides the section of a list with no device, so a row found
        // here can take the focus.
        Some(row) => {
            other.select_row(Some(&row));
            row.grab_focus();
            // Both lists keep a selected row; the ring says which one is live.
            gtk::prelude::GtkWindowExt::set_focus_visible(window, true);
        }
        None => crate::ui::move_selection(lists[from], delta),
    }
    glib::Propagation::Stop
}

/// The row of the other device list an arrow lands on when it leaves the
/// current one: Down past the last output goes to the first input, Up past
/// the first input to the last output. `None` stays in the list.
fn audio_crossing(
    in_input: bool,
    selected: Option<i32>,
    rows: i32,
    other_rows: i32,
    delta: i32,
) -> Option<i32> {
    let selected = selected?;
    if other_rows == 0 {
        None
    } else if !in_input && delta > 0 && selected + 1 >= rows {
        Some(0)
    } else if in_input && delta < 0 && selected == 0 {
        Some(other_rows - 1)
    } else {
        None
    }
}

/// Snap the focused window and show the choice in the grid view.
fn apply_window_snap(
    window_grid_view: &crate::ui::WindowGridView,
    target_pos: crate::services::compositor::WindowSnapPosition,
) {
    window_grid_view.snap_to(target_pos);
}

/// Delete in the clipboard view: Ctrl+Delete clears the history, Delete
/// removes the selected entry. Both go through the confirmation gate.
fn delete_clipboard_item(ctx: &LauncherContext, state: gdk::ModifierType) {
    let LauncherContext {
        window,
        launcher,
        clipboard_items,
        views,
        ..
    } = ctx;
    let clipboard_view = &views.clipboard_view;
    if state.contains(gdk::ModifierType::CONTROL_MASK) {
        let launcher_for_done = Rc::clone(launcher);
        let clipboard_view = clipboard_view.clone();
        let clipboard_items = Rc::clone(clipboard_items);
        clear_clipboard_history_or_confirm(window, launcher, move || {
            refresh_clipboard_view(&launcher_for_done, &clipboard_view, &clipboard_items);
        });
    } else if let Some(row) = clipboard_view.list.selected_row()
        && let Some(item) = clipboard_items.borrow().get(row.index() as usize)
    {
        // The Delete hotkey must pass the same destructive-action
        // confirmation gate as the action panel entry.
        let value = item.value.clone();
        let action = clipboard_item_action(&value);
        let launcher_for_done = Rc::clone(launcher);
        let clipboard_view = clipboard_view.clone();
        let clipboard_items = Rc::clone(clipboard_items);
        run_secondary_action_or_confirm(
            window,
            launcher,
            action,
            SecondaryActionKind::DeleteClipboardItem,
            move || {
                refresh_clipboard_view(&launcher_for_done, &clipboard_view, &clipboard_items);
                // R3.1: only offer the undo when the row really left
                // the history.
                if !clipboard_items.borrow().iter().any(|it| it.value == value) {
                    let Some(undo) = crate::ui::undo::clipboard_restore(&value) else {
                        crate::ui::show_toast_osd(
                            None,
                            crate::ui::ToastKind::Success,
                            "Deleted from clipboard history",
                        );
                        return;
                    };
                    let toast = undo.toast_label();
                    crate::ui::undo::remember(undo);
                    crate::ui::show_toast_for(
                        None,
                        crate::ui::ToastKind::Success,
                        &format!("{toast} — Ctrl+Z to undo"),
                        Some(5000),
                    );
                }
            },
        );
    }
}

/// Delete in the snippet view: asks, deletes, offers Ctrl+Z (R3.1).
fn delete_selected_snippet(ctx: &LauncherContext) {
    let LauncherContext {
        window,
        launcher,
        snippet_items,
        views,
        ..
    } = ctx;
    let snippet_list = &views.snippet_view.list;
    if let Some(row) = snippet_list.selected_row()
        && let Some(item) = snippet_items.borrow().get(row.index() as usize)
    {
        let launcher_for_del = Rc::clone(launcher);
        let snippet_list = snippet_list.clone();
        let snippet_items = Rc::clone(snippet_items);
        let name = item.name.clone();
        let prefix = item.prefix.clone();
        let value = item.value.clone();
        let tags = item.tags.clone();
        crate::ui::show_confirmation_panel(
            window,
            &format!("Delete snippet “{name}”?"),
            "Its text, keyword and tags are removed. Ctrl+Z brings it back for 5 seconds.",
            "Delete snippet",
            move || {
                if let Err(error) = launcher_for_del.borrow_mut().delete_snippet(&name, &value) {
                    crate::ui::show_toast_osd(
                        None,
                        crate::ui::ToastKind::Error,
                        &format!("Could not delete the snippet: {error}"),
                    );
                } else {
                    // R3.1: deleting a snippet can be taken back for 5 s.
                    let undo = crate::ui::undo::UndoAction::RestoreSnippet {
                        title: name.clone(),
                        prefix: prefix.clone(),
                        content: value.clone(),
                        tags: tags.clone(),
                    };
                    let toast = undo.toast_label();
                    crate::ui::undo::remember(undo);
                    crate::ui::show_toast_for(
                        None,
                        crate::ui::ToastKind::Success,
                        &format!("{toast} — Ctrl+Z to undo"),
                        Some(5000),
                    );
                }
                refresh_snippet_view(&launcher_for_del, &snippet_list, &snippet_items);
            },
        );
    }
}

/// Ctrl+E in the snippet view: edit the selected snippet.
fn edit_selected_snippet(ctx: &LauncherContext) {
    let LauncherContext {
        window,
        launcher,
        snippet_items,
        views,
        ..
    } = ctx;
    let snippet_list = &views.snippet_view.list;
    if let Some(row) = snippet_list.selected_row()
        && let Some(item) = snippet_items.borrow().get(row.index() as usize)
    {
        let launcher_for_done = Rc::clone(launcher);
        let snippet_list = snippet_list.clone();
        let snippet_items = Rc::clone(snippet_items);
        crate::ui::show_snippet_editor_panel(
            window,
            launcher,
            Some(item.id),
            &item.name,
            &item.prefix,
            &item.value,
            move || {
                refresh_snippet_view(&launcher_for_done, &snippet_list, &snippet_items);
            },
        );
    }
}

/// Any other key in a sub-view: global chords, typing back into the emoji
/// search, and the window grid's letter keys.
fn view_other_key(
    ctx: &LauncherContext,
    key: gdk::Key,
    state: gdk::ModifierType,
) -> glib::Propagation {
    let LauncherContext {
        navigation, views, ..
    } = ctx;
    // R2.14: global Ctrl-chords work from every view; a view-specific
    // arm above (Snippets Ctrl+E, Actions Ctrl+K) wins over them.
    if let Some(action) = crate::ui::shortcuts::global_shortcut(key, state) {
        return run_global_shortcut(ctx, action);
    }
    // R2.9: typing while a grid cell has focus goes back to the search
    // box, the same way R2.6 does in the root view.
    if navigation.current() == crate::ui::LauncherView::Emoji
        && should_refocus_search(views.emoji_view.search.has_focus(), key, state)
    {
        views.emoji_view.search.grab_focus_without_selecting();
    }
    if navigation.current() == crate::ui::LauncherView::WindowGrid
        && let Some(target_pos) = window_grid_key_position(key)
    {
        apply_window_snap(&views.window_grid_view, target_pos);
        return glib::Propagation::Stop;
    }
    glib::Propagation::Proceed
}

/// The snap position a key picks in the window grid view.
fn window_grid_key_position(
    key: gdk::Key,
) -> Option<crate::services::compositor::WindowSnapPosition> {
    use crate::services::compositor::WindowSnapPosition;
    match key {
        gdk::Key::h | gdk::Key::H | gdk::Key::Left => Some(WindowSnapPosition::LeftHalf),
        gdk::Key::l | gdk::Key::L | gdk::Key::Right => Some(WindowSnapPosition::RightHalf),
        gdk::Key::k | gdk::Key::K | gdk::Key::Up => Some(WindowSnapPosition::TopHalf),
        gdk::Key::j | gdk::Key::J | gdk::Key::Down => Some(WindowSnapPosition::BottomHalf),
        gdk::Key::f | gdk::Key::F => Some(WindowSnapPosition::Fullscreen),
        gdk::Key::c | gdk::Key::C => Some(WindowSnapPosition::Center),
        gdk::Key::_1 => Some(WindowSnapPosition::FirstThird),
        gdk::Key::_2 => Some(WindowSnapPosition::CenterThird),
        gdk::Key::_3 => Some(WindowSnapPosition::RightThird),
        gdk::Key::_4 => Some(WindowSnapPosition::LeftTwoThirds),
        gdk::Key::_5 => Some(WindowSnapPosition::RightTwoThirds),
        gdk::Key::u | gdk::Key::U => Some(WindowSnapPosition::TopLeftQuarter),
        gdk::Key::o | gdk::Key::O => Some(WindowSnapPosition::TopRightQuarter),
        gdk::Key::n | gdk::Key::N => Some(WindowSnapPosition::BottomLeftQuarter),
        gdk::Key::m | gdk::Key::M => Some(WindowSnapPosition::BottomRightQuarter),
        _ => None,
    }
}

fn cycle_root_focus(
    window: &ApplicationWindow,
    entry: &Entry,
    list: &ListBox,
    action_bar: &GtkBox,
    backward: bool,
) {
    let focused = gtk::prelude::RootExt::focus(window);
    // The entry's focus sits on its inner GtkText, so `has_focus` is false for
    // it: ask whether the focus is inside each of the three stops.
    let within = |stop: &gtk::Widget| {
        focused
            .as_ref()
            .is_some_and(|w| w == stop || w.is_ancestor(stop))
    };
    let is_entry = within(entry.upcast_ref());
    let is_list = within(list.upcast_ref());
    let is_action_bar = within(action_bar.upcast_ref());

    if !backward {
        // Forward: Entry -> List (selected row) -> Action Bar buttons -> Entry
        if is_entry {
            if let Some(row) = list.selected_row().or_else(|| list.row_at_index(0)) {
                list.select_row(Some(&row));
                row.grab_focus();
            } else if let Some(first_btn) = find_first_focusable(action_bar) {
                first_btn.grab_focus();
            } else {
                entry.grab_focus();
            }
        } else if is_list {
            if let Some(first_btn) = find_first_focusable(action_bar) {
                first_btn.grab_focus();
            } else {
                entry.grab_focus();
            }
        } else if is_action_bar {
            if let Some(ref current) = focused {
                let direct_child = direct_child_of(current, action_bar);
                let next = direct_child.as_ref().and_then(find_next_focusable_sibling);
                if let Some(next_btn) = next {
                    next_btn.grab_focus();
                } else {
                    entry.grab_focus();
                }
            } else {
                entry.grab_focus();
            }
        } else {
            entry.grab_focus();
        }
    } else {
        // Backward: Entry -> Action Bar (last button) -> List (selected row) -> Entry
        if is_entry {
            if let Some(last_btn) = find_last_focusable(action_bar) {
                last_btn.grab_focus();
            } else if let Some(row) = list.selected_row().or_else(|| list.row_at_index(0)) {
                list.select_row(Some(&row));
                row.grab_focus();
            } else {
                entry.grab_focus();
            }
        } else if is_action_bar {
            if let Some(ref current) = focused {
                let direct_child = direct_child_of(current, action_bar);
                let prev = direct_child.as_ref().and_then(find_prev_focusable_sibling);
                if let Some(prev_btn) = prev {
                    prev_btn.grab_focus();
                } else if let Some(row) = list.selected_row().or_else(|| list.row_at_index(0)) {
                    list.select_row(Some(&row));
                    row.grab_focus();
                } else {
                    entry.grab_focus();
                }
            } else {
                entry.grab_focus();
            }
        } else {
            entry.grab_focus();
        }
    }
}

fn direct_child_of(widget: &gtk::Widget, container: &GtkBox) -> Option<gtk::Widget> {
    let mut curr = widget.clone();
    loop {
        let parent = curr.parent()?;
        if parent == *container {
            return Some(curr);
        }
        curr = parent;
    }
}

fn find_first_focusable(container: &GtkBox) -> Option<gtk::Widget> {
    let mut child = container.first_child();
    while let Some(c) = child {
        if c.is_focusable() && c.is_visible() {
            return Some(c);
        }
        child = c.next_sibling();
    }
    None
}

fn find_last_focusable(container: &GtkBox) -> Option<gtk::Widget> {
    let mut child = container.last_child();
    while let Some(c) = child {
        if c.is_focusable() && c.is_visible() {
            return Some(c);
        }
        child = c.prev_sibling();
    }
    None
}

fn find_next_focusable_sibling(widget: &gtk::Widget) -> Option<gtk::Widget> {
    let mut sibling = widget.next_sibling();
    while let Some(s) = sibling {
        if s.is_focusable() && s.is_visible() {
            return Some(s);
        }
        sibling = s.next_sibling();
    }
    None
}

fn find_prev_focusable_sibling(widget: &gtk::Widget) -> Option<gtk::Widget> {
    let mut sibling = widget.prev_sibling();
    while let Some(s) = sibling {
        if s.is_focusable() && s.is_visible() {
            return Some(s);
        }
        sibling = s.prev_sibling();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_keys_are_plain_characters_not_shortcuts() {
        let none = gdk::ModifierType::empty();
        assert!(is_typing_key(gdk::Key::a, none));
        assert!(is_typing_key(gdk::Key::A, none));
        assert!(is_typing_key(gdk::Key::a, gdk::ModifierType::SHIFT_MASK));
        assert!(!is_typing_key(gdk::Key::a, gdk::ModifierType::CONTROL_MASK));
        assert!(!is_typing_key(gdk::Key::a, gdk::ModifierType::ALT_MASK));
        assert!(!is_typing_key(gdk::Key::Return, none));
        assert!(!is_typing_key(gdk::Key::BackSpace, none));
        assert!(!is_typing_key(gdk::Key::F5, none));
    }

    const NO_MODS: gdk::ModifierType = gdk::ModifierType::empty();

    #[test]
    fn return_goes_to_the_focused_control_not_the_launcher() {
        use FocusKind::*;
        use ReturnTarget::{FocusedControl, Launcher};
        let cases = [
            (Nothing, Launcher),
            (TextField { empty: true }, Launcher),
            (TextField { empty: false }, Launcher),
            (TextView, Launcher),
            (Other, Launcher),
            (Button, FocusedControl),
            (Switch, FocusedControl),
            (DropDown, FocusedControl),
            (CheckButton, FocusedControl),
            (Scale, FocusedControl),
        ];
        for (focus, expected) in cases {
            assert_eq!(return_target(focus), expected, "{focus:?}");
        }
    }

    #[test]
    fn a_focused_control_gets_return_and_space_but_not_the_arrows() {
        use FocusKind::*;
        for focus in [Button, Switch, DropDown, CheckButton, Scale] {
            for key in [gdk::Key::Return, gdk::Key::KP_Enter, gdk::Key::space] {
                assert!(key_belongs_to_focus(focus, false, key), "{focus:?} {key:?}");
            }
        }
        for focus in [Nothing, Other, TextField { empty: false }] {
            assert!(
                !key_belongs_to_focus(focus, false, gdk::Key::space),
                "{focus:?}"
            );
            assert!(!key_belongs_to_focus(focus, false, gdk::Key::Return));
        }
        assert!(!key_belongs_to_focus(Button, false, gdk::Key::Down));
        assert!(!key_belongs_to_focus(Button, false, gdk::Key::Escape));
    }

    #[test]
    fn a_slider_keeps_its_movement_keys() {
        for key in [
            gdk::Key::Left,
            gdk::Key::Right,
            gdk::Key::Up,
            gdk::Key::Down,
            gdk::Key::Home,
            gdk::Key::End,
            gdk::Key::Page_Up,
            gdk::Key::Page_Down,
        ] {
            assert!(
                key_belongs_to_focus(FocusKind::Scale, false, key),
                "{key:?}"
            );
        }
        assert!(!key_belongs_to_focus(
            FocusKind::Scale,
            false,
            gdk::Key::Escape
        ));
    }

    #[test]
    fn home_and_end_belong_to_a_text_field_with_text() {
        use FocusKind::*;
        for key in [gdk::Key::Home, gdk::Key::End] {
            assert!(key_belongs_to_focus(TextField { empty: false }, false, key));
            assert!(key_belongs_to_focus(TextView, false, key));
            assert!(!key_belongs_to_focus(TextField { empty: true }, false, key));
            assert!(!key_belongs_to_focus(Other, false, key));
        }
    }

    #[test]
    fn an_open_popover_takes_every_key() {
        for key in [
            gdk::Key::Return,
            gdk::Key::Escape,
            gdk::Key::Down,
            gdk::Key::Up,
            gdk::Key::Home,
            gdk::Key::Tab,
            gdk::Key::BackSpace,
        ] {
            assert!(key_belongs_to_focus(FocusKind::Other, true, key), "{key:?}");
        }
    }

    #[test]
    fn arrows_cross_between_the_audio_lists_at_their_edges() {
        // (in input list, selected, rows, other rows, delta) -> other row
        let cases = [
            (false, Some(1), 2, 3, 1, Some(0)),
            (false, Some(0), 2, 3, 1, None),
            (false, Some(0), 2, 3, -1, None),
            (false, Some(1), 2, 0, 1, None),
            (true, Some(0), 3, 2, -1, Some(1)),
            (true, Some(1), 3, 2, -1, None),
            (true, Some(2), 3, 2, 1, None),
            (false, None, 2, 2, 1, None),
        ];
        for (in_input, selected, rows, other, delta, expected) in cases {
            assert_eq!(
                audio_crossing(in_input, selected, rows, other, delta),
                expected,
                "input={in_input} selected={selected:?} delta={delta}"
            );
        }
    }

    #[test]
    fn a_hidden_query_does_not_keep_backspace_from_going_back() {
        assert!(query_lets_backspace_go_back(false, false));
        assert!(query_lets_backspace_go_back(true, true));
        assert!(!query_lets_backspace_go_back(true, false));
    }

    #[test]
    fn backspace_goes_back_only_when_the_focus_does_not_want_it() {
        use FocusKind::*;
        let cases = [
            (Nothing, true),
            (TextField { empty: true }, true),
            (TextField { empty: false }, false),
            (TextView, false),
            (Other, true),
            (Button, false),
            (Switch, false),
            (DropDown, false),
            (CheckButton, false),
            (Scale, false),
        ];
        for (focus, expected) in cases {
            assert_eq!(backspace_goes_back_for(focus), expected, "{focus:?}");
        }
    }

    #[test]
    fn escape_clears_then_closes_at_root_and_pops_in_a_view() {
        use EscapeAction::*;
        // (at_root, query_empty, can_pop) -> action
        let cases = [
            (true, false, false, ClearQuery),
            (true, true, false, Close),
            // At root can_pop is irrelevant.
            (true, false, true, ClearQuery),
            (true, true, true, Close),
            // A sub-view pops regardless of what the (hidden) entry holds.
            (false, true, true, Pop),
            (false, false, true, Pop),
            (false, true, false, Proceed),
            (false, false, false, Proceed),
        ];
        for (at_root, query_empty, can_pop, expected) in cases {
            assert_eq!(
                escape_decision(at_root, query_empty, can_pop),
                expected,
                "root={at_root} empty={query_empty} pop={can_pop}"
            );
        }
    }

    #[test]
    fn typing_refocuses_the_search_only_when_it_lacks_focus() {
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        // (search has focus, key, mods, expected)
        let cases = [
            (false, gdk::Key::a, NO_MODS, true),
            (false, gdk::Key::_5, NO_MODS, true),
            (false, gdk::Key::space, NO_MODS, true),
            (false, gdk::Key::A, gdk::ModifierType::SHIFT_MASK, true),
            (true, gdk::Key::a, NO_MODS, false),
            (false, gdk::Key::a, ctrl, false),
            (false, gdk::Key::Return, NO_MODS, false),
            (false, gdk::Key::Escape, NO_MODS, false),
            (false, gdk::Key::Tab, NO_MODS, false),
            (false, gdk::Key::Down, NO_MODS, false),
        ];
        for (focus, key, mods, expected) in cases {
            assert_eq!(
                should_refocus_search(focus, key, mods),
                expected,
                "{key:?} focus={focus}"
            );
        }
    }

    #[test]
    fn window_grid_keys_pick_their_snap_position() {
        use crate::services::compositor::WindowSnapPosition::*;
        let cases = [
            (gdk::Key::h, LeftHalf),
            (gdk::Key::Left, LeftHalf),
            (gdk::Key::L, RightHalf),
            (gdk::Key::k, TopHalf),
            (gdk::Key::Down, BottomHalf),
            (gdk::Key::f, Fullscreen),
            (gdk::Key::c, Center),
            (gdk::Key::_1, FirstThird),
            (gdk::Key::_5, RightTwoThirds),
            (gdk::Key::u, TopLeftQuarter),
            (gdk::Key::O, TopRightQuarter),
            (gdk::Key::M, BottomRightQuarter),
        ];
        for (key, expected) in cases {
            assert_eq!(window_grid_key_position(key), Some(expected), "{key:?}");
        }
        for key in [
            gdk::Key::a,
            gdk::Key::i,
            gdk::Key::_6,
            gdk::Key::Return,
            gdk::Key::space,
        ] {
            assert_eq!(window_grid_key_position(key), None, "{key:?}");
        }
    }
}

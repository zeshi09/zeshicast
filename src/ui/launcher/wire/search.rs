//! The search bar and the results list: the debounced search (M-1), the
//! deferred Enter (R2.1), the footer counter, row activation, the palette's
//! keys and the chrome that follows the current view.

use super::*;

/// R2.1: Enter on a list that is still searching for an older query waits
/// for the render that matches the entry (or reruns the search synchronously
/// after a short timeout) instead of running a stale row.
pub(crate) fn enter_gate(ctx: &LauncherContext) -> Rc<EnterGate> {
    let render_now: Rc<dyn Fn()> = {
        let launcher = Rc::clone(&ctx.launcher);
        let results = Rc::clone(&ctx.results);
        let list = ctx.list.clone();
        let entry = ctx.entry.clone();
        let counter = ctx.result_counter.clone();
        Rc::new(move || {
            render_results_blocking(
                &launcher.borrow(),
                &results,
                &list,
                entry.text().as_str(),
                Some(&counter),
            );
        })
    };
    let run_selected_row: Rc<dyn Fn()> = {
        let ctx = ctx.clone();
        Rc::new(move || run_selected(&ctx))
    };
    let gate = Rc::new(EnterGate::new(&ctx.entry, render_now, run_selected_row));
    ctx.results.borrow_mut().attach(&gate, &ctx.result_counter);
    gate
}

pub(crate) fn wire(ctx: &LauncherContext, enter_gate: &Rc<EnterGate>) {
    wire_entry(ctx);
    cancel_enter_when_context_changes(ctx, enter_gate);
    reset_query_when_hidden(ctx);

    // Footer counter follows selection: "8 of 24". Non-selectable rows
    // (group headers, the informational row) are not counted.
    {
        let result_counter = ctx.result_counter.clone();
        ctx.list.connect_row_selected(move |list, row| {
            const OVERFLOW_THRESHOLD: usize = 6;
            let Some(row) = row else {
                return;
            };
            let (position, total) = selectable_position(list, row);
            if total > OVERFLOW_THRESHOLD && position > 0 {
                result_counter.set_text(&format!("{position} of {total}"));
                result_counter.set_visible(true);
            }
        });
    }

    // A click (or Enter on a focused row) runs the row through the same
    // dispatch as Enter in the search entry (R8.6).
    {
        let row_ctx = ctx.clone();
        ctx.list.connect_row_activated(move |_, row| {
            if let Some(action) = action_for_row(&row_ctx.results, row) {
                dispatch_action(&row_ctx, action);
            }
        });
    }
}

fn wire_entry(ctx: &LauncherContext) {
    let launcher = Rc::clone(&ctx.launcher);
    let results = Rc::clone(&ctx.results);
    let list = ctx.list.clone();
    let mode_badge = ctx.chrome.mode_badge.clone();
    let result_counter = ctx.result_counter.clone();
    let search_flow = crate::ui::search_flow::shared();
    let hint_label = ctx.chrome.hint_label.clone();
    ctx.entry.connect_changed(move |entry| {
        let query = entry.text().to_string();
        update_mode_badge(&mode_badge, &query);
        hint_label.set_visible(query.is_empty() && !hint_label.text().is_empty());

        // Debounced (M-1): a burst of keystrokes runs one search, and a
        // result that a newer query made stale is not rendered.
        let launcher = Rc::clone(&launcher);
        let results = Rc::clone(&results);
        let list = list.clone();
        let result_counter = result_counter.clone();
        let displayed_query = query.clone();
        let snapshot_source = Rc::clone(&launcher);
        // Q2.1: keystroke → rendered results, debounce included, for the
        // query that is actually shown (stale ones are never delivered).
        let typed_at = std::time::Instant::now();
        search_flow.request_off_thread(
            query,
            // The snapshot is taken on the main thread (cheap clones)...
            move || snapshot_source.borrow().search_data(),
            // ...the search runs on a worker thread (providers fork processes)...
            |data: &crate::search::snapshot::SearchData, query| data.search(query),
            // ...and the result is rendered back on the main thread.
            // R2.1: if Enter was pressed on the stale list and these are its
            // rows, `deliver_results` runs it once they are on screen.
            move |actions| {
                deliver_results(
                    &launcher,
                    &results,
                    &list,
                    &displayed_query,
                    Some(&result_counter),
                    actions,
                );
                crate::trace::sample("keystroke to results", typed_at.elapsed());
            },
        );
    });
}

/// R2.1 (M1): a deferred Enter belongs to the palette as the user saw it when
/// pressing it. Hiding the palette (Esc, `--toggle`, running something) or any
/// view change cancels it: leaving Root for a sub-view, and the reset to Root
/// that every show performs (`present_launcher_view`), so a timer armed before
/// can never run a row on a hidden palette or behind another view.
fn cancel_enter_when_context_changes(ctx: &LauncherContext, enter_gate: &Rc<EnterGate>) {
    {
        let gate = Rc::clone(enter_gate);
        ctx.window.connect_hide(move |_| gate.cancel());
    }
    let gate = Rc::clone(enter_gate);
    ctx.navigation.connect_view_changed(move |_| gate.cancel());
}

/// R4.6 (M3): once the palette is hidden, put the empty query's rows in the
/// list while nobody is looking, so the next show presents the root list at
/// once instead of the previous query's rows under an empty field until the
/// asynchronous search lands. Done when idle: the hide may come from inside a
/// handler that still borrows the launcher.
fn reset_query_when_hidden(ctx: &LauncherContext) {
    let hidden_ctx = ctx.clone();
    ctx.window.connect_hide(move |_| {
        let ctx = hidden_ctx.clone();
        glib::idle_add_local_once(move || {
            // Shown again before the idle ran: the show did its own reset.
            if !ctx.window.is_visible() {
                reset_to_empty_query(&ctx);
            }
        });
    });
}

/// The 1-based position of `row` among the *selectable* rows of `list`, and the
/// total number of selectable rows. Headers and informational rows do not count:
/// the footer used to include them because it formatted the raw widget index.
fn selectable_position(list: &ListBox, row: &gtk::ListBoxRow) -> (usize, usize) {
    let mut position = 0;
    let mut total = 0;
    let mut child = list.first_child();
    while let Some(widget) = child {
        if let Some(candidate) = widget.downcast_ref::<gtk::ListBoxRow>()
            && candidate.is_selectable()
        {
            total += 1;
            if candidate == row {
                position = total;
            }
        }
        child = widget.next_sibling();
    }
    (position, total)
}

/// Rebuild the footer's key hints for `view` from the shortcut table and
/// what the view currently shows (the selected network row, an empty list).
pub(crate) fn refresh_view_hints(ctx: &LauncherContext, view: crate::ui::LauncherView) {
    use crate::ui::LauncherView;
    let hints = if view == LauncherView::Root {
        Vec::new()
    } else {
        let context = crate::ui::shortcuts::HintContext {
            enter_label: match view {
                LauncherView::Network => ctx
                    .views
                    .network_view
                    .list
                    .selected_row()
                    .and_then(|row| network_enter_label(&row)),
                _ => None,
            },
            list_empty: match view {
                LauncherView::Extensions => !has_actionable_row(&ctx.views.extension_view.list),
                LauncherView::Audio => !ctx.views.audio_view.has_devices(),
                LauncherView::Media => !ctx.views.media_view.has_player(),
                _ => false,
            },
        };
        crate::ui::shortcuts::footer_hints_in(view, context)
    };
    crate::ui::shortcuts::fill_view_hints(&ctx.chrome.view_hints, &hints);
    ctx.chrome.view_hints.set_visible(!hints.is_empty());
}

/// Audio and Media fill in after the view opens (the first device or player
/// snapshot arrives later), so their footer hints are rebuilt when that
/// content appears or goes away, not only on the view change.
fn refresh_hints_when_content_changes(ctx: &LauncherContext) {
    use crate::ui::LauncherView;
    let refresh_if_shown = |view: LauncherView| {
        let ctx = ctx.clone();
        move || {
            if ctx.navigation.current() == view {
                refresh_view_hints(&ctx, view);
            }
        }
    };
    ctx.views
        .audio_view
        .connect_devices_changed(refresh_if_shown(LauncherView::Audio));
    ctx.views
        .media_view
        .connect_player_changed(refresh_if_shown(LauncherView::Media));
}

/// Whether a list holds a row Enter could act on (an empty state or a
/// section header does not count).
fn has_actionable_row(list: &ListBox) -> bool {
    let mut child = list.first_child();
    while let Some(widget) = child {
        if let Some(row) = widget.downcast_ref::<gtk::ListBoxRow>()
            && row.is_selectable()
            && row.is_activatable()
        {
            return true;
        }
        child = widget.next_sibling();
    }
    false
}

/// The search bar and footer follow the current view: the back button, the
/// key hints and the status strip's clock.
pub(crate) fn wire_chrome(ctx: &LauncherContext) {
    refresh_hints_when_content_changes(ctx);
    // Navigation view-change callback — single place managing search bar / back button
    {
        let entry_cb = ctx.entry.clone();
        let action_bar_cb = ctx.action_bar.clone();
        let back_btn_cb = ctx.chrome.back_btn.clone();
        let status_strip_cb = ctx.status_strip.clone();
        let hints_ctx = ctx.clone();
        let header_status_cb = ctx.chrome.header_status.clone();
        ctx.navigation.connect_view_changed(move |view| {
            let is_root = view == crate::ui::LauncherView::Root;
            // A floating view (Actions) opens over the search, which stays.
            let shows_search = is_root || view.floats();
            refresh_view_hints(&hints_ctx, view);
            crate::ui::show_header_status_for(&header_status_cb, view);
            // The dashboard's own clock is the big one; no second copy below.
            status_strip_cb.show_clock(view != crate::ui::LauncherView::Dashboard);
            // A sub-view's key hints share the footer: the status keeps only
            // the clock there, so the hints always fit.
            status_strip_cb.set_compact(!is_root);
            entry_cb.set_visible(shows_search);
            action_bar_cb.set_visible(is_root);
            back_btn_cb.set_visible(!shows_search);
            if is_root {
                // R2.3: only coming back to Root puts focus in the search entry.
                entry_cb.grab_focus();
            } else if !shows_search {
                back_btn_cb.set_label(&format!("‹  {}", view.back_label()));
            }
        });
    }

    // Back button goes one view back; R2.3: the view-changed callback and
    // NavigationStack::pop handle visibility and focus.
    {
        let navigation = ctx.navigation.clone();
        ctx.chrome.back_btn.connect_clicked(move |_| {
            navigation.pop();
        });
    }
}

/// The palette's key controller.
pub(crate) fn wire_keys(ctx: &LauncherContext, enter_gate: &Rc<EnterGate>) {
    let key_ctx = ctx.clone();
    let enter_gate = Rc::clone(enter_gate);
    let key_controller = EventControllerKey::new();
    key_controller.connect_key_pressed(move |_, key, keycode, state| {
        // Match shortcuts against the Latin-layout keyval so Ctrl+O etc. work
        // when the active keyboard layout is non-Latin (e.g. Cyrillic). The
        // real event still reaches the entry unchanged, so typing is intact.
        let key = latin_keyval(keycode).unwrap_or(key);
        handle_key(&key_ctx, &enter_gate, key, state)
    });
    // Capture phase: intercept navigation keys (Return, Up/Down, Ctrl-shortcuts)
    // before the focused search Entry consumes them. Otherwise GtkText eats
    // Return whenever the entry has focus, so Enter only worked when focus
    // happened to sit on the result list. Unhandled keys return `Proceed`, so
    // typing still reaches the entry.
    key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    ctx.window.add_controller(key_controller);
}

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
            // The quick rows for this text are on screen: after this long
            // their best match has to do (P3-1).
            if results.borrow().query() == entry.text().as_str() {
                return;
            }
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

    // The selected row says what Enter does ("Open ↵"); the one it replaces
    // goes back to its kind.
    {
        let previous: Rc<RefCell<Option<gtk::glib::WeakRef<gtk::ListBoxRow>>>> =
            Rc::new(RefCell::new(None));
        ctx.list.connect_row_selected(move |_, row| {
            if let Some(old) = previous.borrow_mut().take().and_then(|weak| weak.upgrade()) {
                crate::ui::widgets::show_row_selected(&old, false);
            }
            if let Some(row) = row {
                crate::ui::widgets::show_row_selected(row, true);
                *previous.borrow_mut() = Some(row.downgrade());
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
        search_flow.request_root_search(
            query,
            // The snapshot is taken on the main thread (cheap clones)...
            move || snapshot_source.borrow().search_data(),
            // ...the search runs on a worker thread (providers fork processes)
            // and the result is rendered back on the main thread.
            // R2.1: if Enter was pressed on the stale list and these are its
            // rows, `deliver_results` runs it once they are on screen.
            move |actions, phase| {
                deliver_results(
                    &launcher,
                    &results,
                    &list,
                    &displayed_query,
                    Some(&result_counter),
                    actions,
                    phase,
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
                LauncherView::Actions => actions_enter_label(ctx),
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

/// The Actions footer says what Enter does on the selected row (UI3-15).
fn actions_enter_label(ctx: &LauncherContext) -> Option<&'static str> {
    let action = ctx.current_action.borrow().clone()?;
    let index = ctx.views.action_panel_view.list.selected_row()?.index();
    let rows = ctx.displayed_action_panel_rows.borrow();
    let DisplayedActionPanelRow::Action(item) = rows.get(usize::try_from(index).ok()?)? else {
        return None;
    };
    let primary = action.primary_verb(ctx.launcher.borrow().enter_pastes(&action));
    Some(match item.kind {
        ActionPanelItemKind::Secondary(kind) => panel_verb(Some(kind), primary),
        ActionPanelItemKind::SetAlias => "Set alias",
        ActionPanelItemKind::EditSnippet => panel_verb(None, primary),
    })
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

/// Where the window grid acts, for its footer: "Workspace 1", or the
/// workspace's own name when it has one. The cached snapshot shows at once;
/// a fresh one (the user may have switched since) follows from a worker.
fn show_grid_workspace() {
    let cached = crate::services::poll_cache::cached_workspace_snapshot();
    crate::ui::set_footer_context(
        crate::ui::LauncherView::WindowGrid,
        &workspace_label(cached.active_idx, cached.active_name.as_deref()),
    );
    crate::ui::worker::spawn_blocking_then(
        crate::services::compositor::workspace_snapshot,
        |fresh| {
            let text = workspace_label(fresh.active_idx, fresh.active_name.as_deref());
            if !text.is_empty() {
                crate::ui::set_footer_context(crate::ui::LauncherView::WindowGrid, &text);
            }
        },
    );
}

fn workspace_label(index: u32, name: Option<&str>) -> String {
    match name.filter(|name| !name.trim().is_empty()) {
        Some(name) => format!("Workspace {name}"),
        None if index > 0 => format!("Workspace {index}"),
        None => String::new(),
    }
}

/// The header-tools page a view shows ("none" for a header with only the
/// way back).
fn header_tools_page(view: crate::ui::LauncherView) -> &'static str {
    match view {
        crate::ui::LauncherView::Notifications => "notifications",
        crate::ui::LauncherView::Clipboard => "clipboard",
        _ => "none",
    }
}

/// The search bar and footer follow the current view: the back button, the
/// key hints and the status strip's clock.
pub(crate) fn wire_chrome(ctx: &LauncherContext) {
    refresh_hints_when_content_changes(ctx);
    {
        let hints_ctx = ctx.clone();
        ctx.views
            .action_panel_view
            .list
            .connect_row_selected(move |_, _| {
                if hints_ctx.navigation.current() == crate::ui::LauncherView::Actions {
                    refresh_view_hints(&hints_ctx, crate::ui::LauncherView::Actions);
                }
            });
    }
    // Navigation view-change callback — single place managing search bar / back button
    {
        let entry_cb = ctx.entry.clone();
        let action_bar_cb = ctx.action_bar.clone();
        let back_btn_cb = ctx.chrome.back_btn.clone();
        let back_label_cb = ctx.chrome.back_label.clone();
        let status_strip_cb = ctx.status_strip.clone();
        let hints_ctx = ctx.clone();
        let header_status_cb = ctx.chrome.header_status.clone();
        let header_tools_cb = ctx.chrome.header_tools.clone();
        ctx.navigation.connect_view_changed(move |view| {
            let is_root = view == crate::ui::LauncherView::Root;
            // A floating view (Actions) opens over the search, which stays.
            let shows_search = is_root || view.floats();
            refresh_view_hints(&hints_ctx, view);
            crate::ui::show_header_status_for(&header_status_cb, view);
            if view == crate::ui::LauncherView::WindowGrid {
                show_grid_workspace();
            }
            crate::ui::show_footer_context_for(status_strip_cb.context_label(), view);
            let tools_page = header_tools_page(view);
            header_tools_cb.set_visible_child_name(tools_page);
            header_tools_cb.set_visible(tools_page != "none");
            // The dashboard's own clock is the big one; no second copy below.
            status_strip_cb.show_clock(view != crate::ui::LauncherView::Dashboard);
            // A sub-view's key hints share the footer: the status keeps the
            // clock and one chip there, so the hints always fit. The
            // dashboard has no clock below, so it keeps every chip.
            status_strip_cb.set_compact(match view {
                crate::ui::LauncherView::Root | crate::ui::LauncherView::Dashboard => None,
                crate::ui::LauncherView::Audio => Some(Some("audio")),
                crate::ui::LauncherView::Media => Some(Some("media")),
                crate::ui::LauncherView::Network => Some(Some("network")),
                _ => Some(None),
            });
            if !shows_search {
                // Hiding a focused search moves the focus to the next control,
                // the back button, and Space or Enter would then leave the
                // view just opened. The view takes the focus if it wants it.
                gtk::prelude::GtkWindowExt::set_focus(&hints_ctx.window, None::<&gtk::Widget>);
            }
            entry_cb.set_visible(shows_search);
            action_bar_cb.set_visible(is_root);
            back_btn_cb.set_visible(!shows_search);
            // A sub-view's header (only the way back) is lower, no hairline.
            if let Some(bar) = back_btn_cb.parent() {
                if shows_search {
                    bar.remove_css_class("sub-view");
                } else {
                    bar.add_css_class("sub-view");
                }
            }
            if is_root {
                // R2.3: only coming back to Root puts focus in the search entry.
                entry_cb.grab_focus();
            } else if !shows_search {
                back_label_cb.set_text(view.back_label());
                crate::ui::a11y::name(
                    &back_btn_cb,
                    &format!("Back from {}", view.back_label()),
                    None,
                );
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
    key_controller.connect_key_pressed(move |controller, key, keycode, state| {
        // Match shortcuts against the Latin-layout keyval so Ctrl+O etc. work
        // when the active keyboard layout is non-Latin (e.g. Cyrillic). The
        // real event still reaches the entry unchanged, so typing is intact.
        let key = latin_keyval(keycode).unwrap_or(key);
        handle_key(&key_ctx, &enter_gate, controller, key, state)
    });
    // Capture phase: intercept navigation keys (Return, Up/Down, Ctrl-shortcuts)
    // before the focused search Entry consumes them. Otherwise GtkText eats
    // Return whenever the entry has focus, so Enter only worked when focus
    // happened to sit on the result list. Unhandled keys return `Proceed`, so
    // typing still reaches the entry.
    key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    ctx.window.add_controller(key_controller);
}

#[cfg(test)]
mod tests {
    use super::workspace_label;

    #[test]
    fn the_grid_footer_names_the_workspace() {
        assert_eq!(workspace_label(1, None), "Workspace 1");
        assert_eq!(workspace_label(2, Some("dev")), "Workspace dev");
        assert_eq!(workspace_label(3, Some(" ")), "Workspace 3");
        assert_eq!(workspace_label(0, None), "");
    }
}

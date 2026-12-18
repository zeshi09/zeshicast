use super::launcher::{
    LauncherContext, finish_interaction, refresh_results, run_secondary_action_and_close,
    run_secondary_action_or_confirm, selected_action, show_root_view,
};
use crate::action::{ActionPanelSection, SecondaryActionKind};
use crate::ui::ActionPanelDisplayItem;
use gtk::ListBox;
use gtk::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone)]
pub(crate) struct ActionPanelItem {
    pub(crate) display: ActionPanelDisplayItem,
    pub(crate) section: ActionPanelSection,
    pub(crate) kind: ActionPanelItemKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActionPanelItemKind {
    Secondary(SecondaryActionKind),
    SetAlias,
    EditSnippet,
}

#[derive(Clone)]
pub(crate) enum DisplayedActionPanelRow {
    Header(ActionPanelSection),
    Action(ActionPanelItem),
}

pub(crate) fn show_action_panel_view(ctx: &LauncherContext) {
    let LauncherContext {
        navigation,
        current_action,
        action_panel_items,
        filtered_action_panel_items,
        displayed_action_panel_rows,
        launcher,
        list,
        results,
        ..
    } = ctx;
    let action_panel_view = &ctx.views.action_panel_view;
    let Some(action) = selected_action(list, results) else {
        return;
    };

    let mut items = launcher
        .borrow()
        .available_secondary_actions(&action)
        .into_iter()
        .map(|secondary| ActionPanelItem {
            display: ActionPanelDisplayItem {
                title: secondary.title,
                icon_name: secondary.icon_name,
                is_section_header: false,
                is_destructive: secondary.section.is_danger(),
                shortcut: action_panel_shortcut(ActionPanelItemKind::Secondary(secondary.kind)),
            },
            section: secondary.section,
            kind: ActionPanelItemKind::Secondary(secondary.kind),
        })
        .collect::<Vec<_>>();
    items.push(ActionPanelItem {
        display: ActionPanelDisplayItem {
            title: "Set alias".to_string(),
            icon_name: "insert-link-symbolic".to_string(),
            is_section_header: false,
            is_destructive: false,
            shortcut: action_panel_shortcut(ActionPanelItemKind::SetAlias),
        },
        section: ActionPanelSection::Manage,
        kind: ActionPanelItemKind::SetAlias,
    });
    if action.category == "Snippet" {
        items.push(ActionPanelItem {
            display: ActionPanelDisplayItem {
                title: "Edit snippet".to_string(),
                icon_name: "document-edit-symbolic".to_string(),
                is_section_header: false,
                is_destructive: false,
                shortcut: action_panel_shortcut(ActionPanelItemKind::EditSnippet),
            },
            section: ActionPanelSection::Manage,
            kind: ActionPanelItemKind::EditSnippet,
        });
    }

    *current_action.borrow_mut() = Some(action.clone());
    *action_panel_items.borrow_mut() = items.clone();
    *filtered_action_panel_items.borrow_mut() = items;
    action_panel_view.search.set_text("");
    let rows = action_panel_display_rows(&filtered_action_panel_items.borrow());
    let displays = action_panel_display_items(&rows);
    *displayed_action_panel_rows.borrow_mut() = rows;
    crate::ui::set_action_panel_items(action_panel_view, &action, &displays);

    navigation.push(crate::ui::LauncherView::Actions);
    action_panel_view.search.grab_focus();
}

pub(crate) fn filter_action_panel_items(
    query: &str,
    action_panel_items: &Rc<RefCell<Vec<ActionPanelItem>>>,
    filtered_action_panel_items: &Rc<RefCell<Vec<ActionPanelItem>>>,
    displayed_action_panel_rows: &Rc<RefCell<Vec<DisplayedActionPanelRow>>>,
    action_panel_list: &ListBox,
) {
    let query = query.trim().to_lowercase();
    let filtered = action_panel_items
        .borrow()
        .iter()
        .filter(|item| query.is_empty() || item.display.title.to_lowercase().contains(&query))
        .cloned()
        .collect::<Vec<_>>();
    let rows = action_panel_display_rows(&filtered);
    let displays = action_panel_display_items(&rows);
    *filtered_action_panel_items.borrow_mut() = filtered;
    *displayed_action_panel_rows.borrow_mut() = rows;
    crate::ui::set_action_panel_list(action_panel_list, &displays);
}

pub(crate) fn action_panel_display_rows(items: &[ActionPanelItem]) -> Vec<DisplayedActionPanelRow> {
    const SECTION_ORDER: &[ActionPanelSection] = &[
        ActionPanelSection::Primary,
        ActionPanelSection::Manage,
        ActionPanelSection::Clipboard,
        ActionPanelSection::Danger,
    ];

    let mut result = Vec::new();
    for &section in SECTION_ORDER {
        let section_items: Vec<&ActionPanelItem> = items
            .iter()
            .filter(|item| item.section == section)
            .collect();
        if section_items.is_empty() {
            continue;
        }
        result.push(DisplayedActionPanelRow::Header(section));
        for item in section_items {
            result.push(DisplayedActionPanelRow::Action(item.clone()));
        }
    }
    result
}

pub(crate) fn action_panel_display_items(
    rows: &[DisplayedActionPanelRow],
) -> Vec<ActionPanelDisplayItem> {
    rows.iter()
        .map(|row| match row {
            DisplayedActionPanelRow::Header(section) => ActionPanelDisplayItem {
                title: section.title().to_string(),
                icon_name: String::new(),
                is_section_header: true,
                is_destructive: false,
                shortcut: None,
            },
            DisplayedActionPanelRow::Action(item) => item.display.clone(),
        })
        .collect()
}

/// R2.7: the chord that runs the same action from the root view, shown
/// right-aligned in the panel (the same bindings handle_key dispatches).
fn action_panel_shortcut(kind: ActionPanelItemKind) -> Option<String> {
    let action = match kind {
        ActionPanelItemKind::Secondary(SecondaryActionKind::Run) => {
            crate::ui::shortcuts::ShortcutAction::RunSelected
        }
        ActionPanelItemKind::Secondary(SecondaryActionKind::OpenParent) => {
            crate::ui::shortcuts::ShortcutAction::OpenParent
        }
        ActionPanelItemKind::Secondary(SecondaryActionKind::Pin)
        | ActionPanelItemKind::Secondary(SecondaryActionKind::Unpin) => {
            crate::ui::shortcuts::ShortcutAction::PinSelected
        }
        _ => return None,
    };
    crate::ui::shortcuts::shortcut_keys_for(action).map(str::to_string)
}

/// R2.7: Run, Open Containing Folder and Run in Terminal leave the palette
/// the way Enter on a result row does; the other secondary actions keep it
/// open so the user can keep working in the same result.
fn secondary_action_closes_palette(kind: SecondaryActionKind) -> bool {
    matches!(
        kind,
        SecondaryActionKind::Run
            | SecondaryActionKind::OpenParent
            | SecondaryActionKind::RunInTerminal
    )
}

/// Run goes through the single `dispatch_action` that Enter uses, so the two
/// can never disagree about which view an action opens.
fn secondary_action_runs_through_dispatch(kind: SecondaryActionKind) -> bool {
    kind == SecondaryActionKind::Run
}

pub(crate) fn run_action_panel_row(ctx: &LauncherContext, index: usize) {
    let LauncherContext {
        window,
        launcher,
        hold,
        entry,
        list,
        results,
        navigation,
        action_bar,
        current_action,
        displayed_action_panel_rows,
        ..
    } = ctx;
    let Some(action) = current_action.borrow().clone() else {
        return;
    };
    let Some(DisplayedActionPanelRow::Action(item)) =
        displayed_action_panel_rows.borrow().get(index).cloned()
    else {
        return;
    };

    match item.kind {
        // Synthetic input lands in the focused window, so the palette hides
        // first and focus returns to the window it was opened over (Q1.3).
        ActionPanelItemKind::Secondary(SecondaryActionKind::Paste) => {
            crate::ui::launcher::paste_clipboard_row(window, hold, launcher, &action, false);
        }
        ActionPanelItemKind::Secondary(SecondaryActionKind::PasteAsPlainText) => {
            crate::ui::launcher::paste_clipboard_row(window, hold, launcher, &action, true);
        }
        ActionPanelItemKind::Secondary(SecondaryActionKind::TypeText) => {
            finish_interaction(window, hold);
            // R3.1: "Could not type the text — install wtype" reaches the user
            // as an error toast instead of a log line nobody reads.
            crate::ui::launcher::report_secondary_outcome(
                launcher
                    .borrow_mut()
                    .run_secondary_action_outcome(&action, SecondaryActionKind::TypeText),
            );
        }
        ActionPanelItemKind::Secondary(kind) => {
            // Run must do what Enter does: open the view, form or output
            // panel for launcher commands, forms, JSON commands and scripts.
            // The app-level secondary action only knows how to launch.
            if secondary_action_runs_through_dispatch(kind) {
                crate::ui::launcher::show_root_view(navigation, entry, action_bar);
                crate::ui::launcher::dispatch_action(ctx, action);
                return;
            }
            if secondary_action_closes_palette(kind) {
                run_secondary_action_and_close(window, launcher, hold, action, kind);
                return;
            }
            let entry = entry.clone();
            let list = list.clone();
            let results = Rc::clone(results);
            let navigation = navigation.clone();
            let action_bar = action_bar.clone();
            let launcher_for_done = Rc::clone(launcher);
            let was_pinned = matches!(kind, SecondaryActionKind::Pin | SecondaryActionKind::Unpin)
                .then(|| launcher.borrow().is_pinned(&action));
            run_secondary_action_or_confirm(window, launcher, action.clone(), kind, move || {
                if kind == SecondaryActionKind::CopyHotkeyBinding {
                    crate::ui::show_toast_osd(
                        None,
                        crate::ui::ToastKind::Success,
                        "✓ Hotkey binding copied",
                    );
                }
                // R3.1: Pin/Unpin from the action panel offers the same 5 s
                // Ctrl+Z undo as the Ctrl+P hotkey.
                if let Some(was_pinned) = was_pinned
                    && launcher_for_done.borrow().is_pinned(&action) != was_pinned
                {
                    let undo = crate::ui::undo::UndoAction::TogglePin {
                        action: Box::new(action.clone()),
                        was_pinned,
                    };
                    let toast = undo.toast_label();
                    crate::ui::undo::remember(undo);
                    crate::ui::show_toast_for(
                        None,
                        crate::ui::ToastKind::Success,
                        &format!("✓ {toast} — Ctrl+Z to undo"),
                        Some(5000),
                    );
                }
                refresh_results(
                    &launcher_for_done,
                    &results,
                    &list,
                    entry.text().as_str(),
                    None,
                );
                show_root_view(&navigation, &entry, &action_bar);
            });
        }
        ActionPanelItemKind::SetAlias => {
            crate::ui::show_alias_panel(window, launcher, &action);
            show_root_view(navigation, entry, action_bar);
        }
        ActionPanelItemKind::EditSnippet => {
            let launcher_for_save = Rc::clone(launcher);
            let entry = entry.clone();
            let list = list.clone();
            let results = Rc::clone(results);
            let navigation = navigation.clone();
            let action_bar = action_bar.clone();
            let title = action.title.clone();
            let value = action.value();
            let snippet_id = action.snippet_id;
            let prefix = action.snippet_prefix.clone();
            crate::ui::show_snippet_editor_panel(
                window,
                launcher,
                snippet_id,
                &title,
                &prefix,
                &value,
                move || {
                    refresh_results(
                        &launcher_for_save,
                        &results,
                        &list,
                        entry.text().as_str(),
                        None,
                    );
                    show_root_view(&navigation, &entry, &action_bar);
                },
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_shown_in_the_panel_match_the_root_bindings() {
        assert_eq!(
            action_panel_shortcut(ActionPanelItemKind::Secondary(SecondaryActionKind::Run)),
            Some("Enter".to_string())
        );
        assert_eq!(
            action_panel_shortcut(ActionPanelItemKind::Secondary(
                SecondaryActionKind::OpenParent
            )),
            Some("Ctrl+Shift+F".to_string())
        );
        assert_eq!(
            action_panel_shortcut(ActionPanelItemKind::Secondary(SecondaryActionKind::Pin)),
            Some("Ctrl+P".to_string())
        );
        assert_eq!(
            action_panel_shortcut(ActionPanelItemKind::Secondary(
                SecondaryActionKind::CopyHotkeyBinding
            )),
            None
        );
    }

    #[test]
    fn only_run_is_routed_through_the_enter_dispatch() {
        assert!(secondary_action_runs_through_dispatch(
            SecondaryActionKind::Run
        ));
        for kind in [
            SecondaryActionKind::OpenParent,
            SecondaryActionKind::RunInTerminal,
            SecondaryActionKind::CopyValue,
            SecondaryActionKind::Pin,
        ] {
            assert!(!secondary_action_runs_through_dispatch(kind), "{kind:?}");
        }
    }

    #[test]
    fn only_actions_that_leave_the_palette_close_it() {
        for kind in [
            SecondaryActionKind::Run,
            SecondaryActionKind::OpenParent,
            SecondaryActionKind::RunInTerminal,
        ] {
            assert!(secondary_action_closes_palette(kind), "{kind:?}");
        }
        for kind in [
            SecondaryActionKind::CopyValue,
            SecondaryActionKind::CopyHotkeyBinding,
            SecondaryActionKind::Pin,
            SecondaryActionKind::Unpin,
            SecondaryActionKind::DeleteClipboardItem,
            SecondaryActionKind::ClearClipboardHistory,
            SecondaryActionKind::Paste,
            SecondaryActionKind::PasteAsPlainText,
            SecondaryActionKind::TypeText,
        ] {
            assert!(!secondary_action_closes_palette(kind), "{kind:?}");
        }
    }
}

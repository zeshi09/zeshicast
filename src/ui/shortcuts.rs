use super::LauncherView;
use gtk::gdk;

/// R2.14: one table describes every keyboard shortcut: where it applies, how
/// the key is drawn, what it does and which handler implements it. The footer
/// hints, the Preferences cheat sheet and the action panel labels are all
/// generated from it, so a hint can no longer claim a key that does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShortcutScope {
    /// Works from any view (Ctrl+O etc.).
    Global,
    /// Works in the root search view only.
    Root,
    /// Works in one sub-view.
    View(LauncherView),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShortcutAction {
    OpenLauncher,
    OpenActions,
    OpenSnippets,
    OpenDashboard,
    OpenSystemMonitor,
    OpenAiChat,
    OpenMedia,
    OpenAudio,
    OpenNetwork,
    OpenNotifications,
    OpenClipboard,
    OpenExtensions,
    OpenEmoji,
    OpenFonts,
    OpenPreferences,
    Undo,
    MoveDown,
    PageDown,
    JumpFirst,
    RunSelected,
    CopySelected,
    PinSelected,
    OpenParent,
    CycleFocus,
    ClearOrClose,
    CalculatorPrefix,
    Back,
    DeleteItem,
    EditSnippet,
    DismissItem,
    Choose,
    CloseActions,
    MoveInGrid,
    SwitchAudioLists,
    ActivateAudio,
    MoveDashboard,
    ActivateDashboard,
    PlayPause,
    /// Switch the selected extension entry on or off.
    ToggleEntry,
    SnapWindow,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Shortcut {
    pub(crate) scope: ShortcutScope,
    pub(crate) keys: &'static str,
    pub(crate) label: &'static str,
    pub(crate) action: ShortcutAction,
}

impl ShortcutAction {
    #[cfg(test)]
    pub(crate) const ALL: &'static [ShortcutAction] = &[
        Self::OpenLauncher,
        Self::OpenActions,
        Self::OpenSnippets,
        Self::OpenDashboard,
        Self::OpenSystemMonitor,
        Self::OpenAiChat,
        Self::OpenMedia,
        Self::OpenAudio,
        Self::OpenNetwork,
        Self::OpenNotifications,
        Self::OpenClipboard,
        Self::OpenExtensions,
        Self::OpenEmoji,
        Self::OpenFonts,
        Self::OpenPreferences,
        Self::Undo,
        Self::MoveDown,
        Self::PageDown,
        Self::JumpFirst,
        Self::RunSelected,
        Self::CopySelected,
        Self::PinSelected,
        Self::OpenParent,
        Self::CycleFocus,
        Self::ClearOrClose,
        Self::CalculatorPrefix,
        Self::Back,
        Self::DeleteItem,
        Self::EditSnippet,
        Self::DismissItem,
        Self::Choose,
        Self::CloseActions,
        Self::MoveInGrid,
        Self::SwitchAudioLists,
        Self::ActivateAudio,
        Self::MoveDashboard,
        Self::ActivateDashboard,
        Self::PlayPause,
        Self::ToggleEntry,
        Self::SnapWindow,
    ];
}

const fn global(keys: &'static str, label: &'static str, action: ShortcutAction) -> Shortcut {
    Shortcut {
        scope: ShortcutScope::Global,
        keys,
        label,
        action,
    }
}

const fn root(keys: &'static str, label: &'static str, action: ShortcutAction) -> Shortcut {
    Shortcut {
        scope: ShortcutScope::Root,
        keys,
        label,
        action,
    }
}

const fn view(
    v: LauncherView,
    keys: &'static str,
    label: &'static str,
    action: ShortcutAction,
) -> Shortcut {
    Shortcut {
        scope: ShortcutScope::View(v),
        keys,
        label,
        action,
    }
}

pub(crate) const SHORTCUTS: &[Shortcut] = &[
    global(
        "your launcher shortcut",
        "Open launcher",
        ShortcutAction::OpenLauncher,
    ),
    global("Ctrl+K", "Open action panel", ShortcutAction::OpenActions),
    global("Ctrl+S", "Snippets", ShortcutAction::OpenSnippets),
    global("Ctrl+D", "Dashboard", ShortcutAction::OpenDashboard),
    global(
        "Ctrl+T",
        "System monitor",
        ShortcutAction::OpenSystemMonitor,
    ),
    global("Ctrl+I", "AI chat", ShortcutAction::OpenAiChat),
    global("Ctrl+M", "Media", ShortcutAction::OpenMedia),
    global("Ctrl+O", "Audio", ShortcutAction::OpenAudio),
    global("Ctrl+N", "Network", ShortcutAction::OpenNetwork),
    global("Ctrl+U", "Notifications", ShortcutAction::OpenNotifications),
    global("Ctrl+H", "Clipboard", ShortcutAction::OpenClipboard),
    global("Ctrl+B", "Extensions", ShortcutAction::OpenExtensions),
    global("Ctrl+E", "Emoji", ShortcutAction::OpenEmoji),
    global("Ctrl+F", "Fonts", ShortcutAction::OpenFonts),
    global("Ctrl+,", "Preferences", ShortcutAction::OpenPreferences),
    global("Ctrl+Z", "Undo", ShortcutAction::Undo),
    root("↑ / ↓", "Navigate results", ShortcutAction::MoveDown),
    root("PgUp / PgDn", "Move by a page", ShortcutAction::PageDown),
    root(
        "Home / End",
        "First / last result",
        ShortcutAction::JumpFirst,
    ),
    root("Enter", "Open or run selected", ShortcutAction::RunSelected),
    root("Ctrl+Enter", "Copy selected", ShortcutAction::CopySelected),
    root("Ctrl+P", "Pin / Unpin", ShortcutAction::PinSelected),
    root("Ctrl+Shift+F", "Show in files", ShortcutAction::OpenParent),
    root("Tab", "Cycle focus", ShortcutAction::CycleFocus),
    root(
        "Esc",
        "Clear query, then close",
        ShortcutAction::ClearOrClose,
    ),
    root("=", "Calculator mode", ShortcutAction::CalculatorPrefix),
    view(
        LauncherView::Actions,
        "↑ / ↓",
        "Move",
        ShortcutAction::MoveDown,
    ),
    view(
        LauncherView::Actions,
        "Enter",
        "Run",
        ShortcutAction::RunSelected,
    ),
    view(
        LauncherView::Actions,
        "Ctrl+K",
        "Close",
        ShortcutAction::CloseActions,
    ),
    view(LauncherView::Actions, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Clipboard,
        "Enter",
        "Copy",
        ShortcutAction::RunSelected,
    ),
    view(
        LauncherView::Clipboard,
        "Delete",
        "Delete entry",
        ShortcutAction::DeleteItem,
    ),
    view(
        LauncherView::Clipboard,
        "Ctrl+Delete",
        "Clear history",
        ShortcutAction::DeleteItem,
    ),
    view(LauncherView::Clipboard, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Snippets,
        "↑ / ↓",
        "Move",
        ShortcutAction::MoveDown,
    ),
    view(
        LauncherView::Snippets,
        "Enter",
        "Copy",
        ShortcutAction::RunSelected,
    ),
    view(
        LauncherView::Snippets,
        "Delete",
        "Delete snippet",
        ShortcutAction::DeleteItem,
    ),
    view(
        LauncherView::Snippets,
        "Ctrl+E",
        "Edit snippet",
        ShortcutAction::EditSnippet,
    ),
    view(LauncherView::Snippets, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Notifications,
        "Enter",
        "Open",
        ShortcutAction::Choose,
    ),
    view(
        LauncherView::Notifications,
        "Delete",
        "Dismiss",
        ShortcutAction::DismissItem,
    ),
    view(
        LauncherView::Notifications,
        "Esc",
        "Back",
        ShortcutAction::Back,
    ),
    view(
        LauncherView::Emoji,
        "Enter",
        "Pick first result",
        ShortcutAction::Choose,
    ),
    view(
        LauncherView::Emoji,
        "↓ / arrows",
        "Enter and move in grid",
        ShortcutAction::MoveInGrid,
    ),
    view(LauncherView::Emoji, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Audio,
        "↑ / ↓",
        "Move",
        ShortcutAction::MoveDown,
    ),
    view(
        LauncherView::Audio,
        "Tab",
        "Outputs / inputs",
        ShortcutAction::SwitchAudioLists,
    ),
    view(
        LauncherView::Audio,
        "Enter",
        "Activate",
        ShortcutAction::ActivateAudio,
    ),
    view(LauncherView::Audio, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Dashboard,
        "← / →",
        "Move",
        ShortcutAction::MoveDashboard,
    ),
    view(
        LauncherView::Dashboard,
        "Enter",
        "Open",
        ShortcutAction::ActivateDashboard,
    ),
    view(LauncherView::Dashboard, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Media,
        "Space",
        "Play / pause",
        ShortcutAction::PlayPause,
    ),
    view(LauncherView::Media, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Network,
        "↑ / ↓",
        "Move",
        ShortcutAction::MoveDown,
    ),
    view(
        LauncherView::Network,
        "Enter",
        "Connect",
        ShortcutAction::Choose,
    ),
    view(LauncherView::Network, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Extensions,
        "Enter",
        "Details",
        ShortcutAction::Choose,
    ),
    view(
        LauncherView::Extensions,
        "Space",
        "On / off",
        ShortcutAction::ToggleEntry,
    ),
    view(
        LauncherView::Extensions,
        "Esc",
        "Back",
        ShortcutAction::Back,
    ),
    view(
        LauncherView::SystemMonitor,
        "↑ / ↓",
        "Move",
        ShortcutAction::MoveDown,
    ),
    view(
        LauncherView::SystemMonitor,
        "Delete",
        "Terminate",
        ShortcutAction::DeleteItem,
    ),
    view(
        LauncherView::SystemMonitor,
        "Esc",
        "Back",
        ShortcutAction::Back,
    ),
    view(
        LauncherView::WindowGrid,
        "hjkl, arrows",
        "Snap window",
        ShortcutAction::SnapWindow,
    ),
    view(
        LauncherView::WindowGrid,
        "Esc",
        "Back",
        ShortcutAction::Back,
    ),
];

/// R2.14: the global Ctrl-chord a key press stands for, if any. Used from
/// both the root view and every sub-view (before R2.14 the chords only worked
/// in the root view).
pub(crate) fn global_shortcut(key: gdk::Key, state: gdk::ModifierType) -> Option<ShortcutAction> {
    if !state.contains(gdk::ModifierType::CONTROL_MASK)
        || state.intersects(gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::ALT_MASK)
    {
        return None;
    }
    // Caps Lock makes the keyval upper-case ("K"); the chord is the same.
    let action = match key.to_lower() {
        gdk::Key::k => ShortcutAction::OpenActions,
        gdk::Key::s => ShortcutAction::OpenSnippets,
        gdk::Key::d => ShortcutAction::OpenDashboard,
        gdk::Key::t => ShortcutAction::OpenSystemMonitor,
        gdk::Key::i => ShortcutAction::OpenAiChat,
        gdk::Key::m => ShortcutAction::OpenMedia,
        gdk::Key::o => ShortcutAction::OpenAudio,
        gdk::Key::n => ShortcutAction::OpenNetwork,
        gdk::Key::u => ShortcutAction::OpenNotifications,
        gdk::Key::h => ShortcutAction::OpenClipboard,
        gdk::Key::b => ShortcutAction::OpenExtensions,
        gdk::Key::e => ShortcutAction::OpenEmoji,
        gdk::Key::f => ShortcutAction::OpenFonts,
        gdk::Key::comma => ShortcutAction::OpenPreferences,
        gdk::Key::z => ShortcutAction::Undo,
        _ => return None,
    };
    Some(action)
}

/// R2.14: the keys of the table entry that describes `action` in a scope.
pub(crate) fn shortcut_keys_for(action: ShortcutAction) -> Option<&'static str> {
    SHORTCUTS
        .iter()
        .find(|shortcut| shortcut.action == action)
        .map(|shortcut| shortcut.keys)
}

/// R2.14: the Preferences cheat sheet, generated from the table.
pub(crate) fn cheat_sheet() -> Vec<(&'static str, &'static str)> {
    let mut rows: Vec<(&'static str, &'static str)> = Vec::new();
    for shortcut in SHORTCUTS {
        if rows
            .iter()
            .any(|(keys, label)| *keys == shortcut.keys && *label == shortcut.label)
        {
            continue;
        }
        rows.push((shortcut.keys, shortcut.label));
    }
    rows
}

/// The keyboard block of `zeshicast-gtk --help`; README.md carries the same
/// lines, which a test compares.
pub fn keyboard_help() -> String {
    cheat_sheet()
        .into_iter()
        .map(|(keys, label)| {
            let views = views_of(keys, label);
            format!("  {keys:<22}  {label}{views}\n")
        })
        .collect()
}

/// " (Clipboard, Snippets)" for a row that works only in those views: a flat
/// list cannot tell "Enter Copy" from "Enter Connect" without it. Empty for
/// keys of the search, global chords and rows most views share.
fn views_of(keys: &str, label: &str) -> String {
    let mut names = Vec::new();
    for shortcut in SHORTCUTS {
        if shortcut.keys != keys || shortcut.label != label {
            continue;
        }
        match shortcut.scope {
            ShortcutScope::View(view) => names.push(view.back_label()),
            ShortcutScope::Global | ShortcutScope::Root => return String::new(),
        }
    }
    if names.is_empty() || names.len() > 3 {
        String::new()
    } else {
        format!(" ({})", names.join(", "))
    }
}

/// One footer hint: the key(s), drawn on a keycap, and what they do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Hint {
    pub(crate) keys: &'static str,
    pub(crate) label: &'static str,
}

/// What the current view knows about its state, for hints that depend on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct HintContext {
    /// What Enter does on the selected row, when that depends on the row
    /// (Network: "Connect" or "Disconnect").
    pub(crate) enter_label: Option<&'static str>,
    /// The view's list has nothing in it: keys that act on a selected row
    /// have nothing to act on and are not offered.
    pub(crate) list_empty: bool,
}

/// Actions that need a selected row to do anything.
fn acts_on_selection(action: ShortcutAction) -> bool {
    matches!(
        action,
        ShortcutAction::Choose
            | ShortcutAction::MoveDown
            | ShortcutAction::DeleteItem
            | ShortcutAction::DismissItem
            | ShortcutAction::EditSnippet
            | ShortcutAction::SwitchAudioLists
            | ShortcutAction::ActivateAudio
            | ShortcutAction::PlayPause
            | ShortcutAction::ToggleEntry
    )
}

/// R2.14: the contextual footer hints for a view in a given state, generated
/// from the table: keycap + label pairs in table order, with "Esc Back"
/// always offered in a sub-view.
pub(crate) fn footer_hints_in(view: LauncherView, context: HintContext) -> Vec<Hint> {
    let mut hints: Vec<Hint> = Vec::new();
    for shortcut in SHORTCUTS {
        let applies = match shortcut.scope {
            ShortcutScope::Root => view == LauncherView::Root,
            ShortcutScope::View(target) => target == view,
            ShortcutScope::Global => false,
        };
        if !applies || (context.list_empty && acts_on_selection(shortcut.action)) {
            continue;
        }
        // A floating card (Actions) names only what it does and how it
        // closes: moving in it is obvious, and Esc closes it like Ctrl+K.
        if view.floats()
            && matches!(
                shortcut.action,
                ShortcutAction::MoveDown | ShortcutAction::Back
            )
        {
            continue;
        }
        let label = match context.enter_label {
            Some(label) if shortcut.keys == "Enter" => label,
            _ => shortcut.label,
        };
        let hint = Hint {
            keys: shortcut.keys,
            label,
        };
        if !hints.contains(&hint) {
            hints.push(hint);
        }
    }
    if view != LauncherView::Root && !view.floats() && !hints.iter().any(|hint| hint.keys == "Esc")
    {
        hints.push(Hint {
            keys: "Esc",
            label: "Back",
        });
    }
    hints
}

/// Fill the footer's right half with label + keycap pairs (owner decision 4:
/// one keycap style, no dot-joined string). Labels ellipsize so a long list can
/// never widen the window.
/// Labels of the main action in views where it is not on Enter.
const MAIN_ACTIONS_OFF_ENTER: &[&str] = &["Play / pause", "Snap window"];

/// Which hint is the view's main action (the accent one): the Enter hint,
/// or, in a view without one, its play or snap hint.
fn main_hint(hints: &[Hint]) -> Option<usize> {
    hints
        .iter()
        .position(|hint| hint.keys == "Enter")
        .or_else(|| {
            hints
                .iter()
                .position(|hint| MAIN_ACTIONS_OFF_ENTER.contains(&hint.label))
        })
}

pub(crate) fn fill_view_hints(container: &gtk::Box, hints: &[Hint]) {
    use gtk::prelude::*;
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    let main = main_hint(hints);
    for (index, hint) in hints.iter().enumerate() {
        let pair = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        // Direction C: the view's main action is the one accent key.
        let primary = main == Some(index);
        let keycaps = crate::ui::keycaps(hint.keys, primary);
        let label = gtk::Label::new(Some(hint.label));
        label.add_css_class("view-hint-label");
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_valign(gtk::Align::Center);
        if primary {
            label.add_css_class("primary");
        }
        // Label first, then its keys: "Open ↵", like the root footer.
        pair.append(&label);
        pair.append(&keycaps);
        container.append(&pair);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_chords_work_with_caps_lock_on() {
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        let caps = ctrl | gdk::ModifierType::LOCK_MASK;
        assert_eq!(
            global_shortcut(gdk::Key::k, ctrl),
            Some(ShortcutAction::OpenActions)
        );
        assert_eq!(
            global_shortcut(gdk::Key::K, caps),
            Some(ShortcutAction::OpenActions)
        );
        assert_eq!(
            global_shortcut(gdk::Key::H, caps),
            Some(ShortcutAction::OpenClipboard)
        );
        assert_eq!(
            global_shortcut(gdk::Key::F, caps),
            Some(ShortcutAction::OpenFonts)
        );
        // Shift is still a different chord.
        assert_eq!(
            global_shortcut(gdk::Key::K, ctrl | gdk::ModifierType::SHIFT_MASK),
            None
        );
    }

    #[test]
    fn the_main_hint_is_enter_or_the_views_own_action() {
        let hint = |keys, label| Hint { keys, label };
        assert_eq!(
            main_hint(&[hint("Up / Down", "Move"), hint("Enter", "Open")]),
            Some(1)
        );
        assert_eq!(
            main_hint(&[hint("Space", "Play / pause"), hint("Esc", "Back")]),
            Some(0)
        );
        assert_eq!(main_hint(&[hint("Esc", "Back")]), None);
    }

    #[test]
    fn every_action_has_a_table_entry_and_every_entry_has_a_handler() {
        for action in ShortcutAction::ALL {
            assert!(
                SHORTCUTS.iter().any(|shortcut| shortcut.action == *action),
                "{action:?} is handled but missing from the shortcut table"
            );
        }
        for shortcut in SHORTCUTS {
            assert!(
                !shortcut.keys.is_empty() && !shortcut.label.is_empty(),
                "an entry without keys or a label describes nothing"
            );
            assert!(
                ShortcutAction::ALL.contains(&shortcut.action),
                "{:?} is in the table but has no handler",
                shortcut.action
            );
        }
    }

    #[test]
    fn the_cheat_sheet_is_generated_and_has_no_duplicate_rows() {
        let rows = cheat_sheet();
        assert!(rows.iter().any(|(keys, _)| *keys == "Esc"));
        assert!(rows.iter().any(|(keys, _)| *keys == "Tab"));
        assert!(rows.iter().any(|(keys, _)| *keys == "Enter"));
        let mut unique = rows.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), rows.len());
        assert!(rows.len() <= SHORTCUTS.len());
    }

    #[test]
    fn the_readme_lists_the_keys_of_the_table() {
        let readme = include_str!("../../README.md");
        let block = format!("```text\n{}```", keyboard_help());
        assert!(
            readme.contains(&block),
            "README.md \"GTK shortcuts\" must be:\n{block}"
        );
    }

    fn footer_hints(view: LauncherView) -> Vec<Hint> {
        footer_hints_in(view, HintContext::default())
    }

    fn has(hints: &[Hint], keys: &str, label: &str) -> bool {
        hints
            .iter()
            .any(|hint| hint.keys == keys && hint.label == label)
    }

    #[test]
    fn footer_hints_follow_the_view() {
        let root = footer_hints(LauncherView::Root);
        assert!(has(&root, "Enter", "Open or run selected"));
        assert!(!root.iter().any(|hint| hint.keys == "Delete"));
        let clipboard = footer_hints(LauncherView::Clipboard);
        assert!(has(&clipboard, "Esc", "Back"));
        assert!(has(&clipboard, "Delete", "Delete entry"));
        // Moving in a plain list goes without saying (the mock has no Move).
        assert!(!clipboard.iter().any(|hint| hint.label == "Move"));
        let emoji = footer_hints(LauncherView::Emoji);
        assert!(has(&emoji, "Enter", "Pick first result"));
    }

    #[test]
    fn footer_hints_are_keycap_label_pairs_without_separators() {
        for view in [
            LauncherView::Clipboard,
            LauncherView::Notifications,
            LauncherView::Network,
            LauncherView::SystemMonitor,
        ] {
            let hints = footer_hints(view);
            assert!(!hints.is_empty());
            for hint in &hints {
                assert!(!hint.keys.is_empty() && !hint.label.is_empty());
                assert!(!hint.label.contains('·') && !hint.keys.contains('·'));
            }
            // Esc is offered exactly once.
            assert_eq!(hints.iter().filter(|hint| hint.keys == "Esc").count(), 1);
        }
    }

    #[test]
    fn notification_enter_opens_and_delete_dismisses() {
        let hints = footer_hints(LauncherView::Notifications);
        assert!(has(&hints, "Enter", "Open"));
        assert!(has(&hints, "Delete", "Dismiss"));
        assert!(!has(&hints, "Enter", "Dismiss"));
    }

    #[test]
    fn hints_follow_the_selected_row_and_an_empty_list() {
        let connected = HintContext {
            enter_label: Some("Disconnect"),
            ..HintContext::default()
        };
        let network = footer_hints_in(LauncherView::Network, connected);
        assert!(has(&network, "Enter", "Disconnect"));
        assert!(!has(&network, "Enter", "Connect"));

        let empty = HintContext {
            list_empty: true,
            ..HintContext::default()
        };
        let extensions = footer_hints_in(LauncherView::Extensions, empty);
        assert!(!extensions.iter().any(|hint| hint.keys == "Enter"));
        assert!(has(&extensions, "Esc", "Back"));

        // No device / no player: only the way out is offered.
        for view in [LauncherView::Audio, LauncherView::Media] {
            let hints = footer_hints_in(view, empty);
            assert_eq!(
                hints,
                vec![Hint {
                    keys: "Esc",
                    label: "Back"
                }],
                "{view:?}"
            );
            assert!(footer_hints(view).len() > 1);
        }
        assert!(has(
            &footer_hints(LauncherView::Extensions),
            "Enter",
            "Details"
        ));
    }

    #[test]
    fn no_two_entries_share_keys_within_one_context() {
        // A key may appear once per scope, and a Global key may not be
        // reused by a Root/View entry for a different action.
        for (i, a) in SHORTCUTS.iter().enumerate() {
            for b in &SHORTCUTS[i + 1..] {
                if a.keys != b.keys {
                    continue;
                }
                // Deliberate view-level overrides of a global chord: Ctrl+K
                // closes the action panel (R2.7), Ctrl+E edits in Snippets.
                let override_ = [ShortcutAction::CloseActions, ShortcutAction::EditSnippet];
                let overridden = override_.contains(&a.action) || override_.contains(&b.action);
                let overlap = !overridden
                    && (a.scope == b.scope
                        || a.scope == ShortcutScope::Global
                        || b.scope == ShortcutScope::Global);
                assert!(
                    !overlap || a.action == b.action,
                    "{} is bound to {:?} and {:?} in overlapping scopes",
                    a.keys,
                    a.action,
                    b.action
                );
            }
        }
    }

    #[test]
    fn global_chords_match_their_table_entries() {
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        let cases = [
            (gdk::Key::k, "Ctrl+K", ShortcutAction::OpenActions),
            (gdk::Key::s, "Ctrl+S", ShortcutAction::OpenSnippets),
            (gdk::Key::d, "Ctrl+D", ShortcutAction::OpenDashboard),
            (gdk::Key::o, "Ctrl+O", ShortcutAction::OpenAudio),
            (gdk::Key::comma, "Ctrl+,", ShortcutAction::OpenPreferences),
            (gdk::Key::z, "Ctrl+Z", ShortcutAction::Undo),
        ];
        for (key, label, action) in cases {
            assert_eq!(global_shortcut(key, ctrl), Some(action), "{label}");
            assert_eq!(shortcut_keys_for(action), Some(label), "{label}");
        }
    }

    #[test]
    fn global_chords_ignore_plain_keys_and_extra_modifiers() {
        let none = gdk::ModifierType::empty();
        let ctrl = gdk::ModifierType::CONTROL_MASK;
        assert_eq!(global_shortcut(gdk::Key::k, none), None);
        assert_eq!(
            global_shortcut(gdk::Key::k, ctrl | gdk::ModifierType::SHIFT_MASK),
            None
        );
        assert_eq!(
            global_shortcut(gdk::Key::k, ctrl | gdk::ModifierType::ALT_MASK),
            None
        );
        assert_eq!(global_shortcut(gdk::Key::q, ctrl), None);
        assert_eq!(global_shortcut(gdk::Key::Return, ctrl), None);
    }
}

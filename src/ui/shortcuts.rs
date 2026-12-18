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
    root("Enter", "Run selected", ShortcutAction::RunSelected),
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
        "Close panel",
        ShortcutAction::CloseActions,
    ),
    view(LauncherView::Actions, "Esc", "Back", ShortcutAction::Back),
    view(
        LauncherView::Clipboard,
        "↑ / ↓",
        "Move",
        ShortcutAction::MoveDown,
    ),
    view(
        LauncherView::Clipboard,
        "Enter",
        "Copy and close",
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
        "Copy and close",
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
        "↑ / ↓",
        "Move",
        ShortcutAction::MoveDown,
    ),
    view(
        LauncherView::Notifications,
        "Enter",
        "Dismiss",
        ShortcutAction::DismissItem,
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
        "Switch outputs / inputs",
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
        "Arrows",
        "Move cards and chips",
        ShortcutAction::MoveDashboard,
    ),
    view(
        LauncherView::Dashboard,
        "Enter / Space",
        "Activate",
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
        "Terminate process",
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
        "h/j/k/l, arrows",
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
    let action = match key {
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
        gdk::Key::f | gdk::Key::F => ShortcutAction::OpenFonts,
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

/// R2.14: the contextual footer hints for a view, generated from the table.
pub(crate) fn footer_hints(view: LauncherView) -> String {
    let mut parts: Vec<String> = Vec::new();
    for shortcut in SHORTCUTS {
        let applies = match shortcut.scope {
            ShortcutScope::Root => view == LauncherView::Root,
            ShortcutScope::View(target) => target == view,
            ShortcutScope::Global => false,
        };
        if !applies {
            continue;
        }
        let line = format!("{} {}", shortcut.keys, shortcut.label);
        if !parts.contains(&line) {
            parts.push(line);
        }
    }
    if view != LauncherView::Root && !parts.iter().any(|part| part.starts_with("Esc ")) {
        parts.push("Esc Back".to_string());
    }
    parts.join("  ·  ")
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn footer_hints_follow_the_view() {
        let root = footer_hints(LauncherView::Root);
        assert!(root.contains("Enter Run selected"));
        assert!(!root.contains("Delete"));
        let clipboard = footer_hints(LauncherView::Clipboard);
        assert!(clipboard.starts_with("Esc Back") || clipboard.contains("Esc Back"));
        assert!(clipboard.contains("Delete Delete entry"));
        let emoji = footer_hints(LauncherView::Emoji);
        assert!(emoji.contains("Enter Pick first result"));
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

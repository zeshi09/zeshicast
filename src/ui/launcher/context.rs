//! The launcher's shared widgets and state in one place (R8.6).
//!
//! Every handler used to take the widgets it touched as positional arguments,
//! up to 23 of them, re-listed in a different order at each call site. A
//! handler now takes `&LauncherContext` and reads what it needs; adding a view
//! changes this struct and its constructor, not every signature on the way.

use super::*;

/// The sub-views the navigation stack switches between.
#[derive(Clone)]
pub(crate) struct LauncherViews {
    pub(crate) action_panel_view: crate::ui::ActionPanelView,
    pub(crate) ai_chat_view: crate::ui::AiChatView,
    pub(crate) audio_view: crate::ui::AudioView,
    pub(crate) clipboard_view: crate::ui::ClipboardHistoryView,
    pub(crate) dashboard_view: crate::ui::DashboardView,
    pub(crate) emoji_view: crate::ui::EmojiPickerView,
    pub(crate) extension_view: crate::ui::ExtensionBrowserView,
    pub(crate) font_view: crate::ui::FontBrowserView,
    pub(crate) media_view: crate::ui::MediaView,
    pub(crate) network_view: crate::ui::NetworkView,
    pub(crate) notifications_view: crate::ui::NotificationsView,
    pub(crate) preferences_view: crate::ui::PreferencesView,
    pub(crate) script_output_view: crate::ui::ScriptOutputView,
    pub(crate) snippet_view: crate::ui::SnippetManagerView,
    pub(crate) system_monitor_view: crate::ui::SystemMonitorView,
    pub(crate) window_grid_view: crate::ui::WindowGridView,
}

/// The search bar and footer pieces that follow the current view.
#[derive(Clone)]
pub(crate) struct LauncherChrome {
    pub(crate) mode_badge: Label,
    pub(crate) back_btn: Button,
    /// The back button's text: the current view's name.
    pub(crate) back_label: Label,
    /// Q3.1: one tip per opening under the empty search.
    pub(crate) hint_label: Label,
    /// R2.14: the current view's key hints, keycap + label pairs.
    pub(crate) view_hints: GtkBox,
    /// The optional status on the right of a sub-view's header (a count, a
    /// state): set with `crate::ui::set_header_status`.
    pub(crate) header_status: Label,
    /// A sub-view's controls on the right of its header (Notifications'
    /// switch and Clear all, Clipboard's filter): one page per view.
    pub(crate) header_tools: gtk::Stack,
}

/// Everything a launcher handler can act on. Cloning it clones handles
/// (`Rc`s and GObject references), never the widgets or the data behind them.
#[derive(Clone)]
pub(crate) struct LauncherContext {
    pub(crate) window: ApplicationWindow,
    pub(crate) launcher: Rc<RefCell<Zeshicast>>,
    pub(crate) hold: Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
    pub(crate) entry: Entry,
    pub(crate) list: ListBox,
    pub(crate) results: Rc<RefCell<Results>>,
    pub(crate) navigation: crate::ui::NavigationStack,
    pub(crate) action_bar: GtkBox,
    /// "8 of 24", at the end of the search bar.
    pub(crate) result_counter: Label,
    pub(crate) status_strip: crate::ui::StatusStrip,
    pub(crate) chrome: LauncherChrome,
    pub(crate) views: LauncherViews,
    /// The result the action panel was opened for.
    pub(crate) current_action: Rc<RefCell<Option<Action>>>,
    pub(crate) action_panel_items: Rc<RefCell<Vec<ActionPanelItem>>>,
    pub(crate) filtered_action_panel_items: Rc<RefCell<Vec<ActionPanelItem>>>,
    pub(crate) displayed_action_panel_rows: Rc<RefCell<Vec<DisplayedActionPanelRow>>>,
    pub(crate) clipboard_items: Rc<RefCell<Vec<ClipboardSummary>>>,
    pub(crate) snippet_items: Rc<RefCell<Vec<SnippetSummary>>>,
}

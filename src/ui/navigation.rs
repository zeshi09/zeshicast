use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Stack, Widget};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LauncherView {
    Root,
    Actions,
    AiChat,
    Audio,
    Clipboard,
    Dashboard,
    Emoji,
    Fonts,
    Extensions,
    Media,
    Network,
    Notifications,
    Preferences,
    ScriptOutput,
    Snippets,
    SystemMonitor,
    WindowGrid,
}

impl LauncherView {
    /// A floating view opens as a card over the view below it instead of
    /// replacing it (direction C: Actions floats over the results).
    pub fn floats(self) -> bool {
        matches!(self, Self::Actions)
    }

    fn name(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Actions => "actions",
            Self::AiChat => "ai-chat",
            Self::Audio => "audio",
            Self::Clipboard => "clipboard",
            Self::Dashboard => "dashboard",
            Self::Emoji => "emoji",
            Self::Fonts => "fonts",
            Self::Extensions => "extensions",
            Self::Media => "media",
            Self::Network => "network",
            Self::Notifications => "notifications",
            Self::Preferences => "preferences",
            Self::ScriptOutput => "script-output",
            Self::Snippets => "snippets",
            Self::SystemMonitor => "system-monitor",
            Self::WindowGrid => "window-grid",
        }
    }

    pub fn back_label(self) -> &'static str {
        match self {
            Self::Root => "",
            Self::Actions => "Actions",
            Self::AiChat => "AI chat",
            Self::Audio => "Audio",
            Self::Clipboard => "Clipboard",
            Self::Dashboard => "Dashboard",
            Self::Emoji => "Emoji",
            Self::Fonts => "Fonts",
            Self::Extensions => "Extensions",
            Self::Media => "Media",
            Self::Network => "Network",
            Self::Notifications => "Notifications",
            Self::Preferences => "Preferences",
            Self::ScriptOutput => "Output",
            Self::Snippets => "Snippets",
            Self::SystemMonitor => "System monitor",
            Self::WindowGrid => "Window grid",
        }
    }
}

/// The status each view shows on the right of the header (a count, a
/// state), kept per view so it survives navigating away and back.
#[derive(Debug, Default)]
struct HeaderStatuses {
    texts: std::collections::HashMap<LauncherView, String>,
}

impl HeaderStatuses {
    /// Store `text` for `view`; an empty text clears it.
    fn set(&mut self, view: LauncherView, text: &str) {
        if text.trim().is_empty() {
            self.texts.remove(&view);
        } else {
            self.texts.insert(view, text.to_string());
        }
    }

    /// The text to show in the header for `view` (never one in Root, whose
    /// header is the search field).
    fn text_for(&self, view: LauncherView) -> Option<&str> {
        if view == LauncherView::Root {
            return None;
        }
        self.texts.get(&view).map(String::as_str)
    }
}

thread_local! {
    static HEADER_STATUSES: RefCell<HeaderStatuses> = RefCell::new(HeaderStatuses::default());
    /// The header label of the open palette and the view it is showing.
    static HEADER_LABEL: RefCell<Option<(gtk::Label, LauncherView)>> = const { RefCell::new(None) };
}

/// Optional, right-aligned status in a sub-view's header, e.g. "3 notifications"
/// or "Connected". A view calls this whenever its count or state changes;
/// an empty `text` clears it. Use it instead of repeating the view's title
/// under the back chip.
pub fn set_header_status(view: LauncherView, text: &str) {
    HEADER_STATUSES.with(|statuses| statuses.borrow_mut().set(view, text));
    HEADER_LABEL.with(|slot| {
        if let Some((label, current)) = slot.borrow().as_ref()
            && *current == view
        {
            apply_header_status(label, view);
        }
    });
}

/// Called by the launcher when the view changes: shows that view's status.
pub(crate) fn show_header_status_for(label: &gtk::Label, view: LauncherView) {
    HEADER_LABEL.with(|slot| *slot.borrow_mut() = Some((label.clone(), view)));
    apply_header_status(label, view);
}

fn apply_header_status(label: &gtk::Label, view: LauncherView) {
    let text =
        HEADER_STATUSES.with(|statuses| statuses.borrow().text_for(view).map(str::to_string));
    label.set_text(text.as_deref().unwrap_or_default());
    label.set_visible(text.is_some());
}

thread_local! {
    static FOOTER_CONTEXTS: RefCell<HeaderStatuses> = RefCell::new(HeaderStatuses::default());
    /// The footer's context label and the view the palette is showing.
    static FOOTER_LABEL: RefCell<Option<(gtk::Label, LauncherView)>> = const { RefCell::new(None) };
}

/// What a view's footer says on the left, after the clock, in place of the
/// status chips: what the list holds ("2 entries", "503 processes") or
/// where it acts ("Workspace 1"). Kept per view like [`set_header_status`];
/// an empty `text` clears it and the chips come back.
pub fn set_footer_context(view: LauncherView, text: &str) {
    FOOTER_CONTEXTS.with(|contexts| contexts.borrow_mut().set(view, text));
    FOOTER_LABEL.with(|slot| {
        if let Some((label, current)) = slot.borrow().as_ref()
            && *current == view
        {
            apply_footer_context(label, view);
        }
    });
}

/// Called by the launcher when the view changes: shows that view's context.
pub(crate) fn show_footer_context_for(label: &gtk::Label, view: LauncherView) {
    FOOTER_LABEL.with(|slot| *slot.borrow_mut() = Some((label.clone(), view)));
    apply_footer_context(label, view);
}

fn apply_footer_context(label: &gtk::Label, view: LauncherView) {
    let text =
        FOOTER_CONTEXTS.with(|contexts| contexts.borrow().text_for(view).map(str::to_string));
    label.set_text(text.as_deref().unwrap_or_default());
    label.set_visible(text.is_some());
}

type ViewCallback = Box<dyn Fn(LauncherView)>;

type SavedFocus = Option<gtk::glib::WeakRef<gtk::Widget>>;

#[derive(Clone)]
pub struct NavigationStack {
    /// Holds the page stack and, above it, the floating views' cards.
    overlay: gtk::Overlay,
    stack: Stack,
    /// Floating views (see [`LauncherView::floats`]) and their cards.
    floating: Rc<RefCell<Vec<(LauncherView, Widget)>>>,
    history: Rc<RefCell<Vec<LauncherView>>>,
    /// R2.3: focus of each history level, captured when a view is pushed over
    /// it, so Esc restores the view's focus instead of always jumping to the
    /// search entry.
    saved_focus: Rc<RefCell<Vec<SavedFocus>>>,
    callbacks: Rc<RefCell<Vec<ViewCallback>>>,
}

impl NavigationStack {
    pub fn new() -> Self {
        let stack = Stack::new();
        stack.set_vexpand(true);
        let overlay = gtk::Overlay::new();
        overlay.set_vexpand(true);
        overlay.set_child(Some(&stack));
        let navigation = Self {
            overlay,
            stack,
            floating: Rc::new(RefCell::new(Vec::new())),
            history: Rc::new(RefCell::new(vec![LauncherView::Root])),
            saved_focus: Rc::new(RefCell::new(vec![None])),
            callbacks: Rc::new(RefCell::new(Vec::new())),
        };
        // A click on the page under a floating card closes the card, like a
        // popover; the click does not reach the page.
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        let nav = navigation.clone();
        click.connect_pressed(move |gesture, _, _, _| {
            if nav.current().floats() {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                nav.pop();
            }
        });
        navigation.stack.add_controller(click);
        navigation
    }

    /// Append the pages to `parent`, keeping the stack itself private.
    pub fn attach_to(&self, parent: &impl IsA<gtk::Box>) {
        parent.as_ref().append(&self.overlay);
    }

    pub fn add_page(&self, view: LauncherView, child: &impl IsA<Widget>) {
        if view.floats() {
            let child = child.as_ref();
            child.set_visible(false);
            self.overlay.add_overlay(child);
            self.floating.borrow_mut().push((view, child.clone()));
        } else {
            self.stack.add_named(child, Some(view.name()));
        }
    }

    /// Show the current view: the stack keeps the nearest view that does not
    /// float, and a floating current view shows its card above it.
    fn show_current(&self) {
        let current = self.current();
        let base = self
            .history
            .borrow()
            .iter()
            .rev()
            .copied()
            .find(|view| !view.floats())
            .unwrap_or(LauncherView::Root);
        self.stack.set_visible_child_name(base.name());
        for (view, card) in self.floating.borrow().iter() {
            card.set_visible(*view == current);
        }
    }

    pub fn current(&self) -> LauncherView {
        self.history
            .borrow()
            .last()
            .copied()
            .unwrap_or(LauncherView::Root)
    }

    pub fn push(&self, view: LauncherView) {
        if self.current() != view {
            let focus = self
                .stack
                .root()
                .and_then(|root| gtk::prelude::RootExt::focus(&root))
                .map(|widget| widget.downgrade());
            if let Some(slot) = self.saved_focus.borrow_mut().last_mut() {
                *slot = focus;
            }
            self.history.borrow_mut().push(view);
            self.saved_focus.borrow_mut().push(None);
        }
        self.show_current();
        self.notify(view);
    }

    pub fn pop(&self) -> Option<LauncherView> {
        {
            let mut history = self.history.borrow_mut();
            if history.len() <= 1 {
                return None;
            }
            history.pop();
        }
        self.saved_focus.borrow_mut().pop();

        let current = self.current();
        self.show_current();
        self.notify(current);
        // R2.3: put focus back where it was in the view we return to. The
        // view-changed callback focuses the search entry when we reach Root.
        if current != LauncherView::Root {
            let restore = self
                .saved_focus
                .borrow_mut()
                .last_mut()
                .and_then(|slot| slot.take());
            if let Some(widget) = restore.and_then(|weak| weak.upgrade()) {
                widget.grab_focus();
            }
        } else if let Some(slot) = self.saved_focus.borrow_mut().last_mut() {
            *slot = None;
        }
        Some(current)
    }

    pub fn reset(&self) {
        *self.history.borrow_mut() = vec![LauncherView::Root];
        *self.saved_focus.borrow_mut() = vec![None];
        self.show_current();
        self.notify(LauncherView::Root);
    }

    /// Register a callback fired on every push/pop/reset with the new current view.
    pub fn connect_view_changed(&self, cb: impl Fn(LauncherView) + 'static) {
        self.callbacks.borrow_mut().push(Box::new(cb));
    }

    fn notify(&self, view: LauncherView) {
        let cbs = self.callbacks.borrow();
        for cb in cbs.iter() {
            cb(view);
        }
    }
}

impl Default for NavigationStack {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_status_is_kept_per_view_and_cleared_by_an_empty_text() {
        let mut statuses = HeaderStatuses::default();
        statuses.set(LauncherView::Notifications, "3 notifications");
        statuses.set(LauncherView::Network, "Connected");
        assert_eq!(
            statuses.text_for(LauncherView::Notifications),
            Some("3 notifications")
        );
        assert_eq!(statuses.text_for(LauncherView::Network), Some("Connected"));
        assert_eq!(statuses.text_for(LauncherView::Clipboard), None);
        statuses.set(LauncherView::Network, "  ");
        assert_eq!(statuses.text_for(LauncherView::Network), None);
        // Root's header is the search field: never a status there.
        statuses.set(LauncherView::Root, "x");
        assert_eq!(statuses.text_for(LauncherView::Root), None);
    }
}

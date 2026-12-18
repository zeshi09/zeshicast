use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{Stack, Widget};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

type ViewCallback = Box<dyn Fn(LauncherView)>;

type SavedFocus = Option<gtk::glib::WeakRef<gtk::Widget>>;

#[derive(Clone)]
pub struct NavigationStack {
    stack: Stack,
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
        Self {
            stack,
            history: Rc::new(RefCell::new(vec![LauncherView::Root])),
            saved_focus: Rc::new(RefCell::new(vec![None])),
            callbacks: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// Append the page stack to `parent`, keeping the stack itself private.
    pub fn attach_to(&self, parent: &impl IsA<gtk::Box>) {
        parent.as_ref().append(&self.stack);
    }

    pub fn add_page(&self, view: LauncherView, child: &impl IsA<Widget>) {
        self.stack.add_named(child, Some(view.name()));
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
        self.stack.set_visible_child_name(view.name());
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
        self.stack.set_visible_child_name(current.name());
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
        self.stack.set_visible_child_name(LauncherView::Root.name());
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

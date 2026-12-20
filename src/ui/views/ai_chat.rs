use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gtk::prelude::*;
use gtk::{Box as GtkBox, Button, Entry, Label, Orientation};

#[derive(Clone)]
pub struct AiChatView {
    pub root: GtkBox,
    pub input: Entry,
    pub output: Label,
    pub messages_box: GtkBox,
    pub ask: Button,
    pub stop: Button,
    pub status: Label,
    pub copy: Button,
    pub use_clipboard: Button,
    pub save: Button,
    pub clear: Button,
    /// Container the dynamic model buttons are filled into.
    pub model_list: GtkBox,
    /// Re-fetch the model list from Ollama.
    pub refresh_models: Button,
    pub history: Rc<RefCell<Vec<crate::services::local_ai::ChatMessage>>>,
    /// True while a reply is streaming (M-8): a second request would interleave
    /// two streams into the same labels and register a second stop handler.
    pub streaming: Rc<Cell<bool>>,
    /// Cancellation flag of the stream in flight, if any.
    pub cancel: Rc<RefCell<Option<Arc<AtomicBool>>>>,
    /// Shown instead of the (empty) message list before the first question.
    empty: GtkBox,
    answer_scroll: gtk::ScrolledWindow,
}

impl AiChatView {
    /// Swaps the empty state and the message list.
    pub fn set_empty(&self, empty: bool) {
        self.empty.set_visible(empty);
        self.answer_scroll.set_visible(!empty);
    }

    /// Copy, Save and Clear follow the answer: dead until there is one.
    pub fn sync_actions(&self) {
        let enabled = answer_actions_enabled(&self.output.text(), self.streaming.get());
        for button in [&self.copy, &self.save, &self.clear] {
            button.set_sensitive(enabled);
        }
    }
}

/// Whether Copy / Save / Clear have something to act on: an answer exists and
/// no reply is still streaming into it.
pub(crate) fn answer_actions_enabled(answer: &str, streaming: bool) -> bool {
    !streaming && !answer.trim().is_empty()
}

/// The text of the (hidden) answer label in an empty chat: nothing, so Copy
/// and Save can never pick up placeholder copy. The visible placeholder is
/// the empty state.
pub(crate) const EMPTY_CHAT: &str = "";

pub fn ai_chat_view() -> AiChatView {
    let root = GtkBox::new(Orientation::Vertical, 0);
    root.set_vexpand(true);

    // ── Model selector bar ───────────────────────────────────────────────────
    let model_bar = GtkBox::new(Orientation::Horizontal, 6);
    model_bar.add_css_class("ai-model-bar");

    let model_label = Label::new(Some("Model"));
    model_label.add_css_class("action-panel-label");
    model_label.set_valign(gtk::Align::Center);
    model_bar.append(&model_label);

    // Filled at runtime from the Ollama server (see populate_ai_models). A
    // long list scrolls sideways instead of running off the window's edge.
    let model_list = GtkBox::new(Orientation::Horizontal, 6);
    let model_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .child(&model_list)
        .build();
    model_bar.append(&model_scroll);

    let refresh_models = Button::from_icon_name("view-refresh-symbolic");
    refresh_models.add_css_class("ai-model-btn");
    refresh_models.set_valign(gtk::Align::Center);
    refresh_models.set_tooltip_text(Some("Refresh models"));
    crate::ui::a11y::name(&refresh_models, "Refresh models", None);
    model_bar.append(&refresh_models);

    root.append(&model_bar);

    // ── Empty state, until the first question ────────────────────────────────
    let empty = crate::ui::empty_state::empty_state(
        "dialog-information-symbolic",
        "Ask the selected model",
        "Answers from the selected Ollama model appear here",
    );
    root.append(&empty);

    // ── Messages scroll area ─────────────────────────────────────────────────
    let answer_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .build();
    answer_scroll.add_css_class("results-scroll");
    answer_scroll.set_visible(false);

    let messages_box = GtkBox::new(Orientation::Vertical, 8);
    messages_box.set_margin_start(crate::ui::EDGE);
    messages_box.set_margin_end(crate::ui::EDGE);
    messages_box.set_margin_top(10);
    messages_box.set_margin_bottom(10);

    let output = Label::new(Some(EMPTY_CHAT));
    // Holds the latest answer for Copy / Save; the bubbles are separate labels.
    output.set_visible(false);
    messages_box.append(&output);
    answer_scroll.set_child(Some(&messages_box));
    root.append(&answer_scroll);

    let status = Label::new(None);
    status.add_css_class("result-subtitle");
    status.set_xalign(0.0);
    status.set_margin_start(crate::ui::EDGE);
    status.set_visible(false);
    root.append(&status);

    // ── Input row ────────────────────────────────────────────────────────────
    let input_row = GtkBox::new(Orientation::Horizontal, 8);
    input_row.add_css_class("ai-input-row");
    input_row.set_valign(gtk::Align::Center);

    let input = Entry::builder()
        .placeholder_text("Ask the selected model")
        .hexpand(true)
        .build();
    input.add_css_class("search-entry");
    input.add_css_class("ai-input");
    input_row.append(&input);

    let ask = Button::from_icon_name("go-up-symbolic");
    ask.add_css_class("ai-send-btn");
    ask.set_tooltip_text(Some("Send prompt (Enter)"));
    crate::ui::a11y::name(&ask, "Send prompt", None);
    ask.set_valign(gtk::Align::Center);
    input_row.append(&ask);

    let streaming = Rc::new(Cell::new(false));
    let cancel: Rc<RefCell<Option<Arc<AtomicBool>>>> = Rc::new(RefCell::new(None));
    let stop = Button::from_icon_name("media-playback-stop-symbolic");
    stop.add_css_class("dashboard-button");
    stop.add_css_class("widget-btn");
    stop.set_tooltip_text(Some("Stop generation"));
    crate::ui::a11y::name(&stop, "Stop generation", None);
    stop.set_visible(false);
    // Connected once, at build time: the old code called `connect_clicked` on
    // every request, so the handlers piled up on the same button forever.
    {
        let cancel = Rc::clone(&cancel);
        stop.connect_clicked(move |_| {
            if let Some(flag) = cancel.borrow().as_ref() {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
    }
    input_row.append(&stop);

    let copy = Button::with_label("Copy");
    copy.add_css_class("action-bar-more");

    let use_clipboard = Button::with_label("Use clipboard");
    use_clipboard.add_css_class("action-bar-more");

    let save = Button::with_label("Save");
    save.add_css_class("action-bar-more");

    let clear = Button::with_label("Clear");
    clear.add_css_class("action-bar-more");

    // Secondary actions row (copy / clipboard / save / clear)
    let sec_row = GtkBox::new(Orientation::Horizontal, 4);
    sec_row.add_css_class("action-bar");
    let spacer = GtkBox::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    sec_row.append(&spacer);
    sec_row.append(&use_clipboard);
    sec_row.append(&copy);
    sec_row.append(&save);
    sec_row.append(&clear);

    root.append(&input_row);
    root.append(&sec_row);

    let history = Rc::new(RefCell::new(Vec::new()));

    // Nothing to act on yet.
    for button in [&copy, &save, &clear] {
        button.set_sensitive(false);
    }

    AiChatView {
        root,
        input,
        output,
        messages_box,
        ask,
        stop,
        status,
        copy,
        use_clipboard,
        save,
        clear,
        model_list,
        refresh_models,
        history,
        streaming,
        cancel,
        empty,
        answer_scroll,
    }
}

#[cfg(test)]
mod tests {
    use super::answer_actions_enabled;

    #[test]
    fn the_answer_buttons_wait_for_an_answer() {
        assert!(!answer_actions_enabled("", false), "nothing asked yet");
        assert!(!answer_actions_enabled("  \n", false), "blank is no answer");
        assert!(answer_actions_enabled("Use rsync.", false));
        assert!(
            !answer_actions_enabled("Use rs", true),
            "not while the reply is still streaming"
        );
    }
}

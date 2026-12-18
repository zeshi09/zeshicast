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
}

/// What an empty chat says: where answers come from, no greeting.
pub(crate) const EMPTY_CHAT: &str = "Answers from the selected Ollama model appear here";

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

    // ── Messages scroll area ─────────────────────────────────────────────────
    let answer_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .build();
    answer_scroll.add_css_class("results-scroll");

    let messages_box = GtkBox::new(Orientation::Vertical, 8);
    messages_box.set_margin_start(14);
    messages_box.set_margin_end(14);
    messages_box.set_margin_top(10);
    messages_box.set_margin_bottom(10);

    let output = Label::new(Some(EMPTY_CHAT));
    output.add_css_class("ai-message-assistant");
    output.set_wrap(true);
    output.set_xalign(0.0);
    output.set_yalign(0.0);
    output.set_selectable(true);
    messages_box.append(&output);
    answer_scroll.set_child(Some(&messages_box));
    root.append(&answer_scroll);

    let status = Label::new(None);
    status.add_css_class("result-subtitle");
    status.set_xalign(0.0);
    status.set_margin_start(14);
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
    input_row.append(&input);

    let ask = Button::with_label("↑");
    ask.add_css_class("ai-send-btn");
    ask.set_tooltip_text(Some("Send prompt (Enter)"));
    ask.set_valign(gtk::Align::Center);
    input_row.append(&ask);

    let streaming = Rc::new(Cell::new(false));
    let cancel: Rc<RefCell<Option<Arc<AtomicBool>>>> = Rc::new(RefCell::new(None));
    let stop = Button::with_label("■");
    stop.add_css_class("dashboard-button");
    stop.add_css_class("widget-btn");
    stop.set_tooltip_text(Some("Stop generation"));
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
    }
}

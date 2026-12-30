//! The AI chat view: asking, the model bar and the answer's buttons.

use super::*;

pub(crate) fn wire(ctx: &LauncherContext) {
    let launcher = &ctx.launcher;
    let ai_chat_view = &ctx.views.ai_chat_view;
    {
        let launcher = Rc::clone(launcher);
        let ai_chat_view = ai_chat_view.clone();
        ai_chat_view.input.clone().connect_activate(move |_| {
            ask_ai_from_view(&launcher, &ai_chat_view);
        });
    }

    {
        let launcher = Rc::clone(launcher);
        let ai_chat_view = ai_chat_view.clone();
        ai_chat_view.ask.clone().connect_clicked(move |_| {
            ask_ai_from_view(&launcher, &ai_chat_view);
        });
    }

    // Fetch the installed Ollama models into the selector bar, and re-fetch on
    // demand via the refresh button.
    populate_ai_models(launcher, ai_chat_view);
    {
        let launcher = Rc::clone(launcher);
        let ai_chat_view = ai_chat_view.clone();
        ai_chat_view
            .refresh_models
            .clone()
            .connect_clicked(move |_| {
                populate_ai_models(&launcher, &ai_chat_view);
            });
    }

    {
        let ai_chat_view = ai_chat_view.clone();
        ai_chat_view.copy.clone().connect_clicked(move |_| {
            let answer = ai_chat_view.output.text();
            if !answer.is_empty() {
                crate::action::copy_text(answer.as_str());
            }
        });
    }

    wire_context_and_history(launcher, ai_chat_view);
}

/// "Use clipboard", "Save as snippet" and "Clear".
fn wire_context_and_history(
    launcher: &Rc<RefCell<Zeshicast>>,
    ai_chat_view: &crate::ui::AiChatView,
) {
    {
        let launcher = Rc::clone(launcher);
        let ai_chat_view = ai_chat_view.clone();
        ai_chat_view
            .use_clipboard
            .clone()
            .connect_clicked(move |_| {
                if let Some(item) = launcher.borrow().list_clipboard_history().first() {
                    ai_chat_view.input.set_text(&format!(
                        "Use this clipboard content as context:\n{}\n\nQuestion: ",
                        item.value
                    ));
                    ai_chat_view.input.grab_focus();
                }
            });
    }

    {
        let launcher = Rc::clone(launcher);
        let ai_chat_view = ai_chat_view.clone();
        ai_chat_view.save.clone().connect_clicked(move |_| {
            let prompt = ai_chat_view.input.text();
            let answer = ai_chat_view.output.text();
            if answer.is_empty() {
                return;
            }
            let name = ai_snippet_name(prompt.as_str());
            if let Err(error) = launcher.borrow_mut().add_snippet(&name, answer.as_str()) {
                ai_chat_view
                    .output
                    .set_text(&format!("Could not save the snippet: {error}"));
            }
        });
    }

    {
        let ai_chat_view = ai_chat_view.clone();
        ai_chat_view.clear.clone().connect_clicked(move |_| {
            ai_chat_view.history.borrow_mut().clear();
            while let Some(child) = ai_chat_view.messages_box.first_child() {
                ai_chat_view.messages_box.remove(&child);
            }
            ai_chat_view
                .output
                .set_text(crate::ui::views::ai_chat::EMPTY_CHAT);
            ai_chat_view.messages_box.append(&ai_chat_view.output);
            ai_chat_view.input.set_text("");
            ai_chat_view.status.set_visible(false);
            ai_chat_view.set_empty(true);
            ai_chat_view.sync_actions();
            ai_chat_view.input.grab_focus();
        });
    }
}

//! The quick-AI task and its prompt. Here, not in `search`, because running
//! the action needs them and `search` already depends on `action`.

use super::HttpRequest;

/// Longest selection sent; a longer one is cut (a model would truncate it
/// anyway, and a stray select-all should not upload a whole document).
pub(crate) const MAX_SELECTION_CHARS: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickAiTask {
    Fix,
    Translate(String),
    Summarize,
}

impl QuickAiTask {
    pub(crate) fn title(&self) -> String {
        match self {
            Self::Fix => "AI: Fix selected text".to_string(),
            Self::Translate(language) => format!("AI: Translate selection to {language}"),
            Self::Summarize => "AI: Summarize selected text".to_string(),
        }
    }

    pub(crate) fn keywords(&self) -> &'static str {
        match self {
            Self::Fix => "fix correct spelling grammar typo rewrite selection",
            Self::Translate(_) => "translate translation selection",
            Self::Summarize => "summarize summary tldr shorten selection",
        }
    }

    /// The prompt for `selection`, cut to [`MAX_SELECTION_CHARS`].
    pub(crate) fn prompt(&self, selection: &str) -> String {
        let text: String = selection.chars().take(MAX_SELECTION_CHARS).collect();
        let instruction = match self {
            Self::Fix => "Fix the spelling, grammar and punctuation of the text below. Keep its \
                          language, meaning, tone and line breaks. Reply with the corrected text \
                          only, without quotes or comments."
                .to_string(),
            Self::Translate(language) => format!(
                "Translate the text below into {language}. Keep its meaning, tone and line \
                 breaks. Reply with the translation only, without quotes or comments."
            ),
            Self::Summarize => "Summarize the text below in a few sentences, in the same \
                                language. Reply with the summary only."
                .to_string(),
        };
        format!("{instruction}\n\n{text}")
    }
}

/// `template` with `prompt` as its query.
pub(crate) fn with_prompt(template: &HttpRequest, prompt: String) -> HttpRequest {
    let mut request = template.clone();
    match &mut request {
        HttpRequest::AiChat { query, .. } | HttpRequest::LocalAiGenerate { query, .. } => {
            *query = prompt;
        }
        HttpRequest::Translate { text, .. } => *text = prompt,
    }
    request
}

//! Where an action reports back to the person, without knowing the UI.
//!
//! `action` used to call the toast/OSD functions directly, which made it
//! import `ui` while `ui` imports everything above it. The UI registers one
//! sink at startup instead; with none registered (CLI, tests) the feedback is
//! dropped, which is what the non-GUI build always did.
//!
//! The dispatcher is `Send + Sync` and lives in a `OnceLock`, so any thread
//! (extension workers included) can report. Getting onto the GTK main thread
//! is the registered sink's job; this side stays GTK-free.

use std::sync::OnceLock;

/// What the action wants shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feedback<'a> {
    /// An error toast.
    ErrorToast(&'a str),
    /// A notification-style OSD from Zeshicast itself (only the GUI raises it).
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    Notice { summary: &'a str, body: &'a str },
}

type Sink = Box<dyn Fn(Feedback<'_>) + Send + Sync>;

static SINK: OnceLock<Sink> = OnceLock::new();

/// Register where feedback goes, for the whole process. The first call wins;
/// only the GUI registers one. The sink may run on any thread.
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn set_feedback_sink(sink: impl Fn(Feedback<'_>) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(sink));
}

/// Deliver `feedback` to the registered sink; a no-op without one.
pub(crate) fn emit(feedback: Feedback<'_>) {
    if let Some(sink) = SINK.get() {
        sink(feedback);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

    #[test]
    fn a_sink_receives_feedback_emitted_from_another_thread() {
        // One process-wide sink: this is the only test that registers it.
        set_feedback_sink(|feedback| {
            SEEN.lock().unwrap().push(match feedback {
                Feedback::ErrorToast(message) => format!("error:{message}"),
                Feedback::Notice { summary, body } => format!("notice:{summary}|{body}"),
            });
        });
        std::thread::spawn(|| {
            emit(Feedback::ErrorToast("from a worker"));
            emit(Feedback::Notice {
                summary: "Quick AI",
                body: "done",
            });
        })
        .join()
        .unwrap();
        let seen = SEEN.lock().unwrap();
        assert!(seen.contains(&"error:from a worker".to_string()));
        assert!(seen.contains(&"notice:Quick AI|done".to_string()));
    }
}

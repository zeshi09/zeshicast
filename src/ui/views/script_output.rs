use gtk::prelude::*;
use gtk::{Box as GtkBox, Label};
use std::cell::RefCell;
use std::rc::Rc;

/// Pure state of the script result view. Kept separate from the widgets so the
/// run token and the failure rendering can be tested without a display (R3.5).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ScriptOutputState {
    run: u64,
    title: String,
    status: String,
    body: String,
    failed: bool,
}

impl ScriptOutputState {
    /// Claim the view for a new run and return its token.
    pub(crate) fn begin(&mut self, script_title: &str) -> u64 {
        self.run = self.run.wrapping_add(1);
        self.title = format!("Script: {script_title}");
        self.status = "Running…".to_string();
        self.body.clear();
        self.failed = false;
        self.run
    }

    pub(crate) fn owns(&self, token: u64) -> bool {
        self.run == token
    }

    /// The stdout of a successful run. A stale token changes nothing.
    pub(crate) fn finish(&mut self, token: u64, script_title: &str, stdout: &str) -> bool {
        if !self.owns(token) {
            return false;
        }
        self.title = format!("Script: {script_title}");
        self.status.clear();
        self.failed = false;
        self.body = stdout.trim().to_string();
        true
    }

    /// A non-zero exit code, stderr, a timeout or a spawn error is shown with
    /// the code and stderr instead of closing the view silently. A stale token
    /// changes nothing.
    pub(crate) fn fail(
        &mut self,
        token: u64,
        script_title: &str,
        exit_code: Option<i32>,
        timed_out: bool,
        stderr: &str,
        stdout: &str,
    ) -> bool {
        if !self.owns(token) {
            return false;
        }
        self.title = format!("Script: {script_title}");
        self.status = if timed_out {
            "Timed out".to_string()
        } else {
            match exit_code {
                Some(code) => format!("Exited with code {code}"),
                None => "Could not run the script".to_string(),
            }
        };
        self.failed = true;
        let mut body = String::new();
        let stderr = stderr.trim();
        if !stderr.is_empty() {
            body.push_str(stderr);
        }
        let stdout = stdout.trim();
        if !stdout.is_empty() {
            if !body.is_empty() {
                body.push('\n');
            }
            body.push_str(stdout);
        }
        self.body = body;
        true
    }

    fn title(&self) -> &str {
        &self.title
    }

    fn status(&self) -> &str {
        &self.status
    }

    fn body(&self) -> &str {
        &self.body
    }

    fn failed(&self) -> bool {
        self.failed
    }

    /// A run that finished cleanly and printed nothing: an empty state rather
    /// than a blank pane.
    fn shows_empty_state(&self) -> bool {
        self.run > 0 && !self.failed && self.status.is_empty() && self.body.is_empty()
    }
}

#[derive(Clone)]
pub struct ScriptOutputView {
    pub root: GtkBox,
    pub title: gtk::Label,
    pub status: gtk::Label,
    pub output: gtk::Label,
    scroll: gtk::ScrolledWindow,
    empty: GtkBox,
    state: Rc<RefCell<ScriptOutputState>>,
}

pub fn script_output_view() -> ScriptOutputView {
    // 14px gutter like every other view.
    let root = super::panel_root(10, 14);
    root.set_vexpand(true);

    let title = super::panel_title("Script output");
    root.append(&title);

    let status = Label::new(None);
    status.add_css_class("result-subtitle");
    status.set_xalign(0.0);
    status.set_wrap(true);
    status.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    root.append(&status);

    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .build();
    scroll.add_css_class("results-scroll");
    let output = Label::new(None);
    output.add_css_class("result-subtitle");
    output.set_wrap(true);
    output.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    output.set_xalign(0.0);
    output.set_yalign(0.0);
    output.set_selectable(true);
    output.set_margin_top(6);
    output.set_margin_start(4);
    scroll.set_child(Some(&output));
    root.append(&scroll);

    let empty = crate::ui::empty_state::empty_state(
        "text-x-generic-symbolic",
        "No output",
        "The script finished without printing anything.",
    );
    empty.set_visible(false);
    root.append(&empty);

    ScriptOutputView {
        root,
        title,
        status,
        output,
        scroll,
        empty,
        state: Rc::new(RefCell::new(ScriptOutputState::default())),
    }
}

fn render(view: &ScriptOutputView) {
    let state = view.state.borrow();
    view.title.set_text(state.title());
    view.status.set_text(state.status());
    view.output.set_text(state.body());
    let empty = state.shows_empty_state();
    view.empty.set_visible(empty);
    view.scroll.set_visible(!empty);
    if state.failed() {
        view.status.add_css_class("script-failed");
    } else {
        view.status.remove_css_class("script-failed");
    }
}

/// Claim the view for a new run and return its token. The view shows
/// "Running…" until that run's result arrives.
pub fn begin_script_output(view: &ScriptOutputView, script_title: &str) -> u64 {
    let token = view.state.borrow_mut().begin(script_title);
    render(view);
    token
}

/// Whether `token` still owns the view (another run has not started since).
pub fn script_output_run_is(view: &ScriptOutputView, token: u64) -> bool {
    view.state.borrow().owns(token)
}

/// The stdout of a successful run. Ignored when another run owns the view.
pub fn finish_script_output(
    view: &ScriptOutputView,
    token: u64,
    script_title: &str,
    stdout: &str,
) -> bool {
    let applied = view.state.borrow_mut().finish(token, script_title, stdout);
    if applied {
        render(view);
    }
    applied
}

/// R3.5: a non-zero exit code, stderr, a timeout or a spawn error must be
/// shown with the code and stderr instead of closing the view silently.
pub fn fail_script_output(
    view: &ScriptOutputView,
    token: u64,
    script_title: &str,
    exit_code: Option<i32>,
    timed_out: bool,
    stderr: &str,
    stdout: &str,
) -> bool {
    let applied =
        view.state
            .borrow_mut()
            .fail(token, script_title, exit_code, timed_out, stderr, stdout);
    if applied {
        render(view);
    }
    applied
}

#[cfg(test)]
mod tests {
    use super::ScriptOutputState;

    #[test]
    fn a_result_from_an_earlier_run_does_not_replace_the_current_one() {
        let mut state = ScriptOutputState::default();
        let first = state.begin("First");
        let second = state.begin("Second");
        assert_ne!(first, second);

        assert!(!state.finish(first, "First", "old output"));
        assert!(!state.fail(first, "First", Some(1), false, "old error", ""));

        assert!(state.finish(second, "Second", "new output"));
        assert_eq!(state.title(), "Script: Second");
        assert_eq!(state.status(), "");
        assert_eq!(state.body(), "new output");
        assert!(!state.failed());
    }

    #[test]
    fn a_clean_run_without_output_shows_the_empty_state() {
        let mut state = ScriptOutputState::default();
        assert!(!state.shows_empty_state(), "nothing has run yet");
        let token = state.begin("Quiet");
        assert!(!state.shows_empty_state(), "still running");
        assert!(state.finish(token, "Quiet", "  \n"));
        assert!(state.shows_empty_state());
        let token = state.begin("Loud");
        assert!(state.finish(token, "Loud", "hi"));
        assert!(!state.shows_empty_state());
        let token = state.begin("Broken");
        assert!(state.fail(token, "Broken", Some(1), false, "", ""));
        assert!(!state.shows_empty_state(), "a failure explains itself");
    }

    #[test]
    fn a_failed_run_shows_the_exit_code_and_stderr() {
        let mut state = ScriptOutputState::default();
        let token = state.begin("Backup");
        assert!(state.fail(token, "Backup", Some(2), false, "disk full", "partial"));

        assert_eq!(state.title(), "Script: Backup");
        assert_eq!(state.status(), "Exited with code 2");
        assert!(state.failed());
        assert_eq!(state.body(), "disk full\npartial");

        let mut timeout_state = ScriptOutputState::default();
        let token = timeout_state.begin("Slow");
        assert!(timeout_state.fail(token, "Slow", None, true, "", ""));
        assert_eq!(timeout_state.status(), "Timed out");
        assert!(timeout_state.failed());
    }
}

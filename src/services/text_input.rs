pub fn is_wtype_available() -> bool {
    crate::process::command_exists("wtype")
}

/// `sh` script that waits for the palette to hide and the compositor to hand
/// keyboard focus back to the previous window, then becomes `wtype` with the
/// positional arguments. The arguments are never spliced into the script.
///
/// The script passes no `--` of its own: the paste sends wtype flags
/// (`-M ctrl v -m ctrl`), which a `--` before them turned into typed text.
/// Typed text brings its own `--` ([`type_text_args`]).
const WTYPE_AFTER_REFOCUS: &str = "sleep 0.2; exec wtype \"$@\"";

/// wtype's arguments to press Ctrl+V.
const PASTE_ARGS: [&str; 5] = ["-M", "ctrl", "v", "-m", "ctrl"];

/// wtype's arguments to type `text`: `--` ends wtype's option parsing, so a
/// text starting with `-` (a bullet, "--flag") reaches the compositor as
/// text, not as a wtype flag (R1.5).
fn type_text_args(text: &str) -> [&str; 2] {
    ["--", text]
}

/// `sh` argv that runs `wtype args…` after the refocus delay.
fn wtype_after_refocus_argv<'a>(args: &[&'a str]) -> Vec<&'a str> {
    // `$0` is "sh"; everything after it becomes `"$@"`.
    let mut argv = vec!["-c", WTYPE_AFTER_REFOCUS, "sh"];
    argv.extend_from_slice(args);
    argv
}

/// Run `wtype args…` once focus has returned to the previous window.
///
/// The delay lives in the child process, not in a sleeping thread here:
/// without a daemon the palette's process exits right after hiding, and a
/// thread would die with it before typing anything. The child is still
/// spawned through `crate::process` (N-15) and reaped while we live (M-9).
fn wtype_after_refocus(args: &[&str]) -> bool {
    match crate::process::spawn_detached_program("sh", &wtype_after_refocus_argv(args)) {
        Ok(_) => true,
        Err(error) => {
            log::warn!("could not start wtype: {error}");
            false
        }
    }
}

/// Send Ctrl+V to the focused window once focus has returned to it (Q1.3).
///
/// The caller puts the value on the clipboard first (synchronously, through
/// the `ExecutionRequest::Copy` path), so the paste reads the new content.
pub fn paste_via_wtype() -> bool {
    wtype_after_refocus(&PASTE_ARGS)
}

pub fn type_text_via_wtype(text: &str) -> bool {
    wtype_after_refocus(&type_text_args(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_stays_a_positional_argument() {
        let hostile = "$(touch /tmp/pwned); `id` \"quoted\"";
        let argv = wtype_after_refocus_argv(&[hostile]);

        assert_eq!(argv, vec!["-c", WTYPE_AFTER_REFOCUS, "sh", hostile]);
        assert!(!WTYPE_AFTER_REFOCUS.contains(hostile));
    }

    #[test]
    fn the_delayed_script_hands_its_arguments_to_wtype_verbatim() {
        // Run the script with `printf` standing in for wtype: every argument
        // must arrive unchanged, metacharacters included, and nothing else.
        let script = WTYPE_AFTER_REFOCUS
            .replace("sleep 0.2; ", "")
            .replace("exec wtype", "printf '%s\\n'");
        let hostile = "$(echo pwned) `id` ; rm -rf ~ \"q\"";
        let output = std::process::Command::new("sh")
            .args(["-c", &script, "sh", "-M", "ctrl", hostile])
            .output()
            .expect("sh runs");

        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            format!("-M\nctrl\n{hostile}\n")
        );
    }

    #[test]
    fn typed_text_gets_an_option_terminator() {
        // R1.5: without `--`, typing "- bullet" makes wtype treat it as a flag.
        let argv = wtype_after_refocus_argv(&type_text_args("- bullet"));
        assert_eq!(
            argv,
            vec!["-c", WTYPE_AFTER_REFOCUS, "sh", "--", "- bullet"]
        );
    }

    #[test]
    fn the_paste_reaches_wtype_as_flags() {
        // A `--` before `-M ctrl v` made wtype type the flags as text.
        assert!(!WTYPE_AFTER_REFOCUS.contains("--"), "{WTYPE_AFTER_REFOCUS}");
        assert_eq!(PASTE_ARGS[0], "-M");
        let argv = wtype_after_refocus_argv(&PASTE_ARGS);
        assert_eq!(&argv[3..], &PASTE_ARGS);
    }
}

use std::env;
use std::path::Path;

pub const SUPPORTED_TERMINALS: &[&str] = &[
    "ghostty",
    "foot",
    "kitty",
    "alacritty",
    "wezterm",
    "gnome-terminal",
    "kgx",
    "ptyxis",
    "konsole",
    "xterm",
];

/// Detect the default or best available terminal emulator.
pub fn detect_terminal(preferred: Option<&str>) -> Option<String> {
    detect_terminal_with(preferred, env::var("TERMINAL").ok().as_deref(), |binary| {
        which(binary).is_some()
    })
}

/// [`detect_terminal`] with the environment and the PATH lookup injected.
pub fn detect_terminal_with(
    preferred: Option<&str>,
    env_terminal: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    for candidate in [preferred, env_terminal].into_iter().flatten() {
        if !candidate.trim().is_empty() && exists(candidate) {
            return Some(candidate.to_string());
        }
    }
    SUPPORTED_TERMINALS
        .iter()
        .find(|term| exists(term))
        .map(|term| (*term).to_string())
}

/// Helper to check if a binary exists in $PATH.
pub fn which(binary: &str) -> Option<String> {
    if binary.contains('/') {
        let path = Path::new(binary);
        if path.is_file() {
            return Some(binary.to_string());
        }
        return None;
    }

    if let Ok(path_var) = env::var("PATH") {
        for dir in env::split_paths(&path_var) {
            let full_path = dir.join(binary);
            if full_path.is_file() {
                return Some(full_path.to_string_lossy().to_string());
            }
        }
    }
    None
}

/// Runs its positional arguments, then waits for Enter so the window stays
/// open on terminals without a hold flag.
const HOLD_SCRIPT: &str = r#""$@"; s=$?; printf "\n[exit %s — press Enter]" "$s"; read -r _"#;

/// Builds the terminal argv that runs `program args…` directly.
///
/// A pure builder: it returns `(terminal, args)` and knows nothing about how the
/// caller wraps or executes it. The program and its arguments are appended as
/// separate argv elements after the terminal's own "run this" flag, so a path
/// with a space or an argument like `x;reboot.sh` stays exactly one argument and
/// no shell sees it. Each terminal has its own template for that flag. `hold`
/// keeps the window open after the program exits, for the terminals that have a
/// flag for it; the others get a positional `sh -c` wrapper that waits for
/// Enter (the program stays a separate argv element, `"$@"` expands it
/// verbatim).
pub fn terminal_argv(
    terminal: &str,
    program: &str,
    args: &[String],
    hold: bool,
) -> (String, Vec<String>) {
    let term_name = Path::new(terminal)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| terminal.to_string());

    let mut out: Vec<String> = Vec::new();
    let mut native_hold = true;
    let mut flag = |value: &str| out.push(value.to_string());
    match term_name.as_str() {
        "ghostty" => {
            if hold {
                flag("--wait-after-command=true");
            }
            flag("-e");
        }
        "foot" | "footclient" | "alacritty" | "konsole" => {
            if hold {
                flag("--hold");
            }
            flag("-e");
        }
        "xterm" => {
            if hold {
                flag("-hold");
            }
            flag("-e");
        }
        "kitty" => {
            if hold {
                flag("--hold");
            }
            flag("--");
        }
        "wezterm" => {
            native_hold = false;
            flag("start");
            flag("--");
        }
        // These take the command after a bare `--`.
        "gnome-terminal" | "kgx" | "ptyxis" => {
            native_hold = false;
            flag("--");
        }
        _ => {
            native_hold = false;
            flag("-e");
        }
    }

    if hold && !native_hold {
        out.extend(["sh", "-c", HOLD_SCRIPT, "zeshicast-hold"].map(String::from));
    }

    out.push(program.to_string());
    out.extend(args.iter().cloned());
    (terminal.to_string(), out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn each_terminal_gets_its_own_template() {
        let a = v(&["x"]);
        let cases: &[(&str, &[&str])] = &[
            ("foot", &["-e", "p", "x"]),
            ("alacritty", &["-e", "p", "x"]),
            ("konsole", &["-e", "p", "x"]),
            ("xterm", &["-e", "p", "x"]),
            ("ghostty", &["-e", "p", "x"]),
            ("kitty", &["--", "p", "x"]),
            ("wezterm", &["start", "--", "p", "x"]),
            ("gnome-terminal", &["--", "p", "x"]),
            ("kgx", &["--", "p", "x"]),
            ("ptyxis", &["--", "p", "x"]),
            ("unknown-term", &["-e", "p", "x"]),
        ];
        for (term, expected) in cases {
            let (bin, args) = terminal_argv(term, "p", &a, false);
            assert_eq!(&bin, term);
            assert_eq!(args, v(expected), "{term}");
        }
    }

    #[test]
    fn terminals_without_a_hold_flag_get_the_positional_wrapper() {
        let a = v(&["x;reboot.sh", "a b"]);
        let wrapped = |lead: &[&str]| {
            let mut e = v(lead);
            e.extend(v(&["sh", "-c", HOLD_SCRIPT, "zeshicast-hold", "/my dir/p"]));
            e.extend(a.clone());
            e
        };
        for (term, lead) in [
            ("wezterm", &["start", "--"][..]),
            ("gnome-terminal", &["--"]),
            ("kgx", &["--"]),
            ("ptyxis", &["--"]),
            ("mystery-term", &["-e"]),
        ] {
            let (_, args) = terminal_argv(term, "/my dir/p", &a, true);
            assert_eq!(args, wrapped(lead), "{term}");
            // Without hold the program is passed straight through.
            let (_, plain) = terminal_argv(term, "p", &a, false);
            assert_eq!(plain[plain.len() - 3], "p", "{term}");
        }
        // Terminals with a native flag are not wrapped.
        assert!(
            !terminal_argv("foot", "p", &a, true)
                .1
                .contains(&"sh".to_string())
        );
    }

    #[test]
    fn a_path_resolved_terminal_uses_its_basename_template() {
        let (bin, args) = terminal_argv("/usr/bin/kitty", "htop", &[], false);
        assert_eq!(bin, "/usr/bin/kitty");
        assert_eq!(args, v(&["--", "htop"]));
    }

    #[test]
    fn hold_flags_precede_the_program() {
        assert_eq!(
            terminal_argv("foot", "htop", &[], true).1,
            v(&["--hold", "-e", "htop"])
        );
        assert_eq!(
            terminal_argv("ghostty", "htop", &[], true).1,
            v(&["--wait-after-command=true", "-e", "htop"])
        );
        assert_eq!(
            terminal_argv("xterm", "htop", &[], true).1,
            v(&["-hold", "-e", "htop"])
        );
    }

    #[test]
    fn awkward_arguments_stay_single_argv_elements() {
        let (_, args) = terminal_argv(
            "foot",
            "/home/me/my tools/run it",
            &v(&["x;reboot.sh", "a b"]),
            false,
        );
        assert_eq!(
            args,
            v(&["-e", "/home/me/my tools/run it", "x;reboot.sh", "a b"])
        );

        let (_, args) = terminal_argv("foot", "sh", &v(&["-c", "a; b"]), false);
        assert_eq!(args, v(&["-e", "sh", "-c", "a; b"]));
    }

    #[test]
    fn detection_prefers_preference_then_env_then_known_terminals() {
        let only = |names: &'static [&'static str]| move |b: &str| names.contains(&b);
        assert_eq!(
            detect_terminal_with(Some("kitty"), Some("foot"), only(&["kitty", "foot"])),
            Some("kitty".to_string())
        );
        assert_eq!(
            detect_terminal_with(Some("missing"), Some("foot"), only(&["kitty", "foot"])),
            Some("foot".to_string())
        );
        assert_eq!(
            detect_terminal_with(None, None, only(&["xterm", "kitty"])),
            Some("kitty".to_string())
        );
        assert_eq!(detect_terminal_with(None, None, only(&[])), None);
    }

    #[test]
    fn which_finds_sh() {
        assert!(which("sh").is_some());
    }
}

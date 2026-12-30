//! The environment of the programs the launcher starts (P1-2). Every place
//! that builds a `Command` for one calls [`scrub`].
//!
//! The launcher's own settings must not leak into them: the `GSK_RENDERER` it
//! picks for itself would put every GTK app on software rendering, and the Nix
//! wrapper's `XDG_DATA_DIRS` and friends belong to this build only. The wrapper
//! (flake.nix) saves what each variable was before it changed it as
//! `ZESHICAST_ORIG_<NAME>`: `+value`, or `-` for a variable that was unset.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

const ORIG_PREFIX: &[u8] = b"ZESHICAST_ORIG_";

/// Whether `GSK_RENDERER` is our own choice rather than the user's.
static OWN_RENDERER: AtomicBool = AtomicBool::new(false);

/// Pick the launcher's own GSK renderer and keep it away from child programs.
/// Call only when the user has not set `GSK_RENDERER`.
///
/// # Safety
///
/// Changes the process environment: call before any thread is started.
pub unsafe fn set_own_renderer(renderer: &str) {
    // SAFETY: the caller's contract.
    unsafe { std::env::set_var("GSK_RENDERER", renderer) };
    OWN_RENDERER.store(true, Ordering::Relaxed);
}

/// Undo the launcher's own variables for `command`.
pub(crate) fn scrub(command: &mut Command) {
    let own_renderer = OWN_RENDERER.load(Ordering::Relaxed);
    apply(command, changes(std::env::vars_os(), own_renderer));
}

/// Variables a child gets differently from us: `None` removes one.
type Changes = Vec<(OsString, Option<OsString>)>;

fn changes(vars: impl Iterator<Item = (OsString, OsString)>, own_renderer: bool) -> Changes {
    let vars: std::collections::HashMap<OsString, OsString> = vars.collect();
    let mut changes = Changes::new();
    if own_renderer {
        changes.push(("GSK_RENDERER".into(), None));
    }
    for (key, saved) in &vars {
        let Some(name) = key.as_bytes().strip_prefix(ORIG_PREFIX) else {
            continue;
        };
        let name = OsStr::from_bytes(name).to_os_string();
        changes.push((key.clone(), None));
        let original = saved
            .as_bytes()
            .strip_prefix(b"+")
            .map(|value| OsString::from_vec(value.to_vec()));
        let value = match vars.get(&name) {
            // The wrapper's tools (wl-copy, wtype) stay reachable, behind the
            // user's own: shell lines and scripts may rely on them.
            Some(current) if name == "PATH" => Some(path_with_fallbacks(original, current)),
            _ => original,
        };
        changes.push((name, value));
    }
    changes
}

/// `original`, followed by the entries of `current` it does not have.
fn path_with_fallbacks(original: Option<OsString>, current: &OsStr) -> OsString {
    let mut entries: Vec<&[u8]> = Vec::new();
    if let Some(original) = &original {
        entries.extend(original.as_bytes().split(|byte| *byte == b':'));
    }
    let added: Vec<&[u8]> = current
        .as_bytes()
        .split(|byte| *byte == b':')
        .filter(|entry| !entries.contains(entry))
        .collect();
    entries.extend(added);
    OsString::from_vec(entries.join(&b':'))
}

/// A variable the command sets or removes itself (a command's own `env`) wins.
fn apply(command: &mut Command, changes: Changes) {
    let explicit: Vec<OsString> = command
        .get_envs()
        .map(|(name, _)| name.to_os_string())
        .collect();
    for (name, value) in changes {
        if explicit.contains(&name) {
            continue;
        }
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(list: &[(&str, &str)]) -> impl Iterator<Item = (OsString, OsString)> {
        list.iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn child_value(command: &Command, name: &str) -> Option<Option<String>> {
        command
            .get_envs()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
    }

    #[test]
    fn only_our_own_renderer_is_withheld() {
        let inherited = [("GSK_RENDERER", "cairo")];
        let mut ours = Command::new("true");
        apply(&mut ours, changes(vars(&inherited), true));
        assert_eq!(child_value(&ours, "GSK_RENDERER"), Some(None));

        let mut users = Command::new("true");
        apply(&mut users, changes(vars(&inherited), false));
        assert_eq!(child_value(&users, "GSK_RENDERER"), None, "inherited");
    }

    #[test]
    fn wrapper_variables_return_to_what_they_were() {
        let mut command = Command::new("true");
        apply(
            &mut command,
            changes(
                vars(&[
                    ("XDG_DATA_DIRS", "/nix/store/gtk/share:/usr/share"),
                    ("ZESHICAST_ORIG_XDG_DATA_DIRS", "+/usr/share"),
                    ("GDK_PIXBUF_MODULE_FILE", "/nix/store/rsvg/loaders.cache"),
                    ("ZESHICAST_ORIG_GDK_PIXBUF_MODULE_FILE", "-"),
                    ("PATH", "/nix/store/wtype/bin:/usr/bin"),
                    ("ZESHICAST_ORIG_PATH", "+/usr/bin"),
                ]),
                false,
            ),
        );
        let value = |name| child_value(&command, name);
        assert_eq!(value("XDG_DATA_DIRS"), Some(Some("/usr/share".into())));
        assert_eq!(value("GDK_PIXBUF_MODULE_FILE"), Some(None), "was unset");
        assert_eq!(
            value("PATH"),
            Some(Some("/usr/bin:/nix/store/wtype/bin".into())),
            "the wrapper's tools stay reachable, last"
        );
        assert_eq!(value("ZESHICAST_ORIG_PATH"), Some(None));
        assert_eq!(value("ZESHICAST_ORIG_XDG_DATA_DIRS"), Some(None));
    }

    #[test]
    fn a_commands_own_variables_are_kept() {
        let mut command = Command::new("true");
        command.env("GSK_RENDERER", "gl");
        apply(&mut command, changes(vars(&[]), true));
        assert_eq!(
            child_value(&command, "GSK_RENDERER"),
            Some(Some("gl".into()))
        );
    }
}

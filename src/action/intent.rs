//! The capability gate shared by JSON-command output and extension results
//! (P1.5). It lives with [`Action`](super::Action) rather than under `search`
//! because the action layer also gates extension replies at run time, and a
//! search module owning it made `action` and `search` import each other.

use std::path::PathBuf;

#[cfg(any(feature = "gui", test))]
use super::ShellCommand;
use super::{ActionKind, ActionRisk, Capability};

/// The effect an extension-produced result wants to perform, before any
/// capability is consulted. Shared by JSON-command output and extension search
/// items so both pass through exactly one gate (P1.5).
// `ActionIntent` variants produced only by JSON-command output are compiled
// only where that producer exists (`gui` or tests); extension search results
// use the always-present subset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ActionIntent {
    OpenUrl(String),
    Copy(String),
    /// Run an item of the producing extension through that extension's own
    /// JSON-RPC `execute` method. The id names an item in that extension, so it
    /// is never a command line (P1.5c).
    ExtensionItem {
        binary: PathBuf,
        id: String,
    },
    #[cfg(any(feature = "gui", test))]
    OpenPath(String),
    #[cfg(any(feature = "gui", test))]
    Shell(String),
    #[cfg(any(feature = "gui", test))]
    None,
}

/// Result of the shared capability gate: a kind to build an action from, the
/// risk it must carry, and a denial reason when it is not allowed.
pub(crate) struct GatedAction {
    pub(crate) kind: ActionKind,
    pub(crate) risk: ActionRisk,
    pub(crate) denial: Option<String>,
}

impl GatedAction {
    fn allowed(kind: ActionKind, risk: ActionRisk) -> Self {
        Self {
            kind,
            risk,
            denial: None,
        }
    }

    fn blocked(reason: impl Into<String>) -> Self {
        Self {
            kind: ActionKind::None,
            risk: ActionRisk::Normal,
            denial: Some(reason.into()),
        }
    }
}

/// The single gate for results produced by commands and extensions. Anything
/// that can execute code (`Shell`, `ExtensionItem`) is downgraded to a confirmed
/// action; anything else is checked against the granted capabilities.
pub(crate) fn gate_action_intent(intent: ActionIntent, capabilities: &[Capability]) -> GatedAction {
    let allowed = |capability: Capability| has_capability(capabilities, capability);
    match intent {
        ActionIntent::OpenUrl(url) => match url_requirement(&url) {
            // A local path or `file://` URL opens the filesystem, so it is
            // gated like `open_path`: a plain `open_url`/`network` grant must
            // not reach a local file through the browser/`xdg-open` (C6).
            UrlRequirement::Path => {
                if allowed(Capability::OpenPath) {
                    GatedAction::allowed(ActionKind::OpenUrl(url), ActionRisk::Normal)
                } else {
                    GatedAction::blocked(
                        "Blocked: file:// URL requires permissions = [\"filesystem\"] or [\"open_path\"]",
                    )
                }
            }
            UrlRequirement::Network => {
                if allowed(Capability::OpenUrl) {
                    GatedAction::allowed(ActionKind::OpenUrl(url), ActionRisk::Normal)
                } else {
                    GatedAction::blocked(
                        "Blocked: JSON action requires permissions = [\"network\"] or [\"open_url\"]",
                    )
                }
            }
            UrlRequirement::Unsupported => {
                GatedAction::blocked("Blocked: open_url allows only http, https and mailto URLs")
            }
        },
        #[cfg(any(feature = "gui", test))]
        ActionIntent::OpenPath(path) => {
            if allowed(Capability::OpenPath) {
                GatedAction::allowed(
                    ActionKind::OpenPath(PathBuf::from(path)),
                    ActionRisk::Normal,
                )
            } else {
                GatedAction::blocked(
                    "Blocked: JSON action requires permissions = [\"filesystem\"] or [\"open_path\"]",
                )
            }
        }
        ActionIntent::Copy(text) => {
            if allowed(Capability::ClipboardWrite) {
                GatedAction::allowed(ActionKind::Copy(text), ActionRisk::Normal)
            } else {
                GatedAction::blocked(
                    "Blocked: JSON action requires permissions = [\"clipboard_write\"]",
                )
            }
        }
        #[cfg(any(feature = "gui", test))]
        ActionIntent::Shell(command) => {
            if allowed(Capability::Shell) {
                GatedAction::allowed(
                    ActionKind::Shell(ShellCommand::new(command)),
                    ActionRisk::Shell,
                )
            } else {
                GatedAction::blocked("Blocked: JSON action requires permissions = [\"shell\"]")
            }
        }
        ActionIntent::ExtensionItem { binary, id } => {
            if allowed(Capability::Shell) {
                GatedAction::allowed(ActionKind::ExtensionItem { binary, id }, ActionRisk::Shell)
            } else {
                GatedAction::blocked(
                    "Blocked: extension result requires capabilities = [\"shell\"]",
                )
            }
        }
        #[cfg(any(feature = "gui", test))]
        ActionIntent::None => GatedAction::allowed(ActionKind::None, ActionRisk::Normal),
    }
}

pub(crate) fn has_capability(capabilities: &[Capability], required: Capability) -> bool {
    capabilities.iter().any(|capability| {
        *capability == required
            || matches!(
                (*capability, required),
                (Capability::Network, Capability::OpenUrl)
                    | (Capability::Filesystem, Capability::OpenPath)
            )
    })
}

/// What an `open_url` value is allowed to open, and so which capability it
/// needs. Only the three web/mail schemes are network actions; a path or a
/// `file:` URL is a local read, and any other scheme is refused outright
/// rather than handed to `xdg-open` to interpret (C6, T#15).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UrlRequirement {
    /// `http`, `https`, `mailto`: needs `open_url` (or `network`).
    Network,
    /// `file:`, a bare path, or a Windows-style drive path: needs `open_path`.
    Path,
    /// Any other scheme (`foo:`, `javascript:`, `data:`, …): always denied.
    Unsupported,
}

/// Whether opening `url` reaches the filesystem (`file:` or a bare path), so
/// it needs `open_path` rather than `open_url`.
pub(crate) fn url_opens_a_path(url: &str) -> bool {
    url_requirement(url) == UrlRequirement::Path
}

fn url_requirement(value: &str) -> UrlRequirement {
    let trimmed = value.trim();
    let scheme = trimmed.split_once(':').and_then(|(scheme, _)| {
        let mut chars = scheme.chars();
        let first = chars.next()?;
        let valid = first.is_ascii_alphabetic()
            && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'));
        valid.then(|| scheme.to_ascii_lowercase())
    });
    match scheme.as_deref() {
        Some("http" | "https" | "mailto") => UrlRequirement::Network,
        // A single-letter "scheme" is a drive letter (`C:\\x`), i.e. a path.
        Some("file") => UrlRequirement::Path,
        Some(scheme) if scheme.len() == 1 => UrlRequirement::Path,
        Some(_) => UrlRequirement::Unsupported,
        // No scheme at all: a bare path such as `/home/u/x.desktop`.
        None => UrlRequirement::Path,
    }
}

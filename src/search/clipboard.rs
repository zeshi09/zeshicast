use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::action::{Action, ActionKind};
use crate::search::{MAX_RESULTS, fuzzy_score_lower};

pub(crate) const MAX_CLIPBOARD_TEXT_BYTES: usize = 20_000;

pub(crate) fn load_clipboard_history(path: &Path) -> Vec<String> {
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };

    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(decode_clipboard_line)
        .collect()
}

pub(crate) fn normalize_clipboard_text(text: &str) -> String {
    // Drop control characters, including the SOH sentinel that marks an image
    // entry: text pasted from outside must never be able to claim to be an
    // image reference (M-15). A forged `\x01zeshicast-image:…` therefore lands
    // in the history as plain text.
    let text = text.replace(['\0', '\u{1}'], "");
    if text.len() <= MAX_CLIPBOARD_TEXT_BYTES {
        return text.trim().to_string();
    }

    let mut truncated = String::new();
    for ch in text.chars() {
        if truncated.len() + ch.len_utf8() > MAX_CLIPBOARD_TEXT_BYTES {
            break;
        }
        truncated.push(ch);
    }
    truncated.trim().to_string()
}

pub(crate) fn clipboard_preview(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= 90 {
        collapsed
    } else {
        let mut preview = collapsed.chars().take(87).collect::<String>();
        preview.push_str("...");
        preview
    }
}

#[cfg(test)]
pub(crate) fn encode_clipboard_line(text: &str) -> String {
    let mut encoded = String::new();
    for ch in text.chars() {
        match ch {
            '\\' => encoded.push_str("\\\\"),
            '\n' => encoded.push_str("\\n"),
            '\r' => encoded.push_str("\\r"),
            '\t' => encoded.push_str("\\t"),
            _ => encoded.push(ch),
        }
    }
    encoded
}

pub(crate) fn decode_clipboard_line(line: &str) -> Option<String> {
    let mut decoded = String::new();
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            decoded.push(ch);
            continue;
        }

        match chars.next() {
            Some('\\') => decoded.push('\\'),
            Some('n') => decoded.push('\n'),
            Some('r') => decoded.push('\r'),
            Some('t') => decoded.push('\t'),
            Some(other) => {
                decoded.push('\\');
                decoded.push(other);
            }
            None => decoded.push('\\'),
        }
    }

    let normalized = normalize_clipboard_text(&decoded);
    (!normalized.is_empty()).then_some(normalized)
}

/// The clipboard history as search reads it (R4.8): the entries plus a
/// lowercased copy of each, made once. Matching used to lowercase every entry
/// (up to 100 x 20 KB) on every keystroke.
#[derive(Debug, Default)]
pub(crate) struct ClipboardSnapshot {
    entries: Vec<String>,
    lower: Vec<String>,
}

impl ClipboardSnapshot {
    pub(crate) fn new(entries: Vec<String>) -> Self {
        let lower = entries.iter().map(|entry| entry.to_lowercase()).collect();
        Self { entries, lower }
    }

    pub(crate) fn entries(&self) -> &[String] {
        &self.entries
    }

    /// The newest entry.
    pub(crate) fn first(&self) -> Option<&String> {
        self.entries.first()
    }

    /// A shared snapshot of `entries`. The last one is kept and handed out
    /// again while the history is unchanged, so a keystroke neither copies nor
    /// lowercases it. Equality, not a version counter, decides: every code
    /// path that edits the history stays correct without telling anyone.
    pub(crate) fn shared(entries: &[String]) -> Arc<Self> {
        static LAST: Mutex<Option<Arc<ClipboardSnapshot>>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(snapshot) = last.as_ref()
            && snapshot.entries == entries
        {
            return Arc::clone(snapshot);
        }
        let snapshot = Arc::new(Self::new(entries.to_vec()));
        *last = Some(Arc::clone(&snapshot));
        snapshot
    }
}

#[cfg(test)]
pub(crate) fn search_clipboard(entries: &[String], query: &str, explicit: bool) -> Vec<Action> {
    search_clipboard_snapshot(&ClipboardSnapshot::new(entries.to_vec()), query, explicit)
}

pub(crate) fn search_clipboard_snapshot(
    snapshot: &ClipboardSnapshot,
    query: &str,
    explicit: bool,
) -> Vec<Action> {
    let entries = snapshot.entries();
    if query.is_empty() {
        return entries
            .iter()
            .take(6)
            .enumerate()
            .map(|(index, entry)| {
                let is_image =
                    crate::services::clipboard_store::clipboard_image_path(entry).is_some();
                let title = if is_image {
                    "Image".to_string()
                } else {
                    clipboard_preview(entry)
                };
                let icon = if is_image {
                    "image-x-generic-symbolic"
                } else {
                    "edit-paste-symbolic"
                };
                Action::new(
                    "Clipboard",
                    title,
                    ActionKind::Copy(entry.clone()),
                    220 - index as i32,
                )
                .with_subtitle(if is_image {
                    "Copy image from clipboard history"
                } else {
                    "Copy clipboard history item"
                })
                .with_icon(icon)
            })
            .collect();
    }

    let needle = query.trim().to_lowercase();
    let mut matches = entries
        .iter()
        .zip(&snapshot.lower)
        .enumerate()
        .filter_map(|(index, (entry, lower))| {
            let is_image = crate::services::clipboard_store::clipboard_image_path(entry).is_some();
            let score = if is_image {
                fuzzy_score_lower("image png screenshot", &needle)?
            } else {
                fuzzy_score_lower(lower, &needle)?
            };
            let title = if is_image {
                "Image".to_string()
            } else {
                clipboard_preview(entry)
            };
            let icon = if is_image {
                "image-x-generic-symbolic"
            } else {
                "edit-paste-symbolic"
            };
            Some(
                Action::new(
                    "Clipboard",
                    title,
                    ActionKind::Copy(entry.clone()),
                    score + if explicit { 120 } else { 35 } - index as i32,
                )
                .with_subtitle(if is_image {
                    "Copy image from clipboard history"
                } else {
                    "Copy clipboard history item"
                })
                .with_icon(icon),
            )
        })
        .collect::<Vec<_>>();

    matches.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.title.cmp(&right.title))
    });
    matches.truncate(if explicit { MAX_RESULTS } else { 3 });
    matches
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    fn texts(items: &[&str]) -> Vec<String> {
        items.iter().map(|text| (*text).to_string()).collect()
    }

    #[test]
    fn a_pre_lowercased_snapshot_matches_like_the_plain_search() {
        let entries = texts(&["Invoice For MARCH", "Привет Мир", "unrelated"]);
        let snapshot = ClipboardSnapshot::new(entries.clone());
        for query in ["invoice", "INVOICE", "  march ", "мир", "zzz"] {
            let from_snapshot: Vec<_> = search_clipboard_snapshot(&snapshot, query, true)
                .into_iter()
                .map(|action| (action.title, action.score))
                .collect();
            let plain: Vec<_> = entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    crate::search::fuzzy_score(entry, query)
                        .map(|score| (clipboard_preview(entry), score + 120 - index as i32))
                })
                .collect::<Vec<_>>();
            let mut plain = plain;
            plain.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            assert_eq!(from_snapshot, plain, "query {query:?}");
        }
    }

    #[test]
    fn the_shared_snapshot_is_reused_until_the_history_changes() {
        // Unique texts: other tests share the process-wide slot.
        let mut entries = texts(&["shared-snapshot-a", "shared-snapshot-b"]);
        let first = ClipboardSnapshot::shared(&entries);
        let again = ClipboardSnapshot::shared(&entries);
        assert!(Arc::ptr_eq(&first, &again), "same history, same snapshot");

        entries.insert(0, "shared-snapshot-new".to_string());
        let changed = ClipboardSnapshot::shared(&entries);
        assert!(!Arc::ptr_eq(&first, &changed));
        assert_eq!(
            changed.first().map(String::as_str),
            Some("shared-snapshot-new")
        );
        assert_eq!(changed.entries(), entries.as_slice());
    }

    /// R4.8 micro-bench: 1000 entries of 20 KB, query matching through the
    /// snapshot. `cargo test --release clipboard_query_bench -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing only"]
    fn clipboard_query_bench() {
        let entries: Vec<String> = (0..1000)
            .map(|n| {
                let mut text = format!("entry {n} ");
                while text.len() < 20_000 {
                    text.push_str("The quick Brown fox jumps over the lazy dog. ");
                }
                text
            })
            .collect();
        let snapshot = ClipboardSnapshot::shared(&entries);
        let started = std::time::Instant::now();
        for _ in 0..20 {
            std::hint::black_box(search_clipboard_snapshot(&snapshot, "zebra quick", true));
        }
        println!("snapshot query: {:?} per query", started.elapsed() / 20);
    }
}

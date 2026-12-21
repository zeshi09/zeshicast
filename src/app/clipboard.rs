//! Clipboard history: recording text and images, retention, and pruning the
//! image cache (P5.3).

use super::*;

impl Zeshicast {
    pub fn add_clipboard_text(&mut self, text: &str) -> io::Result<bool> {
        self.add_clipboard_entry(text, None)
    }

    /// Record a copy with its original format (`text/html`, `text/uri-list`)
    /// when it had one (Q6.4). Private mode and a disabled history keep
    /// every format out, not only the text.
    pub fn add_clipboard_entry(
        &mut self,
        text: &str,
        extra: Option<(&str, &[u8])>,
    ) -> io::Result<bool> {
        if !self.clipboard_history_enabled() || self.clipboard_private_mode() {
            return Ok(false);
        }
        // Incoming text is sanitized here: pasted text must never be able to
        // claim to be an image entry (M-15).
        let text = crate::search::clipboard::normalize_clipboard_text(text);
        if text.is_empty() {
            return Ok(false);
        }
        self.store_clipboard_entry(text, extra)
    }

    /// The original format stored with a clipboard value, if any.
    pub(crate) fn clipboard_format(&self, value: &str) -> Option<(String, Vec<u8>)> {
        storage::clipboard_extra(&self.config_dir, value)
            .map_err(|error| log::warn!("cannot read the clipboard format: {error}"))
            .ok()
            .flatten()
    }

    /// Retention/insertion tail shared by text and image entries. The caller is
    /// responsible for sanitizing untrusted input; the image sentinel is added
    /// by [`Self::add_clipboard_image`] after sanitization, not parsed from it.
    fn store_clipboard_entry(
        &mut self,
        text: String,
        extra: Option<(&str, &[u8])>,
    ) -> io::Result<bool> {
        let retention = self.clipboard_retention();
        // R4.2: the GUI queues the write (row, sealing, pruning) and shows
        // the entry at once; the CLI and tests wait for it. M4: not while
        // the key store is unavailable, though: the queued write would fail
        // after the entry is already shown, and the retry that reloads the
        // history would then drop it. Waiting brings the failure back here.
        let queue =
            self.storage_error.is_none() && storage::history_writes_queued(&self.config_dir);
        let stored = if queue {
            storage::clipboard_insert_entry_in_background(&self.config_dir, &text, extra, retention)
        } else {
            storage::clipboard_insert_entry(&self.config_dir, &text, extra, retention)
        };
        stored.map_err(|e| io::Error::other(e.to_string()))?;
        // A re-copy is new: the stored row gets a fresh `added_at` too, so
        // the age shown must not stay that of the first copy.
        self.clipboard_timestamps
            .insert(text.clone(), crate::config::unix_now());
        self.clipboard_history.retain(|e| e != &text);
        self.clipboard_history.insert(0, text);
        self.clipboard_history.truncate(retention);
        self.forget_evicted_timestamps();
        // Pruning is housekeeping after a successful store: it runs in the
        // background, and a failure there must not turn a stored entry into an
        // error (remaining M-13).
        if self.storage_error.is_none() {
            crate::services::clipboard_store::prune_clipboard_image_cache_in_background(
                image_entries(&self.clipboard_history),
            );
        }
        Ok(true)
    }

    pub fn delete_clipboard_item(&mut self, action: &Action) -> io::Result<()> {
        self.delete_clipboard_value(&action.value())
    }

    pub fn delete_clipboard_value(&mut self, value: &str) -> io::Result<()> {
        storage::clipboard_delete(&self.config_dir, value)
            .map_err(|e| io::Error::other(e.to_string()))?;
        self.clipboard_history.retain(|e| e != value);
        self.clipboard_timestamps.remove(value);
        if self.storage_error.is_none() {
            prune_clipboard_image_cache(&self.clipboard_history)?;
        }
        Ok(())
    }

    pub fn clear_clipboard_history(&mut self) -> io::Result<()> {
        storage::clipboard_clear(&self.config_dir).map_err(|e| io::Error::other(e.to_string()))?;
        self.clipboard_history.clear();
        self.clipboard_timestamps.clear();
        clear_clipboard_image_cache()?;
        Ok(())
    }

    pub fn list_clipboard_history(&self) -> Vec<ClipboardSummary> {
        self.clipboard_history
            .iter()
            .map(|entry| {
                let kind = classify_clipboard_text(entry);
                let preview = if kind == ClipboardKind::Image {
                    "Image".to_string()
                } else {
                    crate::search::clipboard::clipboard_preview(entry)
                };
                ClipboardSummary {
                    preview,
                    value: entry.clone(),
                    kind,
                    size_bytes: entry.len(),
                    timestamp: self.clipboard_timestamps.get(entry).copied(),
                }
            })
            .collect()
    }

    /// Record a captured image (already cached as a PNG at `path`).
    pub fn add_clipboard_image(&mut self, path: &str) -> io::Result<bool> {
        if !self.clipboard_capture_images() {
            return Ok(false);
        }
        // The entry is built here rather than sanitized from input, so the
        // sentinel survives and the cached PNG is recognised (and kept by the
        // pruner) instead of degrading into a text entry.
        self.store_clipboard_entry(format!("{CLIPBOARD_IMAGE_PREFIX}{path}"), None)
    }

    pub(crate) fn clipboard_retention(&self) -> usize {
        clipboard_retention_value(&self.preferences)
    }

    pub(crate) fn enforce_clipboard_retention(&mut self) -> io::Result<()> {
        // R1.11: while the history is locked, an in-memory slice of it is
        // empty for lack of the key, not because it was cleared: pruning
        // rows and images against it would delete what the key still
        // protects. The retention value itself is saved already.
        if self.storage_error.is_some() {
            return Ok(());
        }
        let retention = self.clipboard_retention();
        storage::clipboard_prune(&self.config_dir, retention)
            .map_err(|e| io::Error::other(e.to_string()))?;
        self.clipboard_history.truncate(retention);
        self.forget_evicted_timestamps();
        prune_clipboard_image_cache(&self.clipboard_history)
    }

    /// Drop the ages of entries that left the history: a daemon that runs
    /// for weeks kept one for every text ever copied.
    fn forget_evicted_timestamps(&mut self) {
        // Runs on every copy on the main thread: a set lookup per entry, not
        // a scan of the (up to 1000-entry) history for each one.
        let history: std::collections::HashSet<&str> =
            self.clipboard_history.iter().map(String::as_str).collect();
        self.clipboard_timestamps
            .retain(|entry, _| history.contains(entry.as_str()));
    }
}

/// The entries that can name a cached image: all the pruner needs to keep
/// its PNGs (L5), instead of a copy of the whole history on every copy. A
/// prefix check only, no file access, since it runs on the GTK main thread;
/// the pruner validates the paths itself.
fn image_entries(history: &[String]) -> Vec<String> {
    history
        .iter()
        .filter(|entry| entry.starts_with(CLIPBOARD_IMAGE_PREFIX))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::test_app;

    #[test]
    fn only_image_entries_go_to_the_pruner() {
        let image = format!("{CLIPBOARD_IMAGE_PREFIX}/cache/shot.png");
        let history = vec!["text".to_string(), image.clone(), "more".to_string()];
        assert_eq!(image_entries(&history), vec![image]);
    }

    #[test]
    fn a_recopy_is_new_and_evicted_entries_lose_their_age() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = HashMap::new();
        prefs.insert("clipboard_retention".to_string(), "2".to_string());
        let mut app = test_app(dir.path().to_path_buf(), prefs);
        app.add_clipboard_text("one").unwrap();
        app.clipboard_timestamps.insert("one".to_string(), 1);
        app.add_clipboard_text("one").unwrap();
        assert!(
            app.clipboard_timestamps["one"] > 1,
            "a re-copy kept its old age"
        );

        app.add_clipboard_text("two").unwrap();
        app.add_clipboard_text("three").unwrap();
        assert_eq!(app.clipboard_history, ["three", "two"]);
        assert!(!app.clipboard_timestamps.contains_key("one"));
    }

    /// M4: while the key store is unavailable a copy is written at once,
    /// not queued: a failing write comes back as an error and the entry is
    /// not shown, so a later retry cannot make it vanish.
    #[test]
    fn a_copy_while_storage_is_unavailable_is_not_queued() {
        let parent = tempfile::tempdir().unwrap();
        // A file where the config dir should be: every write fails.
        let config_dir = parent.path().join("not-a-dir");
        std::fs::write(&config_dir, b"").unwrap();
        storage::queue_history_writes(&config_dir);
        let mut app = test_app(config_dir, HashMap::new());
        app.storage_error = Some("the database key is unavailable: locked".to_string());
        app.storage_error_retryable = true;

        assert!(app.add_clipboard_text("while locked").is_err());
        assert!(app.clipboard_history.is_empty());
        assert!(app.clipboard_timestamps.is_empty());
    }
}

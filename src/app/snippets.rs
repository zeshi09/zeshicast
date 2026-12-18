//! Snippets: reading them out of the store and writing changes back (P5.3).

use super::*;

impl Zeshicast {
    pub fn list_snippets(&self) -> Vec<SnippetSummary> {
        if storage::snippet_has_data(&self.config_dir) {
            storage::snippets_load(&self.config_dir)
                .unwrap_or_else(|error| {
                    log::error!("{error}");
                    Vec::new()
                })
                .into_iter()
                .map(|r| SnippetSummary {
                    id: r.id,
                    name: r.title,
                    prefix: r.prefix,
                    preview: crate::search::clipboard::clipboard_preview(&r.content),
                    value: r.content,
                    tags: r.tags,
                })
                .collect()
        } else {
            self.snippets
                .iter()
                .enumerate()
                .map(|(i, snippet)| SnippetSummary {
                    id: (i + 1) as i64,
                    name: snippet.name.clone(),
                    prefix: String::new(),
                    preview: crate::search::clipboard::clipboard_preview(&snippet.value),
                    value: snippet.value.clone(),
                    tags: snippet.tags.clone(),
                })
                .collect()
        }
    }

    pub fn delete_snippet(&mut self, name: &str, value: &str) -> io::Result<()> {
        storage::snippet_delete_by_title_and_content(&self.config_dir, name, value)
            .map_err(|error| io::Error::other(error.to_string()))?;
        Arc::make_mut(&mut self.snippets)
            .retain(|snippet| snippet.name != name || snippet.value != value);
        Ok(())
    }

    pub fn delete_snippet_by_id(&mut self, id: i64) -> io::Result<()> {
        storage::snippet_delete(&self.config_dir, id)
            .map_err(|error| io::Error::other(error.to_string()))?;
        self.reload_snippets();
        Ok(())
    }

    pub fn add_snippet(&mut self, name: &str, value: &str) -> io::Result<()> {
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() || value.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "snippet name and value are required",
            ));
        }
        let id = storage::snippet_insert(&self.config_dir, name, "", value, &["ai".to_string()])
            .map_err(|error| io::Error::other(error.to_string()))?;
        Arc::make_mut(&mut self.snippets).push(NamedValue {
            name: name.to_string(),
            value: value.to_string(),
            tags: vec!["ai".to_string()],
            id: Some(id),
            prefix: String::new(),
        });
        Ok(())
    }

    pub fn save_snippet(
        &mut self,
        id: Option<i64>,
        title: &str,
        prefix: &str,
        content: &str,
        tags: &[String],
    ) -> io::Result<()> {
        let title = title.trim();
        let content = content.trim();
        if title.is_empty() || content.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "snippet title and content are required",
            ));
        }

        if let Some(id) = id {
            storage::snippet_update(&self.config_dir, id, title, prefix, content, tags)
                .map_err(|error| io::Error::other(error.to_string()))?;
        } else {
            storage::snippet_insert(&self.config_dir, title, prefix, content, tags)
                .map_err(|error| io::Error::other(error.to_string()))?;
        }

        self.reload_snippets();
        Ok(())
    }

    fn reload_snippets(&mut self) {
        if !storage::snippet_has_data(&self.config_dir) {
            // R1.10: no rows means no snippets — the memory copy must not
            // outlive the last delete.
            self.snippets = Arc::default();
            return;
        }
        match storage::snippets_load(&self.config_dir) {
            Ok(records) => {
                for record in &records {
                    warn_bad_date_formats(&record.title, &record.content);
                }
                self.snippets = records
                    .into_iter()
                    .map(|r| NamedValue {
                        name: r.title,
                        value: r.content,
                        tags: r.tags,
                        id: Some(r.id),
                        prefix: r.prefix,
                    })
                    .collect::<Vec<_>>()
                    .into();
            }
            Err(error) => log::error!("{error}"),
        }
    }
}

/// R1.3: a snippet with an unformattable date placeholder still loads; say
/// which snippet and template so the author can fix it.
pub(crate) fn warn_bad_date_formats(title: &str, content: &str) {
    for format in crate::placeholders::invalid_date_formats_in(content) {
        log::warn!(
            "snippet `{title}`: `{format}` is not a valid strftime template; date placeholders using it are shown literally"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_are_not_mirrored_to_a_plaintext_file() {
        // Q6.3: the database is the only copy, and it is encrypted.
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        app.save_snippet(None, "Bank", ":pin", "SECRET 4821", &[])
            .unwrap();
        app.add_snippet("Other", "value").unwrap();
        assert!(!dir.path().join("snippets.txt").exists());
        assert_eq!(app.list_snippets().len(), 2);
    }

    /// R2.4: a snippet row found by search carries its database id and
    /// prefix, so editing it updates the row instead of inserting a copy.
    #[test]
    fn editing_a_searched_snippet_does_not_duplicate_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        app.save_snippet(None, "Greeting", ":hi", "Hello there", &[])
            .unwrap();

        let action = app
            .search("Greeting")
            .into_iter()
            .find(|action| action.category == "Snippet")
            .expect("snippet row is searched");
        let id = action.snippet_id.expect("snippet action carries its id");
        assert_eq!(action.snippet_prefix, ":hi");

        app.save_snippet(Some(id), "Greeting", ":hi", "Hello again", &[])
            .unwrap();

        assert_eq!(app.list_snippets().len(), 1);
        assert_eq!(app.list_snippets()[0].value, "Hello again");
    }

    /// R1.10: deleting the last snippet also drops it from memory, so it is
    /// neither listed nor searched until a restart.
    #[test]
    fn deleting_the_last_snippet_removes_it_from_memory() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::tests::test_app(dir.path().to_path_buf(), HashMap::new());
        app.save_snippet(None, "Greeting", ":hi", "Hello there", &[])
            .unwrap();
        let id = app.list_snippets()[0].id;
        assert!(
            app.search("Greeting")
                .iter()
                .any(|action| action.category == "Snippet")
        );

        app.delete_snippet_by_id(id).unwrap();

        assert!(app.snippets.is_empty());
        assert!(app.list_snippets().is_empty());
        assert!(
            !app.search("Greeting")
                .iter()
                .any(|action| action.category == "Snippet")
        );
    }
}

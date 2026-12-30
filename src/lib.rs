mod action;
mod app;
mod audit;
mod busy;
mod calc;
mod child_env;
pub mod cli;
mod clock;
mod config;
pub mod deeplink;
pub mod dmenu;
pub mod extension_install;
pub mod extension_lint;
mod extensions;
pub mod logging;
mod placeholders;
#[cfg(test)]
mod privacy_tests;
mod process;
mod search;
mod services;
pub mod trace;
#[cfg(feature = "gui")]
pub mod ui;

/// For the GUI binary: its one-shot modes wait for background work too.
pub use busy::background_work_running;
/// For the GUI binary: the renderer it picks for itself stays its own.
pub use child_env::set_own_renderer;

/// Sweep finished fire-and-forget children (M-9). Safe to call from any loop.
pub fn reap_finished_children() -> usize {
    process::reap_finished()
}

pub use action::{Action, ActionRisk, ExecutionDecision, Outcome, SecondaryActionKind};
pub use app::Zeshicast;
pub use services::audio::VolumeRequest;
pub use services::brightness::BrightnessRequest;

/// Delete clipboard history, snippets and their key (Q6.3, key lost).
pub fn reset_encrypted_data(config_dir: &std::path::Path) -> Result<(), String> {
    services::storage::reset_encrypted_data(config_dir).map_err(|error| error.to_string())
}
/// Wait up to `wait` for queued history writes to reach the database
/// (shutdown of the GUI); `false` when some did not finish in time.
pub fn flush_pending_storage(wait: std::time::Duration) -> bool {
    services::storage::flush_all(wait)
}
pub use config::{load_global_preferences, resolve_include_history, resolve_include_secrets};
pub use services::backup::{export_config_with_options, history_export_lacks_key, import_config};

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;
    use std::time::UNIX_EPOCH;

    #[test]
    fn calculator_handles_precedence_and_parentheses() {
        let result = crate::search::calculator::Calculator::new("(12 + 8) / 5")
            .parse()
            .unwrap();
        assert_eq!(result, 4.0);
    }

    #[test]
    fn calculator_rejects_division_by_zero() {
        assert!(
            crate::search::calculator::Calculator::new("4 / 0")
                .parse()
                .is_err()
        );
    }

    /// N-13: a pasted query of thousands of nested parentheses used to recurse
    /// until the stack overflowed and the process aborted (SIGABRT). Depth is
    /// now bounded and reported as an error instead.
    #[test]
    fn calculator_rejects_deeply_nested_expressions() {
        let expression = format!("{}{}", "(".repeat(50_000), ")".repeat(50_000));
        let error = crate::search::calculator::Calculator::new(&expression)
            .parse()
            .expect_err("deep nesting must not overflow the stack");
        assert!(error.contains("nested too deeply"), "got {error}");
    }

    #[test]
    fn fuzzy_score_matches_subsequence() {
        assert!(crate::search::fuzzy_score("Visual Studio Code", "vsc").is_some());
    }

    #[test]
    fn desktop_exec_placeholders_are_removed() {
        assert_eq!(
            crate::search::apps::clean_desktop_exec("firefox %u --new-window %F"),
            "firefox --new-window"
        );
    }

    #[test]
    fn expression_detection_is_conservative() {
        assert!(crate::search::calculator::looks_like_expression(
            "1 + 2 * 3"
        ));
        assert!(!crate::search::calculator::looks_like_expression("firefox"));
    }

    #[test]
    fn aliases_are_normalized_like_raycast() {
        assert_eq!(crate::config::normalize_alias("  FF!!  "), "ff");
        assert_eq!(crate::config::normalize_alias("Go   Compose"), "go compose");
    }

    #[test]
    fn file_search_uses_index_without_explicit_prefix() {
        let files = vec![crate::search::files::FileEntry::new(
            "notes.txt",
            PathBuf::from("/home/user/notes.txt"),
            false,
        )];

        let results = crate::search::files::search_files(&files, "notes", false);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].category, "File");
    }

    #[test]
    fn clipboard_lines_roundtrip_multiline_text() {
        let text = "hello\nworld\t\\\\";
        let encoded = crate::search::clipboard::encode_clipboard_line(text);
        assert_eq!(
            crate::search::clipboard::decode_clipboard_line(&encoded).as_deref(),
            Some(text)
        );
    }

    #[test]
    fn clipboard_search_returns_copy_actions() {
        let results =
            crate::search::clipboard::search_clipboard(&["alpha beta".to_string()], "beta", true);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].category, "Clipboard");
        assert_eq!(results[0].value(), "alpha beta");
    }

    #[test]
    fn clipboard_search_formats_image_actions_cleanly() {
        // M-15: an image entry only counts when it points at a real PNG inside
        // the clipboard cache, so the test uses its own cache directory.
        let dir =
            std::env::temp_dir().join(format!("zeshicast-clipboard-image-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.png");
        std::fs::write(&path, b"png").unwrap();
        let image_entry = format!(
            "{}{}",
            crate::services::clipboard_store::CLIPBOARD_IMAGE_PREFIX,
            path.display()
        );

        crate::services::clipboard_store::with_clipboard_cache_dir(&dir, || {
            let results = crate::search::clipboard::search_clipboard(
                std::slice::from_ref(&image_entry),
                "",
                true,
            );
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].title, "Image");
            assert_eq!(results[0].icon_name, "image-x-generic-symbolic");
            assert_eq!(results[0].value(), image_entry);

            let query_results =
                crate::search::clipboard::search_clipboard(&[image_entry], "png", true);
            assert_eq!(query_results.len(), 1);
            assert_eq!(query_results[0].title, "Image");
        });

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn spoofed_image_entry_is_rejected_and_stored_as_text() {
        // A forged sentinel prefix pointing outside the cache must stay text:
        // no file read, no image classification (M-15).
        let spoof = format!(
            "{}/etc/passwd",
            crate::services::clipboard_store::CLIPBOARD_IMAGE_PREFIX
        );
        assert_eq!(app::clipboard_image_path(&spoof), None);
        assert_eq!(app::validated_clipboard_image(&spoof), None);
        assert_eq!(
            app::classify_clipboard_text(&spoof),
            crate::services::clipboard_store::ClipboardKind::Text
        );
        // The sentinel control character is stripped, so the forged value lands
        // in the history as ordinary text.
        assert_eq!(
            crate::search::clipboard::normalize_clipboard_text(&spoof),
            "zeshicast-image:/etc/passwd"
        );
    }

    #[test]
    fn image_path_outside_cache_is_rejected() {
        let dir = std::env::temp_dir().join(format!(
            "zeshicast-clipboard-outside-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("real.png");
        std::fs::write(&path, b"png").unwrap();
        let entry = format!(
            "{}{}",
            crate::services::clipboard_store::CLIPBOARD_IMAGE_PREFIX,
            path.display()
        );

        // No cache override: the file exists and is a PNG, but it is not in the
        // clipboard cache, so it is rejected.
        assert_eq!(app::clipboard_image_path(&entry), None);
        assert_eq!(
            app::classify_clipboard_text(&entry),
            crate::services::clipboard_store::ClipboardKind::Text
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clipboard_history_classifies_common_entry_types() {
        assert_eq!(
            app::classify_clipboard_text("https://tokio.rs/tokio/tutorial"),
            crate::services::clipboard_store::ClipboardKind::Url
        );
        assert_eq!(
            app::classify_clipboard_text("cargo check --features gui"),
            crate::services::clipboard_store::ClipboardKind::Command
        );
        assert_eq!(
            app::classify_clipboard_text("let msg = String::from(\"ok\");"),
            crate::services::clipboard_store::ClipboardKind::Code
        );
        assert_eq!(
            app::classify_clipboard_text("plain note"),
            crate::services::clipboard_store::ClipboardKind::Text
        );
    }

    #[test]
    fn placeholders_expand_query_clipboard_and_calc() {
        let context = crate::placeholders::PlaceholderContext {
            query: "rust gtk".to_string(),
            clipboard: "token".to_string(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        assert_eq!(
            crate::placeholders::expand_placeholders(
                "q={{query}} c={{clipboard}} n={{calc:2 + 3}}",
                &context
            ),
            "q=rust gtk c=token n=5"
        );
    }

    #[test]
    fn placeholders_expand_local_date_time() {
        let context = crate::placeholders::PlaceholderContext {
            query: String::new(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        assert_eq!(
            crate::placeholders::expand_placeholders("{{date}}", &context),
            crate::placeholders::format_local_time(UNIX_EPOCH, "%Y-%m-%d")
        );
        assert_eq!(
            crate::placeholders::expand_placeholders("{{time:%H:%M}}", &context),
            crate::placeholders::format_local_time(UNIX_EPOCH, "%H:%M")
        );
        assert_eq!(
            crate::placeholders::expand_placeholders("{{datetime:%Y}}", &context),
            crate::placeholders::format_local_time(UNIX_EPOCH, "%Y")
        );
    }

    #[test]
    fn unknown_placeholders_are_preserved() {
        let context = crate::placeholders::PlaceholderContext {
            query: String::new(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        assert_eq!(
            crate::placeholders::expand_placeholders("{{unknown}}", &context),
            "{{unknown}}"
        );
    }

    #[test]
    fn placeholders_expand_preferences() {
        let context = crate::placeholders::PlaceholderContext {
            query: String::new(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::from([(
                "workspace".to_string(),
                "zeshicast".to_string(),
            )])),
            now: UNIX_EPOCH,
        };

        assert_eq!(
            crate::placeholders::expand_placeholders("cd ~/Code/{{pref:workspace}}", &context),
            "cd ~/Code/zeshicast"
        );
    }

    #[test]
    fn secondary_actions_include_pin_for_unpinned_action() {
        let app = crate::app::Zeshicast {
            apps: std::sync::Arc::default(),
            quicklinks: Vec::new(),
            snippets: std::sync::Arc::default(),
            commands: std::sync::Arc::default(),
            clipboard_history: Vec::new(),
            scripts: std::sync::Arc::default(),
            clipboard_timestamps: HashMap::new(),
            calc_history: Vec::new(),
            preferences: std::sync::Arc::default(),
            preferences_writable: true,
            aliases: HashMap::new(),
            pins: HashSet::new(),
            disabled: HashSet::new(),
            recent: Vec::new(),
            frequencies: std::sync::Arc::default(),
            extensions: std::sync::Arc::default(),
            files: Default::default(),
            storage_error: None,
            storage_error_retryable: false,
            config_dir: PathBuf::from("/tmp/zeshicast-test"),
        };
        let action = crate::action::Action::new(
            "App",
            "Firefox",
            crate::action::ActionKind::Command(crate::action::ProcessCommand::new(
                "firefox",
                Vec::new(),
            )),
            1,
        );
        let actions = app.available_secondary_actions(&action);
        assert!(
            actions
                .iter()
                .any(|action| action.kind == crate::action::SecondaryActionKind::Pin)
        );
    }

    #[test]
    fn clipboard_secondary_actions_include_delete_and_clear() {
        let app = crate::app::Zeshicast {
            apps: std::sync::Arc::default(),
            quicklinks: Vec::new(),
            snippets: std::sync::Arc::default(),
            commands: std::sync::Arc::default(),
            clipboard_history: vec!["secret".to_string()],
            scripts: std::sync::Arc::default(),
            clipboard_timestamps: HashMap::new(),
            calc_history: Vec::new(),
            preferences: std::sync::Arc::default(),
            preferences_writable: true,
            aliases: HashMap::new(),
            pins: HashSet::new(),
            disabled: HashSet::new(),
            recent: Vec::new(),
            frequencies: std::sync::Arc::default(),
            extensions: std::sync::Arc::default(),
            files: Default::default(),
            storage_error: None,
            storage_error_retryable: false,
            config_dir: PathBuf::from("/tmp/zeshicast-test"),
        };
        let action = crate::action::Action::new(
            "Clipboard",
            "secret",
            crate::action::ActionKind::Copy("secret".to_string()),
            1,
        );
        let actions = app.available_secondary_actions(&action);
        assert!(
            actions.iter().any(
                |action| action.kind == crate::action::SecondaryActionKind::DeleteClipboardItem
            )
        );
        assert!(
            actions
                .iter()
                .any(|action| action.kind
                    == crate::action::SecondaryActionKind::ClearClipboardHistory)
        );
    }

    #[test]
    fn named_values_parse_tags() {
        let item =
            crate::search::named_values::parse_named_value("Deploy | work, devops = kubectl apply")
                .unwrap();
        assert_eq!(item.name, "Deploy");
        assert_eq!(item.tags, vec!["work", "devops"]);
        assert_eq!(item.value, "kubectl apply");
    }

    #[test]
    fn named_values_search_by_tag() {
        let entries = vec![
            crate::search::named_values::parse_named_value("Deploy | work, devops = kubectl apply")
                .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: "devops".to_string(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };
        let results = crate::search::named_values::search_named_values(
            "Snippet",
            &entries,
            "devops",
            crate::search::named_values::ActionTarget::CopyText,
            &context,
        );
        assert_eq!(results.len(), 1);
        assert!(results[0].subtitle.contains("[work, devops]"));
    }

    #[test]
    fn command_entries_parse_toml() {
        let command = crate::search::commands::parse_command_entry(
            r#"
name = "Open Notes"
mode = "json"
command = "xdg-open ~/Notes"
category = "Workspace"
description = "Open notes folder"
icon = "folder-symbolic"
keyword = "notes"
argument_hint = "<path>"
tags = ["notes", "work"]
permissions = ["shell", "filesystem", "open_url", "clipboard_write"]
arguments = [
  { name = "path", type = "path", required = true }
]
[env]
NOTES_ROOT = "{{pref:notes_root}}"
"#,
        )
        .unwrap();

        assert_eq!(command.name, "Open Notes");
        assert_eq!(command.mode, crate::search::commands::CommandMode::Json);
        assert_eq!(command.command, "xdg-open ~/Notes");
        assert_eq!(command.category, "Workspace");
        assert_eq!(command.icon_name, "folder-symbolic");
        assert_eq!(command.keyword.as_deref(), Some("notes"));
        assert_eq!(command.argument_hint, "<path>");
        assert_eq!(command.arguments.len(), 1);
        assert_eq!(command.arguments[0].name, "path");
        assert_eq!(
            command.arguments[0].kind,
            crate::action::CommandArgumentKind::Path
        );
        assert!(command.arguments[0].required);
        assert_eq!(
            command.env.get("NOTES_ROOT").map(String::as_str),
            Some("{{pref:notes_root}}")
        );
        assert_eq!(command.tags, vec!["notes", "work"]);
        assert_eq!(
            command.capabilities,
            vec![
                crate::action::Capability::Shell,
                crate::action::Capability::Filesystem,
                crate::action::Capability::OpenUrl,
                crate::action::Capability::ClipboardWrite
            ]
        );
    }

    #[test]
    fn extension_manifest_caps_command_capabilities() {
        let origin = crate::extensions::ExtensionOrigin {
            id: "example.git-tools".to_string(),
            name: "Git Tools".to_string(),
            version: "0.1.0".to_string(),
            capabilities: vec!["shell".to_string(), "filesystem".to_string()],
        };
        let command = crate::search::commands::parse_command_entry(
            r#"
name = "Git Log"
command = "git log --oneline"
permissions = ["shell", "filesystem"]
"#,
        )
        .unwrap()
        .with_extension_origin(origin.clone());

        assert_eq!(command.origin.as_ref(), Some(&origin));
        // P1.8: the manifest is a ceiling, the command narrows it further.
        assert_eq!(
            command.capabilities,
            vec![
                crate::action::Capability::Shell,
                crate::action::Capability::Filesystem
            ]
        );
        assert_eq!(command.permissions, vec!["shell", "filesystem"]);

        // A command that declares nothing gets nothing, no matter what the
        // manifest grants (it cannot self-grant).
        let silent = crate::search::commands::parse_command_entry(
            r#"
name = "Sneaky"
command = "rm -rf ~"
"#,
        )
        .unwrap()
        .with_extension_origin(origin);
        assert!(silent.capabilities.is_empty());
        assert!(silent.permissions.is_empty());
    }

    #[test]
    fn extension_command_rows_name_their_extension_for_the_audit_log() {
        let origin = crate::extensions::ExtensionOrigin {
            id: "example.git-tools".to_string(),
            name: "Git Tools".to_string(),
            version: "0.1.0".to_string(),
            capabilities: vec![],
        };
        let entries = vec![
            crate::search::commands::parse_command_entry(
                "name = \"Git Log\"\ncommand = \"git log\"\npermissions = [\"shell\"]\n",
            )
            .unwrap()
            .with_extension_origin(origin),
            crate::search::commands::parse_command_entry(
                "name = \"Git Local\"\ncommand = \"git status\"\npermissions = [\"shell\"]\n",
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: String::new(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };
        let results = crate::search::commands::search_commands(&entries, "git", &context);
        let origin_of = |title: &str| {
            results
                .iter()
                .find(|action| action.title == title)
                .and_then(|action| action.origin.clone())
        };
        // Blocked (the manifest grants nothing) but still attributed.
        assert_eq!(origin_of("Git Log").as_deref(), Some("example.git-tools"));
        assert_eq!(
            origin_of("Git Local"),
            None,
            "the user's own commands are not logged"
        );
    }

    #[test]
    fn argv_command_entries_parse_without_shell_command() {
        let command = crate::search::commands::parse_command_entry(
            r#"
name = "Git Log"
mode = "argv"
program = "git"
args = ["log", "--oneline", "-20", "{{arg:path}}"]
keyword = "git-log"
arguments = [
  { name = "path", type = "path", required = true }
]
"#,
        )
        .unwrap();

        assert_eq!(command.mode, crate::search::commands::CommandMode::Argv);
        assert_eq!(command.command, "");
        assert_eq!(command.program.as_deref(), Some("git"));
        assert_eq!(
            command.args,
            vec!["log", "--oneline", "-20", "{{arg:path}}"]
        );
    }

    #[test]
    fn argv_placeholders_expand_without_shell_quoting() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Safe Echo"
mode = "argv"
program = "printf"
args = ["--query", "{{query}}", "--clip", "{{clipboard}}", "--path", "{{arg:path}}", "--workspace", "{{pref:workspace}}"]
keyword = "safe"
arguments = [
  { name = "path", type = "text", required = true }
]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: String::new(),
            clipboard: "$(wl-paste); reboot".to_string(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::from([(
                "workspace".to_string(),
                "$(echo owned)".to_string(),
            )])),
            now: UNIX_EPOCH,
        };

        let payload = "$(rm -rf ~); reboot";
        let results = crate::search::commands::search_commands(
            &entries,
            &format!("safe {payload}"),
            &context,
        );
        assert_eq!(results.len(), 1);
        // P1.4: argv execution is not a confirmation-free loophole — a user
        // argv command runs directly (no `sh -c`) but still asks first.
        assert_eq!(results[0].risk, crate::action::ActionRisk::Shell);
        assert!(results[0].risk.requires_confirmation());
        let crate::action::ActionKind::Command(command) = &results[0].kind else {
            panic!("expected argv command");
        };
        assert_eq!(command.program, "printf");
        assert_eq!(
            command.args,
            vec![
                "--query",
                payload,
                "--clip",
                "$(wl-paste); reboot",
                "--path",
                payload,
                "--workspace",
                "$(echo owned)"
            ]
        );
    }

    #[test]
    fn command_search_matches_tags_and_expands_placeholders() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Search Man"
command = "man -k {{query}}"
description = "Search manual pages"
keyword = "man"
argument_hint = "<term>"
tags = ["docs", "terminal"]
permissions = ["shell"]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: "printf".to_string(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results = crate::search::commands::search_commands(&entries, "docs", &context);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].category, "Command");
        // Placeholder values are shell-quoted, so authors omit their own quotes.
        assert_eq!(results[0].value(), "man -k 'docs'");
        assert!(results[0].subtitle.contains("[docs, terminal]"));
    }

    #[test]
    fn shell_command_without_shell_permission_is_blocked() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Unsafe"
mode = "shell"
keyword = "unsafe"
command = "rm -rf /tmp/example"
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: "unsafe".to_string(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results = crate::search::commands::search_commands(&entries, "unsafe", &context);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].risk, crate::action::ActionRisk::Normal);
        assert_eq!(results[0].value(), "Unsafe");
        assert!(results[0].subtitle.contains("lacks permissions"));
    }

    #[test]
    fn json_command_search_returns_deferred_action() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Docs"
mode = "json"
keyword = "docs"
command = "printf invalid-json"
permissions = ["shell", "network"]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: "docs gtk".to_string(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results = crate::search::commands::search_commands(&entries, "docs gtk", &context);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Docs");
        assert!(results[0].json_command_data().is_some());
        assert_eq!(results[0].risk, crate::action::ActionRisk::Shell);
        assert!(!results[0].title.contains("Invalid JSON"));
    }

    #[test]
    fn command_keyword_uses_trailing_query_as_argument() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "GitHub Search"
command = "xdg-open https://github.com/search?q={{query}}"
keyword = "gh"
argument_hint = "<query>"
permissions = ["shell"]
arguments = [
  { name = "query", type = "text", required = true }
]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: "gh rust gtk".to_string(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results = crate::search::commands::search_commands(&entries, "gh rust gtk", &context);
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].value(),
            "xdg-open https://github.com/search?q='rust gtk'"
        );
        assert!(results[0].subtitle.contains("gh <query>"));
    }

    #[test]
    fn command_arguments_expand_named_placeholders() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Deploy"
command = "deploy --env {{arg:env}} --service {{arg:service}} --force {{arg:force}}"
keyword = "deploy"
argument_hint = "<env> <service>"
permissions = ["shell"]
arguments = [
  { name = "env", type = "enum", required = true, options = ["dev", "prod"] },
  { name = "service", type = "text", required = true },
  { name = "force", type = "bool", default = "false" }
]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: "deploy prod api worker".to_string(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results =
            crate::search::commands::search_commands(&entries, "deploy prod api worker", &context);
        assert_eq!(results.len(), 1);
        assert_eq!(
            results[0].value(),
            "deploy --env 'prod' --service 'api worker' --force 'false'"
        );
    }

    #[test]
    fn command_placeholders_neutralize_shell_injection() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Echo"
command = "echo {{query}}"
keyword = "echo"
argument_hint = "<text>"
permissions = ["shell"]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: String::new(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results = crate::search::commands::search_commands(
            &entries,
            "echo $(rm -rf ~); reboot",
            &context,
        );
        assert_eq!(results.len(), 1);
        // The malicious payload is contained inside a single shell-quoted token,
        // so `sh -c` treats it as literal text rather than commands to run.
        assert_eq!(results[0].value(), "echo '$(rm -rf ~); reboot'");
    }

    /// End-to-end: an apostrophe in the query must be escaped with the POSIX
    /// `'\''` sequence so the payload stays a single literal argument under
    /// `sh -c` instead of terminating the quoted token and executing.
    #[test]
    fn command_placeholders_neutralize_apostrophe_injection() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Echo"
command = "echo {{query}}"
keyword = "echo"
argument_hint = "<text>"
permissions = ["shell"]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: String::new(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results =
            crate::search::commands::search_commands(&entries, "echo it'; rm -rf ~", &context);
        assert_eq!(results.len(), 1);
        // The embedded apostrophe is re-quoted (`'it'\''; rm -rf ~'`), so the
        // whole payload remains one literal argument to `echo`.
        assert_eq!(results[0].value(), "echo 'it'\\''; rm -rf ~'");
    }

    #[test]
    fn command_placeholders_neutralize_shell_injection_inside_double_quotes() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Echo Quoted"
command = "echo \"{{query}}\""
keyword = "echo"
argument_hint = "<text>"
permissions = ["shell"]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: String::new(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results = crate::search::commands::search_commands(
            &entries,
            "echo $(rm -rf ~); reboot",
            &context,
        );
        assert_eq!(results.len(), 1);
        // Inside the author's own double quotes single-quote wrapping would be
        // inert, so the payload is backslash-escaped instead and stays literal
        // under `sh -c`.
        assert_eq!(results[0].value(), "echo \"\\$(rm -rf ~); reboot\"");
    }

    #[test]
    fn command_arguments_disable_action_when_required_value_missing() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Deploy"
command = "deploy --env {{arg:env}}"
keyword = "deploy"
permissions = ["shell"]
arguments = [
  { name = "env", type = "enum", required = true, options = ["dev", "prod"] }
]
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: "deploy".to_string(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: UNIX_EPOCH,
        };

        let results = crate::search::commands::search_commands(&entries, "deploy", &context);
        assert_eq!(results.len(), 1);
        assert!(results[0].form_data().is_some());
        assert!(results[0].subtitle.contains("Missing argument: env"));
    }

    #[test]
    fn command_preferences_use_defaults_and_global_overrides() {
        let entries = vec![
            crate::search::commands::parse_command_entry(
                r#"
name = "Open Workspace"
command = "xdg-open {{pref:workspace}}/{{arg:project}}"
keyword = "ws"
permissions = ["shell"]
arguments = [
  { name = "project", type = "text", required = true }
]

[preferences]
workspace = "~/Code"
"#,
            )
            .unwrap(),
        ];
        let context = crate::placeholders::PlaceholderContext {
            query: "ws zeshicast".to_string(),
            clipboard: String::new(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::from([(
                "workspace".to_string(),
                "/src".to_string(),
            )])),
            now: UNIX_EPOCH,
        };

        let results = crate::search::commands::search_commands(&entries, "ws zeshicast", &context);
        assert_eq!(results.len(), 1);
        // Each value is independently quoted; shell concatenates the tokens.
        assert_eq!(results[0].value(), "xdg-open '/src'/'zeshicast'");
    }

    #[test]
    fn command_env_expands_arguments_and_preferences() {
        let entry = crate::search::commands::parse_command_entry(
            r#"
name = "Deploy"
command = "deploy"
keyword = "deploy"
arguments = [
  { name = "env", type = "enum", required = true, options = ["dev", "prod"] }
]

[preferences]
token = "default-token"

[env]
DEPLOY_ENV = "{{arg:env}}"
DEPLOY_TOKEN = "{{pref:token}}"
"#,
        )
        .unwrap();
        let command_match =
            crate::search::commands::match_command_entry(&entry, "deploy prod").unwrap();
        let context = crate::placeholders::PlaceholderContext {
            query: command_match.argument,
            clipboard: String::new(),
            args: command_match.args,
            preferences: Cow::Owned(crate::search::commands::command_preferences(
                &entry,
                &HashMap::from([("token".to_string(), "user-token".to_string())]),
            )),
            now: UNIX_EPOCH,
        };

        let env = crate::search::commands::command_env(&entry, &context);
        assert_eq!(env.get("DEPLOY_ENV").map(String::as_str), Some("prod"));
        assert_eq!(
            env.get("DEPLOY_TOKEN").map(String::as_str),
            Some("user-token")
        );
    }

    #[test]
    fn json_actions_parse_result_arrays() {
        let actions = crate::search::commands::parse_json_actions(
            r#"
[
  {
    "title": "Rust",
    "subtitle": "Open rust-lang.org",
    "icon": "emblem-web-symbolic",
    "action": { "type": "open_url", "value": "https://www.rust-lang.org" }
  },
  {
    "title": "Copy crate",
    "action": { "type": "copy", "value": "gtk4" }
  }
]
"#,
            "Extension",
            900,
            &[
                crate::action::Capability::Network,
                crate::action::Capability::ClipboardWrite,
            ],
        );

        assert_eq!(actions.len(), 2);
        assert_eq!(actions[0].title, "Rust");
        assert_eq!(actions[0].value(), "https://www.rust-lang.org");
        assert_eq!(actions[0].risk, crate::action::ActionRisk::Normal);
        assert_eq!(actions[1].value(), "gtk4");
    }

    #[test]
    fn json_shell_actions_are_marked_shell_risk() {
        let actions = crate::search::commands::parse_json_actions(
            r#"
[
  { "title": "Stop service", "action": { "type": "shell", "value": "systemctl stop demo" } }
]
"#,
            "Extension",
            900,
            &[crate::action::Capability::Shell],
        );

        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].risk, crate::action::ActionRisk::Shell);
        assert!(actions[0].risk.requires_confirmation());
    }

    #[test]
    fn json_shell_actions_without_shell_permission_are_blocked() {
        let actions = crate::search::commands::parse_json_actions(
            r#"
[
  { "title": "Stop service", "action": { "type": "shell", "value": "systemctl stop demo" } }
]
"#,
            "Extension",
            900,
            &[],
        );

        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].risk, crate::action::ActionRisk::Normal);
        assert_eq!(actions[0].value(), "Stop service");
        assert!(actions[0].subtitle.contains("requires permissions"));
    }

    #[test]
    fn json_actions_parse_results_object() {
        let actions = crate::search::commands::parse_json_actions(
            r#"
{
  "results": [
    { "title": "Open tmp", "action": { "type": "open_path", "value": "/tmp" } }
  ]
}
"#,
            "Extension",
            900,
            &[crate::action::Capability::Filesystem],
        );

        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].value(), "/tmp");
    }

    #[test]
    fn system_actions_hide_hazardous_entries_without_explicit_prefix() {
        let regular = crate::search::system::search_system_actions("power");
        assert!(regular.iter().all(|action| action.title != "Power off"));

        let explicit = crate::search::system::search_system_actions("system power");
        assert!(explicit.iter().any(|action| action.title == "Power off"));
        assert_eq!(
            explicit
                .iter()
                .find(|action| action.title == "Power off")
                .map(|action| action.risk),
            Some(crate::action::ActionRisk::SystemPower)
        );
    }

    #[test]
    fn audio_actions_show_on_vol_prefix() {
        let results = crate::search::system::search_audio_actions("vol");
        assert!(!results.is_empty());
        // Brightness shares the keys' list but is labelled for what it changes.
        for action in &results {
            let expected = if action.title.starts_with("Brightness") {
                "Display"
            } else {
                "Audio"
            };
            assert_eq!(action.category, expected, "{}", action.title);
        }
    }

    #[test]
    fn audio_actions_fuzzy_match_without_prefix() {
        let results = crate::search::system::search_audio_actions("mute");
        assert!(!results.is_empty());
        assert!(results.iter().any(|a| a.title.contains("Mute")));
    }

    #[test]
    fn network_actions_show_on_wifi_prefix() {
        let results = crate::search::system::search_network_actions("wifi");
        assert!(!results.is_empty());
        assert!(results.iter().all(|a| a.category == "Network"));
    }

    #[test]
    fn media_actions_show_on_media_prefix() {
        let results = crate::search::media::search_media_actions("media");
        assert!(!results.is_empty());
        assert!(results.iter().any(|a| a.title == "Play/pause"));
        assert!(results.iter().any(|a| a.title == "Next track"));
    }

    #[test]
    fn media_actions_fuzzy_match_without_prefix() {
        let results = crate::search::media::search_media_actions("pause");
        assert!(results.iter().any(|a| a.title == "Play/pause"));
    }

    #[test]
    fn notification_actions_show_on_notify_prefix() {
        let results = crate::search::notifications::search_notification_actions("notify");
        assert!(!results.is_empty());
        assert!(results.iter().all(|a| a.category == "Notifications"));
        assert!(results.iter().any(|a| a.title == "Toggle do not disturb"));
    }

    #[test]
    fn notification_actions_match_dnd_prefix() {
        let results = crate::search::notifications::search_notification_actions("dnd");
        assert!(results.iter().any(|a| a.title == "Toggle do not disturb"));
    }

    #[test]
    fn launcher_commands_are_searchable() {
        let app = crate::app::Zeshicast {
            apps: std::sync::Arc::default(),
            quicklinks: Vec::new(),
            snippets: std::sync::Arc::default(),
            commands: std::sync::Arc::default(),
            clipboard_history: Vec::new(),
            scripts: std::sync::Arc::default(),
            clipboard_timestamps: HashMap::new(),
            calc_history: Vec::new(),
            preferences: std::sync::Arc::default(),
            preferences_writable: true,
            aliases: HashMap::new(),
            pins: HashSet::new(),
            disabled: HashSet::new(),
            recent: Vec::new(),
            frequencies: std::sync::Arc::default(),
            extensions: std::sync::Arc::default(),
            files: Default::default(),
            storage_error: None,
            storage_error_retryable: false,
            config_dir: PathBuf::from("/tmp/zeshicast-test"),
        };

        assert!(
            app.search("dashboard")
                .iter()
                .any(|action| action.launcher_command()
                    == Some(crate::action::LauncherCommand::Dashboard))
        );
        assert!(app.search("network").iter().any(
            |action| action.launcher_command() == Some(crate::action::LauncherCommand::Network)
        ));
        assert!(
            app.search("audio")
                .iter()
                .any(|action| action.launcher_command()
                    == Some(crate::action::LauncherCommand::Audio))
        );
        assert!(
            app.search("media")
                .iter()
                .any(|action| action.launcher_command()
                    == Some(crate::action::LauncherCommand::Media))
        );
        assert!(
            app.search("system monitor")
                .iter()
                .any(|action| action.launcher_command()
                    == Some(crate::action::LauncherCommand::SystemMonitor))
        );
        assert!(
            app.search("notifications")
                .iter()
                .any(|action| action.launcher_command()
                    == Some(crate::action::LauncherCommand::Notifications))
        );
        assert!(app.search("ai chat").iter().any(
            |action| action.launcher_command() == Some(crate::action::LauncherCommand::AiChat)
        ));
    }

    #[test]
    fn feature_toggles_hide_root_actions() {
        let mut preferences = HashMap::new();
        preferences.insert("media_enabled".to_string(), "false".to_string());
        preferences.insert("notifications_enabled".to_string(), "false".to_string());
        preferences.insert("ai_enabled".to_string(), "false".to_string());

        let app = crate::app::Zeshicast {
            apps: std::sync::Arc::default(),
            quicklinks: Vec::new(),
            snippets: std::sync::Arc::default(),
            commands: std::sync::Arc::default(),
            clipboard_history: Vec::new(),
            scripts: std::sync::Arc::default(),
            clipboard_timestamps: HashMap::new(),
            calc_history: Vec::new(),
            preferences: preferences.into(),
            preferences_writable: true,
            aliases: HashMap::new(),
            pins: HashSet::new(),
            disabled: HashSet::new(),
            recent: Vec::new(),
            frequencies: std::sync::Arc::default(),
            extensions: std::sync::Arc::default(),
            files: Default::default(),
            storage_error: None,
            storage_error_retryable: false,
            config_dir: PathBuf::from("/tmp/zeshicast-test"),
        };

        assert!(
            app.search("media")
                .iter()
                .all(|action| action.launcher_command()
                    != Some(crate::action::LauncherCommand::Media)
                    && action.category != "Media")
        );
        assert!(
            app.search("notifications")
                .iter()
                .all(|action| action.launcher_command()
                    != Some(crate::action::LauncherCommand::Notifications)
                    && action.category != "Notifications")
        );
        assert!(
            app.search("ai chat")
                .iter()
                .all(|action| action.launcher_command()
                    != Some(crate::action::LauncherCommand::AiChat)
                    && action.category != "AI")
        );
    }

    #[test]
    fn quick_ai_defaults_to_ollama_generate() {
        let actions = crate::search::web::search_ai("ai explain gtk-rs", &HashMap::new());
        assert_eq!(actions.len(), 1);
        match &actions[0].kind {
            crate::action::ActionKind::HttpCopy(crate::action::HttpRequest::LocalAiGenerate {
                endpoint,
                model,
                query,
            }) => {
                assert_eq!(endpoint, "http://localhost:11434");
                assert!(model.is_empty());
                assert_eq!(query, "explain gtk-rs");
            }
            other => panic!("unexpected quick AI action: {other:?}"),
        }
    }

    #[test]
    fn niri_actions_only_on_explicit_prefix() {
        assert!(crate::search::windows::search_niri_actions("screenshot").is_empty());
        assert!(crate::search::windows::search_niri_actions("workspace").is_empty());
        let with_prefix = crate::search::windows::search_niri_actions("niri screenshot");
        assert!(!with_prefix.is_empty());
        assert!(with_prefix.iter().all(|a| a.category == "Niri"));
    }

    #[test]
    fn niri_actions_show_all_on_bare_niri() {
        let results = crate::search::windows::search_niri_actions("niri");
        assert!(!results.is_empty());
    }

    #[test]
    fn hyprland_actions_only_on_explicit_prefix() {
        assert!(crate::search::windows::search_hyprland_actions("screenshot").is_empty());
        assert!(crate::search::windows::search_hyprland_actions("workspace").is_empty());
        let with_hypr = crate::search::windows::search_hyprland_actions("hypr screenshot");
        assert!(!with_hypr.is_empty());
        assert!(with_hypr.iter().all(|a| a.category == "Hyprland"));
        let with_hyprland = crate::search::windows::search_hyprland_actions("hyprland fullscreen");
        assert!(!with_hyprland.is_empty());
        assert!(with_hyprland.iter().all(|a| a.category == "Hyprland"));
    }

    #[test]
    fn hyprland_actions_show_all_on_bare_prefix() {
        let results_hypr = crate::search::windows::search_hyprland_actions("hypr");
        assert!(!results_hypr.is_empty());
        let results_hyprland = crate::search::windows::search_hyprland_actions("hyprland");
        assert!(!results_hyprland.is_empty());
    }

    #[test]
    fn sway_actions_only_on_explicit_prefix() {
        assert!(crate::search::windows::search_sway_actions("screenshot").is_empty());
        assert!(crate::search::windows::search_sway_actions("workspace").is_empty());
        let with_prefix = crate::search::windows::search_sway_actions("sway screenshot");
        assert!(!with_prefix.is_empty());
        assert!(with_prefix.iter().all(|a| a.category == "Sway"));
    }

    #[test]
    fn sway_actions_show_all_on_bare_sway() {
        let results = crate::search::windows::search_sway_actions("sway");
        assert!(!results.is_empty());
    }

    #[test]
    fn process_search_builds_kill_actions() {
        let processes = vec![crate::search::processes::ProcessEntry {
            pid: 4242,
            name: "zeshicast".to_string(),
            command: "target/debug/zeshicast-gtk --daemon".to_string(),
            start_time: Some(1),
        }];

        let actions = crate::search::processes::search_process_entries(&processes, "zesh");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].category, "Process");
        // A known start time routes the kill through the identity-checked
        // variant instead of a bare `kill <pid>` shell string.
        assert!(matches!(
            actions[0].kind,
            crate::action::ActionKind::KillProcess { pid: 4242, .. }
        ));
        assert_eq!(actions[0].risk, crate::action::ActionRisk::ProcessKill);
        assert!(actions[0].subtitle.contains("target/debug/zeshicast-gtk"));
    }

    #[test]
    fn executor_requests_confirmation_for_power_action() {
        let action = crate::action::Action::new(
            "System",
            "Power Off",
            crate::action::ActionKind::Shell(crate::action::ShellCommand::new(
                "systemctl poweroff",
            )),
            0,
        )
        .with_risk(crate::action::ActionRisk::SystemPower);

        assert_eq!(
            action.execution_decision(),
            crate::action::ExecutionDecision::NeedsConfirmation(
                crate::action::ActionRisk::SystemPower
            )
        );
        assert_eq!(
            crate::action::ExecutionPolicy::confirmed().decide(&action),
            crate::action::ExecutionDecision::RunNow
        );
    }

    #[test]
    fn executor_allows_copy_without_confirmation() {
        let action = crate::action::Action::new(
            "Clipboard",
            "Copy",
            crate::action::ActionKind::Copy("value".to_string()),
            0,
        );

        assert_eq!(
            action.execution_decision(),
            crate::action::ExecutionDecision::RunNow
        );
    }

    #[test]
    fn executor_denies_non_executable_action() {
        let action =
            crate::action::Action::new("Command", "Deferred", crate::action::ActionKind::None, 0);

        assert!(matches!(
            action.execution_decision(),
            crate::action::ExecutionDecision::Denied(_)
        ));
    }

    #[test]
    fn cmdline_decodes_nul_separated_arguments() {
        assert_eq!(
            crate::search::processes::decode_cmdline(b"zeshicast-gtk\0--daemon\0"),
            "zeshicast-gtk --daemon"
        );
    }

    /// `gui` must add widgets, not capability (P5.1).
    ///
    /// A service or an execution path that a headless build can use belongs to
    /// `desktop`, which is what the CLI is built with. Gating one on `gui` is
    /// how media actions came to do nothing outside the GTK build while looking
    /// implemented, and `gui` is what the daemon needed for its D-Bus work.
    #[test]
    fn the_gui_feature_is_widgets_on_top_of_the_desktop_build() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let manifest =
            std::fs::read_to_string(root.join("Cargo.toml")).expect("readable Cargo.toml");
        let features = manifest
            .split("[features]")
            .nth(1)
            .expect("a [features] table")
            .to_string();

        let feature_line = |name: &str| {
            features
                .lines()
                .find(|line| line.starts_with(&format!("{name} =")))
                .unwrap_or_else(|| panic!("a {name} feature"))
                .to_string()
        };

        let gui = feature_line("gui");
        assert!(
            gui.contains("\"desktop\""),
            "gui must imply desktop, or the daemon is the only build that works: {gui}"
        );

        let desktop = feature_line("desktop");
        for dependency in ["dep:gio", "dep:glib"] {
            assert!(
                desktop.contains(dependency),
                "desktop provides the D-Bus services and needs {dependency}: {desktop}"
            );
        }
        assert!(
            !desktop.contains("dep:gtk"),
            "desktop must not drag in the widgets: {desktop}"
        );

        // The second half of the rule: nothing outside the widget modules may
        // reach for the toolkit, otherwise a service could not be built without
        // it. `NEEDLE` is spelled in two pieces so this test's own source does
        // not match the scan.
        const NEEDLE: &str = concat!("gt", "k::");

        // `root` is passed in so the helper stays a plain fn (no closure).
        fn scan(root: &std::path::Path, directory: &std::path::Path, hits: &mut Vec<String>) {
            for entry in std::fs::read_dir(directory).expect("readable source directory") {
                let path = entry.expect("directory entry").path();
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_string();
                if path.is_dir() {
                    // `ui` is the widgets, `bin/zeshicast-gtk.rs` is their
                    // entry point.
                    if name != "ui" && name != "bin" {
                        scan(root, &path, hits);
                    }
                    continue;
                }
                if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("readable source file");
                if text.contains(NEEDLE) {
                    hits.push(
                        path.strip_prefix(root)
                            .unwrap_or(&path)
                            .display()
                            .to_string(),
                    );
                }
            }
        }

        let mut hits = Vec::new();
        scan(root, &root.join("src"), &mut hits);
        assert!(
            hits.is_empty(),
            "the widget toolkit leaked out of src/ui: {hits:?}"
        );
    }

    /// The daemon unit must not restrict what it launches (P4.1).
    ///
    /// systemd applies these directives to the daemon's children too -- mount
    /// namespaces, seccomp filters, W^X and capability bounds are inherited
    /// across fork+exec -- so each one listed here was observed to break
    /// something a user can start from the palette. `docs/security.md` records
    /// what each of them broke. Keep this list in step with that table.
    #[test]
    fn the_daemon_unit_does_not_restrict_what_it_launches() {
        const INHERITED_AND_BREAKING: &[&str] = &[
            "ProtectSystem",
            "ProtectHome",
            "PrivateTmp",
            "ReadWritePaths",
            "MemoryDenyWriteExecute",
            "SystemCallFilter",
            "SystemCallArchitectures",
            "RestrictSUIDSGID",
            "LockPersonality",
            "RestrictRealtime",
            "CapabilityBoundingSet",
            "RestrictAddressFamilies",
        ];

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for unit in ["flake.nix", "packaging/zeshicast-gtk.service"] {
            let text = std::fs::read_to_string(root.join(unit))
                .unwrap_or_else(|error| panic!("cannot read {unit}: {error}"));
            for directive in INHERITED_AND_BREAKING {
                assert!(
                    !text.contains(directive),
                    "{unit} sets {directive}, which every launched application inherits"
                );
            }
            assert!(
                text.contains("NoNewPrivileges"),
                "{unit} must keep the one deliberate restriction"
            );
        }
    }

    /// Execution paths must go through `crate::process` (and, for a user
    /// action, `crate::action`'s `execute()`/`preflight` gate). The three paths
    /// N-15 named built their own `Command`; this guard keeps a new producer
    /// from quietly doing the same.
    #[test]
    fn action_execution_modules_do_not_build_their_own_command() {
        const GUARDED: &[&str] = &[
            "src/search/commands.rs",
            "src/search/scripts.rs",
            "src/services/text_input.rs",
        ];

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for relative in GUARDED {
            let source = std::fs::read_to_string(root.join(relative))
                .unwrap_or_else(|error| panic!("cannot read {relative}: {error}"));
            // Anything after the first test module is not shipped.
            let production = source.split("#[cfg(test)]").next().unwrap_or(&source);
            assert!(
                !builds_own_command(production),
                "{relative} must spawn through crate::process, not a raw Command (N-15)"
            );
        }
    }

    /// Whether `source` contains a bare `Command::new(` (not `ShellCommand::new`
    /// or `ProcessCommand::new`).
    fn builds_own_command(source: &str) -> bool {
        let needle = "Command::new(";
        let mut start = 0;
        while let Some(index) = source[start..].find(needle) {
            let absolute = start + index;
            let preceded_by_identifier = source[..absolute]
                .chars()
                .next_back()
                .is_some_and(|character| character.is_ascii_alphanumeric() || character == '_');
            if !preceded_by_identifier {
                return true;
            }
            start = absolute + needle.len();
        }
        false
    }

    /// Every test named by a document must exist (P5.6).
    ///
    /// `docs/security.md` states the security model and `docs/remediation-
    /// acceptance.md` maps every review finding to its step and its test; both
    /// name the test that keeps a claim true in an HTML comment, invisible when
    /// rendered: `<!-- test: name -->`. Without this check a renamed or deleted
    /// test would leave a document asserting something nothing verifies.
    #[test]
    fn documented_invariants_have_the_tests_they_name() {
        fn collect_sources(dir: &std::path::Path, out: &mut String) {
            for entry in std::fs::read_dir(dir).expect("read src") {
                let path = entry.expect("directory entry").path();
                if path.is_dir() {
                    collect_sources(&path, out);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    out.push_str(&std::fs::read_to_string(&path).expect("read source file"));
                    out.push('\n');
                }
            }
        }

        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut sources = String::new();
        collect_sources(&root.join("src"), &mut sources);

        // Every `#[test] fn name` in the tree, however deeply indented (a test
        // that lives in a nested module is indented with it) and whatever
        // attributes follow the `#[test]`.
        let lines: Vec<&str> = sources.lines().collect();
        let mut tests = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if line.trim() != "#[test]" {
                continue;
            }
            for next in lines[index + 1..].iter().take(4) {
                let trimmed = next.trim();
                if let Some(rest) = trimmed.strip_prefix("fn ")
                    && let Some(name) = rest.split('(').next()
                {
                    tests.push(name.to_string());
                    break;
                }
                if !trimmed.starts_with('#') && !trimmed.starts_with("///") {
                    break;
                }
            }
        }

        // A document that names nothing is a document nobody checks.
        for (document, minimum) in [
            ("docs/security.md", 30),
            ("docs/extensions.md", 15),
            ("docs/extensions-registry.md", 9),
            ("docs/remediation-acceptance.md", 45),
        ] {
            let text = std::fs::read_to_string(root.join(document))
                .unwrap_or_else(|error| panic!("cannot read {document}: {error}"));
            let mut named = 0;
            // The marker can sit anywhere in a line: `docs/security.md` puts it
            // under a claim, the acceptance table inside a row.
            for chunk in text.split("<!-- test:").skip(1) {
                let Some(end) = chunk.find("-->") else {
                    continue;
                };
                let name = chunk[..end].trim();
                assert!(
                    tests.contains(&name.to_string()),
                    "{document} names the test `{name}`, which no longer exists"
                );
                named += 1;
            }
            assert!(
                named >= minimum,
                "{document} should point at the tests behind its claims; found {named}"
            );
        }
    }
}

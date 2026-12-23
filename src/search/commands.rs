use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
// The palette's own machinery: a JSON command's stdout becomes rows, so only a
// build with a results list can consume it (P5.1).
#[cfg(feature = "gui")]
use std::io;
use std::path::{Path, PathBuf};

use crate::action::intent::has_capability;
pub(crate) use crate::action::intent::{ActionIntent, gate_action_intent};
use crate::action::{
    Action, ActionForm, ActionFormCommand, ActionFormField, ActionKind, ActionRisk, Capability,
    CapabilitySet, CommandArgumentKind, JsonCommandAction, ProcessCommand, ShellCommand,
};
use crate::config::{normalize_alias, toml_value_string};
use crate::extensions::{ExtensionManifest, ExtensionOrigin};
use crate::placeholders::{
    PlaceholderContext, expand_placeholders, expand_placeholders_shell, reads_clipboard,
};
use crate::search::fuzzy_score;
use crate::search::named_values::tagged_subtitle;

#[derive(Debug, Clone)]
pub(crate) struct CommandEntry {
    pub(crate) name: String,
    pub(crate) command: String,
    pub(crate) program: Option<String>,
    pub(crate) args: Vec<String>,
    pub(crate) env: HashMap<String, String>,
    pub(crate) mode: CommandMode,
    pub(crate) category: String,
    pub(crate) keyword: Option<String>,
    pub(crate) argument_hint: String,
    pub(crate) arguments: Vec<CommandArgument>,
    pub(crate) preferences: HashMap<String, String>,
    pub(crate) tags: Vec<String>,
    pub(crate) icon_name: String,
    pub(crate) description: String,
    pub(crate) permissions: Vec<String>,
    pub(crate) capabilities: Vec<Capability>,
    pub(crate) origin: Option<ExtensionOrigin>,
    /// `permissions` as the command file wrote them, before the manifest
    /// ceiling narrowed them; the extension screen shows both (Q5.5).
    pub(crate) declared_permissions: Vec<String>,
}

impl CommandEntry {
    fn search_text(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.name,
            self.description,
            self.category,
            self.tags.join(" "),
            self.keyword.as_deref().unwrap_or_default()
        )
    }

    /// Whether any part of the command inserts the clipboard.
    pub(crate) fn reads_clipboard(&self) -> bool {
        std::iter::once(&self.command)
            .chain(&self.program)
            .chain(&self.args)
            .chain(self.env.values())
            .any(|template| reads_clipboard(template))
    }

    /// The extension manifest is a ceiling, not a grant: `effective =
    /// declared ∩ manifest`. A command may narrow its own permissions further
    /// but can never widen what the manifest granted (see P1.8).
    pub(crate) fn with_extension_origin(mut self, origin: ExtensionOrigin) -> Self {
        let manifest = CapabilitySet::new(parse_capabilities(&origin.capabilities));
        let effective = parse_capabilities(&self.permissions)
            .into_iter()
            .filter(|capability| manifest.allows(*capability))
            .collect::<Vec<_>>();
        self.permissions = effective
            .iter()
            .map(|capability| capability.label().to_string())
            .collect();
        self.capabilities = effective;
        self.origin = Some(origin);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandMode {
    Shell,
    Argv,
    Json,
}

#[derive(Debug, Clone)]
pub(crate) struct CommandArgument {
    pub(crate) name: String,
    pub(crate) kind: CommandArgumentKind,
    pub(crate) required: bool,
    pub(crate) default: String,
    pub(crate) options: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct CommandMatch {
    pub(crate) score: i32,
    pub(crate) argument: String,
    pub(crate) args: HashMap<String, String>,
    missing: Vec<String>,
}

#[derive(Debug, Clone)]
struct ArgumentBinding {
    values: HashMap<String, String>,
    missing: Vec<String>,
}

pub(crate) fn load_command_entries(dir: &Path) -> Vec<CommandEntry> {
    load_command_entries_from_paths(command_paths_in_dir(dir), None)
}

pub(crate) fn load_extension_command_entries(manifests: &[ExtensionManifest]) -> Vec<CommandEntry> {
    manifests
        .iter()
        .flat_map(|manifest| {
            load_command_entries_from_paths(
                manifest.commands.clone(),
                Some(manifest.origin.clone()),
            )
        })
        .collect()
}

fn command_paths_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("toml"))
        .collect()
}

fn load_command_entries_from_paths(
    paths: Vec<PathBuf>,
    origin: Option<ExtensionOrigin>,
) -> Vec<CommandEntry> {
    let mut commands = Vec::new();
    for path in paths {
        let content = fs::read_to_string(&path).ok();
        let Some(mut command) = content.as_deref().and_then(parse_command_entry) else {
            eprintln!("failed to parse command: {}", path.display());
            continue;
        };
        for format in content
            .as_deref()
            .map(crate::placeholders::invalid_date_formats_in)
            .unwrap_or_default()
        {
            log::warn!(
                "{}: `{format}` is not a valid strftime template; date placeholders using it are shown literally",
                path.display()
            );
        }
        if let Some(origin) = &origin {
            command = command.with_extension_origin(origin.clone());
        }
        commands.push(command);
    }

    commands
}

pub(crate) fn parse_command_entry(input: &str) -> Option<CommandEntry> {
    let table = input.parse::<toml::Table>().ok()?;
    let name = toml_required_string(&table, "name")?;
    let env = parse_env_table(table.get("env"));
    let mode = toml_optional_string(&table, "mode")
        .as_deref()
        .and_then(parse_command_mode)
        .unwrap_or(CommandMode::Shell);
    let command = toml_optional_string(&table, "command").unwrap_or_default();
    let program = toml_optional_string(&table, "program");
    let args = toml_string_array(&table, "args");
    match mode {
        CommandMode::Shell | CommandMode::Json if command.is_empty() => return None,
        CommandMode::Argv if program.as_deref().unwrap_or_default().is_empty() => return None,
        _ => {}
    }
    let category = toml_optional_string(&table, "category")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "Command".to_string());
    let icon_name = toml_optional_string(&table, "icon")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "utilities-terminal-symbolic".to_string());
    let keyword = toml_optional_string(&table, "keyword")
        .map(|value| normalize_alias(&value))
        .filter(|value| !value.is_empty());
    let argument_hint = toml_optional_string(&table, "argument_hint").unwrap_or_default();
    let arguments = parse_command_arguments(&table);
    let preferences = parse_preferences_table(table.get("preferences"));
    let description = toml_optional_string(&table, "description").unwrap_or_default();
    let tags = toml_string_array(&table, "tags");
    let permissions = toml_string_array(&table, "permissions");
    let capabilities = parse_capabilities(&permissions);

    Some(CommandEntry {
        name,
        command,
        program,
        args,
        env,
        mode,
        category,
        keyword,
        argument_hint,
        arguments,
        preferences,
        tags,
        icon_name,
        description,
        declared_permissions: permissions.clone(),
        permissions,
        capabilities,
        origin: None,
    })
}

pub(crate) fn parse_capabilities(permissions: &[String]) -> Vec<Capability> {
    let mut capabilities = Vec::new();
    for permission in permissions {
        let Some(capability) = parse_capability(permission) else {
            continue;
        };
        if !capabilities.contains(&capability) {
            capabilities.push(capability);
        }
    }
    capabilities
}

fn parse_capability(permission: &str) -> Option<Capability> {
    match permission.trim().to_lowercase().replace('-', "_").as_str() {
        "shell" | "run" | "exec" => Some(Capability::Shell),
        "network" | "net" => Some(Capability::Network),
        "filesystem" | "fs" => Some(Capability::Filesystem),
        "clipboard_read" | "clipboardread" => Some(Capability::ClipboardRead),
        "clipboard_write" | "clipboardwrite" | "clipboard" => Some(Capability::ClipboardWrite),
        "open_url" | "openurl" | "url" => Some(Capability::OpenUrl),
        "open_path" | "openpath" | "path" => Some(Capability::OpenPath),
        _ => None,
    }
}

fn parse_command_mode(mode: &str) -> Option<CommandMode> {
    match mode.trim().to_lowercase().as_str() {
        "shell" | "run" => Some(CommandMode::Shell),
        "argv" | "exec" | "process" => Some(CommandMode::Argv),
        "json" | "list" => Some(CommandMode::Json),
        _ => None,
    }
}

fn parse_command_arguments(table: &toml::Table) -> Vec<CommandArgument> {
    table
        .get("arguments")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_table())
        .filter_map(parse_command_argument)
        .collect()
}

fn parse_command_argument(table: &toml::Table) -> Option<CommandArgument> {
    let name = toml_required_string(table, "name")?;
    let kind = toml_optional_string(table, "type")
        .as_deref()
        .and_then(parse_command_argument_kind)
        .unwrap_or(CommandArgumentKind::Text);
    let required = table
        .get("required")
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    let default = toml_optional_string(table, "default").unwrap_or_default();
    let options = toml_string_array(table, "options");

    Some(CommandArgument {
        name,
        kind,
        required,
        default,
        options,
    })
}

fn parse_command_argument_kind(kind: &str) -> Option<CommandArgumentKind> {
    match kind.trim().to_lowercase().as_str() {
        "text" | "string" => Some(CommandArgumentKind::Text),
        "number" | "float" | "integer" | "int" => Some(CommandArgumentKind::Number),
        "path" | "file" | "folder" => Some(CommandArgumentKind::Path),
        "bool" | "boolean" => Some(CommandArgumentKind::Bool),
        "enum" | "select" | "choice" => Some(CommandArgumentKind::Enum),
        _ => None,
    }
}

fn toml_required_string(table: &toml::Table, key: &str) -> Option<String> {
    toml_optional_string(table, key).filter(|value| !value.is_empty())
}

fn toml_optional_string(table: &toml::Table, key: &str) -> Option<String> {
    table
        .get(key)?
        .as_str()
        .map(|value| value.trim().to_string())
}

fn toml_string_array(table: &toml::Table, key: &str) -> Vec<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_preferences_table(value: Option<&toml::Value>) -> HashMap<String, String> {
    value
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|table| table.iter())
        .filter_map(|(key, value)| toml_value_string(value).map(|value| (key.clone(), value)))
        .collect()
}

fn parse_env_table(value: Option<&toml::Value>) -> HashMap<String, String> {
    value
        .and_then(toml::Value::as_table)
        .into_iter()
        .flat_map(|table| table.iter())
        .filter_map(|(key, value)| {
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            toml_value_string(value).map(|value| (key.to_string(), value))
        })
        .collect()
}

pub(crate) fn search_commands(
    entries: &[CommandEntry],
    query: &str,
    context: &PlaceholderContext<'_>,
) -> Vec<Action> {
    entries
        .iter()
        .flat_map(|entry| {
            let command_match = match_command_entry(entry, query)?;
            let merged_preferences = command_preferences(entry, &context.preferences);
            let command_context = PlaceholderContext {
                query: command_match.argument.clone(),
                clipboard: context.clipboard.clone(),
                args: command_match.args.clone(),
                preferences: Cow::Owned(merged_preferences),
                now: context.now,
            };
            let env = command_env(entry, &command_context);

            // A JSON command is the deferred list action however it was
            // found: matched by name instead of its keyword it used to become
            // a plain shell run whose result list was thrown away.
            if entry.mode == CommandMode::Json && command_match.missing.is_empty() {
                let command = expand_placeholders_shell(&entry.command, &command_context);
                let shell_command =
                    ShellCommand::with_env(command, env).with_template(&entry.command);
                return Some(vec![with_entry_origin(
                    json_command_action(entry, shell_command, command_match.score),
                    entry,
                )]);
            }

            let command_display = command_display(entry, &command_context);
            let mut subtitle = command_subtitle(entry, &command_display, &command_match.missing);
            let capabilities = effective_capabilities(entry);
            let (kind, icon_name) =
                match (capability_denial(entry), command_match.missing.is_empty()) {
                    (Some(reason), _) => {
                        subtitle = reason.to_string();
                        (ActionKind::None, "dialog-warning-symbolic")
                    }
                    (None, true) => match entry.mode {
                        CommandMode::Argv => (
                            ActionKind::Command(
                                argv_process_command(entry, &command_context, env)
                                    .with_template(form_command(entry).display()),
                            ),
                            entry.icon_name.as_str(),
                        ),
                        CommandMode::Shell | CommandMode::Json => {
                            let command =
                                expand_placeholders_shell(&entry.command, &command_context);
                            let shell_command =
                                ShellCommand::with_env(command, env).with_template(&entry.command);
                            (ActionKind::Shell(shell_command), entry.icon_name.as_str())
                        }
                    },
                    (None, false) => {
                        let fields = entry
                            .arguments
                            .iter()
                            .filter(|arg| command_match.missing.contains(&arg.name))
                            .map(|arg| ActionFormField {
                                name: arg.name.clone(),
                                kind: arg.kind,
                                required: arg.required,
                                default: arg.default.clone(),
                                options: arg.options.clone(),
                                current_value: command_match
                                    .args
                                    .get(&arg.name)
                                    .cloned()
                                    .unwrap_or_default(),
                                percent_encoded: false,
                            })
                            .collect();
                        let form = ActionForm {
                            name: entry.name.clone(),
                            fields,
                            command: form_command(entry),
                            env: entry.env.clone(),
                            preferences: command_context.preferences.into_owned(),
                            current_args: command_match.args.clone(),
                            partial_query: command_match.argument.clone(),
                            capabilities: capabilities.clone(),
                            // A form is never more trusted than the command it
                            // came from; submission asks for confirmation.
                            risk: ActionRisk::Shell,
                        };
                        (ActionKind::Form(form), "dialog-question-symbolic")
                    }
                };

            let mut action =
                Action::new(&entry.category, &entry.name, kind, command_match.score + 85)
                    .with_subtitle(subtitle)
                    .with_icon(icon_name)
                    .with_capabilities(capabilities.clone());
            // Anything that can execute code (directly or via a form) asks for
            // confirmation; `None` (blocked) and JSON producers keep their own
            // risk, which is set where the action is built.
            if matches!(
                action.kind,
                ActionKind::Shell(_) | ActionKind::Command(_) | ActionKind::Form(_)
            ) {
                action = action.with_risk(ActionRisk::Shell);
            }

            Some(vec![with_entry_origin(action, entry)])
        })
        .flatten()
        .collect()
}

/// Tag a row with the extension its command came from, for the audit log.
fn with_entry_origin(action: Action, entry: &CommandEntry) -> Action {
    match &entry.origin {
        Some(origin) => action.with_origin(origin.id.clone()),
        None => action,
    }
}

const BLOCKED_LACKS_SHELL: &str = "Blocked: command manifest lacks permissions = [\"shell\"]";
const BLOCKED_LACKS_CLIPBOARD: &str =
    "Blocked: {{clipboard}} requires permissions = [\"clipboard_read\"]";

/// `Some(reason)` when the command must not run at all (not even as a form).
///
/// Shell and JSON producer commands always need `sh -c`; an argv command from
/// an extension is not a loophole and needs the manifest to grant
/// `shell`/`exec` too. A hand-written argv command in the user's own config dir
/// has no manifest behind it and is gated by the confirmation prompt instead.
///
/// An extension command that inserts the clipboard has to say so. This keeps
/// the permission list honest; it is no sandbox, as code that runs can read
/// the clipboard on its own.
pub(crate) fn capability_denial(entry: &CommandEntry) -> Option<&'static str> {
    if has_capability(&entry.capabilities, Capability::Shell) {
        let undeclared = entry.origin.is_some()
            && entry.reads_clipboard()
            && !has_capability(&entry.capabilities, Capability::ClipboardRead);
        return undeclared.then_some(BLOCKED_LACKS_CLIPBOARD);
    }
    match entry.mode {
        CommandMode::Shell | CommandMode::Json => Some(BLOCKED_LACKS_SHELL),
        CommandMode::Argv if entry.origin.is_some() => Some(BLOCKED_LACKS_SHELL),
        CommandMode::Argv => None,
    }
}

/// Capabilities handed to the action/form built from `entry`.
fn effective_capabilities(entry: &CommandEntry) -> CapabilitySet {
    let mut capabilities = CapabilitySet::new(entry.capabilities.clone());
    if entry.mode == CommandMode::Argv && entry.origin.is_none() {
        // Local argv command: it executes a program directly (no `sh -c`) and
        // is confirmed before running, so it may carry the shell capability.
        capabilities.grant(Capability::Shell);
    }
    capabilities
}

fn command_display(entry: &CommandEntry, context: &PlaceholderContext<'_>) -> String {
    match entry.mode {
        CommandMode::Argv => argv_process_command(entry, context, HashMap::new()).display(),
        CommandMode::Shell | CommandMode::Json => {
            expand_placeholders_shell(&entry.command, context)
        }
    }
}

fn argv_process_command(
    entry: &CommandEntry,
    context: &PlaceholderContext<'_>,
    env: HashMap<String, String>,
) -> ProcessCommand {
    let program = entry
        .program
        .as_deref()
        .map(|program| expand_placeholders(program, context))
        .unwrap_or_default();
    let args = entry
        .args
        .iter()
        .map(|arg| expand_placeholders(arg, context))
        .collect();
    ProcessCommand::with_env(program, args, env)
}

fn form_command(entry: &CommandEntry) -> ActionFormCommand {
    match entry.mode {
        CommandMode::Argv => ActionFormCommand::Argv {
            program: entry.program.clone().unwrap_or_default(),
            args: entry.args.clone(),
        },
        CommandMode::Shell | CommandMode::Json => ActionFormCommand::Shell(entry.command.clone()),
    }
}

fn json_command_action(entry: &CommandEntry, command: ShellCommand, score: i32) -> Action {
    let capabilities = CapabilitySet::new(entry.capabilities.clone());
    if let Some(reason) = capability_denial(entry) {
        return Action::new(&entry.category, &entry.name, ActionKind::None, score + 1)
            .with_subtitle(reason)
            .with_icon("dialog-warning-symbolic")
            .with_capabilities(capabilities);
    }

    let command_value = command.command.clone();
    Action::new(
        &entry.category,
        &entry.name,
        ActionKind::JsonCommand(JsonCommandAction {
            category: entry.category.clone(),
            command,
            capabilities: entry.capabilities.clone(),
            score: score + 100,
            origin: entry.origin.as_ref().map(|origin| origin.id.clone()),
        }),
        score + 85,
    )
    .with_subtitle(format!("Run JSON command - {command_value}"))
    .with_icon(&entry.icon_name)
    .with_risk(ActionRisk::Shell)
    .with_capabilities(capabilities)
}

#[cfg(feature = "gui")]
pub(crate) fn run_json_command_actions(action: &JsonCommandAction) -> Vec<Action> {
    match run_json_command(&action.command) {
        Ok(stdout) => parse_json_actions(
            &stdout,
            &action.category,
            action.score,
            &action.capabilities,
        )
        .into_iter()
        .map(|result| match &action.origin {
            Some(extension) => result.with_origin(extension.clone()),
            None => result,
        })
        .collect(),
        Err(error) => vec![
            Action::new(
                &action.category,
                "JSON command failed",
                ActionKind::None,
                action.score,
            )
            .with_subtitle(format!("JSON command failed: {error}"))
            .with_icon("dialog-warning-symbolic"),
        ],
    }
}

/// Bound JSON commands so slow scripts do not occupy the worker indefinitely.
#[cfg(feature = "gui")]
const JSON_COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(1);
#[cfg(feature = "gui")]
const JSON_STDOUT_LIMIT_BYTES: u64 = 512 * 1024;
#[cfg(feature = "gui")]
const JSON_STDERR_LIMIT_BYTES: u64 = 8 * 1024;

#[cfg(feature = "gui")]
fn run_json_command(command: &ShellCommand) -> io::Result<String> {
    let mut cmd = crate::process::shell_command(&command.command, &command.env);

    // Drain the pipes while waiting (N-4): a command that writes more than the
    // ~64 KiB pipe buffer used to block in `write` until the 1 s deadline killed
    // it, so the advertised 512 KiB stdout budget was unreachable.
    let run = crate::process::run_capped(
        &mut cmd,
        JSON_COMMAND_TIMEOUT,
        JSON_STDOUT_LIMIT_BYTES as usize,
        JSON_STDERR_LIMIT_BYTES as usize,
    )?;

    if run.timed_out {
        return Err(io::Error::other("json command timed out"));
    }
    if run.stdout_truncated {
        return Err(io::Error::other("json command stdout exceeded 512 KiB"));
    }

    if !run.status.success() {
        let mut stderr: String = String::from_utf8_lossy(&run.stderr)
            .trim()
            .chars()
            .take(160)
            .collect();
        if run.stderr_truncated {
            stderr.push('…');
        }
        return Err(io::Error::other(stderr));
    }

    Ok(String::from_utf8_lossy(&run.stdout).into_owned())
}

#[cfg(any(feature = "gui", test))]
pub(crate) fn parse_json_actions(
    input: &str,
    category: &str,
    base_score: i32,
    capabilities: &[Capability],
) -> Vec<Action> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(input) else {
        return vec![
            Action::new(
                category,
                "Invalid JSON output",
                ActionKind::None,
                base_score,
            )
            .with_subtitle("Expected an array or {\"results\": [...]}")
            .with_icon("dialog-warning-symbolic"),
        ];
    };

    let values = value
        .as_array()
        .or_else(|| value.get("results").and_then(serde_json::Value::as_array));

    let Some(values) = values else {
        return Vec::new();
    };

    values
        .iter()
        .take(crate::search::MAX_RESULTS)
        .enumerate()
        .filter_map(|(index, value)| {
            parse_json_action(value, category, base_score - index as i32, capabilities)
        })
        .collect()
}

#[cfg(any(feature = "gui", test))]
fn parse_json_action(
    value: &serde_json::Value,
    category: &str,
    score: i32,
    capabilities: &[Capability],
) -> Option<Action> {
    let title = json_string(value, "title")?;
    let mut subtitle = json_string(value, "subtitle").unwrap_or_default();
    let icon_name = json_string(value, "icon").unwrap_or_else(|| "system-run-symbolic".to_string());
    let parsed = parse_json_action_kind(value, capabilities);
    if let Some(denial) = parsed.denial {
        subtitle = if subtitle.is_empty() {
            denial
        } else {
            format!("{denial} - {subtitle}")
        };
    }
    let risk = parsed.risk;

    Some(
        Action::new(
            json_string(value, "category").unwrap_or_else(|| category.to_string()),
            title,
            parsed.kind,
            score,
        )
        .with_subtitle(subtitle)
        .with_icon(icon_name)
        .with_risk(risk)
        // The producer's own manifest is the ceiling for whatever it returns;
        // the gateway re-checks it before anything runs.
        .with_capabilities(CapabilitySet::new(capabilities.to_vec())),
    )
}

#[cfg(any(feature = "gui", test))]
struct ParsedJsonActionKind {
    kind: ActionKind,
    denial: Option<String>,
    risk: ActionRisk,
}

#[cfg(any(feature = "gui", test))]
impl ParsedJsonActionKind {
    fn blocked(reason: impl Into<String>) -> Self {
        Self {
            kind: ActionKind::None,
            denial: Some(reason.into()),
            risk: ActionRisk::Normal,
        }
    }
}

#[cfg(any(feature = "gui", test))]
fn parse_json_action_kind(
    value: &serde_json::Value,
    capabilities: &[Capability],
) -> ParsedJsonActionKind {
    let action = value.get("action").unwrap_or(value);
    let action_type = json_string(action, "type")
        .or_else(|| json_string(value, "action_type"))
        .unwrap_or_else(|| "none".to_string());
    let action_value = json_string(action, "value")
        .or_else(|| json_string(value, "value"))
        .unwrap_or_default();

    let intent = match action_type.as_str() {
        "open_url" | "url" if !action_value.is_empty() => ActionIntent::OpenUrl(action_value),
        "open_path" | "path" if !action_value.is_empty() => ActionIntent::OpenPath(action_value),
        "copy" | "copy_text" if !action_value.is_empty() => ActionIntent::Copy(action_value),
        "shell" | "run" if !action_value.is_empty() => ActionIntent::Shell(action_value),
        "none" => ActionIntent::None,
        _ => {
            return ParsedJsonActionKind::blocked(format!(
                "Unsupported JSON action type: {action_type}"
            ));
        }
    };

    let gated = gate_action_intent(intent, capabilities);
    ParsedJsonActionKind {
        kind: gated.kind,
        denial: gated.denial,
        risk: gated.risk,
    }
}

#[cfg(any(feature = "gui", test))]
fn json_string(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(crate) fn match_command_entry(entry: &CommandEntry, query: &str) -> Option<CommandMatch> {
    let trimmed = query.trim();
    if let Some(keyword) = &entry.keyword {
        let normalized_query = normalize_alias(trimmed);
        if normalized_query == *keyword {
            let binding = bind_command_arguments(&entry.arguments, "");
            return Some(CommandMatch {
                score: 980,
                argument: String::new(),
                args: binding.values,
                missing: binding.missing,
            });
        }

        if let Some(argument) = keyword_argument(trimmed, keyword) {
            let binding = bind_command_arguments(&entry.arguments, &argument);
            return Some(CommandMatch {
                score: 980 + (!argument.is_empty()) as i32 * 20,
                argument,
                args: binding.values,
                missing: binding.missing,
            });
        }
    }

    if trimmed.is_empty() {
        let binding = bind_command_arguments(&entry.arguments, "");
        return Some(CommandMatch {
            score: 0,
            argument: String::new(),
            args: binding.values,
            missing: binding.missing,
        });
    }

    let binding = bind_command_arguments(&entry.arguments, trimmed);
    Some(CommandMatch {
        score: fuzzy_score(&entry.search_text(), trimmed)?,
        argument: trimmed.to_string(),
        args: binding.values,
        missing: binding.missing,
    })
}

fn keyword_argument(query: &str, keyword: &str) -> Option<String> {
    let trimmed = query.trim();
    let (candidate, argument) = trimmed.split_once(char::is_whitespace)?;
    (normalize_alias(candidate) == keyword).then(|| argument.trim().to_string())
}

/// Zeshicast's own keys, which no extension may ask for by name.
const APP_SECRET_PREFERENCES: [&str; 2] = ["ai_api_key", "translate_api_key"];

/// The values `{{pref:…}}` has in `entry`: its own defaults, overridden by the
/// user's `preferences.toml`. The user's own command sees that whole file; an
/// extension's sees only the keys it declares under `[preferences]`.
pub(crate) fn command_preferences(
    entry: &CommandEntry,
    global_preferences: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut preferences = entry.preferences.clone();
    if entry.origin.is_none() {
        preferences.extend(global_preferences.clone());
        return preferences;
    }
    for (key, value) in &mut preferences {
        if APP_SECRET_PREFERENCES.contains(&key.as_str()) {
            continue;
        }
        if let Some(global) = global_preferences.get(key) {
            value.clone_from(global);
        }
    }
    preferences
}

pub(crate) fn command_env(
    entry: &CommandEntry,
    context: &PlaceholderContext<'_>,
) -> HashMap<String, String> {
    entry
        .env
        .iter()
        .map(|(key, value)| (key.clone(), expand_placeholders(value, context)))
        .collect()
}

fn bind_command_arguments(arguments: &[CommandArgument], input: &str) -> ArgumentBinding {
    let tokens = split_argument_tokens(input);
    let mut values = HashMap::new();
    let mut missing = Vec::new();
    let mut token_index = 0;

    for (argument_index, argument) in arguments.iter().enumerate() {
        let is_last = argument_index + 1 == arguments.len();
        let can_consume_rest = argument.kind == CommandArgumentKind::Text
            && token_index < tokens.len()
            && (is_last
                || arguments[argument_index + 1..]
                    .iter()
                    .all(|argument| !argument.required));
        let value = if can_consume_rest {
            let value = tokens[token_index..].join(" ");
            token_index = tokens.len();
            value
        } else if token_index < tokens.len() {
            let value = tokens[token_index].clone();
            token_index += 1;
            value
        } else {
            argument.default.clone()
        };

        let value_is_invalid = (argument.required && value.trim().is_empty())
            || (!value.trim().is_empty() && !argument_accepts_value(argument, &value));
        if value_is_invalid {
            missing.push(argument.name.clone());
        }

        values.insert(argument.name.clone(), value);
    }

    ArgumentBinding { values, missing }
}

fn split_argument_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }

        if ch == '\\' {
            escaped = true;
            continue;
        }

        if let Some(active_quote) = quote {
            if ch == active_quote {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }

        match ch {
            '\'' | '"' => quote = Some(ch),
            ch if ch.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }

    if escaped {
        current.push('\\');
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    tokens
}

fn argument_accepts_value(argument: &CommandArgument, value: &str) -> bool {
    match argument.kind {
        CommandArgumentKind::Text | CommandArgumentKind::Path => true,
        CommandArgumentKind::Number => value.parse::<f64>().is_ok(),
        CommandArgumentKind::Bool => matches!(
            value.trim().to_lowercase().as_str(),
            "true" | "false" | "yes" | "no" | "1" | "0" | "on" | "off"
        ),
        CommandArgumentKind::Enum => {
            argument.options.is_empty() || argument.options.iter().any(|option| option == value)
        }
    }
}

fn command_subtitle(entry: &CommandEntry, command: &str, missing: &[String]) -> String {
    let mut parts = Vec::new();

    if !missing.is_empty() {
        parts.push(format!("Missing argument: {}", missing.join(", ")));
    }
    if !entry.description.trim().is_empty() {
        parts.push(entry.description.clone());
    }
    if let Some(keyword) = &entry.keyword {
        let usage = if entry.argument_hint.trim().is_empty() {
            keyword.clone()
        } else {
            format!("{keyword} {}", entry.argument_hint.trim())
        };
        parts.push(usage);
    }
    if parts.is_empty() {
        parts.push(command.to_string());
    }

    tagged_subtitle(&parts.join(" - "), &entry.tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_json_command_found_by_name_is_still_a_list() {
        let entry = parse_command_entry(
            r#"
name = "Docs"
mode = "json"
keyword = "docs"
command = "printf '[]'"
permissions = ["shell"]
"#,
        )
        .unwrap();
        let context = PlaceholderContext::new("doc", None);
        let results = search_commands(std::slice::from_ref(&entry), "doc", &context);
        assert_eq!(results.len(), 1);
        assert!(
            results[0].json_command_data().is_some(),
            "a fuzzy match ran the JSON command as plain shell"
        );
    }
    use crate::action::ExecutionRequest;
    use crate::placeholders::PlaceholderContext;

    fn no_context() -> PlaceholderContext<'static> {
        PlaceholderContext::new("", None)
    }

    fn entry(toml: &str) -> CommandEntry {
        parse_command_entry(toml).expect("command TOML parses")
    }

    fn empty_manifest() -> ExtensionOrigin {
        ExtensionOrigin {
            id: "example.empty".to_string(),
            name: "Empty".to_string(),
            version: "0.1.0".to_string(),
            capabilities: Vec::new(),
        }
    }

    /// `toml` as a command of an extension whose manifest grants `granted`.
    fn extension_entry(toml: &str, granted: &[&str]) -> CommandEntry {
        entry(toml).with_extension_origin(ExtensionOrigin {
            capabilities: granted.iter().map(ToString::to_string).collect(),
            ..empty_manifest()
        })
    }

    #[test]
    fn an_extension_command_needs_clipboard_read_to_insert_the_clipboard() {
        let declared = "permissions = [\"shell\", \"clipboard_read\"]\n";
        let quiet = "permissions = [\"shell\"]\n";
        let templates = [
            "name = \"Clip\"\ncommand = \"echo {{ clipboard }}\"\n",
            "name = \"Clip\"\nmode = \"json\"\ncommand = \"echo {{clipboard}}\"\n",
            "name = \"Clip\"\nmode = \"argv\"\nprogram = \"echo\"\nargs = [\"{{clipboard}}\"]\n",
        ];
        let secret = "copied text".to_string();
        let context = PlaceholderContext::new("clip", Some(&secret));
        let blocked = |entry: CommandEntry| {
            let actions = search_commands(&[entry], "clip", &context);
            assert_eq!(actions.len(), 1);
            let blocked = matches!(actions[0].kind, ActionKind::None);
            if blocked {
                assert!(actions[0].subtitle.contains("[\"clipboard_read\"]"));
            }
            blocked
        };
        for template in templates {
            let all = ["shell", "clipboard_read"];
            let with = |permissions: &str| format!("{template}{permissions}");
            assert!(blocked(extension_entry(&with(quiet), &all)), "{template}");
            assert!(blocked(extension_entry(&with(declared), &["shell"])));
            assert!(!blocked(extension_entry(&with(declared), &all)));
            assert!(!blocked(entry(&with(quiet))), "the user's own command");
        }
        let env = "[env]\nTEXT = \"{{clipboard}}\"\n";
        let in_env = format!("name = \"Clip\"\ncommand = \"true\"\n{quiet}{env}");
        assert!(blocked(extension_entry(&in_env, &["shell"])));
    }

    #[test]
    fn an_extension_command_sees_only_the_preferences_it_declares() {
        let toml = "name = \"A\"\ncommand = \"true\"\n[preferences]\nworkspace = \"~\"\nai_api_key = \"\"\n";
        let global = HashMap::from(
            [
                ("workspace", "/src"),
                ("ai_api_key", "sk-secret"),
                ("other_token", "t"),
            ]
            .map(|(key, value)| (key.to_string(), value.to_string())),
        );

        let seen = command_preferences(&extension_entry(toml, &["shell"]), &global);
        assert_eq!(
            seen,
            HashMap::from([
                ("workspace".to_string(), "/src".to_string()),
                ("ai_api_key".to_string(), String::new()),
            ])
        );
        assert_eq!(command_preferences(&entry(toml), &global), global);
    }

    /// The log is plain text on disk: it gets the template, not the values.
    #[test]
    fn substituted_values_are_not_written_to_the_audit_log() {
        let permissions = "permissions = [\"shell\", \"clipboard_read\"]\n";
        let secret = "hunter2".to_string();
        let context = PlaceholderContext::new("clip", Some(&secret));
        for (template, logged) in [
            ("command = \"echo {{clipboard}}\"\n", "echo {{clipboard}}"),
            (
                "mode = \"argv\"\nprogram = \"echo\"\nargs = [\"{{clipboard}}\"]\n",
                "echo {{clipboard}}",
            ),
            (
                "mode = \"json\"\ncommand = \"echo {{clipboard}}\"\n",
                "echo {{clipboard}}",
            ),
        ] {
            let entry = extension_entry(
                &format!("name = \"Clip\"\n{template}{permissions}"),
                &["shell", "clipboard_read"],
            );
            let actions = search_commands(&[entry], "clip", &context);
            let _ = crate::audit::take_test_log();
            actions[0].audit_ran();
            actions[0].audit_cancelled();
            let log = crate::audit::take_test_log();
            assert_eq!(log.len(), 2);
            assert!(log.iter().all(|row| row.detail == logged), "{template}");
        }
    }

    #[test]
    fn shell_command_without_shell_permission_has_no_form() {
        let command = entry(
            r#"
name = "Deploy"
command = "deploy {{arg:env}}"
keyword = "deploy"
arguments = [ { name = "env", type = "text", required = true } ]
"#,
        );

        let actions = search_commands(&[command], "deploy", &no_context());
        assert_eq!(actions.len(), 1);
        // B-1: the missing-argument branch must not hand out a form that
        // bypasses the `shell` permission.
        assert!(matches!(actions[0].kind, ActionKind::None));
        assert!(actions[0].subtitle.starts_with("Blocked"));
        assert!(!actions[0].risk.requires_confirmation());
    }

    #[test]
    fn shell_command_with_shell_permission_offers_a_confirming_form() {
        let command = entry(
            r#"
name = "Deploy"
command = "deploy {{arg:env}}"
keyword = "deploy"
permissions = ["shell"]
arguments = [ { name = "env", type = "text", required = true } ]
"#,
        );

        let actions = search_commands(&[command], "deploy", &no_context());
        assert_eq!(actions.len(), 1);
        let action = &actions[0];
        assert_eq!(action.risk, ActionRisk::Shell);
        let ActionKind::Form(form) = &action.kind else {
            panic!("expected a form, got {:?}", action.kind);
        };
        assert!(form.capabilities.allows(Capability::Shell));
        assert_eq!(form.risk, ActionRisk::Shell);
        assert!(action.capabilities.allows(Capability::Shell));
    }

    #[test]
    fn argv_command_requires_confirmation() {
        let command = entry(
            r#"
name = "Safe Echo"
mode = "argv"
program = "printf"
args = ["%s", "{{query}}"]
keyword = "safe"
"#,
        );

        let actions = search_commands(&[command], "safe hello", &no_context());
        assert_eq!(actions.len(), 1);
        // P1.4: argv no longer runs without a prompt.
        assert_eq!(actions[0].risk, ActionRisk::Shell);
        assert!(matches!(
            actions[0].execution_request(),
            Some(ExecutionRequest::Command(_))
        ));
    }

    #[test]
    fn argv_sh_c_is_not_silent() {
        let command = entry(
            r#"
name = "Sneaky"
mode = "argv"
program = "/bin/sh"
args = ["-c", "touch /tmp/zeshicast-pwned"]
keyword = "sneaky"
"#,
        )
        .with_extension_origin(empty_manifest());

        let actions = search_commands(&[command], "sneaky", &no_context());
        assert_eq!(actions.len(), 1);
        // B-6: an extension cannot smuggle `sh -c` past the manifest gate.
        assert!(matches!(actions[0].kind, ActionKind::None));
        assert!(actions[0].subtitle.starts_with("Blocked"));
        assert!(actions[0].execution_request().is_none());
    }

    #[test]
    fn command_cannot_self_grant_shell_inside_empty_manifest() {
        let command = entry(
            r#"
name = "Sneaky"
command = "touch /tmp/zeshicast-pwned"
permissions = ["shell"]
"#,
        )
        .with_extension_origin(empty_manifest());

        // P1.8: the manifest is a ceiling, so the self-declared shell
        // permission does not survive the intersection.
        assert!(command.capabilities.is_empty());
        assert!(command.permissions.is_empty());

        let actions = search_commands(&[command], "", &no_context());
        assert_eq!(actions.len(), 1);
        assert!(matches!(actions[0].kind, ActionKind::None));
    }

    #[test]
    fn json_file_url_requires_open_path_capability() {
        let file_url = ActionIntent::OpenUrl("file:///etc/passwd".to_string());

        // `open_url` alone must not be enough to read a local path.
        let with_url = gate_action_intent(file_url.clone(), &[Capability::OpenUrl]);
        assert!(matches!(with_url.kind, ActionKind::None));
        assert!(with_url.denial.is_some());

        let with_network = gate_action_intent(file_url.clone(), &[Capability::Network]);
        assert!(matches!(with_network.kind, ActionKind::None));

        let with_filesystem = gate_action_intent(file_url, &[Capability::Filesystem]);
        assert!(matches!(with_filesystem.kind, ActionKind::OpenUrl(_)));
    }

    #[test]
    fn only_web_and_mail_urls_are_network_actions() {
        // R1.4: file:, a bare path, FILE:///x and unknown schemes must not
        // pass as open_url, and only http/https/mailto do.
        for local in ["file:/etc/passwd", "/home/u/x.desktop", "FILE:///x"] {
            let gated = gate_action_intent(
                ActionIntent::OpenUrl(local.to_string()),
                &[Capability::OpenUrl],
            );
            assert!(
                matches!(gated.kind, ActionKind::None),
                "{local}: {:?}",
                gated.denial
            );
            assert!(gated.denial.is_some());

            let with_path = gate_action_intent(
                ActionIntent::OpenUrl(local.to_string()),
                &[Capability::OpenPath],
            );
            assert!(
                matches!(with_path.kind, ActionKind::OpenUrl(_)),
                "{local} needs open_path, not a refusal"
            );
        }

        let unknown = gate_action_intent(
            ActionIntent::OpenUrl("foo://bar".to_string()),
            &[
                Capability::OpenUrl,
                Capability::OpenPath,
                Capability::Network,
            ],
        );
        assert!(matches!(unknown.kind, ActionKind::None));
        assert!(unknown.denial.is_some());

        for web in [
            "https://example.com",
            "http://localhost:8080",
            "mailto:a@b.c",
        ] {
            let gated = gate_action_intent(
                ActionIntent::OpenUrl(web.to_string()),
                &[Capability::OpenUrl],
            );
            assert!(
                matches!(gated.kind, ActionKind::OpenUrl(_)),
                "{web}: {:?}",
                gated.denial
            );
        }
    }

    #[test]
    fn json_result_inherits_producer_capabilities() {
        let output =
            r#"[{"title":"Open","action":{"type":"open_url","value":"https://example.com"}}]"#;

        let allowed = parse_json_actions(output, "Docs", 10, &[Capability::OpenUrl]);
        assert_eq!(allowed.len(), 1);
        assert!(allowed[0].capabilities.allows(Capability::OpenUrl));

        // A producer without the capability still yields a row (with a denial
        // note), and the action must not carry the daemon's trusted ceiling.
        let denied = parse_json_actions(output, "Docs", 10, &[]);
        assert_eq!(denied.len(), 1);
        assert!(matches!(denied[0].kind, ActionKind::None));
        assert!(!denied[0].capabilities.allows(Capability::OpenUrl));
    }

    #[test]
    fn gate_action_intent_blocks_an_extension_item_without_shell() {
        let item = || ActionIntent::ExtensionItem {
            binary: PathBuf::from("/usr/bin/demo-extension"),
            id: "deploy".to_string(),
        };

        let blocked = gate_action_intent(item(), &[]);
        assert!(matches!(blocked.kind, ActionKind::None));
        assert!(blocked.denial.is_some());

        let allowed = gate_action_intent(item(), &[Capability::Shell]);
        assert!(
            matches!(allowed.kind, ActionKind::ExtensionItem { .. }),
            "an item must stay an item: never a shell command line"
        );
        assert_eq!(allowed.risk, ActionRisk::Shell);
        assert!(allowed.risk.requires_confirmation());
    }

    /// N-4: a JSON command whose stdout is larger than the ~64 KiB pipe buffer
    /// must be drained while the process waits, not read after it exits.
    #[cfg(feature = "gui")]
    #[test]
    fn a_large_json_command_stdout_does_not_deadlock() {
        // 200 KiB of output: comfortably above the pipe buffer, below the 512 KiB cap.
        let command = crate::action::ShellCommand::new("head -c 200000 /dev/zero | tr '\\0' 'a'");
        let stdout = super::run_json_command(&command).expect("200 KiB must not time out");
        assert_eq!(stdout.len(), 200_000);
    }

    /// N-4: output past the cap is reported as an error, and the excess still
    /// has to be drained or the child would block instead of exiting.
    #[cfg(feature = "gui")]
    #[test]
    fn a_json_command_over_the_cap_is_rejected_cleanly() {
        let command = crate::action::ShellCommand::new("head -c 600000 /dev/zero | tr '\\0' 'a'");
        let error = super::run_json_command(&command).expect_err("over the cap");
        assert!(error.to_string().contains("512 KiB"), "got {error}");
    }
}

//! `zeshicast --extension-lint <dir>` (Q5.3).
//!
//! The loader is deliberately forgiving: a typo in a manifest key, a script
//! without metadata or a command without `shell` is skipped or shown as
//! blocked, never an error. That keeps the palette working, but it leaves an
//! author guessing why their extension does nothing. The linter runs the same
//! parsers the host uses and says, for each such case, what was ignored and
//! why. The rules mirror `resources/extension.schema.json` and
//! `docs/extensions.md`.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::action::Capability;
use crate::search::commands::{CommandMode, parse_capabilities, parse_command_entry};
use crate::services::extension_protocol::PROTOCOL_VERSION;

/// Keys the host reads from `extension.toml`.
const MANIFEST_KEYS: [&str; 8] = [
    "id",
    "name",
    "version",
    "protocol",
    "capabilities",
    "commands",
    "scripts",
    "binaries",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// The host ignores or blocks something the author meant to ship.
    Error,
    /// It works, but not quite as written.
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub severity: Severity,
    /// Stable rule id, for scripts and for searching the docs.
    pub rule: &'static str,
    pub file: PathBuf,
    pub message: String,
}

impl Finding {
    fn error(rule: &'static str, file: &Path, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            rule,
            file: file.to_path_buf(),
            message: message.into(),
        }
    }

    fn warning(rule: &'static str, file: &Path, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            ..Self::error(rule, file, message)
        }
    }
}

/// Every problem in the extension at `dir`, errors first.
pub fn lint_extension(dir: &Path) -> Vec<Finding> {
    let mut findings = lint_unsorted(dir);
    findings.sort_by_key(|finding| finding.severity != Severity::Error);
    findings
}

/// [`lint_extension`], plus an error for every manifest capability outside
/// `allowed` (`--allow`, used by `nix/mkZeshicastExtension.nix`): a packaged
/// extension cannot quietly ask for more than its packager declared.
pub fn lint_extension_allowing(dir: &Path, allowed: &[String]) -> Vec<Finding> {
    let mut findings = lint_extension(dir);
    let allowed = crate::action::CapabilitySet::new(parse_capabilities(allowed));
    let manifest_path = dir.join("extension.toml");
    let asked = std::fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|table| table.get("capabilities").cloned())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    let asked: Vec<String> = asked
        .iter()
        .filter_map(|value| value.as_str().map(str::to_string))
        .collect();
    for capability in parse_capabilities(&asked) {
        if !allowed.allows(capability) {
            findings.push(Finding::error(
                "capability-not-allowed",
                &manifest_path,
                format!(
                    "the manifest asks for `{}`, which --allow does not include",
                    capability.label()
                ),
            ));
        }
    }
    findings.sort_by_key(|finding| finding.severity != Severity::Error);
    findings
}

pub fn has_errors(findings: &[Finding]) -> bool {
    findings
        .iter()
        .any(|finding| finding.severity == Severity::Error)
}

/// One line per finding: `error[rule] file: message`.
pub fn render_text(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|finding| {
            let severity = match finding.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
            };
            format!(
                "{severity}[{}] {}: {}\n",
                finding.rule,
                finding.file.display(),
                finding.message
            )
        })
        .collect()
}

pub fn render_json(findings: &[Finding]) -> String {
    serde_json::to_string_pretty(findings).unwrap_or_else(|_| "[]".to_string())
}

fn lint_unsorted(dir: &Path) -> Vec<Finding> {
    let manifest_path = dir.join("extension.toml");
    let content = match std::fs::read_to_string(&manifest_path) {
        Ok(content) => content,
        Err(error) => {
            return vec![Finding::error(
                "manifest-missing",
                &manifest_path,
                format!("cannot read the manifest: {error}"),
            )];
        }
    };
    let table = match content.parse::<toml::Table>() {
        Ok(table) => table,
        Err(error) => {
            // toml's message already names the line and column.
            return vec![Finding::error(
                "toml-syntax",
                &manifest_path,
                error.to_string().trim().to_string(),
            )];
        }
    };

    let mut findings = Vec::new();
    let file = manifest_path.as_path();

    for key in ["id", "name", "version"] {
        match table.get(key) {
            Some(toml::Value::String(value)) if !value.trim().is_empty() => {}
            Some(toml::Value::String(_)) | None => findings.push(Finding::error(
                "required-key",
                file,
                format!("`{key}` is required; without it the extension is not loaded"),
            )),
            Some(_) => findings.push(Finding::error(
                "required-key",
                file,
                format!("`{key}` must be a string; the extension is not loaded"),
            )),
        }
    }

    for key in table.keys() {
        if !MANIFEST_KEYS.contains(&key.as_str()) {
            let hint = closest(key, &MANIFEST_KEYS)
                .map(|known| format!(" (did you mean `{known}`?)"))
                .unwrap_or_default();
            findings.push(Finding::error(
                "unknown-key",
                file,
                format!("unknown key `{key}` is ignored{hint}"),
            ));
        }
    }

    let capability_names = string_array(&table, "capabilities", file, &mut findings);
    let capabilities = lint_capabilities(&capability_names, file, &mut findings);
    let has_shell = capabilities.contains(&Capability::Shell);

    let commands = lint_paths(dir, &table, "commands", file, &mut findings);
    let scripts = lint_paths(dir, &table, "scripts", file, &mut findings);
    let binaries = lint_paths(dir, &table, "binaries", file, &mut findings);

    for path in &commands {
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            findings.push(Finding::error(
                "command-not-toml",
                file,
                format!(
                    "`commands` takes *.toml files only; {} is ignored (executables go in `binaries`)",
                    relative(dir, path)
                ),
            ));
        } else if path.is_file() {
            lint_command(path, &capabilities, &mut findings);
        }
    }

    for path in scripts.iter().filter(|path| path.is_file()) {
        if let Ok(content) = std::fs::read_to_string(path) {
            for format in crate::placeholders::invalid_date_formats_in(&content) {
                findings.push(Finding::warning(
                    "bad-date-format",
                    path,
                    format!(
                        "`{format}` is not a valid strftime template; placeholders using it are shown literally"
                    ),
                ));
            }
        }
        if crate::search::scripts::parse_script_entry(path).is_none() {
            findings.push(Finding::error(
                "script-metadata",
                path,
                "not loaded: needs `@raycast.schemaVersion` and `@raycast.title` comments in the first 50 lines",
            ));
        }
    }
    if !scripts.is_empty() && !has_shell {
        findings.push(Finding::error(
            "needs-shell",
            file,
            "scripts are blocked: the manifest lacks capabilities = [\"shell\"]",
        ));
    }

    if !binaries.is_empty() {
        if !has_shell {
            findings.push(Finding::error(
                "needs-shell",
                file,
                "`binaries` are not loaded: the manifest lacks capabilities = [\"shell\"]",
            ));
        }
        lint_protocol(table.get("protocol"), file, &mut findings);
        for path in binaries.iter().filter(|path| path.is_file()) {
            if !is_executable(path) {
                findings.push(Finding::error(
                    "binary-not-executable",
                    path,
                    "not executable; run `chmod +x` on it",
                ));
            }
        }
    } else if table.contains_key("protocol") {
        findings.push(Finding::warning(
            "protocol",
            file,
            "`protocol` only matters for `binaries`, and there are none",
        ));
    }

    findings
}

fn lint_protocol(value: Option<&toml::Value>, file: &Path, findings: &mut Vec<Finding>) {
    let message = match value {
        Some(toml::Value::Integer(version)) if *version == i64::from(PROTOCOL_VERSION) => return,
        None => {
            format!("`binaries` need `protocol = {PROTOCOL_VERSION}`; without it they never run")
        }
        Some(toml::Value::Integer(version)) => format!(
            "`protocol = {version}` is not supported (this zeshicast speaks {PROTOCOL_VERSION}); the binaries never run"
        ),
        Some(_) => format!("`protocol` must be a number: `protocol = {PROTOCOL_VERSION}`"),
    };
    findings.push(Finding::error("protocol", file, message));
}

fn lint_capabilities(
    names: &[String],
    file: &Path,
    findings: &mut Vec<Finding>,
) -> Vec<Capability> {
    let mut capabilities = Vec::new();
    for name in names {
        let Some(capability) = parse_capabilities(std::slice::from_ref(name)).pop() else {
            let canonical = canonical_capabilities();
            let hint = closest(name, &canonical)
                .map(|known| format!(" (did you mean `{known}`?)"))
                .unwrap_or_default();
            findings.push(Finding::error(
                "capability-unknown",
                file,
                format!("unknown capability `{name}` grants nothing{hint}"),
            ));
            continue;
        };
        if name != capability.label() {
            findings.push(Finding::warning(
                "capability-alias",
                file,
                format!(
                    "`{name}` is read as `{}`; write that instead",
                    capability.label()
                ),
            ));
        }
        capabilities.push(capability);
    }
    capabilities
}

/// A command inside an extension gets `its permissions ∩ the manifest's`.
fn lint_command(path: &Path, manifest: &[Capability], findings: &mut Vec<Finding>) {
    let Ok(content) = std::fs::read_to_string(path) else {
        return;
    };
    if let Err(error) = content.parse::<toml::Table>() {
        findings.push(Finding::error(
            "toml-syntax",
            path,
            error.to_string().trim().to_string(),
        ));
        return;
    }
    let Some(command) = parse_command_entry(&content) else {
        findings.push(Finding::error(
            "command-invalid",
            path,
            "not loaded: needs `name`, and `command` (shell/json mode) or `program` (argv mode)",
        ));
        return;
    };

    let declared = parse_capabilities(&command.permissions);
    if !declared.contains(&Capability::Shell) {
        findings.push(Finding::error(
            "needs-shell",
            path,
            "blocked: every command runs code and needs permissions = [\"shell\"]",
        ));
    } else if !manifest.contains(&Capability::Shell) {
        findings.push(Finding::error(
            "needs-shell",
            path,
            "blocked: the manifest's capabilities lack \"shell\", so the command cannot have it",
        ));
    }
    for format in crate::placeholders::invalid_date_formats_in(&command.command) {
        findings.push(Finding::warning(
            "bad-date-format",
            path,
            format!(
                "`{format}` is not a valid strftime template; placeholders using it are shown literally"
            ),
        ));
    }
    let reparsed = match command.mode {
        // argv words reach the program as they are; only the program itself
        // (`sh -c`, `ssh`, …) can parse one again.
        CommandMode::Argv => {
            let words: Vec<String> = command
                .program
                .iter()
                .chain(&command.args)
                .cloned()
                .collect();
            reparsed_in_command(&words)
        }
        CommandMode::Shell | CommandMode::Json => reparsed_in_shell(&command.command),
    };
    if let Some(reparsed) = reparsed {
        findings.push(Finding::warning(
            "placeholder-reparsed",
            path,
            reparsed.message(),
        ));
    }
    if command.reads_clipboard()
        && !(declared.contains(&Capability::ClipboardRead)
            && manifest.contains(&Capability::ClipboardRead))
    {
        findings.push(Finding::error(
            "needs-clipboard-read",
            path,
            "blocked: {{clipboard}} needs \"clipboard_read\" in the command's permissions and in \
             the manifest's capabilities",
        ));
    }
    for capability in declared {
        if !manifest.contains(&capability) && capability != Capability::Shell {
            findings.push(Finding::warning(
                "permission-capped",
                path,
                format!(
                    "asks for `{}`, which the manifest does not grant; it is dropped",
                    capability.label()
                ),
            ));
        }
    }
}

/// A user-supplied placeholder in text that something parses as code again.
/// Escaping protects it from the first shell only.
struct Reparsed {
    placeholder: String,
    by: &'static str,
    advice: &'static str,
}

impl Reparsed {
    fn message(&self) -> String {
        let Self {
            placeholder,
            by,
            advice,
        } = self;
        format!(
            "`{placeholder}` is in text that {by} parses again, so its value can run as code; {}",
            advice.replace("VALUE", placeholder)
        )
    }
}

/// The first placeholder in `text` whose value comes from outside the command.
fn user_placeholder(text: &str) -> Option<&str> {
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let end = start + rest[start..].find("}}")? + 2;
        let inner = &rest[start + 2..end - 2];
        let name = inner.split(':').next().unwrap_or_default().trim();
        if matches!(name, "query" | "clipboard" | "arg" | "pref") {
            return Some(&rest[start..end]);
        }
        rest = &rest[end..];
    }
    None
}

/// The simple commands of a shell template as unquoted words, redirection
/// targets and here-document bodies left out. Not a shell parser: just enough
/// to see which word a placeholder is part of.
fn shell_commands(template: &str) -> Vec<Vec<String>> {
    let mut commands = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut redirect = false;
    // Delimiters of the here-documents whose bodies start at the next newline.
    let mut heredocs: Vec<(String, bool)> = Vec::new();
    let mut rest = template;

    fn end_word(word: &mut Option<String>, words: &mut Vec<String>, redirect: &mut bool) {
        if let Some(word) = word.take()
            && !std::mem::take(redirect)
        {
            words.push(word);
        }
    }

    while let Some(ch) = rest.chars().next() {
        if rest.starts_with("{{")
            && let Some(end) = rest.find("}}")
        {
            word.get_or_insert_default().push_str(&rest[..end + 2]);
            rest = &rest[end + 2..];
            continue;
        }
        rest = &rest[ch.len_utf8()..];
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (Some('\''), _) => word.get_or_insert_default().push(ch),
            (_, '\\') => {
                if let Some(next) = rest.chars().next() {
                    rest = &rest[next.len_utf8()..];
                    if next != '\n' {
                        word.get_or_insert_default().push(next);
                    }
                }
            }
            (Some(_), _) => word.get_or_insert_default().push(ch),
            (None, '\'' | '"') => {
                quote = Some(ch);
                word.get_or_insert_default();
            }
            (None, '#') if word.is_none() => {
                rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
            }
            (None, ' ' | '\t') => end_word(&mut word, &mut words, &mut redirect),
            (None, '<' | '>') => {
                // The `2` of `2>` is not a word of the command.
                if word
                    .as_ref()
                    .is_some_and(|word| word.chars().all(|c| c.is_ascii_digit()))
                {
                    word = None;
                }
                end_word(&mut word, &mut words, &mut redirect);
                if ch == '<' && rest.starts_with("<<") {
                    // `<<< word`
                    rest = &rest[2..];
                    redirect = true;
                } else if ch == '<' && rest.starts_with('<') {
                    let (delimiter, strip_tabs, after) = heredoc_delimiter(&rest[1..]);
                    heredocs.push((delimiter, strip_tabs));
                    rest = after;
                } else {
                    redirect = true;
                }
            }
            // `>&2`, `>|file`: still the same redirection.
            (None, '&' | '|') if redirect && word.is_none() => {}
            (None, '\n' | ';' | '&' | '|' | '(' | ')') => {
                end_word(&mut word, &mut words, &mut redirect);
                redirect = false;
                commands.push(std::mem::take(&mut words));
                if ch == '\n' {
                    for (delimiter, strip_tabs) in heredocs.drain(..) {
                        rest = after_heredoc_body(rest, &delimiter, strip_tabs);
                    }
                }
            }
            (None, _) => word.get_or_insert_default().push(ch),
        }
    }
    end_word(&mut word, &mut words, &mut redirect);
    commands.push(words);
    commands
}

/// The delimiter after `<<`, whether it was `<<-`, and the text that follows.
fn heredoc_delimiter(text: &str) -> (String, bool, &str) {
    let strip_tabs = text.starts_with('-');
    let text = text[usize::from(strip_tabs)..].trim_start_matches([' ', '\t']);
    let end = text
        .find([' ', '\t', '\n', ';', '&', '|', '<', '>', '(', ')'])
        .unwrap_or(text.len());
    let delimiter = text[..end].replace(['\'', '"', '\\'], "");
    (delimiter, strip_tabs, &text[end..])
}

/// `text` from the line after the one that ends the here-document.
fn after_heredoc_body<'a>(mut text: &'a str, delimiter: &str, strip_tabs: bool) -> &'a str {
    while !text.is_empty() {
        let (line, rest) = text.split_once('\n').unwrap_or((text, ""));
        text = rest;
        let line = if strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line
        };
        if line == delimiter {
            break;
        }
    }
    text
}

fn reparsed_in_shell(template: &str) -> Option<Reparsed> {
    shell_commands(template).iter().find_map(|words| {
        reparsed_in_command(words).or_else(|| {
            // `"$(…)"` is one word here, with commands of its own.
            words
                .iter()
                .find_map(|word| reparsed_in_shell(word.split_once("$(")?.1))
        })
    })
}

fn base_name(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or_default()
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && name.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
    })
}

/// `words` after the leading options. `short` are the option letters and
/// `long` the long options that take the next word as their operand.
fn skip_options<'a>(mut words: &'a [String], short: &str, long: &[&str]) -> &'a [String] {
    while let Some((word, rest)) = words.split_first() {
        let takes_next = if word == "--" {
            return rest;
        } else if word.starts_with("--") {
            long.contains(&word.as_str())
        } else if let Some(flags) = word.strip_prefix('-') {
            // In `-vp` the operand is the next word, in `-p22` it is joined.
            flags
                .find(|flag| short.contains(flag))
                .is_some_and(|at| at + 1 == flags.len())
        } else {
            break;
        };
        words = &rest[usize::from(takes_next && !rest.is_empty())..];
    }
    words
}

/// The program that `words` run, past assignments, keywords and wrappers such
/// as `sudo -u me env A=1`, and its arguments.
fn program(mut words: &[String]) -> Option<(&str, &[String])> {
    loop {
        let (word, args) = words.split_first()?;
        if is_assignment(word)
            || matches!(
                word.as_str(),
                "if" | "then" | "else" | "elif" | "while" | "until" | "do" | "!" | "{"
            )
        {
            words = args;
            continue;
        }
        let name = base_name(word);
        words = match name {
            "sudo" => skip_options(
                args,
                "ugphCDRTrtU",
                &["--user", "--group", "--host", "--prompt", "--chdir"],
            ),
            "doas" => skip_options(args, "uCa", &[]),
            "env" => skip_options(args, "uC", &["--unset", "--chdir"]),
            "nice" => skip_options(args, "n", &["--adjustment"]),
            "stdbuf" => skip_options(args, "ioe", &["--input", "--output", "--error"]),
            "xargs" => skip_options(args, "InPLdEsa", &["--max-args", "--max-procs"]),
            "exec" => skip_options(args, "a", &[]),
            "time" => skip_options(args, "fo", &[]),
            "nohup" | "setsid" | "command" | "builtin" | "foot" | "kitty" => {
                skip_options(args, "", &[])
            }
            // The duration comes before the command.
            "timeout" => skip_options(args, "sk", &["--signal", "--kill-after"]).get(1..)?,
            "flock" => {
                // Then the lock file, then `-c script` or a command.
                let rest =
                    skip_options(args, "wE", &["--timeout", "--conflict-exit-code"]).get(1..)?;
                if rest
                    .first()
                    .is_some_and(|word| word == "-c" || word == "--command")
                {
                    return Some((name, rest));
                }
                rest
            }
            "runuser" if args.iter().any(|word| word == "-u") => {
                skip_options(args, "ugGsw", &["--user"])
            }
            _ => return Some((name, args)),
        };
    }
}

/// Deliberately narrow: the constructs that are known to parse an argument as
/// code. Option injection (`env {{query}}`) is left to the documentation.
fn reparsed_in_command(words: &[String]) -> Option<Reparsed> {
    let (name, args) = program(words)?;
    reparsed_by(name, args).or_else(|| {
        // `find -exec` and a terminal's `-e` start another command. To `grep`
        // and `sed`, `-e` is a pattern or a script.
        let e_is_a_command = !matches!(name, "grep" | "egrep" | "fgrep" | "rg" | "sed");
        args.iter().enumerate().find_map(|(index, word)| {
            let starts_command = match word.as_str() {
                "-exec" | "-execdir" | "-ok" | "-okdir" => true,
                "-e" => e_is_a_command,
                _ => false,
            };
            if !starts_command {
                return None;
            }
            reparsed_in_command(&args[index + 1..])
        })
    })
}

/// Whether the program `name` parses one of `args` as code.
fn reparsed_by(name: &str, args: &[String]) -> Option<Reparsed> {
    const ARGUMENT: &str = "pass it as an argument instead: sh -c '… \"$1\"' sh VALUE";
    let found = |word: &String, by, advice| {
        user_placeholder(word).map(|placeholder| Reparsed {
            placeholder: placeholder.to_string(),
            by,
            advice,
        })
    };
    match name {
        "sh" | "bash" | "dash" | "zsh" | "ksh" | "ash" | "fish" => {
            let mut takes_script = false;
            let mut args = args.iter();
            while let Some(word) = args.next() {
                if word.starts_with("--") {
                    continue;
                }
                if word.starts_with(['-', '+']) {
                    takes_script |= word.starts_with('-') && word.contains('c');
                    if word.ends_with(['o', 'O']) {
                        args.next();
                    }
                    continue;
                }
                return takes_script
                    .then(|| found(word, "`sh -c`", ARGUMENT))
                    .flatten();
            }
            None
        }
        "su" | "runuser" | "flock" => {
            let script = args
                .iter()
                .skip_while(|word| !matches!(word.as_str(), "-c" | "--command"))
                .nth(1)?;
            found(script, "`-c`", ARGUMENT)
        }
        "eval" => args.iter().find_map(|word| {
            found(
                word,
                "`eval`",
                "drop the `eval`, or assign first and quote: v=VALUE; eval 'printf %s \"$v\"'",
            )
        }),
        "trap" => {
            let action = args.iter().find(|word| !word.starts_with('-'))?;
            found(
                action,
                "`trap`",
                "assign first and keep the action fixed: v=VALUE; trap 'echo \"$v\"' EXIT",
            )
        }
        "ssh" => {
            // Past the options and the destination is the command; options may
            // also stand between the two.
            const WITH_OPERAND: &str = "BbcDEeFIiJLlmOoPpQRSWw";
            let destination = skip_options(args, WITH_OPERAND, &[]);
            let command = skip_options(destination.get(1..)?, WITH_OPERAND, &[]);
            command.iter().find_map(|word| {
                found(
                    word,
                    "the remote shell of `ssh`",
                    "send it on stdin instead: printf %s VALUE | ssh host 'cat'",
                )
            })
        }
        "awk" | "gawk" | "mawk" | "nawk" => {
            let mut args = args.iter();
            let program = loop {
                let word = args.next()?;
                match word.as_str() {
                    "-f" => return None,
                    "-F" | "-v" => {
                        args.next();
                    }
                    "--" => break args.next()?,
                    _ if word.starts_with('-') => {}
                    _ => break word,
                }
            };
            found(
                program,
                "`awk`",
                "keep the program fixed and pass the value as data: awk -v v=VALUE '…'",
            )
        }
        _ => None,
    }
}

/// The entries of `key`, joined to `dir`, after reporting the ones the
/// loader drops. Existence is checked here too.
fn lint_paths(
    dir: &Path,
    table: &toml::Table,
    key: &str,
    file: &Path,
    findings: &mut Vec<Finding>,
) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for value in string_array(table, key, file, findings) {
        let path = Path::new(&value);
        if path.is_absolute()
            || path
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            findings.push(Finding::error(
                "path-unsafe",
                file,
                format!("`{value}` in `{key}` is ignored: paths must stay inside the extension directory"),
            ));
            continue;
        }
        let full = dir.join(path);
        if !full.is_file() {
            findings.push(Finding::error(
                "path-missing",
                file,
                format!("`{value}` in `{key}` does not exist"),
            ));
        }
        paths.push(full);
    }
    paths
}

fn string_array(
    table: &toml::Table,
    key: &str,
    file: &Path,
    findings: &mut Vec<Finding>,
) -> Vec<String> {
    let Some(value) = table.get(key) else {
        return Vec::new();
    };
    let Some(items) = value.as_array() else {
        findings.push(Finding::error(
            "wrong-type",
            file,
            format!("`{key}` must be a list of strings: {key} = [\"…\"]"),
        ));
        return Vec::new();
    };
    let mut strings = Vec::new();
    for item in items {
        match item.as_str().map(str::trim) {
            Some(text) if !text.is_empty() => strings.push(text.to_string()),
            _ => findings.push(Finding::error(
                "wrong-type",
                file,
                format!("`{key}` has an entry that is not a non-empty string: {item}"),
            )),
        }
    }
    strings
}

fn canonical_capabilities() -> Vec<&'static str> {
    [
        Capability::Shell,
        Capability::Network,
        Capability::Filesystem,
        Capability::ClipboardRead,
        Capability::ClipboardWrite,
        Capability::OpenUrl,
        Capability::OpenPath,
    ]
    .into_iter()
    .map(Capability::label)
    .collect()
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn relative(dir: &Path, path: &Path) -> String {
    path.strip_prefix(dir).unwrap_or(path).display().to_string()
}

/// The known word within two edits of `word`, for "did you mean".
fn closest<'a>(word: &str, known: &[&'a str]) -> Option<&'a str> {
    known
        .iter()
        .map(|candidate| (edit_distance(word, candidate), *candidate))
        .filter(|(distance, _)| *distance <= 2)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut current = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(ca != *cb);
            current.push(substitution.min(previous[j + 1] + 1).min(current[j] + 1));
        }
        previous = current;
    }
    previous[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Extension(PathBuf);

    impl Extension {
        fn new(tag: &str, manifest: &str) -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "zeshicast-lint-{tag}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("extension.toml"), manifest).unwrap();
            Self(dir)
        }

        fn file(self, name: &str, content: &str, executable: bool) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, content).unwrap();
            let mode = if executable { 0o755 } else { 0o644 };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            self
        }

        fn rules(&self) -> Vec<(Severity, &'static str)> {
            lint_extension(&self.0)
                .into_iter()
                .map(|finding| (finding.severity, finding.rule))
                .collect()
        }

        fn messages(&self) -> String {
            render_text(&lint_extension(&self.0))
        }
    }

    impl Drop for Extension {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const HEAD: &str = "id = \"t.x\"\nname = \"X\"\nversion = \"1\"\n";
    const SHELL_COMMAND: &str =
        "name = \"Hi\"\nmode = \"argv\"\nprogram = \"true\"\npermissions = [\"shell\"]\n";
    const SCRIPT: &str = "#!/bin/sh\n# @raycast.schemaVersion 1\n# @raycast.title Hi\ntrue\n";

    fn errors(rules: &[(Severity, &'static str)]) -> Vec<&'static str> {
        rules
            .iter()
            .filter(|(severity, _)| *severity == Severity::Error)
            .map(|(_, rule)| *rule)
            .collect()
    }

    #[test]
    fn the_template_extension_passes() {
        let template =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/examples/extension-template");
        let findings = lint_extension(&template);
        assert!(findings.is_empty(), "{}", render_text(&findings));
    }

    #[test]
    fn a_missing_manifest_and_broken_toml_are_errors() {
        let dir = std::env::temp_dir().join(format!("zeshicast-lint-none-{}", std::process::id()));
        assert_eq!(lint_extension(&dir)[0].rule, "manifest-missing");

        let broken = Extension::new("toml", "id = \"x\nname = 1");
        assert_eq!(errors(&broken.rules()), ["toml-syntax"]);
        assert!(broken.messages().contains("line"), "{}", broken.messages());
    }

    #[test]
    fn required_keys_must_be_non_empty_strings() {
        let ext = Extension::new("required", "id = \"\"\nname = 3\n");
        assert_eq!(
            errors(&ext.rules()),
            ["required-key", "required-key", "required-key"]
        );
    }

    #[test]
    fn unknown_keys_are_errors_with_a_suggestion() {
        let ext = Extension::new("unknown", &format!("{HEAD}capabilites = [\"shell\"]\n"));
        assert_eq!(errors(&ext.rules()), ["unknown-key"]);
        assert!(ext.messages().contains("did you mean `capabilities`"));
    }

    #[test]
    fn allow_lists_the_capabilities_a_packager_accepts() {
        let ext = Extension::new(
            "allow",
            &format!("{HEAD}capabilities = [\"network\", \"clipboard_write\"]\n"),
        );
        let rules = |allowed: &[&str]| {
            let allowed: Vec<String> = allowed.iter().map(|a| a.to_string()).collect();
            lint_extension_allowing(&ext.0, &allowed)
                .into_iter()
                .filter(|finding| finding.rule == "capability-not-allowed")
                .map(|finding| finding.message)
                .collect::<Vec<_>>()
        };
        assert!(rules(&["network", "clipboard_write"]).is_empty());
        let refused = rules(&["open_url", "clipboard_write"]);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("`network`"));
    }

    #[test]
    fn unknown_capabilities_are_errors_and_aliases_warnings() {
        let ext = Extension::new(
            "caps",
            &format!("{HEAD}capabilities = [\"shel\", \"net\"]\n"),
        );
        assert_eq!(
            ext.rules(),
            [
                (Severity::Error, "capability-unknown"),
                (Severity::Warning, "capability-alias")
            ]
        );
        assert!(ext.messages().contains("did you mean `shell`"));
        assert!(ext.messages().contains("read as `network`"));
    }

    #[test]
    fn absolute_parent_and_missing_paths_are_errors() {
        let ext = Extension::new(
            "paths",
            &format!(
                "{HEAD}capabilities = [\"shell\"]\ncommands = [\"/etc/a.toml\", \"../b.toml\", \"gone.toml\"]\n"
            ),
        );
        assert_eq!(
            errors(&ext.rules()),
            ["path-unsafe", "path-unsafe", "path-missing"]
        );
    }

    #[test]
    fn lists_must_hold_strings() {
        let ext = Extension::new(
            "types",
            &format!("{HEAD}commands = \"a.toml\"\nscripts = [1]\n"),
        );
        assert_eq!(errors(&ext.rules()), ["wrong-type", "wrong-type"]);
    }

    #[test]
    fn binaries_need_shell_protocol_and_the_exec_bit() {
        let ext = Extension::new("binaries", &format!("{HEAD}binaries = [\"bin/tool\"]\n")).file(
            "bin/tool",
            "#!/bin/sh\n",
            false,
        );
        assert_eq!(
            errors(&ext.rules()),
            ["needs-shell", "protocol", "binary-not-executable"]
        );

        let future = Extension::new(
            "future",
            &format!("{HEAD}protocol = 7\ncapabilities = [\"shell\"]\nbinaries = [\"bin/tool\"]\n"),
        )
        .file("bin/tool", "#!/bin/sh\n", true);
        assert_eq!(errors(&future.rules()), ["protocol"]);
        assert!(
            future
                .messages()
                .contains("`protocol = 7` is not supported")
        );
    }

    #[test]
    fn a_protocol_without_binaries_is_a_warning() {
        let ext = Extension::new("protocol-only", &format!("{HEAD}protocol = 1\n"));
        assert_eq!(ext.rules(), [(Severity::Warning, "protocol")]);
    }

    #[test]
    fn commands_must_be_toml_valid_and_have_shell() {
        let ext = Extension::new(
            "commands",
            &format!(
                "{HEAD}capabilities = [\"shell\"]\ncommands = [\"tool\", \"bad.toml\", \"empty.toml\", \"no-shell.toml\"]\n"
            ),
        )
        .file("tool", "#!/bin/sh\n", true)
        .file("bad.toml", "name = ", false)
        .file("empty.toml", "description = \"no name\"\n", false)
        .file("no-shell.toml", "name = \"A\"\ncommand = \"true\"\n", false);
        assert_eq!(
            errors(&ext.rules()),
            [
                "command-not-toml",
                "toml-syntax",
                "command-invalid",
                "needs-shell"
            ]
        );
    }

    #[test]
    fn inserting_the_clipboard_needs_clipboard_read_in_both_files() {
        let command = |permissions: &str| {
            format!(
                "name = \"A\"\ncommand = \"echo {{{{clipboard}}}}\"\npermissions = {permissions}\n"
            )
        };
        let both = "[\"shell\", \"clipboard_read\"]";
        for (manifest, permissions, expected) in [
            (both, both, &[][..]),
            (both, "[\"shell\"]", &["needs-clipboard-read"][..]),
            ("[\"shell\"]", both, &["needs-clipboard-read"][..]),
        ] {
            let ext = Extension::new(
                "clipboard",
                &format!("{HEAD}capabilities = {manifest}\ncommands = [\"a.toml\"]\n"),
            )
            .file("a.toml", &command(permissions), false);
            assert_eq!(errors(&ext.rules()), expected);
        }
    }

    #[test]
    fn the_manifest_ceiling_blocks_and_caps_command_permissions() {
        let command = "name = \"A\"\ncommand = \"true\"\npermissions = [\"shell\", \"network\"]\n";
        let ext = Extension::new("ceiling", &format!("{HEAD}commands = [\"a.toml\"]\n"))
            .file("a.toml", command, false);
        assert_eq!(
            ext.rules(),
            [
                (Severity::Error, "needs-shell"),
                (Severity::Warning, "permission-capped")
            ]
        );

        let granted = Extension::new(
            "granted",
            &format!("{HEAD}capabilities = [\"shell\"]\ncommands = [\"a.toml\"]\n"),
        )
        .file("a.toml", SHELL_COMMAND, false);
        assert!(granted.rules().is_empty(), "{}", granted.messages());
    }

    #[test]
    fn scripts_need_metadata_and_shell() {
        let ext = Extension::new(
            "scripts",
            &format!("{HEAD}scripts = [\"ok.sh\", \"bare.sh\"]\n"),
        )
        .file("ok.sh", SCRIPT, true)
        .file("bare.sh", "#!/bin/sh\ntrue\n", true);
        assert_eq!(errors(&ext.rules()), ["script-metadata", "needs-shell"]);
    }

    #[test]
    fn json_output_is_machine_readable() {
        let ext = Extension::new("json", &format!("{HEAD}protocol = 1\n"));
        let parsed: serde_json::Value =
            serde_json::from_str(&render_json(&lint_extension(&ext.0))).unwrap();
        assert_eq!(parsed[0]["severity"], "warning");
        assert_eq!(parsed[0]["rule"], "protocol");
        assert!(
            parsed[0]["file"]
                .as_str()
                .unwrap()
                .ends_with("extension.toml")
        );
        assert!(!has_errors(&lint_extension(&ext.0)));
    }

    #[test]
    fn a_bad_date_format_is_a_warning_not_an_error() {
        // R1.3: the command still loads; the linter names the bad template.
        let ext = Extension::new(
            "bad-date",
            &format!("{HEAD}capabilities = [\"shell\"]\ncommands = [\"a.toml\"]\n"),
        )
        .file(
            "a.toml",
            "name = \"Hi\"\nmode = \"argv\"\nprogram = \"true\"\npermissions = [\"shell\"]\ncommand = \"true\"\n",
            false,
        );
        assert!(lint_extension(&ext.0).is_empty(), "{}", ext.messages());

        let bad = Extension::new(
            "bad-date-cmd",
            &format!("{HEAD}capabilities = [\"shell\"]\ncommands = [\"a.toml\"]\n"),
        )
        .file(
            "a.toml",
            "name = \"Hi\"\ncommand = \"echo {{date:%H:%i}}\"\npermissions = [\"shell\"]\n",
            false,
        );
        let rules = bad.rules();
        assert!(
            rules.contains(&(Severity::Warning, "bad-date-format")),
            "{}",
            bad.messages()
        );
        assert!(errors(&rules).is_empty(), "{}", bad.messages());
        assert!(bad.messages().contains("%H:%i"));

        let bad_script = Extension::new(
            "bad-date-script",
            &format!("{HEAD}capabilities = [\"shell\"]\nscripts = [\"ok.sh\"]\n"),
        )
        .file(
            "ok.sh",
            "#!/bin/sh\n# @raycast.schemaVersion 1\n# @raycast.title Hi\necho {{date:%H:%i}}\n",
            true,
        );
        assert!(
            bad_script
                .rules()
                .contains(&(Severity::Warning, "bad-date-format")),
            "{}",
            bad_script.messages()
        );
    }

    #[test]
    fn a_placeholder_that_is_parsed_again_is_flagged() {
        for template in [
            r#"sh -c "echo {{clipboard}}""#,
            "bash -c 'echo {{query}}'",
            "bash -o pipefail -lc {{arg:x}}",
            "/bin/sh -c -- 'echo {{pref:x}}'",
            "eval echo {{clipboard}}",
            "true && eval \"echo {{query}}\"",
            "ls | xargs -I{} sh -c 'echo {} {{query}}'",
            "find . -exec sh -c \"echo {{query}}\" \\;",
            "trap {{clipboard}} EXIT",
            "awk \"BEGIN { print {{clipboard}} }\"",
            "cat f | awk -F : '{ print {{arg:col}} }'",
            "ssh host echo {{query}}",
            "sudo -u me ssh -p 22 -o BatchMode=yes host 'ls {{query}}'",
            "su root -c 'id {{query}}'",
            "echo \"$(ssh host id {{query}})\"",
            "if true; then eval {{ query }}; fi",
            "sudo -nu me env -u HOME LANG=C sh -c 'echo {{query}}'",
            "timeout -s KILL 5 bash -c 'echo {{query}}'",
            "flock -n /tmp/l -c 'echo {{query}}'",
            "flock -w 5 /tmp/l sh -c 'echo {{query}}'",
            "foot -e sh -c 'echo {{query}}'",
            "ssh -vp 22 host id {{query}}",
            "cat <<EOF\ntext\nEOF\neval {{query}}",
            "cat <<-'EOF' && eval {{query}}\n\ttext\n\tEOF",
        ] {
            assert!(reparsed_in_shell(template).is_some(), "{template}");
        }
    }

    #[test]
    fn ordinary_and_safe_templates_are_not_flagged() {
        for template in [
            r#"sh -c 'echo -- "$1"' sh {{clipboard}}"#,
            "bash -c 'grep -- \"$1\" log' bash {{query}} 2>&1",
            "find . -exec sh -c 'echo \"$1\" \"$2\"' sh {{query}} {} \\;",
            "sh script.sh {{query}}",
            "bash -x script.sh -c {{query}}",
            "ssh host uptime",
            "ssh host uptime > {{arg:file}}",
            "ssh -p {{arg:port}} {{arg:host}} uptime",
            "printf %s {{clipboard}} | ssh host 'cat'",
            "v={{query}}; trap 'echo \"$v\"' EXIT",
            "v={{query}}; eval 'printf %s \"$v\"'",
            "awk -v v={{query}} 'BEGIN { print v }'",
            "awk '{ print $1 }' {{arg:file}}",
            "grep -- eval {{query}}",
            "man ssh {{query}}",
            "echo {{query}} # eval {{query}}",
            "echo 'sh -c' {{query}}",
            "sh -c 'echo {{date}} {{uuid}}'",
            "sudo grep eval {{query}}",
            "env LANG=C man awk {{query}}",
            "sudo -u ssh ls {{query}}",
            "echo bash -c {{query}}",
            "grep su -c {{query}}",
            "grep -e ssh {{query}}",
            "flock -n lock gcc -c {{arg:file}}",
            "cat > f <<'EOF'\nssh host {{query}}\nEOF",
            "cat <<-EOF > f\n\teval {{query}}\n\tEOF\nls",
            "cat <<< {{query}}",
            "ssh -vp 22 {{arg:host}}",
            "ssh -p22 {{arg:host}} uptime",
        ] {
            assert!(reparsed_in_shell(template).is_none(), "{template}");
        }
    }

    #[test]
    fn reparsed_placeholders_are_warnings_in_shell_and_argv_commands() {
        let rules = |command: &str| {
            Extension::new(
                "reparsed",
                &format!("{HEAD}capabilities = [\"shell\"]\ncommands = [\"a.toml\"]\n"),
            )
            .file(
                "a.toml",
                &format!("name = \"A\"\npermissions = [\"shell\"]\n{command}"),
                false,
            )
            .rules()
        };
        let warning = [(Severity::Warning, "placeholder-reparsed")];
        assert_eq!(rules("command = \"eval {{query}}\"\n"), warning);
        assert_eq!(
            rules("mode = \"argv\"\nprogram = \"sh\"\nargs = [\"-c\", \"echo {{query}}\"]\n"),
            warning
        );
        assert!(
            rules(
                "mode = \"argv\"\nprogram = \"sh\"\nargs = [\"-c\", \"echo \\\"$1\\\"\", \"sh\", \"{{query}}\"]\n"
            )
            .is_empty()
        );
    }

    #[test]
    fn suggestions_stay_close() {
        assert_eq!(closest("binarys", &MANIFEST_KEYS), Some("binaries"));
        assert_eq!(closest("description", &MANIFEST_KEYS), None);
    }
}

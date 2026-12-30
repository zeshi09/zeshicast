use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub enum CliCommand {
    Help,
    Version,
    /// The arguments make no sense: the message goes to stderr, exit code 2.
    UsageError(String),
    Export {
        dest: PathBuf,
        /// None when --include-secrets was not passed on the CLI; then the
        /// `export_include_secrets` preference decides.
        include_secrets: Option<bool>,
        /// None when --include-history was not passed on the CLI; then the
        /// `export_include_history` preference decides (default: excluded).
        include_history: Option<bool>,
    },
    Import {
        src: PathBuf,
    },
    /// `--extension-lint <dir> [--json]` (Q5.3).
    ExtensionLint {
        dir: PathBuf,
        json: bool,
        /// `--allow a,b`: the capabilities the manifest may ask for (Q5.6).
        allow: Option<Vec<String>>,
    },
    /// `--extension-install <id> [--registry <file|https-url>] [--root <dir>]
    /// [--yes]` (Q5.6). `root` replaces `~/.config/zeshicast`.
    ExtensionInstall {
        id: String,
        registry: Option<String>,
        root: Option<PathBuf>,
        yes: bool,
    },
    /// `--reset-encrypted-data [--yes]` (Q6.3): delete clipboard history,
    /// snippets and their key, when the key is lost.
    ResetEncryptedData {
        yes: bool,
    },
    Query(String),
    Repl,
}

pub fn parse_cli_args<I, T>(args: I) -> CliCommand
where
    I: IntoIterator<Item = T>,
    T: Into<String>,
{
    let args: Vec<String> = args.into_iter().map(Into::into).collect();
    let Some((first, rest)) = args.split_first() else {
        return CliCommand::Repl;
    };

    // P4.3: an option acts only as the *first* argument, so a query that merely
    // contains the word stays a query: `zeshicast shell ls -h`.
    let command = match first.as_str() {
        "-h" | "--help" => Ok(CliCommand::Help),
        "-V" | "--version" => Ok(CliCommand::Version),
        // `--` is the way to search for text that looks like an option.
        "--" if rest.is_empty() => Err("`--` needs a query after it".to_string()),
        "--" => Ok(CliCommand::Query(rest.join(" "))),
        "--export" => parse_export(rest),
        "--import" => parse_import(rest),
        "--extension-lint" => parse_extension_lint(rest),
        "--extension-install" => parse_extension_install(rest),
        "--reset-encrypted-data" => parse_reset(rest),
        option if looks_like_option(option) => Err(format!(
            "unknown option `{option}` (to search for it: zeshicast -- {option})"
        )),
        _ => Ok(CliCommand::Query(args.join(" "))),
    };
    command.unwrap_or_else(CliCommand::UsageError)
}

/// `--x` and `-x` are options; `-` and `-5+3` are something to search for.
fn looks_like_option(arg: &str) -> bool {
    arg.strip_prefix('-')
        .is_some_and(|rest| rest.starts_with(|c: char| c == '-' || c.is_ascii_alphabetic()))
}

/// The arguments after a command, split into options and the rest. Every
/// command takes what it knows and [`Arguments::finish`] rejects the leftovers,
/// so that a typo is never silently ignored.
struct Arguments<'a> {
    left: std::vec::IntoIter<&'a str>,
}

enum Argument<'a> {
    /// `--name` or `--name=value`.
    Option(&'a str, Option<&'a str>),
    Positional(&'a str),
}

impl<'a> Arguments<'a> {
    fn new(args: &'a [String]) -> Self {
        let left: Vec<&str> = args.iter().map(String::as_str).collect();
        Self {
            left: left.into_iter(),
        }
    }

    fn next(&mut self) -> Option<Argument<'a>> {
        let arg = self.left.next()?;
        Some(if looks_like_option(arg) {
            match arg.split_once('=') {
                Some((name, value)) => Argument::Option(name, Some(value)),
                None => Argument::Option(arg, None),
            }
        } else {
            Argument::Positional(arg)
        })
    }

    fn peek(&self) -> Option<&'a str> {
        self.left.as_slice().first().copied()
    }

    /// The value of `name`: what followed `=`, else the next argument.
    fn value(&mut self, name: &str, inline: Option<&str>) -> Result<String, String> {
        if let Some(value) = inline {
            return Ok(value.to_string());
        }
        match self.peek() {
            Some(value) if !looks_like_option(value) => {
                self.left.next();
                Ok(value.to_string())
            }
            _ => Err(format!("{name} needs a value")),
        }
    }

    /// The value of a boolean option, accepted alike after `=` and after a
    /// space. A following word that is no boolean is left for the caller only
    /// if it can be told apart from a mistyped one: a path has a `/` or a `.`.
    fn boolean(&mut self, name: &str, inline: Option<&str>) -> Result<bool, String> {
        let invalid =
            |value: &str| format!("{name} takes true/false, 1/0 or yes/no, not `{value}`");
        if let Some(value) = inline {
            return boolean_word(value).ok_or_else(|| invalid(value));
        }
        let Some(next) = self.peek().filter(|next| !looks_like_option(next)) else {
            return Ok(true);
        };
        if let Some(value) = boolean_word(next) {
            self.left.next();
            Ok(value)
        } else if next.contains(['/', '.']) {
            Ok(true)
        } else {
            Err(invalid(next))
        }
    }
}

fn boolean_word(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

/// Store an argument that may be given once.
fn set_once<T>(slot: &mut Option<T>, value: T, what: &str) -> Result<(), String> {
    match slot.replace(value) {
        None => Ok(()),
        Some(_) => Err(format!("{what} is given twice")),
    }
}

/// A switch takes no value.
fn switch(name: &str, inline: Option<&str>) -> Result<bool, String> {
    match inline {
        None => Ok(true),
        Some(_) => Err(format!("{name} takes no value")),
    }
}

fn unknown_option(command: &str, name: &str) -> String {
    format!("unknown option `{name}` for {command}")
}

fn extra_argument(command: &str, arg: &str) -> String {
    format!("unexpected argument `{arg}` for {command}")
}

fn parse_export(args: &[String]) -> Result<CliCommand, String> {
    let mut args = Arguments::new(args);
    let (mut dest, mut include_secrets, mut include_history) = (None, None, None);
    while let Some(arg) = args.next() {
        match arg {
            Argument::Option(name @ "--include-secrets", inline) => {
                let value = args.boolean(name, inline)?;
                set_once(&mut include_secrets, value, name)?;
            }
            Argument::Option(name @ "--include-history", inline) => {
                let value = args.boolean(name, inline)?;
                set_once(&mut include_history, value, name)?;
            }
            Argument::Option(name, _) => return Err(unknown_option("--export", name)),
            Argument::Positional(path) if dest.is_none() => dest = Some(PathBuf::from(path)),
            Argument::Positional(extra) => return Err(extra_argument("--export", extra)),
        }
    }
    Ok(CliCommand::Export {
        dest: dest.unwrap_or_else(|| PathBuf::from("zeshicast-config.tar.gz")),
        include_secrets,
        include_history,
    })
}

fn parse_import(args: &[String]) -> Result<CliCommand, String> {
    let mut args = Arguments::new(args);
    let mut src = None;
    while let Some(arg) = args.next() {
        match arg {
            Argument::Option(name, _) => return Err(unknown_option("--import", name)),
            Argument::Positional(path) if src.is_none() => src = Some(PathBuf::from(path)),
            Argument::Positional(extra) => return Err(extra_argument("--import", extra)),
        }
    }
    match src {
        Some(src) => Ok(CliCommand::Import { src }),
        None => Err("--import needs an archive".to_string()),
    }
}

fn parse_extension_lint(args: &[String]) -> Result<CliCommand, String> {
    let mut args = Arguments::new(args);
    let (mut dir, mut json, mut allow) = (None, false, None);
    while let Some(arg) = args.next() {
        match arg {
            Argument::Option(name @ "--json", inline) => json = switch(name, inline)?,
            Argument::Option(name @ "--allow", inline) => {
                let list = args.value(name, inline)?;
                let list = list
                    .split(',')
                    .map(str::trim)
                    .filter(|capability| !capability.is_empty())
                    .map(str::to_string)
                    .collect();
                set_once(&mut allow, list, name)?;
            }
            Argument::Option(name, _) => return Err(unknown_option("--extension-lint", name)),
            Argument::Positional(path) if dir.is_none() => dir = Some(PathBuf::from(path)),
            Argument::Positional(extra) => return Err(extra_argument("--extension-lint", extra)),
        }
    }
    match dir {
        Some(dir) => Ok(CliCommand::ExtensionLint { dir, json, allow }),
        None => Err("--extension-lint needs a directory".to_string()),
    }
}

fn parse_extension_install(args: &[String]) -> Result<CliCommand, String> {
    let mut args = Arguments::new(args);
    let (mut id, mut registry, mut root, mut yes) = (None, None, None, false);
    while let Some(arg) = args.next() {
        match arg {
            Argument::Option(name @ "--registry", inline) => {
                let value = args.value(name, inline)?;
                set_once(&mut registry, value, name)?;
            }
            Argument::Option(name @ "--root", inline) => {
                let value = PathBuf::from(args.value(name, inline)?);
                set_once(&mut root, value, name)?;
            }
            Argument::Option(name @ "--yes", inline) => yes = switch(name, inline)?,
            Argument::Option(name, _) => return Err(unknown_option("--extension-install", name)),
            Argument::Positional(value) if id.is_none() => id = Some(value.to_string()),
            Argument::Positional(extra) => {
                return Err(extra_argument("--extension-install", extra));
            }
        }
    }
    match id {
        Some(id) => Ok(CliCommand::ExtensionInstall {
            id,
            registry,
            root,
            yes,
        }),
        None => Err("--extension-install needs an extension id".to_string()),
    }
}

fn parse_reset(args: &[String]) -> Result<CliCommand, String> {
    let mut args = Arguments::new(args);
    let mut yes = false;
    while let Some(arg) = args.next() {
        match arg {
            Argument::Option(name @ "--yes", inline) => yes = switch(name, inline)?,
            Argument::Option(name, _) => {
                return Err(unknown_option("--reset-encrypted-data", name));
            }
            Argument::Positional(extra) => {
                return Err(extra_argument("--reset-encrypted-data", extra));
            }
        }
    }
    Ok(CliCommand::ResetEncryptedData { yes })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_lint_takes_a_directory_and_an_optional_json_flag() {
        assert_eq!(
            parse_cli_args(vec!["--extension-lint", "ext"]),
            CliCommand::ExtensionLint {
                dir: PathBuf::from("ext"),
                json: false,
                allow: None,
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--extension-lint", "--json", "ext"]),
            CliCommand::ExtensionLint {
                dir: PathBuf::from("ext"),
                json: true,
                allow: None,
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--extension-lint", "--allow", "shell,open_url", "ext"]),
            CliCommand::ExtensionLint {
                dir: PathBuf::from("ext"),
                json: false,
                allow: Some(vec!["shell".to_string(), "open_url".to_string()]),
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--extension-lint", "ext", "--allow", ""]),
            CliCommand::ExtensionLint {
                dir: PathBuf::from("ext"),
                json: false,
                allow: Some(Vec::new()),
            }
        );
        assert_eq!(
            parse_cli_args(vec![
                "--extension-install",
                "--registry",
                "reg.toml",
                "you.hello",
                "--root",
                "/tmp/sandbox",
                "--yes"
            ]),
            CliCommand::ExtensionInstall {
                id: "you.hello".to_string(),
                registry: Some("reg.toml".to_string()),
                root: Some(PathBuf::from("/tmp/sandbox")),
                yes: true,
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--extension-install", "you.hello"]),
            CliCommand::ExtensionInstall {
                id: "you.hello".to_string(),
                registry: None,
                root: None,
                yes: false,
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--reset-encrypted-data", "--yes"]),
            CliCommand::ResetEncryptedData { yes: true }
        );
        // Only as the first argument, like --export.
        assert_eq!(
            parse_cli_args(vec!["find", "--extension-lint"]),
            CliCommand::Query("find --extension-lint".to_string())
        );
    }

    #[test]
    fn test_parse_cli_args() {
        assert_eq!(parse_cli_args(Vec::<String>::new()), CliCommand::Repl);
        assert_eq!(parse_cli_args(vec!["--help"]), CliCommand::Help);
        assert_eq!(
            parse_cli_args(vec!["--export", "out.tar.gz"]),
            CliCommand::Export {
                dest: PathBuf::from("out.tar.gz"),
                include_secrets: None,
                include_history: None,
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--export", "out.tar.gz", "--include-secrets"]),
            CliCommand::Export {
                dest: PathBuf::from("out.tar.gz"),
                include_secrets: Some(true),
                include_history: None,
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--export", "out.tar.gz", "--include-secrets", "false"]),
            CliCommand::Export {
                dest: PathBuf::from("out.tar.gz"),
                include_secrets: Some(false),
                include_history: None,
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--export", "--include-secrets=false"]),
            CliCommand::Export {
                dest: PathBuf::from("zeshicast-config.tar.gz"),
                include_secrets: Some(false),
                include_history: None,
            }
        );
        assert_eq!(
            parse_cli_args(vec!["--import", "in.tar.gz"]),
            CliCommand::Import {
                src: PathBuf::from("in.tar.gz")
            }
        );
        assert_eq!(
            parse_cli_args(vec!["firefox", "search"]),
            CliCommand::Query("firefox search".to_string())
        );
    }

    #[test]
    fn query_with_export_substring_is_a_query() {
        // `--export` was searched for anywhere in the argument list, so this
        // exported instead of searching for the words (P4.3).
        assert_eq!(
            parse_cli_args(vec!["shell", "--export", "x"]),
            CliCommand::Query("shell --export x".to_string())
        );
        assert_eq!(
            parse_cli_args(vec!["notes", "--import", "file"]),
            CliCommand::Query("notes --import file".to_string())
        );
    }

    fn export(dest: &str, secrets: Option<bool>, history: Option<bool>) -> CliCommand {
        CliCommand::Export {
            dest: PathBuf::from(dest),
            include_secrets: secrets,
            include_history: history,
        }
    }

    fn query(text: &str) -> CliCommand {
        CliCommand::Query(text.to_string())
    }

    #[test]
    fn options_are_read_only_as_the_first_argument() {
        let cases: &[(&[&str], CliCommand)] = &[
            (&["-h"], CliCommand::Help),
            (&["--help"], CliCommand::Help),
            (&["-V"], CliCommand::Version),
            (&["--version"], CliCommand::Version),
            (&["shell", "ls", "-h"], query("shell ls -h")),
            (&["shell", "git", "--version"], query("shell git --version")),
            (&["--", "--foo"], query("--foo")),
            (&["--", "-h", "x"], query("-h x")),
            (&["shell", "ls", "--", "-a"], query("shell ls -- -a")),
            (&["-5+3"], query("-5+3")),
            (&["-"], query("-")),
        ];
        for (args, expected) in cases {
            assert_eq!(&parse_cli_args(args.to_vec()), expected, "{args:?}");
        }
    }

    #[test]
    fn export_takes_its_path_anywhere_and_booleans_in_both_forms() {
        let default = "zeshicast-config.tar.gz";
        let cases: &[(&[&str], CliCommand)] = &[
            (&["--export"], export(default, None, None)),
            (
                &["--export", "--include-history", "out.tar.gz"],
                export("out.tar.gz", None, Some(true)),
            ),
            (
                &["--export", "--include-history", "./backup"],
                export("./backup", None, Some(true)),
            ),
            (
                &["--export", "--include-secrets", "no", "out"],
                export("out", Some(false), None),
            ),
            (
                &["--export", "--include-secrets", "0"],
                export(default, Some(false), None),
            ),
            (
                &["--export", "--include-secrets=NO"],
                export(default, Some(false), None),
            ),
            (
                &["--export", "--include-secrets", "yes"],
                export(default, Some(true), None),
            ),
            (
                &["--export", "a", "--include-history=1", "--include-secrets"],
                export("a", Some(true), Some(true)),
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(&parse_cli_args(args.to_vec()), expected, "{args:?}");
        }
    }

    #[test]
    fn mistakes_are_usage_errors_that_name_the_culprit() {
        let cases: &[(&[&str], &str)] = &[
            (&["--exprot", "x"], "unknown option `--exprot`"),
            (&["-x"], "unknown option `-x`"),
            (&["--"], "needs a query"),
            (&["--export", "--include-secerts"], "--include-secerts"),
            (&["--export", "--include-secrets=maybe"], "`maybe`"),
            (&["--export", "--include-secrets="], "true/false"),
            (&["--export", "--include-secrets", "nope"], "`nope`"),
            (&["--export", "a", "b"], "unexpected argument `b`"),
            (&["--export", "a", "--include-secrets", "off"], "`off`"),
            (
                &["--export", "--include-history", "--include-history=0"],
                "twice",
            ),
            (&["--export", "--help"], "unknown option `--help`"),
            (&["--import"], "needs an archive"),
            (&["--import", "a", "b"], "unexpected argument `b`"),
            (&["--import", "--force", "a"], "--force"),
            (&["--extension-lint"], "needs a directory"),
            (
                &["--extension-lint", "d", "--allow"],
                "--allow needs a value",
            ),
            (&["--extension-lint", "d", "--jsno"], "--jsno"),
            (&["--extension-lint", "d", "e"], "`e`"),
            (&["--extension-install"], "needs an extension id"),
            (&["--extension-install", "a", "--root"], "--root needs"),
            (
                &["--extension-install", "a", "--registry", "--yes"],
                "--registry needs",
            ),
            (&["--extension-install", "a", "--yes=no"], "takes no value"),
            (&["--reset-encrypted-data", "--yse"], "--yse"),
            (&["--reset-encrypted-data", "now"], "`now`"),
        ];
        for (args, expected) in cases {
            match parse_cli_args(args.to_vec()) {
                CliCommand::UsageError(message) => {
                    assert!(message.contains(expected), "{args:?}: {message}");
                }
                other => panic!("{args:?} was accepted as {other:?}"),
            }
        }
    }
}

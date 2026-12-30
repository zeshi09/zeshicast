use std::borrow::Cow;
use std::collections::HashMap;
use std::time::SystemTime;

use chrono::{DateTime, Local};

use crate::calc::{Calculator, format_number};

#[derive(Debug, Clone)]
pub(crate) struct PlaceholderContext<'a> {
    pub(crate) query: String,
    pub(crate) clipboard: String,
    pub(crate) args: HashMap<String, String>,
    /// Borrowed from the launcher preferences on the per-keystroke search path
    /// so building a context never clones the whole map; owned where the map is
    /// already available by value (form submission, merged command prefs).
    pub(crate) preferences: Cow<'a, HashMap<String, String>>,
    pub(crate) now: SystemTime,
}

impl<'a> PlaceholderContext<'a> {
    pub(crate) fn new(query: &str, clipboard: Option<&String>) -> Self {
        Self {
            query: query.to_string(),
            clipboard: clipboard.cloned().unwrap_or_default(),
            args: HashMap::new(),
            preferences: Cow::Owned(HashMap::new()),
            now: SystemTime::now(),
        }
    }

    /// Attach launcher preferences by reference: the context borrows them for
    /// the duration of the search instead of cloning the map.
    pub(crate) fn with_preferences(mut self, preferences: &'a HashMap<String, String>) -> Self {
        self.preferences = Cow::Borrowed(preferences);
        self
    }
}

/// Expand placeholders verbatim. Use for non-shell contexts (URLs, snippets,
/// environment values).
pub(crate) fn expand_placeholders(template: &str, context: &PlaceholderContext<'_>) -> String {
    expand(template, context, false)
}

/// Expand placeholders for a string that will be passed to `sh -c`. Substituted
/// values (query, clipboard, arg, pref, …) are POSIX shell-quoted so untrusted
/// input (e.g. clipboard containing `$(rm -rf ~)` or `; reboot`) cannot break
/// out into command execution. Command authors therefore must NOT add their own
/// quotes around placeholders — the quoting is supplied here.
pub(crate) fn expand_placeholders_shell(
    template: &str,
    context: &PlaceholderContext<'_>,
) -> String {
    expand(template, context, true)
}

/// Whether expanding `template` would insert the clipboard.
pub(crate) fn reads_clipboard(template: &str) -> bool {
    let mut rest = template;
    while let Some((_, after)) = rest.split_once("{{") {
        let Some((placeholder, after)) = after.split_once("}}") else {
            return false;
        };
        let name = placeholder.split(':').next().unwrap_or_default();
        if name.trim() == "clipboard" {
            return true;
        }
        rest = after;
    }
    false
}

fn expand(template: &str, context: &PlaceholderContext<'_>, shell_escape: bool) -> String {
    let mut output = String::new();
    let mut rest = template;

    while let Some(start) = rest.find("{{") {
        let (before, after_start) = rest.split_at(start);
        output.push_str(before);

        let after_start = &after_start[2..];
        let Some(end) = after_start.find("}}") else {
            output.push_str("{{");
            output.push_str(after_start);
            return output;
        };

        let (placeholder, after_end) = after_start.split_at(end);

        let name = placeholder.trim();
        let suffix = &after_end[2..];
        rest = suffix;
        let Some(value) = render_placeholder(name, context) else {
            // Unknown placeholder: emit it literally, unquoted.
            output.push_str(&format!("{{{{{name}}}}}"));
            continue;
        };
        if !shell_escape {
            output.push_str(&value);
            continue;
        }
        // Where the substituted value lands decides how it must be escaped. A
        // template author may wrap a placeholder in their own quotes; the
        // quoting contexts (unquoted, inside `'…'`, inside `"…"`, a
        // here-document body) are safe because the value is escaped for the
        // one it is inserted into. Everywhere else no escaping can be relied
        // on, so the placeholder stays literal.
        match insert_for_shell(&output, &value, suffix) {
            Ok(text) => output = text,
            Err(reason) => {
                if let Some(reason) = reason {
                    log::warn!("placeholder {{{{{name}}}}} inside {reason} is not expanded");
                }
                output.push_str(&format!("{{{{{name}}}}}"));
            }
        }
    }

    output.push_str(rest);
    output
}

/// `before` with `value` appended, escaped for the place `before` ends in.
/// `after` is the template text that follows. `Err` when no escaping is safe
/// there; its reason is worth a warning, except for a comment.
fn insert_for_shell(
    before: &str,
    value: &str,
    after: &str,
) -> Result<String, Option<&'static str>> {
    let scan = scan_shell(before);
    let mut output = before.to_string();
    if let Some(heredoc) = scan.open_heredoc {
        // A body is not a quoting context: quotes are literal there while `$`,
        // backticks and backslashes keep working unless the delimiter was
        // quoted.
        if !heredoc.quoted {
            detach_author_escape(&mut output);
        }
        let escaped = heredoc_escape(value, heredoc.quoted);
        // The shell compares whole body lines with the delimiter, so the
        // check covers the line the value lands on: the text before it on
        // its first line and after it on its last ("E{{clipboard}}" with
        // "OF\nid" makes an "EOF" line that would close the body early).
        let (earlier, line_prefix) = output.rsplit_once('\n').unwrap_or(("", &output));
        let line_suffix = after.split('\n').next().unwrap_or_default();
        // A trailing backslash joins two body lines before that comparison.
        let joined = !heredoc.quoted
            && (trailing_backslash_run(earlier) % 2 == 1
                || trailing_backslash_run(line_suffix) % 2 == 1);
        if joined || !heredoc_can_hold(&heredoc, &format!("{line_prefix}{escaped}{line_suffix}")) {
            return Err(Some("a here-document its value could end"));
        }
        output.push_str(&escaped);
        return Ok(output);
    }
    match scan.context {
        // The rest of the line is not code at all, and a newline in the value
        // would end the comment.
        ShellContext::Comment => return Err(None),
        // An inner shell re-lexes the text.
        ShellContext::Backtick => return Err(Some("backticks")),
        // Shell quotes are not honoured, and bash evaluates the operands.
        ShellContext::Arithmetic => return Err(Some("arithmetic expansion")),
        ShellContext::Unsafe => return Err(Some("a shell construct it cannot be quoted for")),
        // Quoting does not matter to bash here.
        _ if in_arithmetic_test(before, after) => {
            return Err(Some("an arithmetic [[ … ]] test"));
        }
        ShellContext::Unquoted | ShellContext::Double => detach_author_escape(&mut output),
        ShellContext::Single => {}
    }
    output.push_str(&escape_for_context(value, scan.context));
    Ok(output)
}

/// Keep the author's last character from combining with the value. A lone
/// backslash would escape the first byte of our escape sequence instead of
/// standing for itself, and a lone `$` would turn a value of `(id)` into
/// `$(id)` inside double quotes, or our `'…'` into bash's `$'…'` outside.
/// Both become the literal character the author typed.
fn detach_author_escape(output: &mut String) {
    if trailing_backslash_run(output) % 2 == 1 {
        output.push('\\');
        return;
    }
    let dollars = output.chars().rev().take_while(|ch| *ch == '$').count();
    let head = &output[..output.len() - dollars];
    // `\$` is escaped already; `$$` is the shell's PID and complete.
    let escaped = trailing_backslash_run(head) % 2;
    if dollars > escaped && (dollars - escaped) % 2 == 1 {
        output.pop();
        output.push_str("\\$");
    }
}

/// Whether the value would sit in `[[ … ]]` next to an arithmetic operator:
/// `[[ $x -eq 1 ]]` evaluates its operands like `$(( … ))` does.
fn in_arithmetic_test(before: &str, after: &str) -> bool {
    let Some((_, open)) = before.rsplit_once("[[") else {
        return false;
    };
    if open.contains("]]") {
        return false;
    }
    let rest = after.split("]]").next().unwrap_or_default();
    [open, rest].iter().any(|part| {
        part.split_whitespace()
            .any(|word| matches!(word, "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" | "-v"))
    })
}

/// POSIX single-quote escaping: wrap in `'…'`, turning embedded `'` into `'\''`.
fn shell_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Which shell quoting context the text ends in, following POSIX lexing rules:
/// inside single quotes every character is literal (a `"` does NOT open a
/// double-quoted segment); inside double quotes a single quote is literal and
/// does NOT open a single-quoted segment; a backslash escapes the following
/// character outside single quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShellContext {
    /// Outside any quotes: values need full `'…'` wrapping.
    Unquoted,
    /// Inside an open `'…'` run: everything is literal except `'`.
    Single,
    /// Inside an open `"…"` run: `$`, backtick, `\` and `"` stay special.
    Double,
    /// Inside a `#` comment: the rest of the line is not shell code at all.
    Comment,
    /// Inside an unclosed backtick run: an inner shell re-lexes the text, so
    /// no escaping is reliable; the placeholder is emitted literally.
    Backtick,
    /// Inside an unclosed `$(( … ))`: arithmetic expansion does not honour
    /// shell quotes; the placeholder is emitted literally.
    Arithmetic,
    /// Somewhere shells disagree on the quoting, or this scan cannot follow
    /// it; the placeholder is emitted literally.
    Unsafe,
}

/// Count the run of backslashes at the very end of `text`.
fn trailing_backslash_run(text: &str) -> usize {
    text.chars().rev().take_while(|ch| *ch == '\\').count()
}

/// A here-document whose body the scanned text ends inside of.
#[derive(Debug, Clone)]
struct OpenHeredoc {
    delimiter: String,
    /// The delimiter was quoted (`<<'EOF'`), so nothing expands in the body.
    quoted: bool,
    /// `<<-EOF`: leading tabs are stripped from the terminating line.
    strip_tabs: bool,
}

/// What one pass over shell text ends in.
#[derive(Debug)]
struct ShellScan {
    context: ShellContext,
    open_heredoc: Option<OpenHeredoc>,
}

impl From<ShellContext> for ShellScan {
    fn from(context: ShellContext) -> Self {
        Self {
            context,
            open_heredoc: None,
        }
    }
}

/// One construct of shell text: the index just past its end, or, when the text
/// ends inside it, what a value inserted there would be part of.
type Scanned = Result<usize, ShellScan>;

/// Follow the lexing rules of POSIX shells (and bash, which is `/bin/sh` on
/// many systems) for quotes, comments, escapes, expansions and here-document
/// bodies, up to the end of `text` (P1.3b, R1.6).
///
/// Deliberately conservative: a construct that shells read differently, or
/// that this scan does not model, ends in [`ShellContext::Unsafe`], and since
/// every scan starts from the beginning, so does everything after it. A value
/// left out is an inconvenience; one inserted for the wrong context runs.
fn scan_shell(text: &str) -> ShellScan {
    let chars: Vec<char> = text.chars().collect();
    match scan_code(&chars, 0, CodeEnd::Text, false) {
        Err(scan) => scan,
        // `CodeEnd::Text` never closes.
        Ok(_) => ShellContext::Unsafe.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeEnd {
    /// The whole template: only its end.
    Text,
    /// Command substitution `$( … )`: the matching `)`.
    Paren,
}

/// Where a word can start: `#` begins a comment there, `case` a keyword.
/// Only the shell's own separators count, not other Unicode whitespace.
fn is_word_boundary(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t' | '\n' | ';' | '|' | '&' | '(' | ')' | '<' | '>'
    )
}

/// Words after which another command (so possibly `case`) starts.
fn keeps_command_position(word: &str) -> bool {
    matches!(
        word,
        "then" | "do" | "else" | "elif" | "if" | "while" | "until" | "!" | "{" | "time" | "coproc"
    )
}

/// The simple command being scanned, as far as bash evaluates its arguments:
/// some builtins take a variable name, and a value of `a[$(id)]` there runs
/// however it was quoted (P1-4).
#[derive(Debug, Default)]
struct SimpleCommand {
    /// The command's own word; `None` until it is known.
    name: Option<String>,
    previous: String,
    current: String,
    /// Where the current word starts.
    start: usize,
}

impl SimpleCommand {
    /// A word starts at `index`; `plain` is its leading unquoted text.
    fn start_word(&mut self, chars: &[char], index: usize, plain: String) {
        self.previous = std::mem::replace(&mut self.current, plain);
        self.start = index;
        let word = self.current.as_str();
        // Another command starts here, whatever came before (`for x do`,
        // `function f {`).
        if matches!(word, "{" | "do" | "then" | "else" | "elif") {
            self.name = None;
            return;
        }
        let after = chars.get(index + word.chars().count());
        let descriptor = word.chars().all(|ch| ch.is_ascii_digit());
        if self.name.is_some()
            || follows_redirect(chars, index)
            || (descriptor && !word.is_empty() && matches!(after, Some('<' | '>')))
        {
            return;
        }
        if !is_assignment(word)
            && !word.starts_with('-')
            && !keeps_command_position(word)
            && !matches!(word, "command" | "builtin")
        {
            self.name = Some(unquoted_word(chars, index));
        }
    }

    fn is(&self, names: &[&str]) -> bool {
        self.name
            .as_deref()
            .is_some_and(|name| names.contains(&name))
    }

    /// Whether the rest of the command is arithmetic, or (`declare -n`) names.
    fn evaluates(&self) -> bool {
        self.is(&["let"])
            || self.is(&DECLARATIONS)
                && self.current.starts_with('-')
                && self.current.contains(['i', 'n'])
    }

    /// Whether a value at the end of `chars` would be (part of) a variable
    /// name. `starts_word`: it is a word of its own there.
    fn takes_name(&self, chars: &[char], starts_word: bool) -> bool {
        let start = if starts_word { chars.len() } else { self.start };
        if follows_redirect(chars, start) {
            return false;
        }
        let before = if starts_word {
            &self.current
        } else {
            &self.previous
        };
        let word: String = chars[start..].iter().collect();
        if self.is(&DECLARATIONS) || self.is(&["unset"]) {
            // `a[1` may have a `=` of its own.
            return word
                .split_once('=')
                .is_none_or(|(name, _)| name.contains('[') && !name.contains(']'));
        }
        if self.is(&["read"]) {
            // The operand of an option (`read -rp "text"`) is not a name.
            let operand = matches!(read_option_operand(before), Some(""))
                || !starts_word && read_option_operand(&self.current).is_some();
            return !operand;
        }
        let option = if self.is(&["printf", "test", "["]) {
            "-v"
        } else if self.is(&["wait"]) {
            "-p"
        } else {
            return false;
        };
        before.as_str() == option || word.starts_with(option)
    }
}

/// `name=…`, `name+=…` or `name[…]=…`, which may come before the command.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        let name = name.split('[').next().unwrap_or_default();
        !name.is_empty()
            && name
                .chars()
                .all(|ch| matches!(ch, '_' | '+') || ch.is_ascii_alphanumeric())
    })
}

/// The word at `index` as the shell reads it (`\\let`, `'let'`), as far as it
/// has no expansions.
fn unquoted_word(chars: &[char], index: usize) -> String {
    chars[index..]
        .iter()
        .take_while(|ch| !is_word_boundary(**ch) && !matches!(ch, '`' | '$'))
        .filter(|ch| !matches!(ch, '\\' | '\'' | '"'))
        .collect()
}

/// What follows the first option of `read` in `word` that takes an operand
/// other than a name: `-rp` gives `""` (the next word), `-ptext` gives `text`.
fn read_option_operand(word: &str) -> Option<&str> {
    let options = word.strip_prefix('-')?;
    let at = options.find(['a', 'd', 'i', 'n', 'N', 'p', 't', 'u'])?;
    (!options[at..].starts_with('a')).then(|| &options[at + 1..])
}

/// Builtins whose arguments are `name` or `name=value`.
const DECLARATIONS: [&str; 5] = ["declare", "typeset", "local", "export", "readonly"];

/// Whether the word at `index` is the target of a redirection, not a command.
fn follows_redirect(chars: &[char], index: usize) -> bool {
    let blanks = chars[..index]
        .iter()
        .rev()
        .take_while(|ch| matches!(ch, ' ' | '\t'))
        .count();
    let end = index - blanks;
    // `>&2`, and `>|`, which writes over a file whatever `noclobber` says.
    let operator_end = end - usize::from(end > 0 && matches!(chars[end - 1], '&' | '|'));
    ends_in_redirect(chars, end) || ends_in_redirect(chars, operator_end)
}

/// Whether the text before `end` ends in a `<` or `>` that is not escaped.
fn ends_in_redirect(chars: &[char], end: usize) -> bool {
    let Some(at) = end.checked_sub(1) else {
        return false;
    };
    let escapes = chars[..at].iter().rev().take_while(|ch| **ch == '\\');
    matches!(chars[at], '<' | '>') && escapes.count() % 2 == 0
}

/// Commands with fresh quoting rules, from `index`. `body_pending`: a
/// here-document was announced outside this construct and its body starts
/// at a newline the shells do not agree on when it comes from in here.
fn scan_code(chars: &[char], mut index: usize, end: CodeEnd, body_pending: bool) -> Scanned {
    let mut pending: Vec<OpenHeredoc> = Vec::new();
    // Whether the next character starts a word, and a command. Tracked rather
    // than read from the previous character: a line continuation or a closed
    // `$( … )` before `#` leaves it in the middle of a word.
    let mut at_word_start = true;
    let mut at_command = true;
    let mut depth = 0usize;
    // `name=( … )`: the depth its elements are at.
    let mut array_depth = None;
    // The depth of an open `[[` and of an open extglob `@(`: `#` can be part
    // of a pattern there, where a word would start elsewhere (P1-3).
    let mut test_depth = None;
    let mut glob_depth = None;
    // A word that lets a keyword follow later on, as in `function f case …`.
    let mut keyword_may_follow = false;
    let mut command = SimpleCommand::default();

    while let Some(&ch) = chars.get(index) {
        let next = chars.get(index + 1).copied();
        let waiting = body_pending || !pending.is_empty();
        let started_word = at_word_start;
        at_word_start = is_word_boundary(ch);
        if started_word && !at_word_start && !(ch == '\\' && next == Some('\n')) {
            command.start_word(chars, index, plain_word(chars, index));
            if command.evaluates() {
                return Err(ShellContext::Arithmetic.into());
            }
        }
        match ch {
            '\\' if next == Some('\n') => {
                if continuation_joins(chars, index) {
                    return Err(ShellContext::Unsafe.into());
                }
                at_word_start = started_word;
                index += 2;
            }
            '\\' => {
                at_command = false;
                index += 2;
            }
            '\'' => {
                at_command = false;
                index = scan_single(chars, index + 1).map_err(|scan| {
                    let name = command.takes_name(chars, false);
                    if name {
                        ShellContext::Arithmetic.into()
                    } else {
                        scan
                    }
                })?;
            }
            '"' => {
                at_command = false;
                index = scan_double(chars, index + 1, waiting).map_err(|scan| {
                    let name = command.takes_name(chars, false);
                    if name {
                        ShellContext::Arithmetic.into()
                    } else {
                        scan
                    }
                })?;
            }
            '`' => {
                at_command = false;
                index = scan_backtick(chars, index + 1)?;
            }
            '$' => {
                at_command = false;
                // The command in `$( … )` has arguments of its own, but `read`
                // takes nothing but names from it.
                let name = (next == Some('{') || command.is(&["read"]))
                    && command.takes_name(chars, false);
                index = scan_dollar(chars, index, waiting).map_err(|scan| {
                    if name {
                        ShellContext::Arithmetic.into()
                    } else {
                        scan
                    }
                })?;
            }
            '#' if started_word && (test_depth.is_some() || glob_depth.is_some()) => {
                return Err(ShellContext::Unsafe.into());
            }
            '#' if started_word => {
                // The newline is left for the arm below: it may start a body.
                index = chars[index..]
                    .iter()
                    .position(|ch| *ch == '\n')
                    .map(|line_end| index + line_end)
                    .ok_or(ShellContext::Comment)?;
                at_word_start = true;
            }
            '\n' => {
                at_command = true;
                keyword_may_follow = false;
                command = SimpleCommand::default();
                index += 1;
                if body_pending {
                    return Err(ShellContext::Unsafe.into());
                }
                for heredoc in pending.drain(..) {
                    index = scan_heredoc_body(chars, index, heredoc)?;
                }
            }
            // An error in an array makes bash resume at the next line, even one
            // inside our quotes; its `[index]=` is arithmetic.
            '(' | ';' | '&' | '|' | '<' | '>' if array_depth.is_some() => {
                return Err(ShellContext::Unsafe.into());
            }
            '[' if array_depth.is_some() && started_word => {
                return Err(ShellContext::Unsafe.into());
            }
            '<' if next == Some('<') && chars.get(index + 2) == Some(&'<') => {
                at_command = false;
                index += 3;
            }
            '<' if next == Some('<') => {
                at_command = false;
                let strip_tabs = chars.get(index + 2) == Some(&'-');
                let start = index + 2 + usize::from(strip_tabs);
                let (delimiter, quoted, after) = scan_heredoc_delimiter(chars, start)?;
                pending.push(OpenHeredoc {
                    delimiter,
                    quoted,
                    strip_tabs,
                });
                index = after;
            }
            // Also right after a keyword: `for((`, `if((`. `x=((` is an array.
            '(' if next == Some('(') && (index == 0 || chars[index - 1] != '=') => {
                at_command = true;
                command = SimpleCommand::default();
                at_word_start = true;
                index = scan_arithmetic(chars, index + 2, waiting)?;
            }
            '(' => {
                at_command = true;
                depth += 1;
                match index.checked_sub(1).map(|before| chars[before]) {
                    Some('=') => array_depth = Some(depth),
                    Some('?' | '*' | '+' | '@' | '!') => {
                        glob_depth = glob_depth.or(Some(depth));
                    }
                    _ => {}
                }
                command = SimpleCommand::default();
                index += 1;
            }
            ')' if end == CodeEnd::Paren && depth == 0 => {
                // A body announced here but never started: shells differ.
                if !pending.is_empty() {
                    return Err(ShellContext::Unsafe.into());
                }
                return Ok(index + 1);
            }
            ')' => {
                at_command = true;
                if array_depth == Some(depth) {
                    array_depth = None;
                }
                if glob_depth == Some(depth) {
                    glob_depth = None;
                }
                depth = depth.saturating_sub(1);
                command = SimpleCommand::default();
                index += 1;
            }
            ';' | '|' | '&' => {
                // The `&` of `2>&1` does not end the command.
                let redirect = ch == '&' && ends_in_redirect(chars, index);
                if !redirect {
                    keyword_may_follow = false;
                    command = SimpleCommand::default();
                }
                at_command = true;
                index += 1;
            }
            ' ' | '\t' | '<' | '>' => index += 1,
            // bash takes some other whitespace for a blank, others do not.
            _ if ch.is_whitespace() || ch.is_control() => {
                return Err(ShellContext::Unsafe.into());
            }
            _ if started_word => {
                let word = plain_word(chars, index);
                if let Some(name) = subscripted_name(&word) {
                    at_command = false;
                    index = scan_subscript(chars, index + name + 1, waiting)?;
                    continue;
                }
                match word.as_str() {
                    "[[" => test_depth = test_depth.or(Some(depth)),
                    // Deeper, `]]` is part of a regular expression.
                    "]]" if test_depth == Some(depth) => test_depth = None,
                    "function" | "for" | "select" | "coproc" | "time" if at_command => {
                        keyword_may_follow = true;
                    }
                    // The `)` of a `case` pattern does not close `$( … )`.
                    "case" if (at_command || keyword_may_follow) && end == CodeEnd::Paren => {
                        return Err(ShellContext::Unsafe.into());
                    }
                    _ => {}
                }
                at_command = at_command && keeps_command_position(&word);
                index += word.chars().count();
            }
            _ => index += 1,
        }
    }
    if command.takes_name(chars, at_word_start) {
        return Err(ShellContext::Arithmetic.into());
    }
    Err(ShellContext::Unquoted.into())
}

/// The leading part of the word at `index` that has no quotes or expansions.
fn plain_word(chars: &[char], index: usize) -> String {
    chars[index..]
        .iter()
        .take_while(|ch| !is_word_boundary(**ch) && !matches!(ch, '\\' | '\'' | '"' | '`' | '$'))
        .collect()
}

/// Whether the line continuation at `index` glues its neighbours into one
/// token (`<\` + `<EOF`), which this scan would see as two.
fn continuation_joins(chars: &[char], index: usize) -> bool {
    let blank = |ch: char| matches!(ch, ' ' | '\t' | '\n');
    let before = index.checked_sub(1).map(|index| chars[index]);
    let Some(before) = before.filter(|ch| !blank(*ch)) else {
        // Two in a row: what is before the first one is out of sight.
        return index >= 2 && chars[index - 1] == '\n' && chars[index - 2] == '\\';
    };
    match chars.get(index + 2) {
        Some(after) if blank(*after) => false,
        // `&&` and `|` at the end of a line, the next command on the next.
        Some(after) => !(matches!(before, ';' | '&' | '|') && after.is_alphanumeric()),
        None => true,
    }
}

/// The length of `name` when `word` starts with `name[`.
fn subscripted_name(word: &str) -> Option<usize> {
    let name = word.split('[').next()?;
    let identifier = name.starts_with(|ch: char| ch == '_' || ch.is_ascii_alphabetic())
        && name
            .chars()
            .all(|ch| ch == '_' || ch.is_ascii_alphanumeric());
    (identifier && word.len() > name.len()).then_some(name.len())
}

/// The rest of an array subscript, `name[ … ]`. bash evaluates it as arithmetic
/// and reads it as one word, blanks and operators included; other shells end
/// the word there, so past an operator the two no longer agree.
fn scan_subscript(chars: &[char], mut index: usize, body_pending: bool) -> Scanned {
    let open = |_: ShellScan| ShellScan::from(ShellContext::Arithmetic);
    let mut depth = 1;
    while let Some(&ch) = chars.get(index) {
        match ch {
            '\'' => index = scan_single(chars, index + 1).map_err(open)?,
            '"' => index = scan_double(chars, index + 1, body_pending).map_err(open)?,
            '`' => index = scan_backtick(chars, index + 1).map_err(open)?,
            '$' => index = scan_dollar(chars, index, body_pending).map_err(open)?,
            '\\' | '\n' | ';' | '|' | '&' | '(' | ')' | '<' | '>' | '#' => {
                return Err(ShellContext::Unsafe.into());
            }
            '[' => {
                depth += 1;
                index += 1;
            }
            ']' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return Ok(index);
                }
            }
            _ => index += 1,
        }
    }
    Err(ShellContext::Arithmetic.into())
}

/// The rest of `'…'`.
fn scan_single(chars: &[char], start: usize) -> Scanned {
    chars
        .get(start..)
        .and_then(|rest| rest.iter().position(|ch| *ch == '\''))
        .map(|end| start + end + 1)
        .ok_or_else(|| ShellContext::Single.into())
}

/// The rest of `"…"`. Command substitution and backticks are live inside and
/// re-lex their contents with fresh quoting rules.
fn scan_double(chars: &[char], mut index: usize, body_pending: bool) -> Scanned {
    while let Some(&ch) = chars.get(index) {
        match ch {
            '\\' => index += 2,
            '"' => return Ok(index + 1),
            '`' => index = scan_backtick(chars, index + 1)?,
            '$' => index = scan_dollar_in_quotes(chars, index, body_pending)?,
            _ => index += 1,
        }
    }
    Err(ShellContext::Double.into())
}

/// The rest of a backtick run: up to the next backtick that is not escaped,
/// whatever quotes are in between.
fn scan_backtick(chars: &[char], mut index: usize) -> Scanned {
    while let Some(&ch) = chars.get(index) {
        match ch {
            '\\' => index += 2,
            '`' => return Ok(index + 1),
            _ => index += 1,
        }
    }
    Err(ShellContext::Backtick.into())
}

/// An unquoted `$` at `index` and what it introduces.
fn scan_dollar(chars: &[char], index: usize, body_pending: bool) -> Scanned {
    match chars.get(index + 1) {
        // `$'…'`: backslash escapes in bash, a plain `'…'` elsewhere. Both end
        // at the same quote unless it is escaped (`\'`).
        Some('\'') => {
            let end = scan_single(chars, index + 2).map_err(|_| ShellContext::Unsafe)?;
            let escapes = chars[..end - 1].iter().rev().take_while(|ch| **ch == '\\');
            if escapes.count() % 2 == 1 {
                return Err(ShellContext::Unsafe.into());
            }
            Ok(end)
        }
        Some('{') => scan_braces(chars, index + 2, body_pending),
        _ => scan_dollar_in_quotes(chars, index, body_pending),
    }
}

/// A `$` at `index` inside double quotes or a here-document body.
fn scan_dollar_in_quotes(chars: &[char], index: usize, body_pending: bool) -> Scanned {
    match (chars.get(index + 1), chars.get(index + 2)) {
        // A line continuation inside `$(`, `$((` or `${`.
        (Some('\\'), Some('\n')) => Err(ShellContext::Unsafe.into()),
        (Some('('), Some('\\')) if chars.get(index + 3) == Some(&'\n') => {
            Err(ShellContext::Unsafe.into())
        }
        (Some('('), Some('(')) => scan_arithmetic(chars, index + 3, body_pending),
        (Some('('), _) => scan_code(chars, index + 2, CodeEnd::Paren, body_pending),
        (Some('{'), _) => scan_quoted_braces(chars, index + 2),
        // bash's old spelling of `$(( … ))`, plain text elsewhere.
        (Some('['), _) => Err(ShellContext::Unsafe.into()),
        // `$$` is complete: the second one introduces nothing.
        (Some('$'), _) => Ok(index + 2),
        _ => Ok(index + 1),
    }
}

/// The rest of `$(( … ))`, or of `((`, by its parentheses. `$((` may also be a
/// command substitution that starts with a subshell; the same parenthesis
/// closes it, so the end is right for both readings.
///
/// Nothing inside takes a value, not even in a nested `$( … )`: bash evaluates
/// what the operands expand to, so a value of `a[$(id)]` runs however it was
/// quoted.
fn scan_arithmetic(chars: &[char], mut index: usize, body_pending: bool) -> Scanned {
    let open = |_: ShellScan| ShellScan::from(ShellContext::Arithmetic);
    let mut depth = 2;
    while let Some(&ch) = chars.get(index) {
        match ch {
            '\\' if chars.get(index + 1) == Some(&'\n') => {
                return Err(ShellContext::Unsafe.into());
            }
            '\\' => index += 2,
            '(' => {
                depth += 1;
                index += 1;
            }
            ')' => {
                depth -= 1;
                index += 1;
                if depth == 0 {
                    return Ok(index);
                }
            }
            '"' => {
                let end = scan_double(chars, index + 1, body_pending).map_err(open)?;
                // A plain character to dash and busybox: they count these.
                if chars[index..end].iter().any(|ch| matches!(ch, '(' | ')')) {
                    return Err(ShellContext::Unsafe.into());
                }
                index = end;
            }
            '`' => index = scan_backtick(chars, index + 1).map_err(open)?,
            '$' => index = scan_dollar(chars, index, body_pending).map_err(open)?,
            // The two readings differ from here: a quote or a comment only
            // counts in one of them, and a newline may start a body.
            '\'' | '\n' => return Err(ShellContext::Unsafe.into()),
            '#' if chars[..index]
                .last()
                .is_none_or(|before| is_word_boundary(*before)) =>
            {
                return Err(ShellContext::Unsafe.into());
            }
            _ => index += 1,
        }
    }
    Err(ShellContext::Arithmetic.into())
}

/// The rest of an unquoted `${ … }`, whose quotes work as usual.
fn scan_braces(chars: &[char], start: usize, body_pending: bool) -> Scanned {
    if !starts_parameter(chars, start) {
        return Err(ShellContext::Unsafe.into());
    }
    let takes_value = has_word_operator(&chars[start.min(chars.len())..]);
    let open = |scan: ShellScan| {
        if takes_value {
            scan
        } else {
            ShellContext::Unsafe.into()
        }
    };
    let mut index = start;
    while let Some(&ch) = chars.get(index) {
        match ch {
            '\\' if chars.get(index + 1) == Some(&'\n') => {
                return Err(ShellContext::Unsafe.into());
            }
            '\\' => index += 2,
            '}' => return Ok(index + 1),
            '\'' => index = scan_single(chars, index + 1).map_err(open)?,
            '"' => index = scan_double(chars, index + 1, body_pending).map_err(open)?,
            '`' => index = scan_backtick(chars, index + 1).map_err(open)?,
            '$' => index = scan_dollar(chars, index, body_pending).map_err(open)?,
            '\n' if body_pending => return Err(ShellContext::Unsafe.into()),
            _ => index += 1,
        }
    }
    Err(open(ShellContext::Unquoted.into()))
}

/// Whether `${` starts an expansion. bash 5.3 runs `${ cmd; }` and `${|cmd; }`,
/// which end at another `}` than an expansion would.
fn starts_parameter(chars: &[char], start: usize) -> bool {
    chars
        .get(start)
        .is_none_or(|ch| !ch.is_whitespace() && !matches!(ch, '|' | '(' | '\\'))
}

/// Whether `${` is followed by a plain name and an operator that takes a word
/// (`:-`, `-`, `:=`, `=`, `:?`, `?`, `:+`, `+`). Elsewhere (a subscript, an
/// offset) bash evaluates the text as arithmetic.
fn has_word_operator(chars: &[char]) -> bool {
    let name = chars
        .iter()
        .take_while(|ch| **ch == '_' || ch.is_ascii_alphanumeric())
        .count();
    let rest = &chars[name..];
    let rest = rest.strip_prefix(&[':']).unwrap_or(rest);
    name > 0 && matches!(rest.first(), Some('-' | '=' | '?' | '+'))
}

/// The rest of a `${ … }` inside double quotes or a here-document body. Shells
/// disagree on what quotes mean in it, so no value goes in, and the text is
/// followed past it only where they agree.
fn scan_quoted_braces(chars: &[char], mut index: usize) -> Scanned {
    let unsafe_here = |_: ShellScan| ShellScan::from(ShellContext::Unsafe);
    if !starts_parameter(chars, index) {
        return Err(ShellContext::Unsafe.into());
    }
    while let Some(&ch) = chars.get(index) {
        match ch {
            '\\' if chars.get(index + 1) == Some(&'\n') => {
                return Err(ShellContext::Unsafe.into());
            }
            '\\' => index += 2,
            '}' => return Ok(index + 1),
            // A closed pair around plain text or `$name` ends at the same
            // place whether or not the shell takes it for quotes.
            '\'' | '"' => {
                let rest = &chars[index + 1..];
                let length = rest
                    .iter()
                    .position(|other| *other == ch)
                    .ok_or(ShellContext::Unsafe)?;
                let plain = rest[..length].iter().enumerate().all(|(at, inner)| {
                    let expands = matches!(rest.get(at + 1), Some('(' | '{' | '[' | '\'' | '"'));
                    !matches!(inner, '\'' | '"' | '\\' | '`' | '{' | '}' | '\n')
                        && !(*inner == '$' && expands)
                });
                if !plain {
                    return Err(ShellContext::Unsafe.into());
                }
                index += length + 2;
            }
            '\n' => return Err(ShellContext::Unsafe.into()),
            '`' => index = scan_backtick(chars, index + 1).map_err(unsafe_here)?,
            '$' => index = scan_dollar_in_quotes(chars, index, true).map_err(unsafe_here)?,
            _ => index += 1,
        }
    }
    Err(ShellContext::Unsafe.into())
}

/// The delimiter word after `<<`: any mix of plain, quoted and escaped parts
/// (`E'O'F`, `\EOF`). Quoting any part of it makes the body literal.
fn scan_heredoc_delimiter(
    chars: &[char],
    start: usize,
) -> Result<(String, bool, usize), ShellScan> {
    let unsafe_here = || ShellScan::from(ShellContext::Unsafe);
    let mut index = start;
    while matches!(chars.get(index), Some(' ' | '\t')) {
        index += 1;
    }
    let word_start = index;
    let mut delimiter = String::new();
    let mut quoted = false;
    // A word that touches the end of the text would go on with the value.
    while let Some(&ch) = chars.get(index) {
        match ch {
            '\\' => {
                quoted = true;
                match chars.get(index + 1) {
                    Some(escaped) if *escaped != '\n' => delimiter.push(*escaped),
                    _ => return Err(unsafe_here()),
                }
                index += 2;
            }
            '\'' | '"' => {
                quoted = true;
                let rest = &chars[index + 1..];
                let length = rest
                    .iter()
                    .position(|other| *other == ch)
                    .ok_or_else(unsafe_here)?;
                let part = &rest[..length];
                // Expansions and escapes in `"…"`, or a line break in either:
                // not worth following for a delimiter.
                if part.iter().any(|ch| matches!(ch, '\\' | '$' | '`' | '\n')) {
                    return Err(unsafe_here());
                }
                delimiter.extend(part);
                index += length + 2;
            }
            '$' | '`' => return Err(unsafe_here()),
            _ if is_word_boundary(ch) => {
                if index == word_start {
                    return Err(unsafe_here());
                }
                return Ok((delimiter, quoted, index));
            }
            _ => {
                delimiter.push(ch);
                index += 1;
            }
        }
    }
    Err(unsafe_here())
}

/// The body of `heredoc` from `start`: the index just past its closing line.
fn scan_heredoc_body(chars: &[char], start: usize, heredoc: OpenHeredoc) -> Scanned {
    let mut index = start;
    // An unquoted body joins a line that ends in a backslash with the next
    // one; whether that hides the delimiter depends on the shell.
    let mut joined: Option<String> = None;
    loop {
        let line_end = chars[index..]
            .iter()
            .position(|ch| *ch == '\n')
            .map(|offset| index + offset);
        let line: String = chars[index..line_end.unwrap_or(chars.len())]
            .iter()
            .collect();
        let stripped = heredoc.strip(&line);
        let closes = stripped == heredoc.delimiter;
        if joined.as_ref().is_some_and(|earlier| {
            closes || format!("{}{stripped}", heredoc.strip(earlier)) == heredoc.delimiter
        }) {
            return Err(ShellContext::Unsafe.into());
        }
        // bash also takes `EOF)` for the end inside `$( … )`.
        if !closes && heredoc.ended_by(&line) {
            return Err(ShellContext::Unsafe.into());
        }
        let Some(line_end) = line_end else {
            // The last line may still go on with the value, unless it is empty
            // text; `heredoc_can_hold` checks what it becomes.
            break;
        };
        if closes {
            return Ok(line_end + 1);
        }
        if !heredoc.quoted && trailing_backslash_run(&line) % 2 == 1 {
            joined
                .get_or_insert_default()
                .push_str(&line[..line.len() - 1]);
        } else {
            joined = None;
        }
        index = line_end + 1;
    }
    if !heredoc.quoted {
        // Expansions are live in the body: inside one, neither the body's
        // escaping nor ordinary quoting is enough on its own.
        let unsafe_here = |_: ShellScan| ShellScan::from(ShellContext::Unsafe);
        let mut index = start;
        while let Some(&ch) = chars.get(index) {
            match ch {
                '\\' => index += 2,
                '`' => index = scan_backtick(chars, index + 1).map_err(unsafe_here)?,
                '$' => index = scan_dollar_in_quotes(chars, index, true).map_err(unsafe_here)?,
                _ => index += 1,
            }
        }
    }
    Err(ShellScan {
        context: ShellContext::Unquoted,
        open_heredoc: Some(heredoc),
    })
}

impl OpenHeredoc {
    fn strip<'line>(&self, line: &'line str) -> &'line str {
        if self.strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line
        }
    }

    /// Whether a shell may take `line` for the closing one.
    fn ended_by(&self, line: &str) -> bool {
        self.strip(line)
            .strip_prefix(self.delimiter.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(')'))
    }
}

/// The here-document body `text` ends inside of, if any (P1.3b).
#[cfg(test)]
fn open_heredoc(text: &str) -> Option<OpenHeredoc> {
    scan_shell(text).open_heredoc
}

/// Escape `value` for a here-document body: a backslash escapes `\`, `$` and a
/// backtick there. Quotes are literal in a body, so they are left alone.
fn heredoc_escape(value: &str, quoted_delimiter: bool) -> String {
    if quoted_delimiter {
        // Nothing expands in such a body, so the value goes in as it is.
        return value.to_string();
    }

    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '$' | '`') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// Whether a value can be inserted into this body at all.
///
/// A value containing a line equal to the delimiter would end the here-document
/// and turn the rest of it into commands, and no escaping prevents that.
fn heredoc_can_hold(heredoc: &OpenHeredoc, value: &str) -> bool {
    !value.split('\n').any(|line| heredoc.ended_by(line))
}

/// The quoting context `text` ends in. Test-only: expansion uses [`scan_shell`]
/// directly so one scan answers both questions.
#[cfg(test)]
fn shell_context(text: &str) -> ShellContext {
    scan_shell(text).context
}

/// Escape `value` for the context it is about to be inserted into.
fn escape_for_context(value: &str, context: ShellContext) -> String {
    match context {
        ShellContext::Unquoted => shell_quote(value),
        ShellContext::Double => double_quote_escape(value),
        // Already inside an open single-quoted run: only an embedded apostrophe
        // needs the POSIX `'\''` dance. Wrapping the value in quotes here would
        // close the author's run early.
        ShellContext::Single => value.replace('\'', "'\\''"),
        // Never reached: `expand` emits the placeholder literally when it sits
        // inside one of these instead of substituting a value there.
        ShellContext::Comment
        | ShellContext::Backtick
        | ShellContext::Arithmetic
        | ShellContext::Unsafe => shell_quote(value),
    }
}

/// Escape a value for interpolation inside an open double-quoted string in a
/// POSIX shell: backslash-escape `\`, `"`, `$` and `` ` `` so the substituted
/// text is treated literally (no command substitution, no parameter expansion,
/// no premature end of the quoted string). Unlike [`shell_quote`] the value is
/// NOT wrapped in additional quotes — the author's own `"…"` remain in place.
fn double_quote_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Thin wrapper kept for the scanner regression tests.
#[cfg(test)]
fn is_inside_unclosed_double_quotes(text: &str) -> bool {
    shell_context(text) == ShellContext::Double
}

/// Resolve a placeholder to its value, or `None` if the name is unknown.
fn render_placeholder(placeholder: &str, context: &PlaceholderContext<'_>) -> Option<String> {
    let (name, argument) = placeholder
        .split_once(':')
        .map(|(name, argument)| (name.trim(), Some(argument.trim())))
        .unwrap_or((placeholder, None));

    let value = match name {
        "query" => context.query.clone(),
        "clipboard" => context.clipboard.clone(),
        "arg" => argument
            .and_then(|name| context.args.get(name))
            .cloned()
            .unwrap_or_default(),
        "pref" => argument
            .and_then(|name| context.preferences.get(name))
            .cloned()
            .unwrap_or_default(),
        "date" => format_local_time(context.now, argument.unwrap_or("%Y-%m-%d")),
        "time" => format_local_time(context.now, argument.unwrap_or("%H:%M:%S")),
        "datetime" | "timestamp" => {
            format_local_time(context.now, argument.unwrap_or("%Y-%m-%d %H:%M:%S"))
        }
        "calc" => argument
            .and_then(|expr| Calculator::new(expr).parse().ok())
            .map(format_number)
            .unwrap_or_default(),
        "uuid" => generate_simple_uuid(),
        _ => return None,
    };
    Some(value)
}

/// A random (version 4) UUID. It used to be built from the clock alone: the
/// last block was always zero and two `{{uuid}}` in one template could match.
fn generate_simple_uuid() -> String {
    let mut bytes = random_uuid_bytes();
    bytes[6] = (bytes[6] & 0x0F) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3F) | 0x80; // RFC 4122 variant
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// 16 bytes from the kernel's random source; the clock and a counter only if
/// that fails (it does not on Linux), so two calls still differ.
fn random_uuid_bytes() -> [u8; 16] {
    let mut bytes = [0u8; 16];
    let mut filled = 0;
    while filled < bytes.len() {
        match rustix::rand::getrandom(&mut bytes[filled..], rustix::rand::GetRandomFlags::empty()) {
            Ok(read) => filled += read,
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => {
                use std::sync::atomic::{AtomicU64, Ordering};
                static COUNTER: AtomicU64 = AtomicU64::new(0);
                let nanos = SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                bytes[..8].copy_from_slice(&(nanos as u64).to_le_bytes());
                bytes[8..].copy_from_slice(&COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
                break;
            }
        }
    }
    bytes
}

/// Whether a strftime template is invalid: chrono yields `Item::Error` for
/// a specifier it cannot parse, and formatting such a template panics (C4).
/// Shared with the extension linter and the snippet/command loaders so a bad
/// template is reported where it is written instead of where it kills search.
pub(crate) fn invalid_date_format(format: &str) -> bool {
    chrono::format::StrftimeItems::new(format)
        .any(|item| matches!(item, chrono::format::Item::Error))
}

/// Every `{{date:…}}`, `{{time:…}}`, `{{datetime:…}}` or
/// `{{timestamp:…}}` in `template` whose argument cannot be formatted.
pub(crate) fn invalid_date_formats_in(template: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let (placeholder, tail) = after.split_at(end);
        let (name, argument) = placeholder
            .split_once(':')
            .map(|(name, argument)| (name.trim(), argument.trim()))
            .unwrap_or((placeholder.trim(), ""));
        let default = match name {
            "date" => "%Y-%m-%d",
            "time" => "%H:%M:%S",
            "datetime" | "timestamp" => "%Y-%m-%d %H:%M:%S",
            _ => "",
        };
        let format = if argument.is_empty() {
            default
        } else {
            argument
        };
        if !format.is_empty() && invalid_date_format(format) && !bad.iter().any(|b| b == format) {
            bad.push(format.to_string());
        }
        rest = &tail[2..];
    }
    bad
}

pub(crate) fn format_local_time(time: SystemTime, format: &str) -> String {
    if invalid_date_format(format) {
        // Never panic on a user-written template: show it literally instead.
        return format.to_string();
    }
    DateTime::<Local>::from(time).format(format).to_string()
}

#[cfg(test)]
#[path = "placeholders_tests.rs"]
mod tests;

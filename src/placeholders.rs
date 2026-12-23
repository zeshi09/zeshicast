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

    while let Some(&ch) = chars.get(index) {
        let next = chars.get(index + 1).copied();
        let waiting = body_pending || !pending.is_empty();
        let started_word = at_word_start;
        at_word_start = is_word_boundary(ch);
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
                index = scan_single(chars, index + 1)?;
            }
            '"' => {
                at_command = false;
                index = scan_double(chars, index + 1, waiting)?;
            }
            '`' => {
                at_command = false;
                index = scan_backtick(chars, index + 1)?;
            }
            '$' => {
                at_command = false;
                index = scan_dollar(chars, index, waiting)?;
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
            '(' if next == Some('(') && started_word => {
                at_command = true;
                at_word_start = true;
                index = scan_arithmetic(chars, index + 2, waiting)?;
            }
            '(' => {
                at_command = true;
                depth += 1;
                if index > 0 && chars[index - 1] == '=' {
                    array_depth = Some(depth);
                }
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
                depth = depth.saturating_sub(1);
                index += 1;
            }
            ';' | '|' | '&' => {
                at_command = true;
                index += 1;
            }
            ' ' | '\t' | '<' | '>' => index += 1,
            // bash takes some other whitespace for a blank, others do not.
            _ if ch.is_whitespace() || ch.is_control() => {
                return Err(ShellContext::Unsafe.into());
            }
            _ if started_word => {
                let word: String = chars[index..]
                    .iter()
                    .take_while(|ch| {
                        !is_word_boundary(**ch) && !matches!(ch, '\\' | '\'' | '"' | '`' | '$')
                    })
                    .collect();
                if let Some(name) = subscripted_name(&word) {
                    at_command = false;
                    index = scan_subscript(chars, index + name + 1, waiting)?;
                    continue;
                }
                // `let` evaluates its arguments as arithmetic.
                if word == "let" && at_command {
                    return Err(ShellContext::Arithmetic.into());
                }
                // The `)` of a `case` pattern does not close `$( … )`.
                if word == "case" && at_command && end == CodeEnd::Paren {
                    return Err(ShellContext::Unsafe.into());
                }
                at_command = at_command && keeps_command_position(&word);
                index += word.chars().count();
            }
            _ => index += 1,
        }
    }
    Err(ShellContext::Unquoted.into())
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
mod tests {
    use super::*;

    #[test]
    fn an_invalid_date_format_does_not_panic() {
        let context = PlaceholderContext::new("", None);
        let expanded = expand_placeholders("{{date:%d.%m %H:%i}}", &context);
        assert_eq!(expanded, "%d.%m %H:%i");
        // The shell path wraps the literal in quotes so it stays one argument.
        let expanded = expand_placeholders_shell("echo {{time:%i}}", &context);
        assert_eq!(expanded, "echo '%i'");
        assert!(invalid_date_format("%d.%m %H:%i"));
        assert!(!invalid_date_format("%d.%m %H:%M"));
        assert_eq!(invalid_date_formats_in("{{date:%H:%i}}"), ["%H:%i"]);
        assert!(invalid_date_formats_in("{{date:%Y-%m-%d}}").is_empty());
    }

    #[test]
    fn test_redundant_single_quotes_in_shell_placeholders() {
        let context = PlaceholderContext::new("foo bar", None);
        let result = expand_placeholders_shell("echo '{{query}}'", &context);
        assert_eq!(result, "echo 'foo bar'");
    }

    #[test]
    fn single_quote_wrapper_still_collapses() {
        let context = PlaceholderContext::new("foo bar", None);
        let result = expand_placeholders_shell("echo '{{query}}'", &context);
        assert_eq!(result, "echo 'foo bar'");
    }

    /// B-2: a placeholder inside an *already open* single-quoted run must be
    /// inserted literally (only an apostrophe is escaped), so command
    /// substitution in the value never reaches the shell.
    #[test]
    fn placeholder_inside_open_single_quote_run_is_literal() {
        let ctx = PlaceholderContext::new("", Some(&"$(touch /tmp/z)".to_string()));
        assert_eq!(
            expand_placeholders_shell("xdotool type 'clip: {{clipboard}}'", &ctx),
            "xdotool type 'clip: $(touch /tmp/z)'"
        );
    }

    /// The author's closing quote must survive: the value is inserted into the
    /// open run instead of consuming the template's tail.
    #[test]
    fn apostrophe_value_in_single_quote_run_round_trips() {
        let ctx = PlaceholderContext::new("", Some(&"it's".to_string()));
        let expanded = expand_placeholders_shell("printf '%s' '{{clipboard}}'", &ctx);
        assert_eq!(expanded, "printf '%s' 'it'\\''s'");
    }

    #[test]
    fn shell_context_scanner_reports_all_three_states() {
        assert_eq!(shell_context("echo "), ShellContext::Unquoted);
        assert_eq!(shell_context("echo \"closed\" "), ShellContext::Unquoted);
        assert_eq!(shell_context("echo 'open"), ShellContext::Single);
        assert_eq!(shell_context("echo 'it\"s open"), ShellContext::Single);
        assert_eq!(shell_context("echo \"open"), ShellContext::Double);
        assert_eq!(shell_context("echo \"it's open"), ShellContext::Double);
        assert_eq!(shell_context("echo ok # note "), ShellContext::Comment);
        assert_eq!(
            shell_context("echo ok # note\necho "),
            ShellContext::Unquoted
        );
        // `#` is only a comment at the start of a word.
        assert_eq!(shell_context("echo a#b "), ShellContext::Unquoted);
        assert_eq!(
            shell_context("echo \"#not a comment\" "),
            ShellContext::Unquoted
        );
    }

    /// R1.6 (C2, T#6): a placeholder inside command substitution is in a fresh
    /// quoting context. An inner double-quoted segment used to be read as the
    /// outer one, leaving the value unquoted inside `$( … )`.
    #[test]
    fn placeholders_inside_command_substitution_stay_quoted() {
        let marker = std::env::temp_dir().join(format!(
            "zeshicast-substitution-{}-{}",
            std::process::id(),
            1
        ));
        let _ = std::fs::remove_file(&marker);
        let evil = format!("1; touch {}", marker.display());
        let ctx = PlaceholderContext::new("", Some(&evil));

        let quoted_in_subshell =
            expand_placeholders_shell("printf '%s' \"$(echo {{clipboard}})\"", &ctx);
        let quoted_in_inner_single =
            expand_placeholders_shell("printf '%s' \"$(echo '{{clipboard}}')\"", &ctx);
        let arithmetic_subshell =
            expand_placeholders_shell("printf '%s' \"$(date -d {{clipboard}} 2>/dev/null)\"", &ctx);

        for expanded in [
            &quoted_in_subshell,
            &quoted_in_inner_single,
            &arithmetic_subshell,
        ] {
            let _ = std::process::Command::new("sh")
                .arg("-c")
                .arg(expanded)
                .output()
                .expect("sh is available");
        }
        assert!(
            !marker.exists(),
            "value escaped command substitution: {quoted_in_subshell:?} / {quoted_in_inner_single:?}"
        );
    }

    /// R1.6: backticks re-lex their contents in an inner shell, so quoting
    /// cannot be computed reliably; the placeholder is emitted literally.
    #[test]
    fn placeholders_inside_backticks_are_not_substituted() {
        let marker =
            std::env::temp_dir().join(format!("zeshicast-backtick-{}-{}", std::process::id(), 1));
        let _ = std::fs::remove_file(&marker);
        let evil = format!("; touch {}", marker.display());
        let ctx = PlaceholderContext::new("", Some(&evil));

        let expanded = expand_placeholders_shell("printf '%s' \"`basename {{clipboard}}`\"", &ctx);
        assert_eq!(expanded, "printf '%s' \"`basename {{clipboard}}`\"");
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(&expanded)
            .output()
            .expect("sh is available");
        assert!(!marker.exists(), "value reached the shell: {expanded:?}");
        let _ = output;
    }

    /// R1.6: `<<` inside double quotes or `$(( … ))` is not a here-document
    /// operator, and a value there cannot end a body it never started.
    #[test]
    fn shift_is_not_a_heredoc_inside_quotes_or_arithmetic() {
        let ctx = PlaceholderContext::new(
            "",
            Some(&"x; touch /tmp/zeshicast-should-not-exist".to_string()),
        );
        let in_double = expand_placeholders_shell("printf '%s' \"a<<b {{clipboard}}\"", &ctx);
        // Inside double quotes the value is simply double-quote-escaped; it used
        // to be parsed as an open here-document body instead.
        assert_eq!(
            in_double,
            "printf '%s' \"a<<b x; touch /tmp/zeshicast-should-not-exist\""
        );
        assert!(!in_double.contains("\\x"), "{in_double:?}");

        let arithmetic = expand_placeholders_shell("echo $((1<<2)) {{clipboard}}", &ctx);
        assert!(
            arithmetic.starts_with("echo $((1<<2)) 'x; touch"),
            "{arithmetic:?}"
        );
    }

    /// A template that puts a placeholder inside a `#` comment cannot be made
    /// safe by escaping (a newline in the value ends the comment), so the
    /// placeholder is emitted literally and the value is never substituted.
    #[test]
    fn placeholder_inside_shell_comment_is_not_substituted() {
        let marker = std::env::temp_dir().join(format!("zeshicast-comment-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let ctx = PlaceholderContext::new("", Some(&format!("\ntouch {}\n#", marker.display())));

        let expanded = expand_placeholders_shell("echo ok # {{clipboard}}", &ctx);
        assert_eq!(expanded, "echo ok # {{clipboard}}");

        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(&expanded)
            .output()
            .expect("sh is available");
        assert!(!marker.exists(), "value escaped the comment: {expanded:?}");
    }

    /// An author-written backslash right before a placeholder must not eat the
    /// first byte of our escape sequence: otherwise `"C:\{{x}}"` becomes
    /// `"C:\\$(...)"` where `\\` is a literal backslash and `$(` is live
    /// command substitution again.
    #[test]
    fn shell_expansion_is_safe_after_a_dangling_author_backslash() {
        let marker =
            std::env::temp_dir().join(format!("zeshicast-backslash-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let payload = format!("$(touch {})", marker.display());
        let ctx = PlaceholderContext::new("", Some(&payload));

        let in_double_quotes =
            expand_placeholders_shell("printf '%s\\n' \"C:\\{{clipboard}}\"", &ctx);
        let unquoted = expand_placeholders_shell("printf '%s\\n' \\{{clipboard}}", &ctx);

        for expanded in [&in_double_quotes, &unquoted] {
            let _ = std::process::Command::new("sh")
                .arg("-c")
                .arg(expanded)
                .output()
                .expect("sh is available");
        }
        assert!(
            !marker.exists(),
            "author backslash escaped the value's quoting: {in_double_quotes:?} / {unquoted:?}"
        );
    }

    /// Round-trip guard for B-2: whatever the template context, the expanded
    /// text must reach `sh -c` as exactly one word equal to the original value
    /// — no command substitution, no extra words, no injection.
    #[test]
    fn shell_expansion_round_trips_evil_values_in_every_context() {
        let evil = [
            "$(touch /tmp/zeshicast-pwned)",
            "`touch /tmp/zeshicast-pwned`",
            "; rm -rf /",
            "it's",
            "\"quoted\"",
            "back\\slash",
            "line\nbreak",
            "a'b\"c$d`e\\f",
        ];
        let templates = [
            "printf '%s' {{clipboard}}",
            "printf '%s' '{{clipboard}}'",
            "printf '%s' \"{{clipboard}}\"",
        ];

        for value in evil {
            for template in templates {
                let ctx = PlaceholderContext::new("", Some(&value.to_string()));
                let expanded = expand_placeholders_shell(template, &ctx);
                let output = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(&expanded)
                    .output()
                    .expect("sh is available");
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout),
                    value,
                    "value {value:?} escaped into {expanded:?}"
                );
            }
        }
    }

    /// Template authors must not quote placeholders themselves, but if they
    /// wrap one in double quotes the value is interpolated inside that quoted
    /// string. There, single-quote escaping would be inert (the quotes become
    /// literal) while `$()`, backticks and `$VAR` would still be expanded by
    /// the shell. Instead, the value gets double-quote-safe escaping: `\`,
    /// `"`, `$` and `` ` `` are backslash-escaped and no extra quoting is
    /// added — the author's own `"…"` remain in place.
    #[test]
    fn test_double_quoted_placeholder_is_escaped_for_double_quote_context() {
        let context = PlaceholderContext::new("$(reboot)", None);
        let result = expand_placeholders_shell("echo \"{{query}}\"", &context);
        assert_eq!(result, "echo \"\\$(reboot)\"");
    }

    #[test]
    fn test_double_quoted_placeholder_escapes_all_specials() {
        let context = PlaceholderContext::new("a\"b$c`d\\e", None);
        let result = expand_placeholders_shell("cmd \"{{query}}\"", &context);
        assert_eq!(result, "cmd \"a\\\"b\\$c\\`d\\\\e\"");
    }

    /// Regression: placeholders without author-supplied quotes still get the
    /// regular single-quote wrapping.
    #[test]
    fn test_unquoted_placeholder_still_single_quoted() {
        let context = PlaceholderContext::new("$(reboot)", None);
        let result = expand_placeholders_shell("echo {{query}}", &context);
        assert_eq!(result, "echo '$(reboot)'");
    }

    /// Regression: explicit single-quote wrappers keep their collapsing
    /// behaviour.
    #[test]
    fn test_single_quoted_placeholder_with_specials_still_collapsed() {
        let context = PlaceholderContext::new("$(reboot)", None);
        let result = expand_placeholders_shell("echo '{{query}}'", &context);
        assert_eq!(result, "echo '$(reboot)'");
    }

    /// Regression (validator FINDING 1): a single quote in an already
    /// substituted value must NOT flip the scanner into single-quote state when
    /// the insertion point is inside double quotes (' is literal there). Before
    /// the fix, `notify-send "{{query}}" {{clipboard}}` with query=`it's` made
    /// the scanner lose track of the closing `"`, so {{clipboard}} was treated
    /// as double-quoted and inserted without single-quote wrapping, letting
    /// `hello; touch /tmp/pwned` execute under `sh -c`.
    #[test]
    fn test_apostrophe_in_double_quoted_value_does_not_poison_later_placeholders() {
        let context = PlaceholderContext::new("it's", Some(&"hello; touch /tmp/pwned".to_string()));
        let result = expand_placeholders_shell("notify-send \"{{query}}\" {{clipboard}}", &context);
        assert_eq!(result, "notify-send \"it's\" 'hello; touch /tmp/pwned'");
    }

    /// Regression (validator FINDING 2): a nested `'{{query}}'` wrapper inside
    /// unclosed double quotes must not collapse into single-quote wrapping —
    /// inside double quotes those single quotes are literal, so `'$(reboot)'
    /// would still execute. Instead, the raw value is double-quote-escaped and
    /// the author's single quotes remain around it as literal characters.
    #[test]
    fn test_nested_single_quote_wrapper_inside_double_quotes_uses_dq_escape() {
        let context = PlaceholderContext::new("$(reboot)", None);
        let result = expand_placeholders_shell("cmd \"'{{query}}'\"", &context);
        assert_eq!(result, "cmd \"'\\$(reboot)'\"");
    }

    /// Same contract for a later placeholder: the first value closes its double
    /// quote normally, then a nested single-quoted placeholder inside a fresh
    /// double-quoted segment stays escaped too.
    #[test]
    fn test_nested_wrapper_in_second_quoted_segment() {
        let context = PlaceholderContext::new("$(reboot)", None);
        let result = expand_placeholders_shell("cmd \"{{query}} x '{{query}}' y\"", &context);
        assert_eq!(result, "cmd \"\\$(reboot) x '\\$(reboot)' y\"");
    }

    /// Regression: an apostrophe inside a substituted value must be escaped
    /// via the POSIX `'\''` sequence so it cannot terminate the quoted token
    /// early and smuggle in extra shell commands (`sh -c` contract).
    #[test]
    fn test_apostrophe_in_value_uses_posix_quote_escape() {
        let context = PlaceholderContext::new("", Some(&"a'b".to_string()));
        let result = expand_placeholders_shell("echo {{clipboard}}", &context);
        assert_eq!(result, "echo 'a'\\''b'");
    }

    #[test]
    fn test_inside_unclosed_double_quotes_scanner() {
        assert!(is_inside_unclosed_double_quotes("echo \"foo"));
        assert!(!is_inside_unclosed_double_quotes("echo \"foo\" bar"));
        // Double quotes inside single-quoted segments are literal.
        assert!(!is_inside_unclosed_double_quotes("echo '\"' foo"));
        // Single quotes inside double-quoted segments are literal.
        assert!(is_inside_unclosed_double_quotes("echo \"it's me"));
        // Backslash escapes the next character, so it cannot flip state.
        assert!(is_inside_unclosed_double_quotes("echo \"a\\\" b"));
        // An escaped double quote (shell text `\"`) does not close the quote.
        assert!(!is_inside_unclosed_double_quotes("echo \\\" foo"));
        // Regression (FINDING 1): an apostrophe inside double quotes does not
        // open a single-quoted segment, so a following `"` really closes it.
        assert!(!is_inside_unclosed_double_quotes("notify-send \"it's\" "));
    }

    #[test]
    fn test_uuid_placeholder_expansion() {
        let context = PlaceholderContext::new("", None);
        let result = expand_placeholders("id={{uuid}}", &context);
        assert!(result.starts_with("id="));
        assert_eq!(result.len(), 3 + 36);
        assert_eq!(&result[11..12], "-");
        assert_eq!(&result[16..17], "-");
    }

    #[test]
    fn two_uuids_in_one_template_differ_and_are_version_4() {
        let context = PlaceholderContext::new("", None);
        let result = expand_placeholders("{{uuid}} {{uuid}}", &context);
        let (first, second) = result.split_once(' ').unwrap();
        assert_ne!(first, second);
        for uuid in [first, second] {
            assert_eq!(&uuid[14..15], "4", "{uuid}");
            assert!(matches!(&uuid[19..20], "8" | "9" | "a" | "b"), "{uuid}");
            assert_ne!(&uuid[24..], "000000000000", "{uuid}");
        }
    }

    #[test]
    fn a_placeholder_in_a_heredoc_body_is_escaped_for_that_body() {
        let ctx = PlaceholderContext::new("", Some(&"$(touch /tmp/pwned)".to_string()));
        let expanded = expand_placeholders_shell("cat <<EOF\n{{clipboard}}\nEOF\n", &ctx);

        assert_eq!(expanded, "cat <<EOF\n\\$(touch /tmp/pwned)\nEOF\n");
    }

    #[test]
    fn backslashes_dollars_and_backticks_are_escaped_in_a_body() {
        let ctx = PlaceholderContext::new("", Some(&"a\\b $HOME `id`".to_string()));
        let expanded = expand_placeholders_shell("cat <<-EOF\n\t{{clipboard}}\n\tEOF\n", &ctx);

        assert_eq!(expanded, "cat <<-EOF\n\ta\\\\b \\$HOME \\`id\\`\n\tEOF\n");
    }

    #[test]
    fn a_quoted_delimiter_keeps_the_body_literal() {
        let ctx = PlaceholderContext::new("", Some(&"$(touch /tmp/pwned)".to_string()));
        // `<<'EOF'`: nothing expands in such a body, so quoting the value would
        // change it.
        let expanded = expand_placeholders_shell("cat <<'EOF'\n{{clipboard}}\nEOF\n", &ctx);

        assert_eq!(expanded, "cat <<'EOF'\n$(touch /tmp/pwned)\nEOF\n");
    }

    #[test]
    fn a_value_that_would_end_the_body_is_not_substituted() {
        let ctx = PlaceholderContext::new("", Some(&"ok\nEOF\nrm -rf /".to_string()));
        let expanded = expand_placeholders_shell("cat <<EOF\n{{clipboard}}\nEOF\n", &ctx);

        assert_eq!(
            expanded, "cat <<EOF\n{{clipboard}}\nEOF\n",
            "a value that ends the here-document must not be inserted"
        );
    }

    #[test]
    fn a_value_that_completes_the_delimiter_with_its_line_is_not_substituted() {
        // Text before the placeholder ("E") or after it ("F") joins the value's
        // first or last line: the shell would see an "EOF" line and run "id".
        let ctx = PlaceholderContext::new("", Some(&"OF\nid".to_string()));
        let before = "cat <<EOF\nE{{clipboard}}\nEOF\n";
        assert_eq!(expand_placeholders_shell(before, &ctx), before);

        let ctx = PlaceholderContext::new("", Some(&"id\nEO".to_string()));
        let after = "cat <<EOF\n{{clipboard}}F\nEOF\n";
        assert_eq!(expand_placeholders_shell(after, &ctx), after);

        // A harmless value on the same line still goes in.
        let ctx = PlaceholderContext::new("", Some(&"x".to_string()));
        assert_eq!(
            expand_placeholders_shell(before, &ctx),
            "cat <<EOF\nEx\nEOF\n"
        );
    }

    #[test]
    fn a_split_delimiter_cannot_run_a_command() {
        let marker = std::env::temp_dir().join(format!("zeshicast-hd2-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let ctx = PlaceholderContext::new(
            "",
            Some(&format!("OF\ntouch {}\ncat <<EOF", marker.display())),
        );
        let expanded = expand_placeholders_shell("cat <<EOF\nE{{clipboard}}\nEOF\n", &ctx);

        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(&expanded)
            .output();
        assert!(!marker.exists(), "value executed: {expanded}");
    }

    #[test]
    fn a_placeholder_on_the_command_line_is_not_a_body() {
        let ctx = PlaceholderContext::new("", Some(&"$(x)".to_string()));
        let expanded = expand_placeholders_shell("cat <<EOF | tee {{clipboard}}", &ctx);

        assert_eq!(expanded, "cat <<EOF | tee '$(x)'");
    }

    #[test]
    fn two_heredocs_on_one_line_pair_with_their_bodies_in_order() {
        let ctx = PlaceholderContext::new("", Some(&"$(x)".to_string()));
        let expanded =
            expand_placeholders_shell("cat <<'A' <<B\n{{clipboard}}\nA\n{{clipboard}}\nB\n", &ctx);

        assert_eq!(expanded, "cat <<'A' <<B\n$(x)\nA\n\\$(x)\nB\n");
    }

    #[test]
    fn open_heredoc_reports_the_body_it_ends_inside() {
        assert!(open_heredoc("cat <<EOF\n").is_some(), "body is open");
        assert!(open_heredoc("cat <<EOF\nbody\nEOF\n").is_none(), "closed");
        assert!(
            open_heredoc("cat <<EOF").is_none(),
            "still on the command line"
        );
        // `<< b` really is a here-document with the delimiter `b`; an operator
        // with nothing after it is not.
        let spaced = open_heredoc("cat << b\n").expect("an unquoted delimiter");
        assert_eq!(spaced.delimiter, "b");
        assert!(!spaced.quoted);
        assert!(open_heredoc("echo a <<\n").is_none(), "no delimiter word");
        assert!(
            open_heredoc("echo '<<EOF'\n").is_none(),
            "quoted, not an operator"
        );

        let quoted = open_heredoc("cat <<'EOF'\n").expect("open body");
        assert!(quoted.quoted, "a quoted delimiter means a literal body");
        let plain = open_heredoc("cat <<EOF\n").expect("open body");
        assert!(!plain.quoted);
        assert_eq!(plain.delimiter, "EOF");

        let stripped = open_heredoc("cat <<-EOF\n").expect("open body");
        assert!(stripped.strip_tabs);
    }

    /// P1: an apostrophe inside a *closed* here-document body is literal and
    /// must not flip the scanner into single-quote state for a later
    /// placeholder. Before the fix, the value after the body was inserted
    /// unquoted, so `$(…)` from the clipboard ran under `sh -c`.
    #[test]
    fn apostrophe_in_a_closed_heredoc_body_does_not_unquote_a_later_value() {
        let ctx = PlaceholderContext::new("", Some(&"$(touch /tmp/z)".to_string()));
        let expanded = expand_placeholders_shell("cat <<EOF\nit's\nEOF\necho {{clipboard}}", &ctx);
        assert_eq!(expanded, "cat <<EOF\nit's\nEOF\necho '$(touch /tmp/z)'");
    }

    /// P1, end to end: the expanded template must not create the marker file.
    #[test]
    fn heredoc_body_quote_does_not_let_a_value_execute() {
        let marker = std::env::temp_dir().join(format!("zeshicast-hd-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let ctx = PlaceholderContext::new("", Some(&format!("$(touch {})", marker.display())));
        let expanded = expand_placeholders_shell("cat <<EOF\nit's\nEOF\necho {{clipboard}}", &ctx);

        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(&expanded)
            .output();
        assert!(!marker.exists(), "value executed: {expanded}");
    }

    /// P2: author-written quotes next to a placeholder are literal parts of the
    /// template. The old collapse heuristic could pop a *closing* quote and
    /// leave the value unquoted. Both templates must keep the value literal.
    #[test]
    fn author_quotes_beside_a_placeholder_keep_the_value_quoted() {
        let ctx = PlaceholderContext::new("", Some(&"$(x)".to_string()));
        assert_eq!(
            expand_placeholders_shell("echo 'x'{{clipboard}}'y'", &ctx),
            "echo 'x''$(x)''y'"
        );
        assert_eq!(
            expand_placeholders_shell("printf ''{{clipboard}}''", &ctx),
            "printf '''$(x)'''"
        );
    }

    /// P2, end to end: neither template may let the value execute.
    #[test]
    fn quotes_beside_a_placeholder_do_not_let_a_value_execute() {
        let marker = std::env::temp_dir().join(format!("zeshicast-q-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let value = format!("$(touch {})", marker.display());
        let ctx = PlaceholderContext::new("", Some(&value));

        for template in ["echo 'x'{{clipboard}}'y'", "printf ''{{clipboard}}''"] {
            let expanded = expand_placeholders_shell(template, &ctx);
            let _ = std::process::Command::new("sh")
                .arg("-c")
                .arg(&expanded)
                .output();
            assert!(
                !marker.exists(),
                "value executed from {template}: {expanded}"
            );
        }
    }

    /// Constructs where a value used to be escaped for the wrong context, each
    /// with a value that ran a command. The shell must not run it, whether the
    /// value goes in or the placeholder stays literal.
    #[test]
    fn values_do_not_execute_in_any_shell_construct() {
        const SUBSTITUTION: &str = "$(echo PWNED >&2)";
        let cases = [
            ("cat <<EOF\n\\{{clipboard}}\nEOF\n", SUBSTITUTION),
            ("cat <<A; cat <<B\nx\nA\n{{clipboard}}\nB\n", SUBSTITUTION),
            ("cat <<A; echo \"x\ny\nA\n{{clipboard}}\"\n", SUBSTITUTION),
            (
                "cat <<'E'OF\n{{clipboard}}\nEOF\n",
                "a\nEOF\necho PWNED >&2",
            ),
            (
                "cat <<E'O'F\n{{clipboard}}\nEOF\n",
                "a\nEOF\necho PWNED >&2",
            ),
            (
                "cat <<\\EOF\n{{clipboard}}\nEOF\n",
                "a\nEOF\necho PWNED >&2",
            ),
            (
                "cat <<EOF\n$(echo {{clipboard}})\nEOF\n",
                "; echo PWNED >&2",
            ),
            ("cat <<EOF\nEO\\\n{{clipboard}}\nEOF\n", "F\necho PWNED >&2"),
            (
                "echo \"$(cat <<EOF\n{{clipboard}}\nEOF\n)\"",
                "EOF)\"; echo PWNED >&2; echo \"$(",
            ),
            ("echo \"${zz:-\"{{clipboard}}\"}\"", SUBSTITUTION),
            ("echo \"${{clipboard}}\"", "(echo PWNED >&2)"),
            ("echo ${{clipboard}}", "a\\'; echo PWNED >&2 #"),
            ("echo $'x{{clipboard}}'", "\\'; echo PWNED >&2 #"),
            (
                "echo \"$(case a in a) echo {{clipboard}} ;; esac)\"",
                "x; echo PWNED >&2",
            ),
            ("echo $(( (1 + {{clipboard}}) ))", "a[$(echo PWNED >&2)]"),
            ("echo $(( $(echo {{clipboard}}) ))", "a[$(echo PWNED >&2)]"),
            ("[[ {{clipboard}} -eq 1 ]]", "a[$(echo PWNED >&2)]"),
            ("a[{{clipboard}}]=1", "a[$(echo PWNED >&2)]"),
            ("a[1 + {{clipboard}}]=1", "a[$(echo PWNED >&2)]"),
            ("a[\"$i\" + {{clipboard}}]=1", "a[$(echo PWNED >&2)]"),
            ("a['{{clipboard}}']=1", "a[$(echo PWNED >&2)]"),
            ("a[$(echo {{clipboard}})]=1", "a[$(echo PWNED >&2)]"),
            ("a=([{{clipboard}}]=1)", "a[$(echo PWNED >&2)]"),
            ("let x={{clipboard}}", "a[$(echo PWNED >&2)]"),
            ("[[ \"{{clipboard}}\" -eq 1 ]]", "a[$(echo PWNED >&2)]"),
            ("[[ -v {{clipboard}} ]]", "a[$(echo PWNED >&2)]"),
            (
                "a[x<<2]=1; cat <<EOF\n{{clipboard}}\nEOF",
                "x\nEOF\necho PWNED >&2",
            ),
            ("cat <\\\n<EOF\n{{clipboard}}\nEOF", SUBSTITUTION),
            ("echo \"$\\\n(echo {{clipboard}})\"", "; echo PWNED >&2"),
            ("$\\\n{{clipboard}}", "\\'\necho PWNED >&2\n#"),
            (
                "false && echo $(( 1 \"))\" )) {{clipboard}}",
                "\"\necho PWNED >&2\n",
            ),
            (
                "x=${ echo a # it's\n}; echo 'x} {{clipboard}}'",
                "; echo PWNED >&2;",
            ),
            ("a=(1 && 2); echo {{clipboard}}", "\necho PWNED >&2\n"),
            ("x=((1)); echo {{clipboard}}", "\necho PWNED >&2\n"),
            ("a\\\n#'\n{{clipboard}}'", "'; echo PWNED >&2; '"),
            ("echo $(true)#'\n{{clipboard}}'", "'; echo PWNED >&2; '"),
        ];
        for (template, value) in cases {
            let ctx = PlaceholderContext::new("", Some(&value.to_string()));
            let expanded = expand_placeholders_shell(template, &ctx);
            for shell in ["sh", "bash", "dash"] {
                let Ok(output) = std::process::Command::new(shell)
                    .arg("-c")
                    .arg(&expanded)
                    .output()
                else {
                    continue;
                };
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(
                    !stderr.lines().any(|line| line == "PWNED"),
                    "{shell} ran the value in {template:?}: {expanded:?}"
                );
            }
        }
    }

    /// Being careful must not cost the ordinary templates their values.
    #[test]
    fn values_still_reach_ordinary_shell_constructs() {
        let ctx = PlaceholderContext::new("a b", None);
        for (template, expected) in [
            (
                "cd ${HOME:-/} && echo {{query}}",
                "cd ${HOME:-/} && echo 'a b'",
            ),
            ("echo \"${HOME} {{query}}\"", "echo \"${HOME} a b\""),
            (
                "q={{query}}; echo ${q:+-- \"$q\"} {{query}}",
                "q='a b'; echo ${q:+-- \"$q\"} 'a b'",
            ),
            ("echo ${x:-{{query}}}", "echo ${x:-'a b'}"),
            (
                "echo $((1 + 2)) \"$(id -u)\" {{query}}",
                "echo $((1 + 2)) \"$(id -u)\" 'a b'",
            ),
            (
                "case x in x) echo {{query}} ;; esac",
                "case x in x) echo 'a b' ;; esac",
            ),
            ("echo $(grep case {{query}})", "echo $(grep case 'a b')"),
            ("(cd /; echo {{query}}) | cat", "(cd /; echo 'a b') | cat"),
            (
                "[[ {{query}} == a* ]] && echo $$ {{query}}",
                "[[ 'a b' == a* ]] && echo $$ 'a b'",
            ),
            ("echo \"cost: ${{query}}\"", "echo \"cost: \\$a b\""),
            (
                "cat <<EOF | grep {{query}}\n${HOME} {{query}}\nEOF\n",
                "cat <<EOF | grep 'a b'\n${HOME} a b\nEOF\n",
            ),
            ("echo $'x' {{query}}", "echo $'x' 'a b'"),
            ("printf $'a\\tb\\n' {{query}}", "printf $'a\\tb\\n' 'a b'"),
            (
                "echo \"${x:-\"default\"}\" {{query}}",
                "echo \"${x:-\"default\"}\" 'a b'",
            ),
            (
                "echo \"${x#\"$prefix\"}\" {{query}}",
                "echo \"${x#\"$prefix\"}\" 'a b'",
            ),
            ("echo \"${x:-'d'}\" {{query}}", "echo \"${x:-'d'}\" 'a b'"),
            ("jq .items[{{query}}]", "jq .items['a b']"),
            (
                "a=(1 2 {{query}}); echo {{query}}",
                "a=(1 2 'a b'); echo 'a b'",
            ),
            (
                "echo \"${a[1]}\" ${#a[@]} {{query}}",
                "echo \"${a[1]}\" ${#a[@]} 'a b'",
            ),
            ("a[1]=2; echo {{query}}", "a[1]=2; echo 'a b'"),
            (
                "cd / &&\\\necho \\\n  {{query}}",
                "cd / &&\\\necho \\\n  'a b'",
            ),
        ] {
            assert_eq!(expand_placeholders_shell(template, &ctx), expected);
        }
    }

    /// P2: in non-shell expansion the author's quotes are literal characters
    /// and must survive round-trip (the old heuristic dropped the closing one).
    #[test]
    fn non_shell_expansion_keeps_literal_quotes() {
        let ctx = PlaceholderContext::new("v", None);
        assert_eq!(expand_placeholders("x'{{query}}'y", &ctx), "x'v'y");
    }
}

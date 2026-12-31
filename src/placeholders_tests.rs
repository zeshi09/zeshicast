//! Tests of the placeholders, most of them with a real shell.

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
    let marker = std::env::temp_dir().join(format!("zeshicast-backslash-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let payload = format!("$(touch {})", marker.display());
    let ctx = PlaceholderContext::new("", Some(&payload));

    let in_double_quotes = expand_placeholders_shell("printf '%s\\n' \"C:\\{{clipboard}}\"", &ctx);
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
        (
            "for((i=0;i<{{clipboard}};i++)); do break; done",
            "a[$(echo PWNED >&2)]",
        ),
        ("if((1<{{clipboard}})); then :; fi", "a[$(echo PWNED >&2)]"),
        (
            // `break`: dash reads `((0>x))` as a redirection that succeeds.
            "while((0>{{clipboard}})); do break; done",
            "a[$(echo PWNED >&2)]",
        ),
        (
            "if true; then((x={{clipboard}})); fi",
            "a[$(echo PWNED >&2)]",
        ),
        ("read {{clipboard}} </dev/null", "a[$(echo PWNED >&2)]"),
        ("read \"{{clipboard}}\" </dev/null", "a[$(echo PWNED >&2)]"),
        (
            "read -p '> ' {{clipboard}} </dev/null",
            "a[$(echo PWNED >&2)]",
        ),
        ("declare {{clipboard}}=1", "a[$(echo PWNED >&2)]"),
        ("f() { local {{clipboard}}=1; }; f", "a[$(echo PWNED >&2)]"),
        ("declare -i n={{clipboard}}", "a[$(echo PWNED >&2)]"),
        (
            "declare -n r={{clipboard}}; echo $r",
            "a[$(echo PWNED >&2)]",
        ),
        ("[ -v {{clipboard}} ]", "a[$(echo PWNED >&2)]"),
        ("test -v {{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("printf -v {{clipboard}} x", "a[$(echo PWNED >&2)]"),
        ("x=1 let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("x='1 2' let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("command let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("builtin let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        (">/dev/null let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("echo a 2>&1; let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("read x{{clipboard}} </dev/null", "[$(echo PWNED >&2)]"),
        (
            "function f { let x={{clipboard}}; }; f",
            "a[$(echo PWNED >&2)]",
        ),
        (
            "function f { read {{clipboard}} </dev/null; }; f",
            "a[$(echo PWNED >&2)]",
        ),
        (
            "function f { local -i n={{clipboard}}; }; f",
            "a[$(echo PWNED >&2)]",
        ),
        (">| /dev/null let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        (
            "read $(echo {{clipboard}}) </dev/null",
            "a[$(echo${IFS}PWNED>&2)]",
        ),
        (
            "read ${x:-{{clipboard}}} </dev/null",
            "a[$(echo PWNED >&2)]",
        ),
        ("true & wait -n -p {{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("\\let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("'let' y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("arr[0]=1 let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        (
            "for x do read {{clipboard}} </dev/null; done",
            "a[$(echo PWNED >&2)]",
        ),
        ("2>/dev/null let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("echo \\>& let y={{clipboard}}", "a[$(echo PWNED >&2)]"),
        ("declare \"{{clipboard}}=1\"", "a[$(echo PWNED >&2)]"),
        (
            "[[ x =~ ( ]] |#) ]] || echo \"m\n{{clipboard}}\"",
            SUBSTITUTION,
        ),
        (
            "[[ '#' =~ ^(a|#) ]] && echo \"m\n{{clipboard}}\"",
            SUBSTITUTION,
        ),
        (
            "[[ x == @(#*|b) ]] || cat <<EOF\n{{clipboard}}\nEOF",
            SUBSTITUTION,
        ),
        (
            "shopt -s extglob\ncase x in @(#*|b)) ;; *) echo \"m\n{{clipboard}}\" ;; esac",
            SUBSTITUTION,
        ),
        (
            "echo \"$(function f case x in x) echo {{clipboard}};; esac; f)\"",
            "; echo PWNED >&2",
        ),
        (
            "echo \"$(time -p case x in x) echo {{clipboard}};; esac)\"",
            "; echo PWNED >&2",
        ),
        (
            "echo \"$(for x do case x in x) echo {{clipboard}};; esac; done)\"",
            "; echo PWNED >&2",
        ),
    ];
    // Some templates are redirections in one shell or another: keep the files
    // they create out of the source tree.
    let dir = std::env::temp_dir().join(format!("zeshicast-constructs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (template, value) in cases {
        let ctx = PlaceholderContext::new("", Some(&value.to_string()));
        let expanded = expand_placeholders_shell(template, &ctx);
        for shell in ["sh", "bash", "dash"] {
            let Ok(output) = std::process::Command::new(shell)
                .arg("-c")
                .arg(&expanded)
                .current_dir(&dir)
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
    let _ = std::fs::remove_dir_all(&dir);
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
        ("x={{query}} make", "x='a b' make"),
        (
            "f() { local q={{query}}; echo {{query}}; }",
            "f() { local q='a b'; echo 'a b'; }",
        ),
        (
            "export Q=\"{{query}}\"; echo {{query}}",
            "export Q=\"a b\"; echo 'a b'",
        ),
        ("read -rp {{query}} x", "read -rp 'a b' x"),
        (
            "read -p \"{{query}}\" x; echo {{query}}",
            "read -p \"a b\" x; echo 'a b'",
        ),
        ("printf '%s' {{query}}", "printf '%s' 'a b'"),
        ("printf -v x '%s' {{query}}", "printf -v x '%s' 'a b'"),
        (
            "[ {{query}} = x ] || grep -v {{query}}",
            "[ 'a b' = x ] || grep -v 'a b'",
        ),
        ("echo let {{query}}", "echo let 'a b'"),
        (
            "read -r a b <<< {{query}}; echo $a",
            "read -r a b <<< 'a b'; echo $a",
        ),
        ("read -r a b <<<\"{{query}}\"", "read -r a b <<<\"a b\""),
        ("read -r x < {{query}}", "read -r x < 'a b'"),
        (
            "read -r x <<< \"$(echo {{query}} | cat)\"",
            "read -r x <<< \"$(echo 'a b' | cat)\"",
        ),
        (
            "read -p\"Open {{query}}? \" ans",
            "read -p\"Open a b? \" ans",
        ),
        ("export \"FOO={{query}}\"; cmd", "export \"FOO=a b\"; cmd"),
        ("export 'FOO={{query}}'", "export 'FOO=a b'"),
        (
            "ls *.@(jpg|png) # images\necho {{query}}",
            "ls *.@(jpg|png) # images\necho 'a b'",
        ),
        (
            "[[ a =~ (a|b) ]] # note\necho {{query}}",
            "[[ a =~ (a|b) ]] # note\necho 'a b'",
        ),
        (
            "for((i=0;i<2;i++)); do echo {{query}}; done",
            "for((i=0;i<2;i++)); do echo 'a b'; done",
        ),
        ("echo a >&2 {{query}}", "echo a >&2 'a b'"),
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

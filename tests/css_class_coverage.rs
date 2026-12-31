//! R7.9: the stylesheet and the code agree on class names.
//!
//! Every class the code puts on a widget has a rule in `resources/style.css`
//! (unless it is one of GTK's own style classes), and every class the
//! stylesheet styles is put on a widget somewhere in `src/`. A renamed class
//! otherwise leaves a widget silently unstyled or a rule silently dead.
//!
//! Plain text scan, no GTK: runs in the default (non-GUI) test build.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// GTK and libadwaita style classes the code may add without a rule of ours:
/// the theme styles them (or they only exist as hooks for the theme).
const GTK_BUILTIN_CLASSES: &[&str] = &[
    "accent",
    "boxed-list",
    "caption",
    "card",
    "circular",
    "destructive-action",
    "dim-label",
    "error",
    "flat",
    "heading",
    "linked",
    "monospace",
    "navigation-sidebar",
    "numeric",
    "osd",
    "pill",
    "suggested-action",
    "title",
    "view",
];

/// Selector names that look like classes but are GTK nodes or theme classes
/// the stylesheet restyles (`.linked > button`): used by GTK, not by us.
const GTK_STYLED_BY_US: &[&str] = &["horizontal", "hovering", "linked", "vertical"];

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// The string literals inside a call's parentheses, starting right after `(`.
fn literals_in_call(source: &str) -> Vec<String> {
    let bytes = source.as_bytes();
    let mut depth = 1usize;
    let mut i = 0;
    let mut literals = Vec::new();
    while i < bytes.len() && depth > 0 {
        match bytes[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'"' => {
                let start = i + 1;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                literals.push(source[start..i.min(source.len())].to_string());
            }
            _ => {}
        }
        i += 1;
    }
    literals
}

/// Class names (and `format!` prefixes, ending in `-`) the code applies.
fn code_classes(source: &str) -> BTreeSet<String> {
    const CALLS: &[&str] = &[
        "add_css_class(",
        "remove_css_class(",
        "set_css_classes(",
        "css_classes(",
    ];
    let mut classes = BTreeSet::new();
    for call in CALLS {
        for (at, _) in source.match_indices(call) {
            for literal in literals_in_call(&source[at + call.len()..]) {
                // `format!("level-{n}")`: keep the fixed prefix.
                let name = literal.split('{').next().unwrap_or_default();
                if is_class_name(name.trim_end_matches('-')) {
                    classes.insert(name.to_string());
                }
            }
        }
    }
    classes
}

fn is_class_name(name: &str) -> bool {
    !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Every `.class` in the stylesheet's selectors (comments and declarations
/// skipped, so `0.5` and `alpha(…)` never count).
fn css_classes(css: &str) -> BTreeSet<String> {
    let mut without_comments = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        without_comments.push_str(&rest[..start]);
        rest = rest[start + 2..]
            .find("*/")
            .map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    without_comments.push_str(rest);

    let mut classes = BTreeSet::new();
    let mut in_block = 0usize;
    let mut selector = String::new();
    for c in without_comments.chars() {
        match c {
            '{' => {
                if in_block == 0 {
                    collect_selector_classes(&selector, &mut classes);
                }
                selector.clear();
                in_block += 1;
            }
            '}' => {
                in_block = in_block.saturating_sub(1);
                selector.clear();
            }
            ';' if in_block == 0 => selector.clear(),
            _ if in_block == 0 => selector.push(c),
            _ => {}
        }
    }
    classes
}

fn collect_selector_classes(selector: &str, out: &mut BTreeSet<String>) {
    // `@keyframes name` and `@define-color` are not selectors.
    if selector.trim_start().starts_with('@') {
        return;
    }
    for piece in selector.split('.').skip(1) {
        let name: String = piece
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if is_class_name(&name) {
            out.insert(name);
        }
    }
}

fn sources() -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    rust_files(&repo().join("src"), &mut files);
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let text = fs::read_to_string(&path).expect("read source");
            (path, text)
        })
        .collect()
}

#[test]
fn every_class_the_code_applies_has_a_rule() {
    let css = fs::read_to_string(repo().join("resources/style.css")).expect("read style.css");
    let styled = css_classes(&css);
    let mut missing = Vec::new();
    for (path, text) in sources() {
        for class in code_classes(&text) {
            let covered = if let Some(prefix) = class.strip_suffix('-') {
                styled.iter().any(|name| name.starts_with(prefix))
            } else {
                styled.contains(&class) || GTK_BUILTIN_CLASSES.contains(&class.as_str())
            };
            if !covered {
                let file = path.strip_prefix(repo()).unwrap_or(&path).display();
                missing.push(format!("{class} ({file})"));
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(
        missing.is_empty(),
        "classes applied in src/ with no rule in style.css:\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn every_class_the_stylesheet_styles_is_used() {
    let css = fs::read_to_string(repo().join("resources/style.css")).expect("read style.css");
    let all_source: String = sources().into_iter().map(|(_, text)| text).collect();
    let mut dead: Vec<String> = css_classes(&css)
        .into_iter()
        .filter(|class| !GTK_STYLED_BY_US.contains(&class.as_str()))
        .filter(|class| {
            // Used if the name appears as a whole string literal (a class
            // handed to a helper counts) or a `format!` prefix builds it.
            let quoted = format!("\"{class}\"");
            let prefix_built = class
                .rfind('-')
                .map(|cut| format!("\"{}-{{", &class[..cut]))
                .is_some_and(|prefix| all_source.contains(&prefix));
            !all_source.contains(&quoted) && !prefix_built
        })
        .collect();
    dead.sort();
    assert!(
        dead.is_empty(),
        "classes styled in style.css that nothing in src/ applies:\n  {}",
        dead.join("\n  ")
    );
}

#[test]
fn the_scanners_read_what_they_should() {
    let code = r#"
        row.add_css_class("result-row");
        row.add_css_class(&format!("level-{n}"));
        dot.add_css_class(if active { "radio-dot-active" } else { "radio-dot-inactive" });
        label.set_tooltip_text(Some("Not a class"));
    "#;
    let found = code_classes(code);
    assert!(found.contains("result-row"));
    assert!(found.contains("level-"));
    assert!(found.contains("radio-dot-active") && found.contains("radio-dot-inactive"));
    assert!(!found.iter().any(|class| class.contains(' ')));

    let css = "/* .commented */ @define-color x alpha(@a, 0.5);\n\
               .a.b > .c:hover, entry.d { color: alpha(@x, .5); }\n\
               @keyframes k { from { opacity: 0; } }";
    let found = css_classes(css);
    let expected: BTreeSet<String> = ["a", "b", "c", "d"].map(String::from).into();
    assert_eq!(found, expected);
}

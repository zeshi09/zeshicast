pub(crate) use crate::calc::{Calculator, format_number};

/// One remembered calculator result, shown as a row when the query is empty.
#[derive(Debug, Clone)]
pub struct CalcHistoryEntry {
    pub expr: String,
    pub result: String,
}

pub(crate) fn looks_like_expression(value: &str) -> bool {
    let has_operator = value.chars().any(|ch| matches!(ch, '+' | '-' | '*' | '/'));
    let only_expr_chars = value.chars().all(|ch| {
        ch.is_ascii_digit()
            || ch.is_ascii_whitespace()
            || matches!(ch, '.' | '+' | '-' | '*' | '/' | '(' | ')')
    });
    has_operator && only_expr_chars
}

/// The result of `expr` as a first-class action: `=2+2` and `calc 2+2` both run
/// this, so the calculator row behaves like any other row (B-4).
///
/// Returns `None` when the expression does not parse, so callers can decide how
/// loud to be about it.
pub(crate) fn calc_action(expr: &str) -> Option<crate::action::Action> {
    let value = Calculator::new(expr).parse().ok()?;
    let result = format_number(value);
    Some(
        crate::action::Action::new(
            "Calculator",
            format!("{expr} = {result}"),
            crate::action::ActionKind::Copy(result),
            1000,
        )
        .with_subtitle("Copy result to clipboard")
        .with_icon("accessories-calculator-symbolic"),
    )
}

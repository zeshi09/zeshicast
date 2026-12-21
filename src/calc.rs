//! The arithmetic evaluator behind the calculator row and the `{calc}` placeholder.
//! It sits below both `search` and `placeholders` so neither depends on the other.

pub(crate) fn format_number(value: f64) -> String {
    // 2^63: from here up `as i64` saturates (1e20 read 9223372036854775807);
    // such a whole number prints exactly as the float it is.
    const I64_LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if value.fract().abs() < f64::EPSILON && value.abs() < I64_LIMIT {
        format!("{}", value as i64)
    } else if value.fract() == 0.0 {
        format!("{value}")
    } else {
        format!("{value:.8}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

/// The deepest the parser will descend through nested parentheses / unary
/// signs. Untrusted input (a pasted query) must not be able to overflow the
/// stack; recursion is bounded, then rejected with a normal error.
const MAX_DEPTH: usize = 64;

pub(crate) struct Calculator<'a> {
    input: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> Calculator<'a> {
    pub(crate) fn new(input: &'a str) -> Self {
        Self {
            input: input.as_bytes(),
            pos: 0,
            depth: 0,
        }
    }

    pub(crate) fn parse(mut self) -> Result<f64, String> {
        let value = self.expression()?;
        self.skip_ws();
        if self.pos == self.input.len() {
            Ok(value)
        } else {
            Err("unexpected trailing characters".to_string())
        }
    }

    fn expression(&mut self) -> Result<f64, String> {
        let mut value = self.term()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    value += self.term()?;
                }
                Some(b'-') => {
                    self.pos += 1;
                    value -= self.term()?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn term(&mut self) -> Result<f64, String> {
        let mut value = self.factor()?;
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    value *= self.factor()?;
                }
                Some(b'/') => {
                    self.pos += 1;
                    let divisor = self.factor()?;
                    if divisor == 0.0 {
                        return Err("division by zero".to_string());
                    }
                    value /= divisor;
                }
                _ => return Ok(value),
            }
        }
    }

    fn factor(&mut self) -> Result<f64, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("expression nested too deeply".to_string());
        }
        let value = self.factor_inner();
        self.depth -= 1;
        value
    }

    fn factor_inner(&mut self) -> Result<f64, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'-') => {
                self.pos += 1;
                Ok(-self.factor()?)
            }
            Some(b'(') => {
                self.pos += 1;
                let value = self.expression()?;
                self.skip_ws();
                if self.peek() != Some(b')') {
                    return Err("missing ')'".to_string());
                }
                self.pos += 1;
                Ok(value)
            }
            _ => self.number(),
        }
    }

    fn number(&mut self) -> Result<f64, String> {
        self.skip_ws();
        let start = self.pos;
        while matches!(self.peek(), Some(b'0'..=b'9') | Some(b'.')) {
            self.pos += 1;
        }
        if start == self.pos {
            return Err("expected number".to_string());
        }
        std::str::from_utf8(&self.input[start..self.pos])
            .ok()
            .and_then(|value| value.parse::<f64>().ok())
            .ok_or_else(|| "invalid number".to_string())
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::format_number;

    #[test]
    fn whole_numbers_beyond_i64_are_not_clamped() {
        assert_eq!(format_number(42.0), "42");
        assert_eq!(format_number(-7.0), "-7");
        assert_eq!(format_number(1e20), "100000000000000000000");
        assert_eq!(format_number(-1e20), "-100000000000000000000");
        assert_eq!(format_number(0.5), "0.5");
    }
}

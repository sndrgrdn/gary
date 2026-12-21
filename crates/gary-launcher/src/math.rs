//! Safe recursive-descent arithmetic evaluator for launcher queries.

const MAX_DEPTH: usize = 64;

/// Evaluated arithmetic result ready for display and clipboard copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MathResult {
    pub display: String,
    pub copy_value: String,
    pub swatch_rgb: Option<[u8; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MathFunc {
    Sqrt,
    Abs,
    Round,
    Floor,
    Ceil,
}

impl MathFunc {
    fn apply(self, value: f64) -> f64 {
        match self {
            Self::Sqrt => value.sqrt(),
            Self::Abs => value.abs(),
            Self::Round => value.round(),
            Self::Floor => value.floor(),
            Self::Ceil => value.ceil(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Token {
    Number(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
    Of,
    Func(MathFunc),
}

/// Evaluates `raw` when it contains a math trigger and parses as a finite arithmetic expression.
#[must_use]
pub fn eval_math(raw: &str) -> Option<MathResult> {
    let value = eval_math_value(raw)?;
    let formatted = format_math_value(value)?;
    Some(MathResult {
        copy_value: formatted.clone(),
        display: formatted,
        swatch_rgb: None,
    })
}

pub(crate) fn eval_math_value(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !has_math_trigger(trimmed) {
        return None;
    }
    let tokens = tokenize(trimmed)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        depth: 0,
    };
    let value = parser.parse_expr()?;
    if parser.pos != parser.tokens.len() || !value.is_finite() {
        return None;
    }
    Some(value)
}

fn has_math_trigger(input: &str) -> bool {
    input
        .bytes()
        .any(|b| matches!(b, b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'(' | b')'))
}

fn tokenize(input: &str) -> Option<Vec<Token>> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        let Some(&b) = bytes.get(i) else {
            break;
        };
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let token = match b {
            b'+' => {
                i += 1;
                Token::Plus
            }
            b'-' => {
                i += 1;
                Token::Minus
            }
            b'*' => {
                i += 1;
                Token::Star
            }
            b'/' => {
                i += 1;
                Token::Slash
            }
            b'%' => {
                i += 1;
                Token::Percent
            }
            b'^' => {
                i += 1;
                Token::Caret
            }
            b'(' => {
                i += 1;
                Token::LParen
            }
            b')' => {
                i += 1;
                Token::RParen
            }
            b'0'..=b'9' | b'.' => {
                let (val, next) = lex_number(input, i)?;
                i = next;
                Token::Number(val)
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let (tok, next) = lex_ident(input, i)?;
                i = next;
                tok
            }
            _ => return None,
        };
        tokens.push(token);
    }

    if tokens.is_empty() {
        None
    } else {
        Some(tokens)
    }
}

fn lex_number(input: &str, start: usize) -> Option<(f64, usize)> {
    let bytes = input.as_bytes();
    if bytes.get(start) == Some(&b'0')
        && let Some(&prefix) = bytes.get(start + 1)
    {
        if prefix == b'x' || prefix == b'X' {
            return lex_radix_int(input, start + 2, 16, u8::is_ascii_hexdigit);
        }
        if prefix == b'b' || prefix == b'B' {
            return lex_radix_int(input, start + 2, 2, |b| matches!(b, b'0' | b'1'));
        }
    }

    let mut i = start;
    let mut saw_digit = false;
    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_digit() {
            saw_digit = true;
            i += 1;
        } else {
            break;
        }
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while let Some(&b) = bytes.get(i) {
            if b.is_ascii_digit() {
                saw_digit = true;
                i += 1;
            } else {
                break;
            }
        }
    }
    if !saw_digit {
        return None;
    }

    if let Some(&e) = bytes.get(i)
        && (e == b'e' || e == b'E')
    {
        let mut exp_i = i + 1;
        if matches!(bytes.get(exp_i), Some(b'+' | b'-')) {
            exp_i += 1;
        }
        let exp_start = exp_i;
        while let Some(&b) = bytes.get(exp_i) {
            if b.is_ascii_digit() {
                exp_i += 1;
            } else {
                break;
            }
        }
        if exp_i > exp_start {
            i = exp_i;
        }
    }

    let slice = input.get(start..i)?;
    let value = slice.parse::<f64>().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some((value, i))
}

fn lex_radix_int(
    input: &str,
    start: usize,
    radix: u32,
    is_digit: fn(&u8) -> bool,
) -> Option<(f64, usize)> {
    let bytes = input.as_bytes();
    let mut i = start;
    while let Some(b) = bytes.get(i) {
        if is_digit(b) {
            i += 1;
        } else {
            break;
        }
    }
    if i == start {
        return None;
    }
    if let Some(&next) = bytes.get(i)
        && (next.is_ascii_alphanumeric() || next == b'_' || next == b'.')
    {
        return None;
    }
    let digits = input.get(start..i)?;
    let int_val = u128::from_str_radix(digits, radix).ok()?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "math evaluator represents all numeric values as f64"
    )]
    let value = int_val as f64;
    if !value.is_finite() {
        return None;
    }
    Some((value, i))
}

fn lex_ident(input: &str, start: usize) -> Option<(Token, usize)> {
    let bytes = input.as_bytes();
    let mut i = start;
    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_alphanumeric() || b == b'_' {
            i += 1;
        } else {
            break;
        }
    }
    let ident = input.get(start..i)?;
    let token = if ident.eq_ignore_ascii_case("pi") {
        Token::Number(std::f64::consts::PI)
    } else if ident.eq_ignore_ascii_case("e") {
        Token::Number(std::f64::consts::E)
    } else if ident.eq_ignore_ascii_case("of") {
        Token::Of
    } else if ident.eq_ignore_ascii_case("sqrt") {
        Token::Func(MathFunc::Sqrt)
    } else if ident.eq_ignore_ascii_case("abs") {
        Token::Func(MathFunc::Abs)
    } else if ident.eq_ignore_ascii_case("round") {
        Token::Func(MathFunc::Round)
    } else if ident.eq_ignore_ascii_case("floor") {
        Token::Func(MathFunc::Floor)
    } else if ident.eq_ignore_ascii_case("ceil") {
        Token::Func(MathFunc::Ceil)
    } else {
        return None;
    };
    Some((token, i))
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<Token> {
        let idx = self.pos.checked_add(offset)?;
        self.tokens.get(idx).copied()
    }

    fn next(&mut self) -> Option<Token> {
        let tok = self.peek()?;
        self.pos += 1;
        Some(tok)
    }

    fn enter(&mut self) -> Option<()> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        Some(())
    }

    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn parse_expr(&mut self) -> Option<f64> {
        self.enter()?;
        let out = self.parse_add();
        self.leave();
        out
    }

    fn parse_add(&mut self) -> Option<f64> {
        let mut lhs = self.parse_mul()?;
        while let Some(op) = self.peek() {
            match op {
                Token::Plus => {
                    self.pos += 1;
                    lhs += self.parse_mul()?;
                }
                Token::Minus => {
                    self.pos += 1;
                    lhs -= self.parse_mul()?;
                }
                _ => break,
            }
            if !lhs.is_finite() {
                return None;
            }
        }
        Some(lhs)
    }

    fn parse_mul(&mut self) -> Option<f64> {
        let mut lhs = self.parse_unary()?;
        while let Some(op) = self.peek() {
            match op {
                Token::Star => {
                    self.pos += 1;
                    lhs *= self.parse_unary()?;
                }
                Token::Slash => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs /= rhs;
                }
                Token::Percent => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
            if !lhs.is_finite() {
                return None;
            }
        }
        Some(lhs)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        self.enter()?;
        let out = match self.peek()? {
            Token::Plus => {
                self.pos += 1;
                self.parse_unary()
            }
            Token::Minus => {
                self.pos += 1;
                self.parse_unary().map(|v| -v)
            }
            _ => self.parse_pow(),
        };
        self.leave();
        out
    }

    fn parse_pow(&mut self) -> Option<f64> {
        let base = self.parse_primary()?;
        if self.peek() == Some(Token::Caret) {
            self.pos += 1;
            let exp = self.parse_unary()?;
            let out = base.powf(exp);
            if !out.is_finite() {
                return None;
            }
            Some(out)
        } else {
            Some(base)
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        let value = match self.next()? {
            Token::Number(n) => {
                if self.peek() == Some(Token::Percent) && self.peek_at(1) == Some(Token::Of) {
                    self.pos += 2;
                    let rhs = self.parse_expr()?;
                    let out = (n * 0.01) * rhs;
                    if !out.is_finite() {
                        return None;
                    }
                    out
                } else {
                    n
                }
            }
            Token::LParen => {
                let inner = self.parse_expr()?;
                if self.next() != Some(Token::RParen) {
                    return None;
                }
                inner
            }
            Token::Func(func) => {
                if self.next() != Some(Token::LParen) {
                    return None;
                }
                let inner = self.parse_expr()?;
                if self.next() != Some(Token::RParen) {
                    return None;
                }
                let out = func.apply(inner);
                if !out.is_finite() {
                    return None;
                }
                out
            }
            Token::Plus
            | Token::Minus
            | Token::Star
            | Token::Slash
            | Token::Percent
            | Token::Caret
            | Token::RParen
            | Token::Of => return None,
        };
        if value.is_finite() { Some(value) } else { None }
    }
}

pub(crate) fn format_math_value(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let abs = value.abs();
    if abs < 1e-15 {
        return Some("0".to_owned());
    }
    if abs >= 1e16 || abs < 1e-12 {
        return Some(format!("{value:e}"));
    }
    let raw = format!("{value:.12}");
    let trimmed = raw.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        Some("0".to_owned())
    } else {
        Some(trimmed.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use tear_pbt::prelude::*;

    use super::{MathResult, eval_math};

    #[tear_pbt::test]
    fn examples_and_plain_queries_behave_as_specified() {
        property(gens::constant(()), |_cx, ()| {
            prop_assert_eq!(
                eval_math("0.1 + 0.2"),
                Some(MathResult {
                    display: "0.3".to_owned(),
                    copy_value: "0.3".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("15% of 240"),
                Some(MathResult {
                    display: "36".to_owned(),
                    copy_value: "36".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("2^10"),
                Some(MathResult {
                    display: "1024".to_owned(),
                    copy_value: "1024".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("2^3^2"),
                Some(MathResult {
                    display: "512".to_owned(),
                    copy_value: "512".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("0x10 + 0b101"),
                Some(MathResult {
                    display: "21".to_owned(),
                    copy_value: "21".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("sqrt(16) + abs(-3) + round(1.4) + floor(1.9) + ceil(1.1)"),
                Some(MathResult {
                    display: "11".to_owned(),
                    copy_value: "11".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("10 % 3"),
                Some(MathResult {
                    display: "1".to_owned(),
                    copy_value: "1".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("2^-3"),
                Some(MathResult {
                    display: "0.125".to_owned(),
                    copy_value: "0.125".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("-2^2"),
                Some(MathResult {
                    display: "-4".to_owned(),
                    copy_value: "-4".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("0.3 - 0.1"),
                Some(MathResult {
                    display: "0.2".to_owned(),
                    copy_value: "0.2".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(
                eval_math("10 + 15% of 240"),
                Some(MathResult {
                    display: "46".to_owned(),
                    copy_value: "46".to_owned(),
                    swatch_rgb: None,
                })
            );
            prop_assert_eq!(eval_math("1"), None);
            prop_assert_eq!(eval_math("2fa"), None);
            prop_assert_eq!(eval_math("pi"), None);
            prop_assert_eq!(eval_math("1 / 0"), None);
            prop_assert_eq!(eval_math("sqrt(-1)"), None);
            prop_assert_eq!(eval_math("0x1g + 1"), None);
            prop_assert_eq!(eval_math("1e309 + 1"), None);
            let deep = format!("{}1{}", "(".repeat(80), ")".repeat(80));
            prop_assert_eq!(eval_math(&deep), None);
        })
        .check();
    }

    #[tear_pbt::test]
    fn hostile_strings_never_panic_or_emit_non_finite() {
        let alphabet = [
            "0", "1", "2", "9", ".", "+", "-", "*", "/", "%", "^", "(", ")", " ", "x", "b", "e",
            "pi", "of", "sqrt(", "abs(", "round(", "floor(", "ceil(", "a", "!", "0x", "0b",
            "99999",
        ];
        property(
            gens::vec(gens::constant_from(alphabet), 0..=40),
            |_cx, parts| {
                let query = parts.concat();
                if let Some(res) = eval_math(&query) {
                    prop_assert!(!res.display.is_empty());
                    prop_assert_eq!(&res.display, &res.copy_value);
                    prop_assert!(!res.display.contains("NaN"));
                    prop_assert!(!res.display.contains("inf"));
                }
            },
        )
        .check();
    }
}

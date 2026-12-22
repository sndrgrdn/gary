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
    Cbrt,
    Abs,
    Round,
    Floor,
    Ceil,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Ln,
    Log10,
    Log2,
    Exp,
}

impl MathFunc {
    fn apply(self, value: f64) -> f64 {
        match self {
            Self::Sqrt => value.sqrt(),
            Self::Cbrt => value.cbrt(),
            Self::Abs => value.abs(),
            Self::Round => value.round(),
            Self::Floor => value.floor(),
            Self::Ceil => value.ceil(),
            Self::Sin => value.sin(),
            Self::Cos => value.cos(),
            Self::Tan => value.tan(),
            Self::Asin => value.asin(),
            Self::Acos => value.acos(),
            Self::Atan => value.atan(),
            Self::Ln => value.ln(),
            Self::Log10 => value.log10(),
            Self::Log2 => value.log2(),
            Self::Exp => value.exp(),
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
    Bang,
    Deg,
    LParen,
    RParen,
    Of,
    Mod,
    Func(MathFunc),
}

/// Evaluates `raw` when it contains a math trigger and parses as a finite arithmetic expression.
#[must_use]
pub fn eval_math(raw: &str) -> Option<MathResult> {
    if let Some(nat) = eval_natural_percent(raw) {
        return Some(nat);
    }
    let (currency, expr) = extract_leading_currency(raw.trim());
    let value = eval_math_value(expr)?;
    format_currency_result(value, currency)
}

fn format_currency_result(value: f64, currency: Option<&'static str>) -> Option<MathResult> {
    let formatted = format_math_value(value)?;
    let display = match currency {
        Some(sym) => format!("{sym}{formatted}"),
        None => formatted.clone(),
    };
    Some(MathResult {
        copy_value: formatted,
        display,
        swatch_rgb: None,
    })
}

fn extract_leading_currency(s: &str) -> (Option<&'static str>, &str) {
    if let Some(rest) = s.strip_prefix('$') {
        (Some("$"), rest.trim_start())
    } else if let Some(rest) = s.strip_prefix('€') {
        (Some("€"), rest.trim_start())
    } else if let Some(rest) = s.strip_prefix('£') {
        (Some("£"), rest.trim_start())
    } else {
        (None, s)
    }
}

fn eval_natural_percent(raw: &str) -> Option<MathResult> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    for needle in [" as a % of ", " as % of ", " is what % of "] {
        if let Some((a_s, b_s)) = lower.split_once(needle) {
            let a = eval_scalar_or_plain(a_s)?;
            let b = eval_scalar_or_plain(b_s)?;
            if b == 0.0 {
                return None;
            }
            let pct = (a / b) * 100.0;
            let formatted = format_math_value(pct)?;
            return Some(MathResult {
                display: format!("{formatted}%"),
                copy_value: format!("{formatted}%"),
                swatch_rgb: None,
            });
        }
    }
    if let Some((lhs_s, _)) = lower.split_once("% off ") {
        let pct = eval_scalar_or_plain(lhs_s)?;
        let (curr, base_raw) = extract_leading_currency(trimmed.get(lhs_s.len() + 6..)?);
        let base = eval_scalar_or_plain(base_raw)?;
        return format_currency_result(base * (1.0 - pct * 0.01), curr);
    }
    if let Some((lhs_s, _)) = lower.split_once("% on ") {
        let pct = eval_scalar_or_plain(lhs_s)?;
        let (curr, base_raw) = extract_leading_currency(trimmed.get(lhs_s.len() + 5..)?);
        let base = eval_scalar_or_plain(base_raw)?;
        return format_currency_result(base * (1.0 + pct * 0.01), curr);
    }
    // `Y + X%` or `Y - X%` (including `$30 + 20%`).
    if let Some(without_pct) = trimmed.strip_suffix('%') {
        let (curr, body) = extract_leading_currency(without_pct);
        if let Some((op_idx, sign)) = body
            .rfind('+')
            .map(|i| (i, 1.0))
            .or_else(|| body.rfind('-').filter(|&i| i > 0).map(|i| (i, -1.0)))
        {
            let base = eval_scalar_or_plain(body.get(..op_idx)?)?;
            let pct = eval_scalar_or_plain(body.get(op_idx + 1..)?)?;
            return format_currency_result(base * (1.0 + sign * pct * 0.01), curr);
        }
    }
    None
}

fn eval_scalar_or_plain(s: &str) -> Option<f64> {
    let trimmed = s.trim();
    if let Ok(v) = parse_number_with_suffix(trimmed) {
        return Some(v);
    }
    eval_math_value(trimmed)
}

fn parse_number_with_suffix(s: &str) -> Result<f64, ()> {
    let (mult, num_s) = if let Some(r) = s.strip_suffix(['k', 'K']) {
        (1e3, r)
    } else if let Some(r) = s.strip_suffix(['m', 'M']) {
        (1e6, r)
    } else if let Some(r) = s.strip_suffix(['b', 'B']) {
        (1e9, r)
    } else {
        (1.0, s)
    };
    let val = num_s.trim().parse::<f64>().map_err(|_| ())?;
    let out = val * mult;
    if out.is_finite() { Ok(out) } else { Err(()) }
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
    if input.bytes().any(|b| {
        matches!(
            b,
            b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'(' | b')' | b'!'
        )
    }) || input.contains('°')
        || input.contains('π')
    {
        return true;
    }
    let lower = input.to_ascii_lowercase();
    lower.contains(" mod ")
        || lower.starts_with("sqrt")
        || lower.starts_with("sin")
        || lower.starts_with("cos")
        || lower.starts_with("tan")
        || lower.starts_with("log")
        || lower.starts_with("ln")
        || lower.starts_with("cbrt")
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
            b'!' => {
                i += 1;
                Token::Bang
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
            _ => {
                let rest = input.get(i..)?;
                let ch = rest.chars().next()?;
                if ch == '°' {
                    i += ch.len_utf8();
                    Token::Deg
                } else if ch == 'π' {
                    i += ch.len_utf8();
                    Token::Number(std::f64::consts::PI)
                } else {
                    return None;
                }
            }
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
    let mut value = slice.parse::<f64>().ok()?;
    // Support compact scale suffixes like `5k`, `2.5m`, `1b`.
    if let Some(&suf) = bytes.get(i) {
        let next_is_ident = bytes
            .get(i + 1)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
        if !next_is_ident {
            match suf {
                b'k' | b'K' => {
                    value *= 1e3;
                    i += 1;
                }
                b'm' | b'M' => {
                    value *= 1e6;
                    i += 1;
                }
                b'b' | b'B' => {
                    value *= 1e9;
                    i += 1;
                }
                _ => {}
            }
        }
    }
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
    } else if ident.eq_ignore_ascii_case("tau") {
        Token::Number(std::f64::consts::TAU)
    } else if ident.eq_ignore_ascii_case("e") {
        Token::Number(std::f64::consts::E)
    } else if ident.eq_ignore_ascii_case("of") {
        Token::Of
    } else if ident.eq_ignore_ascii_case("mod") {
        Token::Mod
    } else if ident.eq_ignore_ascii_case("deg") {
        Token::Deg
    } else if ident.eq_ignore_ascii_case("sqrt") {
        Token::Func(MathFunc::Sqrt)
    } else if ident.eq_ignore_ascii_case("cbrt") {
        Token::Func(MathFunc::Cbrt)
    } else if ident.eq_ignore_ascii_case("abs") {
        Token::Func(MathFunc::Abs)
    } else if ident.eq_ignore_ascii_case("round") {
        Token::Func(MathFunc::Round)
    } else if ident.eq_ignore_ascii_case("floor") {
        Token::Func(MathFunc::Floor)
    } else if ident.eq_ignore_ascii_case("ceil") {
        Token::Func(MathFunc::Ceil)
    } else if ident.eq_ignore_ascii_case("sin") {
        Token::Func(MathFunc::Sin)
    } else if ident.eq_ignore_ascii_case("cos") {
        Token::Func(MathFunc::Cos)
    } else if ident.eq_ignore_ascii_case("tan") {
        Token::Func(MathFunc::Tan)
    } else if ident.eq_ignore_ascii_case("asin") {
        Token::Func(MathFunc::Asin)
    } else if ident.eq_ignore_ascii_case("acos") {
        Token::Func(MathFunc::Acos)
    } else if ident.eq_ignore_ascii_case("atan") {
        Token::Func(MathFunc::Atan)
    } else if ident.eq_ignore_ascii_case("ln") {
        Token::Func(MathFunc::Ln)
    } else if ident.eq_ignore_ascii_case("log") || ident.eq_ignore_ascii_case("log10") {
        Token::Func(MathFunc::Log10)
    } else if ident.eq_ignore_ascii_case("log2") {
        Token::Func(MathFunc::Log2)
    } else if ident.eq_ignore_ascii_case("exp") {
        Token::Func(MathFunc::Exp)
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
                Token::Percent | Token::Mod => {
                    self.pos += 1;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs %= rhs;
                }
                Token::LParen | Token::Func(_) | Token::Number(_) => {
                    // Implicit multiplication (`2pi`, `3(4+5)`).
                    lhs *= self.parse_unary()?;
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
        let mut base = self.parse_primary()?;
        while let Some(post) = self.peek() {
            match post {
                Token::Bang => {
                    self.pos += 1;
                    base = factorial(base)?;
                }
                Token::Deg => {
                    self.pos += 1;
                    base = base.to_radians();
                }
                _ => break,
            }
        }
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
            | Token::Bang
            | Token::Deg
            | Token::RParen
            | Token::Of
            | Token::Mod => return None,
        };
        if value.is_finite() { Some(value) } else { None }
    }
}

fn factorial(n: f64) -> Option<f64> {
    if !n.is_finite() || n < 0.0 || n > 170.0 || (n - n.round()).abs() > 1e-12 {
        return None;
    }
    let count = n.round() as u32;
    let mut acc = 1.0_f64;
    for k in 2..=count {
        acc *= f64::from(k);
    }
    acc.is_finite().then_some(acc)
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
                eval_math("sin(30°)").map(|r| r.display),
                Some("0.5".to_owned())
            );
            prop_assert_eq!(eval_math("5!").map(|r| r.display), Some("120".to_owned()));
            prop_assert_eq!(
                eval_math("10 mod 3").map(|r| r.display),
                Some("1".to_owned())
            );
            prop_assert_eq!(
                eval_math("3(4+5)").map(|r| r.display),
                Some("27".to_owned())
            );
            prop_assert_eq!(
                eval_math("20% off 50").map(|r| r.display),
                Some("40".to_owned())
            );
            prop_assert_eq!(
                eval_math("$30 + 20%").map(|r| r.display),
                Some("$36".to_owned())
            );
            prop_assert_eq!(
                eval_math("50 as a % of 200").map(|r| r.display),
                Some("25%".to_owned())
            );
            prop_assert_eq!(
                eval_math("$5k + 10%").map(|r| r.display),
                Some("$5500".to_owned())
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

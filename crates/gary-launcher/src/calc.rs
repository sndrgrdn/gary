//! Pure Rust recursive-descent arithmetic evaluator and unit conversion engine.

const MAX_RECURSION_DEPTH: usize = 64;

/// Formatted result of evaluating an arithmetic expression or unit conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalcResult {
    /// Trimmed input expression that produced this result.
    pub expression: String,
    /// Cleanly formatted output value (no trailing `.0`).
    pub value: String,
}

/// Evaluates an arithmetic expression or unit conversion query.
///
/// Supports `+`, `-`, `*`, `/`, `^`, unary `-`/`+`, parentheses, `%` (both binary modulo and
/// postfix percentage), and length/mass/temperature conversions (`<expr> <from> to|in <to>`).
/// Returns `None` for non-expressions, bare numbers without operators, invalid syntax,
/// division/modulo by zero, or non-finite results.
#[must_use]
pub fn evaluate(input: &str) -> Option<CalcResult> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(conv) = evaluate_conversion(trimmed) {
        return Some(conv);
    }

    let tokens = tokenize(trimmed)?;
    let has_operator_or_group = tokens.iter().any(|tok| !matches!(tok, Token::Number(_)));
    if !has_operator_or_group {
        return None;
    }

    let mut parser = Parser::new(&tokens);
    let value = parser.parse_expr(0)?;
    if parser.peek().is_some() {
        return None;
    }

    let formatted = format_number(value)?;
    Some(CalcResult {
        expression: trimmed.to_owned(),
        value: formatted,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token {
    Number(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    Percent,
    LParen,
    RParen,
}

fn tokenize(input: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut chars = input.chars().peekable();

    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            let _ = chars.next();
            continue;
        }
        match ch {
            '+' => {
                let _ = chars.next();
                tokens.push(Token::Plus);
            }
            '-' => {
                let _ = chars.next();
                tokens.push(Token::Minus);
            }
            '*' => {
                let _ = chars.next();
                tokens.push(Token::Star);
            }
            '/' => {
                let _ = chars.next();
                tokens.push(Token::Slash);
            }
            '^' => {
                let _ = chars.next();
                tokens.push(Token::Caret);
            }
            '%' => {
                let _ = chars.next();
                tokens.push(Token::Percent);
            }
            '(' => {
                let _ = chars.next();
                tokens.push(Token::LParen);
            }
            ')' => {
                let _ = chars.next();
                tokens.push(Token::RParen);
            }
            '0'..='9' | '.' => {
                let mut raw = String::new();
                let mut seen_dot = false;
                while let Some(&c) = chars.peek() {
                    if c.is_ascii_digit() {
                        raw.push(c);
                        let _ = chars.next();
                    } else if c == '.' && !seen_dot {
                        seen_dot = true;
                        raw.push(c);
                        let _ = chars.next();
                    } else if c == '_' {
                        let _ = chars.next();
                    } else {
                        break;
                    }
                }
                if raw == "." {
                    return None;
                }
                let parsed: f64 = raw.parse().ok()?;
                if !parsed.is_finite() {
                    return None;
                }
                tokens.push(Token::Number(parsed));
            }
            _ => return None,
        }
    }

    if tokens.is_empty() {
        None
    } else {
        Some(tokens)
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    const fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<Token> {
        self.tokens.get(self.pos + 1).copied()
    }

    fn advance(&mut self) -> Option<Token> {
        let tok = self.peek()?;
        self.pos += 1;
        Some(tok)
    }

    fn parse_expr(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_RECURSION_DEPTH {
            return None;
        }
        let mut lhs = self.parse_mul_div(depth + 1)?;
        while let Some(op) = self.peek() {
            match op {
                Token::Plus => {
                    let _ = self.advance();
                    let rhs = self.parse_mul_div(depth + 1)?;
                    lhs += rhs;
                }
                Token::Minus => {
                    let _ = self.advance();
                    let rhs = self.parse_mul_div(depth + 1)?;
                    lhs -= rhs;
                }
                _ => break,
            }
            if !lhs.is_finite() {
                return None;
            }
        }
        Some(lhs)
    }

    fn parse_mul_div(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_RECURSION_DEPTH {
            return None;
        }
        let mut lhs = self.parse_unary(depth + 1)?;
        while let Some(op) = self.peek() {
            match op {
                Token::Star => {
                    let _ = self.advance();
                    let rhs = self.parse_unary(depth + 1)?;
                    lhs *= rhs;
                }
                Token::Slash => {
                    let _ = self.advance();
                    let rhs = self.parse_unary(depth + 1)?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs /= rhs;
                }
                Token::Percent => {
                    let _ = self.advance();
                    let rhs = self.parse_unary(depth + 1)?;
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

    fn parse_unary(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_RECURSION_DEPTH {
            return None;
        }
        match self.peek() {
            Some(Token::Minus) => {
                let _ = self.advance();
                let val = self.parse_unary(depth + 1)?;
                Some(-val)
            }
            Some(Token::Plus) => {
                let _ = self.advance();
                self.parse_unary(depth + 1)
            }
            _ => self.parse_power(depth + 1),
        }
    }

    fn parse_power(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_RECURSION_DEPTH {
            return None;
        }
        let base = self.parse_postfix(depth + 1)?;
        if self.peek() == Some(Token::Caret) {
            let _ = self.advance();
            let exp = self.parse_unary(depth + 1)?;
            let out = base.powf(exp);
            if !out.is_finite() {
                return None;
            }
            return Some(out);
        }
        Some(base)
    }

    fn parse_postfix(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_RECURSION_DEPTH {
            return None;
        }
        let mut val = self.parse_primary(depth + 1)?;
        while self.peek() == Some(Token::Percent) {
            let next_starts_rhs =
                matches!(self.peek_next(), Some(Token::Number(_) | Token::LParen));
            if next_starts_rhs {
                break;
            }
            let _ = self.advance();
            val /= 100.0;
        }
        Some(val)
    }

    fn parse_primary(&mut self, depth: usize) -> Option<f64> {
        if depth > MAX_RECURSION_DEPTH {
            return None;
        }
        match self.advance()? {
            Token::Number(n) => Some(n),
            Token::LParen => {
                let val = self.parse_expr(depth + 1)?;
                if self.advance() != Some(Token::RParen) {
                    return None;
                }
                Some(val)
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LengthUnit {
    Cm,
    In,
    Ft,
    M,
    Km,
    Mi,
}

impl LengthUnit {
    const fn to_meters_factor(self) -> f64 {
        match self {
            Self::Cm => 0.01,
            Self::In => 0.0254,
            Self::Ft => 0.3048,
            Self::M => 1.0,
            Self::Km => 1000.0,
            Self::Mi => 1609.344,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Cm => "cm",
            Self::In => "in",
            Self::Ft => "ft",
            Self::M => "m",
            Self::Km => "km",
            Self::Mi => "mi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MassUnit {
    G,
    Kg,
    Oz,
    Lb,
}

impl MassUnit {
    const fn to_grams_factor(self) -> f64 {
        match self {
            Self::G => 1.0,
            Self::Kg => 1000.0,
            Self::Oz => 28.349_523_125,
            Self::Lb => 453.592_37,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::G => "g",
            Self::Kg => "kg",
            Self::Oz => "oz",
            Self::Lb => "lb",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TempUnit {
    C,
    F,
    K,
}

impl TempUnit {
    const fn label(self) -> &'static str {
        match self {
            Self::C => "°C",
            Self::F => "°F",
            Self::K => "K",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Length(LengthUnit),
    Mass(MassUnit),
    Temp(TempUnit),
}

impl Unit {
    fn parse(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        let normalized = lower.strip_prefix('°').unwrap_or(&lower);
        match normalized {
            "cm" | "centimeter" | "centimeters" => Some(Self::Length(LengthUnit::Cm)),
            "in" | "inch" | "inches" => Some(Self::Length(LengthUnit::In)),
            "ft" | "foot" | "feet" => Some(Self::Length(LengthUnit::Ft)),
            "m" | "meter" | "meters" => Some(Self::Length(LengthUnit::M)),
            "km" | "kilometer" | "kilometers" => Some(Self::Length(LengthUnit::Km)),
            "mi" | "mile" | "miles" => Some(Self::Length(LengthUnit::Mi)),
            "g" | "gram" | "grams" => Some(Self::Mass(MassUnit::G)),
            "kg" | "kilogram" | "kilograms" => Some(Self::Mass(MassUnit::Kg)),
            "oz" | "ounce" | "ounces" => Some(Self::Mass(MassUnit::Oz)),
            "lb" | "lbs" | "pound" | "pounds" => Some(Self::Mass(MassUnit::Lb)),
            "c" | "celsius" => Some(Self::Temp(TempUnit::C)),
            "f" | "fahrenheit" => Some(Self::Temp(TempUnit::F)),
            "k" | "kelvin" => Some(Self::Temp(TempUnit::K)),
            _ => None,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Length(u) => u.label(),
            Self::Mass(u) => u.label(),
            Self::Temp(u) => u.label(),
        }
    }
}

fn evaluate_conversion(input: &str) -> Option<CalcResult> {
    let words: Vec<&str> = input.split_whitespace().collect();
    if words.len() < 3 {
        return None;
    }

    let to_str = *words.last()?;
    let connector = words.get(words.len().checked_sub(2)?)?;
    if !connector.eq_ignore_ascii_case("to") && !connector.eq_ignore_ascii_case("in") {
        return None;
    }
    let to_unit = Unit::parse(to_str)?;

    let prefix_words = words.get(..words.len().checked_sub(2)?)?;
    let (expr_str, from_unit) = split_expr_and_unit(prefix_words)?;

    let value = eval_number_or_expr(&expr_str)?;
    let converted = convert_unit(value, from_unit, to_unit)?;
    let formatted = format_number(converted)?;

    Some(CalcResult {
        expression: input.to_owned(),
        value: format!("{formatted} {}", to_unit.label()),
    })
}

fn split_expr_and_unit(words: &[&str]) -> Option<(String, Unit)> {
    let last = *words.last()?;
    if let Some(unit) = Unit::parse(last) {
        let expr_words = words.get(..words.len().checked_sub(1)?)?;
        if expr_words.is_empty() {
            return None;
        }
        return Some((expr_words.join(" "), unit));
    }

    let unit_start = last.find(|ch: char| ch.is_alphabetic() || ch == '°')?;
    let (num_part, unit_part) = last.split_at(unit_start);
    if num_part.is_empty() {
        return None;
    }
    let unit = Unit::parse(unit_part)?;
    let mut expr_parts: Vec<&str> = words.get(..words.len().checked_sub(1)?)?.to_vec();
    expr_parts.push(num_part);
    Some((expr_parts.join(" "), unit))
}

fn eval_number_or_expr(expr: &str) -> Option<f64> {
    let tokens = tokenize(expr)?;
    let mut parser = Parser::new(&tokens);
    let val = parser.parse_expr(0)?;
    if parser.peek().is_some() || !val.is_finite() {
        return None;
    }
    Some(val)
}

fn convert_unit(value: f64, from: Unit, to: Unit) -> Option<f64> {
    let result = match (from, to) {
        (Unit::Length(a), Unit::Length(b)) => value * a.to_meters_factor() / b.to_meters_factor(),
        (Unit::Mass(a), Unit::Mass(b)) => value * a.to_grams_factor() / b.to_grams_factor(),
        (Unit::Temp(a), Unit::Temp(b)) => {
            let celsius = match a {
                TempUnit::C => value,
                TempUnit::F => (value - 32.0) * 5.0 / 9.0,
                TempUnit::K => value - 273.15,
            };
            match b {
                TempUnit::C => celsius,
                TempUnit::F => celsius * 9.0 / 5.0 + 32.0,
                TempUnit::K => celsius + 273.15,
            }
        }
        _ => return None,
    };
    if result.is_finite() {
        Some(result)
    } else {
        None
    }
}

fn format_number(raw: f64) -> Option<String> {
    if !raw.is_finite() {
        return None;
    }
    let normalized = if raw == 0.0 || raw.abs() < 1e-12 {
        0.0
    } else {
        raw
    };

    let formatted = format!("{normalized:.6}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        Some("0".to_owned())
    } else {
        Some(trimmed.to_owned())
    }
}

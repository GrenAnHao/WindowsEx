// ---------------------------------------------------------------------------
// Safe Recursive-Descent Calculator (`evaluate_calculator`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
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
}

fn tokenize_calc(input: &str) -> Option<Vec<Token>> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'+' => {
                tokens.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                tokens.push(Token::Minus);
                i += 1;
            }
            b'*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            b'/' => {
                tokens.push(Token::Slash);
                i += 1;
            }
            b'%' => {
                tokens.push(Token::Percent);
                i += 1;
            }
            b'^' => {
                tokens.push(Token::Caret);
                i += 1;
            }
            b'(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            b')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            b'0'..=b'9' | b'.' => {
                let start = i;
                let mut seen_dot = false;
                let mut seen_digit = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'0'..=b'9' => {
                            seen_digit = true;
                            i += 1;
                        }
                        b'.' if !seen_dot => {
                            seen_dot = true;
                            i += 1;
                        }
                        _ => break,
                    }
                }
                if !seen_digit {
                    return None;
                }
                let num: f64 = input[start..i].parse().ok()?;
                if !num.is_finite() {
                    return None;
                }
                tokens.push(Token::Number(num));
            }
            _ => return None,
        }
    }

    (!tokens.is_empty()).then_some(tokens)
}

struct CalcParser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
    has_binary_op: bool,
}

impl<'a> CalcParser<'a> {
    const MAX_DEPTH: usize = 64;

    fn peek(&self) -> Option<Token> {
        self.tokens.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(op) = self.peek() {
            match op {
                Token::Plus => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    lhs += self.parse_term()?;
                }
                Token::Minus => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
            if !lhs.is_finite() {
                return None;
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_unary()?;
        while let Some(op) = self.peek() {
            match op {
                Token::Star => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    lhs *= self.parse_unary()?;
                }
                Token::Slash => {
                    self.pos += 1;
                    self.has_binary_op = true;
                    let rhs = self.parse_unary()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs /= rhs;
                }
                Token::Percent => {
                    self.pos += 1;
                    self.has_binary_op = true;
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
        if self.depth >= Self::MAX_DEPTH {
            return None;
        }
        match self.peek() {
            Some(Token::Plus) => {
                self.pos += 1;
                self.depth += 1;
                let v = self.parse_unary()?;
                self.depth -= 1;
                Some(v)
            }
            Some(Token::Minus) => {
                self.pos += 1;
                self.depth += 1;
                let v = self.parse_unary()?;
                self.depth -= 1;
                Some(-v)
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_primary()?;
        if self.peek() == Some(Token::Caret) {
            self.pos += 1;
            self.has_binary_op = true;
            if self.depth >= Self::MAX_DEPTH {
                return None;
            }
            self.depth += 1;
            let exp = self.parse_unary()?;
            self.depth -= 1;
            let res = base.powf(exp);
            if !res.is_finite() {
                return None;
            }
            Some(res)
        } else {
            Some(base)
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            Token::Number(n) => {
                self.pos += 1;
                Some(n)
            }
            Token::LParen => {
                if self.depth >= Self::MAX_DEPTH {
                    return None;
                }
                self.pos += 1;
                self.depth += 1;
                let val = self.parse_expr()?;
                self.depth -= 1;
                if self.peek() != Some(Token::RParen) {
                    return None;
                }
                self.pos += 1;
                Some(val)
            }
            _ => None,
        }
    }
}

/// Evaluates a safe arithmetic expression (`+ - * / % ^`, unary `-`, parentheses, decimals)
/// and formats the result cleanly (e.g. `"128 * 4.5"` -> `Some("576")`).
///
/// Requires at least one binary operator so plain numbers like `"2026"` don't trigger noise.
pub fn evaluate_calculator(expr: &str) -> Option<String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tokens = tokenize_calc(trimmed)?;
    let mut parser = CalcParser {
        tokens: &tokens,
        pos: 0,
        depth: 0,
        has_binary_op: false,
    };
    let mut value = parser.parse_expr()?;
    if parser.pos != tokens.len() || !parser.has_binary_op || !value.is_finite() {
        return None;
    }

    if value.abs() < 1e-12 {
        value = 0.0;
    }

    let rounded = value.round();
    if (value - rounded).abs() < 1e-9 && rounded.abs() < 9e15 {
        Some(format!("{}", rounded as i64))
    } else {
        let formatted = format!("{value:.8}");
        let trimmed_zeros = formatted.trim_end_matches('0').trim_end_matches('.');
        Some(trimmed_zeros.to_string())
    }
}

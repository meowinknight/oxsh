//! Integer arithmetic for `$((...))`, as a small precedence-climbing parser.
//!
//! Supports `+ - * / % **`, comparisons, `== !=`, `&& || !`, bitwise `& | ^ ~ << >>`,
//! the ternary `a ? b : c`, parentheses, decimal/hex/octal numbers, and bare variable
//! names (an unset or non-numeric variable counts as 0).

pub fn eval(src: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Result<i64, String> {
    let toks = tokenize(src)?;
    let mut p = Arith { toks, i: 0, lookup };
    if p.toks.is_empty() {
        return Ok(0);
    }
    let v = p.ternary()?;
    if p.i < p.toks.len() {
        return Err(format!("arithmetic: unexpected '{}'", p.toks[p.i].text()));
    }
    Ok(v)
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(i64),
    Name(String),
    Op(&'static str),
}

impl Tok {
    fn text(&self) -> String {
        match self {
            Tok::Num(n) => n.to_string(),
            Tok::Name(s) => s.clone(),
            Tok::Op(o) => o.to_string(),
        }
    }
}

const OPS: &[&str] = &[
    "**", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+", "-", "*", "/", "%", "<", ">", "&", "|", "^", "!", "~",
    "(", ")", "?", ":",
];

fn parse_number(s: &str) -> Result<i64, String> {
    let r = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        i64::from_str_radix(h, 16)
    } else if s.len() > 1 && s.starts_with('0') {
        i64::from_str_radix(&s[1..], 8)
    } else {
        s.parse()
    };
    r.map_err(|_| format!("arithmetic: bad number '{s}'"))
}

fn tokenize(src: &str) -> Result<Vec<Tok>, String> {
    let c: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    'outer: while i < c.len() {
        if c[i].is_whitespace() {
            i += 1;
            continue;
        }
        if c[i].is_ascii_digit() {
            let s = i;
            while i < c.len() && c[i].is_ascii_alphanumeric() {
                i += 1;
            }
            out.push(Tok::Num(parse_number(&c[s..i].iter().collect::<String>())?));
            continue;
        }
        if c[i] == '_' || c[i].is_ascii_alphabetic() {
            let s = i;
            while i < c.len() && (c[i] == '_' || c[i].is_ascii_alphanumeric()) {
                i += 1;
            }
            out.push(Tok::Name(c[s..i].iter().collect()));
            continue;
        }
        for op in OPS {
            let oc: Vec<char> = op.chars().collect();
            if c[i..].starts_with(&oc) {
                out.push(Tok::Op(op));
                i += oc.len();
                continue 'outer;
            }
        }
        return Err(format!("arithmetic: unexpected character '{}'", c[i]));
    }
    Ok(out)
}

struct Arith<'a> {
    toks: Vec<Tok>,
    i: usize,
    lookup: &'a dyn Fn(&str) -> Option<String>,
}

/// Binary operators by precedence, lowest first.
const LEVELS: &[&[&str]] = &[
    &["||"],
    &["&&"],
    &["|"],
    &["^"],
    &["&"],
    &["==", "!="],
    &["<", "<=", ">", ">="],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];

impl Arith<'_> {
    fn peek_op(&self) -> Option<&'static str> {
        match self.toks.get(self.i) {
            Some(Tok::Op(o)) => Some(o),
            _ => None,
        }
    }

    fn ternary(&mut self) -> Result<i64, String> {
        let cond = self.binary(0)?;
        if self.peek_op() == Some("?") {
            self.i += 1;
            let a = self.ternary()?;
            if self.peek_op() != Some(":") {
                return Err("arithmetic: expected ':'".into());
            }
            self.i += 1;
            let b = self.ternary()?;
            return Ok(if cond != 0 { a } else { b });
        }
        Ok(cond)
    }

    fn binary(&mut self, level: usize) -> Result<i64, String> {
        if level == LEVELS.len() {
            return self.power();
        }
        let mut lhs = self.binary(level + 1)?;
        while let Some(op) = self.peek_op() {
            if !LEVELS[level].contains(&op) {
                break;
            }
            self.i += 1;
            let rhs = self.binary(level + 1)?;
            lhs = apply(op, lhs, rhs)?;
        }
        Ok(lhs)
    }

    fn power(&mut self) -> Result<i64, String> {
        let base = self.unary()?;
        if self.peek_op() == Some("**") {
            self.i += 1;
            let exp = self.power()?; // right-associative
            if exp < 0 {
                return Err("arithmetic: negative exponent".into());
            }
            return u32::try_from(exp)
                .ok()
                .and_then(|e| base.checked_pow(e))
                .ok_or_else(|| format!("{base} ** {exp}: result too large"));
        }
        Ok(base)
    }

    fn unary(&mut self) -> Result<i64, String> {
        match self.peek_op() {
            Some("-") => {
                self.i += 1;
                Ok(self.unary()?.wrapping_neg())
            }
            Some("+") => {
                self.i += 1;
                self.unary()
            }
            Some("!") => {
                self.i += 1;
                Ok((self.unary()? == 0) as i64)
            }
            Some("~") => {
                self.i += 1;
                Ok(!self.unary()?)
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Result<i64, String> {
        let tok = self.toks.get(self.i).cloned();
        self.i += 1;
        match tok {
            Some(Tok::Num(n)) => Ok(n),
            Some(Tok::Name(name)) => {
                let v = (self.lookup)(&name).unwrap_or_default();
                let v = v.trim();
                if v.is_empty() { Ok(0) } else { parse_number(v).or(Ok(0)) }
            }
            Some(Tok::Op("(")) => {
                let v = self.ternary()?;
                if self.peek_op() != Some(")") {
                    return Err("arithmetic: expected ')'".into());
                }
                self.i += 1;
                Ok(v)
            }
            Some(t) => Err(format!("arithmetic: unexpected '{}'", t.text())),
            None => Err("arithmetic: unexpected end of expression".into()),
        }
    }
}

fn apply(op: &str, a: i64, b: i64) -> Result<i64, String> {
    Ok(match op {
        "+" => a.wrapping_add(b),
        "-" => a.wrapping_sub(b),
        "*" => a.wrapping_mul(b),
        "/" | "%" if b == 0 => return Err("arithmetic: division by zero".into()),
        "/" => a.wrapping_div(b),
        "%" => a.wrapping_rem(b),
        "<<" => a.wrapping_shl(b as u32),
        ">>" => a.wrapping_shr(b as u32),
        "<" => (a < b) as i64,
        "<=" => (a <= b) as i64,
        ">" => (a > b) as i64,
        ">=" => (a >= b) as i64,
        "==" => (a == b) as i64,
        "!=" => (a != b) as i64,
        "&" => a & b,
        "|" => a | b,
        "^" => a ^ b,
        "&&" => (a != 0 && b != 0) as i64,
        "||" => (a != 0 || b != 0) as i64,
        _ => unreachable!(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &str) -> i64 {
        eval(s, &|n| if n == "x" { Some("5".into()) } else { None }).unwrap()
    }

    #[test]
    fn arithmetic() {
        assert_eq!(ev("1 + 2 * 3"), 7);
        assert_eq!(ev("(1 + 2) * 3"), 9);
        assert_eq!(ev("2 ** 3 ** 2"), 512);
        assert_eq!(ev("-x + 1"), -4);
        assert_eq!(ev("x > 3 && x < 10"), 1);
        assert_eq!(ev("unset + 1"), 1);
        assert_eq!(ev("0x10 + 010"), 24);
        assert_eq!(ev("7 % 3"), 1);
        assert_eq!(ev("x == 5 ? 10 : 20"), 10);
        assert_eq!(ev("!0"), 1);
        assert_eq!(ev("1 << 4 | 1"), 17);
        assert_eq!(ev(""), 0);
        assert!(eval("1 / 0", &|_| None).is_err());
        assert!(eval("1 +", &|_| None).is_err());
        assert!(eval("1 $ 2", &|_| None).is_err());
    }
}

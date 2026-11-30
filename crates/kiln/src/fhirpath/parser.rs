//! FHIRPath lexer and Pratt parser.

use rust_decimal::Decimal;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Ident(String),
    Delimited(String), // `x`
    Str(String),
    Num(String),
    Long(String),
    DateTime(String), // after '@'
    Ext(String),      // %name
    Sym(&'static str),
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub pos: usize,
}

#[derive(Debug, Clone)]
pub struct ParseError {
    pub msg: String,
    pub pos: usize,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (at character {})", self.msg, self.pos + 1)
    }
}

const SYMS: &[&str] = &[
    "<=", ">=", "!=", "!~", "(", ")", "[", "]", "{", "}", ".", ",", "+", "-", "*", "/", "&", "|",
    "=", "~", "<", ">", "$",
];

pub fn lex(src: &str) -> Result<Vec<Token>, ParseError> {
    let b: Vec<char> = src.chars().collect();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < b.len() && b[i + 1] == '/' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && i + 1 < b.len() && b[i + 1] == '*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            if i + 1 >= b.len() {
                return Err(ParseError {
                    msg: "Unterminated comment".into(),
                    pos: i,
                });
            }
            i += 2;
            continue;
        }
        let start = i;
        if c.is_ascii_alphabetic() || c == '_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            out.push(Token {
                tok: Tok::Ident(b[start..i].iter().collect()),
                pos: start,
            });
            continue;
        }
        if c.is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < b.len() && b[i] == '.' && b[i + 1].is_ascii_digit() {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let text: String = b[start..i].iter().collect();
            if i < b.len() && b[i] == 'L' && !text.contains('.') {
                i += 1;
                out.push(Token {
                    tok: Tok::Long(text),
                    pos: start,
                });
            } else {
                out.push(Token {
                    tok: Tok::Num(text),
                    pos: start,
                });
            }
            continue;
        }
        if c == '\'' || c == '`' {
            let q = c;
            i += 1;
            let mut s = String::new();
            loop {
                if i >= b.len() {
                    return Err(ParseError {
                        msg: "Unterminated string".into(),
                        pos: start,
                    });
                }
                let ch = b[i];
                if ch == q {
                    i += 1;
                    break;
                }
                if ch == '\\' {
                    i += 1;
                    if i >= b.len() {
                        return Err(ParseError {
                            msg: "Unterminated string".into(),
                            pos: start,
                        });
                    }
                    match b[i] {
                        '\'' => s.push('\''),
                        '"' => s.push('"'),
                        '`' => s.push('`'),
                        '\\' => s.push('\\'),
                        '/' => s.push('/'),
                        'f' => s.push('\u{c}'),
                        'n' => s.push('\n'),
                        'r' => s.push('\r'),
                        't' => s.push('\t'),
                        'u' => {
                            if i + 4 >= b.len() {
                                return Err(ParseError {
                                    msg: "Bad unicode escape".into(),
                                    pos: i,
                                });
                            }
                            let hex: String = b[i + 1..i + 5].iter().collect();
                            if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                                return Err(ParseError {
                                    msg: "Bad unicode escape".into(),
                                    pos: i,
                                });
                            }
                            let cp = u32::from_str_radix(&hex, 16).map_err(|_| ParseError {
                                msg: "Bad unicode escape".into(),
                                pos: i,
                            })?;
                            s.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                            i += 4;
                        }
                        other => {
                            return Err(ParseError {
                                msg: format!("Invalid escape \\{other}"),
                                pos: i,
                            })
                        }
                    }
                    i += 1;
                    continue;
                }
                s.push(ch);
                i += 1;
            }
            out.push(Token {
                tok: if q == '\'' {
                    Tok::Str(s)
                } else {
                    Tok::Delimited(s)
                },
                pos: start,
            });
            continue;
        }
        if c == '@' {
            i += 1;
            let s0 = i;
            while i < b.len()
                && (b[i].is_ascii_alphanumeric()
                    || matches!(b[i], '-' | ':' | '.' | '+' | 'T' | 'Z'))
            {
                // a '.' must be followed by a digit to be part of the literal
                if b[i] == '.' && !(i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
                    break;
                }
                // '+' / '-' only valid inside time zone after T
                i += 1;
            }
            out.push(Token {
                tok: Tok::DateTime(b[s0..i].iter().collect()),
                pos: start,
            });
            continue;
        }
        if c == '%' {
            i += 1;
            if i < b.len() && (b[i] == '`' || b[i] == '\'') {
                let q = b[i];
                i += 1;
                let s0 = i;
                while i < b.len() && b[i] != q {
                    i += 1;
                }
                if i >= b.len() {
                    return Err(ParseError {
                        msg: "Unterminated constant".into(),
                        pos: start,
                    });
                }
                out.push(Token {
                    tok: Tok::Ext(b[s0..i].iter().collect()),
                    pos: start,
                });
                i += 1;
            } else {
                let s0 = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '_' || b[i] == '-') {
                    i += 1;
                }
                if i == s0 {
                    return Err(ParseError {
                        msg: "Expected constant name after %".into(),
                        pos: start,
                    });
                }
                out.push(Token {
                    tok: Tok::Ext(b[s0..i].iter().collect()),
                    pos: start,
                });
            }
            continue;
        }
        let mut matched = false;
        for s in SYMS {
            let sc: Vec<char> = s.chars().collect();
            if b[i..].starts_with(&sc) {
                out.push(Token {
                    tok: Tok::Sym(s),
                    pos: start,
                });
                i += sc.len();
                matched = true;
                break;
            }
        }
        if !matched {
            return Err(ParseError {
                msg: format!("Unexpected character '{c}'"),
                pos: i,
            });
        }
    }
    out.push(Token {
        tok: Tok::Eof,
        pos: b.len(),
    });
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Mul,
    Div,
    IntDiv,
    Mod,
    Add,
    Sub,
    Concat,
    Union,
    Lt,
    Gt,
    Le,
    Ge,
    Eq,
    Ne,
    Equiv,
    NotEquiv,
    In,
    Contains,
    And,
    Or,
    Xor,
    Implies,
}

#[derive(Debug, Clone)]
pub enum Literal {
    Empty,
    Bool(bool),
    Str(String),
    Int(i64),
    Long(i64),
    Dec(Decimal),
    Date(String),
    DateTime(String),
    Time(String),
    Quantity(Decimal, String),
}

#[derive(Debug, Clone)]
pub struct TypeSpec {
    pub namespace: Option<String>,
    pub name: String,
}

#[derive(Debug, Clone)]
pub enum Expr {
    Lit(Literal),
    /// Identifier evaluated against the focus (member access, or type name at path start).
    Ident(String),
    /// base.member
    Member(Box<Expr>, String),
    /// base.func(args) (base None = applied to $this / focus)
    Func(Option<Box<Expr>>, String, Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    Neg(Box<Expr>),
    Pos(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
    Is(Box<Expr>, TypeSpec),
    As(Box<Expr>, TypeSpec),
    Var(String),
    This,
    IndexVar,
    Total,
}

pub struct Parser {
    toks: Vec<Token>,
    i: usize,
}

fn prec(op: BinOp) -> u8 {
    match op {
        BinOp::Implies => 1,
        BinOp::Or | BinOp::Xor => 2,
        BinOp::And => 3,
        BinOp::In | BinOp::Contains => 4,
        BinOp::Eq | BinOp::Ne | BinOp::Equiv | BinOp::NotEquiv => 5,
        BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => 6,
        BinOp::Union => 7,
        // is / as = 8
        BinOp::Add | BinOp::Sub | BinOp::Concat => 9,
        BinOp::Mul | BinOp::Div | BinOp::IntDiv | BinOp::Mod => 10,
    }
}
const IS_AS_PREC: u8 = 8;
const UNARY_PREC: u8 = 11;

impl Parser {
    pub fn new(src: &str) -> Result<Parser, ParseError> {
        Ok(Parser {
            toks: lex(src)?,
            i: 0,
        })
    }
    fn peek(&self) -> &Tok {
        &self.toks[self.i].tok
    }
    fn peek_at(&self, n: usize) -> &Tok {
        &self.toks[(self.i + n).min(self.toks.len() - 1)].tok
    }
    fn pos(&self) -> usize {
        self.toks[self.i].pos
    }
    fn next(&mut self) -> Tok {
        let t = self.toks[self.i].tok.clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        t
    }
    fn err<T>(&self, msg: impl Into<String>) -> Result<T, ParseError> {
        Err(ParseError {
            msg: msg.into(),
            pos: self.pos(),
        })
    }
    fn expect_sym(&mut self, s: &str) -> Result<(), ParseError> {
        if self.peek() == &Tok::Sym(leak(s)) {
            self.next();
            Ok(())
        } else {
            self.err(format!("Expected '{s}' but found {}", self.describe()))
        }
    }
    fn describe(&self) -> String {
        match self.peek() {
            Tok::Eof => "end of expression".into(),
            Tok::Sym(s) => format!("'{s}'"),
            Tok::Ident(s) | Tok::Delimited(s) => format!("'{s}'"),
            Tok::Str(s) => format!("'{s}'"),
            Tok::Num(s) | Tok::Long(s) => s.clone(),
            Tok::DateTime(s) => format!("@{s}"),
            Tok::Ext(s) => format!("%{s}"),
        }
    }

    pub fn parse_all(mut self) -> Result<Expr, ParseError> {
        let e = self.expr(0)?;
        if self.peek() != &Tok::Eof {
            return self.err(format!(
                "Unexpected token {} after end of expression",
                self.describe()
            ));
        }
        Ok(e)
    }

    fn binop(&self) -> Option<BinOp> {
        Some(match self.peek() {
            Tok::Sym("*") => BinOp::Mul,
            Tok::Sym("/") => BinOp::Div,
            Tok::Sym("+") => BinOp::Add,
            Tok::Sym("-") => BinOp::Sub,
            Tok::Sym("&") => BinOp::Concat,
            Tok::Sym("|") => BinOp::Union,
            Tok::Sym("<") => BinOp::Lt,
            Tok::Sym(">") => BinOp::Gt,
            Tok::Sym("<=") => BinOp::Le,
            Tok::Sym(">=") => BinOp::Ge,
            Tok::Sym("=") => BinOp::Eq,
            Tok::Sym("!=") => BinOp::Ne,
            Tok::Sym("~") => BinOp::Equiv,
            Tok::Sym("!~") => BinOp::NotEquiv,
            Tok::Ident(s) => match s.as_str() {
                "div" => BinOp::IntDiv,
                "mod" => BinOp::Mod,
                "in" => BinOp::In,
                "contains" => BinOp::Contains,
                "and" => BinOp::And,
                "or" => BinOp::Or,
                "xor" => BinOp::Xor,
                "implies" => BinOp::Implies,
                _ => return None,
            },
            _ => return None,
        })
    }

    fn expr(&mut self, min_prec: u8) -> Result<Expr, ParseError> {
        let mut lhs = self.unary()?;
        loop {
            // is / as
            if let Tok::Ident(s) = self.peek() {
                if (s == "is" || s == "as")
                    && IS_AS_PREC >= min_prec
                    && !matches!(self.peek_at(1), Tok::Sym("("))
                {
                    let is = s == "is";
                    self.next();
                    let ts = self.type_spec()?;
                    lhs = if is {
                        Expr::Is(Box::new(lhs), ts)
                    } else {
                        Expr::As(Box::new(lhs), ts)
                    };
                    continue;
                }
            }
            let Some(op) = self.binop() else { break };
            let p = prec(op);
            if p < min_prec {
                break;
            }
            self.next();
            let rhs = self.expr(p + 1)?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn type_spec(&mut self) -> Result<TypeSpec, ParseError> {
        let first = match self.next() {
            Tok::Ident(s) | Tok::Delimited(s) => s,
            _ => return self.err("Expected a type name"),
        };
        if self.peek() == &Tok::Sym(".") {
            if let Tok::Ident(_) | Tok::Delimited(_) = self.peek_at(1) {
                self.next();
                let second = match self.next() {
                    Tok::Ident(s) | Tok::Delimited(s) => s,
                    _ => unreachable!(),
                };
                return Ok(TypeSpec {
                    namespace: Some(first),
                    name: second,
                });
            }
        }
        Ok(TypeSpec {
            namespace: None,
            name: first,
        })
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        match self.peek() {
            Tok::Sym("-") => {
                self.next();
                let e = self.expr(UNARY_PREC)?;
                // fold numeric literal
                if let Expr::Lit(l) = &e {
                    match l {
                        Literal::Int(i) => return Ok(Expr::Lit(Literal::Int(-i))),
                        Literal::Long(i) => return Ok(Expr::Lit(Literal::Long(-i))),
                        Literal::Dec(d) => return Ok(Expr::Lit(Literal::Dec(-d))),
                        Literal::Quantity(d, u) => {
                            return Ok(Expr::Lit(Literal::Quantity(-d, u.clone())))
                        }
                        _ => {}
                    }
                }
                Ok(Expr::Neg(Box::new(e)))
            }
            Tok::Sym("+") => {
                self.next();
                let e = self.expr(UNARY_PREC)?;
                Ok(Expr::Pos(Box::new(e)))
            }
            _ => self.postfix(),
        }
    }

    fn postfix(&mut self) -> Result<Expr, ParseError> {
        let mut e = self.term()?;
        loop {
            match self.peek() {
                Tok::Sym(".") => {
                    self.next();
                    let name = match self.next() {
                        Tok::Ident(s) | Tok::Delimited(s) => s,
                        _ => return self.err("Expected identifier after '.'"),
                    };
                    if self.peek() == &Tok::Sym("(") {
                        let args = self.args(&name)?;
                        e = func_or_typeop(Some(e), name, args);
                    } else {
                        e = Expr::Member(Box::new(e), name);
                    }
                }
                Tok::Sym("[") => {
                    self.next();
                    let idx = self.expr(0)?;
                    self.expect_sym("]")?;
                    e = Expr::Index(Box::new(e), Box::new(idx));
                }
                _ => break,
            }
        }
        Ok(e)
    }

    fn args(&mut self, fname: &str) -> Result<Vec<Expr>, ParseError> {
        self.expect_sym("(")?;
        let mut args = Vec::new();
        if self.peek() == &Tok::Sym(")") {
            self.next();
            return Ok(args);
        }
        loop {
            // type-specifier arguments are parsed as plain expressions (identifiers) and interpreted later
            let _ = fname;
            args.push(self.expr(0)?);
            match self.next() {
                Tok::Sym(",") => continue,
                Tok::Sym(")") => break,
                _ => {
                    return Err(ParseError {
                        msg: "Expected ',' or ')' in function arguments".into(),
                        pos: self.toks[self.i.saturating_sub(1)].pos,
                    })
                }
            }
        }
        Ok(args)
    }

    fn term(&mut self) -> Result<Expr, ParseError> {
        let pos = self.pos();
        match self.next() {
            Tok::Num(n) => {
                // quantity?
                let unit = self.unit_after_number();
                if let Some(u) = unit {
                    let d = Decimal::from_str(&n).map_err(|_| ParseError {
                        msg: "Invalid number".into(),
                        pos,
                    })?;
                    return Ok(Expr::Lit(Literal::Quantity(d, u)));
                }
                if n.contains('.') {
                    Ok(Expr::Lit(Literal::Dec(Decimal::from_str(&n).map_err(
                        |_| ParseError {
                            msg: format!("Invalid decimal {n}"),
                            pos,
                        },
                    )?)))
                } else {
                    match n.parse::<i64>() {
                        Ok(i) if i <= i32::MAX as i64 => Ok(Expr::Lit(Literal::Int(i))),
                        Ok(i) => Ok(Expr::Lit(Literal::Int(i))),
                        Err(_) => Ok(Expr::Lit(Literal::Dec(Decimal::from_str(&n).map_err(
                            |_| ParseError {
                                msg: format!("Invalid number {n}"),
                                pos,
                            },
                        )?))),
                    }
                }
            }
            Tok::Long(n) => Ok(Expr::Lit(Literal::Long(n.parse().map_err(|_| {
                ParseError {
                    msg: format!("Invalid long {n}"),
                    pos,
                }
            })?))),
            Tok::Str(s) => Ok(Expr::Lit(Literal::Str(s))),
            Tok::DateTime(s) => parse_date_literal(&s).map(Expr::Lit).ok_or(ParseError {
                msg: format!("Invalid date/time literal @{s}"),
                pos,
            }),
            Tok::Ext(name) => Ok(Expr::Var(name)),
            Tok::Sym("(") => {
                let e = self.expr(0)?;
                self.expect_sym(")")?;
                Ok(e)
            }
            Tok::Sym("{") => {
                self.expect_sym("}")?;
                Ok(Expr::Lit(Literal::Empty))
            }
            Tok::Sym("$") => match self.next() {
                Tok::Ident(s) if s == "this" => Ok(Expr::This),
                Tok::Ident(s) if s == "index" => Ok(Expr::IndexVar),
                Tok::Ident(s) if s == "total" => Ok(Expr::Total),
                _ => Err(ParseError {
                    msg: "Unknown special variable".into(),
                    pos,
                }),
            },
            Tok::Ident(s) if (s == "true" || s == "false") && self.peek() != &Tok::Sym("(") => {
                Ok(Expr::Lit(Literal::Bool(s == "true")))
            }
            Tok::Ident(s) | Tok::Delimited(s) => {
                if self.peek() == &Tok::Sym("(") {
                    let args = self.args(&s)?;
                    Ok(func_or_typeop(None, s, args))
                } else {
                    Ok(Expr::Ident(s))
                }
            }
            Tok::Eof => Err(ParseError {
                msg: "Unexpected end of expression".into(),
                pos,
            }),
            t => Err(ParseError {
                msg: format!("Unexpected token {:?}", t),
                pos,
            }),
        }
    }

    fn unit_after_number(&mut self) -> Option<String> {
        match self.peek().clone() {
            Tok::Str(u) => {
                self.next();
                Some(u)
            }
            Tok::Ident(w) => {
                let cal = [
                    "year",
                    "years",
                    "month",
                    "months",
                    "week",
                    "weeks",
                    "day",
                    "days",
                    "hour",
                    "hours",
                    "minute",
                    "minutes",
                    "second",
                    "seconds",
                    "millisecond",
                    "milliseconds",
                ];
                if cal.contains(&w.as_str()) {
                    self.next();
                    Some(w.trim_end_matches('s').to_string())
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

fn func_or_typeop(base: Option<Expr>, name: String, args: Vec<Expr>) -> Expr {
    Expr::Func(base.map(Box::new), name, args)
}

fn leak(s: &str) -> &'static str {
    SYMS.iter().find(|x| **x == s).copied().unwrap_or("")
}

/// Parse an FHIRPath date/time literal body (text after '@').
pub fn parse_date_literal(s: &str) -> Option<Literal> {
    if let Some(t) = s.strip_prefix('T') {
        crate::fhirpath::value::DT::parse_time(t)?;
        return Some(Literal::Time(t.to_string()));
    }
    if s.contains('T') {
        let body = s.trim_end_matches('T');
        if body.len() < s.len() && !s[..s.len() - 1].contains('T') {
            // "@2015T" or "@2015-02-04T": a dateTime with date precision
            crate::fhirpath::value::DT::parse_date(body)?;
            return Some(Literal::DateTime(body.to_string()));
        }
        crate::fhirpath::value::DT::parse_datetime(s)?;
        return Some(Literal::DateTime(s.to_string()));
    }
    crate::fhirpath::value::DT::parse_date(s)?;
    Some(Literal::Date(s.to_string()))
}

pub fn parse(src: &str) -> Result<Expr, ParseError> {
    Parser::new(src)?.parse_all()
}

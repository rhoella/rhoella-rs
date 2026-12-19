//! MessageFormat 2 — the v1 core subset (rhoella/rhoella#269).
//!
//! MF2 sits BESIDE the Fluent engine: separate entry points, no change
//! to the Fluent path. The v1 subset covers the issue's scope — a
//! pattern grammar with `.input` / `.local` declarations, placeholders
//! and a function registry:
//!
//!   * simple messages: a pattern of text, escapes (`\\ \{ \| \}`) and
//!     placeholders;
//!   * expressions: `{ $var }`, `{ |quoted literal| }`, `{ 42 }`,
//!     `{ $var :function opt=value }` and the `ns:name` function form;
//!   * complex messages: `.input {$var}` / `.input {$var :fn}` /
//!     `.local $x = {expr}` declarations and the `{{ pattern }}` body;
//!   * a function registry mapped to the engine's functions:
//!     `:number` -> NUMBER (locale-aware), `:string` -> identity,
//!     `:spellout` -> SPELLOUT, `:ordinal` -> ORDINAL;
//!   * fallbacks: an unresolved variable renders the placeholder's
//!     canonical form `{$name}`; an unknown function or a function's
//!     argument error renders the placeholder source unchanged.
//!
//! Out of scope for v1 (see the rhoella gem's docs/messageformat2.md):
//! `.match` selection and plural arms, the `:currency` / `:date` /
//! `:time` functions, and bidi isolation.

use std::collections::HashMap;

use crate::{number_function, ordinal_function, spellout_function, FluentError};

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Operand {
    Variable(String),
    Literal(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2OptionValue {
    Literal(String),
    Variable(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Expr {
    pub operand: Mf2Operand,
    pub function: Option<String>,
    pub options: Vec<(String, Mf2OptionValue)>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Declaration {
    Input(Mf2Expr),
    Local(String, Mf2Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Element {
    Text(String),
    Expr(Mf2Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Message {
    pub declarations: Vec<Mf2Declaration>,
    pub pattern: Vec<Mf2Element>,
}

fn syntax(message: impl Into<String>) -> FluentError {
    FluentError::Parse(format!("mf2: {}", message.into()))
}

struct Parser<'a> {
    source: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.source[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.pos += 1;
        }
    }

    fn declaration_ahead(&self) -> bool {
        self.rest().starts_with(".input") || self.rest().starts_with(".local")
    }

    fn parse_ident(&mut self) -> Result<String, FluentError> {
        let mut end = self.pos;
        for (i, ch) in self.rest().char_indices() {
            let ok = if i == 0 {
                ch.is_ascii_alphabetic() || ch == '_'
            } else {
                ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
            };
            if !ok {
                break;
            }
            end = self.pos + i + ch.len_utf8();
        }
        if end == self.pos {
            return Err(syntax(format!("expected an identifier at {}", self.pos)));
        }
        let ident = self.source[self.pos..end].to_string();
        self.pos = end;
        Ok(ident)
    }

    fn parse_name(&mut self) -> Result<String, FluentError> {
        let first = self.parse_ident()?;
        if self.peek() == Some(':') {
            self.pos += 1;
            let second = self.parse_ident()?;
            Ok(format!("{first}:{second}"))
        } else {
            Ok(first)
        }
    }

    fn parse_number(&mut self) -> Option<String> {
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let mut i = 0;
        if i < bytes.len() && bytes[i] == b'-' {
            i += 1;
        }
        let int_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == int_start {
            return None;
        }
        if i < bytes.len() && bytes[i] == b'.' {
            let frac_start = i + 1;
            let mut j = frac_start;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j > frac_start {
                i = j;
            }
        }
        let text = rest[..i].to_string();
        self.pos += i;
        Some(text)
    }

    fn parse_quoted_literal(&mut self) -> Result<String, FluentError> {
        self.pos += 1; // |
        let mut out = String::new();
        loop {
            match self.bump() {
                None => return Err(syntax("unterminated quoted literal")),
                Some('|') => return Ok(out),
                Some('\\') => match self.bump() {
                    Some(c @ ('\\' | '{' | '|' | '}')) => out.push(c),
                    _ => return Err(syntax("invalid escape in a quoted literal")),
                },
                Some(c) => out.push(c),
            }
        }
    }

    fn parse_operand(&mut self) -> Result<Mf2Operand, FluentError> {
        match self.peek() {
            Some('$') => {
                self.pos += 1;
                Ok(Mf2Operand::Variable(self.parse_ident()?))
            }
            Some('|') => Ok(Mf2Operand::Literal(self.parse_quoted_literal()?)),
            _ => match self.parse_number() {
                Some(number) => Ok(Mf2Operand::Literal(number)),
                None => Err(syntax(format!("expected an operand at {}", self.pos))),
            },
        }
    }

    fn parse_option_value(&mut self) -> Result<Mf2OptionValue, FluentError> {
        match self.peek() {
            Some('|') => Ok(Mf2OptionValue::Literal(self.parse_quoted_literal()?)),
            Some('$') => {
                self.pos += 1;
                Ok(Mf2OptionValue::Variable(self.parse_ident()?))
            }
            _ => {
                if let Some(number) = self.parse_number() {
                    return Ok(Mf2OptionValue::Literal(number));
                }
                Ok(Mf2OptionValue::Literal(self.parse_ident()?))
            }
        }
    }

    fn parse_expression(&mut self) -> Result<Mf2Expr, FluentError> {
        let start = self.pos;
        self.pos += 1; // {
        self.skip_ws();
        let operand = self.parse_operand()?;
        self.skip_ws();
        let mut function = None;
        let mut options = Vec::new();
        if self.peek() == Some(':') {
            self.pos += 1;
            function = Some(self.parse_name()?);
            loop {
                self.skip_ws();
                if self.pos >= self.source.len() || self.peek() == Some('}') {
                    break;
                }
                let option = self.parse_ident()?;
                self.skip_ws();
                if self.bump() != Some('=') {
                    return Err(syntax(format!("expected = after option {option}")));
                }
                self.skip_ws();
                options.push((option, self.parse_option_value()?));
            }
        }
        self.skip_ws();
        if self.bump() != Some('}') {
            return Err(syntax(format!("unclosed expression at {start}")));
        }
        let source = self.source[start..self.pos].to_string();
        Ok(Mf2Expr {
            operand,
            function,
            options,
            source,
        })
    }

    fn parse_declaration(&mut self) -> Result<Mf2Declaration, FluentError> {
        if self.rest().starts_with(".input") {
            self.pos += 6;
            self.skip_ws();
            if self.peek() != Some('{') {
                return Err(syntax("expected { after .input"));
            }
            let expr = self.parse_expression()?;
            if !matches!(expr.operand, Mf2Operand::Variable(_)) {
                return Err(syntax(".input requires a variable expression"));
            }
            Ok(Mf2Declaration::Input(expr))
        } else {
            self.pos += 6;
            self.skip_ws();
            if self.bump() != Some('$') {
                return Err(syntax("expected a $variable after .local"));
            }
            let name = self.parse_ident()?;
            self.skip_ws();
            if self.bump() != Some('=') {
                return Err(syntax("expected = after the local variable"));
            }
            self.skip_ws();
            if self.peek() != Some('{') {
                return Err(syntax("expected { after ="));
            }
            Ok(Mf2Declaration::Local(name, self.parse_expression()?))
        }
    }

    fn parse_pattern(&mut self, quoted: bool) -> Result<Vec<Mf2Element>, FluentError> {
        let mut elements = Vec::new();
        let mut buffer = String::new();
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.pos += 1;
                match self.bump() {
                    Some(e @ ('\\' | '{' | '|' | '}')) => buffer.push(e),
                    _ => return Err(syntax("invalid escape")),
                }
            } else if quoted && self.rest().starts_with("}}") {
                self.pos += 2;
                if !buffer.is_empty() {
                    elements.push(Mf2Element::Text(std::mem::take(&mut buffer)));
                }
                return Ok(elements);
            } else if c == '{' {
                if !buffer.is_empty() {
                    elements.push(Mf2Element::Text(std::mem::take(&mut buffer)));
                }
                elements.push(Mf2Element::Expr(self.parse_expression()?));
            } else if c == '}' {
                return Err(syntax(format!("unexpected }} at {}", self.pos)));
            } else {
                buffer.push(c);
                self.pos += c.len_utf8();
            }
        }
        if quoted {
            return Err(syntax("unclosed {{...}} pattern"));
        }
        if !buffer.is_empty() {
            elements.push(Mf2Element::Text(buffer));
        }
        Ok(elements)
    }

    fn parse_message(&mut self) -> Result<Mf2Message, FluentError> {
        let mut declarations = Vec::new();
        let save = self.pos;
        self.skip_ws();
        while self.declaration_ahead() {
            declarations.push(self.parse_declaration()?);
            self.skip_ws();
        }
        let pattern = if !declarations.is_empty() {
            if !self.rest().starts_with("{{") {
                return Err(syntax(format!(
                    "expected {{{{...}}}} after declarations at {}",
                    self.pos
                )));
            }
            self.pos += 2;
            self.parse_pattern(true)?
        } else if self.rest().starts_with("{{") {
            self.pos += 2;
            self.parse_pattern(true)?
        } else {
            // A simple message: its leading whitespace is pattern content.
            self.pos = save;
            self.parse_pattern(false)?
        };
        self.skip_ws();
        if self.pos < self.source.len() {
            return Err(syntax(format!("unexpected trailing input at {}", self.pos)));
        }
        Ok(Mf2Message {
            declarations,
            pattern,
        })
    }
}

/// Parse an MF2 message (the v1 core subset).
pub fn parse(source: &str) -> Result<Mf2Message, FluentError> {
    Parser::new(source).parse_message()
}

fn apply_function(
    expr: &Mf2Expr,
    value: &str,
    env: &HashMap<String, Option<String>>,
    locale: &str,
) -> String {
    let Some(function) = &expr.function else {
        return value.to_string();
    };
    let mut named: HashMap<String, String> = HashMap::new();
    for (name, option_value) in &expr.options {
        let resolved = match option_value {
            Mf2OptionValue::Literal(text) => text.clone(),
            Mf2OptionValue::Variable(variable) => env
                .get(variable)
                .cloned()
                .flatten()
                .unwrap_or_default(),
        };
        named.insert(name.clone(), resolved);
    }
    named.insert("locale".to_string(), locale.to_string());
    let positional = vec![value.to_string()];
    let result = match function.as_str() {
        "string" => Ok(value.to_string()),
        "number" => number_function(&positional, &named),
        "spellout" => spellout_function(&positional, &named),
        "ordinal" => ordinal_function(&positional, &named),
        _ => return expr.source.clone(),
    };
    match result {
        Ok(text) => text,
        Err(_) => expr.source.clone(),
    }
}

fn evaluate(
    expr: &Mf2Expr,
    env: &HashMap<String, Option<String>>,
    locale: &str,
) -> Option<String> {
    let raw = match &expr.operand {
        Mf2Operand::Variable(name) => env.get(name).cloned().flatten(),
        Mf2Operand::Literal(text) => Some(text.clone()),
    }?;
    Some(apply_function(expr, &raw, env, locale))
}

/// Format an MF2 message (the v1 core subset).
pub fn mf2_format(
    source: &str,
    params: &HashMap<String, String>,
    locale: &str,
) -> Result<String, FluentError> {
    let message = parse(source)?;
    let mut env: HashMap<String, Option<String>> = params
        .iter()
        .map(|(key, value)| (key.clone(), Some(value.clone())))
        .collect();
    for declaration in &message.declarations {
        match declaration {
            Mf2Declaration::Input(expr) => {
                if let Mf2Operand::Variable(name) = &expr.operand {
                    if let Some(Some(raw)) = env.get(name).cloned() {
                        let annotated = apply_function(expr, &raw, &env, locale);
                        env.insert(name.clone(), Some(annotated));
                    }
                }
            }
            Mf2Declaration::Local(name, expr) => {
                let value = evaluate(expr, &env, locale);
                env.insert(name.clone(), value);
            }
        }
    }
    let mut out = String::new();
    for element in &message.pattern {
        match element {
            Mf2Element::Text(text) => out.push_str(text),
            Mf2Element::Expr(expr) => match evaluate(expr, &env, locale) {
                Some(value) => out.push_str(&value),
                None => match &expr.operand {
                    Mf2Operand::Variable(name) => {
                        out.push_str(&format!("{{${name}}}"));
                    }
                    Mf2Operand::Literal(_) => out.push_str(&expr.source),
                },
            },
        }
    }
    Ok(out)
}

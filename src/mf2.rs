//! MessageFormat 2 — the full specification (rhoella/rhoella#269, #405).
//!
//! MF2 sits BESIDE the Fluent engine: separate entry points, no change
//! to the Fluent path. This module is the Rust port of the Ruby
//! reference (`reference/ruby/rhoella/mf2.rb`), which is the arbiter:
//! the same grammar (message.abnf), the same data-model validation, the
//! same default functions (`:string` `:number` `:integer` `:percent`
//! `:offset` `:currency` `:date` `:time` `:datetime` + rhoella's RBNF
//! `:spellout`/`:ordinal`), the same `.match` selection, the same
//! Default Bidi Strategy, the same fallback shapes and the same error
//! list — replaying the shared oracle (`testsuite/fuzz/mf2-oracle.json`,
//! version 2).
//!
//! Entry points: [`mf2_format`] (the formatted string, the Default Bidi
//! Strategy, recoverable errors dropped), [`mf2_format_with`] (the text
//! plus the emitted errors) and [`mf2_format_parts`] (the structured
//! parts plus the emitted errors). A well-formed but invalid message is
//! `FluentError::DataModel(type)`; a malformed message is
//! `FluentError::Parse` — both as before.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde_json::{json, Value as Json};

use crate::cldr;
use crate::FluentError;

// ---- the public surface ----------------------------------------------------

/// The value of a formatted variable in the params map.
#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Value {
    Text(String),
    Number(f64),
    Bool(bool),
}

impl From<&str> for Mf2Value {
    fn from(value: &str) -> Self {
        Mf2Value::Text(value.to_string())
    }
}

impl From<String> for Mf2Value {
    fn from(value: String) -> Self {
        Mf2Value::Text(value)
    }
}

impl From<i64> for Mf2Value {
    fn from(value: i64) -> Self {
        Mf2Value::Number(value as f64)
    }
}

impl From<f64> for Mf2Value {
    fn from(value: f64) -> Self {
        Mf2Value::Number(value)
    }
}

impl From<bool> for Mf2Value {
    fn from(value: bool) -> Self {
        Mf2Value::Bool(value)
    }
}

/// The bidi isolation strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mf2BidiIsolation {
    /// The specification's Default Bidi Strategy (LRI/RLI/FSI … PDI).
    Default,
    /// No isolation marks.
    None,
}

/// One recoverable error emitted while selecting or formatting. `kind`
/// is the specification's hyphenated error name ("unresolved-variable",
/// "unknown-function", "bad-operand", "bad-option", "bad-selector",
/// "bad-variant-key").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mf2Issue {
    pub kind: String,
    pub message: String,
}

/// The result of [`mf2_format_with`]: the formatted text plus the
/// errors emitted on the way.
#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Formatted {
    pub text: String,
    pub errors: Vec<Mf2Issue>,
}

/// The result of [`mf2_format_parts`]: the structured parts (JSON
/// objects: text, markup, bidiIsolation and one value part per
/// expression) plus the errors emitted.
#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Parts {
    pub parts: Vec<Json>,
    pub errors: Vec<Mf2Issue>,
}

// ---- host functions (rhoella/rhoella#411) -----------------------------------

/// A resolved operand/option value as a host function sees it (the mirror
/// of the Ruby reference's `Rhoella::MF2::Value#unwrap`).
#[derive(Debug, Clone, PartialEq)]
pub enum Mf2HostOperand {
    Number(f64),
    Text(String),
    Bool(bool),
}

/// The operand of a host function.
pub enum Mf2HostOperandRef<'a> {
    /// A value produced by another host function (a chained call).
    Host(&'a dyn Mf2HostValue),
    Number(f64),
    Text(&'a str),
    /// A non-string parameter value (a boolean or a raw number).
    Unknown(&'a str),
    /// An unresolved operand (a fallback).
    Fallback(&'a str),
}

/// The context a host function resolves in (the Ruby `ctx`): the emitted
/// recoverable errors and the message locale.
pub struct Mf2HostContext<'a> {
    pub locale: &'a str,
    errors: &'a mut Vec<Mf2Issue>,
}

impl Mf2HostContext<'_> {
    /// Emits a recoverable error (the Ruby `ctx.emit`).
    pub fn emit(&mut self, kind: &str, message: impl Into<String>) {
        self.errors.push(Mf2Issue {
            kind: kind.to_string(),
            message: message.into(),
        });
    }
}

/// One option as a host function sees it: the resolved value and whether it
/// was written as a literal.
#[derive(Debug, Clone, PartialEq)]
pub struct Mf2HostOption {
    pub value: Mf2HostOperand,
    pub literal: bool,
}

/// A value a host function resolves to (the Ruby `Rhoella::MF2::Value`):
/// formatting, the hooks selection asks (selectable, matches, better_than)
/// and the direction.
pub trait Mf2HostValue: std::fmt::Debug + Send + Sync {
    /// Downcast hook for the host's own concrete value type.
    fn as_any(&self) -> &dyn std::any::Any;
    /// The value used when this value is an option value.
    fn unwrap_value(&self) -> Mf2HostOperand;
    /// The value formatted as text; `Err((type, message))` is a format
    /// error — it is emitted as a recoverable error and the expression
    /// falls back.
    fn format(&self) -> Result<String, (String, String)>;
    /// The part type the value formats to (the suite's test values: "test").
    fn part_type(&self) -> &str;
    /// The parts the value formats to; the default is one part carrying the
    /// formatted text.
    fn parts(&self) -> Result<Vec<Json>, (String, String)> {
        Ok(vec![
            json!({ "type": self.part_type(), "value": self.format()? }),
        ])
    }
    fn selectable(&self) -> bool {
        false
    }
    fn matches(&self, _key: &str) -> bool {
        false
    }
    fn better_than(&self, _k1: &str, _k2: &str) -> bool {
        false
    }
    /// None: unknown direction (FSI); Some(true): LTR; Some(false): RTL.
    fn is_ltr(&self) -> Option<bool> {
        None
    }
}

/// A host-provided MF2 function (rhoella/rhoella#411), looked up before the
/// builtins. `None` is the fallback (after emitting through `ctx`).
pub trait Mf2HostFunction: Send + Sync {
    fn resolve(
        &self,
        operand: Option<Mf2HostOperandRef<'_>>,
        options: &HashMap<String, Mf2HostOption>,
        ctx: &mut Mf2HostContext<'_>,
    ) -> Option<std::sync::Arc<dyn Mf2HostValue>>;
}

/// The host-function registry type: a name -> function map.
pub type Mf2HostFunctions = HashMap<String, std::sync::Arc<dyn Mf2HostFunction>>;

/// Format an MF2 message with a host-function registry (host names win over
/// the builtins): the formatted string plus the recoverable errors emitted.
pub fn mf2_format_with_functions(
    source: &str,
    params: &HashMap<String, Mf2Value>,
    locale: &str,
    isolation: Mf2BidiIsolation,
    functions: &Mf2HostFunctions,
) -> Result<Mf2Formatted, FluentError> {
    let message = parse(source)?;
    let mut evaluator = Evaluator::new(&message, locale, params, isolation, Some(functions));
    let text = evaluator.format();
    Ok(Mf2Formatted {
        text,
        errors: evaluator.errors,
    })
}

/// Format an MF2 message with a host-function registry to its structured
/// parts (plus the recoverable errors emitted).
pub fn mf2_format_parts_with_functions(
    source: &str,
    params: &HashMap<String, Mf2Value>,
    locale: &str,
    isolation: Mf2BidiIsolation,
    functions: &Mf2HostFunctions,
) -> Result<Mf2Parts, FluentError> {
    let message = parse(source)?;
    let mut evaluator = Evaluator::new(&message, locale, params, isolation, Some(functions));
    let parts = evaluator.format_parts();
    Ok(Mf2Parts {
        parts,
        errors: evaluator.errors,
    })
}

fn syntax(message: impl Into<String>) -> FluentError {
    FluentError::Parse(format!("mf2: {}", message.into()))
}

fn data_model(kind: &str, detail: impl AsRef<str>) -> FluentError {
    FluentError::DataModel(format!("{kind}: {}", detail.as_ref()))
}

/// Format an MF2 message with the Default Bidi Strategy: the formatted
/// string. Malformed → `FluentError::Parse`; invalid →
/// `FluentError::DataModel(type)`.
pub fn mf2_format(
    source: &str,
    params: &HashMap<String, Mf2Value>,
    locale: &str,
) -> Result<String, FluentError> {
    Ok(mf2_format_with(source, params, locale, Mf2BidiIsolation::Default)?.text)
}

/// Format an MF2 message: the formatted string plus the recoverable
/// errors emitted (in order).
pub fn mf2_format_with(
    source: &str,
    params: &HashMap<String, Mf2Value>,
    locale: &str,
    isolation: Mf2BidiIsolation,
) -> Result<Mf2Formatted, FluentError> {
    let message = parse(source)?;
    let mut evaluator = Evaluator::new(&message, locale, params, isolation, None);
    let text = evaluator.format();
    Ok(Mf2Formatted {
        text,
        errors: evaluator.errors,
    })
}

/// Format an MF2 message to its structured parts (plus the recoverable
/// errors emitted).
pub fn mf2_format_parts(
    source: &str,
    params: &HashMap<String, Mf2Value>,
    locale: &str,
    isolation: Mf2BidiIsolation,
) -> Result<Mf2Parts, FluentError> {
    let message = parse(source)?;
    let mut evaluator = Evaluator::new(&message, locale, params, isolation, None);
    let parts = evaluator.format_parts();
    Ok(Mf2Parts {
        parts,
        errors: evaluator.errors,
    })
}

// ---- the AST ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Operand {
    Variable(String),
    Literal { value: String, quoted: bool },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2OptionValue {
    Literal { value: String, quoted: bool },
    Variable(String),
}

/// A literal value with its source quoting (the reference `Literal`
/// value/quoted pair): XLIFF markup serialization needs to know
/// whether the literal was written `|…|` or bare.
#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Literal {
    pub value: String,
    pub quoted: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Option {
    pub name: String,
    pub value: Mf2OptionValue,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Function {
    pub name: String,
    pub options: Vec<Mf2Option>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Attribute {
    pub name: String,
    pub value: Option<Mf2Literal>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Expr {
    pub operand: Option<Mf2Operand>,
    pub function: Option<Mf2Function>,
    pub attributes: Vec<Mf2Attribute>,
    /// The expression's source text with its braces (`{ $x :number }`),
    /// verbatim from the message (the reference `Expr#source`).
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mf2MarkupKind {
    Open,
    Close,
    Standalone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Markup {
    pub kind: Mf2MarkupKind,
    pub name: String,
    pub options: Vec<Mf2Option>,
    pub attributes: Vec<Mf2Attribute>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Placeholder {
    Expr(Mf2Expr),
    Markup(Mf2Markup),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Element {
    Text(String),
    Placeholder(Mf2Placeholder),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Declaration {
    Input { name: String, expr: Mf2Expr },
    Local { name: String, expr: Mf2Expr },
}

/// A variant key: the catch-all `*` or a literal value.
#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Key {
    Catchall,
    Literal(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Variant {
    pub keys: Vec<Mf2Key>,
    pub pattern: Vec<Mf2Element>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Mf2Body {
    Pattern(Vec<Mf2Element>),
    Select {
        selectors: Vec<String>,
        variants: Vec<Mf2Variant>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mf2Message {
    pub declarations: Vec<Mf2Declaration>,
    pub body: Mf2Body,
}

/// Canonical equivalence key (UAX #15): the NFD form from the baked
/// decomposition tables (crate::nfd) — equal canonical forms compare
/// equal, without the general normalization tables (rhoella-ts#97).
fn canonical_key(text: &str) -> String {
    crate::nfd::canonical_key(text)
}

fn fallback_source(expr: &Mf2Expr) -> String {
    match (&expr.operand, &expr.function) {
        (None, Some(function)) => format!(":{}", function.name),
        (Some(Mf2Operand::Variable(name)), _) => format!("${name}"),
        (Some(Mf2Operand::Literal { value, .. }), _) => format!("|{}|", escape_literal(value)),
        (None, None) => "\u{FFFD}".to_string(),
    }
}

fn escape_literal(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if c == '\\' || c == '|' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

// ---- character classes (message.abnf) ---------------------------------------

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\u{3000}')
}

fn is_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{2066}'..='\u{2069}'
    )
}

fn is_name_start(c: char) -> bool {
    let cp = c as u32;
    c.is_ascii_alphabetic()
        || cp == 0x2B
        || cp == 0x5F
        || (0xA1..=0x61B).contains(&cp)
        || (0x61D..=0x167F).contains(&cp)
        || (0x1681..=0x1FFF).contains(&cp)
        || (0x200B..=0x200D).contains(&cp)
        || (0x2010..=0x2027).contains(&cp)
        || (0x2030..=0x205E).contains(&cp)
        || (0x2060..=0x2065).contains(&cp)
        || (0x206A..=0x2FFF).contains(&cp)
        || (0x3001..=0xD7FF).contains(&cp)
        || (0xE000..=0xFDCF).contains(&cp)
        || (0xFDF0..=0xFFFD).contains(&cp)
        || (0x10000..=0x1FFFD).contains(&cp)
        || (0x20000..=0x2FFFD).contains(&cp)
        || (0x30000..=0x3FFFD).contains(&cp)
        || (0x40000..=0x4FFFD).contains(&cp)
        || (0x50000..=0x5FFFD).contains(&cp)
        || (0x60000..=0x6FFFD).contains(&cp)
        || (0x70000..=0x7FFFD).contains(&cp)
        || (0x80000..=0x8FFFD).contains(&cp)
        || (0x90000..=0x9FFFD).contains(&cp)
        || (0xA0000..=0xAFFFD).contains(&cp)
        || (0xB0000..=0xBFFFD).contains(&cp)
        || (0xC0000..=0xCFFFD).contains(&cp)
        || (0xD0000..=0xDFFFD).contains(&cp)
        || (0xE0000..=0xEFFFD).contains(&cp)
        || (0xF0000..=0xFFFFD).contains(&cp)
        || (0x100000..=0x10FFFD).contains(&cp)
}

fn is_name_char(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-' || c == '.'
}

fn is_simple_start(c: char) -> bool {
    let cp = c as u32;
    cp != 0
        && !matches!(cp, 0x09 | 0x0A | 0x0D | 0x20 | 0x2E | 0x3000)
        && !matches!(cp, 0x5C | 0x7B | 0x7D)
}

fn is_escape(c: char) -> bool {
    matches!(c, '\\' | '{' | '|' | '}')
}

// ---- the parser -------------------------------------------------------------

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
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }

    fn fail(&self, message: &str) -> FluentError {
        syntax(format!("{message} at {}", self.pos))
    }

    fn skip_o(&mut self) {
        while matches!(self.peek(), Some(c) if is_ws(c) || is_bidi(c)) {
            self.pos += self.peek().unwrap().len_utf8();
        }
    }

    fn skip_bidi(&mut self) {
        while matches!(self.peek(), Some(c) if is_bidi(c)) {
            self.pos += self.peek().unwrap().len_utf8();
        }
    }

    /// s = *bidi ws o — at least one whitespace character.
    fn skip_s(&mut self) -> bool {
        let save = self.pos;
        self.skip_bidi();
        match self.peek() {
            Some(c) if is_ws(c) => {
                self.pos += c.len_utf8();
                self.skip_o();
                true
            }
            _ => {
                self.pos = save;
                false
            }
        }
    }

    /// A name starts here (leading bidi allowed).
    fn identifier_ahead(&self) -> bool {
        let mut rest = self.rest();
        loop {
            match rest.chars().next() {
                Some(c) if is_bidi(c) => rest = &rest[c.len_utf8()..],
                Some(c) => return is_name_start(c),
                None => return false,
            }
        }
    }

    fn parse_name(&mut self) -> Result<String, FluentError> {
        self.skip_bidi();
        let start = self.pos;
        match self.peek() {
            Some(c) if is_name_start(c) => {
                self.pos += c.len_utf8();
            }
            _ => return Err(self.fail("expected an identifier")),
        }
        while let Some(c) = self.peek() {
            if is_name_char(c) {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
        let name = self.source[start..self.pos].to_string();
        self.skip_bidi();
        Ok(name)
    }

    fn parse_identifier(&mut self) -> Result<String, FluentError> {
        let first = self.parse_name()?;
        if self.peek() == Some(':') {
            self.pos += 1;
            let second = self.parse_name()?;
            Ok(format!("{first}:{second}"))
        } else {
            Ok(first)
        }
    }

    fn parse_variable_ref(&mut self) -> Result<String, FluentError> {
        if self.peek() != Some('$') {
            return Err(self.fail("expected $"));
        }
        self.pos += 1;
        self.parse_name()
    }

    fn parse_quoted_literal(&mut self) -> Result<String, FluentError> {
        self.pos += 1; // |
        let mut out = String::new();
        loop {
            match self.bump() {
                None => return Err(self.fail("unterminated quoted literal")),
                Some('|') => return Ok(out),
                Some('\\') => match self.bump() {
                    Some(c) if is_escape(c) => out.push(c),
                    _ => return Err(self.fail("invalid escape")),
                },
                Some('\0') => return Err(self.fail("NULL in a literal")),
                Some(c) => out.push(c),
            }
        }
    }

    fn parse_unquoted_literal(&mut self) -> Result<String, FluentError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if is_name_char(c) {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.fail("expected a literal"));
        }
        Ok(self.source[start..self.pos].to_string())
    }

    fn parse_literal_value(&mut self) -> Result<String, FluentError> {
        match self.peek() {
            Some('|') => self.parse_quoted_literal(),
            Some(c) if is_name_char(c) => self.parse_unquoted_literal(),
            _ => Err(self.fail("expected a literal")),
        }
    }

    fn parse_operand(&mut self) -> Result<Mf2Operand, FluentError> {
        match self.peek() {
            Some('$') => Ok(Mf2Operand::Variable(self.parse_variable_ref()?)),
            Some('|') => Ok(Mf2Operand::Literal {
                value: self.parse_quoted_literal()?,
                quoted: true,
            }),
            Some(c) if is_name_char(c) => Ok(Mf2Operand::Literal {
                value: self.parse_unquoted_literal()?,
                quoted: false,
            }),
            _ => Err(self.fail("expected a literal or a variable")),
        }
    }

    fn parse_option_value(&mut self) -> Result<Mf2OptionValue, FluentError> {
        match self.peek() {
            Some('$') => Ok(Mf2OptionValue::Variable(self.parse_variable_ref()?)),
            Some('|') => Ok(Mf2OptionValue::Literal {
                value: self.parse_quoted_literal()?,
                quoted: true,
            }),
            Some(c) if is_name_char(c) => Ok(Mf2OptionValue::Literal {
                value: self.parse_unquoted_literal()?,
                quoted: false,
            }),
            _ => Err(self.fail("expected an option value")),
        }
    }

    fn parse_option(&mut self) -> Result<Mf2Option, FluentError> {
        let name = self.parse_identifier()?;
        self.skip_o();
        if self.peek() != Some('=') {
            return Err(self.fail("expected ="));
        }
        self.pos += 1;
        self.skip_o();
        let value = self.parse_option_value()?;
        Ok(Mf2Option { name, value })
    }

    fn parse_function(&mut self) -> Result<Mf2Function, FluentError> {
        if self.peek() != Some(':') {
            return Err(self.fail("expected :"));
        }
        self.pos += 1;
        let name = self.parse_identifier()?;
        let mut options = Vec::new();
        loop {
            let save = self.pos;
            if self.skip_s() && self.identifier_ahead() {
                options.push(self.parse_option()?);
            } else {
                self.pos = save;
                break;
            }
        }
        Ok(Mf2Function { name, options })
    }

    fn parse_attribute(&mut self) -> Result<Mf2Attribute, FluentError> {
        if self.peek() != Some('@') {
            return Err(self.fail("expected @"));
        }
        self.pos += 1;
        let name = self.parse_identifier()?;
        let save = self.pos;
        self.skip_o();
        if self.peek() == Some('=') {
            self.pos += 1;
            self.skip_o();
            let value = match self.peek() {
                Some('|') => Mf2Literal {
                    value: self.parse_quoted_literal()?,
                    quoted: true,
                },
                Some(c) if is_name_char(c) => Mf2Literal {
                    value: self.parse_unquoted_literal()?,
                    quoted: false,
                },
                _ => return Err(self.fail("expected a literal")),
            };
            Ok(Mf2Attribute {
                name,
                value: Some(value),
            })
        } else {
            self.pos = save;
            Ok(Mf2Attribute { name, value: None })
        }
    }

    fn parse_attributes(&mut self) -> Result<Vec<Mf2Attribute>, FluentError> {
        let mut attrs = Vec::new();
        loop {
            let save = self.pos;
            if !self.skip_s() {
                break;
            }
            if self.peek() == Some('@') {
                attrs.push(self.parse_attribute()?);
            } else {
                self.pos = save;
                break;
            }
        }
        Ok(attrs)
    }

    fn parse_markup(&mut self) -> Result<Mf2Markup, FluentError> {
        let sigil = self.peek().unwrap();
        self.pos += 1;
        let name = self.parse_identifier()?;
        let mut options = Vec::new();
        let mut attrs = Vec::new();
        loop {
            let save = self.pos;
            if !self.skip_s() {
                break;
            }
            match self.peek() {
                Some('@') => attrs.push(self.parse_attribute()?),
                Some(_) if self.identifier_ahead() => options.push(self.parse_option()?),
                _ => {
                    self.pos = save;
                    break;
                }
            }
        }
        self.skip_o();
        let mut kind = if sigil == '/' {
            Mf2MarkupKind::Close
        } else {
            Mf2MarkupKind::Open
        };
        if sigil == '#' && self.peek() == Some('/') {
            self.pos += 1;
            kind = Mf2MarkupKind::Standalone;
        }
        if self.peek() != Some('}') {
            return Err(self.fail("expected }"));
        }
        self.pos += 1;
        Ok(Mf2Markup {
            kind,
            name,
            options,
            attributes: attrs,
        })
    }

    fn parse_expression(&mut self) -> Result<Mf2Placeholder, FluentError> {
        let start = self.pos;
        if self.peek() != Some('{') {
            return Err(self.fail("expected {"));
        }
        self.pos += 1;
        self.skip_o();
        if matches!(self.peek(), Some('#' | '/')) {
            return Ok(Mf2Placeholder::Markup(self.parse_markup()?));
        }
        if self.peek() == Some(':') {
            let function = self.parse_function()?;
            let attributes = self.parse_attributes()?;
            self.skip_o();
            if self.peek() != Some('}') {
                return Err(self.fail("expected }"));
            }
            self.pos += 1;
            return Ok(Mf2Placeholder::Expr(Mf2Expr {
                operand: None,
                function: Some(function),
                attributes,
                source: self.source[start..self.pos].to_string(),
            }));
        }
        let operand = self.parse_operand()?;
        let mut function = None;
        let mut attributes = Vec::new();
        loop {
            let save = self.pos;
            if !self.skip_s() {
                break;
            }
            match self.peek() {
                Some(':') if function.is_none() => function = Some(self.parse_function()?),
                Some('@') => attributes.push(self.parse_attribute()?),
                _ => {
                    self.pos = save;
                    break;
                }
            }
        }
        self.skip_o();
        if self.peek() != Some('}') {
            return Err(self.fail("expected }"));
        }
        self.pos += 1;
        Ok(Mf2Placeholder::Expr(Mf2Expr {
            operand: Some(operand),
            function,
            attributes,
            source: self.source[start..self.pos].to_string(),
        }))
    }

    fn parse_quoted_pattern(&mut self) -> Result<Vec<Mf2Element>, FluentError> {
        if !self.rest().starts_with("{{") {
            return Err(self.fail("expected {{"));
        }
        self.pos += 2;
        self.parse_pattern(true)
    }

    fn parse_pattern(&mut self, quoted: bool) -> Result<Vec<Mf2Element>, FluentError> {
        let mut elements = Vec::new();
        let mut buffer = String::new();
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.pos += 1;
                match self.bump() {
                    Some(e) if is_escape(e) => buffer.push(e),
                    _ => return Err(self.fail("invalid escape")),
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
                elements.push(Mf2Element::Placeholder(self.parse_expression()?));
            } else if c == '}' {
                return Err(self.fail("unexpected }"));
            } else if c == '\0' {
                return Err(self.fail("NULL in text"));
            } else {
                buffer.push(c);
                self.pos += c.len_utf8();
            }
        }
        if quoted {
            return Err(self.fail("unclosed {{...}} pattern"));
        }
        if !buffer.is_empty() {
            elements.push(Mf2Element::Text(buffer));
        }
        Ok(elements)
    }

    fn parse_input_declaration(&mut self) -> Result<Mf2Declaration, FluentError> {
        self.pos += 6;
        self.skip_o();
        if self.peek() != Some('{') {
            return Err(self.fail("expected { after .input"));
        }
        let placeholder = self.parse_expression()?;
        let Mf2Placeholder::Expr(expr) = placeholder else {
            return Err(self.fail(".input requires a variable expression"));
        };
        let Some(Mf2Operand::Variable(name)) = &expr.operand else {
            return Err(self.fail(".input requires a variable expression"));
        };
        Ok(Mf2Declaration::Input {
            name: name.clone(),
            expr,
        })
    }

    fn parse_local_declaration(&mut self) -> Result<Mf2Declaration, FluentError> {
        self.pos += 6;
        if !self.skip_s() {
            return Err(self.fail("expected whitespace after .local"));
        }
        let name = self.parse_variable_ref()?;
        self.skip_o();
        if self.peek() != Some('=') {
            return Err(self.fail("expected = after the local variable"));
        }
        self.pos += 1;
        self.skip_o();
        if self.peek() != Some('{') {
            return Err(self.fail("expected { after ="));
        }
        let Mf2Placeholder::Expr(expr) = self.parse_expression()? else {
            return Err(self.fail("expected an expression"));
        };
        Ok(Mf2Declaration::Local { name, expr })
    }

    fn parse_variant(&mut self) -> Result<Mf2Variant, FluentError> {
        let mut keys = Vec::new();
        loop {
            match self.peek() {
                Some('*') => {
                    self.pos += 1;
                    keys.push(Mf2Key::Catchall);
                }
                Some('|') => keys.push(Mf2Key::Literal(self.parse_quoted_literal()?)),
                Some(c) if is_name_char(c) => {
                    keys.push(Mf2Key::Literal(self.parse_unquoted_literal()?))
                }
                _ => return Err(self.fail("expected a variant key")),
            }
            let save = self.pos;
            if !self.skip_s() {
                self.pos = save;
                break;
            }
            let next_key = match self.peek() {
                Some('*') | Some('|') => true,
                Some(c) => is_name_char(c),
                None => false,
            };
            if !next_key {
                self.pos = save;
                break;
            }
        }
        self.skip_o();
        let pattern = self.parse_quoted_pattern()?;
        Ok(Mf2Variant { keys, pattern })
    }

    fn parse_matcher(&mut self) -> Result<(Vec<String>, Vec<Mf2Variant>), FluentError> {
        self.pos += 6;
        let mut selectors = Vec::new();
        loop {
            let save = self.pos;
            if !self.skip_s() {
                self.pos = save;
                break;
            }
            if self.peek() == Some('$') {
                selectors.push(self.parse_variable_ref()?);
            } else {
                self.pos = save;
                break;
            }
        }
        if selectors.is_empty() {
            return Err(self.fail(".match requires a selector"));
        }
        if !self.skip_s() {
            return Err(self.fail("expected a variant"));
        }
        let mut variants = vec![self.parse_variant()?];
        loop {
            self.skip_o();
            if self.pos >= self.source.len() {
                break;
            }
            variants.push(self.parse_variant()?);
        }
        Ok((selectors, variants))
    }

    fn complex_ahead(&self) -> bool {
        self.rest().starts_with("{{")
            || self.rest().starts_with(".input")
            || self.rest().starts_with(".local")
            || self.rest().starts_with(".match")
    }

    fn parse_simple(&mut self) -> Result<Mf2Message, FluentError> {
        let mut rest = self.rest();
        while let Some(c) = rest.chars().next() {
            if is_ws(c) || is_bidi(c) {
                rest = &rest[c.len_utf8()..];
            } else {
                break;
            }
        }
        if rest.is_empty() {
            let text = self.source.to_string();
            let pattern = if text.is_empty() {
                Vec::new()
            } else {
                vec![Mf2Element::Text(text)]
            };
            return Ok(Mf2Message {
                declarations: Vec::new(),
                body: Mf2Body::Pattern(pattern),
            });
        }
        let first = rest.chars().next().unwrap();
        let valid = if first == '{' {
            true
        } else if first == '\\' {
            rest.chars().nth(1).map(is_escape).unwrap_or(false)
        } else {
            is_simple_start(first)
        };
        if !valid {
            return Err(self.fail("invalid start of message"));
        }
        let pattern = self.parse_pattern(false)?;
        Ok(Mf2Message {
            declarations: Vec::new(),
            body: Mf2Body::Pattern(pattern),
        })
    }

    fn parse_complex(&mut self) -> Result<Mf2Message, FluentError> {
        let mut declarations = Vec::new();
        loop {
            if self.rest().starts_with(".input") {
                declarations.push(self.parse_input_declaration()?);
            } else if self.rest().starts_with(".local") {
                declarations.push(self.parse_local_declaration()?);
            } else {
                break;
            }
            self.skip_o();
        }
        let body = if self.rest().starts_with("{{") {
            Mf2Body::Pattern(self.parse_quoted_pattern()?)
        } else if self.rest().starts_with(".match") {
            let (selectors, variants) = self.parse_matcher()?;
            Mf2Body::Select {
                selectors,
                variants,
            }
        } else {
            return Err(self.fail("expected {{...}} or .match"));
        };
        self.skip_o();
        if self.pos < self.source.len() {
            return Err(self.fail("unexpected trailing content"));
        }
        Ok(Mf2Message { declarations, body })
    }

    fn parse_message(&mut self) -> Result<Mf2Message, FluentError> {
        let save = self.pos;
        self.skip_o();
        let message = if self.complex_ahead() {
            self.parse_complex()?
        } else {
            self.pos = save;
            self.parse_simple()?
        };
        validate(&message)?;
        Ok(message)
    }
}

/// Parse an MF2 message (syntax and data-model validation).
pub fn parse(source: &str) -> Result<Mf2Message, FluentError> {
    Parser::new(source).parse_message()
}

// ---- the data model (errors.md) ---------------------------------------------

fn check_option_names(options: Option<&Vec<Mf2Option>>) -> Result<(), FluentError> {
    if let Some(options) = options {
        let mut seen = std::collections::HashSet::new();
        for option in options {
            if !seen.insert(option.name.as_str()) {
                return Err(data_model(
                    "duplicate-option-name",
                    "an option name is used twice",
                ));
            }
        }
    }
    Ok(())
}

fn expression_has_duplicate_options(expr: &Mf2Expr) -> Result<(), FluentError> {
    check_option_names(expr.function.as_ref().map(|f| &f.options))
}

fn validate(message: &Mf2Message) -> Result<(), FluentError> {
    let mut declared: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut annotated: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut seen_refs: std::collections::HashSet<String> = std::collections::HashSet::new();

    for declaration in &message.declarations {
        let (kind_input, name, expr) = match declaration {
            Mf2Declaration::Input { name, expr } => (true, name, expr),
            Mf2Declaration::Local { name, expr } => (false, name, expr),
        };
        let key = canonical_key(name);
        if declared.contains(&key) || seen_refs.contains(&key) {
            return Err(data_model(
                "duplicate-declaration",
                format!("variable ${name} is declared more than once"),
            ));
        }
        declared.insert(key.clone());

        let annotated_by_operand = !kind_input
            && matches!(&expr.operand, Some(Mf2Operand::Variable(n)) if annotated.contains(&canonical_key(n)));
        if expr.function.is_some() || annotated_by_operand {
            annotated.insert(key.clone());
        }

        expression_has_duplicate_options(expr)?;

        let mut own: std::collections::HashSet<String> = std::collections::HashSet::new();
        if let Some(operand) = &expr.operand {
            // An input declaration binds its own operand variable: the
            // self-reference rule covers the function of its expression.
            if let Mf2Operand::Variable(n) = operand {
                if !kind_input {
                    own.insert(canonical_key(n));
                }
            }
        }
        if let Some(function) = &expr.function {
            for option in &function.options {
                if let Mf2OptionValue::Variable(n) = &option.value {
                    own.insert(canonical_key(n));
                }
            }
        }
        if own.contains(&key) {
            return Err(data_model(
                "duplicate-declaration",
                format!("variable ${name} refers to itself in its declaration"),
            ));
        }
        seen_refs.extend(own);
    }

    match &message.body {
        Mf2Body::Pattern(pattern) => check_pattern_options(pattern),
        Mf2Body::Select {
            selectors,
            variants,
        } => {
            for selector in selectors {
                if !annotated.contains(&canonical_key(selector)) {
                    return Err(data_model(
                        "missing-selector-annotation",
                        format!("selector ${selector} has no function annotation"),
                    ));
                }
            }
            let mut seen_variants: std::collections::HashSet<Vec<String>> =
                std::collections::HashSet::new();
            let mut fallback = false;
            for variant in variants {
                if variant.keys.len() != selectors.len() {
                    return Err(data_model(
                        "variant-key-mismatch",
                        format!(
                            "a variant has {} key(s) for {} selector(s)",
                            variant.keys.len(),
                            selectors.len()
                        ),
                    ));
                }
                let key_list: Vec<String> = variant
                    .keys
                    .iter()
                    .map(|k| match k {
                        Mf2Key::Catchall => "*".to_string(),
                        Mf2Key::Literal(v) => format!("|{}", canonical_key(v)),
                    })
                    .collect();
                if !seen_variants.insert(key_list) {
                    return Err(data_model(
                        "duplicate-variant",
                        "two variants share the same keys",
                    ));
                }
                if variant.keys.iter().all(|k| matches!(k, Mf2Key::Catchall)) {
                    fallback = true;
                }
                check_pattern_options(&variant.pattern)?;
            }
            if !fallback {
                return Err(data_model(
                    "missing-fallback-variant",
                    "no variant has only catch-all keys",
                ));
            }
            Ok(())
        }
    }
}

fn check_pattern_options(pattern: &[Mf2Element]) -> Result<(), FluentError> {
    for element in pattern {
        if let Mf2Element::Placeholder(placeholder) = element {
            match placeholder {
                Mf2Placeholder::Expr(expr) => expression_has_duplicate_options(expr)?,
                Mf2Placeholder::Markup(markup) => check_option_names(Some(&markup.options))?,
            }
        }
    }
    Ok(())
}

// ---- the decimal arithmetic -------------------------------------------------

/// An exact decimal: sign × digits × 10^exp, with normalized digits
/// (no leading/trailing zeros; zero has no digits).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Dec {
    pub(crate) neg: bool,
    pub(crate) digits: Vec<u8>,
    pub(crate) exp: i32,
}

/// The number functions' supported range (rhoella/rhoella#444): the
/// plain expansion is bounded — at most 1,000 integer digits and a
/// scale of 1,000 (see `Dec::parse`).
const MAX_PLAIN_DIGITS: i64 = 1000;
const MAX_SCALE: i64 = 1000;

fn digits_to_string(digits: &[u8]) -> String {
    digits.iter().map(|d| (b'0' + d) as char).collect()
}

fn shift_digits(digits: &[u8], zeros: usize) -> Vec<u8> {
    let mut out = digits.to_vec();
    out.extend(std::iter::repeat_n(0u8, zeros));
    out
}

fn trim_leading(digits: &[u8]) -> Vec<u8> {
    let lead = digits.iter().take_while(|&&d| d == 0).count();
    digits[lead..].to_vec()
}

/// Compare two MSB-first digit vectors (normalized: no leading zeros).
fn cmp_digits(a: &[u8], b: &[u8]) -> Ordering {
    match a.len().cmp(&b.len()) {
        Ordering::Equal => a.cmp(b),
        other => other,
    }
}

/// Add two MSB-first digit vectors.
fn add_digits(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len().max(b.len()) + 1);
    let mut carry = 0u8;
    let mut i = a.len();
    let mut j = b.len();
    while i > 0 || j > 0 || carry > 0 {
        let da = if i > 0 {
            i -= 1;
            a[i]
        } else {
            0
        };
        let db = if j > 0 {
            j -= 1;
            b[j]
        } else {
            0
        };
        let sum = da + db + carry;
        out.push(sum % 10);
        carry = sum / 10;
    }
    out.reverse();
    out
}

/// Subtract a from b (a >= b) over MSB-first digit vectors.
fn sub_digits(a: &[u8], b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i32;
    let mut i = a.len();
    let mut j = b.len();
    while i > 0 {
        i -= 1;
        let db = if j > 0 {
            j -= 1;
            b[j] as i32
        } else {
            0
        };
        let mut d = a[i] as i32 - db - borrow;
        if d < 0 {
            d += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out.push(d as u8);
    }
    out.reverse();
    out
}

/// Add one to an MSB-first digit vector.
fn inc_digits(digits: &[u8]) -> Vec<u8> {
    add_digits(digits, &[1])
}

fn digits_to_i128(digits: &[u8]) -> Option<i128> {
    let mut value: i128 = 0;
    for &d in digits {
        value = value.checked_mul(10)?.checked_add(d as i128)?;
    }
    Some(value)
}

fn i128_to_digits(mut value: i128) -> Vec<u8> {
    if value == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    while value > 0 {
        out.push((value % 10) as u8);
        value /= 10;
    }
    out.reverse();
    out
}

/// Compare a dropped fractional digit sequence (the digits after the
/// point) against one half: the first digit vs 5, then the rest.
fn frac_cmp_half(dropped: &[u8]) -> Ordering {
    let first = dropped.iter().position(|&d| d != 0);
    match first {
        None => Ordering::Less,
        Some(idx) => {
            let d = dropped[idx];
            if idx == 0 {
                if d > 5 {
                    Ordering::Greater
                } else if d < 5 {
                    Ordering::Less
                } else if dropped[1..].iter().any(|&x| x != 0) {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            } else {
                // 0.0…d < 0.5 when the first nonzero digit sits past the first place
                Ordering::Less
            }
        }
    }
}

impl Dec {
    pub(crate) fn zero() -> Dec {
        Dec {
            neg: false,
            digits: Vec::new(),
            exp: 0,
        }
    }

    /// Parse a `number-literal`: ["-"] ("0" / 1-9 *DIGIT) ["." 1*DIGIT] [e|E [+-] 1*DIGIT].
    fn parse(text: &str) -> Option<Dec> {
        let bytes = text.as_bytes();
        let mut i = 0;
        let mut neg = false;
        if i < bytes.len() && bytes[i] == b'-' {
            neg = true;
            i += 1;
        }
        let int_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let int = &text[int_start..i];
        if int.is_empty() || (int.len() > 1 && int.starts_with('0')) {
            return None;
        }
        let mut frac = "";
        if i < bytes.len() && bytes[i] == b'.' {
            let fs = i + 1;
            let mut j = fs;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j == fs {
                return None;
            }
            frac = &text[fs..j];
            i = j;
        }
        let mut exp: i32 = 0;
        if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
            let es = i + 1;
            let mut j = es;
            if j < bytes.len() && (bytes[j] == b'+' || bytes[j] == b'-') {
                j += 1;
            }
            let ds = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() {
                j += 1;
            }
            if j == ds {
                return None;
            }
            exp = text[es..j].parse::<i32>().ok()?;
            i = j;
        }
        if i != bytes.len() {
            return None;
        }
        let mut digits: Vec<u8> = int.bytes().chain(frac.bytes()).map(|b| b - b'0').collect();
        let mut e: i64 = exp as i64 - frac.len() as i64;
        let lead = digits.iter().take_while(|&&d| d == 0).count();
        digits.drain(..lead);
        if digits.is_empty() {
            return Some(Dec::zero());
        }
        while digits.last() == Some(&0) {
            digits.pop();
            e += 1;
        }
        // The number functions' supported range (rhoella/rhoella#444):
        // the plain expansion is bounded — at most 1,000 integer digits
        // and a scale of 1,000. Beyond it the operand is not a numeric
        // value (the bad-operand fallback path) instead of an unbounded
        // expansion: a literal like 22200846463E11031248 would otherwise
        // materialise 11 million digits and hang the formatter.
        if e < -MAX_SCALE || digits.len() as i64 + e > MAX_PLAIN_DIGITS {
            return None;
        }
        Some(Dec {
            neg,
            digits,
            exp: e as i32,
        })
    }

    fn from_f64(value: f64) -> Dec {
        if !value.is_finite() {
            return Dec::zero();
        }
        Dec::parse(&format!("{}", value)).unwrap_or_else(Dec::zero)
    }

    pub(crate) fn is_zero(&self) -> bool {
        self.digits.is_empty()
    }

    pub(crate) fn is_negative(&self) -> bool {
        self.neg && !self.is_zero()
    }

    fn is_integer(&self) -> bool {
        self.is_zero() || self.exp >= 0
    }

    pub(crate) fn abs(&self) -> Dec {
        Dec {
            neg: false,
            ..self.clone()
        }
    }

    pub(crate) fn negated(&self) -> Dec {
        let mut d = self.clone();
        if !d.is_zero() {
            d.neg = !d.neg;
        }
        d
    }

    pub(crate) fn mul_pow10(&self, k: i32) -> Dec {
        let mut d = self.clone();
        if !d.is_zero() {
            d.exp += k;
        }
        d
    }

    /// The exact integer value when it is an integer that fits i128.
    fn to_i128(&self) -> Option<i128> {
        if self.is_zero() {
            return Some(0);
        }
        if self.exp < 0 {
            return None;
        }
        let mut digits = shift_digits(&self.digits, self.exp as usize);
        let value = digits_to_i128(&mut digits)?;
        Some(if self.neg { -value } else { value })
    }

    fn add(&self, other: &Dec) -> Dec {
        if self.is_zero() {
            return other.clone();
        }
        if other.is_zero() {
            return self.clone();
        }
        let e = self.exp.min(other.exp);
        let a = shift_digits(&self.digits, (self.exp - e) as usize);
        let b = shift_digits(&other.digits, (other.exp - e) as usize);
        let (mut digits, neg) = if self.neg == other.neg {
            (add_digits(&a, &b), self.neg)
        } else {
            match cmp_digits(&a, &b) {
                Ordering::Equal => return Dec::zero(),
                Ordering::Greater => (sub_digits(&a, &b), self.neg),
                Ordering::Less => (sub_digits(&b, &a), other.neg),
            }
        };
        let lead = digits.iter().take_while(|&&d| d == 0).count();
        digits.drain(..lead);
        if digits.is_empty() {
            return Dec::zero();
        }
        let mut exp = e;
        while digits.last() == Some(&0) {
            digits.pop();
            exp += 1;
        }
        Dec { neg, digits, exp }
    }

    /// [int_digits (no leading zeros, "0" for zero), frac_digits].
    fn int_frac(&self) -> (String, String) {
        if self.digits.is_empty() {
            return ("0".to_string(), String::new());
        }
        let ds = digits_to_string(&self.digits);
        let pp = self.digits.len() as i32 + self.exp;
        if pp <= 0 {
            ("0".to_string(), "0".repeat((-pp) as usize) + &ds)
        } else if pp as usize >= ds.len() {
            (
                format!("{}{}", ds, "0".repeat(pp as usize - ds.len())),
                String::new(),
            )
        } else {
            (ds[..pp as usize].to_string(), ds[pp as usize..].to_string())
        }
    }

    fn to_plain_string(&self) -> String {
        if self.is_zero() {
            return "0".to_string();
        }
        let (int_s, frac_s) = self.int_frac();
        let mut out = String::new();
        if self.neg {
            out.push('-');
        }
        out.push_str(&int_s);
        if !frac_s.is_empty() {
            out.push('.');
            out.push_str(&frac_s);
        }
        out
    }
}

// ---- the number options and formatter ---------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Decimal,
    Percent,
    Currency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignDisplay {
    Auto,
    Always,
    ExceptZero,
    Negative,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UseGrouping {
    Auto,
    Always,
    Never,
    Min2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrailingZero {
    Auto,
    StripIfInteger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoundingPriority {
    Auto,
    MorePrecision,
    LessPrecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoundMode {
    Ceil,
    Floor,
    Expand,
    Trunc,
    HalfCeil,
    HalfFloor,
    HalfExpand,
    HalfTrunc,
    HalfEven,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrencySign {
    Standard,
    Accounting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrencyDisplay {
    Symbol,
    NarrowSymbol,
    Name,
    Code,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectMode {
    Plural,
    Ordinal,
    Exact,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct NumOpts {
    style: Option<Style>,
    sign_display: Option<SignDisplay>,
    use_grouping: Option<UseGrouping>,
    minimum_integer_digits: Option<u32>,
    minimum_fraction_digits: Option<u32>,
    maximum_fraction_digits: Option<u32>,
    minimum_significant_digits: Option<u32>,
    maximum_significant_digits: Option<u32>,
    trailing_zero_display: Option<TrailingZero>,
    rounding_priority: Option<RoundingPriority>,
    rounding_increment: Option<u32>,
    rounding_mode: Option<RoundMode>,
    currency_sign: Option<CurrencySign>,
    currency_display: Option<CurrencyDisplay>,
    currency: Option<String>,
}

impl NumOpts {
    fn style(&self) -> Style {
        self.style.unwrap_or(Style::Decimal)
    }
}

struct LocaleData {
    decimal: String,
    group: String,
    plus: String,
    minus: String,
    percent: String,
    decimal_pattern: String,
    percent_pattern: String,
    currency_pattern: String,
    group_size: usize,
    min_grouping: usize,
    locale: String,
}

fn json_str(value: &Json, key: &str) -> Option<String> {
    value.get(key).and_then(Json::as_str).map(str::to_string)
}

fn locale_data(locale: &str) -> LocaleData {
    let mut fallback = LocaleData {
        decimal: ".".to_string(),
        group: ",".to_string(),
        plus: "+".to_string(),
        minus: "-".to_string(),
        percent: "%".to_string(),
        decimal_pattern: "#,##0.###".to_string(),
        percent_pattern: "#,##0%".to_string(),
        currency_pattern: "¤#,##0.00".to_string(),
        group_size: 3,
        min_grouping: 1,
        locale: locale.to_string(),
    };
    let record = match cldr::number_format(locale) {
        Ok(Some(record)) => Some(record),
        _ => match cldr::number_format("en-US") {
            Ok(Some(record)) => Some(record),
            _ => None,
        },
    };
    let Some(record) = record else {
        return fallback;
    };
    if let Some(symbols) = record.get("symbols") {
        if let Some(v) = json_str(symbols, "decimal") {
            fallback.decimal = v;
        }
        if let Some(v) = json_str(symbols, "group") {
            fallback.group = v;
        }
        if let Some(v) = json_str(symbols, "plusSign") {
            fallback.plus = v;
        }
        if let Some(v) = json_str(symbols, "minusSign") {
            fallback.minus = v;
        }
        if let Some(v) = json_str(symbols, "percentSign") {
            fallback.percent = v;
        }
    }
    if let Some(patterns) = record.get("patterns") {
        if let Some(v) = json_str(patterns, "decimal") {
            fallback.decimal_pattern = v;
        }
        if let Some(v) = json_str(patterns, "percent") {
            fallback.percent_pattern = v;
        }
        if let Some(v) = json_str(patterns, "currency") {
            fallback.currency_pattern = v;
        }
    }
    if let Some(size) = record
        .get("grouping")
        .and_then(|g| g.get("primary"))
        .and_then(Json::as_u64)
    {
        fallback.group_size = size as usize;
    }
    if let Some(minimum) = record.get("minimum_grouping_digits").and_then(Json::as_i64) {
        if minimum > 0 {
            fallback.min_grouping = minimum as usize;
        }
    }
    fallback
}

fn digits_for(mag: &Dec, options: &NumOpts, style: Style, negative: bool) -> (String, String) {
    let mode = options.rounding_mode.unwrap_or(RoundMode::HalfExpand);
    let priority = options.rounding_priority.unwrap_or(RoundingPriority::Auto);
    let (default_min, default_max) = match style {
        Style::Percent | Style::Decimal => (0i32, if style == Style::Percent { 0 } else { 3 }),
        Style::Currency => (2, 2),
    };
    let mnfd = options.minimum_fraction_digits.map(|v| v as i32);
    let mxfd = options.maximum_fraction_digits.map(|v| v as i32);
    let mnsd = options.minimum_significant_digits.map(|v| v as i32);
    let mxsd = options.maximum_significant_digits.map(|v| v as i32);
    let has_sd = mnsd.is_some() || mxsd.is_some();
    let increment = options.rounding_increment.map(|v| v as i64);

    let fraction_digits = || {
        let lo = mnfd.unwrap_or(default_min);
        let mut hi = mxfd.unwrap_or(default_max);
        if hi < lo {
            hi = lo;
        }
        round_fraction(mag, hi, lo, mode, negative, increment)
    };
    let significant_digits =
        || round_significant(mag, mxsd.unwrap_or(21), mnsd.unwrap_or(1), mode, negative);

    if priority == RoundingPriority::Auto {
        if has_sd {
            significant_digits()
        } else {
            fraction_digits()
        }
    } else {
        let sd = significant_digits();
        let fd = fraction_digits();
        let sd_prec = precision_of(&sd);
        let fd_prec = precision_of(&fd);
        let sd_more = sd_prec >= fd_prec;
        if priority == RoundingPriority::MorePrecision {
            if sd_more {
                sd
            } else {
                fd
            }
        } else if sd_more {
            fd
        } else {
            sd
        }
    }
}

fn precision_of(digits: &(String, String)) -> usize {
    let all: String = format!("{}{}", digits.0, digits.1)
        .trim_start_matches('0')
        .trim_end_matches('0')
        .to_string();
    all.len()
}

fn round_up_decision(
    cmp: Ordering,
    mode: RoundMode,
    negative: bool,
    last_kept_digit: Option<u8>,
) -> bool {
    match cmp {
        Ordering::Less => false,
        Ordering::Greater => true,
        Ordering::Equal => match mode {
            RoundMode::HalfExpand => true,
            RoundMode::HalfTrunc => false,
            RoundMode::HalfEven => last_kept_digit.map(|d| d % 2 == 1).unwrap_or(false),
            RoundMode::HalfCeil => !negative,
            RoundMode::HalfFloor => negative,
            _ => true,
        },
    }
}

fn non_half_decision(dropped_zero: bool, mode: RoundMode, negative: bool) -> bool {
    if dropped_zero {
        return false;
    }
    match mode {
        RoundMode::Trunc => false,
        RoundMode::Expand => true,
        RoundMode::Ceil => !negative,
        RoundMode::Floor => negative,
        _ => false,
    }
}

/// Whether the kept digits gain one: the directed modes look only at
/// whether anything was dropped, the half modes at the half comparison.
fn can_round_up(
    cmp: Ordering,
    dropped_zero: bool,
    mode: RoundMode,
    negative: bool,
    last_kept_digit: Option<u8>,
) -> bool {
    match mode {
        RoundMode::Trunc | RoundMode::Expand | RoundMode::Ceil | RoundMode::Floor => {
            non_half_decision(dropped_zero, mode, negative)
        }
        _ => round_up_decision(cmp, mode, negative, last_kept_digit),
    }
}

fn split_digits(int_str: String, frac_str: String, min_frac: i32) -> (String, String) {
    let mut frac = frac_str;
    while frac.len() as i32 > min_frac && frac.ends_with('0') {
        frac.pop();
    }
    let int = if int_str.is_empty() {
        "0".to_string()
    } else {
        int_str
    };
    (int, frac)
}

fn round_fraction(
    mag: &Dec,
    max_frac: i32,
    min_frac: i32,
    mode: RoundMode,
    negative: bool,
    increment: Option<i64>,
) -> (String, String) {
    let max_frac = max_frac.clamp(0, 100);
    let min_frac = min_frac.clamp(0, max_frac);
    if mag.is_zero() {
        return ("0".to_string(), "0".repeat(min_frac as usize));
    }
    let t = mag.exp + max_frac;
    let (int_digits, dropped): (Vec<u8>, Vec<u8>) = if t >= 0 {
        (shift_digits(&mag.digits, t as usize), Vec::new())
    } else {
        let drop = (-t) as usize;
        if drop >= mag.digits.len() {
            (Vec::new(), mag.digits.clone())
        } else {
            let split = mag.digits.len() - drop;
            (mag.digits[..split].to_vec(), mag.digits[split..].to_vec())
        }
    };

    let inc = increment.unwrap_or(1);
    let dropped_zero = dropped.iter().all(|&d| d == 0);
    let n_digits: Vec<u8> = if inc <= 1 {
        let cmp = frac_cmp_half(&dropped);
        let last = int_digits.last().copied();
        let up = can_round_up(cmp, dropped_zero, mode, negative, last);
        if up {
            inc_digits(&int_digits)
        } else {
            int_digits
        }
    } else if let Some(x_int) = digits_to_i128(&int_digits) {
        let inc = inc as i128;
        let q = x_int / inc;
        let r = x_int % inc;
        let two_r = 2 * r;
        let cmp = if two_r >= inc {
            if two_r == inc && dropped_zero {
                Ordering::Equal
            } else {
                Ordering::Greater
            }
        } else if two_r + 2 <= inc {
            Ordering::Less
        } else {
            frac_cmp_half(&dropped)
        };
        let last_kept = int_digits.last().copied();
        let up = can_round_up(cmp, dropped_zero, mode, negative, last_kept);
        let n = if up { (q + 1) * inc } else { q * inc };
        i128_to_digits(n)
    } else {
        let cmp = frac_cmp_half(&dropped);
        let last = int_digits.last().copied();
        let up = can_round_up(cmp, dropped_zero, mode, negative, last);
        if up {
            inc_digits(&int_digits)
        } else {
            int_digits
        }
    };

    let mf = max_frac as usize;
    let (int_str, frac_str) = if mf == 0 {
        (digits_to_string(&trim_leading(&n_digits)), String::new())
    } else if n_digits.len() <= mf {
        let frac = "0".repeat(mf - n_digits.len()) + &digits_to_string(&n_digits);
        ("0".to_string(), frac)
    } else {
        let split = n_digits.len() - mf;
        (
            digits_to_string(&trim_leading(&n_digits[..split])),
            digits_to_string(&n_digits[split..]),
        )
    };
    split_digits(int_str, frac_str, min_frac)
}

fn round_significant(
    mag: &Dec,
    max_sig: i32,
    min_sig: i32,
    mode: RoundMode,
    negative: bool,
) -> (String, String) {
    if mag.is_zero() {
        return ("0".to_string(), String::new());
    }
    let max_sig = max_sig.max(1) as usize;
    let min_sig = min_sig.max(1) as usize;
    let len = mag.digits.len();
    let (mut kept, mut exp): (Vec<u8>, i32) = if len <= max_sig {
        (mag.digits.clone(), mag.exp)
    } else {
        let dropped = &mag.digits[max_sig..];
        let cmp = frac_cmp_half(dropped);
        let dropped_zero = dropped.iter().all(|&d| d == 0);
        let last = mag.digits[max_sig - 1];
        let up = can_round_up(cmp, dropped_zero, mode, negative, Some(last));
        let kept = if up {
            inc_digits(&mag.digits[..max_sig])
        } else {
            mag.digits[..max_sig].to_vec()
        };
        (kept, mag.exp + (len as i32 - max_sig as i32))
    };
    // normalize trailing zeros
    while kept.last() == Some(&0) {
        kept.pop();
        exp += 1;
    }
    if kept.len() < min_sig {
        let pad = min_sig - kept.len();
        kept.extend(std::iter::repeat_n(0u8, pad));
        exp -= pad as i32;
    }
    let ds = digits_to_string(&kept);
    let pp = kept.len() as i32 + exp;
    if pp <= 0 {
        ("0".to_string(), "0".repeat((-pp) as usize) + &ds)
    } else if pp as usize >= ds.len() {
        (
            format!("{}{}", ds, "0".repeat(pp as usize - ds.len())),
            String::new(),
        )
    } else {
        (ds[..pp as usize].to_string(), ds[pp as usize..].to_string())
    }
}

fn plain_digits(value: &Dec, options: &NumOpts, _locale: &str) -> (String, String) {
    // `value` is the display value (for :percent already multiplied by 100).
    let style = options.style();
    let mag = value.abs();
    let (int_str, frac_str) = digits_for(&mag, options, style, value.is_negative());
    let int_str = if int_str.is_empty() {
        "0".to_string()
    } else {
        int_str
    };
    (int_str, frac_str)
}

fn round_value(value: &Dec, options: &NumOpts, locale: &str) -> Dec {
    let (int_str, frac_str) = plain_digits(value, options, locale);
    let text = if frac_str.is_empty() {
        int_str
    } else {
        format!("{}.{}", int_str, frac_str)
    };
    let parsed = Dec::parse(&text).unwrap_or_else(Dec::zero);
    if value.is_negative() {
        parsed.negated()
    } else {
        parsed
    }
}

fn currency_digits(code: &str) -> u32 {
    match cldr::currency_fraction(code) {
        Ok(record) => record
            .get("digits")
            .and_then(Json::as_i64)
            .map(|d| d.max(0) as u32)
            .unwrap_or(2),
        Err(_) => 2,
    }
}

fn currency_marker(options: &NumOpts, data: &LocaleData) -> String {
    let code = options.currency.clone().unwrap_or_default();
    match options.currency_display.unwrap_or(CurrencyDisplay::Symbol) {
        CurrencyDisplay::Never => String::new(),
        CurrencyDisplay::Code => code,
        CurrencyDisplay::Name => cldr::currency_name(&code, &data.locale)
            .ok()
            .flatten()
            .unwrap_or(code),
        CurrencyDisplay::NarrowSymbol => cldr::currency_symbol(&code, &data.locale, "narrow")
            .ok()
            .flatten()
            .unwrap_or(code),
        CurrencyDisplay::Symbol => cldr::currency_symbol(&code, &data.locale, "standard")
            .ok()
            .flatten()
            .unwrap_or(code),
    }
}

fn expand_pattern(
    subpattern: &str,
    style: Style,
    options: &NumOpts,
    data: &LocaleData,
) -> (String, String) {
    let first = subpattern.find(|c: char| matches!(c, '0' | '#' | '.' | ','));
    let last = subpattern.rfind(|c: char| matches!(c, '0' | '#' | '.' | ','));
    let (prefix, suffix) = match (first, last) {
        (Some(f), Some(l)) => (&subpattern[..f], &subpattern[l + 1..]),
        _ => return (String::new(), String::new()),
    };
    let mut prefix = prefix.to_string();
    let mut suffix = suffix.to_string();
    match style {
        Style::Percent => {
            prefix = prefix.replace('%', &data.percent);
            suffix = suffix.replace('%', &data.percent);
        }
        Style::Currency => {
            let marker = currency_marker(options, data);
            prefix = prefix.replace('¤', &marker);
            suffix = suffix.replace('¤', &marker);
        }
        Style::Decimal => {}
    }
    (prefix, suffix)
}

fn pattern_for(
    style: Style,
    options: &NumOpts,
    data: &LocaleData,
) -> ((String, String), Option<(String, String)>) {
    let pat = match style {
        Style::Percent => &data.percent_pattern,
        Style::Currency => &data.currency_pattern,
        Style::Decimal => &data.decimal_pattern,
    };
    let mut parts = pat.splitn(2, ';');
    let pos = expand_pattern(parts.next().unwrap_or(""), style, options, data);
    let neg = parts
        .next()
        .map(|neg| expand_pattern(neg, style, options, data));
    (pos, neg)
}

fn group_chunks(int_str: &str, options: &NumOpts, data: &LocaleData) -> Vec<String> {
    let min_group = match options.use_grouping.unwrap_or(UseGrouping::Auto) {
        UseGrouping::Never => return vec![int_str.to_string()],
        UseGrouping::Always => 1,
        UseGrouping::Min2 => 2,
        UseGrouping::Auto => data.min_grouping,
    };
    let size = data.group_size;
    if size == 0 || int_str.len() < size + min_group {
        return vec![int_str.to_string()];
    }
    let mut chunks = Vec::new();
    let mut end = int_str.len();
    while end > 0 {
        let start = end.saturating_sub(size);
        chunks.insert(0, int_str[start..end].to_string());
        end = start;
    }
    chunks
}

fn sign_for(negative: bool, zero: bool, options: &NumOpts) -> Option<bool> {
    // Some(true) = minus, Some(false) = plus, None = no sign
    match options.sign_display.unwrap_or(SignDisplay::Auto) {
        SignDisplay::Always => Some(negative),
        SignDisplay::ExceptZero => {
            if negative {
                Some(true)
            } else if zero {
                None
            } else {
                Some(false)
            }
        }
        SignDisplay::Never => None,
        SignDisplay::Auto | SignDisplay::Negative => {
            if negative {
                Some(true)
            } else {
                None
            }
        }
    }
}

fn append_body(
    pieces: &mut Vec<(String, String)>,
    int_str: &str,
    frac_str: &str,
    data: &LocaleData,
    options: &NumOpts,
) {
    for (i, chunk) in group_chunks(int_str, options, data).iter().enumerate() {
        if i > 0 {
            pieces.push(("group".to_string(), data.group.clone()));
        }
        pieces.push(("integer".to_string(), chunk.clone()));
    }
    if !frac_str.is_empty() {
        pieces.push(("decimal".to_string(), data.decimal.clone()));
        pieces.push(("fraction".to_string(), frac_str.to_string()));
    }
}

fn build_pieces(value: &Dec, options: &NumOpts, locale: &str) -> Vec<(String, String)> {
    let data = locale_data(locale);
    let style = options.style();
    let v = if style == Style::Percent {
        value.mul_pow10(2)
    } else {
        value.clone()
    };
    let negative = v.is_negative();
    let mag = v.abs();
    let (int_str, mut frac_str) = digits_for(&mag, options, style, negative);
    let min_int = options.minimum_integer_digits.unwrap_or(1) as usize;
    let mut int_str = int_str;
    if int_str.len() < min_int {
        int_str = format!("{}{}", "0".repeat(min_int - int_str.len()), int_str);
    }
    if options.trailing_zero_display == Some(TrailingZero::StripIfInteger)
        && frac_str.chars().all(|c| c == '0')
    {
        frac_str.clear();
    }
    let zero = int_str.chars().all(|c| c == '0') && frac_str.chars().all(|c| c == '0');
    let sign = sign_for(negative, zero, options);
    let (pos, neg) = pattern_for(style, options, &data);
    let accounting =
        style == Style::Currency && options.currency_sign == Some(CurrencySign::Accounting);
    let mut pieces = Vec::new();
    if accounting && negative {
        pieces.push(("literal".to_string(), "(".to_string()));
        if !pos.0.is_empty() {
            pieces.push(("literal".to_string(), pos.0.clone()));
        }
        append_body(&mut pieces, &int_str, &frac_str, &data, options);
        if !pos.1.is_empty() {
            pieces.push(("literal".to_string(), pos.1.clone()));
        }
        pieces.push(("literal".to_string(), ")".to_string()));
        return pieces;
    }
    if negative && sign == Some(true) {
        if let Some(neg) = &neg {
            if !neg.0.is_empty() {
                pieces.push(("literal".to_string(), neg.0.clone()));
            }
            append_body(&mut pieces, &int_str, &frac_str, &data, options);
            if !neg.1.is_empty() {
                pieces.push(("literal".to_string(), neg.1.clone()));
            }
            return pieces;
        }
    }
    if !pos.0.is_empty() {
        pieces.push(("literal".to_string(), pos.0.clone()));
    }
    match sign {
        Some(true) => pieces.push(("minusSign".to_string(), data.minus.clone())),
        Some(false) => pieces.push(("plusSign".to_string(), data.plus.clone())),
        None => {}
    }
    append_body(&mut pieces, &int_str, &frac_str, &data, options);
    if !pos.1.is_empty() {
        pieces.push(("literal".to_string(), pos.1.clone()));
    }
    pieces
}

fn format_number(value: &Dec, options: &NumOpts, locale: &str) -> String {
    build_pieces(value, options, locale)
        .into_iter()
        .map(|(_, text)| text)
        .collect()
}

fn number_parts(value: &Dec, options: &NumOpts, locale: &str) -> Vec<Json> {
    build_pieces(value, options, locale)
        .into_iter()
        .map(|(kind, text)| json!({ "type": kind, "value": text }))
        .collect()
}

// ---- the date formatter -----------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateKind {
    Date,
    Time,
    Datetime,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct DateOpts {
    date_fields: Option<String>,
    date_length: Option<String>,
    time_precision: Option<String>,
    time_zone_style: Option<String>,
    hour12: Option<bool>,
    time_zone: Option<String>,
    calendar: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Components {
    y: i32,
    mo: u32,
    d: u32,
    h: u32,
    mi: u32,
    s: u32,
}

const DATE_FIELDS: [&str; 6] = [
    "weekday",
    "day-weekday",
    "month-day",
    "month-day-weekday",
    "year-month-day",
    "year-month-day-weekday",
];
const DATE_LENGTHS: [&str; 3] = ["long", "medium", "short"];
const TIME_PRECISIONS: [&str; 3] = ["hour", "minute", "second"];
const TIME_ZONE_STYLES: [&str; 2] = ["long", "short"];

fn date_skeleton_for(fields: &str, length: &str) -> &'static str {
    match (fields, length) {
        ("weekday", "long") => "EEEE",
        ("weekday", _) => "E",
        ("day-weekday", "long") => "EEEEd",
        ("day-weekday", _) => "Ed",
        ("month-day", "short") => "Md",
        ("month-day", "long") => "MMMMd",
        ("month-day", _) => "MMMd",
        ("month-day-weekday", "short") => "MEd",
        ("month-day-weekday", "long") => "MMMMd",
        ("month-day-weekday", _) => "MMMEd",
        ("year-month-day", "short") => "yMd",
        ("year-month-day", "long") => "yMMMMd",
        ("year-month-day-weekday", "short") => "yMEd",
        ("year-month-day-weekday", "long") => "yMMMMEEEEd",
        ("year-month-day-weekday", _) => "yMMMEd",
        _ => "yMMMd",
    }
}

fn date_length(opts: &DateOpts) -> &str {
    match opts.date_length.as_deref() {
        Some(v) if DATE_LENGTHS.contains(&v) => v,
        _ => "medium",
    }
}

fn calendar_symbols(locale: &str) -> Json {
    cldr::calendar_symbols(locale)
        .ok()
        .flatten()
        .or_else(|| cldr::calendar_symbols("en-US").ok().flatten())
        .unwrap_or(Json::Null)
}

fn sym_at<'a>(value: &'a Json, path: &[&str]) -> Option<&'a Json> {
    let mut cur = value;
    for key in path {
        cur = cur.get(*key)?;
    }
    Some(cur)
}

fn sym_str(value: &Json, path: &[&str], key: &str) -> Option<String> {
    sym_at(value, path)
        .and_then(|v| v.get(key))
        .and_then(Json::as_str)
        .map(str::to_string)
}

fn render_date_pattern(pattern: &str, c: &Components, symbols: &Json) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' {
            if i + 1 < chars.len() && chars[i + 1] == '\'' {
                out.push('\'');
                i += 2;
            } else {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != '\'' {
                    out.push(chars[j]);
                    j += 1;
                }
                i = j + 1;
            }
        } else if ch.is_ascii_alphabetic() {
            let mut j = i;
            while j < chars.len() && chars[j] == ch {
                j += 1;
            }
            out.push_str(&date_field(ch, j - i, c, symbols));
            i = j;
        } else {
            out.push(ch);
            i += 1;
        }
    }
    out
}

fn weekday_index(c: &Components) -> usize {
    // Zeller's congruence (0 = Sunday) for the proleptic gregorian date.
    let (mut y, m, d) = (c.y as i64, c.mo as i64, c.d as i64);
    if m < 3 {
        y -= 1;
    }
    let k = y.rem_euclid(100);
    let j = y.div_euclid(100);
    let mm = if m < 3 { m + 12 } else { m };
    let h = (d + (13 * (mm + 1)) / 5 + k + k / 4 + j / 4 + 5 * j).rem_euclid(7);
    ((h + 6) % 7) as usize
}

fn date_field(letter: char, count: usize, c: &Components, symbols: &Json) -> String {
    match letter {
        'y' => {
            if count == 2 {
                format!("{:02}", c.y.rem_euclid(100))
            } else {
                c.y.to_string()
            }
        }
        'M' => {
            if count <= 2 {
                format!("{:0width$}", c.mo, width = count)
            } else {
                let width = if count >= 4 { "wide" } else { "abbreviated" };
                sym_str(symbols, &["months", "format", width], &c.mo.to_string())
                    .or_else(|| sym_str(symbols, &["months", "format", "wide"], &c.mo.to_string()))
                    .unwrap_or_else(|| c.mo.to_string())
            }
        }
        'd' => {
            if count >= 2 {
                format!("{:02}", c.d)
            } else {
                c.d.to_string()
            }
        }
        'E' | 'e' | 'c' => {
            let width = if count >= 4 { "wide" } else { "abbreviated" };
            let key = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"][weekday_index(c)];
            sym_str(symbols, &["days", "format", width], key).unwrap_or_default()
        }
        'H' => format!("{:0width$}", c.h, width = count),
        'h' => {
            let hour = c.h % 12;
            let hour = if hour == 0 { 12 } else { hour };
            format!("{:0width$}", hour, width = count)
        }
        'm' => format!("{:0width$}", c.mi, width = count),
        's' => format!("{:0width$}", c.s, width = count),
        'a' => {
            let key = if c.h < 12 { "am" } else { "pm" };
            sym_str(symbols, &["dayPeriods", "format", "wide"], key)
                .or_else(|| sym_str(symbols, &["dayPeriods", "format", "abbreviated"], key))
                .unwrap_or_default()
        }
        'G' => {
            let width = if count >= 4 { "wide" } else { "abbreviated" };
            let key = if c.y < 0 { "0" } else { "1" };
            sym_str(symbols, &["eras", width], key).unwrap_or_default()
        }
        'Q' | 'q' => {
            let quarter = ((c.mo - 1) / 3) + 1;
            if count <= 2 {
                quarter.to_string()
            } else {
                sym_str(symbols, &["quarters", "abbreviated"], &quarter.to_string())
                    .unwrap_or_default()
            }
        }
        _ => String::new(),
    }
}

fn format_date(components: &Components, kind: DateKind, opts: &DateOpts, locale: &str) -> String {
    let symbols = calendar_symbols(locale);
    let length = date_length(opts).to_string();
    match kind {
        DateKind::Time => format_time(components, opts, locale, &symbols),
        DateKind::Datetime => {
            let separator = cldr::date_pattern(locale, "datetime", &length)
                .ok()
                .flatten()
                .unwrap_or_else(|| "{1}, {0}".to_string());
            let fields = opts
                .date_fields
                .clone()
                .filter(|f| DATE_FIELDS.contains(&f.as_str()))
                .unwrap_or_else(|| "year-month-day".to_string());
            let skeleton = date_skeleton_for(&fields, &length);
            let pattern = cldr::date_skeleton(locale, skeleton)
                .ok()
                .flatten()
                .or_else(|| cldr::date_pattern(locale, "date", &length).ok().flatten())
                .unwrap_or_else(|| "yMMMd".to_string());
            let date = render_date_pattern(&pattern, components, &symbols);
            let time = format_time(components, opts, locale, &symbols);
            separator.replace("{1}", &date).replace("{0}", &time)
        }
        DateKind::Date => {
            let fields = opts
                .date_fields
                .clone()
                .filter(|f| DATE_FIELDS.contains(&f.as_str()))
                .unwrap_or_else(|| "year-month-day".to_string());
            let skeleton = date_skeleton_for(&fields, &length);
            let pattern = cldr::date_skeleton(locale, skeleton)
                .ok()
                .flatten()
                .or_else(|| cldr::date_pattern(locale, "date", &length).ok().flatten())
                .unwrap_or_else(|| "yMMMd".to_string());
            render_date_pattern(&pattern, components, &symbols)
        }
    }
}

fn format_time(components: &Components, opts: &DateOpts, locale: &str, symbols: &Json) -> String {
    let precision = match opts.time_precision.as_deref() {
        Some(v) if TIME_PRECISIONS.contains(&v) => v,
        _ => "minute",
    };
    let hour12 = opts.hour12;
    let skeleton = match precision {
        "hour" => {
            if hour12 == Some(false) {
                "H"
            } else {
                "h"
            }
        }
        "second" => {
            if hour12 == Some(false) {
                "Hms"
            } else {
                "hms"
            }
        }
        _ => {
            if hour12 == Some(false) {
                "Hm"
            } else {
                "hm"
            }
        }
    };
    let pattern = cldr::date_skeleton(locale, skeleton)
        .ok()
        .flatten()
        .or_else(|| cldr::date_pattern(locale, "time", "medium").ok().flatten())
        .unwrap_or_else(|| "h:mm a".to_string());
    render_date_pattern(&pattern, components, &symbols)
}

// ---- resolved values --------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirOption {
    Ltr,
    Rtl,
    Auto,
    Inherit,
}

#[derive(Debug, Clone)]
struct RVal {
    kind: RKind,
    dir_option: Option<DirOption>,
    id: Option<String>,
}

#[derive(Debug, Clone)]
enum RKind {
    Fallback(String),
    Str {
        value: String,
        locale: Option<String>,
    },
    Num(NumVal),
    Date(DateVal),
    Unknown {
        value: String,
    },
    /// A host function's value (rhoella/rhoella#411).
    Host(std::sync::Arc<dyn Mf2HostValue>),
}

#[derive(Debug, Clone)]
struct NumVal {
    value: Dec,
    options: NumOpts,
    select_mode: Option<SelectMode>,
    select_explicit: bool,
    locale: String,
}

#[derive(Debug, Clone)]
struct DateVal {
    components: Components,
    kind: DateKind,
    options: DateOpts,
    locale: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dir {
    Ltr,
    Rtl,
    Unknown,
}

impl RVal {
    fn fallback(source: impl Into<String>) -> RVal {
        RVal {
            kind: RKind::Fallback(source.into()),
            dir_option: None,
            id: None,
        }
    }

    fn string(value: impl Into<String>, locale: Option<String>) -> RVal {
        RVal {
            kind: RKind::Str {
                value: value.into(),
                locale,
            },
            dir_option: None,
            id: None,
        }
    }

    fn number(
        value: Dec,
        options: NumOpts,
        select_mode: Option<SelectMode>,
        select_explicit: bool,
        locale: &str,
    ) -> RVal {
        RVal {
            kind: RKind::Num(NumVal {
                value,
                options,
                select_mode,
                select_explicit,
                locale: locale.to_string(),
            }),
            dir_option: None,
            id: None,
        }
    }

    fn unknown(value: impl Into<String>) -> RVal {
        RVal {
            kind: RKind::Unknown {
                value: value.into(),
            },
            dir_option: None,
            id: None,
        }
    }

    fn is_fallback(&self) -> bool {
        matches!(self.kind, RKind::Fallback(_))
    }

    fn unwrap_text(&self) -> Option<String> {
        match &self.kind {
            RKind::Fallback(_) => None,
            RKind::Str { value, .. } => Some(value.clone()),
            RKind::Num(n) => Some(n.value.to_plain_string()),
            RKind::Date(d) => Some(format_date(&d.components, d.kind, &d.options, &d.locale)),
            RKind::Unknown { value } => Some(value.clone()),
            RKind::Host(h) => Some(match h.unwrap_value() {
                Mf2HostOperand::Text(text) => text,
                Mf2HostOperand::Number(n) => format!("{n}"),
                Mf2HostOperand::Bool(b) => b.to_string(),
            }),
        }
    }

    fn direction(&self) -> Dir {
        match &self.kind {
            RKind::Num(_) => Dir::Ltr,
            RKind::Host(h) => match h.is_ltr() {
                Some(true) => Dir::Ltr,
                Some(false) => Dir::Rtl,
                None => Dir::Unknown,
            },
            _ => Dir::Unknown,
        }
    }

    fn effective_direction(&self) -> Dir {
        match self.dir_option {
            Some(DirOption::Ltr) => Dir::Ltr,
            Some(DirOption::Rtl) => Dir::Rtl,
            Some(DirOption::Auto) => Dir::Unknown,
            _ => self.direction(),
        }
    }

    fn isolate(&self) -> bool {
        matches!(self.dir_option, Some(d) if d != DirOption::Inherit)
    }

    fn selectable(&self) -> bool {
        matches!(&self.kind, RKind::Str { .. })
            || matches!(&self.kind, RKind::Num(n) if n.select_mode.is_some())
            || matches!(&self.kind, RKind::Host(h) if h.selectable())
    }

    fn to_text(&self, locale: &str) -> Result<String, (String, String)> {
        match &self.kind {
            RKind::Fallback(source) => Ok(format!("{{{source}}}")),
            RKind::Str { value, .. } => Ok(value.clone()),
            RKind::Num(n) => Ok(format_number(
                &n.value,
                &n.options,
                if n.locale.is_empty() {
                    locale
                } else {
                    &n.locale
                },
            )),
            RKind::Date(d) => Ok(format_date(
                &d.components,
                d.kind,
                &d.options,
                if d.locale.is_empty() {
                    locale
                } else {
                    &d.locale
                },
            )),
            RKind::Unknown { value } => Ok(value.clone()),
            RKind::Host(h) => h.format(),
        }
    }

    fn parts(&self, locale: &str) -> Vec<Json> {
        match &self.kind {
            RKind::Fallback(source) => vec![json!({ "type": "fallback", "source": source })],
            RKind::Str { value, locale: loc } => {
                let mut part = serde_json::Map::new();
                part.insert("type".into(), json!("string"));
                part.insert("value".into(), json!(value));
                part.insert(
                    "locale".into(),
                    json!(loc.clone().unwrap_or_else(|| locale.to_string())),
                );
                if let Some(dir) = self.dir_option {
                    if dir != DirOption::Inherit {
                        part.insert("dir".into(), json!(dir_str(dir)));
                    }
                }
                if let Some(id) = &self.id {
                    part.insert("id".into(), json!(id));
                }
                vec![Json::Object(part)]
            }
            RKind::Num(n) => {
                let loc = if n.locale.is_empty() {
                    locale
                } else {
                    &n.locale
                };
                vec![json!({
                    "type": "number",
                    "locale": loc,
                    "parts": number_parts(&n.value, &n.options, loc)
                })]
            }
            RKind::Date(d) => {
                let loc = if d.locale.is_empty() {
                    locale
                } else {
                    &d.locale
                };
                vec![json!({
                    "type": "datetime",
                    "value": format_date(&d.components, d.kind, &d.options, loc),
                    "locale": loc
                })]
            }
            RKind::Unknown { .. } => vec![json!({ "type": "unknown" })],
            RKind::Host(h) => h.parts().unwrap_or_default(),
        }
    }
}

fn dir_str(dir: DirOption) -> &'static str {
    match dir {
        DirOption::Ltr => "ltr",
        DirOption::Rtl => "rtl",
        DirOption::Auto => "auto",
        DirOption::Inherit => "inherit",
    }
}

/// A resolved option value: the unwrapped value and whether it was set
/// by a literal.
#[derive(Debug, Clone)]
struct ROpt {
    value: OptValue,
    literal: bool,
}

#[derive(Debug, Clone)]
enum OptValue {
    Text(String),
    Num(Dec),
    Bool(bool),
}

impl OptValue {
    fn as_text(&self) -> String {
        match self {
            OptValue::Text(s) => s.clone(),
            OptValue::Num(d) => d.to_plain_string(),
            OptValue::Bool(b) => b.to_string(),
        }
    }

    fn digit_size(&self) -> Option<u32> {
        match self {
            OptValue::Text(s) => {
                if s == "0"
                    || (s.len() <= 2
                        && s.chars().all(|c| c.is_ascii_digit())
                        && !s.starts_with('0'))
                {
                    s.parse::<u32>().ok()
                } else {
                    None
                }
            }
            OptValue::Num(d) => {
                if d.is_integer() && !d.is_negative() {
                    let (i, f) = d.int_frac();
                    if f.is_empty() && !i.is_empty() && i != "0" && i.len() <= 2 {
                        i.parse::<u32>().ok()
                    } else if d.is_zero() {
                        Some(0)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            OptValue::Bool(_) => None,
        }
    }

    fn integer(&self) -> Option<i64> {
        match self {
            OptValue::Num(d) if d.is_integer() && !d.is_negative() => {
                d.to_i128().and_then(|v| i64::try_from(v).ok())
            }
            OptValue::Text(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => {
                s.parse::<i64>().ok()
            }
            _ => None,
        }
    }
}

// ---- the evaluator ----------------------------------------------------------

/// The function a name resolves to: a host entry (an owned Arc, so the
/// borrow of the evaluator ends) or a builtin.
enum FunctionKind {
    Host(std::sync::Arc<dyn Mf2HostFunction>),
    Builtin(&'static str),
}

struct Evaluator<'a> {
    message: &'a Mf2Message,
    locale: String,
    params: HashMap<String, Mf2Value>,
    declarations: HashMap<String, usize>,
    memo: HashMap<String, RVal>,
    errors: Vec<Mf2Issue>,
    isolation: Mf2BidiIsolation,
    msgdir: Dir,
    /// The host-function registry (rhoella/rhoella#411); None on the
    /// builtin-only entry points.
    functions: Option<&'a Mf2HostFunctions>,
}

impl<'a> Evaluator<'a> {
    fn new(
        message: &'a Mf2Message,
        locale: &str,
        params: &HashMap<String, Mf2Value>,
        isolation: Mf2BidiIsolation,
        functions: Option<&'a Mf2HostFunctions>,
    ) -> Self {
        let loc = if locale.is_empty() {
            "en-US".to_string()
        } else {
            locale.to_string()
        };
        let mut params_keyed = HashMap::new();
        for (key, value) in params {
            params_keyed.insert(canonical_key(key), value.clone());
        }
        let mut declarations = HashMap::new();
        for (index, declaration) in message.declarations.iter().enumerate() {
            let name = match declaration {
                Mf2Declaration::Input { name, .. } => name,
                Mf2Declaration::Local { name, .. } => name,
            };
            declarations.insert(canonical_key(name), index);
        }
        let msgdir = if isolation == Mf2BidiIsolation::Default {
            message_direction(&loc)
        } else {
            Dir::Ltr
        };
        Evaluator {
            message,
            locale: loc,
            params: params_keyed,
            declarations,
            memo: HashMap::new(),
            errors: Vec::new(),
            isolation,
            msgdir,
            functions,
        }
    }

    fn emit(&mut self, kind: &str, message: impl Into<String>) {
        self.errors.push(Mf2Issue {
            kind: kind.to_string(),
            message: message.into(),
        });
    }

    // ---- selection ----

    fn select_pattern(&mut self) -> Vec<Mf2Element> {
        let selectors = match &self.message.body {
            Mf2Body::Pattern(pattern) => return pattern.clone(),
            Mf2Body::Select { selectors, .. } => selectors.clone(),
        };
        let variants = match &self.message.body {
            Mf2Body::Select { variants, .. } => variants.clone(),
            _ => unreachable!(),
        };
        let mut resolved: Vec<Option<RVal>> = Vec::new();
        for selector in &selectors {
            let value = self.resolve_variable(selector);
            if value.selectable() {
                resolved.push(Some(value));
            } else {
                self.emit(
                    "bad-selector",
                    format!("selector ${selector} cannot be used for selection"),
                );
                resolved.push(None);
            }
        }
        let mut best: Option<&Mf2Variant> = None;
        for variant in &variants {
            if !self.selectors_match(&resolved, &variant.keys) {
                continue;
            }
            match best {
                None => best = Some(variant),
                Some(current) => {
                    if self.selectors_compare(&resolved, &variant.keys, &current.keys) {
                        best = Some(variant);
                    }
                }
            }
        }
        best.map(|v| v.pattern.clone()).unwrap_or_default()
    }

    fn selectors_match(&mut self, selectors: &[Option<RVal>], keys: &[Mf2Key]) -> bool {
        for (i, key) in keys.iter().enumerate() {
            let Mf2Key::Literal(text) = key else {
                continue;
            };
            let Some(Some(sel)) = selectors.get(i) else {
                return false;
            };
            let key_norm = canonical_key(text);
            if !self.value_match(sel, &key_norm) {
                return false;
            }
        }
        true
    }

    fn selectors_compare(
        &mut self,
        selectors: &[Option<RVal>],
        keys1: &[Mf2Key],
        keys2: &[Mf2Key],
    ) -> bool {
        for (i, key1) in keys1.iter().enumerate() {
            let key2 = &keys2[i];
            let star1 = matches!(key1, Mf2Key::Catchall);
            let star2 = matches!(key2, Mf2Key::Catchall);
            if star1 && !star2 {
                return false;
            }
            if !star1 && star2 {
                return true;
            }
            if star1 {
                continue;
            }
            let (Mf2Key::Literal(t1), Mf2Key::Literal(t2)) = (key1, key2) else {
                continue;
            };
            let k1 = canonical_key(t1);
            let k2 = canonical_key(t2);
            if k1 == k2 {
                continue;
            }
            return match selectors.get(i) {
                Some(Some(sel)) => self.value_better_than(sel, &k1, &k2),
                _ => false,
            };
        }
        false
    }

    fn value_match(&mut self, value: &RVal, key: &str) -> bool {
        match &value.kind {
            RKind::Host(h) => h.matches(key),
            RKind::Str { value: text, .. } => key == canonical_key(text),
            RKind::Num(n) => {
                if dec_is_number_literal(key) {
                    key == num_exact_serialization(n)
                } else if matches!(key, "zero" | "one" | "two" | "few" | "many" | "other") {
                    num_keyword(n, &self.locale).as_deref() == Some(key)
                } else {
                    self.emit(
                        "bad-variant-key",
                        format!("key {key:?} is not a valid key for a number selector"),
                    );
                    false
                }
            }
            _ => false,
        }
    }

    fn value_better_than(&self, value: &RVal, k1: &str, k2: &str) -> bool {
        match &value.kind {
            RKind::Num(_) => dec_is_number_literal(k1) && !dec_is_number_literal(k2),
            RKind::Host(h) => h.better_than(k1, k2),
            _ => false,
        }
    }

    // ---- resolution ----

    fn resolve_expression(&mut self, expr: &Mf2Expr) -> RVal {
        if let Some(function) = &expr.function {
            let operand = match &expr.operand {
                None => None,
                Some(Mf2Operand::Variable(name)) => Some(self.resolve_variable(name)),
                Some(Mf2Operand::Literal { value, .. }) => Some(RVal::string(value.clone(), None)),
            };
            return self.resolve_function(expr, function, operand);
        }
        match &expr.operand {
            Some(Mf2Operand::Variable(name)) => self.resolve_variable(name),
            Some(Mf2Operand::Literal { value, .. }) => RVal::string(value.clone(), None),
            None => RVal::fallback("\u{FFFD}"),
        }
    }

    fn resolve_variable(&mut self, name: &str) -> RVal {
        let key = canonical_key(name);
        if let Some(value) = self.memo.get(&key) {
            // A variable whose resolved value is a fallback renders as the
            // variable's own fallback source ($name), not the declaration's.
            return resourced_fallback(value, name);
        }
        let value = if let Some(&index) = self.declarations.get(&key) {
            self.resolve_declaration(index)
        } else if let Some(raw) = self.params.get(&key).cloned() {
            self.external_value(raw)
        } else {
            self.emit(
                "unresolved-variable",
                format!("variable ${name} is not available"),
            );
            RVal::fallback(format!("${name}"))
        };
        self.memo.insert(key, value.clone());
        resourced_fallback(&value, name)
    }

    fn external_value(&self, raw: Mf2Value) -> RVal {
        match raw {
            Mf2Value::Text(text) => RVal::string(text, None),
            Mf2Value::Number(value) => {
                let dec = Dec::from_f64(value);
                let mut options = NumOpts::default();
                options.style = Some(Style::Decimal);
                RVal::number(dec, options, Some(SelectMode::Plural), false, &self.locale)
            }
            Mf2Value::Bool(b) => RVal::unknown(if b { "true" } else { "false" }),
        }
    }

    fn resolve_declaration(&mut self, index: usize) -> RVal {
        let declaration = self.message.declarations[index].clone();
        match declaration {
            Mf2Declaration::Input { name, expr } => {
                let key = canonical_key(&name);
                let operand = if let Some(raw) = self.params.get(&key).cloned() {
                    self.external_value(raw)
                } else {
                    self.emit(
                        "unresolved-variable",
                        format!("variable ${name} is not available"),
                    );
                    RVal::fallback(format!("${name}"))
                };
                if let Some(function) = &expr.function {
                    self.resolve_function(&expr, function, Some(operand))
                } else {
                    operand
                }
            }
            Mf2Declaration::Local { expr, .. } => self.resolve_expression(&expr),
        }
    }

    fn find_function(&self, name: &str) -> Option<FunctionKind> {
        // The host registry wins (rhoella/rhoella#411), then the default
        // builtins.
        if let Some(functions) = self.functions {
            if let Some(host) = functions.get(name) {
                return Some(FunctionKind::Host(host.clone()));
            }
        }
        match name {
            "string" => Some(FunctionKind::Builtin("string")),
            "number" => Some(FunctionKind::Builtin("number")),
            "integer" => Some(FunctionKind::Builtin("integer")),
            "percent" => Some(FunctionKind::Builtin("percent")),
            "offset" => Some(FunctionKind::Builtin("offset")),
            "currency" => Some(FunctionKind::Builtin("currency")),
            "date" => Some(FunctionKind::Builtin("date")),
            "time" => Some(FunctionKind::Builtin("time")),
            "datetime" => Some(FunctionKind::Builtin("datetime")),
            "spellout" => Some(FunctionKind::Builtin("spellout")),
            "ordinal" => Some(FunctionKind::Builtin("ordinal")),
            _ => None,
        }
    }

    fn resolve_function(
        &mut self,
        expr: &Mf2Expr,
        function: &Mf2Function,
        operand: Option<RVal>,
    ) -> RVal {
        let source = fallback_source(expr);
        let handler = self.find_function(&function.name);

        // An unresolved operand falls back for every builtin but :string;
        // a host function sees the fallback operand and decides (the
        // Ruby reference's handler contract).
        let operand_is_fallback = matches!(&operand, Some(v) if v.is_fallback());
        if operand_is_fallback
            && !matches!(
                handler,
                Some(FunctionKind::Host(_)) | Some(FunctionKind::Builtin("string"))
            )
        {
            if handler.is_none() {
                self.emit(
                    "unknown-function",
                    format!("unknown function :{}", function.name),
                );
            } else {
                self.emit(
                    "bad-operand",
                    format!("the operand of :{} is unresolved", function.name),
                );
            }
            return RVal::fallback(source);
        }
        let Some(handler) = handler else {
            self.emit(
                "unknown-function",
                format!("unknown function :{}", function.name),
            );
            return RVal::fallback(source);
        };

        let mut options = self.resolve_options(&function.options);
        let (dir_option, id) = self.extract_u_options(&mut options, false);
        let mut result = match handler {
            FunctionKind::Builtin(name) => {
                self.call_builtin(name, operand.as_ref(), &options, &source)
            }
            FunctionKind::Host(host) => {
                let host_operand = operand.as_ref().map(|value| match &value.kind {
                    RKind::Host(h) => Mf2HostOperandRef::Host(h.as_ref()),
                    RKind::Num(n) => Mf2HostOperandRef::Number(
                        n.value.to_plain_string().parse::<f64>().unwrap_or(f64::NAN),
                    ),
                    RKind::Str { value, .. } => Mf2HostOperandRef::Text(value),
                    RKind::Unknown { value } => Mf2HostOperandRef::Unknown(value),
                    RKind::Fallback(source) => Mf2HostOperandRef::Fallback(source),
                    RKind::Date(_) => Mf2HostOperandRef::Unknown(""),
                });
                let host_options: HashMap<String, Mf2HostOption> = options
                    .iter()
                    .map(|(name, ropt)| {
                        let value = match &ropt.value {
                            OptValue::Text(text) => Mf2HostOperand::Text(text.clone()),
                            OptValue::Num(dec) => Mf2HostOperand::Number(
                                dec.to_plain_string().parse::<f64>().unwrap_or(f64::NAN),
                            ),
                            OptValue::Bool(flag) => Mf2HostOperand::Bool(*flag),
                        };
                        (
                            name.clone(),
                            Mf2HostOption {
                                value,
                                literal: ropt.literal,
                            },
                        )
                    })
                    .collect();
                let mut ctx = Mf2HostContext {
                    locale: &self.locale,
                    errors: &mut self.errors,
                };
                match host.resolve(host_operand, &host_options, &mut ctx) {
                    Some(value) => RVal {
                        kind: RKind::Host(value),
                        dir_option: None,
                        id: None,
                    },
                    None => RVal::fallback(source),
                }
            }
        };
        if let Some(dir) = dir_option {
            result.dir_option = Some(dir);
        }
        if let Some(id) = id {
            result.id = Some(id);
        }
        result
    }

    fn resolve_options(&mut self, option_list: &[Mf2Option]) -> HashMap<String, ROpt> {
        let mut result = HashMap::new();
        for option in option_list {
            match &option.value {
                Mf2OptionValue::Literal { value: text, .. } => {
                    result.insert(
                        option.name.clone(),
                        ROpt {
                            value: OptValue::Text(text.clone()),
                            literal: true,
                        },
                    );
                }
                Mf2OptionValue::Variable(name) => {
                    let value = self.resolve_variable(name);
                    if value.is_fallback() {
                        self.emit(
                            "bad-option",
                            format!("the {} option is unresolved", option.name),
                        );
                        continue;
                    }
                    let opt_value = match &value.kind {
                        RKind::Num(n) => OptValue::Num(n.value.clone()),
                        RKind::Str { value, .. } => OptValue::Text(value.clone()),
                        RKind::Unknown { value } => OptValue::Bool(value == "true"),
                        RKind::Host(h) => match h.unwrap_value() {
                            Mf2HostOperand::Text(text) => OptValue::Text(text),
                            Mf2HostOperand::Number(n) => {
                                OptValue::Num(Dec::parse(&format!("{n}")).unwrap_or(Dec {
                                    neg: false,
                                    digits: vec![0],
                                    exp: 0,
                                }))
                            }
                            Mf2HostOperand::Bool(flag) => OptValue::Bool(flag),
                        },
                        _ => OptValue::Text(value.unwrap_text().unwrap_or_default()),
                    };
                    result.insert(
                        option.name.clone(),
                        ROpt {
                            value: opt_value,
                            literal: false,
                        },
                    );
                }
            }
        }
        result
    }

    /// u:dir and u:id: processed and removed before a handler sees the
    /// options.
    fn extract_u_options(
        &mut self,
        options: &mut HashMap<String, ROpt>,
        markup: bool,
    ) -> (Option<DirOption>, Option<String>) {
        let keys: Vec<String> = options
            .keys()
            .filter(|k| k.starts_with("u:"))
            .cloned()
            .collect();
        let mut dir_option = None;
        let mut id = None;
        for name in keys {
            let Some(ropt) = options.remove(&name) else {
                continue;
            };
            match name.as_str() {
                "u:dir" => {
                    if markup {
                        self.emit("bad-option", "u:dir is not allowed on markup");
                        continue;
                    }
                    let text = ropt.value.as_text();
                    let sym = match text.as_str() {
                        "ltr" => Some(DirOption::Ltr),
                        "rtl" => Some(DirOption::Rtl),
                        "auto" => Some(DirOption::Auto),
                        "inherit" => Some(DirOption::Inherit),
                        _ => None,
                    };
                    match sym {
                        Some(s) => dir_option = Some(s),
                        None => self.emit("bad-option", format!("invalid u:dir value {text:?}")),
                    }
                }
                "u:id" => match ropt.value {
                    OptValue::Text(text) => id = Some(text),
                    other => self.emit(
                        "bad-option",
                        format!("invalid u:id value {:?}", other.as_text()),
                    ),
                },
                _ => {}
            }
        }
        (dir_option, id)
    }

    // ---- formatting ----

    fn format(&mut self) -> String {
        let pattern = self.select_pattern();
        let mut out = String::new();
        for element in &pattern {
            match element {
                Mf2Element::Text(text) => out.push_str(text),
                Mf2Element::Placeholder(Mf2Placeholder::Markup(markup)) => {
                    self.markup_part(markup);
                }
                Mf2Element::Placeholder(Mf2Placeholder::Expr(expr)) => {
                    let value = self.resolve_expression(expr);
                    let text = self.value_text(&value, expr);
                    if let Some((open, close)) = self.isolation_for(&value) {
                        out.push_str(&open);
                        out.push_str(&text);
                        out.push_str(&close);
                    } else {
                        out.push_str(&text);
                    }
                }
            }
        }
        out
    }

    fn format_parts(&mut self) -> Vec<Json> {
        let pattern = self.select_pattern();
        let mut out: Vec<Json> = Vec::new();
        for element in &pattern {
            match element {
                Mf2Element::Text(text) => out.push(json!({ "type": "text", "value": text })),
                Mf2Element::Placeholder(Mf2Placeholder::Markup(markup)) => {
                    out.push(self.markup_part(markup));
                }
                Mf2Element::Placeholder(Mf2Placeholder::Expr(expr)) => {
                    let mut value = self.resolve_expression(expr);
                    let mut value_parts = match value.to_text(&self.locale) {
                        Ok(_) => value.parts(&self.locale),
                        Err((kind, message)) => {
                            self.emit(&kind, message);
                            value = RVal::fallback(fallback_source(expr));
                            value.parts(&self.locale)
                        }
                    };
                    if let Some((open, close)) = self.isolation_for(&value) {
                        out.push(json!({ "type": "bidiIsolation", "value": open }));
                        out.append(&mut value_parts);
                        out.push(json!({ "type": "bidiIsolation", "value": close }));
                    } else {
                        out.append(&mut value_parts);
                    }
                }
            }
        }
        out
    }

    fn value_text(&mut self, value: &RVal, expr: &Mf2Expr) -> String {
        match value.to_text(&self.locale) {
            Ok(text) => text,
            Err((kind, message)) => {
                self.emit(&kind, message);
                format!("{{{}}}", fallback_source(expr))
            }
        }
    }

    fn isolation_for(&self, value: &RVal) -> Option<(String, String)> {
        if self.isolation == Mf2BidiIsolation::None {
            return None;
        }
        let dir = value.effective_direction();
        if dir == Dir::Ltr && self.msgdir == Dir::Ltr && !value.isolate() {
            return None;
        }
        let open = match dir {
            Dir::Ltr => "\u{2066}",
            Dir::Rtl => "\u{2067}",
            Dir::Unknown => "\u{2068}",
        };
        Some((open.to_string(), "\u{2069}".to_string()))
    }

    fn markup_part(&mut self, markup: &Mf2Markup) -> Json {
        let mut options_map: serde_json::Map<String, Json> = serde_json::Map::new();
        let mut id: Option<String> = None;
        for option in &markup.options {
            let ropt = match &option.value {
                Mf2OptionValue::Literal { value: text, .. } => ROpt {
                    value: OptValue::Text(text.clone()),
                    literal: true,
                },
                Mf2OptionValue::Variable(name) => {
                    let value = self.resolve_variable(name);
                    if value.is_fallback() {
                        self.emit(
                            "bad-option",
                            format!("the {} option is unresolved", option.name),
                        );
                        continue;
                    }
                    ROpt {
                        value: match &value.kind {
                            RKind::Str { value, .. } => OptValue::Text(value.clone()),
                            RKind::Num(n) => OptValue::Num(n.value.clone()),
                            RKind::Unknown { value } => OptValue::Bool(value == "true"),
                            _ => OptValue::Text(value.unwrap_text().unwrap_or_default()),
                        },
                        literal: false,
                    }
                }
            };
            if option.name == "u:id" {
                match ropt.value {
                    OptValue::Text(text) => id = Some(text),
                    other => self.emit(
                        "bad-option",
                        format!("invalid u:id value {:?}", other.as_text()),
                    ),
                }
            } else if option.name == "u:dir" {
                self.emit("bad-option", "u:dir is not allowed on markup");
            } else if !option.name.starts_with("u:") {
                options_map.insert(option.name.clone(), Json::String(ropt.value.as_text()));
            }
        }
        let kind = match markup.kind {
            Mf2MarkupKind::Open => "open",
            Mf2MarkupKind::Close => "close",
            Mf2MarkupKind::Standalone => "standalone",
        };
        let mut part = serde_json::Map::new();
        part.insert("type".into(), json!("markup"));
        part.insert("kind".into(), json!(kind));
        part.insert("name".into(), json!(markup.name));
        if let Some(id) = id {
            part.insert("id".into(), json!(id));
        }
        if !options_map.is_empty() {
            part.insert("options".into(), Json::Object(options_map));
        }
        Json::Object(part)
    }

    // ---- the builtin functions ----

    fn call_builtin(
        &mut self,
        name: &str,
        operand: Option<&RVal>,
        options: &HashMap<String, ROpt>,
        source: &str,
    ) -> RVal {
        match name {
            "string" => self.builtin_string(operand, source),
            "number" => self.builtin_number(operand, options, source, "number"),
            "integer" => self.builtin_number(operand, options, source, "integer"),
            "percent" => self.builtin_number(operand, options, source, "percent"),
            "offset" => self.builtin_offset(operand, options, source),
            "currency" => self.builtin_currency(operand, options, source),
            "date" => self.builtin_date(operand, options, source, DateKind::Date),
            "time" => self.builtin_date(operand, options, source, DateKind::Time),
            "datetime" => self.builtin_date(operand, options, source, DateKind::Datetime),
            "spellout" => self.builtin_spellout(operand, source, false),
            "ordinal" => self.builtin_spellout(operand, source, true),
            _ => RVal::fallback(source),
        }
    }

    fn char_is_literal_dec(text: &str) -> Option<Dec> {
        Dec::parse(text)
    }

    fn numeric_operand(&mut self, operand: Option<&RVal>) -> Option<Dec> {
        match operand {
            None => {
                self.emit("bad-operand", "a numeric operand is required");
                None
            }
            Some(v) => match &v.kind {
                RKind::Num(n) => Some(n.value.clone()),
                RKind::Str { value, .. } => match Self::char_is_literal_dec(value) {
                    Some(d) => Some(d),
                    None => {
                        self.emit("bad-operand", format!("{value:?} is not a numeric value"));
                        None
                    }
                },
                RKind::Unknown { value } => {
                    self.emit("bad-operand", format!("{value:?} is not a numeric value"));
                    None
                }
                _ => {
                    self.emit("bad-operand", "a numeric operand is required");
                    None
                }
            },
        }
    }

    fn builtin_string(&mut self, operand: Option<&RVal>, source: &str) -> RVal {
        match operand {
            None => {
                self.emit("bad-operand", ":string requires an operand");
                RVal::fallback(source)
            }
            Some(v) => match &v.kind {
                RKind::Fallback(_) => RVal::string("", Some(self.locale.clone())),
                RKind::Str { value, .. } => RVal::string(value.clone(), Some(self.locale.clone())),
                RKind::Num(n) => RVal::string(n.value.to_plain_string(), Some(self.locale.clone())),
                RKind::Date(d) => RVal::string(
                    format_date(&d.components, d.kind, &d.options, &self.locale),
                    Some(self.locale.clone()),
                ),
                RKind::Unknown { value } => RVal::string(value.clone(), Some(self.locale.clone())),
                RKind::Host(h) => {
                    RVal::string(h.format().unwrap_or_default(), Some(self.locale.clone()))
                }
            },
        }
    }

    fn normalize_number_options(&mut self, options: &HashMap<String, ROpt>) -> NumOpts {
        let mut out = NumOpts::default();
        for (name, ropt) in options {
            let text = ropt.value.as_text();
            match name.as_str() {
                "signDisplay" => match text.as_str() {
                    "auto" => out.sign_display = Some(SignDisplay::Auto),
                    "always" => out.sign_display = Some(SignDisplay::Always),
                    "exceptZero" => out.sign_display = Some(SignDisplay::ExceptZero),
                    "negative" => out.sign_display = Some(SignDisplay::Negative),
                    "never" => out.sign_display = Some(SignDisplay::Never),
                    _ => self.emit(
                        "bad-option",
                        format!("invalid value {text:?} for the signDisplay option"),
                    ),
                },
                "useGrouping" => match text.as_str() {
                    "auto" => out.use_grouping = Some(UseGrouping::Auto),
                    "always" | "true" => out.use_grouping = Some(UseGrouping::Always),
                    "never" | "false" => out.use_grouping = Some(UseGrouping::Never),
                    "min2" => out.use_grouping = Some(UseGrouping::Min2),
                    _ => self.emit(
                        "bad-option",
                        format!("invalid value {text:?} for the useGrouping option"),
                    ),
                },
                "trailingZeroDisplay" => match text.as_str() {
                    "auto" => out.trailing_zero_display = Some(TrailingZero::Auto),
                    "stripIfInteger" => {
                        out.trailing_zero_display = Some(TrailingZero::StripIfInteger)
                    }
                    _ => self.emit(
                        "bad-option",
                        format!("invalid value {text:?} for the trailingZeroDisplay option"),
                    ),
                },
                "roundingPriority" => match text.as_str() {
                    "auto" => out.rounding_priority = Some(RoundingPriority::Auto),
                    "morePrecision" => {
                        out.rounding_priority = Some(RoundingPriority::MorePrecision)
                    }
                    "lessPrecision" => {
                        out.rounding_priority = Some(RoundingPriority::LessPrecision)
                    }
                    _ => self.emit(
                        "bad-option",
                        format!("invalid value {text:?} for the roundingPriority option"),
                    ),
                },
                "roundingMode" => {
                    let mode = match text.as_str() {
                        "ceil" => Some(RoundMode::Ceil),
                        "floor" => Some(RoundMode::Floor),
                        "expand" => Some(RoundMode::Expand),
                        "trunc" => Some(RoundMode::Trunc),
                        "halfCeil" => Some(RoundMode::HalfCeil),
                        "halfFloor" => Some(RoundMode::HalfFloor),
                        "halfExpand" => Some(RoundMode::HalfExpand),
                        "halfTrunc" => Some(RoundMode::HalfTrunc),
                        "halfEven" => Some(RoundMode::HalfEven),
                        _ => None,
                    };
                    match mode {
                        Some(m) => out.rounding_mode = Some(m),
                        None => self.emit(
                            "bad-option",
                            format!("invalid value {text:?} for the roundingMode option"),
                        ),
                    }
                }
                "currencySign" => match text.as_str() {
                    "standard" => out.currency_sign = Some(CurrencySign::Standard),
                    "accounting" => out.currency_sign = Some(CurrencySign::Accounting),
                    _ => self.emit(
                        "bad-option",
                        format!("invalid value {text:?} for the currencySign option"),
                    ),
                },
                "currencyDisplay" => match text.as_str() {
                    "symbol" => out.currency_display = Some(CurrencyDisplay::Symbol),
                    "narrowSymbol" => out.currency_display = Some(CurrencyDisplay::NarrowSymbol),
                    "name" => out.currency_display = Some(CurrencyDisplay::Name),
                    "code" => out.currency_display = Some(CurrencyDisplay::Code),
                    "never" => out.currency_display = Some(CurrencyDisplay::Never),
                    _ => self.emit(
                        "bad-option",
                        format!("invalid value {text:?} for the currencyDisplay option"),
                    ),
                },
                "minimumIntegerDigits" => {
                    self.set_digit_option(&mut out.minimum_integer_digits, name, ropt)
                }
                "minimumFractionDigits" => {
                    self.set_digit_option(&mut out.minimum_fraction_digits, name, ropt)
                }
                "maximumFractionDigits" => {
                    self.set_digit_option(&mut out.maximum_fraction_digits, name, ropt)
                }
                "minimumSignificantDigits" => {
                    self.set_digit_option(&mut out.minimum_significant_digits, name, ropt)
                }
                "maximumSignificantDigits" => {
                    self.set_digit_option(&mut out.maximum_significant_digits, name, ropt)
                }
                "roundingIncrement" => match ropt.value.integer() {
                    Some(n)
                        if [
                            1i64, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 2500, 5000,
                        ]
                        .contains(&n) =>
                    {
                        out.rounding_increment = Some(n as u32)
                    }
                    _ => self.emit(
                        "bad-option",
                        format!("invalid value {text:?} for the roundingIncrement option"),
                    ),
                },
                _ => {}
            }
        }
        out
    }

    fn set_digit_option(&mut self, slot: &mut Option<u32>, name: &str, ropt: &ROpt) {
        match ropt.value.digit_size() {
            Some(n) => *slot = Some(n),
            None => self.emit(
                "bad-option",
                format!(
                    "invalid value {:?} for the {name} option",
                    ropt.value.as_text()
                ),
            ),
        }
    }

    fn operand_number_options(&self, operand: Option<&RVal>, kind: &str) -> NumOpts {
        let Some(v) = operand else {
            return NumOpts::default();
        };
        let RKind::Num(n) = &v.kind else {
            return NumOpts::default();
        };
        let mut opts = n.options.clone();
        opts.style = None;
        match kind {
            "integer" => {
                opts.minimum_fraction_digits = None;
                opts.maximum_fraction_digits = None;
                opts.minimum_significant_digits = None;
            }
            "percent" => {
                opts.minimum_integer_digits = None;
                opts.rounding_increment = None;
            }
            _ => {}
        }
        opts
    }

    fn merge_number_options(base: NumOpts, over: NumOpts) -> NumOpts {
        let mut out = base;
        if over.sign_display.is_some() {
            out.sign_display = over.sign_display;
        }
        if over.use_grouping.is_some() {
            out.use_grouping = over.use_grouping;
        }
        if over.minimum_integer_digits.is_some() {
            out.minimum_integer_digits = over.minimum_integer_digits;
        }
        if over.minimum_fraction_digits.is_some() {
            out.minimum_fraction_digits = over.minimum_fraction_digits;
        }
        if over.maximum_fraction_digits.is_some() {
            out.maximum_fraction_digits = over.maximum_fraction_digits;
        }
        if over.minimum_significant_digits.is_some() {
            out.minimum_significant_digits = over.minimum_significant_digits;
        }
        if over.maximum_significant_digits.is_some() {
            out.maximum_significant_digits = over.maximum_significant_digits;
        }
        if over.trailing_zero_display.is_some() {
            out.trailing_zero_display = over.trailing_zero_display;
        }
        if over.rounding_priority.is_some() {
            out.rounding_priority = over.rounding_priority;
        }
        if over.rounding_increment.is_some() {
            out.rounding_increment = over.rounding_increment;
        }
        if over.rounding_mode.is_some() {
            out.rounding_mode = over.rounding_mode;
        }
        if over.currency_sign.is_some() {
            out.currency_sign = over.currency_sign;
        }
        if over.currency_display.is_some() {
            out.currency_display = over.currency_display;
        }
        if over.currency.is_some() {
            out.currency = over.currency;
        }
        out
    }

    fn builtin_number(
        &mut self,
        operand: Option<&RVal>,
        options: &HashMap<String, ROpt>,
        source: &str,
        kind: &str,
    ) -> RVal {
        let Some(num) = self.numeric_operand(operand) else {
            return RVal::fallback(source);
        };
        let operand_num = match operand.map(|v| &v.kind) {
            Some(RKind::Num(n)) => Some(n),
            _ => None,
        };
        let mut selectable = true;
        let mut select_mode = SelectMode::Plural;
        let mut select_explicit = false;
        if kind != "percent" {
            if let Some(select_opt) = options.get("select") {
                if !select_opt.literal {
                    self.emit("bad-option", "the select option must be set by a literal");
                    selectable = false;
                } else {
                    match select_opt.value.as_text().as_str() {
                        "plural" => select_mode = SelectMode::Plural,
                        "ordinal" => select_mode = SelectMode::Ordinal,
                        "exact" => select_mode = SelectMode::Exact,
                        other => {
                            self.emit("bad-option", format!("invalid select option {other:?}"));
                            selectable = false;
                        }
                    }
                    select_explicit = true;
                }
            }
        }
        if let Some(n) = operand_num {
            if n.select_explicit {
                self.emit(
                    "bad-option",
                    "the select option cannot come from the operand",
                );
                selectable = false;
            }
        }
        let base = self.operand_number_options(operand, kind);
        let over = self.normalize_number_options(options);
        let mut merged = Self::merge_number_options(base, over);
        if kind == "percent" {
            merged.style = Some(Style::Percent);
        }
        let mut value = num;
        if kind == "integer" {
            merged.style = Some(Style::Decimal);
            merged.maximum_fraction_digits = Some(0);
            merged.minimum_fraction_digits = Some(0);
            value = round_value(&value, &merged, &self.locale);
        }
        RVal::number(
            value,
            merged,
            if selectable { Some(select_mode) } else { None },
            select_explicit && selectable,
            &self.locale,
        )
    }

    fn builtin_offset(
        &mut self,
        operand: Option<&RVal>,
        options: &HashMap<String, ROpt>,
        source: &str,
    ) -> RVal {
        let Some(num) = self.numeric_operand(operand) else {
            return RVal::fallback(source);
        };
        let add = options.get("add");
        let sub = options.get("subtract");
        if add.is_none() && sub.is_none() {
            self.emit(
                "bad-option",
                ":offset requires exactly one of add or subtract",
            );
            return RVal::fallback(source);
        }
        if add.is_some() && sub.is_some() {
            self.emit("bad-option", ":offset accepts only one of add or subtract");
            return RVal::fallback(source);
        }
        let choice = add.or(sub).unwrap();
        let Some(n) = choice.value.digit_size() else {
            self.emit(
                "bad-option",
                format!("invalid offset {:?}", choice.value.as_text()),
            );
            return RVal::fallback(source);
        };
        let delta = Dec::parse(&n.to_string()).unwrap_or_else(Dec::zero);
        let value = if add.is_some() {
            num.add(&delta)
        } else {
            num.add(&delta.negated())
        };
        let merged = self.operand_number_options(operand, "offset");
        RVal::number(value, merged, Some(SelectMode::Plural), false, &self.locale)
    }

    fn builtin_currency(
        &mut self,
        operand: Option<&RVal>,
        options: &HashMap<String, ROpt>,
        source: &str,
    ) -> RVal {
        let mut currency: Option<String> = None;
        if let Some(cur_opt) = options.get("currency") {
            let raw = cur_opt.value.as_text();
            if raw.len() == 3 && raw.chars().all(|c| c.is_ascii_alphabetic()) {
                currency = Some(raw.to_ascii_uppercase());
            } else {
                self.emit("bad-option", format!("invalid currency {raw:?}"));
                return RVal::fallback(source);
            }
        }
        let operand_currency = match operand.map(|v| &v.kind) {
            Some(RKind::Num(n)) if n.options.style == Some(Style::Currency) => {
                n.options.currency.clone()
            }
            _ => None,
        };
        let num: Dec;
        if let (Some(op_currency), Some(n)) = (
            operand_currency.clone(),
            match operand.map(|v| &v.kind) {
                Some(RKind::Num(n)) => Some(n),
                _ => None,
            },
        ) {
            if currency.is_some() {
                self.emit(
                    "bad-option",
                    "the currency option cannot override the operand's currency",
                );
                return RVal::fallback(source);
            }
            currency = Some(op_currency);
            num = n.value.clone();
        } else {
            let Some(n) = self.numeric_operand(operand) else {
                return RVal::fallback(source);
            };
            num = n;
            if currency.is_none() {
                self.emit("bad-operand", "a numeric operand needs the currency option");
                return RVal::fallback(source);
            }
        }
        let currency = currency.unwrap_or_default();
        let base = self.operand_number_options(operand, "currency");
        let over = self.normalize_number_options(options);
        let mut merged = Self::merge_number_options(base, over);
        let mut digits = currency_digits(&currency);
        if let Some(fd) = options.get("fractionDigits") {
            let text = fd.value.as_text();
            if text == "auto" {
                // keep the currency's CLDR digits
            } else if let Some(n) = fd.value.digit_size() {
                digits = n;
            } else {
                self.emit("bad-option", format!("invalid fractionDigits {text:?}"));
            }
        }
        merged.minimum_fraction_digits = Some(digits);
        merged.maximum_fraction_digits = Some(digits);
        merged.style = Some(Style::Currency);
        merged.currency = Some(currency);
        RVal::number(num, merged, None, false, &self.locale)
    }

    fn builtin_date(
        &mut self,
        operand: Option<&RVal>,
        options: &HashMap<String, ROpt>,
        source: &str,
        kind: DateKind,
    ) -> RVal {
        let (components, inherited) = match operand {
            Some(v) => match &v.kind {
                RKind::Date(d) => (Some(d.components), Some(d.options.clone())),
                RKind::Str { value, .. } => match parse_iso_date(value) {
                    Some(c) => (Some(c), None),
                    None => {
                        self.emit(
                            "bad-operand",
                            format!("{value:?} is not a date/time literal"),
                        );
                        (None, None)
                    }
                },
                _ => {
                    self.emit("bad-operand", "a date/time operand is required");
                    (None, None)
                }
            },
            None => {
                self.emit("bad-operand", "a date/time operand is required");
                (None, None)
            }
        };
        let Some(components) = components else {
            return RVal::fallback(source);
        };
        let mut opts = inherited.unwrap_or_default();
        self.date_options_into(kind, options, &mut opts);
        RVal {
            kind: RKind::Date(DateVal {
                components,
                kind,
                options: opts,
                locale: self.locale.clone(),
            }),
            dir_option: None,
            id: None,
        }
    }

    fn date_options_into(
        &mut self,
        kind: DateKind,
        options: &HashMap<String, ROpt>,
        opts: &mut DateOpts,
    ) {
        let allowed: &[&str] = match kind {
            DateKind::Date => &["fields", "length", "timeZone", "calendar"],
            DateKind::Time => &[
                "precision",
                "timeZoneStyle",
                "hour12",
                "timeZone",
                "calendar",
            ],
            DateKind::Datetime => &[
                "dateFields",
                "dateLength",
                "timePrecision",
                "timeZoneStyle",
                "hour12",
                "timeZone",
                "calendar",
            ],
        };
        for (name, ropt) in options {
            if !allowed.contains(&name.as_str()) {
                continue;
            }
            match name.as_str() {
                "timeZone" => opts.time_zone = Some(ropt.value.as_text()),
                "calendar" => opts.calendar = Some(ropt.value.as_text()),
                "hour12" => match &ropt.value {
                    OptValue::Bool(b) => opts.hour12 = Some(*b),
                    OptValue::Text(t) if t == "true" => opts.hour12 = Some(true),
                    OptValue::Text(t) if t == "false" => opts.hour12 = Some(false),
                    other => self.emit(
                        "bad-option",
                        format!("invalid hour12 {:?}", other.as_text()),
                    ),
                },
                _ => {
                    let text = ropt.value.as_text();
                    if !ropt.literal {
                        self.emit(
                            "bad-option",
                            format!("the {name} option must be set by a literal"),
                        );
                        continue;
                    }
                    let valid = match name.as_str() {
                        "fields" | "dateFields" => DATE_FIELDS.contains(&text.as_str()),
                        "length" | "dateLength" => DATE_LENGTHS.contains(&text.as_str()),
                        "precision" | "timePrecision" => TIME_PRECISIONS.contains(&text.as_str()),
                        "timeZoneStyle" => TIME_ZONE_STYLES.contains(&text.as_str()),
                        _ => false,
                    };
                    if !valid {
                        self.emit("bad-option", format!("invalid {name} option {text:?}"));
                        continue;
                    }
                    match name.as_str() {
                        "fields" | "dateFields" => opts.date_fields = Some(text),
                        "length" | "dateLength" => opts.date_length = Some(text),
                        "precision" | "timePrecision" => opts.time_precision = Some(text),
                        "timeZoneStyle" => opts.time_zone_style = Some(text),
                        _ => {}
                    }
                }
            }
        }
    }

    fn builtin_spellout(&mut self, operand: Option<&RVal>, source: &str, ordinal: bool) -> RVal {
        let Some(num) = self.numeric_operand(operand) else {
            return RVal::fallback(source);
        };
        let Some(integer) = num.to_i128().filter(|_| num.is_integer()) else {
            self.emit(
                "bad-operand",
                format!(
                    ":{} expects an integer operand",
                    if ordinal { "ordinal" } else { "spellout" }
                ),
            );
            return RVal::fallback(source);
        };
        let result = if ordinal {
            crate::ordinal(integer, &self.locale, "spellout-ordinal")
        } else {
            crate::spellout(integer, &self.locale, "spellout-cardinal")
        };
        match result {
            Ok(text) => RVal::string(text, Some(self.locale.clone())),
            Err(e) => {
                self.emit("bad-operand", e.to_string());
                RVal::fallback(source)
            }
        }
    }
}

fn resourced_fallback(value: &RVal, name: &str) -> RVal {
    if value.is_fallback() {
        RVal::fallback(format!("${name}"))
    } else {
        value.clone()
    }
}

fn message_direction(locale: &str) -> Dir {
    let layout = cldr::locale_layout(locale).ok().flatten().or_else(|| {
        cldr::maximize_locale(locale)
            .ok()
            .flatten()
            .and_then(|max| cldr::locale_layout(&max).ok().flatten())
    });
    match layout
        .as_ref()
        .and_then(|l| l.get("character_order"))
        .and_then(Json::as_str)
    {
        Some("right-to-left") => Dir::Rtl,
        _ => Dir::Ltr,
    }
}

// ---- number selection helpers -------------------------------------------------

fn dec_is_number_literal(text: &str) -> bool {
    Dec::parse(text).is_some()
}

fn num_exact_serialization(n: &NumVal) -> String {
    let display = if n.options.style() == Style::Percent {
        n.value.mul_pow10(2)
    } else {
        n.value.clone()
    };
    let plain_int = display.is_integer()
        && n.options.minimum_fraction_digits.is_none()
        && n.options.minimum_integer_digits.is_none()
        && n.options.minimum_significant_digits.is_none()
        && n.options.maximum_significant_digits.is_none();
    if plain_int {
        let digits = display.to_plain_string();
        return digits
            .strip_suffix(".0")
            .map(str::to_string)
            .unwrap_or(digits);
    }
    let loc = if n.locale.is_empty() {
        "en-US"
    } else {
        &n.locale
    };
    let (int_str, frac_str) = plain_digits(&display, &n.options, loc);
    let text = if frac_str.is_empty() {
        int_str
    } else {
        format!("{}.{}", int_str, frac_str)
    };
    if display.is_negative() && !text.starts_with('-') {
        format!("-{text}")
    } else {
        text
    }
}

fn num_keyword(n: &NumVal, locale: &str) -> Option<String> {
    let mode = n.select_mode?;
    if mode == SelectMode::Exact {
        return None;
    }
    let plural_type = if mode == SelectMode::Ordinal {
        "ordinal"
    } else {
        "cardinal"
    };
    let loc = if n.locale.is_empty() {
        locale
    } else {
        &n.locale
    };
    let display = if n.options.style() == Style::Percent {
        n.value.mul_pow10(2)
    } else {
        n.value.clone()
    };
    let (int_str, frac_str) = plain_digits(&display, &n.options, loc);
    let operand = if frac_str.is_empty() {
        int_str
    } else {
        format!("{}.{}", int_str, frac_str)
    };
    crate::plural_category(&operand, loc, plural_type).ok()
}

// ---- ISO date parsing ---------------------------------------------------------

fn parse_iso_date(text: &str) -> Option<Components> {
    let bytes = text.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    // Every field is read from bytes, never sliced from the &str before
    // its ASCII-ness is known: a multibyte character inside a date-shaped
    // literal must yield None, not a non-char-boundary panic (found by the
    // mf2 fuzz target: "{|2006-01-{\u{353D4}}03T15:04206| :time ...}").
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        let mut value = 0u32;
        for &b in &bytes[range] {
            if !b.is_ascii_digit() {
                return None;
            }
            value = value * 10 + u32::from(b - b'0');
        }
        Some(value)
    };
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let y = digits(0..4)? as i32;
    if y == 0 {
        return None;
    }
    let mo = digits(5..7)?;
    let d = digits(8..10)?;
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let (mut h, mut mi, mut s) = (0u32, 0u32, 0u32);
    if bytes.len() > 10 {
        if bytes[10] != b'T' || bytes.len() < 19 {
            return None;
        }
        if bytes[13] != b':' || bytes[16] != b':' {
            return None;
        }
        h = digits(11..13)?;
        mi = digits(14..16)?;
        s = digits(17..19)?;
        if h > 23 || mi > 59 || s > 59 {
            return None;
        }
        let mut pos = 19;
        if bytes.get(pos) == Some(&b'.') {
            let mut frac_len = 0;
            while frac_len < 4
                && bytes
                    .get(pos + 1 + frac_len)
                    .is_some_and(|b| b.is_ascii_digit())
            {
                frac_len += 1;
            }
            if !(1..=3).contains(&frac_len) {
                return None;
            }
            pos += 1 + frac_len;
        }
        if pos < bytes.len() {
            let rest = &bytes[pos..];
            if rest != b"Z" {
                // a numeric offset [+-]hh:mm (14:00 max)
                if rest.len() != 6 || (rest[0] != b'+' && rest[0] != b'-') || rest[3] != b':' {
                    return None;
                }
                let oh = digits(pos + 1..pos + 3)?;
                let _om = digits(pos + 4..pos + 6)?;
                if oh > 14 {
                    return None;
                }
            }
        }
    }
    Some(Components { y, mo, d, h, mi, s })
}

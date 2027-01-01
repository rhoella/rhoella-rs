//! ICU MessageFormat 1 → MessageFormat 2 / Fluent migration — the
//! Rust port of the Ruby reference (`rhoella/rhoella#465`,
//! `reference/ruby/rhoella/migrate.rb`; the contract is
//! `docs/icu-mf1-migration.md` in rhoella/rhoella).
//!
//! [`icu_mf1_with`] parses an ICU MessageFormat 1 pattern (argument
//! placeholders `{name}` / `{0}`, `number` / `date` / `time` styles and
//! `::skeletons`, `plural` / `selectordinal` / `select` with arms, `#`
//! and `offset:N`) and converts it to a MessageFormat 2 message
//! (`format: "mf2"`, the primary target) or an FTL message
//! (`format: "ftl"`, with an `id`). Every construct that cannot be
//! carried over exactly is recorded in the result's loss list — a
//! [`Loss`] with a severity (`loss` semantic difference, `fuzzy`
//! approximate, `note` informational), a category and a message —
//! never silently dropped.
//!
//! The converted MF2 message parses, validates and formats through the
//! core's MF2 evaluator; the converted FTL message parses and formats
//! through [`crate::Bundle`]. The mapping tables, the loss categories
//! and the CLI live in the reference docs; `tests/icu-mf1-corpus.json`
//! (59 cases) and `tests/icu-mf1-golden.json` (the Ruby reference's
//! converted text, arguments and losses for every case) pin the port
//! byte for byte.

use std::collections::{HashMap, HashSet};

/// Cap on the variants one message may expand to (MF2 permits one
/// `.match` per message; nested selects expand to selector tuples).
pub const MAX_VARIANTS: usize = 256;

const SELECT_TYPES: [&str; 3] = ["plural", "select", "selectordinal"];
const PLURAL_KEYWORDS: [&str; 5] = ["zero", "one", "two", "few", "many"];

/// One conversion note. `Loss` is a semantic difference, `Fuzzy` an
/// approximation, `Note` informational.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Loss,
    Fuzzy,
    Note,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Loss => "loss",
            Severity::Fuzzy => "fuzzy",
            Severity::Note => "note",
        }
    }
}

/// One conversion note record (the reference `Rhoella::Migrate::Loss`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loss {
    pub severity: Severity,
    pub category: String,
    pub message: String,
}

/// The conversion result (the reference `Rhoella::Migrate::Result`):
/// `text` is the converted MF2 or FTL message source, `format` is
/// `"mf2"` or `"ftl"`, `id` is the FTL message id (`None` for MF2),
/// `arguments` maps each ICU argument name to its converted variable
/// name (insertion order = first-seen order) and `losses` is the loss
/// list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrateResult {
    pub text: String,
    pub format: String,
    pub id: Option<String>,
    pub arguments: Vec<(String, String)>,
    pub losses: Vec<Loss>,
}

/// The conversion errors (the reference classes): the message is not
/// valid ICU MessageFormat 1 (`Syntax`), a conversion limit was hit
/// (`Conversion`) or an option/id is invalid (`Argument`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrateError {
    Syntax(String),
    Conversion(String),
    Argument(String),
}

impl MigrateError {
    /// The error's own message (without a class prefix — the Ruby
    /// exceptions' `message`).
    pub fn message(&self) -> &str {
        match self {
            MigrateError::Syntax(m) | MigrateError::Conversion(m) | MigrateError::Argument(m) => m,
        }
    }
}

impl std::fmt::Display for MigrateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for MigrateError {}

/// Convert an ICU MF1 message to MessageFormat 2 (`format: "mf2"`) or
/// Fluent (`format: "ftl"`, message id `id`, default `"m"`). The
/// reference `Rhoella::Migrate.icu_mf1`.
pub fn icu_mf1(source: &str, format: &str) -> Result<MigrateResult, MigrateError> {
    icu_mf1_with(source, format, "m", None)
}

/// Convert with an explicit FTL message `id` and `locale` (the FTL
/// converter passes `locale: "…"` to function calls when given; the
/// MF2 converter ignores both).
pub fn icu_mf1_with(
    source: &str,
    format: &str,
    id: &str,
    locale: Option<&str>,
) -> Result<MigrateResult, MigrateError> {
    let fmt = normalize_format(format)?;
    let parser = Parser::new(source);
    let (ast, parser_losses) = parser.parse()?;
    if fmt == Format::Mf2 {
        ToMf2::new(&ast, parser_losses).convert(&ast)
    } else {
        ToFtl::new(&ast, parser_losses, id, locale).convert(&ast)
    }
}

fn normalize_format(format: &str) -> Result<Format, MigrateError> {
    match format.to_lowercase().as_str() {
        "mf2" => Ok(Format::Mf2),
        "ftl" => Ok(Format::Ftl),
        _ => Err(MigrateError::Argument(format!(
            "format must be mf2 or ftl (got {format:?})"
        ))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Mf2,
    Ftl,
}

// ---------------------------------------------------------------------------
// The AST
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Text(String),
    /// `#` inside a plural/selectordinal arm: the enclosing plural's
    /// argument name and offset.
    Pound {
        argument: String,
        offset: i64,
    },
    Argument(Argument),
}

/// `ty`: `None` is a plain argument; `Some("number")`, `"date"`,
/// `"time"`, `"plural"`, `"selectordinal"`, `"select"`, `"spellout"`,
/// `"ordinal"` or an unsupported ICU type kept verbatim for the loss
/// report. `id` is the node's selector identity (the reference's
/// `object_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Argument {
    id: usize,
    name: String,
    ty: Option<String>,
    style: String,
    arms: Vec<Arm>,
    offset: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Arm {
    key: String,
    pattern: Vec<Node>,
}

// ---------------------------------------------------------------------------
// Character helpers
// ---------------------------------------------------------------------------

/// The ICU whitespace class (`WS` in the reference: space, tab, CR, LF,
/// form feed, vertical tab).
fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\u{000c}' | '\u{000b}')
}

/// Ruby `String#strip`: ASCII whitespace plus NUL at both ends.
fn trim_ruby(s: &str) -> &str {
    s.trim_matches(|c: char| is_ws(c) || c == '\0')
}

fn is_mf2_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_ftl_id(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// The reference `NUMBER_LITERAL`:
/// `-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?`.
fn is_number_literal(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0usize;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    if i >= b.len() {
        return false;
    }
    if b[i] == b'0' {
        i += 1;
    } else if (b'1'..=b'9').contains(&b[i]) {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    } else {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == b.len()
}

fn mf2_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '+' | '-'))
    {
        return key.to_string();
    }
    let mut out = String::from("|");
    for c in key.chars() {
        if matches!(c, '\\' | '|' | '{' | '}') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('|');
    out
}

fn is_ftl_ident(key: &str) -> bool {
    is_ftl_id(key)
}

fn is_ftl_number_key(key: &str) -> bool {
    let b = key.as_bytes();
    let mut i = 0usize;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    let start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let fstart = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == fstart {
            return false;
        }
    }
    i == b.len()
}

// ---------------------------------------------------------------------------
// The ICU MessageFormat 1 parser
// ---------------------------------------------------------------------------

struct Parser {
    src: Vec<char>,
    pos: usize,
    losses: Vec<Loss>,
    next_id: usize,
}

impl Parser {
    fn new(source: &str) -> Self {
        Parser {
            src: source.chars().collect(),
            pos: 0,
            losses: Vec::new(),
            next_id: 0,
        }
    }

    fn parse(mut self) -> Result<(Vec<Node>, Vec<Loss>), MigrateError> {
        let nodes = self.parse_pattern(None, false)?;
        if self.pos < self.src.len() {
            return Err(MigrateError::Syntax(format!(
                "unexpected trailing text at offset {}",
                self.pos
            )));
        }
        Ok((nodes, self.losses))
    }

    fn note(&mut self, category: &str, message: impl Into<String>, severity: Severity) {
        self.losses.push(Loss {
            severity,
            category: category.to_string(),
            message: message.into(),
        });
    }

    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && is_ws(self.src[self.pos]) {
            self.pos += 1;
        }
    }

    fn read_until(&mut self, stops: &[char]) -> String {
        let start = self.pos;
        while self.pos < self.src.len() && !stops.contains(&self.src[self.pos]) {
            self.pos += 1;
        }
        self.src[start..self.pos].iter().collect()
    }

    fn fresh_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// `plural` is the enclosing plural's `(name, offset)`: `#` is the
    /// plural number only inside a plural/selectordinal arm (inherited
    /// through nested select arms; a nested plural rebinds it).
    fn parse_pattern(
        &mut self,
        plural: Option<(String, i64)>,
        arm: bool,
    ) -> Result<Vec<Node>, MigrateError> {
        let mut nodes: Vec<Node> = Vec::new();
        let mut buf = String::new();
        while self.pos < self.src.len() {
            let c = self.src[self.pos];
            match c {
                '\'' => self.parse_quote(&mut buf, plural.as_ref()),
                '{' => {
                    push_text(&mut nodes, &mut buf);
                    let argument = self.parse_argument(plural.clone())?;
                    nodes.push(Node::Argument(argument));
                }
                '}' => {
                    if arm {
                        self.pos += 1;
                        push_text(&mut nodes, &mut buf);
                        return Ok(nodes);
                    }
                    self.note(
                        "stray-brace",
                        "an unmatched '}' was kept as literal text",
                        Severity::Fuzzy,
                    );
                    buf.push('}');
                    self.pos += 1;
                }
                '#' => {
                    if let Some((name, offset)) = &plural {
                        push_text(&mut nodes, &mut buf);
                        nodes.push(Node::Pound {
                            argument: name.clone(),
                            offset: *offset,
                        });
                    } else {
                        buf.push('#');
                    }
                    self.pos += 1;
                }
                other => {
                    buf.push(other);
                    self.pos += 1;
                }
            }
        }
        if arm {
            return Err(MigrateError::Syntax(
                "unterminated message arm (missing '}')".to_string(),
            ));
        }
        push_text(&mut nodes, &mut buf);
        Ok(nodes)
    }

    /// ICU apostrophe quoting: `''` is a literal apostrophe; a single
    /// quote before `{` or `}` (or `#` inside a plural) opens a quoted
    /// literal that ends at the next single quote; any other quote is a
    /// literal apostrophe.
    fn parse_quote(&mut self, buf: &mut String, plural: Option<&(String, i64)>) {
        let nxt = self.src.get(self.pos + 1).copied();
        if nxt == Some('\'') {
            buf.push('\'');
            self.pos += 2;
        } else if nxt == Some('{') || nxt == Some('}') || (plural.is_some() && nxt == Some('#')) {
            self.pos += 1;
            let close = (self.pos..self.src.len()).find(|&i| self.src[i] == '\'');
            match close {
                Some(close) => {
                    buf.extend(&self.src[self.pos..close]);
                    self.pos = close + 1;
                }
                None => {
                    buf.extend(&self.src[self.pos..]);
                    self.pos = self.src.len();
                    self.note(
                        "unterminated-quote",
                        "an unterminated quote runs to the end of the pattern",
                        Severity::Fuzzy,
                    );
                }
            }
        } else {
            buf.push('\'');
            self.pos += 1;
        }
    }

    fn parse_argument(&mut self, plural: Option<(String, i64)>) -> Result<Argument, MigrateError> {
        self.pos += 1;
        let name = trim_ruby(&self.read_until(&[',', '}', '{'])).to_string();
        if name.is_empty() {
            return Err(MigrateError::Syntax("empty argument name".to_string()));
        }
        if self.pos >= self.src.len() {
            return Err(MigrateError::Syntax(format!(
                "unterminated argument {{{name}"
            )));
        }

        let c = self.src[self.pos];
        if c == '}' {
            self.pos += 1;
            return Ok(Argument {
                id: self.fresh_id(),
                name,
                ty: None,
                style: String::new(),
                arms: Vec::new(),
                offset: 0,
            });
        }
        if c == '{' {
            return Err(MigrateError::Syntax(format!(
                "expected ',' or '}}' after {{{name}"
            )));
        }

        self.pos += 1;
        let ty = self
            .read_until(&[',', '{', '}'])
            .trim_matches(|c: char| is_ws(c) || c == '\0')
            .to_lowercase();
        if ty.is_empty() {
            return Err(MigrateError::Syntax(format!(
                "empty argument type in {{{name}}}"
            )));
        }
        if self.pos >= self.src.len() {
            return Err(MigrateError::Syntax(format!(
                "unterminated argument {{{name}"
            )));
        }

        if self.src[self.pos] == '}' {
            self.pos += 1;
            return Ok(Argument {
                id: self.fresh_id(),
                name,
                ty: Some(ty),
                style: String::new(),
                arms: Vec::new(),
                offset: 0,
            });
        }
        if self.src[self.pos] == '{' {
            return Err(MigrateError::Syntax(format!(
                "expected ',' before the style of {{{name}}}"
            )));
        }

        self.pos += 1;
        if SELECT_TYPES.contains(&ty.as_str()) {
            self.parse_select_style(name, ty, plural)
        } else {
            let style = trim_ruby(&self.read_until(&['}'])).to_string();
            if self.pos >= self.src.len() {
                return Err(MigrateError::Syntax(format!(
                    "unterminated argument {{{name}"
                )));
            }
            if style.contains('{') {
                return Err(MigrateError::Syntax(format!(
                    "unexpected '{{' in the style of {{{name}}}"
                )));
            }
            self.pos += 1;
            Ok(Argument {
                id: self.fresh_id(),
                name,
                ty: Some(ty),
                style,
                arms: Vec::new(),
                offset: 0,
            })
        }
    }

    fn parse_select_style(
        &mut self,
        name: String,
        ty: String,
        outer_plural: Option<(String, i64)>,
    ) -> Result<Argument, MigrateError> {
        let mut offset: Option<i64> = None;
        self.skip_ws();
        if let Some((consumed, value)) = parse_offset_prefix(&self.src[self.pos..]) {
            offset = Some(value);
            self.pos += consumed;
        }
        let plural_ctx = if ty == "select" {
            outer_plural
        } else {
            Some((name.clone(), offset.unwrap_or(0)))
        };
        let mut arms: Vec<Arm> = Vec::new();
        loop {
            self.skip_ws();
            if self.pos >= self.src.len() {
                return Err(MigrateError::Syntax(format!(
                    "unterminated {ty} argument {{{name}"
                )));
            }
            if self.src[self.pos] == '}' {
                self.pos += 1;
                break;
            }
            let mut stops: Vec<char> = vec![' ', '\t', '\r', '\n', '\u{000c}', '\u{000b}'];
            stops.push('{');
            stops.push('}');
            let key = trim_ruby(&self.read_until(&stops)).to_string();
            if key.is_empty() {
                return Err(MigrateError::Syntax(format!(
                    "expected an arm selector in {{{name}, {ty}}}"
                )));
            }
            self.skip_ws();
            if self.pos >= self.src.len() || self.src[self.pos] != '{' {
                return Err(MigrateError::Syntax(format!(
                    "expected '{{' after the selector {key:?} in {{{name}}}"
                )));
            }
            self.pos += 1;
            let pattern = self.parse_pattern(plural_ctx.clone(), true)?;
            arms.push(Arm { key, pattern });
        }
        if arms.is_empty() {
            return Err(MigrateError::Syntax(format!(
                "{ty} argument {{{name}}} has no arms"
            )));
        }
        Ok(Argument {
            id: self.fresh_id(),
            name,
            ty: Some(ty),
            style: String::new(),
            arms,
            offset: offset.unwrap_or(0),
        })
    }
}

fn push_text(nodes: &mut Vec<Node>, buf: &mut String) {
    if !buf.is_empty() {
        nodes.push(Node::Text(std::mem::take(buf)));
    }
}

/// `\Aoffset\s*:\s*(\d+)` over the remaining source characters:
/// returns `(consumed chars, value)`.
fn parse_offset_prefix(rest: &[char]) -> Option<(usize, i64)> {
    let keyword = ['o', 'f', 'f', 's', 'e', 't'];
    if rest.len() < keyword.len() || rest[..keyword.len()] != keyword {
        return None;
    }
    let mut i = keyword.len();
    while i < rest.len() && is_ws(rest[i]) {
        i += 1;
    }
    if i >= rest.len() || rest[i] != ':' {
        return None;
    }
    i += 1;
    while i < rest.len() && is_ws(rest[i]) {
        i += 1;
    }
    let start = i;
    while i < rest.len() && rest[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    let digits: String = rest[start..i].iter().collect();
    let value = digits.parse::<i64>().unwrap_or(i64::MAX);
    Some((i, value))
}

// ---------------------------------------------------------------------------
// Shared converter state
// ---------------------------------------------------------------------------

/// The argument-name → variable map (valid MF2/FTL names kept, numeric
/// arguments become `arg<N>`, other names are sanitized; collisions
/// get a numeric suffix) and the loss list.
struct Converter {
    losses: Vec<Loss>,
    vars: Vec<(String, String)>,
    taken: HashSet<String>,
}

impl Converter {
    fn new(ast: &[Node], parser_losses: Vec<Loss>) -> Self {
        let mut converter = Converter {
            losses: parser_losses,
            vars: Vec::new(),
            taken: HashSet::new(),
        };
        converter.assign_variables(ast);
        converter
    }

    fn loss(&mut self, category: &str, message: impl Into<String>) {
        self.losses.push(Loss {
            severity: Severity::Loss,
            category: category.to_string(),
            message: message.into(),
        });
    }

    fn fuzzy(&mut self, category: &str, message: impl Into<String>) {
        self.losses.push(Loss {
            severity: Severity::Fuzzy,
            category: category.to_string(),
            message: message.into(),
        });
    }

    fn note(&mut self, category: &str, message: impl Into<String>) {
        self.losses.push(Loss {
            severity: Severity::Note,
            category: category.to_string(),
            message: message.into(),
        });
    }

    fn var(&self, name: &str) -> String {
        self.vars
            .iter()
            .find(|(icu, _)| icu == name)
            .map(|(_, var)| var.clone())
            .unwrap_or_else(|| name.to_string())
    }

    fn assign_variables(&mut self, nodes: &[Node]) {
        let mut order: Vec<String> = Vec::new();
        for node in nodes {
            if let Node::Argument(arg) = node {
                if !order.contains(&arg.name) {
                    order.push(arg.name.clone());
                    self.assign_one(&arg.name);
                }
            }
        }
        for node in nodes {
            if let Node::Argument(arg) = node {
                for arm in &arg.arms {
                    self.assign_variables(&arm.pattern);
                }
            }
        }
    }

    fn assign_one(&mut self, name: &str) {
        if self.vars.iter().any(|(icu, _)| icu == name) {
            return;
        }
        let base = if is_mf2_name(name) {
            name.to_string()
        } else if is_ascii_digits(name) {
            format!("arg{name}")
        } else {
            let mut sanitized = String::new();
            let mut in_run = false;
            for c in name.chars() {
                if c.is_ascii_alphanumeric() || c == '_' {
                    sanitized.push(c);
                    in_run = false;
                } else if !in_run {
                    sanitized.push('_');
                    in_run = true;
                }
            }
            let sanitized = sanitized.trim_matches('_').to_string();
            if is_mf2_name(&sanitized) {
                sanitized
            } else {
                format!("arg_{sanitized}")
            }
        };
        let mut candidate = base.clone();
        let mut n = 2usize;
        while self.taken.contains(&candidate) {
            candidate = format!("{base}_{n}");
            n += 1;
        }
        self.taken.insert(candidate.clone());
        self.vars.push((name.to_string(), candidate));
    }
}

// ---------------------------------------------------------------------------
// The MessageFormat 2 converter (the primary target)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    String,
    Ordinal,
    Plural,
}

#[derive(Debug, Clone)]
struct SelectorEntry {
    id: String,
    var: String,
    kind: EntryKind,
    local: bool,
}

#[derive(Debug, Clone)]
struct Variant {
    keymap: HashMap<String, String>,
    nodes: Vec<Node>,
}

struct ToMf2 {
    conv: Converter,
    inputs: Vec<(String, String)>,
    local_order: Vec<String>,
    locals: Vec<(String, String)>,
    offset_locals: HashMap<(String, i64), String>,
    selectors: Vec<SelectorEntry>,
    selector_ids: HashSet<String>,
}

impl ToMf2 {
    fn new(ast: &[Node], parser_losses: Vec<Loss>) -> Self {
        ToMf2 {
            conv: Converter::new(ast, parser_losses),
            inputs: Vec::new(),
            local_order: Vec::new(),
            locals: Vec::new(),
            offset_locals: HashMap::new(),
            selectors: Vec::new(),
            selector_ids: HashSet::new(),
        }
    }

    fn convert(mut self, ast: &[Node]) -> Result<MigrateResult, MigrateError> {
        let text = if selects(ast) {
            let variants = self.expand(ast, &HashMap::new());
            if variants.len() > MAX_VARIANTS {
                return Err(MigrateError::Conversion(format!(
                    "select expansion produces {} variants (limit {MAX_VARIANTS})",
                    variants.len()
                )));
            }
            self.render_match(&variants)
        } else {
            let body = self.compile_plain(ast);
            if simple_safe(&body) {
                body
            } else {
                format!("{{{{{body}}}}}")
            }
        };
        Ok(MigrateResult {
            text,
            format: "mf2".to_string(),
            id: None,
            arguments: self.conv.vars.clone(),
            losses: self.conv.losses,
        })
    }

    fn expand(&mut self, nodes: &[Node], keymap: &HashMap<String, String>) -> Vec<Variant> {
        let Some(idx) = nodes.iter().position(is_selectable) else {
            return vec![Variant {
                keymap: keymap.clone(),
                nodes: nodes.to_vec(),
            }];
        };
        let arg = match &nodes[idx] {
            Node::Argument(a) => a.clone(),
            _ => unreachable!("selectable is an argument"),
        };
        let entries = self.selector_entries(&arg);
        for entry in &entries {
            if !self.selector_ids.contains(&entry.id) {
                self.selector_ids.insert(entry.id.clone());
                self.selectors.push(entry.clone());
            }
            self.register_selector(entry);
        }
        let mut out: Vec<Variant> = Vec::new();
        for (keys, arm) in self.expand_arms(&arg, entries.len()) {
            let mut spliced: Vec<Node> = Vec::new();
            spliced.extend_from_slice(&nodes[..idx]);
            spliced.extend(arm.pattern.iter().cloned());
            spliced.extend_from_slice(&nodes[idx + 1..]);
            let mut km = keymap.clone();
            for (i, entry) in entries.iter().enumerate() {
                km.insert(entry.id.clone(), keys[i].clone());
            }
            out.extend(self.expand(&spliced, &km));
            if out.len() > MAX_VARIANTS {
                break;
            }
        }
        out
    }

    fn selector_entries(&mut self, node: &Argument) -> Vec<SelectorEntry> {
        let var = self.conv.var(&node.name);
        let ty = node.ty.as_deref().unwrap_or("");
        let mut entries = Vec::new();
        match ty {
            "select" => entries.push(SelectorEntry {
                id: format!("{}:0", node.id),
                var,
                kind: EntryKind::String,
                local: false,
            }),
            "selectordinal" => {
                let off = node.offset;
                if off > 0 {
                    self.conv.loss(
                        "selectordinal-offset",
                        format!(
                            "ICU selectordinal with offset:{off}: MF2 :offset selects plural categories, so the ordinal categories are selected on the unadjusted value (and # renders the offset-adjusted number)"
                        ),
                    );
                    if off <= 99 {
                        self.offset_local(&var, off);
                    }
                }
                entries.push(SelectorEntry {
                    id: format!("{}:0", node.id),
                    var,
                    kind: EntryKind::Ordinal,
                    local: false,
                });
            }
            _ => {
                let off = node.offset;
                if off == 0 {
                    entries.push(SelectorEntry {
                        id: format!("{}:0", node.id),
                        var,
                        kind: EntryKind::Plural,
                        local: false,
                    });
                } else if off > 99 {
                    self.conv.loss(
                        "offset-too-large",
                        format!(
                            "ICU plural offset:{off} exceeds the :offset option's 0-99 range (the offset is dropped)"
                        ),
                    );
                    entries.push(SelectorEntry {
                        id: format!("{}:0", node.id),
                        var,
                        kind: EntryKind::Plural,
                        local: false,
                    });
                } else {
                    let local = self.offset_local(&var, off);
                    entries.push(SelectorEntry {
                        id: format!("{}:0", node.id),
                        var,
                        kind: EntryKind::Plural,
                        local: false,
                    });
                    entries.push(SelectorEntry {
                        id: format!("{}:1", node.id),
                        var: local,
                        kind: EntryKind::Plural,
                        local: true,
                    });
                }
            }
        }
        entries
    }

    fn offset_local(&mut self, var: &str, off: i64) -> String {
        let key = (var.to_string(), off);
        if let Some(existing) = self.offset_locals.get(&key) {
            return existing.clone();
        }
        let mut name = format!("{var}_off");
        let mut n = 2usize;
        while self.conv.taken.contains(&name) {
            name = format!("{var}_off{n}");
            n += 1;
        }
        self.conv.taken.insert(name.clone());
        self.local_order.push(name.clone());
        self.locals
            .push((name.clone(), format!("{{${var} :offset subtract={off}}}")));
        self.offset_locals.insert(key, name.clone());
        name
    }

    fn register_selector(&mut self, entry: &SelectorEntry) {
        if entry.local {
            return;
        }
        let var = entry.var.clone();
        let decl = match entry.kind {
            EntryKind::String => "string",
            EntryKind::Ordinal => "number select=ordinal",
            EntryKind::Plural => "number",
        };
        if let Some((_, existing)) = self.inputs.iter().find(|(v, _)| *v == var) {
            if existing == decl {
                return;
            }
            let first = existing.split(' ').next().unwrap_or("").to_string();
            let declared = decl.split(' ').next().unwrap_or("");
            self.conv.loss(
                "conflicting-selector-annotation",
                format!(
                    "variable ${var} is used as both a {first} and a {declared} selector; the first annotation is kept"
                ),
            );
        } else {
            self.inputs.push((var.clone(), decl.to_string()));
        }
    }

    /// One plural/select argument's arms → `[[keys, arm], ...]` with
    /// MF2 variant keys; unknown plural categories and duplicate arms
    /// are dropped with a loss, a missing `other` arm gets an empty
    /// catch-all.
    fn expand_arms(&mut self, node: &Argument, entries_len: usize) -> Vec<(Vec<String>, Arm)> {
        let ty = node.ty.as_deref().unwrap_or("");
        let mut out: Vec<(Vec<String>, Arm)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut have_catchall = false;
        for arm in &node.arms {
            let Some((keys, dedupe)) = self.arm_keys(ty, &arm.key, entries_len) else {
                continue;
            };
            if seen.contains(&dedupe) {
                self.conv.loss(
                    "duplicate-arm-key",
                    format!("duplicate {ty} arm {:?} is ignored", arm.key),
                );
                continue;
            }
            seen.insert(dedupe.clone());
            if dedupe == "other" {
                have_catchall = true;
            }
            out.push((keys, arm.clone()));
        }
        if !have_catchall {
            self.conv.loss(
                "missing-other-arm",
                format!(
                    "{ty} argument {{{}}} has no 'other' arm; an empty catch-all arm was added",
                    node.name
                ),
            );
            let keys = if entries_len == 2 {
                vec!["*".to_string(), "*".to_string()]
            } else {
                vec!["*".to_string()]
            };
            out.push((
                keys,
                Arm {
                    key: "other".to_string(),
                    pattern: Vec::new(),
                },
            ));
        }
        out
    }

    fn arm_keys(
        &mut self,
        ty: &str,
        key: &str,
        entries_len: usize,
    ) -> Option<(Vec<String>, String)> {
        let two = entries_len == 2;
        if ty == "select" {
            if key == "other" {
                return Some((vec!["*".to_string()], "other".to_string()));
            }
            return Some((vec![mf2_key(key)], format!("cat:{key}")));
        }
        if let Some(num) = key.strip_prefix('=') {
            if !is_number_literal(num) {
                self.conv.loss(
                    "bad-exact-key",
                    format!("{ty} arm key {key:?} is not a numeric literal (arm dropped)"),
                );
                return None;
            }
            let keys = if two {
                vec![num.to_string(), "*".to_string()]
            } else {
                vec![num.to_string()]
            };
            return Some((keys, format!("exact:{num}")));
        }
        if key == "other" {
            let keys = if two {
                vec!["*".to_string(), "*".to_string()]
            } else {
                vec!["*".to_string()]
            };
            return Some((keys, "other".to_string()));
        }
        if PLURAL_KEYWORDS.contains(&key) {
            let keys = if two {
                vec!["*".to_string(), key.to_string()]
            } else {
                vec![key.to_string()]
            };
            return Some((keys, format!("cat:{key}")));
        }
        self.conv.loss(
            "unknown-plural-category",
            format!("{ty} arm key {key:?} is not an MF2 number keyword (arm dropped)"),
        );
        None
    }

    fn render_match(&mut self, variants: &[Variant]) -> String {
        let mut lines: Vec<String> = Vec::new();
        for (var, decl) in &self.inputs {
            lines.push(format!(".input {{${var} :{decl}}}"));
        }
        for name in &self.local_order {
            let local = self
                .locals
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            lines.push(format!(".local ${name} = {local}"));
        }
        let selector_vars: Vec<String> = self
            .selectors
            .iter()
            .map(|s| format!("${}", s.var))
            .collect();
        lines.push(format!(".match {}", selector_vars.join(" ")));
        for variant in variants {
            let keys: Vec<String> = self
                .selectors
                .iter()
                .map(|s| {
                    variant
                        .keymap
                        .get(&s.id)
                        .cloned()
                        .unwrap_or_else(|| "*".to_string())
                })
                .collect();
            let body = self.compile_plain(&variant.nodes);
            lines.push(format!("{} {}{}{}", keys.join(" "), "{{", body, "}}"));
        }
        lines.join("\n")
    }

    fn pound_text(&mut self, argument: &str, offset: i64) -> String {
        let var = self.conv.var(argument);
        if offset > 0 && offset <= 99 {
            let local = self.offset_local(&var, offset);
            format!("{{${local}}}")
        } else {
            format!("{{${var}}}")
        }
    }

    fn compile_plain(&mut self, nodes: &[Node]) -> String {
        let mut out = String::new();
        for node in nodes {
            match node {
                Node::Text(value) => out.push_str(&escape_mf2_text(value)),
                Node::Pound { argument, offset } => {
                    let text = self.pound_text(argument, *offset);
                    out.push_str(&text);
                }
                Node::Argument(arg) => {
                    let text = self.compile_argument(arg);
                    out.push_str(&text);
                }
            }
        }
        out
    }

    fn compile_argument(&mut self, node: &Argument) -> String {
        let var = self.conv.var(&node.name);
        match node.ty.as_deref() {
            None => format!("{{${var}}}"),
            Some("number") => self.compile_number(&var, &node.style),
            Some("date") => self.compile_date(&var, &node.style),
            Some("time") => self.compile_time(&var, &node.style),
            Some("spellout") => format!("{{${var} :spellout}}"),
            Some("ordinal") => format!("{{${var} :ordinal}}"),
            Some(other) => {
                self.conv.loss(
                    "unsupported-type",
                    format!(
                        "ICU argument type {other:?} has no MessageFormat 2 equivalent (converted to a plain placeholder {{${var}}})"
                    ),
                );
                format!("{{${var}}}")
            }
        }
    }

    fn compile_number(&mut self, var: &str, style: &str) -> String {
        let s = trim_ruby(style);
        if s.is_empty() || s == "decimal" {
            return format!("{{${var} :number}}");
        }
        if s == "integer" {
            return format!("{{${var} :integer}}");
        }
        if s == "percent" {
            return format!("{{${var} :percent}}");
        }
        if s == "currency" {
            self.conv.loss(
                "currency-without-code",
                "ICU {n, number, currency} carries no currency code; MF2 :currency requires currency=XXX (converted to :number)",
            );
            return format!("{{${var} :number}}");
        }
        if let Some(skeleton) = s.strip_prefix("::") {
            return self.compile_number_skeleton(var, trim_ruby(skeleton));
        }
        self.conv.loss(
            "custom-number-pattern",
            format!(
                "ICU numeric pattern {s:?} cannot be expressed as :number options (converted to :number)"
            ),
        );
        format!("{{${var} :number}}")
    }

    fn compile_number_skeleton(&mut self, var: &str, skeleton: &str) -> String {
        let mut func = "number";
        let mut opts: Vec<(String, String)> = Vec::new();
        for tok in skeleton.split(is_ws).filter(|t| !t.is_empty()) {
            if let Some(code) = currency_token(tok) {
                func = "currency";
                opts.push(("currency".to_string(), code.to_ascii_uppercase()));
            } else if tok == "percent" {
                func = "percent";
            } else if let Some(pat) = fraction_token(tok) {
                let zeros = pat.chars().filter(|c| *c == '0').count();
                if zeros > 0 {
                    opts.push(("minimumFractionDigits".to_string(), zeros.to_string()));
                }
                opts.push((
                    "maximumFractionDigits".to_string(),
                    pat.chars().count().to_string(),
                ));
            } else if !tok.is_empty() && tok.chars().all(|c| c == '0') {
                opts.push((
                    "minimumIntegerDigits".to_string(),
                    tok.chars().count().to_string(),
                ));
            } else if tok == "sign-always" {
                opts.push(("signDisplay".to_string(), "always".to_string()));
            } else if tok == "sign-never" {
                opts.push(("signDisplay".to_string(), "never".to_string()));
            } else if tok == "sign-except-zero" {
                opts.push(("signDisplay".to_string(), "exceptZero".to_string()));
            } else if tok == "group-off" {
                opts.push(("useGrouping".to_string(), "false".to_string()));
            } else if tok == "group-on" || tok == "group-on-always" {
                // the default
            } else if tok == "compact-short" || tok == "compact-long" {
                self.conv.loss(
                    "notation-unsupported",
                    format!(
                        "ICU number skeleton token {tok:?}: MF2 :number has no notation option (converted without compact notation)"
                    ),
                );
            } else if tok == "scientific" || tok == "engineering" {
                self.conv.loss(
                    "notation-unsupported",
                    format!(
                        "ICU number skeleton token {tok:?}: MF2 :number has no notation option (converted without {tok} notation)"
                    ),
                );
            } else {
                self.conv.fuzzy(
                    "skeleton-token-unsupported",
                    format!("ICU number skeleton token {tok:?} is not supported (ignored)"),
                );
            }
        }
        let suffix = if opts.is_empty() {
            String::new()
        } else {
            let rendered: Vec<String> = opts.iter().map(|(k, v)| format!("{k}={v}")).collect();
            format!(" {}", rendered.join(" "))
        };
        format!("{{${var} :{func}{suffix}}}")
    }

    fn compile_date(&mut self, var: &str, style: &str) -> String {
        let s = trim_ruby(style);
        match s {
            "" => {
                self.conv.note(
                    "date-default",
                    "ICU {d, date} with no style maps to the CLDR numeric short date (length=short, the FormatJS default); ICU4J's DEFAULT date style is medium",
                );
                format!("{{${var} :date length=short}}")
            }
            "short" => {
                self.conv.fuzzy(
                    "date-short-year",
                    "ICU date 'short' uses a two-digit year; MF2 :date length=short renders the CLDR short skeleton (four-digit year in en)",
                );
                format!("{{${var} :date length=short}}")
            }
            "medium" => format!("{{${var} :date length=medium}}"),
            "long" => format!("{{${var} :date length=long}}"),
            "full" => {
                self.conv.fuzzy(
                    "date-full-weekday",
                    "ICU date 'full' has a long weekday; the MF2 :date long weekday field is not in the CLDR availableFormats table here — the long date renders without the weekday (use format: :ftl for the exact 'full' date)",
                );
                format!("{{${var} :date fields=year-month-day-weekday length=long}}")
            }
            _ => {
                if let Some(skeleton) = s.strip_prefix("::") {
                    return self.compile_date_skeleton(var, trim_ruby(skeleton));
                }
                self.conv.fuzzy(
                    "unknown-date-style",
                    format!("ICU date style {s:?} is not supported (converted to :date)"),
                );
                format!("{{${var} :date}}")
            }
        }
    }

    fn compile_time(&mut self, var: &str, style: &str) -> String {
        let s = trim_ruby(style);
        match s {
            "short" => format!("{{${var} :time precision=minute}}"),
            "" | "medium" => format!("{{${var} :time precision=second}}"),
            "long" => {
                self.conv.fuzzy(
                    "time-zone-name",
                    "ICU time 'long' includes a short time-zone name; MF2 :time does not render zone names (converted without the zone; format: :ftl renders it)",
                );
                format!("{{${var} :time precision=second timeZoneStyle=short}}")
            }
            "full" => {
                self.conv.fuzzy(
                    "time-zone-name",
                    "ICU time 'full' includes a long time-zone name; MF2 :time does not render zone names (converted without the zone; format: :ftl renders it)",
                );
                format!("{{${var} :time precision=second timeZoneStyle=long}}")
            }
            _ => {
                if let Some(skeleton) = s.strip_prefix("::") {
                    return self.compile_date_skeleton(var, trim_ruby(skeleton));
                }
                self.conv.fuzzy(
                    "unknown-time-style",
                    format!("ICU time style {s:?} is not supported (converted to :time)"),
                );
                format!("{{${var} :time}}")
            }
        }
    }

    /// An ICU skeleton (`::yyyyMMMd`, `::Hm`) mapped to the MF2
    /// :date/:time fields + length / precision + hour12 options.
    fn compile_date_skeleton(&mut self, var: &str, skeleton: &str) -> String {
        let fields = skeleton_fields(skeleton);
        if fields.is_empty() {
            self.conv.fuzzy(
                "skeleton-token-unsupported",
                format!(
                    "ICU date/time skeleton {skeleton:?} could not be parsed (converted to :date)"
                ),
            );
            return format!("{{${var} :date}}");
        }
        let mut keys: Vec<char> = fields.keys().copied().collect();
        keys.sort_unstable();
        if keys
            .iter()
            .any(|c| matches!(c, 'H' | 'h' | 'j' | 'm' | 's'))
        {
            return self.compile_time_skeleton(var, skeleton, &fields);
        }
        let mw = fields.get(&'M').copied().unwrap_or(0);
        let ew = fields.get(&'E').copied().unwrap_or(0);
        let length = if mw >= 4 || ew >= 4 {
            "long"
        } else if mw == 3 || ew == 3 {
            "medium"
        } else {
            "short"
        };
        let has = |c: char| fields.contains_key(&c);
        let out = if has('y') && has('M') && has('d') && has('E') {
            format!("{{${var} :date fields=year-month-day-weekday length={length}}}")
        } else if has('y') && has('M') && has('d') {
            format!("{{${var} :date length={length}}}")
        } else if has('M') && has('d') && has('E') {
            format!("{{${var} :date fields=month-day-weekday length={length}}}")
        } else if has('M') && has('d') {
            format!("{{${var} :date fields=month-day length={length}}}")
        } else if has('E') && has('d') {
            format!("{{${var} :date fields=day-weekday length={length}}}")
        } else if keys == vec!['E'] {
            format!("{{${var} :date fields=weekday length={length}}}")
        } else {
            self.conv.fuzzy(
                "skeleton-token-unsupported",
                format!(
                    "ICU date skeleton {skeleton:?} has no MF2 :date fields equivalent (converted to the :date default)"
                ),
            );
            return format!("{{${var} :date}}");
        };
        if length == "long" && ew > 0 {
            self.conv.fuzzy(
                "date-skeleton-weekday-long",
                format!(
                    "ICU date skeleton {skeleton:?}: the long weekday renders without the weekday in MF2 :date"
                ),
            );
        }
        out
    }

    fn compile_time_skeleton(
        &mut self,
        var: &str,
        skeleton: &str,
        fields: &HashMap<char, usize>,
    ) -> String {
        let has = |c: char| fields.contains_key(&c);
        let precision = if has('s') {
            "second"
        } else if has('m') {
            "minute"
        } else if has('H') || has('h') || has('j') {
            "hour"
        } else {
            "minute"
        };
        if !(has('H') || has('h') || has('j') || has('m')) {
            self.conv.fuzzy(
                "skeleton-token-unsupported",
                format!(
                    "ICU time skeleton {skeleton:?} has no MF2 :time equivalent (converted to precision={precision})"
                ),
            );
        }
        let hour12 = if has('H') {
            " hour12=false"
        } else if has('h') {
            " hour12=true"
        } else {
            ""
        };
        format!("{{${var} :time precision={precision}{hour12}}}")
    }
}

/// Skeleton string → `{ letter => count }` (empty when the skeleton has
/// no ASCII letters).
fn skeleton_fields(skeleton: &str) -> HashMap<char, usize> {
    let mut out: HashMap<char, usize> = HashMap::new();
    let chars: Vec<char> = skeleton.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_alphabetic() {
            let mut count = 1usize;
            while i + count < chars.len() && chars[i + count] == c {
                count += 1;
            }
            out.insert(c, count);
            i += count;
        } else {
            i += 1;
        }
    }
    out
}

fn currency_token(tok: &str) -> Option<&str> {
    let rest = tok.strip_prefix("currency/")?;
    let b = rest.as_bytes();
    if b.len() == 3 && b.iter().all(|c| c.is_ascii_alphabetic()) {
        Some(rest)
    } else {
        None
    }
}

fn fraction_token(tok: &str) -> Option<&str> {
    let rest = tok.strip_prefix('.')?;
    if !rest.is_empty() && rest.chars().all(|c| c == '0' || c == '#') {
        Some(rest)
    } else {
        None
    }
}

fn is_selectable(node: &Node) -> bool {
    match node {
        Node::Argument(arg) => arg
            .ty
            .as_deref()
            .map(|ty| SELECT_TYPES.contains(&ty))
            .unwrap_or(false),
        _ => false,
    }
}

fn selects(nodes: &[Node]) -> bool {
    nodes.iter().any(|node| match node {
        Node::Argument(arg) => {
            arg.ty
                .as_deref()
                .map(|ty| SELECT_TYPES.contains(&ty))
                .unwrap_or(false)
                || arg.arms.iter().any(|arm| selects(&arm.pattern))
        }
        _ => false,
    })
}

fn simple_safe(body: &str) -> bool {
    let trimmed = body.trim_start_matches(|c: char| is_ws(c) || c == '\0');
    !(trimmed.starts_with(".input")
        || trimmed.starts_with(".local")
        || trimmed.starts_with(".match")
        || trimmed.starts_with("{{"))
}

fn escape_mf2_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            other => out.push(other),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// The Fluent (FTL) converter
// ---------------------------------------------------------------------------

struct ToFtl<'a> {
    conv: Converter,
    id: String,
    locale: Option<&'a str>,
}

impl<'a> ToFtl<'a> {
    fn new(ast: &[Node], parser_losses: Vec<Loss>, id: &str, locale: Option<&'a str>) -> Self {
        ToFtl {
            conv: Converter::new(ast, parser_losses),
            id: id.to_string(),
            locale,
        }
    }

    fn convert(mut self, ast: &[Node]) -> Result<MigrateResult, MigrateError> {
        if !is_ftl_id(&self.id) {
            return Err(MigrateError::Argument(format!(
                "invalid FTL message id {:?} (want [A-Za-z][A-Za-z0-9_-]*)",
                self.id
            )));
        }
        let body = protect_leading_ws(emit_nodes(&mut self.conv, &self.id, self.locale, ast, 0));
        let text = format!("{} = {body}\n", self.id);
        let id = self.id.clone();
        Ok(MigrateResult {
            text,
            format: "ftl".to_string(),
            id: Some(id),
            arguments: self.conv.vars.clone(),
            losses: self.conv.losses,
        })
    }
}

fn escape_ftl_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '{' => out.push_str("{\"{\"}"),
            '}' => out.push_str("{\"}\"}"),
            '\n' => out.push_str("{\"\\u000A\"}"),
            '\r' => out.push_str("{\"\\u000D\"}"),
            other => out.push(other),
        }
    }
    out
}

/// Fluent strips the whitespace after `=` and after a variant key, so
/// leading whitespace becomes string-literal placeables.
fn protect_leading_ws(content: String) -> String {
    if content.is_empty() {
        return content;
    }
    let ws_len = content
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    if ws_len == 0 {
        return content;
    }
    let mut literal = String::new();
    for c in content[..ws_len].chars() {
        if c == ' ' {
            literal.push_str("{\" \"}");
        } else {
            literal.push_str("{\"\\u0009\"}");
        }
    }
    literal.push_str(&content[ws_len..]);
    literal
}

fn ftl_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04X}", c as u32)),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn ftl_call(name: &str, var: &str, mut args: Vec<String>, locale: Option<&str>) -> String {
    if let Some(loc) = locale {
        args.push(format!("locale: {}", ftl_string(loc)));
    }
    if args.is_empty() {
        format!("{{ {name}(${var}) }}")
    } else {
        format!("{{ {name}(${var}, {}) }}", args.join(", "))
    }
}

fn emit_nodes(
    conv: &mut Converter,
    id: &str,
    locale: Option<&str>,
    nodes: &[Node],
    base: usize,
) -> String {
    let mut out = String::new();
    for node in nodes {
        match node {
            Node::Text(value) => out.push_str(&escape_ftl_text(value)),
            Node::Pound { argument, .. } => {
                let var = conv.var(argument);
                out.push_str(&format!("{{ NUMBER(${var}) }}"));
            }
            Node::Argument(arg) => {
                let ty = arg.ty.as_deref().unwrap_or("");
                if SELECT_TYPES.contains(&ty) {
                    let text = emit_select(conv, id, locale, arg, base);
                    out.push_str(&text);
                } else {
                    let text = emit_argument(conv, id, locale, arg);
                    out.push_str(&text);
                }
            }
        }
    }
    out
}

fn emit_select(
    conv: &mut Converter,
    id: &str,
    locale: Option<&str>,
    node: &Argument,
    base: usize,
) -> String {
    let var = conv.var(&node.name);
    let ty = node.ty.as_deref().unwrap_or("");
    if ty == "selectordinal" {
        conv.loss(
            "selectordinal-ftl",
            format!(
                "Fluent select matches cardinal plural categories only; ICU selectordinal {{{}}} is emitted as a select whose ordinal-only arms will not match",
                node.name
            ),
        );
    }
    if node.offset > 0 {
        conv.loss(
            "plural-offset",
            format!(
                "ICU plural offset:{} has no Fluent equivalent; arm selection and # use the unadjusted number",
                node.offset
            ),
        );
    }
    let (mut arms, have_catchall) = ftl_arms(conv, ty, &node.name, &node.arms);
    if !have_catchall {
        conv.loss(
            "missing-other-arm",
            format!(
                "{ty} argument {{{}}} has no 'other' arm; an empty catch-all arm was added",
                node.name
            ),
        );
        arms.push((
            "other".to_string(),
            Arm {
                key: "other".to_string(),
                pattern: Vec::new(),
            },
            true,
        ));
    }
    let mut lines: Vec<String> = vec![format!("{{ ${var} ->")];
    for (key, arm, default) in &arms {
        let content = protect_leading_ws(emit_nodes(conv, id, locale, &arm.pattern, base + 4));
        let prefix = if *default {
            format!("{}*[other]", " ".repeat(base + 3))
        } else {
            let variant_key = ftl_variant_key(conv, key);
            format!("{}[{variant_key}]", " ".repeat(base + 4))
        };
        if content.is_empty() {
            lines.push(prefix);
        } else {
            lines.push(format!("{prefix} {content}"));
        }
    }
    lines.push(format!("{}}}", " ".repeat(base)));
    lines.join("\n")
}

fn ftl_arms(
    conv: &mut Converter,
    ty: &str,
    name: &str,
    arms: &[Arm],
) -> (Vec<(String, Arm, bool)>, bool) {
    let mut out: Vec<(String, Arm, bool)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut catchall = false;
    for arm in arms {
        let key = arm.key.as_str();
        if ty == "select" {
            if key == "other" {
                if catchall {
                    conv.loss(
                        "duplicate-arm-key",
                        "duplicate select arm \"other\" is ignored",
                    );
                    continue;
                }
                catchall = true;
                out.push(("other".to_string(), arm.clone(), true));
            } else if seen.contains(&format!("cat:{key}")) {
                conv.loss(
                    "duplicate-arm-key",
                    format!("duplicate select arm {key:?} is ignored"),
                );
            } else {
                seen.insert(format!("cat:{key}"));
                out.push((key.to_string(), arm.clone(), false));
            }
        } else if let Some(num) = key.strip_prefix('=') {
            if !is_number_literal(num) {
                conv.loss(
                    "bad-exact-key",
                    format!("{ty} arm key {key:?} is not a numeric literal (arm dropped)"),
                );
                continue;
            }
            if seen.contains(&format!("exact:{num}")) {
                conv.loss(
                    "duplicate-arm-key",
                    format!("duplicate {ty} arm {key:?} is ignored"),
                );
            } else {
                seen.insert(format!("exact:{num}"));
                out.push((num.to_string(), arm.clone(), false));
            }
        } else if key == "other" {
            if catchall {
                conv.loss(
                    "duplicate-arm-key",
                    format!("duplicate {ty} arm \"other\" is ignored"),
                );
                continue;
            }
            catchall = true;
            out.push(("other".to_string(), arm.clone(), true));
        } else if PLURAL_KEYWORDS.contains(&key) {
            if seen.contains(&format!("cat:{key}")) {
                conv.loss(
                    "duplicate-arm-key",
                    format!("duplicate {ty} arm {key:?} is ignored"),
                );
            } else {
                seen.insert(format!("cat:{key}"));
                out.push((key.to_string(), arm.clone(), false));
            }
        } else {
            let _ = name;
            conv.loss(
                "unknown-plural-category",
                format!("{ty} arm key {key:?} is not a CLDR plural keyword (arm dropped)"),
            );
        }
    }
    (out, catchall)
}

fn ftl_variant_key(conv: &mut Converter, key: &str) -> String {
    if is_ftl_ident(key) || is_ftl_number_key(key) {
        return key.to_string();
    }
    conv.loss(
        "variant-key-quoting",
        format!(
            "select key {key:?} is not an FTL identifier; it is emitted as a quoted string literal key (the rhoella Fluent engine matches identifier and number variant keys only)"
        ),
    );
    ftl_string(key)
}

fn emit_argument(conv: &mut Converter, id: &str, locale: Option<&str>, node: &Argument) -> String {
    let _ = id;
    let var = conv.var(&node.name);
    match node.ty.as_deref() {
        None => format!("{{${var}}}"),
        Some("number") => ftl_number(conv, &var, &node.style, locale),
        Some("date") => ftl_date(conv, &var, &node.style, locale),
        Some("time") => ftl_time(conv, &var, &node.style, locale),
        Some("spellout") => format!("{{ SPELLOUT(${var}) }}"),
        Some("ordinal") => format!("{{ ORDINAL(${var}) }}"),
        Some(other) => {
            conv.loss(
                "unsupported-type",
                format!(
                    "ICU argument type {other:?} has no Fluent function equivalent (converted to a plain placeholder {{${var}}})"
                ),
            );
            format!("{{${var}}}")
        }
    }
}

fn ftl_number(conv: &mut Converter, var: &str, style: &str, locale: Option<&str>) -> String {
    let s = trim_ruby(style);
    if s.is_empty() || s == "decimal" {
        return ftl_call("NUMBER", var, Vec::new(), locale);
    }
    match s {
        "integer" => {
            return ftl_call(
                "NUMBER",
                var,
                vec!["maximumFractionDigits: 0".to_string()],
                locale,
            )
        }
        "percent" => {
            return ftl_call(
                "NUMBER",
                var,
                vec!["style: \"percent\"".to_string()],
                locale,
            )
        }
        "currency" => {
            conv.loss(
                "currency-without-code",
                "ICU {n, number, currency} carries no currency code (converted to plain NUMBER)",
            );
            return ftl_call("NUMBER", var, Vec::new(), locale);
        }
        _ => {}
    }
    if let Some(skeleton) = s.strip_prefix("::") {
        return ftl_number_skeleton(conv, var, trim_ruby(skeleton), locale);
    }
    conv.loss(
        "custom-number-pattern",
        format!("ICU numeric pattern {s:?} cannot be expressed as NUMBER options (converted to plain NUMBER)"),
    );
    ftl_call("NUMBER", var, Vec::new(), locale)
}

fn ftl_number_skeleton(
    conv: &mut Converter,
    var: &str,
    skeleton: &str,
    locale: Option<&str>,
) -> String {
    let mut args: Vec<String> = Vec::new();
    for tok in skeleton.split(is_ws).filter(|t| !t.is_empty()) {
        if let Some(code) = currency_token(tok) {
            args.push("style: \"currency\"".to_string());
            args.push(format!(
                "currency: {}",
                ftl_string(&code.to_ascii_uppercase())
            ));
        } else if tok == "percent" {
            args.push("style: \"percent\"".to_string());
        } else if let Some(pat) = fraction_token(tok) {
            let zeros = pat.chars().filter(|c| *c == '0').count();
            if zeros > 0 {
                args.push(format!("minimumFractionDigits: {zeros}"));
            }
            args.push(format!("maximumFractionDigits: {}", pat.chars().count()));
        } else if !tok.is_empty() && tok.chars().all(|c| c == '0') {
            args.push(format!("minimumIntegerDigits: {}", tok.chars().count()));
        } else if tok == "sign-always" {
            args.push("signDisplay: \"always\"".to_string());
        } else if tok == "sign-never" {
            args.push("signDisplay: \"never\"".to_string());
        } else if tok == "sign-except-zero" {
            args.push("signDisplay: \"exceptZero\"".to_string());
        } else if tok == "group-off" {
            args.push("useGrouping: \"false\"".to_string());
        } else if tok == "group-on" || tok == "group-on-always" {
            args.push("useGrouping: \"always\"".to_string());
        } else if tok == "compact-short" {
            args.push("notation: \"compact\"".to_string());
            args.push("compactDisplay: \"short\"".to_string());
        } else if tok == "compact-long" {
            args.push("notation: \"compact\"".to_string());
            args.push("compactDisplay: \"long\"".to_string());
        } else if tok == "scientific" {
            args.push("notation: \"scientific\"".to_string());
        } else if tok == "engineering" {
            args.push("notation: \"engineering\"".to_string());
        } else {
            conv.fuzzy(
                "skeleton-token-unsupported",
                format!("ICU number skeleton token {tok:?} is not supported (ignored)"),
            );
        }
    }
    ftl_call("NUMBER", var, args, locale)
}

fn ftl_date(conv: &mut Converter, var: &str, style: &str, locale: Option<&str>) -> String {
    let s = trim_ruby(style);
    match s {
        "" => ftl_call("DATETIME", var, Vec::new(), locale),
        "short" | "medium" | "long" | "full" => ftl_call(
            "DATETIME",
            var,
            vec![format!("dateStyle: {}", ftl_string(s))],
            locale,
        ),
        _ => {
            if let Some(skeleton) = s.strip_prefix("::") {
                return ftl_date_skeleton(conv, var, trim_ruby(skeleton), locale);
            }
            conv.fuzzy(
                "unknown-date-style",
                format!("ICU date style {s:?} is not supported (converted to DATETIME(${var}))"),
            );
            ftl_call("DATETIME", var, Vec::new(), locale)
        }
    }
}

fn ftl_time(conv: &mut Converter, var: &str, style: &str, locale: Option<&str>) -> String {
    let s = trim_ruby(style);
    match s {
        "short" => ftl_call(
            "DATETIME",
            var,
            vec!["timeStyle: \"short\"".to_string()],
            locale,
        ),
        "" | "medium" | "long" | "full" => {
            let time_style = if s.is_empty() { "medium" } else { s };
            ftl_call(
                "DATETIME",
                var,
                vec![format!("timeStyle: {}", ftl_string(time_style))],
                locale,
            )
        }
        _ => {
            if let Some(skeleton) = s.strip_prefix("::") {
                let skeleton = trim_ruby(skeleton);
                let fields = skeleton_fields(skeleton);
                return ftl_time_skeleton(conv, var, skeleton, &fields, locale);
            }
            conv.fuzzy(
                "unknown-time-style",
                format!("ICU time style {s:?} is not supported (converted to timeStyle short)"),
            );
            ftl_call(
                "DATETIME",
                var,
                vec!["timeStyle: \"short\"".to_string()],
                locale,
            )
        }
    }
}

fn month_name(width: usize) -> &'static str {
    match width {
        1 => "numeric",
        2 => "2-digit",
        3 => "short",
        _ => "long",
    }
}

fn ftl_date_skeleton(
    conv: &mut Converter,
    var: &str,
    skeleton: &str,
    locale: Option<&str>,
) -> String {
    let fields = skeleton_fields(skeleton);
    if fields.is_empty() {
        conv.fuzzy(
            "skeleton-token-unsupported",
            format!("ICU date skeleton {skeleton:?} could not be parsed (converted to DATETIME(${var}))"),
        );
        return ftl_call("DATETIME", var, Vec::new(), locale);
    }
    if ['H', 'h', 'j', 'm', 's']
        .iter()
        .any(|c| fields.contains_key(c))
    {
        return ftl_time_skeleton(conv, var, skeleton, &fields, locale);
    }
    let mut args: Vec<String> = Vec::new();
    if fields.contains_key(&'G') {
        args.push("era: \"long\"".to_string());
    }
    if let Some(w) = fields.get(&'y') {
        args.push(format!(
            "year: {}",
            ftl_string(if *w == 2 { "2-digit" } else { "numeric" })
        ));
    }
    if let Some(w) = fields.get(&'M') {
        let width = (*w).clamp(1, 4);
        args.push(format!("month: {}", ftl_string(month_name(width))));
    }
    if let Some(w) = fields.get(&'d') {
        args.push(format!(
            "day: {}",
            ftl_string(if *w == 2 { "2-digit" } else { "numeric" })
        ));
    }
    if let Some(w) = fields.get(&'E') {
        args.push(format!(
            "weekday: {}",
            ftl_string(if *w >= 4 { "long" } else { "short" })
        ));
    }
    if args.is_empty() {
        conv.fuzzy(
            "skeleton-token-unsupported",
            format!("ICU date skeleton {skeleton:?} has no DATETIME component mapping (converted to DATETIME(${var}))"),
        );
        return ftl_call("DATETIME", var, Vec::new(), locale);
    }
    ftl_call("DATETIME", var, args, locale)
}

fn ftl_time_skeleton(
    conv: &mut Converter,
    var: &str,
    skeleton: &str,
    fields: &HashMap<char, usize>,
    locale: Option<&str>,
) -> String {
    let mut args: Vec<String> = Vec::new();
    let has = |c: char| fields.contains_key(&c);
    if has('H') || has('h') || has('j') {
        args.push("hour: \"numeric\"".to_string());
        if has('H') {
            args.push("hour12: \"false\"".to_string());
        }
        if has('h') {
            args.push("hour12: \"true\"".to_string());
        }
    }
    if has('m') {
        args.push("minute: \"numeric\"".to_string());
    }
    if has('s') {
        args.push("second: \"numeric\"".to_string());
    }
    if args.is_empty() {
        conv.fuzzy(
            "skeleton-token-unsupported",
            format!("ICU time skeleton {skeleton:?} has no DATETIME component mapping (converted to timeStyle short)"),
        );
        return ftl_call(
            "DATETIME",
            var,
            vec!["timeStyle: \"short\"".to_string()],
            locale,
        );
    }
    ftl_call("DATETIME", var, args, locale)
}

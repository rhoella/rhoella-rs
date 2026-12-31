//! Canonical pretty-printing of FTL resources (`rhoella fmt`,
//! rhoella/rhoella-rs#125).
//!
//! The formatter is a semantics-preserving canonicalisation: comments,
//! entry order and blank-line separation come from the lossless CST
//! ([`crate::cst`]); each message body is re-rendered from the parsed
//! message tree ([`crate::parse`]). The canonical form:
//!
//! * LF line endings, exactly one trailing newline, no trailing
//!   whitespace on comment lines;
//! * `id = value` with one space either side of `=`, attributes as
//!   `    .name = value` at a four-space indent;
//! * runs of blank lines between entries collapse to one; leading and
//!   trailing blank lines are dropped (blank lines inside a message
//!   value are part of its text and stay verbatim);
//! * placeables `{ $var }`, `{ msg.attr }`, `{ -term(K: v) }`; selects
//!   laid out as
//!
//!   ```text
//!   { $n ->
//!       [one] One
//!      *[other] Other
//!   }
//!   ```
//!
//!   with the arms indented four spaces relative to the enclosing
//!   line and the closing brace at the enclosing indentation.
//!
//! Pattern TEXT is never reflowed: in Fluent the indentation of
//! continuation lines is part of the value, so the formatter prints
//! every continuation line exactly as parsed. Literal segments (string
//! and number literals) are re-emitted as `{"..."}` with escapes.
//!
//! Every formatted message is verified: the canonical text is parsed
//! back and compared with the original message tree (pattern,
//! attributes, literal-ness of text runs). A message whose canonical
//! rendering would not re-parse to the same tree (a pathological
//! multiline layout) keeps its original block text — line endings
//! normalized — so the formatter never changes semantics and stays
//! idempotent.
//!
//! [`format_source`] refuses sources with parse errors: it returns the
//! diagnostics ([`cst::diagnostics`]) instead of a formatted string.

use std::collections::HashMap;

use crate::cst::{self, CstDiagnostic, CstEntry};
use crate::{CallArgs, Element, Message};

/// Format an FTL resource into its canonical form (see the module
/// documentation).
///
/// Returns `Err(diagnostics)` when the source has parse errors (junk
/// lines, broken values — the same records [`cst::diagnostics`]
/// reports and `rhoella lint` prints); formatting is idempotent:
/// `format_source(format_source(source)?) == format_source(source)`.
pub fn format_source(source: &str) -> Result<String, Vec<CstDiagnostic>> {
    let diagnostics = cst::diagnostics(source);
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    let messages = match crate::parse(source) {
        Ok(messages) => messages,
        Err(error) => {
            return Err(vec![CstDiagnostic {
                kind: "Parser".to_string(),
                message: error.to_string(),
                line: 1,
                column: 1,
                span: [0, 0],
            }])
        }
    };
    let entries = cst::parse(source);
    let message_entries = entries.iter().filter(|entry| entry.kind == "message").count();
    if message_entries != messages.len() {
        // Defensive: never drop content a mismatch would lose — hand
        // back the source with line endings normalized.
        return Ok(normalized_block(source));
    }

    let mut out = String::with_capacity(source.len() + 16);
    let mut pending_blank = false;
    let mut produced = false;
    let mut messages = messages.iter();
    for entry in &entries {
        match entry.kind.as_str() {
            "blank" => {
                if produced {
                    pending_blank = true;
                }
            }
            "comment" => {
                if produced && pending_blank {
                    out.push('\n');
                }
                pending_blank = false;
                produced = true;
                out.push_str(&comment_line(&entry.text));
                out.push('\n');
            }
            "message" => {
                if produced && pending_blank {
                    out.push('\n');
                }
                pending_blank = false;
                produced = true;
                let message = messages.next().expect("message count checked above");
                out.push_str(&render_message(entry, message));
            }
            _ => {
                if produced && pending_blank {
                    out.push('\n');
                }
                pending_blank = false;
                produced = true;
                out.push_str(&normalized_block(&entry.text));
            }
        }
    }
    Ok(out)
}

/// True when `source` is already in canonical form (no parse errors
/// and byte-identical to its formatted rendering).
pub fn is_canonical(source: &str) -> bool {
    match format_source(source) {
        Ok(formatted) => formatted == source,
        Err(_) => false,
    }
}

/// Line endings to `\n` (a lone `\r` is a line terminator in FTL).
fn normalize_eol(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

/// A block kept verbatim: line endings normalized, final newline
/// ensured.
fn normalized_block(text: &str) -> String {
    let mut out = normalize_eol(text);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn comment_line(text: &str) -> String {
    let normalized = normalize_eol(text);
    normalized
        .trim_end_matches(|c| matches!(c, '\n' | ' ' | '\t'))
        .to_string()
}

fn push_spaces(out: &mut String, count: usize) {
    for _ in 0..count {
        out.push(' ');
    }
}

fn render_message(entry: &CstEntry, message: &Message) -> String {
    let attribute_order: Vec<String> = entry
        .attributes
        .as_ref()
        .map(|attributes| attributes.iter().map(|a| a.name.clone()).collect())
        .unwrap_or_default();
    let value_multiline = message.pattern.as_deref().map_or(false, |elements| {
        let mut rendered = String::new();
        render_pattern(elements, 0, 0, &mut rendered);
        rendered.contains('\n')
    });
    let attrs_multiline = message.attributes.values().any(|elements| {
        let mut rendered = String::new();
        render_pattern(elements, 4, 0, &mut rendered);
        rendered.contains('\n')
    });
    let candidates: Vec<(bool, bool)> = {
        let mut list = vec![(false, false)];
        if value_multiline {
            list.push((true, false));
        }
        if attrs_multiline {
            list.push((false, true));
        }
        if value_multiline && attrs_multiline {
            list.push((true, true));
        }
        list
    };
    for (next_value, next_attrs) in candidates {
        let canonical = render_message_ast(message, &attribute_order, next_value, next_attrs);
        if message_matches(entry, message, &canonical) {
            return canonical;
        }
    }
    normalized_block(&entry.text)
}

fn ordered_attributes<'a>(
    attributes: &'a HashMap<String, Vec<Element>>,
    attribute_order: &'a [String],
) -> Vec<&'a String> {
    let mut ordered: Vec<&'a String> = attribute_order
        .iter()
        .filter(|name| attributes.contains_key(*name))
        .collect();
    let mut rest: Vec<&'a String> = attributes
        .keys()
        .filter(|name| !attribute_order.contains(name))
        .collect();
    rest.sort();
    ordered.extend(rest);
    ordered
}

fn render_message_ast(
    message: &Message,
    attribute_order: &[String],
    next_value: bool,
    next_attrs: bool,
) -> String {
    let mut out = String::new();
    out.push_str(&message.id);
    match message.pattern.as_deref() {
        Some(elements) if !elements.is_empty() => render_value(&mut out, elements, 0, next_value),
        _ => out.push_str(" ="),
    }
    for name in ordered_attributes(&message.attributes, attribute_order) {
        let elements = &message.attributes[name];
        out.push('\n');
        out.push_str("    .");
        out.push_str(name);
        if elements.is_empty() {
            out.push_str(" =");
        } else {
            render_value(&mut out, elements, 4, next_attrs);
        }
    }
    out.push('\n');
    out
}

/// Append ` = <pattern>` (the inline form) or ` =` followed by the
/// pattern on the next line indented `base + 4` (the next-line form,
/// which the parser dedents back to the pattern text; used for values
/// whose text has continuation lines without indentation).
fn render_value(out: &mut String, elements: &[Element], base: usize, next_line: bool) {
    let mut inline = String::new();
    render_pattern(elements, base, 0, &mut inline);
    if next_line && inline.contains('\n') {
        out.push_str(" =\n");
        push_spaces(out, base + 4);
        render_pattern(elements, base + 4, base + 4, out);
    } else {
        out.push_str(" = ");
        out.push_str(&inline);
    }
}

/// Render a pattern (a sequence of pattern elements) starting at the
/// current position; `base` is the indentation of the line the pattern
/// starts on (select arms indent relative to it), and `text_shift`
/// spaces are inserted after every newline inside text runs (0 for the
/// inline layout; the next-line indent for the dedented form).
fn render_pattern(elements: &[Element], base: usize, text_shift: usize, out: &mut String) {
    for element in elements {
        match element {
            Element::Text(text) => push_shifted(out, text, text_shift),
            Element::TextTagged { text, spans } => render_tagged(text, spans, text_shift, out),
            Element::Str(value) => {
                out.push_str("{\"");
                escape_literal(value, out);
                out.push_str("\"}");
            }
            Element::Var(name) => {
                out.push_str("{ $");
                out.push_str(name);
                out.push_str(" }");
            }
            Element::MessageRef(id) => {
                out.push_str("{ ");
                out.push_str(id);
                out.push_str(" }");
            }
            Element::MessageAttr { id, attr } => {
                out.push_str("{ ");
                out.push_str(id);
                out.push('.');
                out.push_str(attr);
                out.push_str(" }");
            }
            Element::TermRef { id, args } => {
                out.push_str("{ ");
                out.push_str(id);
                if let Some(args) = args {
                    render_args(args, out);
                }
                out.push_str(" }");
            }
            Element::TermAttr { id, attr, args } => {
                out.push_str("{ ");
                out.push_str(id);
                out.push('.');
                out.push_str(attr);
                if let Some(args) = args {
                    render_args(args, out);
                }
                out.push_str(" }");
            }
            Element::FuncRef { name, args } => {
                out.push_str("{ ");
                out.push_str(name);
                render_args(args, out);
                out.push_str(" }");
            }
            Element::Select {
                selector,
                variants,
                default,
            } => {
                out.push_str("{ ");
                render_value_element(selector, out);
                out.push_str(" ->");
                for (index, (key, arm)) in variants.iter().enumerate() {
                    out.push('\n');
                    if index == *default {
                        push_spaces(out, base + 3);
                        out.push('*');
                    } else {
                        push_spaces(out, base + 4);
                    }
                    out.push('[');
                    out.push_str(key);
                    out.push(']');
                    if !arm.is_empty() {
                        out.push(' ');
                        render_pattern(arm, base + 4, 0, out);
                    }
                }
                out.push('\n');
                push_spaces(out, base);
                out.push('}');
            }
        }
    }
}

fn push_shifted(out: &mut String, text: &str, shift: usize) {
    if shift == 0 {
        out.push_str(text);
        return;
    }
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '\n' && !matches!(chars.peek(), None | Some('\n')) {
            push_spaces(out, shift);
        }
    }
}

/// Render a value in argument or selector position (string / number
/// literals, variables, references, function calls — no braces).
fn render_value_element(element: &Element, out: &mut String) {
    match element {
        Element::Str(value) => {
            out.push('"');
            escape_literal(value, out);
            out.push('"');
        }
        Element::Text(text) => {
            if is_number_literal(text) {
                out.push_str(text);
            } else {
                out.push('"');
                escape_literal(text, out);
                out.push('"');
            }
        }
        Element::Var(name) => {
            out.push('$');
            out.push_str(name);
        }
        Element::MessageRef(id) => out.push_str(id),
        Element::MessageAttr { id, attr } => {
            out.push_str(id);
            out.push('.');
            out.push_str(attr);
        }
        Element::TermRef { id, args } => {
            out.push_str(id);
            if let Some(args) = args {
                render_args(args, out);
            }
        }
        Element::TermAttr { id, attr, args } => {
            out.push_str(id);
            out.push('.');
            out.push_str(attr);
            if let Some(args) = args {
                render_args(args, out);
            }
        }
        Element::FuncRef { name, args } => {
            out.push_str(name);
            render_args(args, out);
        }
        Element::TextTagged { .. } | Element::Select { .. } => {
            render_pattern(std::slice::from_ref(element), 0, 0, out);
        }
    }
}

fn render_args(args: &CallArgs, out: &mut String) {
    out.push('(');
    let mut first = true;
    for value in &args.positional {
        if !first {
            out.push_str(", ");
        }
        first = false;
        render_value_element(value, out);
    }
    for (name, value) in &args.named {
        if !first {
            out.push_str(", ");
        }
        first = false;
        out.push_str(name);
        out.push_str(": ");
        render_value_element(value, out);
    }
    out.push(')');
}

/// A tagged text run: raw text spans print as text, literal spans as
/// string-literal placeables `{"..."}` (escaping `\`, `"` and control
/// characters).
fn render_tagged(
    text: &str,
    spans: &[(usize, usize, bool)],
    text_shift: usize,
    out: &mut String,
) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        // An empty literal run (`{""}`) carries no characters; the span
        // list is the only witness it was a literal.
        if spans
            .iter()
            .any(|(_, length, literal)| *literal && *length == 0)
        {
            out.push_str("{\"\"}");
        }
        return;
    }
    let mut flags = vec![false; chars.len()];
    for (start, length, literal) in spans {
        let start = (*start).min(chars.len());
        let end = start.saturating_add(*length).min(chars.len());
        for flag in flags.iter_mut().take(end).skip(start) {
            *flag = *literal;
        }
    }
    let mut i = 0usize;
    while i < chars.len() {
        if flags[i] {
            out.push_str("{\"");
            while i < chars.len() && flags[i] {
                escape_char(chars[i], out);
                i += 1;
            }
            out.push_str("\"}");
        } else {
            let c = chars[i];
            out.push(c);
            if c == '\n' && text_shift > 0 && !matches!(chars.get(i + 1), None | Some('\n')) {
                push_spaces(out, text_shift);
            }
            i += 1;
        }
    }
}

fn push_chars(out: &mut String, chars: &[char]) {
    for c in chars {
        out.push(*c);
    }
}

fn escape_literal(value: &str, out: &mut String) {
    for c in value.chars() {
        escape_char(c, out);
    }
}

fn escape_char(c: char, out: &mut String) {
    match c {
        '\\' => out.push_str("\\\\"),
        '"' => out.push_str("\\\""),
        c if c.is_control() => {
            let code = c as u32;
            if code <= 0xFFFF {
                out.push_str(&format!("\\u{code:04X}"));
            } else {
                let v = code - 0x10000;
                out.push_str(&format!(
                    "\\u{:04X}\\u{:04X}",
                    0xD800 + (v >> 10),
                    0xDC00 + (v & 0x3FF)
                ));
            }
        }
        c => out.push(c),
    }
}

/// A Fluent number literal: optional `-`, digits, optional `.` digits.
fn is_number_literal(text: &str) -> bool {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let mut parts = unsigned.split('.');
    let integral = parts.next().unwrap_or("");
    let fractional = parts.next();
    if parts.next().is_some() {
        return false;
    }
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    digits(integral) && fractional.map_or(true, digits)
}

// --- verification: the canonical text re-parses to the same tree ---

fn message_matches(entry: &CstEntry, original: &Message, canonical: &str) -> bool {
    if !cst::diagnostics(canonical).is_empty() {
        return false;
    }
    let reparsed = match crate::parse(canonical) {
        Ok(messages) => messages,
        Err(_) => return false,
    };
    if reparsed.len() != 1 {
        return false;
    }
    let candidate = &reparsed[0];
    if candidate.id != original.id {
        return false;
    }
    if !option_elements_eq(
        original.pattern.as_deref(),
        candidate.pattern.as_deref(),
    ) {
        return false;
    }
    if original.attributes.len() != candidate.attributes.len() {
        return false;
    }
    for (name, elements) in &original.attributes {
        match candidate.attributes.get(name) {
            Some(other) if elements_eq(elements, other) => {}
            _ => return false,
        }
    }
    let reparsed_entries = cst::parse(canonical);
    match reparsed_entries.first() {
        Some(first) if first.kind == "message" => {}
        _ => return false,
    }
    match (
        entry.attributes.as_ref().map(|a| a.iter().map(|x| x.name.as_str()).collect::<Vec<_>>()),
        reparsed_entries
            .first()
            .and_then(|e| e.attributes.as_ref())
            .map(|a| a.iter().map(|x| x.name.as_str()).collect::<Vec<_>>()),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

fn option_elements_eq(a: Option<&[Element]>, b: Option<&[Element]>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => elements_eq(x, y),
        _ => false,
    }
}

fn elements_eq(a: &[Element], b: &[Element]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| element_eq(x, y))
}

fn tagged_chars(text: &str, spans: &[(usize, usize, bool)]) -> Vec<(char, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let mut flags = vec![false; chars.len()];
    for (start, length, literal) in spans {
        let end = start.saturating_add(*length).min(chars.len());
        for flag in flags.iter_mut().take(end).skip((*start).min(chars.len())) {
            *flag = *literal;
        }
    }
    chars.into_iter().zip(flags).collect()
}

fn plain_chars(text: &str) -> Vec<(char, bool)> {
    text.chars().map(|c| (c, false)).collect()
}

fn element_eq(a: &Element, b: &Element) -> bool {
    match (a, b) {
        (Element::Text(x), Element::Text(y)) => x == y,
        (Element::Text(x), Element::TextTagged { text, spans }) => {
            plain_chars(x) == tagged_chars(text, spans)
        }
        (Element::TextTagged { text, spans }, Element::Text(y)) => {
            tagged_chars(text, spans) == plain_chars(y)
        }
        (
            Element::TextTagged { text: x, spans: sx },
            Element::TextTagged { text: y, spans: sy },
        ) => tagged_chars(x, sx) == tagged_chars(y, sy),
        (Element::Str(x), Element::Str(y)) => x == y,
        (Element::Var(x), Element::Var(y)) => x == y,
        (Element::MessageRef(x), Element::MessageRef(y)) => x == y,
        (
            Element::MessageAttr { id: i1, attr: a1 },
            Element::MessageAttr { id: i2, attr: a2 },
        ) => i1 == i2 && a1 == a2,
        (Element::TermRef { id: i1, args: a1 }, Element::TermRef { id: i2, args: a2 }) => {
            i1 == i2 && option_args_eq(a1.as_ref(), a2.as_ref())
        }
        (
            Element::TermAttr { id: i1, attr: t1, args: a1 },
            Element::TermAttr { id: i2, attr: t2, args: a2 },
        ) => i1 == i2 && t1 == t2 && option_args_eq(a1.as_ref(), a2.as_ref()),
        (Element::FuncRef { name: n1, args: a1 }, Element::FuncRef { name: n2, args: a2 }) => {
            n1 == n2 && args_eq(a1, a2)
        }
        (
            Element::Select { selector: s1, variants: v1, default: d1 },
            Element::Select { selector: s2, variants: v2, default: d2 },
        ) => {
            d1 == d2
                && element_eq(s1, s2)
                && v1.len() == v2.len()
                && v1
                    .iter()
                    .zip(v2)
                    .all(|((k1, a1), (k2, a2))| k1 == k2 && elements_eq(a1, a2))
        }
        _ => false,
    }
}

fn option_args_eq(a: Option<&CallArgs>, b: Option<&CallArgs>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => args_eq(x, y),
        _ => false,
    }
}

fn args_eq(a: &CallArgs, b: &CallArgs) -> bool {
    a.positional.len() == b.positional.len()
        && a.positional
            .iter()
            .zip(&b.positional)
            .all(|(x, y)| element_eq(x, y))
        && a.named.len() == b.named.len()
        && a.named
            .iter()
            .zip(&b.named)
            .all(|((n1, v1), (n2, v2))| n1 == n2 && element_eq(v1, v2))
}

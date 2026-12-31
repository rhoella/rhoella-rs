//! The shared Unicode set and property machinery of the CLDR-driven
//! engines (rhoella/rhoella#442, #445): a set of Unicode scalar values
//! as sorted, disjoint, inclusive `[lo, hi]` ranges with the UnicodeSet
//! algebra, and the `\p{...}` / `\P{...}` property resolver over the
//! sealed `unicode-properties.json` artifact (UCD 18.0.0).
//!
//! Ported from the Ruby reference (`reference/ruby/rhoella/unicode_set.rb`);
//! extracted from `segmentation.rs` so the transforms engine
//! (rhoella/rhoella#445) shares the same set algebra.

use std::collections::HashMap;

use serde_json::Value;

use crate::FluentError;

/// The last Unicode scalar value.
pub(crate) const MAX_CP: u32 = 0x10FFFF;

fn cldr_error(message: impl Into<String>) -> FluentError {
    FluentError::Cldr(message.into())
}

/// A set of Unicode scalar values as sorted, disjoint, inclusive
/// `[lo, hi]` ranges — the shared UnicodeSet the CLDR rules use.
#[derive(Clone, Debug, Default)]
pub(crate) struct ClassSet {
    pub(crate) ranges: Vec<(u32, u32)>,
}

impl ClassSet {
    pub(crate) fn new(mut ranges: Vec<(u32, u32)>) -> ClassSet {
        if ranges.is_empty() {
            return ClassSet { ranges: Vec::new() };
        }
        ranges.sort_by_key(|range| range.0);
        let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (lo, hi) in ranges {
            if let Some(last) = out.last_mut() {
                if lo <= last.1.saturating_add(1) {
                    if hi > last.1 {
                        last.1 = hi;
                    }
                    continue;
                }
            }
            out.push((lo, hi));
        }
        ClassSet { ranges: out }
    }

    pub(crate) fn from_range(lo: u32, hi: u32) -> ClassSet {
        ClassSet {
            ranges: vec![(lo, hi)],
        }
    }

    pub(crate) fn universe() -> ClassSet {
        ClassSet::from_range(0, MAX_CP)
    }

    pub(crate) fn empty() -> ClassSet {
        ClassSet { ranges: Vec::new() }
    }

    pub(crate) fn union(&self, other: &ClassSet) -> ClassSet {
        let mut all = self.ranges.clone();
        all.extend_from_slice(&other.ranges);
        ClassSet::new(all)
    }

    pub(crate) fn intersect(&self, other: &ClassSet) -> ClassSet {
        let a = &self.ranges;
        let b = &other.ranges;
        let mut out = Vec::new();
        let (mut i, mut j) = (0usize, 0usize);
        while i < a.len() && j < b.len() {
            let lo = a[i].0.max(b[j].0);
            let hi = a[i].1.min(b[j].1);
            if lo <= hi {
                out.push((lo, hi));
            }
            if a[i].1 < b[j].1 {
                i += 1;
            } else {
                j += 1;
            }
        }
        ClassSet::new(out)
    }

    pub(crate) fn difference(&self, other: &ClassSet) -> ClassSet {
        let mut out = Vec::new();
        for &(lo, hi) in &self.ranges {
            let mut cur = lo;
            for &(blo, bhi) in &other.ranges {
                if blo > hi {
                    break;
                }
                if bhi < cur {
                    continue;
                }
                if cur < blo {
                    out.push((cur, blo - 1));
                }
                cur = bhi.saturating_add(1);
                if cur > hi {
                    break;
                }
            }
            if cur <= hi {
                out.push((cur, hi));
            }
        }
        ClassSet::new(out)
    }

    pub(crate) fn complement(&self) -> ClassSet {
        let mut out = Vec::new();
        let mut cur = 0u32;
        for &(lo, hi) in &self.ranges {
            if cur < lo {
                out.push((cur, lo - 1));
            }
            cur = hi + 1;
        }
        if cur <= MAX_CP {
            out.push((cur, MAX_CP));
        }
        ClassSet::new(out)
    }

    pub(crate) fn member(&self, cp: u32) -> bool {
        let ranges = &self.ranges;
        if ranges.is_empty() {
            return false;
        }
        let mut lo = 0usize;
        let mut hi = ranges.len() - 1;
        while lo <= hi {
            let mid = (lo + hi) >> 1;
            let (a, b) = ranges[mid];
            if cp < a {
                if mid == 0 {
                    return false;
                }
                hi = mid - 1;
            } else if cp > b {
                lo = mid + 1;
            } else {
                return true;
            }
        }
        false
    }
}

/// Resolves `\p{...}` / `\P{...}` property escapes against the sealed
/// unicode-properties.json artifact (UCD 18.0.0): properties keyed by
/// canonical name, values by canonical value name, with the UCD alias
/// tables; a lone name is a binary property (`\p{Extended_Pictographic}`)
/// or a General_Category / Script value (`\p{Hiragana}`).
pub(crate) struct Properties<'a> {
    props: &'a serde_json::Map<String, Value>,
    prop_aliases: Option<&'a serde_json::Map<String, Value>>,
    value_aliases: Option<&'a serde_json::Map<String, Value>>,
    cache: HashMap<String, ClassSet>,
}

fn json_str_map(value: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
    value.and_then(Value::as_object)
}

/// UAX #44 loose matching: case, `_`, `-` and spaces are ignored.
fn loose_name(s: &str) -> String {
    s.chars()
        .filter(|c| *c != '_' && *c != '-' && *c != ' ')
        .flat_map(char::to_lowercase)
        .collect()
}

impl<'a> Properties<'a> {
    pub(crate) fn new(artifact: &'a Value) -> Result<Properties<'a>, FluentError> {
        let props = artifact
            .get("properties")
            .and_then(Value::as_object)
            .ok_or_else(|| cldr_error("unicode-properties.json carries no properties"))?;
        Ok(Properties {
            props,
            prop_aliases: json_str_map(artifact.get("property_aliases")),
            value_aliases: json_str_map(artifact.get("value_aliases")),
            cache: HashMap::new(),
        })
    }

    pub(crate) fn property(&mut self, text: &str, negated: bool) -> Result<ClassSet, FluentError> {
        let set = match self.cache.get(text) {
            Some(set) => set.clone(),
            None => {
                let set = self.build(text)?;
                self.cache.insert(text.to_string(), set.clone());
                set
            }
        };
        Ok(if negated { set.complement() } else { set })
    }

    pub(crate) fn alias(&self, key: &str) -> Option<String> {
        self.prop_aliases
            .and_then(|aliases| aliases.get(key))
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    pub(crate) fn value_alias(&self, prop: &str, value: &str) -> String {
        self.value_aliases
            .and_then(|aliases| aliases.get(prop))
            .and_then(|table| table.get(value))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string())
    }

    /// Resolves an ICU-style class expression (`[:Hiragana:]`,
    /// `[:LineBreak = Complex_Context:]`, `[:lb=HH:]`) with the UAX #44
    /// loose matching the Unicode break-DFA symbol definitions use:
    /// case, `_`, `-` and spaces are ignored on property and value names
    /// (`LineBreak` → `Line_Break`, `Complex_Context` → `SA`).
    pub(crate) fn build_loose(&self, text: &str) -> Result<ClassSet, FluentError> {
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => (name.trim(), Some(value.trim())),
            None => (text.trim(), None),
        };
        let lname = loose_name(name);
        let prop = self
            .prop_aliases
            .and_then(|aliases| aliases.iter().find(|(key, _)| loose_name(key) == lname))
            .and_then(|(_, value)| value.as_str())
            .map(str::to_string)
            .or_else(|| {
                self.props
                    .keys()
                    .find(|key| loose_name(key) == lname)
                    .cloned()
            })
            .unwrap_or_else(|| name.to_string());
        if let Some(table) = self.props.get(&prop) {
            let Some(value) = value else {
                if table.get("True").is_some() {
                    return self.from_table(&prop, "True");
                }
                return Err(cldr_error(format!("property {name:?} needs a value")));
            };
            let canon = self.value_alias_loose(&prop, value).ok_or_else(|| {
                cldr_error(format!("unknown value {value:?} for property {prop}"))
            })?;
            return self.from_table(&prop, &canon);
        }
        if value.is_none() {
            for table_name in ["General_Category", "Script"] {
                if let Some(table) = self.props.get(table_name) {
                    if let Some(canon) = self.value_alias_loose(table_name, name) {
                        if table.get(&canon).is_some() {
                            return self.from_table(table_name, &canon);
                        }
                    }
                }
            }
        }
        Err(cldr_error(format!("unknown Unicode property {name:?}")))
    }

    /// The canonical value name for `value` under `prop`, exact first
    /// then through the value-alias table under UAX #44 loose matching.
    fn value_alias_loose(&self, prop: &str, value: &str) -> Option<String> {
        let table = self.props.get(prop)?;
        if table.get(value).is_some() {
            return Some(value.to_string());
        }
        let lvalue = loose_name(value);
        if let Some(aliases) = self
            .value_aliases
            .and_then(|aliases| aliases.get(prop))
            .and_then(Value::as_object)
        {
            if let Some((_, canon)) = aliases.iter().find(|(key, _)| loose_name(key) == lvalue) {
                if let Some(canon) = canon.as_str() {
                    if table.get(canon).is_some() {
                        return Some(canon.to_string());
                    }
                }
            }
        }
        table
            .as_object()?
            .keys()
            .find(|key| loose_name(key) == lvalue)
            .cloned()
    }

    pub(crate) fn build(&self, text: &str) -> Result<ClassSet, FluentError> {
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => (name.trim(), Some(value.trim())),
            None => (text.trim(), None),
        };
        let prop = self.alias(name).unwrap_or_else(|| name.to_string());
        if let Some(table) = self.props.get(&prop) {
            let Some(value) = value else {
                if table.get("True").is_some() {
                    return self.from_table(&prop, "True");
                }
                return Err(cldr_error(format!("property {name:?} needs a value")));
            };
            let canon = self.value_alias(&prop, value);
            if table.get(&canon).is_none() {
                return Err(cldr_error(format!(
                    "unknown value {value:?} for property {prop}"
                )));
            }
            return self.from_table(&prop, &canon);
        }
        // A bare name that is not a property: a General_Category value
        // ([:L:], [:Nd:], [:Uppercase_Letter:]) or a Script value
        // ([:Latin:], [:Hiragana:]) — the UnicodeSet shorthand.
        if value.is_none() {
            for table_name in ["General_Category", "Script"] {
                if let Some(table) = self.props.get(table_name) {
                    let canon = self.value_alias(table_name, name);
                    if table.get(&canon).is_some() {
                        return self.from_table(table_name, &canon);
                    }
                }
            }
        }
        Err(cldr_error(format!("unknown Unicode property {name:?}")))
    }

    pub(crate) fn from_table(&self, prop: &str, value: &str) -> Result<ClassSet, FluentError> {
        let ranges = self
            .props
            .get(prop)
            .and_then(|table| table.get(value))
            .and_then(Value::as_array)
            .ok_or_else(|| cldr_error(format!("unknown value {value:?} for property {prop}")))?;
        let mut out = Vec::with_capacity(ranges.len());
        for pair in ranges {
            let lo = pair.get(0).and_then(Value::as_u64).unwrap_or(0) as u32;
            let hi = pair.get(1).and_then(Value::as_u64).unwrap_or(0) as u32;
            out.push((lo, hi));
        }
        Ok(ClassSet::new(out))
    }
}

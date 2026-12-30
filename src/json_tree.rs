//! The baked JSON tree (rhoella/rhoella#440): the binary form of the
//! nested CLDR artifacts (units, display-names, currencies, time-zones,
//! calendars, rbnf, subdivision-names), mapped by reference (written by
//! rhoella-cldr's tools/json_tree_bin.rb; every integer little-endian).
//! The JSON artifact stays the source of truth and the fallback
//! (in-memory packages, the wasm leg, big-endian hosts).
//!
//! ```text
//! "RHJT" | u8 version=1 | u8[3] reserved
//! u32 release_len | release bytes
//! u32 string_count | u32[string_count + 1] string_offsets
//! u32 string_blob_len | string_blob
//! u32 int_count | i64[int_count]
//! u32 float_count | f64[float_count]
//! u32 entry_count | { u32 key_string, u32 value_node }[entry_count]
//! u32 node_count
//! Node[node_count]  each: u8 tag | u8[3] reserved | u32 a | u32 b
//! ```
//!
//! Node tags: 0 null, 1 false, 2 true, 3 int (a = int table index),
//! 4 float (a = float table index), 5 string (a = string index),
//! 6 array (a = first child node, b = count; the children are the
//! consecutive nodes a..a+b-1), 7 object (a = first entry, b = count).
//! Node 0 is the root; keys keep the JSON document order.
use memmap2::Mmap;
use serde_json::{Map, Value};
use std::path::Path;

pub(crate) const MAGIC: &[u8; 4] = b"RHJT";
pub(crate) const VERSION: u8 = 1;
pub(crate) const FORMAT: &str = "json-tree-v1";

/// The deepest nesting the reader walks (the CLDR artifacts stay below
/// ten levels; a hostile input cannot exhaust the stack).
const MAX_DEPTH: usize = 128;

const TAG_NULL: u8 = 0;
const TAG_FALSE: u8 = 1;
const TAG_TRUE: u8 = 2;
const TAG_INT: u8 = 3;
const TAG_FLOAT: u8 = 4;
const TAG_STRING: u8 = 5;
const TAG_ARRAY: u8 = 6;
const TAG_OBJECT: u8 = 7;

const NODE_BYTES: usize = 12;

pub(crate) struct JsonTree {
    map: Mmap,
    strings: usize,
    string_blob: usize,
    string_count: u32,
    ints: usize,
    int_count: u32,
    floats: usize,
    float_count: u32,
    entries: usize,
    entry_count: u32,
    nodes: usize,
    node_count: u32,
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    let end = at
        .checked_add(4)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| "truncated baked JSON tree".to_string())?;
    Ok(u32::from_le_bytes(bytes[at..end].try_into().expect("4 bytes")))
}

fn take(bytes: &[u8], pos: usize, len: usize) -> Result<usize, String> {
    pos.checked_add(len)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| "truncated baked JSON tree".to_string())
}

impl JsonTree {
    pub(crate) fn from_file(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path)
            .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
        // SAFETY: the file is a sealed, immutable data artifact; the
        // mapping is read-only and lives inside this JsonTree.
        let map = unsafe { Mmap::map(&file) }
            .map_err(|error| format!("cannot map {}: {error}", path.display()))?;
        Self::from_mmap(map)
    }

    fn from_mmap(map: Mmap) -> Result<Self, String> {
        if !cfg!(target_endian = "little") {
            return Err("the baked JSON tree is little-endian only on this host".to_string());
        }
        let bytes: &[u8] = &map;
        if bytes.len() < 8 || &bytes[0..4] != MAGIC {
            return Err("not a baked JSON tree (bad magic)".to_string());
        }
        if bytes[4] != VERSION {
            return Err(format!("unsupported baked JSON tree version {}", bytes[4]));
        }
        let mut pos = 8usize;
        let release_len = u32_at(bytes, pos)? as usize;
        pos += 4;
        let end = take(bytes, pos, release_len)?;
        std::str::from_utf8(&bytes[pos..end])
            .map_err(|_| "non-UTF-8 release in baked JSON tree".to_string())?;
        pos = end;
        let string_count = u32_at(bytes, pos)?;
        pos += 4;
        let strings = pos;
        pos = take(bytes, pos, 4 * (string_count as usize + 1))?;
        let blob_len = u32_at(bytes, pos)? as usize;
        pos += 4;
        let string_blob = pos;
        pos = take(bytes, pos, blob_len)?;
        let int_count = u32_at(bytes, pos)?;
        pos += 4;
        let ints = pos;
        pos = take(bytes, pos, 8 * int_count as usize)?;
        let float_count = u32_at(bytes, pos)?;
        pos += 4;
        let floats = pos;
        pos = take(bytes, pos, 8 * float_count as usize)?;
        let entry_count = u32_at(bytes, pos)?;
        pos += 4;
        let entries = pos;
        pos = take(bytes, pos, 8 * entry_count as usize)?;
        let node_count = u32_at(bytes, pos)?;
        pos += 4;
        let nodes = pos;
        pos = take(bytes, pos, NODE_BYTES * node_count as usize)?;
        if pos != bytes.len() {
            return Err("trailing bytes after the baked JSON tree nodes".to_string());
        }

        let tree = JsonTree {
            map,
            strings,
            string_blob,
            string_count,
            ints,
            int_count,
            floats,
            float_count,
            entries,
            entry_count,
            nodes,
            node_count,
        };
        tree.validate_strings()?;
        tree.validate()?;
        Ok(tree)
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.map
    }

    fn validate_strings(&self) -> Result<(), String> {
        let bytes: &[u8] = &self.map;
        let count = self.string_count as usize;
        let mut previous = 0u32;
        for i in 0..=count {
            let offset = u32_at(bytes, self.strings + 4 * i)?;
            if offset < previous || offset as usize > bytes.len() - self.string_blob {
                return Err("baked JSON tree string offsets out of bounds".to_string());
            }
            if i > 0 {
                let start = self.string_blob + previous as usize;
                let end = self.string_blob + offset as usize;
                std::str::from_utf8(&bytes[start..end])
                    .map_err(|_| "non-UTF-8 string in baked JSON tree".to_string())?;
            }
            previous = offset;
        }
        Ok(())
    }

    fn node(&self, idx: usize) -> Result<(u8, u32, u32), String> {
        if idx >= self.node_count as usize {
            return Err("baked JSON tree node index out of range".to_string());
        }
        let at = self.nodes + idx * NODE_BYTES;
        let bytes: &[u8] = &self.map;
        let tag = bytes[at];
        let a = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().expect("4 bytes"));
        let b = u32::from_le_bytes(bytes[at + 8..at + 12].try_into().expect("4 bytes"));
        Ok((tag, a, b))
    }

    fn entry(&self, idx: usize) -> Result<(u32, u32), String> {
        if idx >= self.entry_count as usize {
            return Err("baked JSON tree entry index out of range".to_string());
        }
        let at = self.entries + idx * 8;
        let bytes: &[u8] = &self.map;
        let key = u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
        let value = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().expect("4 bytes"));
        Ok((key, value))
    }

    fn string_at(&self, idx: u32) -> Result<&str, String> {
        if idx >= self.string_count {
            return Err("baked JSON tree string index out of range".to_string());
        }
        let bytes: &[u8] = &self.map;
        let start = u32_at(bytes, self.strings + 4 * idx as usize)? as usize;
        let end = u32_at(bytes, self.strings + 4 * (idx as usize + 1))? as usize;
        std::str::from_utf8(&bytes[self.string_blob + start..self.string_blob + end])
            .map_err(|_| "non-UTF-8 string in baked JSON tree".to_string())
    }

    fn int_at(&self, idx: u32) -> Result<i64, String> {
        if idx >= self.int_count {
            return Err("baked JSON tree int index out of range".to_string());
        }
        let at = self.ints + 8 * idx as usize;
        let bytes: &[u8] = &self.map;
        Ok(i64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes")))
    }

    fn float_at(&self, idx: u32) -> Result<f64, String> {
        if idx >= self.float_count {
            return Err("baked JSON tree float index out of range".to_string());
        }
        let at = self.floats + 8 * idx as usize;
        let bytes: &[u8] = &self.map;
        Ok(f64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes")))
    }

    fn check_node(&self, idx: usize, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("baked JSON tree nesting too deep".to_string());
        }
        let (tag, a, b) = self.node(idx)?;
        match tag {
            TAG_NULL | TAG_FALSE | TAG_TRUE => Ok(()),
            TAG_INT => {
                if a >= self.int_count {
                    return Err("baked JSON tree int index out of range".to_string());
                }
                Ok(())
            }
            TAG_FLOAT => {
                if a >= self.float_count {
                    return Err("baked JSON tree float index out of range".to_string());
                }
                Ok(())
            }
            TAG_STRING => {
                if a >= self.string_count {
                    return Err("baked JSON tree string index out of range".to_string());
                }
                Ok(())
            }
            TAG_ARRAY => {
                let first = a as usize;
                let count = b as usize;
                let end = first
                    .checked_add(count)
                    .filter(|end| *end <= self.node_count as usize)
                    .ok_or_else(|| "baked JSON tree array children out of range".to_string())?;
                for i in first..end {
                    self.check_node(i, depth + 1)?;
                }
                Ok(())
            }
            TAG_OBJECT => {
                let first = a as usize;
                let count = b as usize;
                let end = first
                    .checked_add(count)
                    .filter(|end| *end <= self.entry_count as usize)
                    .ok_or_else(|| "baked JSON tree object entries out of range".to_string())?;
                for i in first..end {
                    let (key, value) = self.entry(i)?;
                    if key >= self.string_count {
                        return Err("baked JSON tree entry key out of range".to_string());
                    }
                    self.check_node(value as usize, depth + 1)?;
                }
                Ok(())
            }
            other => Err(format!("unknown baked JSON tree node tag {other}")),
        }
    }

    /// The structural walk over the whole tree from the root.
    pub(crate) fn validate(&self) -> Result<(), String> {
        self.check_node(0, 0)
    }

    fn node_value(&self, idx: usize, depth: usize) -> Result<Value, String> {
        if depth > MAX_DEPTH {
            return Err("baked JSON tree nesting too deep".to_string());
        }
        let (tag, a, b) = self.node(idx)?;
        Ok(match tag {
            TAG_NULL => Value::Null,
            TAG_FALSE => Value::Bool(false),
            TAG_TRUE => Value::Bool(true),
            TAG_INT => Value::Number(self.int_at(a)?.into()),
            TAG_FLOAT => {
                let f = self.float_at(a)?;
                Value::Number(serde_json::Number::from_f64(f).ok_or_else(|| {
                    "non-finite number in baked JSON tree".to_string()
                })?)
            }
            TAG_STRING => Value::String(self.string_at(a)?.to_string()),
            TAG_ARRAY => {
                let first = a as usize;
                let count = b as usize;
                let mut out = Vec::with_capacity(count);
                for i in 0..count {
                    out.push(self.node_value(first + i, depth + 1)?);
                }
                Value::Array(out)
            }
            TAG_OBJECT => {
                let first = a as usize;
                let count = b as usize;
                let mut out = Map::new();
                for i in 0..count {
                    let (key, value) = self.entry(first + i)?;
                    out.insert(
                        self.string_at(key)?.to_string(),
                        self.node_value(value as usize, depth + 1)?,
                    );
                }
                Value::Object(out)
            }
            other => return Err(format!("unknown baked JSON tree node tag {other}")),
        })
    }

    /// The whole document as a JSON value (replaces the text parse).
    pub(crate) fn to_value(&self) -> Result<Value, String> {
        self.node_value(0, 0)
    }

    fn path_node(&self, keys: &[&str]) -> Result<Option<usize>, String> {
        let mut cur = 0usize;
        for key in keys {
            let (tag, a, b) = self.node(cur)?;
            if tag != TAG_OBJECT {
                return Ok(None);
            }
            let first = a as usize;
            let count = b as usize;
            let mut found = None;
            for i in 0..count {
                let (k, v) = self.entry(first + i)?;
                if self.string_at(k)? == *key {
                    found = Some(v as usize);
                    break;
                }
            }
            match found {
                Some(next) => cur = next,
                None => return Ok(None),
            }
        }
        Ok(Some(cur))
    }

    /// The subtree at an object-key path (zero-copy: only the requested
    /// subtree is materialized); None when a step is missing or not an
    /// object.
    pub(crate) fn get_path(&self, keys: &[&str]) -> Result<Option<Value>, String> {
        match self.path_node(keys)? {
            Some(node) => Ok(Some(self.node_value(node, 0)?)),
            None => Ok(None),
        }
    }

    /// The object keys at a path (no value materialization); None when a
    /// step is missing or not an object.
    pub(crate) fn keys_at(&self, keys: &[&str]) -> Result<Option<Vec<String>>, String> {
        let Some(node) = self.path_node(keys)? else {
            return Ok(None);
        };
        let (tag, a, b) = self.node(node)?;
        if tag != TAG_OBJECT {
            return Ok(None);
        }
        let first = a as usize;
        let count = b as usize;
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let (k, _) = self.entry(first + i)?;
            out.push(self.string_at(k)?.to_string());
        }
        Ok(Some(out))
    }
}

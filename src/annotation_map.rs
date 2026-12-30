//! The baked annotation map (rhoella/rhoella#440): the binary form of
//! annotations/<locale>.json and annotations-derived/<locale>.json,
//! mapped by reference (written by rhoella-cldr's
//! tools/annotation_map_bin.rb; every integer little-endian). The JSON
//! artifact stays the source of truth and the fallback (in-memory
//! packages, the wasm leg, big-endian hosts).
//!
//! ```text
//! "RHAN" | u8 version=1 | u8[3] reserved
//! u32 release_len | release bytes
//! u32 locale_len | locale bytes
//! u32 entry_count
//! u32 key_offsets[entry_count + 1]
//! u32 rec_offsets[entry_count + 1]
//! u32 key_blob_len | key_blob
//! u32 rec_blob_len | rec_blob
//! ```
//!
//! Keys are the emoji strings sorted by UTF-8 bytes; each record is
//! `u8 field_count`, then per field `u8 field_id` (0 = default,
//! 1 = tts), `u8 string_count`, and per string `u32 len | bytes`.
use memmap2::Mmap;
use serde_json::{Map, Value};
use std::path::Path;

pub(crate) const MAGIC: &[u8; 4] = b"RHAN";
pub(crate) const VERSION: u8 = 1;
pub(crate) const FORMAT: &str = "annotation-map-v1";

pub(crate) struct AnnotationMap {
    map: Mmap,
    entry_count: usize,
    key_offsets: usize,
    rec_offsets: usize,
    key_blob: (usize, usize),
    rec_blob: (usize, usize),
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, String> {
    let end = at
        .checked_add(4)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(|| "truncated baked annotation map".to_string())?;
    Ok(u32::from_le_bytes(
        bytes[at..end].try_into().expect("4 bytes"),
    ))
}

/// Walks one record, checking every length and every string is UTF-8.
fn validate_record(bytes: &[u8]) -> Result<(), String> {
    let mut pos = 1usize;
    let take = |pos: usize, len: usize| -> Result<usize, String> {
        let end = pos
            .checked_add(len)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| "truncated baked annotation record".to_string())?;
        Ok(end)
    };
    let fields = *bytes.first().ok_or_else(|| "empty baked annotation record".to_string())? as usize;
    for _ in 0..fields {
        let end = take(pos, 2)?;
        let field_id = bytes[pos];
        let count = bytes[pos + 1] as usize;
        if field_id > 1 {
            return Err(format!("unknown baked annotation field id {field_id}"));
        }
        pos = end;
        for _ in 0..count {
            let end = take(pos, 4)?;
            let len = u32::from_le_bytes(bytes[pos..end].try_into().expect("4 bytes")) as usize;
            pos = take(end, len)?;
            std::str::from_utf8(&bytes[end..pos])
                .map_err(|_| "non-UTF-8 annotation string".to_string())?;
        }
    }
    if pos != bytes.len() {
        return Err("baked annotation record has trailing bytes".to_string());
    }
    Ok(())
}

impl AnnotationMap {
    pub(crate) fn from_file(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path)
            .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
        // SAFETY: the file is a sealed, immutable data artifact; the
        // mapping is read-only and lives inside this AnnotationMap.
        let map = unsafe { Mmap::map(&file) }
            .map_err(|error| format!("cannot map {}: {error}", path.display()))?;
        Self::from_mmap(map)
    }

    fn from_mmap(map: Mmap) -> Result<Self, String> {
        if !cfg!(target_endian = "little") {
            return Err("the baked annotation map is little-endian only on this host".to_string());
        }
        let bytes: &[u8] = &map;
        if bytes.len() < 8 || &bytes[0..4] != MAGIC {
            return Err("not a baked annotation map (bad magic)".to_string());
        }
        if bytes[4] != VERSION {
            return Err(format!("unsupported baked annotation map version {}", bytes[4]));
        }
        let mut pos = 8usize;
        let release_len = u32_at(bytes, pos)? as usize;
        pos += 4;
        let end = pos
            .checked_add(release_len)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| "truncated baked annotation map".to_string())?;
        std::str::from_utf8(&bytes[pos..end])
            .map_err(|_| "non-UTF-8 release in baked annotation map".to_string())?;
        pos = end;
        let locale_len = u32_at(bytes, pos)? as usize;
        pos += 4;
        let end = pos
            .checked_add(locale_len)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| "truncated baked annotation map".to_string())?;
        std::str::from_utf8(&bytes[pos..end])
            .map_err(|_| "non-UTF-8 locale in baked annotation map".to_string())?;
        pos = end;
        let entry_count = u32_at(bytes, pos)? as usize;
        pos += 4;
        let table = (entry_count + 1)
            .checked_mul(4)
            .ok_or_else(|| "oversized baked annotation map".to_string())?;
        let key_offsets = pos;
        pos = pos
            .checked_add(table)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| "truncated baked annotation map".to_string())?;
        let rec_offsets = pos;
        pos = pos
            .checked_add(table)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| "truncated baked annotation map".to_string())?;
        let key_blob_len = u32_at(bytes, pos)? as usize;
        pos += 4;
        let key_blob = (pos, key_blob_len);
        let end = pos
            .checked_add(key_blob_len)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| "truncated baked annotation map".to_string())?;
        pos = end;
        let rec_blob_len = u32_at(bytes, pos)? as usize;
        pos += 4;
        let rec_blob = (pos, rec_blob_len);
        let end = pos
            .checked_add(rec_blob_len)
            .filter(|end| *end <= bytes.len())
            .ok_or_else(|| "truncated baked annotation map".to_string())?;
        if end != bytes.len() {
            return Err("baked annotation map has trailing bytes".to_string());
        }

        let map = Self {
            map,
            entry_count,
            key_offsets,
            rec_offsets,
            key_blob,
            rec_blob,
        };
        // Structural validation: offsets in range and monotonic, keys
        // UTF-8 and strictly sorted, every record well-formed.
        if entry_count > 0 {
            if map.offset_at(key_offsets, 0) != 0
                || map.offset_at(key_offsets, entry_count) as usize != key_blob_len
                || map.offset_at(rec_offsets, 0) != 0
                || map.offset_at(rec_offsets, entry_count) as usize != rec_blob_len
            {
                return Err("baked annotation map offsets do not span their blobs".to_string());
            }
        }
        let mut previous: Option<&[u8]> = None;
        for i in 0..entry_count {
            let k0 = map.offset_at(key_offsets, i) as usize;
            let k1 = map.offset_at(key_offsets, i + 1) as usize;
            if k0 > k1 || k1 > key_blob_len {
                return Err("invalid baked annotation key offsets".to_string());
            }
            let key = &map.map[key_blob.0 + k0..key_blob.0 + k1];
            std::str::from_utf8(key)
                .map_err(|_| "non-UTF-8 key in baked annotation map".to_string())?;
            if let Some(previous) = previous {
                if previous >= key {
                    return Err("baked annotation keys are not strictly sorted".to_string());
                }
            }
            previous = Some(key);
            let r0 = map.offset_at(rec_offsets, i) as usize;
            let r1 = map.offset_at(rec_offsets, i + 1) as usize;
            if r0 > r1 || r1 > rec_blob_len {
                return Err("invalid baked annotation record offsets".to_string());
            }
            validate_record(&map.map[rec_blob.0 + r0..rec_blob.0 + r1])?;
        }
        Ok(map)
    }

    fn offset_at(&self, table: usize, index: usize) -> u32 {
        u32_at(&self.map, table + index * 4).expect("validated offset table")
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.map
    }

    fn key_at(&self, index: usize) -> &[u8] {
        let start = self.offset_at(self.key_offsets, index) as usize;
        let end = self.offset_at(self.key_offsets, index + 1) as usize;
        &self.map[self.key_blob.0 + start..self.key_blob.0 + end]
    }

    fn find(&self, key: &str) -> Option<usize> {
        let needle = key.as_bytes();
        let (mut lo, mut hi) = (0usize, self.entry_count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.key_at(mid).cmp(needle) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid),
            }
        }
        None
    }

    fn record_value(&self, index: usize) -> Value {
        let start = self.offset_at(self.rec_offsets, index) as usize;
        let end = self.offset_at(self.rec_offsets, index + 1) as usize;
        let bytes = &self.map[self.rec_blob.0 + start..self.rec_blob.0 + end];
        let mut pos = 1usize;
        let fields = bytes[0] as usize;
        let mut object = Map::with_capacity(fields);
        for _ in 0..fields {
            let field = match bytes[pos] {
                0 => "default",
                _ => "tts",
            };
            let count = bytes[pos + 1] as usize;
            pos += 2;
            let mut strings = Vec::with_capacity(count);
            for _ in 0..count {
                let len =
                    u32::from_le_bytes(bytes[pos..pos + 4].try_into().expect("4 bytes")) as usize;
                pos += 4;
                strings.push(Value::String(
                    std::str::from_utf8(&bytes[pos..pos + len])
                        .expect("validated annotation string")
                        .to_string(),
                ));
                pos += len;
            }
            object.insert(field.to_string(), Value::Array(strings));
        }
        Value::Object(object)
    }

    /// The annotation record for one emoji, or None when the map does
    /// not carry it.
    pub(crate) fn get(&self, emoji: &str) -> Option<Value> {
        self.find(emoji).map(|index| self.record_value(index))
    }

    /// The whole `annotations` object, materialized for the whole-map
    /// surface (`emoji_annotations`).
    pub(crate) fn to_value(&self) -> Value {
        let mut object = Map::new();
        for index in 0..self.entry_count {
            let key = std::str::from_utf8(self.key_at(index))
                .expect("validated annotation key")
                .to_string();
            object.insert(key, self.record_value(index));
        }
        Value::Object(object)
    }
}

//! The baked UCA root (rhoella#398): the zero-copy form of
//! collation/root.json. rhoella-cldr's tools/uca_root_bin.rb writes the
//! binary; every integer is little-endian:
//!
//! ```text
//! "RHCB" | u8 version=1 | u8[3] reserved
//! u32 uca_len | uca bytes | pad to 4
//! u32 single_count | u32 single_keys[] | u32 single_starts[count+1]
//! u32 multi_count | u32 multi_cps_total | u32 multi_key_cps[]
//!     | u32 multi_key_starts[count+1] | u32 multi_starts[count+1]
//! u32 element_count | u32 elements[4*count]        (p, s, t, v)
//! u32 ccc_count | u32 ccc_keys[] | u8 ccc_values[] | pad to 4
//! u32 assigned_count | u32 assigned[2*count]       (lo, hi)
//! ```
//!
//! The sealed artifact is mmap'd and served by reference: the sorted key
//! tables are binary-searched over the mapped bytes and element slices
//! are read in place (no parse, no copy — the JSON path stays the
//! fallback wherever the baked form is absent: in-memory text packages,
//! the wasm leg, older packages).
use crate::collation::Element;
use std::path::Path;

pub(crate) const MAGIC: &[u8; 4] = b"RHCB";
pub(crate) const VERSION: u8 = 1;

/// One baked UCA root held as its mmap. The header fields are byte
/// offsets into the mapping, validated at construction.
pub(crate) struct BakedRoot {
    map: memmap2::Mmap,
    uca: (usize, usize),
    single_keys: usize,
    single_count: usize,
    single_starts: usize,
    multi_count: usize,
    multi_key_cps: usize,
    multi_key_starts: usize,
    multi_starts: usize,
    elements: usize,
    element_count: usize,
    ccc_keys: usize,
    ccc_count: usize,
    ccc_values: usize,
    assigned: usize,
    assigned_count: usize,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn u32(&mut self) -> Result<u32, String> {
        let end = self
            .pos
            .checked_add(4)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| "truncated baked UCA root".to_string())?;
        let value = u32::from_le_bytes(self.bytes[self.pos..end].try_into().expect("4 bytes"));
        self.pos = end;
        Ok(value)
    }

    fn skip(&mut self, count: usize) -> Result<(), String> {
        let end = self
            .pos
            .checked_add(count)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| "truncated baked UCA root".to_string())?;
        self.pos = end;
        Ok(())
    }

    fn u32_at(&self, offset: usize) -> u32 {
        u32::from_le_bytes(
            self.bytes[offset..offset + 4]
                .try_into()
                .expect("aligned u32"),
        )
    }
}

impl BakedRoot {
    pub(crate) fn from_file(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::open(path)
            .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
        // SAFETY: the file is a sealed, immutable data artifact; the
        // mapping is read-only and lives inside this BakedRoot.
        let map = unsafe { memmap2::Mmap::map(&file) }
            .map_err(|error| format!("cannot map {}: {error}", path.display()))?;
        Self::from_mmap(map)
    }

    pub(crate) fn from_mmap(map: memmap2::Mmap) -> Result<Self, String> {
        if !cfg!(target_endian = "little") {
            return Err("the baked UCA root is little-endian only on this host".to_string());
        }
        let bytes: &[u8] = &map;
        if bytes.len() < 12 || &bytes[0..4] != MAGIC {
            return Err("not a baked UCA root (bad magic)".to_string());
        }
        if bytes[4] != VERSION {
            return Err(format!("unsupported baked UCA root version {}", bytes[4]));
        }
        let mut c = Cursor { bytes, pos: 8 };
        let uca_len = c.u32()? as usize;
        let uca_pos = c.pos;
        c.skip(uca_len)?;
        let uca = (uca_pos, uca_len);
        c.pos = (c.pos + 3) & !3;

        let single_count = c.u32()? as usize;
        let single_keys = c.pos;
        c.skip(single_count * 4)?;
        let single_starts = c.pos;
        c.skip((single_count + 1) * 4)?;

        let multi_count = c.u32()? as usize;
        let multi_cps_total = c.u32()? as usize;
        let multi_key_cps = c.pos;
        c.skip(multi_cps_total * 4)?;
        let multi_key_starts = c.pos;
        c.skip((multi_count + 1) * 4)?;
        let multi_starts = c.pos;
        c.skip((multi_count + 1) * 4)?;

        let element_count = c.u32()? as usize;
        let elements = c.pos;
        if elements % 4 != 0 {
            return Err("misaligned element table".to_string());
        }
        c.skip(element_count * 16)?;

        let ccc_count = c.u32()? as usize;
        let ccc_keys = c.pos;
        c.skip(ccc_count * 4)?;
        let ccc_values = c.pos;
        c.skip(ccc_count)?;
        c.pos = (c.pos + 3) & !3;

        let assigned_count = c.u32()? as usize;
        let assigned = c.pos;
        c.skip(assigned_count * 8)?;

        Ok(BakedRoot {
            map,
            uca,
            single_keys,
            single_count,
            single_starts,
            multi_count,
            multi_key_cps,
            multi_key_starts,
            multi_starts,
            elements,
            element_count,
            ccc_keys,
            ccc_count,
            ccc_values,
            assigned,
            assigned_count,
        })
    }

    /// The sealed bytes (for the sha256 seal check).
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.map
    }

    pub(crate) fn uca_version(&self) -> &str {
        std::str::from_utf8(&self.map[self.uca.0..self.uca.0 + self.uca.1])
            .expect("baked uca_version is UTF-8")
    }

    fn header_u32(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.map[offset..offset + 4].try_into().expect("u32"))
    }

    fn element_slice(&self, start: usize, len: usize) -> &[Element] {
        debug_assert!(start + len <= self.element_count);
        let base = self.elements + start * 16;
        // SAFETY: the element table is 4-byte aligned inside a
        // page-aligned mapping; Element is #[repr(C)] of four u32 fields
        // (same size and layout as the 16 LE bytes); the writer emits
        // little-endian u32s and from_mmap rejects big-endian hosts;
        // the slice lies within the mapping (bounds checked at parse).
        unsafe { std::slice::from_raw_parts(self.map.as_ptr().add(base) as *const Element, len) }
    }

    /// The weight elements for a single code point, borrowed from the map.
    pub(crate) fn single(&self, cp: u32) -> Option<&[Element]> {
        let mut lo = 0usize;
        let mut hi = self.single_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let key = self.header_u32(self.single_keys + mid * 4);
            if key < cp {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo < self.single_count && self.header_u32(self.single_keys + lo * 4) == cp {
            let start = self.header_u32(self.single_starts + lo * 4) as usize;
            let end = self.header_u32(self.single_starts + (lo + 1) * 4) as usize;
            Some(self.element_slice(start, end - start))
        } else {
            None
        }
    }

    fn multi_key(&self, index: usize) -> &[u32] {
        let start = self.header_u32(self.multi_key_starts + index * 4) as usize;
        let end = self.header_u32(self.multi_key_starts + (index + 1) * 4) as usize;
        let base = self.multi_key_cps + start * 4;
        // SAFETY: the key table is 4-byte aligned inside the mapping (all
        // sections are multiples of 4 from the padded header); the
        // cps lie within the mapping (bounds checked at parse); the
        // writer emits little-endian u32s and from_mmap rejects
        // big-endian hosts.
        unsafe { std::slice::from_raw_parts(self.map.as_ptr().add(base) as *const u32, end - start) }
    }

    /// The weight elements for a contraction key, borrowed from the map.
    pub(crate) fn multi(&self, sequence: &[u32]) -> Option<&[Element]> {
        let mut lo = 0usize;
        let mut hi = self.multi_count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match self.multi_key(mid).cmp(sequence) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(self.multi_elements(mid)),
            }
        }
        None
    }

    /// The weight elements of the `index`-th contraction key.
    pub(crate) fn multi_elements(&self, index: usize) -> &[Element] {
        let start = self.header_u32(self.multi_starts + index * 4) as usize;
        let end = self.header_u32(self.multi_starts + (index + 1) * 4) as usize;
        self.element_slice(start, end - start)
    }

    pub(crate) fn multi_count(&self) -> usize {
        self.multi_count
    }

    /// The `index`-th contraction key sequence (sorted lexicographically).
    pub(crate) fn multi_sequence(&self, index: usize) -> &[u32] {
        self.multi_key(index)
    }

    pub(crate) fn ccc_entries(&self) -> impl Iterator<Item = (u32, u8)> + '_ {
        (0..self.ccc_count).map(|index| {
            (
                self.header_u32(self.ccc_keys + index * 4),
                self.map[self.ccc_values + index],
            )
        })
    }

    pub(crate) fn assigned_ranges(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        (0..self.assigned_count).map(|index| {
            (
                self.header_u32(self.assigned + index * 8),
                self.header_u32(self.assigned + index * 8 + 4),
            )
        })
    }

    /// The `index`-th single code point key.
    pub(crate) fn single_key(&self, index: usize) -> u32 {
        self.header_u32(self.single_keys + index * 4)
    }

    pub(crate) fn single_count(&self) -> usize {
        self.single_count
    }

    /// The weight elements of the `index`-th single code point.
    pub(crate) fn single_elements(&self, index: usize) -> &[Element] {
        let start = self.header_u32(self.single_starts + index * 4) as usize;
        let end = self.header_u32(self.single_starts + (index + 1) * 4) as usize;
        self.element_slice(start, end - start)
    }
}

//! The UTS#10 collation comparator over the sealed root table
//! (rhoella#27 build 1). The algorithm follows the UCA CollationTest's
//! (normative) ordering semantics:
//!
//! - per-codepoint canonical decomposition (NFD's expansion half);
//! - contraction matching, longest candidate first, bounded by the
//!   text end (UTS#10 S2.1.2 + D33/D34): the starter matches exactly;
//!   a tail with nonzero ccc is sought through the text, skipping
//!   non-matching marks whose ccc is nonzero and differs from the
//!   tail's ccc; a ccc-0 tail (e.g. U+00B7 in the l· contraction)
//!   matches CONTIGUOUSLY only; ccc-0 code points are never skipped;
//! - skipped marks' elements follow the contraction's elements, in
//!   input order;
//! - on a failed head match the reorderable range (the run, plus a
//!   mark head) is canonically reordered ONCE and re-walked with
//!   contraction attempts at each mark; unmatched marks weigh
//!   individually, so same-ccc permutations compare equal as
//!   canonical equivalence requires;
//! - UCA implicit weights (one-stage for the unified-ideograph ranges,
//!   two-stage default otherwise) for uncovered codepoints.

use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::mem::MaybeUninit;

use crate::{FxHashMap, FxHashSet};

#[derive(Clone, Copy, Deserialize)]
#[repr(C)]
pub struct Element {
    pub p: u32,
    pub s: u32,
    pub t: u32,
    pub v: u32,
}

/// How many code points / elements the compare scratch buffers hold
/// inline before spilling to the heap: words and short phrases (the
/// typical `collation_compare` input) never allocate.
const COMPARE_INLINE_CPS: usize = 64;
const COMPARE_INLINE_ELEMENTS: usize = 96;

/// A stack-first codepoint buffer (the compare path's decomposition
/// scratch, rhoella-rs#163). The inline array stays uninitialized
/// (`MaybeUninit`): only the first `len` slots are ever read, so a
/// compare no longer zeroes 256 bytes up front (rhoella-rs#175).
struct CpsScratch {
    inline: [MaybeUninit<u32>; COMPARE_INLINE_CPS],
    len: usize,
    heap: Option<Vec<u32>>,
}

impl CpsScratch {
    #[inline]
    fn new() -> Self {
        CpsScratch {
            inline: [MaybeUninit::uninit(); COMPARE_INLINE_CPS],
            len: 0,
            heap: None,
        }
    }

    #[inline]
    fn push(&mut self, cp: u32) {
        match &mut self.heap {
            Some(heap) => heap.push(cp),
            None => {
                if self.len < COMPARE_INLINE_CPS {
                    self.inline[self.len].write(cp);
                    self.len += 1;
                } else {
                    let mut heap = Vec::with_capacity(COMPARE_INLINE_CPS * 2);
                    // SAFETY: the first `len` slots were written by `push`.
                    heap.extend(
                        self.inline[..self.len]
                            .iter()
                            .map(|slot| unsafe { slot.assume_init() }),
                    );
                    heap.push(cp);
                    self.heap = Some(heap);
                }
            }
        }
    }

    fn as_mut_slice(&mut self) -> &mut [u32] {
        match &mut self.heap {
            Some(heap) => heap.as_mut_slice(),
            None => {
                // SAFETY: `inline[..len]` was written by `push`;
                // `self` is borrowed exclusively, and `MaybeUninit<u32>`
                // has the layout of `u32`.
                unsafe {
                    std::slice::from_raw_parts_mut(
                        self.inline.as_mut_ptr() as *mut u32,
                        self.len,
                    )
                }
            }
        }
    }
}

/// A stack-first element buffer (the compare path's element streams),
/// with the same uninitialized inline array as `CpsScratch`
/// (rhoella-rs#175: no 1,536-byte zeroing per stream).
struct ElsScratch {
    inline: [MaybeUninit<Element>; COMPARE_INLINE_ELEMENTS],
    len: usize,
    heap: Option<Vec<Element>>,
}

impl ElsScratch {
    #[inline]
    fn new() -> Self {
        ElsScratch {
            inline: [MaybeUninit::uninit(); COMPARE_INLINE_ELEMENTS],
            len: 0,
            heap: None,
        }
    }

    #[inline]
    fn push(&mut self, el: Element) {
        match &mut self.heap {
            Some(heap) => heap.push(el),
            None => {
                if self.len < COMPARE_INLINE_ELEMENTS {
                    self.inline[self.len].write(el);
                    self.len += 1;
                } else {
                    let mut heap = Vec::with_capacity(COMPARE_INLINE_ELEMENTS * 2);
                    // SAFETY: the first `len` slots were written by `push`.
                    heap.extend(
                        self.inline[..self.len]
                            .iter()
                            .map(|slot| unsafe { slot.assume_init() }),
                    );
                    heap.push(el);
                    self.heap = Some(heap);
                }
            }
        }
    }

    fn as_slice(&self) -> &[Element] {
        match &self.heap {
            Some(heap) => heap.as_slice(),
            None => {
                // SAFETY: `inline[..len]` was written by `push`;
                // `MaybeUninit<Element>` has the layout of `Element`.
                unsafe {
                    std::slice::from_raw_parts(
                        self.inline.as_ptr() as *const Element,
                        self.len,
                    )
                }
            }
        }
    }
}

/// Where a collation element stream is written: a heap `Vec` (the
/// public `elements` / sort-key paths) or the compare path's stack
/// scratch.
trait ElSink {
    fn extend_els(&mut self, els: &[Element]);
}

impl ElSink for Vec<Element> {
    #[inline]
    fn extend_els(&mut self, els: &[Element]) {
        self.extend_from_slice(els);
    }
}

impl ElSink for ElsScratch {
    #[inline]
    fn extend_els(&mut self, els: &[Element]) {
        for el in els {
            self.push(*el);
        }
    }
}

/// The root weight tables: the JSON source read into owned maps, or the
/// baked binary (collation/root.bin, rhoella#398) served by reference
/// from its mmap.
enum RootWeights {
    Owned {
        weights: FxHashMap<String, Vec<Element>>,
        single: FxHashMap<u32, Vec<Element>>,
    },
    #[cfg(not(target_arch = "wasm32"))]
    Baked(std::sync::Arc<crate::baked::BakedRoot>),
}

impl RootWeights {
    fn single(&self, cp: u32) -> Option<&[Element]> {
        match self {
            RootWeights::Owned { single, .. } => single.get(&cp).map(Vec::as_slice),
            #[cfg(not(target_arch = "wasm32"))]
            RootWeights::Baked(baked) => baked.single(cp),
        }
    }

    /// The weights for a hex key spelling ("6c b7" / "41"): the map
    /// lookup on the JSON path, the sorted tables on the baked path.
    fn weight_key(&self, key: &str) -> Option<&[Element]> {
        match self {
            RootWeights::Owned { weights, .. } => weights.get(key).map(Vec::as_slice),
            #[cfg(not(target_arch = "wasm32"))]
            RootWeights::Baked(baked) => {
                let cps: Vec<u32> = key
                    .split(' ')
                    .map(|h| u32::from_str_radix(h, 16).ok())
                    .collect::<Option<Vec<u32>>>()?;
                if cps.len() == 1 {
                    baked.single(cps[0])
                } else {
                    baked.multi(&cps)
                }
            }
        }
    }
}

/// The hex key spelling of a code point sequence ("6c b7") — the keys
/// of the JSON weights map.
fn hex_key(cps: &[u32]) -> String {
    cps.iter()
        .map(|cp| format!("{cp:x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Deserialize)]
pub struct RootData {
    #[serde(default)]
    pub uca_version: String,
    #[serde(default)]
    pub cldr_release: String,
    weights: FxHashMap<String, Vec<Element>>,
    #[serde(default)]
    combining_classes: HashMap<String, u8>,
    #[serde(default)]
    assigned_ranges: Vec<(u32, u32)>,
}

/// UTS#10 Table 16 implicit weights (two collation elements
/// [.AAAA.0020.0002][.BBBB.0000.0000]) for codepoints the table does
/// not carry. Rows apply to ASSIGNED code points only (the generator
/// sends unassigned cps — e.g. U+3400, noncharacters — to the
/// Unassigned row). The Tangut row spans the whole Tangut script
/// (17000-18AFF + the Supplement) per the file's own ordering.
/// the Table-16 "Core Han" row covers ONLY the CJK_Unified_Ideographs
/// (4E00-9FFF) and CJK_Compatibility_Ideographs (F900-FAFF) blocks;
/// ext-A (3400-4DB5) is "All other Han" (the file's own FA29/3400
/// ordering proves it)
const HAN_CORE_RANGES: [(u32, u32); 2] = [(0x4E00, 0x9FFF), (0xF900, 0xFAFF)];
const HAN_OTHER_RANGES: [(u32, u32); 4] = [
    (0x3400, 0x4DBF),
    (0x20000, 0x2FA1F),
    (0x30000, 0x3134F),
    (0x31350, 0x323AF),
];

fn implicit_primaries(cp: u32, assigned: bool) -> (u32, u32) {
    let in_ranges = |ranges: &[(u32, u32)]| ranges.iter().any(|&(lo, hi)| cp >= lo && cp <= hi);
    let unassigned = (0xFBC0 + (cp >> 15), (cp & 0x7FFF) | 0x8000);
    if !assigned {
        unassigned
    } else if (0x17000..=0x18AFF).contains(&cp) || (0x18D00..=0x18D0F).contains(&cp) {
        (0xFB00, (cp - 0x17000) | 0x8000) // Tangut (whole script)
    } else if (0x18B00..=0x18CFF).contains(&cp) {
        (0xFB03, (cp - 0x18B00) | 0x8000) // Khitan Small Script
    } else if (0x1B170..=0x1B2FF).contains(&cp) {
        (0xFB02, (cp - 0x1B170) | 0x8000) // Nushu
    } else if (0x18E00..=0x18F8F).contains(&cp) {
        (0xFB04, (cp - 0x18E00) | 0x8000) // Jurchen
    } else if in_ranges(&HAN_CORE_RANGES) {
        (0xFB40 + (cp >> 15), (cp & 0x7FFF) | 0x8000) // core Han
    } else if in_ranges(&HAN_OTHER_RANGES) {
        (0xFB80 + (cp >> 15), (cp & 0x7FFF) | 0x8000) // other Han
    } else {
        unassigned
    }
}

fn implicit_weights(cp: u32, assigned: bool) -> Vec<Element> {
    let (aaaa, bbbb) = implicit_primaries(cp, assigned);
    vec![
        Element {
            p: aaaa,
            s: 0x0020,
            t: 0x0002,
            v: 0,
        },
        Element {
            p: bbbb,
            s: 0x0000,
            t: 0x0000,
            v: 0,
        },
    ]
}

struct Match<'a> {
    key: &'a str,
    pos: usize,
    skipped: Vec<u32>,
}

/// The sealed per-locale tailoring payload (rhoella#38): compiled CLDR
/// rules over the root table — 7-field weight deltas
/// [p, ps, s, ss, t, ts, v], prefix contextual rules, the script
/// permutation, backwards secondary, caseFirst, alternate shifted, and
/// suppressed contractions.
#[derive(Deserialize, Default, Clone)]
pub struct TailoringData {
    #[serde(default)]
    pub weights: HashMap<String, Vec<Vec<u32>>>,
    #[serde(default)]
    pub prefixes: HashMap<String, HashMap<String, Vec<Vec<u32>>>>,
    #[serde(default)]
    pub reorder_map: Vec<Vec<i64>>,
    #[serde(default)]
    pub backwards_secondary: bool,
    #[serde(default)]
    pub case_first: Option<String>,
    #[serde(default)]
    pub alternate: Option<String>,
    #[serde(default)]
    pub suppress_contractions: Vec<String>,
}

#[derive(Clone, Copy)]
struct Seven(pub [u32; 7]);

struct Tailoring {
    /// The tailoring's own single-code-point weight deltas (keyed by cp);
    /// every other cp resolves through the root at emit time.
    singles: FxHashMap<u32, Vec<Seven>>,
    /// The tailoring's own contraction weight deltas (keyed by hex
    /// spelling); every other key resolves through the root.
    multi: FxHashMap<String, Vec<Seven>>,
    prefixes: FxHashMap<u32, Vec<(Vec<u32>, Vec<(Vec<u32>, Vec<Seven>)>)>>,
    reorder_map: Vec<(u32, u32, i64)>,
    backwards_secondary: bool,
    case_first_upper: bool,
    alternate_shifted: bool,
    suppress: FxHashSet<u32>,
    sequences: FxHashMap<u32, Vec<(Vec<u32>, String)>>,
}

/// The precomposed-Latin fast range (rhoella-rs#175): Latin-1
/// Supplement, Latin Extended-A and Latin Extended-B.
const LATIN_FAST_LO: u32 = 0x80;
const LATIN_FAST_HI: u32 = 0x250;

pub struct Collation {
    uca_version: String,
    root: RootWeights,
    sequences: FxHashMap<u32, Vec<(Vec<u32>, String)>>,
    ccc_table: FxHashMap<u32, u8>,
    assigned_ranges: Vec<(u32, u32)>,
    tailoring: Option<Tailoring>,
    /// Direct root-weight lookup for ASCII (U+0000..U+0080) built once
    /// at assemble: offsets into `direct_els` — ASCII text skips the
    /// per-code-point root lookup (binary search on the baked table /
    /// hash on the owned one), rhoella-rs#163.
    direct_off: [u32; 129],
    direct_els: Vec<Element>,
    /// ASCII code points that start a root contraction (bitmap): a
    /// clear bit skips the `sequences` hash lookup.
    ascii_sequences: u128,
    /// Direct root-weight lookup for the context-free precomposed Latin
    /// range (U+0080..U+0250), built once at assemble (rhoella-rs#175):
    /// offsets into `latin_els`, `LATIN_FAST_HI - LATIN_FAST_LO + 1`
    /// entries. A code point occupies a non-empty span exactly when its
    /// element stream is context-free — its canonical decomposition (if
    /// any) is a starter plus marks and no component (or the code point
    /// itself when it does not decompose) is a contraction head or tail.
    /// An empty span marks a code point outside the fast table.
    latin_off: Vec<u32>,
    latin_els: Vec<Element>,
}

impl Collation {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        Ok(Collation::from_root(serde_json::from_str(text)?))
    }

    pub fn from_root(root: RootData) -> Self {
        Collation::with_tailoring(root, None)
    }

    /// Whether the root table is the baked mmap'd form
    /// (collation/root.bin, rhoella#398) rather than the JSON-parsed maps.
    pub fn is_baked(&self) -> bool {
        match &self.root {
            RootWeights::Owned { .. } => false,
            #[cfg(not(target_arch = "wasm32"))]
            RootWeights::Baked(_) => true,
        }
    }

    /// The shared baked root table, when this comparator serves one: a
    /// tailored comparator builds on the root comparator's mmap instead
    /// of mapping and hashing the file again (rhoella-rs#111).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn baked_root(&self) -> Option<std::sync::Arc<crate::baked::BakedRoot>> {
        match &self.root {
            RootWeights::Baked(baked) => Some(baked.clone()),
            RootWeights::Owned { .. } => None,
        }
    }

    /// The comparator for a locale: the root table plus the locale's
    /// baked tailoring (rhoella#38). `None` tailoring = the root
    /// comparator (byte-identical keys with the pre-tailoring engine).
    pub fn with_tailoring(root: RootData, tailoring: Option<TailoringData>) -> Self {
        let mut single: FxHashMap<u32, Vec<Element>> = FxHashMap::default();
        let mut candidates: Vec<(Vec<u32>, String)> = Vec::new();
        for (key, els) in &root.weights {
            let seq: Vec<u32> = key
                .split(' ')
                .map(|h| u32::from_str_radix(h, 16).expect("baked hex key"))
                .collect();
            if seq.len() == 1 {
                single.insert(seq[0], els.clone());
            } else {
                candidates.push((seq, key.clone()));
            }
        }
        let ccc_table = root
            .combining_classes
            .iter()
            .filter_map(|(k, &v)| u32::from_str_radix(k, 16).ok().map(|cp| (cp, v)))
            .collect();
        let weights = RootWeights::Owned {
            weights: root.weights,
            single,
        };
        Collation::assemble(
            weights,
            root.uca_version,
            candidates,
            ccc_table,
            root.assigned_ranges,
            tailoring,
        )
    }

    /// The comparator over the baked root (collation/root.bin): every
    /// weight lookup reads the mmap'd tables by reference. The root
    /// comparator's mapping is shared (an `Arc`), so a tailored
    /// comparator built on it maps and hashes nothing again.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_baked(
        baked: std::sync::Arc<crate::baked::BakedRoot>,
        tailoring: Option<TailoringData>,
    ) -> Self {
        let mut candidates: Vec<(Vec<u32>, String)> = Vec::with_capacity(baked.multi_count());
        for index in 0..baked.multi_count() {
            let seq = baked.multi_sequence(index);
            candidates.push((seq.to_vec(), hex_key(seq)));
        }
        let ccc_table: FxHashMap<u32, u8> = baked.ccc_entries().collect();
        let assigned_ranges: Vec<(u32, u32)> = baked.assigned_ranges().collect();
        let uca_version = baked.uca_version().to_string();
        Collation::assemble(
            RootWeights::Baked(baked),
            uca_version,
            candidates,
            ccc_table,
            assigned_ranges,
            tailoring,
        )
    }

    fn assemble(
        root: RootWeights,
        uca_version: String,
        candidates: Vec<(Vec<u32>, String)>,
        ccc_table: FxHashMap<u32, u8>,
        assigned_ranges: Vec<(u32, u32)>,
        tailoring: Option<TailoringData>,
    ) -> Self {
        let tailoring = tailoring.map(|t| build_tailoring(&t, &candidates));
        let suppress = tailoring.as_ref().map(|t| t.suppress.clone());
        let mut sequences: FxHashMap<u32, Vec<(Vec<u32>, String)>> = FxHashMap::default();
        for (seq, key) in candidates {
            if let Some(s) = &suppress {
                if seq.iter().any(|cp| s.contains(cp)) {
                    continue;
                }
            }
            sequences.entry(seq[0]).or_default().push((seq, key));
        }
        for bucket in sequences.values_mut() {
            // longest first: the greedy match scans only its bucket
            bucket.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        }
        debug_assert!(
            ccc_table.keys().all(|&cp| cp >= 0x0300),
            "combining classes start at U+0300 (fast path in ccc())"
        );
        const ASCII_CPS: usize = 128;
        let mut direct_off = [0u32; ASCII_CPS + 1];
        let mut direct_els: Vec<Element> = Vec::new();
        for cp in 0..ASCII_CPS as u32 {
            direct_off[cp as usize] = direct_els.len() as u32;
            if let Some(entry) = root.single(cp) {
                direct_els.extend_from_slice(entry);
            }
        }
        direct_off[ASCII_CPS] = direct_els.len() as u32;
        let mut ascii_sequences: u128 = 0;
        for &cp in sequences.keys() {
            if cp < ASCII_CPS as u32 {
                ascii_sequences |= 1u128 << cp;
            }
        }
        let mut table = Collation {
            uca_version,
            root,
            sequences,
            ccc_table,
            assigned_ranges,
            tailoring,
            direct_off,
            direct_els,
            ascii_sequences,
            latin_off: Vec::new(),
            latin_els: Vec::new(),
        };
        table.build_latin_fast();
        table
    }

    /// Builds the context-free precomposed-Latin table (rhoella-rs#175):
    /// for each code point in `LATIN_FAST_LO..LATIN_FAST_HI` whose
    /// element stream cannot depend on surrounding text, the elements
    /// the general path would emit (`emit_own` over the canonically
    /// ordered decomposition components — identical to
    /// `elements(&[cp])`). A code point is context-free when it does not
    /// decompose and is neither a contraction head nor tail, or its
    /// canonical decomposition is a starter plus marks (no second
    /// starter) and no component is a contraction head or tail: then
    /// nearby text can start no contraction that reaches it and no
    /// combining mark can join its mark run.
    fn build_latin_fast(&mut self) {
        let mut tail_cps: FxHashSet<u32> = FxHashSet::default();
        for bucket in self.sequences.values() {
            for (seq, _) in bucket {
                for &cp in &seq[1..] {
                    tail_cps.insert(cp);
                }
            }
        }
        let count = (LATIN_FAST_HI - LATIN_FAST_LO) as usize;
        let mut off = vec![0u32; count + 1];
        let mut els: Vec<Element> = Vec::new();
        let clean = |cp: u32, table: &Collation| -> bool {
            table.sequence_bucket(cp).is_none() && !tail_cps.contains(&cp)
        };
        for cp in LATIN_FAST_LO..LATIN_FAST_HI {
            let index = (cp - LATIN_FAST_LO) as usize;
            off[index] = els.len() as u32;
            // The NFD table starts at U+00C0: below it nothing decomposes.
            let expansion = if cp < 0xC0 {
                None
            } else {
                crate::nfd::decomposition(cp)
            };
            match expansion {
                None => {
                    if clean(cp, self) {
                        self.emit_own(&mut els, cp);
                    }
                }
                Some(components) if !components.is_empty() => {
                    let base = components[0];
                    let marks_ok = components[1..].iter().all(|&c| self.ccc(c) != 0);
                    if self.ccc(base) == 0
                        && marks_ok
                        && clean(base, self)
                        && components[1..].iter().all(|&c| clean(c, self))
                    {
                        self.emit_own(&mut els, base);
                        let mut marks: Vec<u32> = components[1..].to_vec();
                        marks.sort_by_key(|&c| self.ccc(c));
                        for mark in marks {
                            self.emit_own(&mut els, mark);
                        }
                    }
                }
                Some(_) => {}
            }
        }
        off[count] = els.len() as u32;
        self.latin_off = off;
        self.latin_els = els;
    }

    /// The root weight elements for one code point: the direct ASCII
    /// table first, the root table (baked binary search or owned hash)
    /// otherwise.
    #[inline]
    fn single_elements(&self, cp: u32) -> Option<&[Element]> {
        if cp < 128 {
            let off = self.direct_off[cp as usize] as usize;
            let end = self.direct_off[cp as usize + 1] as usize;
            if off == end {
                return None;
            }
            return Some(&self.direct_els[off..end]);
        }
        self.root.single(cp)
    }

    /// The root contraction bucket for a starter code point (None for
    /// an ASCII starter without one, without hashing).
    #[inline]
    fn sequence_bucket(&self, cp: u32) -> Option<&Vec<(Vec<u32>, String)>> {
        if cp < 128 && (self.ascii_sequences & (1u128 << cp)) == 0 {
            return None;
        }
        self.sequences.get(&cp)
    }

    /// The element stream of a string whose every code point has a
    /// context-free direct table entry (ASCII outside the contraction
    /// heads, plus the precomposed-Latin fast table): no decomposition
    /// scratch, no reordering walk, no contraction scans (rhoella-rs#175).
    /// Returns false — leaving the scratch partially written — as soon
    /// as a code point lies outside the fast tables; the caller then
    /// runs the general path.
    fn emit_fast_str(&self, text: &str, els: &mut ElsScratch) -> bool {
        for ch in text.chars() {
            let cp = ch as u32;
            let slice: &[Element] = if cp < 128 {
                if self.ascii_sequences & (1u128 << cp) != 0 {
                    return false;
                }
                let index = cp as usize;
                let (start, end) = (
                    self.direct_off[index] as usize,
                    self.direct_off[index + 1] as usize,
                );
                if start == end {
                    return false;
                }
                &self.direct_els[start..end]
            } else if (LATIN_FAST_LO..LATIN_FAST_HI).contains(&cp) {
                let index = (cp - LATIN_FAST_LO) as usize;
                let (start, end) = (
                    self.latin_off[index] as usize,
                    self.latin_off[index + 1] as usize,
                );
                if start == end {
                    return false;
                }
                &self.latin_els[start..end]
            } else {
                return false;
            };
            els.extend_els(slice);
        }
        true
    }

    pub fn uca_version(&self) -> &str {
        &self.uca_version
    }

    #[inline]
    fn ccc(&self, cp: u32) -> u32 {
        // Combining classes start at U+0300 (every ASCII/Latin starter
        // takes the fast path; the table build asserts no entry below).
        if cp < 0x0300 {
            return 0;
        }
        self.ccc_table.get(&cp).copied().unwrap_or(0) as u32
    }

    /// The full canonical decomposition of a codepoint array into one
    /// work buffer (rhoella-rs#143: one allocation, not one per
    /// codepoint; a codepoint without a decomposition — surrogates
    /// included — passes through unchanged).
    fn decomposed(input: &[u32]) -> Vec<u32> {
        let mut cps: Vec<u32> = Vec::with_capacity(input.len() + 4);
        for &cp in input {
            crate::nfd::decompose_into(cp, &mut cps);
        }
        cps
    }

    fn decomposed_str(input: &str) -> Vec<u32> {
        let mut cps: Vec<u32> = Vec::with_capacity(input.len() + 4);
        for ch in input.chars() {
            crate::nfd::decompose_into(ch as u32, &mut cps);
        }
        cps
    }

    fn decompose_str_into(input: &str, out: &mut CpsScratch) {
        for ch in input.chars() {
            let cp = ch as u32;
            // No canonical decomposition exists below U+00C0 (the
            // table's first key — pinned in `nfd::tests`): ASCII and
            // C1 pass through with no table search.
            if cp < 0xC0 {
                out.push(cp);
                continue;
            }
            if (0xAC00..=0xD7A3).contains(&cp) {
                let index = cp - 0xAC00;
                out.push(0x1100 + index / 588);
                out.push(0x1161 + (index % 588) / 28);
                let trailing = index % 28;
                if trailing > 0 {
                    out.push(0x11A7 + trailing);
                }
            } else if let Some(expansion) = crate::nfd::decomposition(cp) {
                for &c in expansion {
                    out.push(c);
                }
            } else {
                out.push(cp);
            }
        }
    }

    fn emit_own<S: ElSink>(&self, els: &mut S, cp: u32) {
        match self.single_elements(cp) {
            Some(entry) => els.extend_els(entry),
            None => {
                let assigned = self.assigned(cp);
                els.extend_els(&implicit_weights(cp, assigned));
            }
        }
    }

    /// the UCD assignment check over the baked sorted range list
    fn assigned(&self, cp: u32) -> bool {
        match self.assigned_ranges.binary_search_by(|&(lo, hi)| {
            if hi < cp {
                std::cmp::Ordering::Less
            } else if lo > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            Ok(_) => true,
            Err(0) => false,
            Err(idx) => {
                let (lo, hi) = self.assigned_ranges[idx - 1];
                lo <= cp && cp <= hi
            }
        }
    }

    fn emit_matched<S: ElSink>(&self, els: &mut S, matched: &Match) {
        if let Some(entry) = self.root.weight_key(matched.key) {
            els.extend_els(entry);
        }
        for c in &matched.skipped {
            self.emit_own(els, *c);
        }
    }

    /// One contraction-candidate match attempt over cps[i..bound]
    /// (UTS#10 S2.1.2 + D33/D34): the starter must match exactly; each
    /// following tail must be a non-starter (ccc != 0) to be sought
    /// discontiguously — a ccc-0 tail (e.g. U+00B7 in the l·
    /// contraction) matches CONTIGUOUSLY only. While seeking a tail, a
    /// non-matching intervening mark is skipped iff its ccc is nonzero
    /// AND differs from the sought tail's ccc (a same-ccc mark blocks,
    /// as does any ccc-0 code point). Skipped marks' elements follow
    /// the contraction's elements, in input order.
    fn match_contraction<'a>(
        &self,
        seq: &[u32],
        key: &'a str,
        cps: &[u32],
        i: usize,
        bound: usize,
    ) -> Option<Match<'a>> {
        let mut pos = i + 1;
        let mut skipped: Vec<u32> = Vec::new();
        for &expected in &seq[1..] {
            let seek_ccc = self.ccc(expected);
            let seek = seek_ccc != 0;
            let mut found = false;
            while pos < bound {
                let c = cps[pos];
                if c == expected {
                    found = true;
                    pos += 1;
                    break;
                } else if seek && {
                    let ccc2 = self.ccc(c);
                    ccc2 != 0 && ccc2 != seek_ccc
                } {
                    skipped.push(c);
                    pos += 1;
                } else {
                    break;
                }
            }
            if !found {
                return None;
            }
        }
        Some(Match { key, pos, skipped })
    }

    /// The collation elements for one codepoint array.
    pub fn elements(&self, input: &[u32]) -> Vec<Element> {
        self.elements_decomposed(Self::decomposed(input))
    }

    fn elements_decomposed(&self, mut cps: Vec<u32>) -> Vec<Element> {
        let mut els: Vec<Element> = Vec::with_capacity(cps.len());
        self.elements_from_cps(&mut cps, &mut els);
        els
    }

    /// The element stream for a canonical-ordered code point slice
    /// written into any sink (the compare path's stack scratch or a
    /// heap Vec), rhoella-rs#163: the slice is reordered in place
    /// (canonical ordering inside combining clusters) before matching.
    fn elements_from_cps<S: ElSink>(&self, cps: &mut [u32], els: &mut S) {
        let mut i = 0usize;
        while i < cps.len() {
            // the combining cluster: the head (a ccc-0 starter, or a
            // mark at the segment start) plus its following mark run
            // (nonzero ccc); any ccc-0 code point ends the run. The
            // reorderable range (the run, plus a mark head) is
            // canonically reordered BEFORE matching — canonical
            // equivalence demands permuted clusters weigh identically.
            let mut j = i + 1;
            while j < cps.len() && self.ccc(cps[j]) != 0 {
                j += 1;
            }
            let head_is_mark = self.ccc(cps[i]) != 0;
            let lo = if head_is_mark { i } else { i + 1 };
            if j > lo {
                cps[lo..j].sort_by_key(|&cp| self.ccc(cp)); // stable
            }

            let mut matched: Option<Match<'_>> = None;
            for (seq, key) in self
                .sequence_bucket(cps[i])
                .map(|b| b.as_slice())
                .unwrap_or(&[])
            {
                if let Some(consumed) = self.match_contraction(seq, key, cps, i, cps.len()) {
                    matched = Some(consumed);
                    break;
                }
            }
            match matched {
                Some(consumed) => {
                    self.emit_matched(els, &consumed);
                    i = consumed.pos;
                }
                None => {
                    // a mark head participates in the reorder-rewalk
                    // below — it is NOT emitted here
                    if !head_is_mark {
                        self.emit_own(els, cps[i]);
                    }
                    // failed head: re-walk the run with contraction
                    // attempts at each mark
                    let mut rewalk_end = j;
                    if j > lo {
                        let mut m = lo;
                        while m < j {
                            let mut consumed: Option<Match<'_>> = None;
                            for (seq, key) in self
                                .sequence_bucket(cps[m])
                                .map(|b| b.as_slice())
                                .unwrap_or(&[])
                            {
                                if let Some(c) = self.match_contraction(seq, key, cps, m, cps.len()) {
                                    consumed = Some(c);
                                    break;
                                }
                            }
                            match consumed {
                                Some(c) => {
                                    self.emit_matched(els, &c);
                                    if c.pos > rewalk_end {
                                        rewalk_end = c.pos;
                                    }
                                    m = c.pos;
                                }
                                None => {
                                    self.emit_own(els, cps[m]);
                                    m += 1;
                                }
                            }
                        }
                    }
                    i = rewalk_end;
                }
            }
        }
    }

    /// The UCA sort key: primaries | separator | secondaries |
    /// separator | tertiaries | variable tiebreak — byte-identical to
    /// the Ruby reference harness's encoding.
    /// The UCA sort key bytes for one string: the tailored fixed-width
    /// encoding when a tailoring is loaded, the legacy variable-length
    /// encoding otherwise (root keys stay byte-identical).
    pub fn sort_key(&self, cps: &[u32]) -> Vec<u8> {
        if self.tailoring.is_some() {
            return self.sort_key_tailored(cps);
        }
        let els = self.elements(cps);
        let mut key: Vec<u8> = Vec::with_capacity(els.len() * 3 + 8);
        for level in 0..3usize {
            for el in &els {
                let w = match level {
                    0 => el.p,
                    1 => el.s,
                    _ => el.t,
                };
                if w == 0 {
                    continue;
                }
                if w > 0xFFFF {
                    let lead = (0xE000u32 + ((w - 0x10000) >> 8)) as u16;
                    key.extend_from_slice(&lead.to_be_bytes());
                    key.extend_from_slice(&0xFFu16.to_be_bytes());
                    key.extend_from_slice(&(((w & 0xFF) + 1) as u16).to_be_bytes());
                } else if w > 0xFF {
                    if w > 0xFF00 {
                        // the shifted form wraps at 0xFF+1 — escape the
                        // top primaries through a 3-byte form (orders
                        // above every 2-byte form, monotone)
                        key.push(0xFF);
                        key.push(0xFF);
                        key.push((w & 0xFF) as u8);
                    } else {
                        key.push(((w >> 8) as u8).wrapping_add(1));
                        key.push((w & 0xFF) as u8);
                    }
                } else {
                    key.push(1);
                    key.push(w as u8);
                }
            }
            key.push(1);
        }
        let v: u32 = els.iter().map(|e| e.v).sum();
        key.push(v as u8);
        key
    }

    /// The UCA comparison runs on the ELEMENT STREAMS, level by level —
    /// the byte encoding above cannot represent DUCET primaries
    /// >= 0xFF00 (the shifted form wraps at 0xFF+1), so keys serve the
    /// API only; pairwise order always goes through the elements.
    pub fn compare(&self, a: &[u32], b: &[u32]) -> Ordering {
        if self.tailoring.is_some() {
            let ea = self.elements_seven_decomposed(Self::decomposed(a));
            let eb = self.elements_seven_decomposed(Self::decomposed(b));
            return self.compare_streams(&ea, &eb);
        }
        let ea = self.elements_decomposed(Self::decomposed(a));
        let eb = self.elements_decomposed(Self::decomposed(b));
        self.compare_elements(&ea, &eb)
    }

    /// The string-level comparison (rhoella-rs#143): each text is
    /// decomposed straight into its work buffer — no intermediate
    /// code point vector per input.
    pub fn compare_str(&self, a: &str, b: &str) -> Ordering {
        if self.tailoring.is_some() {
            let ea = self.elements_seven_decomposed(Self::decomposed_str(a));
            let eb = self.elements_seven_decomposed(Self::decomposed_str(b));
            return self.compare_streams(&ea, &eb);
        }
        // Root comparison on stack buffers (rhoella-rs#163): words and
        // short phrases decompose, reorder and emit their elements
        // without touching the heap. Texts whose code points all carry
        // context-free direct table entries (ASCII and precomposed
        // Latin) emit straight from the tables (rhoella-rs#175).
        let mut fast_a = ElsScratch::new();
        let mut fast_b = ElsScratch::new();
        if self.emit_fast_str(a, &mut fast_a) && self.emit_fast_str(b, &mut fast_b) {
            return self.compare_elements(fast_a.as_slice(), fast_b.as_slice());
        }
        let mut cps_a = CpsScratch::new();
        Self::decompose_str_into(a, &mut cps_a);
        let mut cps_b = CpsScratch::new();
        Self::decompose_str_into(b, &mut cps_b);
        let mut ea = ElsScratch::new();
        self.elements_from_cps(cps_a.as_mut_slice(), &mut ea);
        let mut eb = ElsScratch::new();
        self.elements_from_cps(cps_b.as_mut_slice(), &mut eb);
        self.compare_elements(ea.as_slice(), eb.as_slice())
    }

    /// The root comparator over two element streams, level by level,
    /// without the per-level weight vectors (rhoella-rs#143): the
    /// non-zero weights compare lexicographically, the variable
    /// tiebreak sum last.
    fn compare_elements(&self, ea: &[Element], eb: &[Element]) -> Ordering {
        for level in 0..3usize {
            let mut ia = ea.iter().filter_map(|el| {
                let w = [el.p, el.s, el.t][level];
                if w != 0 {
                    Some(w)
                } else {
                    None
                }
            });
            let mut ib = eb.iter().filter_map(|el| {
                let w = [el.p, el.s, el.t][level];
                if w != 0 {
                    Some(w)
                } else {
                    None
                }
            });
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => break,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(x), Some(y)) if x != y => return x.cmp(&y),
                    (Some(_), Some(_)) => {}
                }
            }
        }
        ea.iter()
            .map(|el| el.v)
            .sum::<u32>()
            .cmp(&eb.iter().map(|el| el.v).sum::<u32>())
    }
}

// ---------------------------------------------------------------------------
// tailored mode (rhoella#38): 7-field elements [p, ps, s, ss, t, ts, v],
// mirroring the Ruby reference exactly — prefix rules, reorder map,
// backwards secondary, caseFirst case-band ranking, alternate shifted,
// and the fixed-width sort-key encoding.
// ---------------------------------------------------------------------------

fn hex_seq(key: &str) -> Vec<u32> {
    key.split(' ')
        .map(|h| u32::from_str_radix(h, 16).expect("baked hex key"))
        .collect()
}

/// Builds the tailoring's delta tables. The root weights stay where they
/// are (the owned maps or the baked mmap) — only the tailoring's own
/// overrides are kept here, and every other key resolves through the
/// root at emit time (rhoella-rs#111: copying the root into a seven-field
/// map cost ~24 MB per tailored comparator).
fn build_tailoring(data: &TailoringData, root_candidates: &[(Vec<u32>, String)]) -> Tailoring {
    let mut singles: FxHashMap<u32, Vec<Seven>> = FxHashMap::default();
    let mut multi: FxHashMap<String, Vec<Seven>> = FxHashMap::default();
    for (key, els) in &data.weights {
        let seven: Vec<Seven> = els
            .iter()
            .map(|el| Seven([el[0], el[1], el[2], el[3], el[4], el[5], el[6]]))
            .collect();
        if key.contains(' ') {
            multi.insert(key.clone(), seven);
        } else if let Ok(cp) = u32::from_str_radix(key, 16) {
            singles.insert(cp, seven);
        }
    }

    let suppress: FxHashSet<u32> = data
        .suppress_contractions
        .iter()
        .filter_map(|h| u32::from_str_radix(h, 16).ok())
        .collect();

    // Contraction candidates: the root's multi keys (the candidates the
    // Collation already carries) plus the tailoring's own multi deltas,
    // deduplicated by key (a tailoring override of a root contraction).
    let mut sequences: FxHashMap<u32, Vec<(Vec<u32>, String)>> = FxHashMap::default();
    for (seq, key) in root_candidates {
        if seq.iter().any(|cp| suppress.contains(cp)) {
            continue;
        }
        sequences
            .entry(seq[0])
            .or_default()
            .push((seq.clone(), key.clone()));
    }
    for (key, seq) in multi.keys().map(|key| (key, hex_seq(key))) {
        if seq.iter().any(|cp| suppress.contains(cp)) {
            continue;
        }
        let bucket = sequences.entry(seq[0]).or_default();
        if !bucket.iter().any(|(_, existing)| existing == key) {
            bucket.push((seq, key.clone()));
        }
    }
    for bucket in sequences.values_mut() {
        bucket.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
    }

    let mut prefixes: FxHashMap<u32, Vec<(Vec<u32>, Vec<(Vec<u32>, Vec<Seven>)>)>> =
        FxHashMap::default();
    for (target_key, rules) in &data.prefixes {
        let seq = hex_seq(target_key);
        let entries: Vec<(Vec<u32>, Vec<Seven>)> = rules
            .iter()
            .map(|(prefix_key, els)| {
                (
                    hex_seq(prefix_key),
                    els.iter()
                        .map(|el| Seven([el[0], el[1], el[2], el[3], el[4], el[5], el[6]]))
                        .collect(),
                )
            })
            .collect();
        prefixes.entry(seq[0]).or_default().push((seq, entries));
    }

    Tailoring {
        singles,
        multi,
        prefixes,
        reorder_map: data
            .reorder_map
            .iter()
            .filter_map(|r| {
                if r.len() == 3 {
                    Some((r[0] as u32, r[1] as u32, r[2]))
                } else {
                    None
                }
            })
            .collect(),
        backwards_secondary: data.backwards_secondary,
        case_first_upper: data.case_first.as_deref() == Some("upper"),
        alternate_shifted: data.alternate.as_deref() == Some("shifted"),
        suppress,
        sequences,
    }
}

impl Collation {
    /// The seven-field element stream (tailored mode)
    pub fn elements_seven(&self, input: &[u32]) -> Vec<Seven> {
        self.elements_seven_decomposed(Self::decomposed(input))
    }

    fn elements_seven_decomposed(&self, mut cps: Vec<u32>) -> Vec<Seven> {
        let tailoring = self.tailoring.as_ref().expect("tailored mode");
        let mut els: Vec<Seven> = Vec::with_capacity(cps.len());
        let mut i = 0usize;
        while i < cps.len() {
            let mut j = i + 1;
            while j < cps.len() && self.ccc(cps[j]) != 0 {
                j += 1;
            }
            let head_is_mark = self.ccc(cps[i]) != 0;
            let lo = if head_is_mark { i } else { i + 1 };
            if j > lo {
                cps[lo..j].sort_by_key(|&cp| self.ccc(cp)); // stable
            }

            let mut matched = false;
            // prefix contextual rules first (X|Y: Y weighted after the
            // preceding context X — the prefix is already emitted, only
            // the target consumes input)
            if !head_is_mark {
                if let Some(rules) = tailoring.prefixes.get(&cps[i]) {
                    for (target, prefix_rules) in rules {
                        if cps[i..].starts_with(target) {
                            let mut hit: Option<&Vec<Seven>> = None;
                            for (prefix, rule_els) in prefix_rules {
                                if i >= prefix.len() && cps[i - prefix.len()..i] == prefix[..] {
                                    hit = Some(rule_els);
                                    break;
                                }
                            }
                            if let Some(rule_els) = hit {
                                els.extend(rule_els.iter().copied());
                                i += target.len();
                                matched = true;
                                break;
                            }
                        }
                    }
                }
            }
            if !matched {
                for (seq, key) in tailoring
                    .sequences
                    .get(&cps[i])
                    .map(|b| b.as_slice())
                    .unwrap_or(&[])
                {
                    if let Some(consumed) = self.match_contraction(seq, key, &cps, i, cps.len()) {
                        self.emit_matched_seven(&mut els, tailoring, &consumed);
                        i = consumed.pos;
                        matched = true;
                        break;
                    }
                }
            }
            if !matched {
                if !head_is_mark {
                    self.emit_own_seven(&mut els, tailoring, cps[i]);
                }
                let mut rewalk_end = j;
                if j > lo {
                    let mut m = lo;
                    while m < j {
                        let mut consumed: Option<Match<'_>> = None;
                        for (seq, key) in tailoring
                            .sequences
                            .get(&cps[m])
                            .map(|b| b.as_slice())
                            .unwrap_or(&[])
                        {
                            if let Some(c) = self.match_contraction(seq, key, &cps, m, cps.len()) {
                                consumed = Some(c);
                                break;
                            }
                        }
                        match consumed {
                            Some(c) => {
                                self.emit_matched_seven(&mut els, tailoring, &c);
                                if c.pos > rewalk_end {
                                    rewalk_end = c.pos;
                                }
                                m = c.pos;
                            }
                            None => {
                                self.emit_own_seven(&mut els, tailoring, cps[m]);
                                m += 1;
                            }
                        }
                    }
                }
                i = rewalk_end;
            }
        }
        els
    }

    fn implicit_seven(&self, cp: u32) -> Vec<Seven> {
        let assigned = self.assigned(cp);
        let (aaaa, bbbb) = implicit_primaries(cp, assigned);
        vec![
            Seven([aaaa, 0, 0x0020, 0, 0x0002, 0, 0]),
            Seven([bbbb, 0, 0, 0, 0, 0, 0]),
        ]
    }

    fn emit_own_seven(&self, els: &mut Vec<Seven>, tailoring: &Tailoring, cp: u32) {
        if let Some(entry) = tailoring.singles.get(&cp) {
            els.extend(entry.iter().copied());
        } else if let Some(entry) = self.root.single(cp) {
            els.extend(
                entry
                    .iter()
                    .map(|el| Seven([el.p, 0, el.s, 0, el.t, 0, el.v])),
            );
        } else {
            els.extend(self.implicit_seven(cp));
        }
    }

    fn emit_matched_seven(&self, els: &mut Vec<Seven>, tailoring: &Tailoring, matched: &Match) {
        if let Some(entry) = tailoring.multi.get(matched.key) {
            els.extend(entry.iter().copied());
        } else if let Some(entry) = self.root.weight_key(matched.key) {
            els.extend(
                entry
                    .iter()
                    .map(|el| Seven([el.p, 0, el.s, 0, el.t, 0, el.v])),
            );
        }
        for c in &matched.skipped {
            self.emit_own_seven(els, tailoring, *c);
        }
    }

    /// The (base, sub) stream for one level: primaries reordered by the
    /// script map, secondaries reversed under [backwards 2], tertiaries
    /// case-ranked under caseFirst=upper; zero pairs are ignorable at
    /// that level and emit nothing.
    fn pair_stream(&self, tailoring: &Tailoring, els: &[Seven], level: usize) -> Vec<(u32, u32)> {
        let mut pairs: Vec<(u32, u32)> = els
            .iter()
            .filter_map(|el| {
                let base = el.0[level];
                let sub = el.0[level + 1];
                if base == 0 && sub == 0 {
                    return None;
                }
                if level < 4 && tailoring.alternate_shifted && el.0[6] == 1 {
                    return None;
                }
                let base = if level == 0 && !tailoring.reorder_map.is_empty() {
                    reorder_primary(tailoring, base)
                } else if level == 4 && tailoring.case_first_upper {
                    (u64::from(case_rank(base) as u32) << 16) as u32 | base
                } else {
                    base
                };
                Some((base, sub))
            })
            .collect();
        if level == 2 && tailoring.backwards_secondary {
            pairs.reverse();
        }
        pairs
    }

    /// The tailored sort key: fixed-width 8-byte weights (base u32 BE,
    /// sub u32 BE) per element per level, levels separated by a 4-byte
    /// zero (every emitted element has a nonzero base), the variable
    /// tiebreak last.
    pub fn sort_key_tailored(&self, cps: &[u32]) -> Vec<u8> {
        let tailoring = self.tailoring.as_ref().expect("tailored mode");
        let els = self.elements_seven(cps);
        let mut key: Vec<u8> = Vec::with_capacity(els.len() * 24 + 13);
        for level in [0usize, 2, 4] {
            for (base, sub) in self.pair_stream(tailoring, &els, level) {
                key.extend_from_slice(&base.to_be_bytes());
                key.extend_from_slice(&sub.to_be_bytes());
            }
            key.extend_from_slice(&0u32.to_be_bytes());
        }
        let v: u32 = els.iter().map(|el| el.0[6]).sum();
        key.push(v as u8);
        key
    }

    /// The tailored comparison: level by level over the (base, sub)
    /// streams, the variable tiebreak last.
    pub fn compare_streams(&self, ea: &[Seven], eb: &[Seven]) -> Ordering {
        let tailoring = self.tailoring.as_ref().expect("tailored mode");
        for level in [0usize, 2, 4] {
            // the pair streams compared lazily — the per-level weight
            // vectors of `pair_stream` stay for the sort key only
            // (rhoella-rs#143)
            let mut ia = PairStream::new(ea, tailoring, level);
            let mut ib = PairStream::new(eb, tailoring, level);
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => break,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(x), Some(y)) if x != y => {
                        return if x.0 != y.0 {
                            x.0.cmp(&y.0)
                        } else {
                            x.1.cmp(&y.1)
                        };
                    }
                    (Some(_), Some(_)) => {}
                }
            }
        }
        ea.iter()
            .map(|el| el.0[6])
            .sum::<u32>()
            .cmp(&eb.iter().map(|el| el.0[6]).sum::<u32>())
    }
}

/// The lazy (base, sub) pair stream of one level over a seven-field
/// element stream (the `pair_stream` filter/transform, without its
/// vector; `backwards_secondary` iterates the secondary level in
/// reverse, as the reversed vector does). rhoella-rs#143.
struct PairStream<'a> {
    els: &'a [Seven],
    tailoring: &'a Tailoring,
    level: usize,
    front: usize,
    back: usize,
    reverse: bool,
}

impl<'a> PairStream<'a> {
    #[inline]
    fn new(els: &'a [Seven], tailoring: &'a Tailoring, level: usize) -> Self {
        PairStream {
            els,
            tailoring,
            level,
            front: 0,
            back: els.len(),
            reverse: level == 2 && tailoring.backwards_secondary,
        }
    }

    #[inline]
    fn transform(&self, el: &Seven) -> Option<(u32, u32)> {
        let base = el.0[self.level];
        let sub = el.0[self.level + 1];
        if base == 0 && sub == 0 {
            return None;
        }
        if self.level < 4 && self.tailoring.alternate_shifted && el.0[6] == 1 {
            return None;
        }
        let base = if self.level == 0 && !self.tailoring.reorder_map.is_empty() {
            reorder_primary(self.tailoring, base)
        } else if self.level == 4 && self.tailoring.case_first_upper {
            (u64::from(case_rank(base) as u32) << 16) as u32 | base
        } else {
            base
        };
        Some((base, sub))
    }
}

impl Iterator for PairStream<'_> {
    type Item = (u32, u32);

    #[inline]
    fn next(&mut self) -> Option<(u32, u32)> {
        while self.front < self.back {
            let el = if self.reverse {
                self.back -= 1;
                &self.els[self.back]
            } else {
                let el = &self.els[self.front];
                self.front += 1;
                el
            };
            if let Some(pair) = self.transform(el) {
                return Some(pair);
            }
        }
        None
    }
}

/// [reorder ...]: a primary inside a [lo, hi] range shifts by its delta
/// (constant per block, so each script's internal order is preserved).
fn reorder_primary(tailoring: &Tailoring, p: u32) -> u32 {
    for &(lo, hi, delta) in &tailoring.reorder_map {
        if p >= lo && p <= hi {
            return (i64::from(p) + delta) as u32;
        }
    }
    p
}

/// caseFirst=upper ranks every element's tertiary by its DUCET case
/// band: uppercase (8..13) first, then the caseless/other bands, then
/// lowercase (2..7, and 25 — the final-sigma variant); the weight
/// itself orders within a band.
fn case_rank(t: u32) -> u8 {
    if (8..=13).contains(&t) {
        0
    } else if (2..=7).contains(&t) || t == 25 {
        2
    } else {
        1
    }
}

// ---------------------------------------------------------------------------
// runtime collation options (rhoella/rhoella#270) — the Ruby reference's
// option pipeline (reference/ruby/rhoella/collation.rb): strength levels
// (primary .. identical), the case level, case-first override, numeric
// digit ordering and ignore-punctuation, over the 7-field element view
// of both comparator modes; plus the collation-based string search.
// ---------------------------------------------------------------------------

/// The collation strength levels (rhoella/rhoella#270).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollationStrength {
    Primary,
    Secondary,
    Tertiary,
    Quaternary,
    Identical,
}

/// The runtime collation options (rhoella/rhoella#270).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollationOptions {
    pub strength: CollationStrength,
    pub case_first: Option<String>,
    pub case_level: bool,
    pub numeric: bool,
    pub ignore_punctuation: bool,
}

impl Default for CollationOptions {
    fn default() -> Self {
        Self {
            strength: CollationStrength::Tertiary,
            case_first: None,
            case_level: false,
            numeric: false,
            ignore_punctuation: false,
        }
    }
}

impl CollationOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Parse the JSON options object shared by every binding:
    /// `{"strength": "primary", "case_first": "upper", "case_level": true,
    ///   "numeric": true, "ignore_punctuation": true}`.
    pub fn from_json_str(json: &str) -> Result<Self, String> {
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|error| format!("invalid collation options JSON: {error}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| "collation options must be a JSON object".to_string())?;
        let mut options = CollationOptions::default();
        for (key, value) in object {
            match key.as_str() {
                "strength" => {
                    options.strength = match value.as_str() {
                        Some("primary") => CollationStrength::Primary,
                        Some("secondary") => CollationStrength::Secondary,
                        Some("tertiary") => CollationStrength::Tertiary,
                        Some("quaternary") => CollationStrength::Quaternary,
                        Some("identical") => CollationStrength::Identical,
                        other => return Err(format!("unknown strength {other:?}")),
                    };
                }
                "case_first" => {
                    options.case_first = match value.as_str() {
                        Some("upper") => Some("upper".to_string()),
                        Some("lower") => Some("lower".to_string()),
                        None if value.is_null() => None,
                        other => return Err(format!("unknown case_first {other:?}")),
                    };
                }
                "case_level" => {
                    options.case_level = value
                        .as_bool()
                        .ok_or_else(|| "case_level must be a boolean".to_string())?;
                }
                "numeric" => {
                    options.numeric = value
                        .as_bool()
                        .ok_or_else(|| "numeric must be a boolean".to_string())?;
                }
                "ignore_punctuation" => {
                    options.ignore_punctuation = value
                        .as_bool()
                        .ok_or_else(|| "ignore_punctuation must be a boolean".to_string())?;
                }
                other => return Err(format!("unknown collation option {other:?}")),
            }
        }
        Ok(options)
    }
}

impl Collation {
    fn option_elements(&self, cps: &[u32]) -> Vec<[u32; 7]> {
        if self.tailoring.is_some() {
            self.elements_seven(cps).iter().map(|seven| seven.0).collect()
        } else {
            self.elements(cps)
                .iter()
                .map(|el| [el.p, 0, el.s, 0, el.t, 0, el.v])
                .collect()
        }
    }

    fn digit_primaries(&self) -> [u32; 10] {
        let mut out = [0u32; 10];
        for digit in 0..10u32 {
            let key = format!("{:x}", 0x30 + digit);
            if let Some(els) = self.root.weight_key(&key) {
                if let Some(el) = els.first() {
                    out[digit as usize] = el.p;
                }
            }
        }
        out
    }

    fn option_level_pairs(
        &self,
        els: &[[u32; 7]],
        level: usize,
        opts: &CollationOptions,
    ) -> Vec<(u32, u32)> {
        let tailoring = self.tailoring.as_ref();
        let tailoring_case_first = if tailoring.map(|t| t.case_first_upper).unwrap_or(false) {
            Some("upper".to_string())
        } else {
            None
        };
        let case_first = opts.case_first.clone().or(tailoring_case_first);
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        for el in els {
            let mut base = el[level];
            let sub = el[level + 1];
            if base == 0 && sub == 0 {
                continue;
            }
            if level < 4 && tailoring.map(|t| t.alternate_shifted).unwrap_or(false) && el[6] == 1 {
                continue;
            }
            if level == 0 {
                if let Some(t) = tailoring {
                    if !t.reorder_map.is_empty() {
                        base = reorder_primary(t, base);
                    }
                }
            } else if level == 4 && case_first.as_deref() == Some("upper") {
                base = (u64::from(case_rank(base) as u32) << 16) as u32 | base;
            }
            pairs.push((base, sub));
        }
        if level == 2 && tailoring.map(|t| t.backwards_secondary).unwrap_or(false) {
            pairs.reverse();
        }
        pairs
    }

    fn option_case_stream(&self, els: &[[u32; 7]], opts: &CollationOptions) -> Vec<(u32, u32)> {
        let tailoring_upper = self
            .tailoring
            .as_ref()
            .map(|t| t.case_first_upper)
            .unwrap_or(false);
        let upper_first = match &opts.case_first {
            Some(value) => value == "upper",
            None => tailoring_upper,
        };
        els.iter()
            .filter_map(|el| {
                // a combining mark (primary 0) carries no case
                if el[0] == 0 {
                    return None;
                }
                let bit = if case_rank(el[4]) == 0 { 2 } else { 1 };
                let bit = if upper_first { 3 - bit } else { bit };
                Some((bit, 0))
            })
            .collect()
    }

    fn numeric_token(&self, digits: &[u32]) -> Vec<(u32, u32)> {
        let digit_primaries = self.digit_primaries();
        let mut start = 0usize;
        while start < digits.len() && digits[start] == 0x30 {
            start += 1;
        }
        let significant: &[u32] = if start == digits.len() {
            &[0x30]
        } else {
            &digits[start..]
        };
        let mut token = vec![
            (digit_primaries[0], 0),
            (0x10000 + significant.len() as u32, 0),
        ];
        for cp in significant {
            token.push((digit_primaries[(cp - 0x30) as usize], 0));
        }
        token
    }

    fn digit_segments(cps: &[u32]) -> Vec<(bool, &[u32])> {
        let mut segments = Vec::new();
        let mut i = 0usize;
        while i < cps.len() {
            let is_digit = (0x30..=0x39).contains(&cps[i]);
            let mut j = i;
            while j < cps.len() && ((0x30..=0x39).contains(&cps[j]) == is_digit) {
                j += 1;
            }
            segments.push((is_digit, &cps[i..j]));
            i = j;
        }
        segments
    }

    /// The optioned level sequences: primary, secondary, [case level],
    /// tertiary, variable (v sum), [code points for :identical].
    pub fn option_levels(
        &self,
        cps: &[u32],
        opts: &CollationOptions,
    ) -> Vec<Vec<(u32, u32)>> {
        let mut els: Vec<[u32; 7]> = Vec::new();
        let mut primary: Vec<(u32, u32)> = Vec::new();
        if opts.numeric {
            for (is_digit, data) in Self::digit_segments(cps) {
                if is_digit {
                    primary.extend(self.numeric_token(data));
                } else {
                    let mut seg_els = self.option_elements(data);
                    if opts.ignore_punctuation {
                        seg_els.retain(|el| el[6] == 0);
                    }
                    els.extend(seg_els.iter().copied());
                    primary.extend(self.option_level_pairs(&seg_els, 0, opts));
                }
            }
        } else {
            let mut e = self.option_elements(cps);
            if opts.ignore_punctuation {
                e.retain(|el| el[6] == 0);
            }
            els = e;
            primary = self.option_level_pairs(&els, 0, opts);
        }

        let mut levels = vec![primary];
        if opts.strength != CollationStrength::Primary {
            levels.push(self.option_level_pairs(&els, 2, opts));
        }
        if opts.case_level
            && matches!(
                opts.strength,
                CollationStrength::Primary | CollationStrength::Secondary
            )
        {
            levels.push(self.option_case_stream(&els, opts));
        }
        if matches!(
            opts.strength,
            CollationStrength::Tertiary
                | CollationStrength::Quaternary
                | CollationStrength::Identical
        ) {
            levels.push(self.option_level_pairs(&els, 4, opts));
            let v: u32 = els.iter().map(|el| el[6]).sum();
            levels.push(vec![(v + 1, 0)]);
        }
        if opts.strength == CollationStrength::Identical {
            levels.push(cps.iter().map(|&cp| (cp + 1, 0)).collect());
        }
        levels
    }

    pub fn compare_options(
        &self,
        a: &[u32],
        b: &[u32],
        opts: &CollationOptions,
    ) -> Ordering {
        let la = self.option_levels(a, opts);
        let lb = self.option_levels(b, opts);
        for (va, vb) in la.iter().zip(lb.iter()) {
            if va != vb {
                return va.cmp(vb);
            }
        }
        Ordering::Equal
    }

    /// The fixed-width v2 sort key for the runtime options: 8-byte
    /// tokens (base u32 BE, sub u32 BE), each level terminated by a
    /// zero token.
    pub fn sort_key_options(&self, cps: &[u32], opts: &CollationOptions) -> Vec<u8> {
        let mut key: Vec<u8> = Vec::new();
        for level in self.option_levels(cps, opts) {
            for (base, sub) in level {
                let token = (u64::from(base) << 32) | u64::from(sub);
                key.extend_from_slice(&token.to_be_bytes());
            }
            key.extend_from_slice(&0u64.to_be_bytes());
        }
        key
    }

    /// Collation-based substring search: the first match of `needle`
    /// in `haystack` at the optioned level streams — `(start, end)` as
    /// code-point offsets (end exclusive), or None. An empty needle has
    /// no match.
    pub fn search(
        &self,
        haystack: &[u32],
        needle: &[u32],
        opts: &CollationOptions,
    ) -> Option<(usize, usize)> {
        if needle.is_empty() {
            return None;
        }
        let target = self.option_levels(needle, opts);
        for start in 0..haystack.len() {
            for stop in (start + 1)..=haystack.len() {
                if self.option_levels(&haystack[start..stop], opts) == target {
                    return Some((start, stop));
                }
            }
        }
        None
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod baked_tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/cldr-data")
            .join(name)
    }

    fn json_root() -> RootData {
        let text = std::fs::read_to_string(fixture("collation/root.json")).expect("root.json");
        serde_json::from_str(&text).expect("root.json parses")
    }

    fn baked_root() -> crate::baked::BakedRoot {
        crate::baked::BakedRoot::from_file(&fixture("collation/root.bin")).expect("root.bin")
    }

    #[test]
    fn ccc_table_starts_at_u0300_and_compare_str_matches_compare() {
        let coll = Collation::from_root(json_root());
        assert!(
            coll.ccc_table.keys().all(|&cp| cp >= 0x0300),
            "the combining-class fast path (cp < U+0300 is class 0) needs the table to start at U+0300"
        );
        assert_eq!(coll.ccc(0x41), 0);
        assert_eq!(coll.ccc(0x0301), 230);
        assert_eq!(coll.ccc(0x0308), 230);
        let samples: &[&str] = &["résumé", "resume", "a", "ä", "e\u{0301}", "z", "l·l", "Å", "A"];
        let cps = |s: &str| s.chars().map(|c| c as u32).collect::<Vec<u32>>();
        for a in samples {
            for b in samples {
                assert_eq!(
                    coll.compare_str(a, b),
                    coll.compare(&cps(a), &cps(b)),
                    "root compare_str differs for {a:?} vs {b:?}"
                );
            }
        }
        // the tailored path: the same strings through the ja tailoring
        let tailoring: TailoringData =
            serde_json::from_str(&std::fs::read_to_string(fixture("collation/ja.json")).expect("ja.json"))
                .expect("ja.json parses");
        let tailored = Collation::with_baked(std::sync::Arc::new(baked_root()), Some(tailoring));
        let samples: &[&str] = &["あ", "ア", "ぁ", "a", "ä", "漢", "か", "が", "résumé", "resume"];
        for a in samples {
            for b in samples {
                assert_eq!(
                    tailored.compare_str(a, b),
                    tailored.compare(&cps(a), &cps(b)),
                    "tailored compare_str differs for {a:?} vs {b:?}"
                );
            }
        }
    }

    #[test]
    fn the_baked_root_matches_the_json_on_every_key() {
        let data = json_root();
        let baked = baked_root();
        assert_eq!(data.uca_version, baked.uca_version());
        let mut singles = 0usize;
        let mut multis = 0usize;
        for (key, els) in &data.weights {
            let cps: Vec<u32> = key
                .split(' ')
                .map(|h| u32::from_str_radix(h, 16).expect("hex key"))
                .collect();
            let got = if cps.len() == 1 {
                singles += 1;
                baked.single(cps[0]).expect("single key present")
            } else {
                multis += 1;
                baked.multi(&cps).expect("multi key present")
            };
            let got: Vec<(u32, u32, u32, u32)> = got.iter().map(|e| (e.p, e.s, e.t, e.v)).collect();
            let want: Vec<(u32, u32, u32, u32)> =
                els.iter().map(|e| (e.p, e.s, e.t, e.v)).collect();
            assert_eq!(got, want, "weight elements differ for key {key:?}");
        }
        assert_eq!(singles, baked.single_count(), "every single key is in the baked table");
        assert_eq!(multis, baked.multi_count(), "every contraction is in the baked table");
        let ccc: HashMap<u32, u8> = data
            .combining_classes
            .iter()
            .map(|(k, &v)| (u32::from_str_radix(k, 16).expect("hex ccc key"), v))
            .collect();
        let baked_ccc: HashMap<u32, u8> = baked.ccc_entries().collect();
        assert_eq!(ccc, baked_ccc, "combining classes differ");
        let mut want_ranges = data.assigned_ranges.clone();
        want_ranges.sort();
        let got_ranges: Vec<(u32, u32)> = baked.assigned_ranges().collect();
        assert_eq!(want_ranges, got_ranges, "assigned ranges differ");
    }

    #[test]
    fn baked_and_json_collations_agree() {
        let from_json = Collation::from_root(json_root());
        let from_baked = Collation::with_baked(std::sync::Arc::new(baked_root()), None);
        assert!(!from_json.is_baked());
        assert!(from_baked.is_baked());
        let samples: &[&str] = &[
            "", "a", "A", "ä", "a\u{308}", "ch", "l\u{b7}", "é", "e\u{301}", "\u{1F600}",
            "中文", "한국어", "α", "ß", "40", "10", "a b", "queue", "fiancé", "Å", "z", "Z",
        ];
        let cps = |s: &str| s.chars().map(|c| c as u32).collect::<Vec<u32>>();
        for a in samples {
            assert_eq!(
                from_json.sort_key(&cps(a)),
                from_baked.sort_key(&cps(a)),
                "sort key differs for {a:?}"
            );
            for b in samples {
                assert_eq!(
                    from_json.compare(&cps(a), &cps(b)),
                    from_baked.compare(&cps(a), &cps(b)),
                    "comparison differs for {a:?} vs {b:?}"
                );
            }
        }
    }

    #[test]
    fn a_tailored_comparator_shares_the_root_mapping() {
        let baked = std::sync::Arc::new(baked_root());
        let root = Collation::with_baked(baked.clone(), None);
        let tailoring_text =
            std::fs::read_to_string(fixture("collation/ja.json")).expect("ja tailoring");
        let tailoring: TailoringData =
            serde_json::from_str(&tailoring_text).expect("tailoring parses");
        let tailored = Collation::with_baked(
            root.baked_root().expect("the root above is baked"),
            Some(tailoring),
        );
        assert!(
            std::sync::Arc::ptr_eq(&baked, &tailored.baked_root().expect("shared root")),
            "a tailored comparator serves the root comparator's mapping, not a new one"
        );
    }

    #[test]
    fn baked_and_json_tailored_collations_agree() {
        let tailoring_text =
            std::fs::read_to_string(fixture("collation/ja.json")).expect("ja tailoring");
        let tailoring: TailoringData =
            serde_json::from_str(&tailoring_text).expect("tailoring parses");
        let from_json = Collation::with_tailoring(json_root(), Some(tailoring.clone()));
        let from_baked = Collation::with_baked(std::sync::Arc::new(baked_root()), Some(tailoring));
        assert!(from_baked.is_baked());
        let samples: &[&str] = &["あ", "ア", "ぁ", "a", "ä", "漢", "か", "が", "カ", "ガ"];
        let cps = |s: &str| s.chars().map(|c| c as u32).collect::<Vec<u32>>();
        for a in samples {
            assert_eq!(
                from_json.sort_key_tailored(&cps(a)),
                from_baked.sort_key_tailored(&cps(a)),
                "tailored sort key differs for {a:?}"
            );
            for b in samples {
                assert_eq!(
                    from_json.compare(&cps(a), &cps(b)),
                    from_baked.compare(&cps(a), &cps(b)),
                    "tailored comparison differs for {a:?} vs {b:?}"
                );
            }
        }
    }

    #[test]
    fn the_latin_fast_table_matches_the_general_path() {
        let json = Collation::from_root(json_root());
        let baked = Collation::with_baked(std::sync::Arc::new(baked_root()), None);
        let cps = |s: &str| s.chars().map(|c| c as u32).collect::<Vec<u32>>();
        for coll in [&json, &baked] {
            // The fast path is really taken for plain Latin text and
            // refuses the contraction participant, the combining mark
            // and everything outside the range.
            let mut fast = ElsScratch::new();
            assert!(coll.emit_fast_str("résumé", &mut fast));
            assert!(coll.emit_fast_str("Straße", &mut ElsScratch::new()));
            assert!(coll.emit_fast_str("Ångström", &mut ElsScratch::new()));
            assert!(!coll.emit_fast_str("l\u{b7}", &mut ElsScratch::new()));
            assert!(!coll.emit_fast_str("L", &mut ElsScratch::new()));
            assert!(!coll.emit_fast_str("e\u{301}", &mut ElsScratch::new()));
            assert!(!coll.emit_fast_str("\u{387}", &mut ElsScratch::new()));
            assert!(!coll.emit_fast_str("a\u{4e00}", &mut ElsScratch::new()));
            // Every code point of the fast range, alone, with a mark
            // that reorders across it and beside another Latin letter,
            // compares identically through the fast path and the
            // general element path — in both engines.
            let probes: &[&str] = &[
                "a", "A", "e", "l", "L", "s", "z", "\u{b7}", "\u{387}", "\u{301}", "é", "e\u{301}",
                "e\u{327}", "æ", "ø", "ß", "ẞ", "ǆ", "İ", "ı",
            ];
            for cp in 0x80u32..0x250 {
                let Some(ch) = char::from_u32(cp) else {
                    continue;
                };
                let alone = ch.to_string();
                let marked = format!("{ch}\u{327}");
                let followed = format!("{ch}e\u{301}");
                for a in [&alone, &marked, &followed] {
                    for b in probes {
                        assert_eq!(
                            coll.compare_str(a, b),
                            coll.compare(&cps(a), &cps(b)),
                            "compare_str differs from compare for {a:?} vs {b:?} ({cp:#x})"
                        );
                        assert_eq!(
                            coll.compare_str(b, a),
                            coll.compare(&cps(b), &cps(a)),
                            "compare_str differs from compare for {b:?} vs {a:?} ({cp:#x})"
                        );
                    }
                }
            }
        }
    }
}

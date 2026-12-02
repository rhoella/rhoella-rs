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
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Deserialize)]
pub struct Element {
    pub p: u32,
    pub s: u32,
    pub t: u32,
    pub v: u32,
}

#[derive(Deserialize)]
pub struct RootData {
    #[serde(default)]
    pub uca_version: String,
    #[serde(default)]
    pub cldr_release: String,
    weights: HashMap<String, Vec<Element>>,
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

struct Match {
    key: String,
    pos: usize,
    skipped: Vec<u32>,
}

pub struct Collation {
    uca_version: String,
    weights: HashMap<String, Vec<Element>>,
    single: HashMap<u32, Vec<Element>>,
    sequences: HashMap<u32, Vec<(Vec<u32>, String)>>,
    ccc_table: HashMap<u32, u8>,
    assigned_ranges: Vec<(u32, u32)>,
}

impl Collation {
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        Ok(Collation::from_root(serde_json::from_str(text)?))
    }

    pub fn from_root(root: RootData) -> Self {
        let mut single: HashMap<u32, Vec<Element>> = HashMap::new();
        let mut sequences: HashMap<u32, Vec<(Vec<u32>, String)>> = HashMap::new();
        for (key, els) in &root.weights {
            let seq: Vec<u32> = key
                .split(' ')
                .map(|h| u32::from_str_radix(h, 16).expect("baked hex key"))
                .collect();
            if seq.len() == 1 {
                single.insert(seq[0], els.clone());
            } else {
                let bucket = sequences.entry(seq[0]).or_default();
                bucket.push((seq, key.clone()));
            }
        }
        for bucket in sequences.values_mut() {
            // longest first: the greedy match scans only its bucket
            bucket.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        }
        let ccc_table = root
            .combining_classes
            .iter()
            .filter_map(|(k, &v)| u32::from_str_radix(k, 16).ok().map(|cp| (cp, v)))
            .collect();
        Collation {
            uca_version: root.uca_version,
            weights: root.weights,
            single,
            sequences,
            ccc_table,
            assigned_ranges: root.assigned_ranges,
        }
    }

    pub fn uca_version(&self) -> &str {
        &self.uca_version
    }

    fn ccc(&self, cp: u32) -> u32 {
        self.ccc_table.get(&cp).copied().unwrap_or(0) as u32
    }

    fn decompose(cp: u32) -> Vec<u32> {
        match char::from_u32(cp) {
            // surrogates have no decompositions and ccc 0
            Some(c) => c.nfd().map(|d| d as u32).collect(),
            None => vec![cp],
        }
    }

    fn emit_own(&self, els: &mut Vec<Element>, cp: u32) {
        match self.single.get(&cp) {
            Some(entry) => els.extend(entry.iter().copied()),
            None => {
                let assigned = self.assigned(cp);
                els.extend(implicit_weights(cp, assigned));
            }
        }
    }

    /// the UCD assignment check over the baked sorted range list
    fn assigned(&self, cp: u32) -> bool {
        match self
            .assigned_ranges
            .binary_search_by(|&(lo, hi)| {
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

    fn emit_matched(&self, els: &mut Vec<Element>, matched: &Match) {
        if let Some(entry) = self.weights.get(&matched.key) {
            els.extend(entry.iter().copied());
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
    fn match_contraction(&self, key: &str, cps: &[u32], i: usize, bound: usize) -> Option<Match> {
        let seq: Vec<u32> = key
            .split(' ')
            .map(|h| u32::from_str_radix(h, 16).expect("baked hex key"))
            .collect();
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
        Some(Match {
            key: key.to_string(),
            pos,
            skipped,
        })
    }

    /// The collation elements for one codepoint array.
    pub fn elements(&self, input: &[u32]) -> Vec<Element> {
        let mut els: Vec<Element> = Vec::new();
        let mut cps: Vec<u32> = input.iter().flat_map(|&cp| Collation::decompose(cp)).collect();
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

            let mut matched: Option<Match> = None;
            for (_, key) in self.sequences.get(&cps[i]).map(|b| b.as_slice()).unwrap_or(&[]) {
                if let Some(consumed) = self.match_contraction(key, &cps, i, cps.len()) {
                    matched = Some(consumed);
                    break;
                }
            }
            match matched {
                Some(consumed) => {
                    self.emit_matched(&mut els, &consumed);
                    i = consumed.pos;
                }
                None => {
                    // a mark head participates in the reorder-rewalk
                    // below — it is NOT emitted here
                    if !head_is_mark {
                        self.emit_own(&mut els, cps[i]);
                    }
                    // failed head: re-walk the run with contraction
                    // attempts at each mark
                    let mut rewalk_end = j;
                    if j > lo {
                        let mut m = lo;
                        while m < j {
                            let mut consumed: Option<Match> = None;
                            for (_, key) in
                                self.sequences.get(&cps[m]).map(|b| b.as_slice()).unwrap_or(&[])
                            {
                                if let Some(c) = self.match_contraction(key, &cps, m, cps.len()) {
                                    consumed = Some(c);
                                    break;
                                }
                            }
                            match consumed {
                                Some(c) => {
                                    self.emit_matched(&mut els, &c);
                                    if c.pos > rewalk_end {
                                        rewalk_end = c.pos;
                                    }
                                    m = c.pos;
                                }
                                None => {
                                    self.emit_own(&mut els, cps[m]);
                                    m += 1;
                                }
                            }
                        }
                    }
                    i = rewalk_end;
                }
            }
        }
        els
    }

    /// The UCA sort key: primaries | separator | secondaries |
    /// separator | tertiaries | variable tiebreak — byte-identical to
    /// the Ruby reference harness's encoding.
    pub fn sort_key(&self, cps: &[u32]) -> Vec<u8> {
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
                        key.push((((w >> 8) as u8).wrapping_add(1)));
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
        let ea = self.elements(a);
        let eb = self.elements(b);
        for level in 0..3usize {
            let wa: Vec<u32> = ea
                .iter()
                .map(|el| [el.p, el.s, el.t][level])
                .filter(|w| *w != 0)
                .collect();
            let wb: Vec<u32> = eb
                .iter()
                .map(|el| [el.p, el.s, el.t][level])
                .filter(|w| *w != 0)
                .collect();
            if wa != wb {
                return wa.cmp(&wb);
            }
        }
        ea.iter().map(|el| el.v).sum::<u32>().cmp(&eb.iter().map(|el| el.v).sum::<u32>())
    }
}

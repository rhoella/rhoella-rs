//! Unicode normalization (NFC, NFD, NFKC, NFKD) for the Rust core
//! (rhoella/rhoella#445): the predefined transforms (`NFC`, `NFD`,
//! `NFKC`, `NFKD`) and the rule-engine `::NFC` / `::NFD` / `::NFKC` /
//! `::NFKD` invocations evaluate through these functions.
//!
//! NFD is the baked canonical decomposition table (`nfd.rs` /
//! `nfd_table.rs`, UCD 18.0.0 — from the reference's `collation_nfd.rb`);
//! NFKD adds the compatibility decompositions (`norm_table.rs`, generated
//! by `tools/gen_norm_table.rb` from the sealed rhoella-cldr
//! `normalization.json` artifact — UCD 18.0.0, the same authority the
//! Ruby reference evaluates on every Ractor since rhoella/rhoella#486,
//! so the results agree byte for byte). NFC and NFKC compose the
//! canonically ordered decomposition with the composition table derived
//! from the baked NFD table plus the artifact's Full_Composition_Exclusion
//! list (`norm_table.rs`), Hangul composed algorithmically.

use std::collections::HashMap;

use crate::nfd;
use crate::nfd_table;
use crate::norm_table as table;

/// Every canonical decomposition entry of the baked NFD table, sorted by
/// code point (the composition-table derivation below and the kana
/// compositions of the transforms engine).
pub(crate) fn nfd_entries() -> impl Iterator<Item = (u32, &'static [u32])> {
    nfd_table::KEYS.iter().enumerate().map(|(index, &cp)| {
        let start = nfd_table::STARTS[index] as usize;
        let end = nfd_table::STARTS[index + 1] as usize;
        (cp, &nfd_table::VALUES[start..end])
    })
}

/// The kana + voiced-mark compositions (ｶﾞ → ガ) from the baked
/// canonical decomposition table: `[base, mark] → cp` where the mark is
/// U+3099 / U+309A (the later entry wins, like the reference's hash).
pub(crate) fn kana_compose(base: u32, mark: u32) -> Option<u32> {
    if mark != 0x3099 && mark != 0x309A {
        return None;
    }
    let mut found = None;
    for (cp, seq) in nfd_entries() {
        if seq.len() == 2 && seq[0] == base && seq[1] == mark {
            found = Some(cp);
        }
    }
    found
}

/// The derived canonical composition table: `(starter, next) →
/// composite` pairs, sorted for binary search. Hangul is algorithmic
/// and not listed.
pub(crate) struct ComposeTable {
    pairs: Vec<(u32, u32, u32)>,
}

impl ComposeTable {
    /// Derives the composition pairs from the baked NFD table: every
    /// non-excluded code point whose full NFD is a sequence of two or
    /// more code points composes `(starter, next) → cp` (for longer
    /// sequences through the intermediate composite the prefix
    /// sequence names).
    pub(crate) fn build() -> ComposeTable {
        let excluded: &[u32] = &table::COMPOSE_EXCLUDED;
        let is_excluded = |cp: u32| excluded.binary_search(&cp).is_ok();
        let entries: Vec<(u32, &'static [u32])> = nfd_entries().collect();
        let mut by_seq: HashMap<&'static [u32], u32> = HashMap::new();
        for &(cp, seq) in &entries {
            if seq.len() < 2 || is_excluded(cp) {
                continue;
            }
            by_seq.entry(seq).or_insert(cp);
        }
        let mut pairs = Vec::new();
        for &(cp, seq) in &entries {
            if seq.len() < 2 || is_excluded(cp) {
                continue;
            }
            if seq.len() == 2 {
                pairs.push((seq[0], seq[1], cp));
            } else if let Some(&prefix) = by_seq.get(&seq[..seq.len() - 1]) {
                pairs.push((prefix, seq[seq.len() - 1], cp));
            }
        }
        pairs.sort_unstable();
        ComposeTable { pairs }
    }

    fn lookup(&self, first: u32, second: u32) -> Option<u32> {
        self.pairs
            .binary_search_by(|&(a, b, _)| (a, b).cmp(&(first, second)))
            .ok()
            .map(|index| self.pairs[index].2)
    }
}

/// The compatibility decomposition of `cp` (its full NFKD expansion)
/// when it differs from its canonical decomposition.
fn compatibility(cp: u32) -> Option<&'static [u32]> {
    match table::COMPAT_KEYS.binary_search(&cp) {
        Ok(index) => {
            let start = table::COMPAT_STARTS[index] as usize;
            let end = table::COMPAT_STARTS[index + 1] as usize;
            Some(&table::COMPAT_VALUES[start..end])
        }
        Err(_) => None,
    }
}

/// The canonical decomposition of `cps`, canonically ordered.
pub(crate) fn nfd_cps(cps: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(cps.len());
    for &cp in cps {
        nfd::decompose_into(cp, &mut out);
    }
    nfd::canonical_order(&mut out);
    out
}

/// The compatibility decomposition of `cps`, canonically ordered.
pub(crate) fn nfkd_cps(cps: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(cps.len());
    for &cp in cps {
        match compatibility(cp) {
            Some(expansion) => out.extend_from_slice(expansion),
            None => nfd::decompose_into(cp, &mut out),
        }
    }
    nfd::canonical_order(&mut out);
    out
}

/// Composition (UAX #15) over a canonically ordered NFD/NFKD sequence.
pub(crate) fn compose(ordered: &[u32], table: &ComposeTable) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(ordered.len());
    let mut starter: Option<usize> = None;
    let mut last_ccc: u8 = 0;
    for &cp in ordered {
        if let Some(s) = starter {
            if last_ccc == 0
                && (0x1161..=0x1175).contains(&cp)
                && (0x1100..=0x1112).contains(&out[s])
            {
                let l = out[s] - 0x1100;
                out[s] = 0xAC00 + ((l * 21) + (cp - 0x1161)) * 28;
                continue;
            }
            if last_ccc == 0
                && (0x11A8..=0x11C2).contains(&cp)
                && (0xAC00..=0xD7A3).contains(&out[s])
                && (out[s] - 0xAC00) % 28 == 0
            {
                out[s] += cp - 0x11A7;
                continue;
            }
        }
        let cls = nfd::combining_class(cp);
        if let Some(s) = starter {
            if last_ccc == 0 || last_ccc < cls {
                if let Some(composite) = table.lookup(out[s], cp) {
                    out[s] = composite;
                    continue;
                }
            }
        }
        out.push(cp);
        if cls == 0 {
            starter = Some(out.len() - 1);
            last_ccc = 0;
        } else {
            last_ccc = cls;
        }
    }
    out
}

/// NFC: canonical decomposition, canonical ordering, composition.
pub(crate) fn nfc_cps(cps: &[u32], table: &ComposeTable) -> Vec<u32> {
    compose(&nfd_cps(cps), table)
}

/// NFKC: compatibility decomposition, canonical ordering, composition.
pub(crate) fn nfkc_cps(cps: &[u32], table: &ComposeTable) -> Vec<u32> {
    compose(&nfkd_cps(cps), table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cps(text: &str) -> Vec<u32> {
        text.chars().map(|c| c as u32).collect()
    }

    fn text(cps: &[u32]) -> String {
        cps.iter().map(|&c| char::from_u32(c).unwrap()).collect()
    }

    #[test]
    fn nfd_and_nfc_round_trip() {
        let table = ComposeTable::build();
        assert_eq!(text(&nfd_cps(&cps("\u{E9}"))), "e\u{301}");
        assert_eq!(text(&nfc_cps(&cps("e\u{301}"), &table)), "\u{E9}");
        // U+01FA: A + ring above + acute — two-step composition.
        assert_eq!(text(&nfd_cps(&cps("\u{1FA}"))), "A\u{30A}\u{301}");
        assert_eq!(text(&nfc_cps(&cps("A\u{30A}\u{301}"), &table)), "\u{1FA}");
        // Composition exclusion: U+0958 stays decomposed under NFC.
        assert_eq!(
            text(&nfc_cps(&cps("\u{915}\u{93C}"), &table)),
            "\u{915}\u{93C}"
        );
        // Hangul: 가 = L + V; 각 = LV + T.
        assert_eq!(text(&nfd_cps(&cps("\u{AC01}"))), "\u{1100}\u{1161}\u{11A8}");
        assert_eq!(
            text(&nfc_cps(&cps("\u{1100}\u{1161}\u{11A8}"), &table)),
            "\u{AC01}"
        );
    }

    #[test]
    fn nfkd_and_nfkc_decompose_compatibility_forms() {
        let table = ComposeTable::build();
        assert_eq!(text(&nfkd_cps(&cps("\u{FB01}"))), "fi");
        assert_eq!(text(&nfkd_cps(&cps("\u{FF21}"))), "A");
        assert_eq!(text(&nfkc_cps(&cps("\u{FB01}"), &table)), "fi");
        assert_eq!(text(&nfkc_cps(&cps("\u{33A1}"), &table)), "m2");
        assert_eq!(text(&nfkc_cps(&cps("\u{2460}"), &table)), "1");
        // The full-width katakana: half-width forms compose to full-width.
        assert_eq!(
            text(&nfkc_cps(&cps("\u{FF76}\u{FF9E}"), &table)),
            "\u{30AC}"
        );
    }

    /// The baked tables are UCD 18.0.0 (the sealed normalization.json
    /// artifact's compatibility decompositions and Full_Composition_Exclusion
    /// plus the canonical NFD table regenerated from UnicodeData.txt).
    #[test]
    fn tables_are_ucd_18_0_0() {
        assert_eq!(table::COMPAT_KEYS.len(), 3917);
        assert_eq!(table::COMPOSE_EXCLUDED.len(), 1120);
        assert_eq!(nfd_table::KEYS.len(), 2081);
        assert_eq!(nfd_table::CCC_KEYS.len(), 1002);
    }

    /// The 68 compatibility decompositions UCD 18.0.0 added (absent from the
    /// Ruby 17 normalizer the old table came from): e.g. U+0558, U+058B,
    /// U+209D–209F, U+107BB, U+1B123.
    #[test]
    fn ucd_18_new_compatibility_points_decompose() {
        let table = ComposeTable::build();
        assert_eq!(text(&nfkd_cps(&cps("\u{558}"))), "\u{567}");
        assert_eq!(text(&nfkc_cps(&cps("\u{558}"), &table)), "\u{567}");
        assert_eq!(text(&nfkd_cps(&cps("\u{58B}"))), "\u{56B}");
        assert_eq!(text(&nfkd_cps(&cps("\u{209D}"))), "w");
        assert_eq!(text(&nfkd_cps(&cps("\u{209E}"))), "y");
        assert_eq!(text(&nfkd_cps(&cps("\u{209F}"))), "z");
        assert_eq!(text(&nfkd_cps(&cps("\u{107BB}"))), "\u{287}");
        assert_eq!(text(&nfkd_cps(&cps("\u{1B123}"))), "\u{3053}\u{3068}");
        assert_eq!(
            text(&nfkc_cps(&cps("\u{1B123}"), &table)),
            "\u{3053}\u{3068}"
        );
    }

    /// The combining-class corrections UCD 18.0.0 brought to the canonical
    /// table (34 entries the older table lacked, e.g. U+05C8 = 10,
    /// U+05C9 = 21, U+1ADE = 230, U+1D25B = 1, U+10ECB = 230).
    #[test]
    fn ucd_18_combining_classes_order_nonstarters() {
        assert_eq!(nfd::combining_class(0x5C8), 10);
        assert_eq!(nfd::combining_class(0x5C9), 21);
        assert_eq!(nfd::combining_class(0x1ADE), 230);
        assert_eq!(nfd::combining_class(0x1D25B), 1);
        assert_eq!(nfd::combining_class(0x10ECB), 230);
        // U+05C9 (ccc 21) before U+05C8 (ccc 10) reorders to 10 then 21.
        assert_eq!(nfd_cps(&[0x61, 0x5C9, 0x5C8]), vec![0x61, 0x5C8, 0x5C9]);
    }

    /// A composition exclusion must never shadow a composable pair (the
    /// U+212B ANGSTROM SIGN / U+00C5 LATIN CAPITAL LETTER A WITH RING ABOVE
    /// case): A + ring composes to U+00C5, and U+212B normalizes to it.
    #[test]
    fn composition_exclusions_do_not_shadow_composable_pairs() {
        let table = ComposeTable::build();
        assert_eq!(text(&nfc_cps(&cps("A\u{30A}"), &table)), "\u{C5}");
        assert_eq!(text(&nfc_cps(&cps("\u{212B}"), &table)), "\u{C5}");
        // U+0958 is a script-specific exclusion: stays decomposed.
        assert_eq!(
            text(&nfc_cps(&cps("\u{915}\u{93C}"), &table)),
            "\u{915}\u{93C}"
        );
    }

    /// UCD 18.0.0 NormalizationTest.txt, Parts 0–5: every line's five columns
    /// must satisfy the file's conformance invariants for NFC, NFD, NFKC and
    /// NFKD (the same file and invariants as the reference's
    /// tools/normalization_gate.rb).
    #[test]
    fn normalization_conformance_parts_0_to_5() {
        use std::collections::BTreeMap;

        let data = std::fs::read_to_string("tests/ucd-18.0.0/NormalizationTest.txt")
            .expect("vendored UCD 18.0.0 NormalizationTest.txt");
        let table = ComposeTable::build();
        let mut totals: BTreeMap<String, (usize, usize, Vec<String>)> = BTreeMap::new();
        let mut part = String::from("(none)");
        let mut total = 0usize;
        let mut passed = 0usize;
        for line in data.lines() {
            let stripped = line.trim();
            if stripped.is_empty() || stripped.starts_with('#') {
                continue;
            }
            if let Some(rest) = stripped.strip_prefix('@') {
                part = rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("(none)")
                    .to_string();
                totals.entry(part.clone()).or_insert((0, 0, Vec::new()));
                continue;
            }
            let columns: Vec<&str> = stripped
                .split('#')
                .next()
                .unwrap_or("")
                .split(';')
                .map(str::trim)
                .collect();
            if columns.len() < 5 {
                continue;
            }
            let cols: Vec<Vec<u32>> = columns[..5]
                .iter()
                .map(|col| {
                    col.split_whitespace()
                        .map(|hex| u32::from_str_radix(hex, 16).expect("hex code point"))
                        .collect()
                })
                .collect();
            let (c1, c2, c3, c4, c5) = (&cols[0], &cols[1], &cols[2], &cols[3], &cols[4]);
            let ok = nfc_cps(c1, &table) == *c2
                && nfc_cps(c2, &table) == *c2
                && nfc_cps(c3, &table) == *c2
                && nfc_cps(c4, &table) == *c4
                && nfc_cps(c5, &table) == *c4
                && nfd_cps(c1) == *c3
                && nfd_cps(c2) == *c3
                && nfd_cps(c3) == *c3
                && nfd_cps(c4) == *c5
                && nfd_cps(c5) == *c5
                && [c1, c2, c3, c4, c5]
                    .iter()
                    .all(|col| nfkc_cps(col, &table) == *c4)
                && [c1, c2, c3, c4, c5].iter().all(|col| nfkd_cps(col) == *c5);
            let rec = totals.entry(part.clone()).or_insert((0, 0, Vec::new()));
            rec.0 += 1;
            if ok {
                rec.1 += 1;
            } else if rec.2.len() < 10 {
                rec.2.push(stripped.to_string());
            }
            total += 1;
            if ok {
                passed += 1;
            }
        }
        let expected: [(&str, usize); 6] = [
            ("Part0", 46),
            ("Part1", 17_154),
            ("Part2", 2_004),
            ("Part3", 194),
            ("Part4", 735),
            ("Part5", 38),
        ];
        for (name, cases) in expected {
            let (got, ok, failures) = totals
                .get(name)
                .unwrap_or_else(|| panic!("NormalizationTest.txt is missing {name}"));
            assert_eq!(*got, cases, "{name} case count");
            assert_eq!(*ok, cases, "{name} failures: {:?}", failures);
        }
        assert_eq!((total, passed), (20_171, 20_171));
    }
}

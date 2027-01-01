//! Canonical decomposition (NFD) from the baked Unicode tables
//! (rhoella-ts#97): the Rust core's own normalization — the MF2
//! canonical equivalence key and the collation comparator's
//! decomposition — replacing the general-purpose `unicode-normalization`
//! crate (whose composition + quick-check + decomposition tables were
//! the largest single data block in the wasm core). The tables are the
//! Ruby reference's baked ones (`Collation::NFD_DECOMPOSITIONS` and
//! `Collation::CANONICAL_COMBINING_CLASSES`, generated from Unicode's
//! normalization data); `tools/gen_nfd_table.rb` writes them.
use crate::nfd_table as table;

/// The full canonical decomposition of `cp` (Hangul syllables are
/// algorithmic and not listed). `None` when `cp` decomposes to itself.
pub(crate) fn decomposition(cp: u32) -> Option<&'static [u32]> {
    match table::KEYS.binary_search(&cp) {
        Ok(index) => {
            let start = table::STARTS[index] as usize;
            let end = table::STARTS[index + 1] as usize;
            Some(&table::VALUES[start..end])
        }
        Err(_) => None,
    }
}

/// The canonical combining class of `cp` (0 for starters and unlisted).
pub(crate) fn combining_class(cp: u32) -> u8 {
    match table::CCC_KEYS.binary_search(&cp) {
        Ok(index) => table::CCC_VALUES[index],
        Err(_) => 0,
    }
}

/// Appends `cp`'s canonical decomposition (the full expansion — one
/// lookup, no recursion; Hangul decomposes algorithmically).
pub(crate) fn decompose_into(cp: u32, out: &mut Vec<u32>) {
    if (0xAC00..=0xD7A3).contains(&cp) {
        let index = cp - 0xAC00;
        out.push(0x1100 + index / 588);
        out.push(0x1161 + (index % 588) / 28);
        let trailing = index % 28;
        if trailing > 0 {
            out.push(0x11A7 + trailing);
        }
    } else if let Some(expansion) = decomposition(cp) {
        out.extend_from_slice(expansion);
    } else {
        out.push(cp);
    }
}

/// UAX #15 D109 canonical ordering: a stable insertion sort of each run
/// of non-starters by combining class.
pub(crate) fn canonical_order(cps: &mut [u32]) {
    let mut i = 1;
    while i < cps.len() {
        let class = combining_class(cps[i]);
        if class > 0 {
            let mut j = i;
            while j > 0 {
                let previous = combining_class(cps[j - 1]);
                if previous == 0 || previous <= class {
                    break;
                }
                cps.swap(j - 1, j);
                j -= 1;
            }
        }
        i += 1;
    }
}

/// The canonical equivalence key (rhoella-ts#97): the NFD form — two
/// texts are canonically equivalent exactly when their NFD forms are
/// equal (the Ruby reference's worker-Ractor key; the main Ractor's NFC
/// form is the same equivalence class). ASCII is its own key.
pub(crate) fn canonical_key(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    let mut cps: Vec<u32> = Vec::with_capacity(text.len());
    for ch in text.chars() {
        decompose_into(ch as u32, &mut cps);
    }
    canonical_order(&mut cps);
    let mut key = String::with_capacity(text.len());
    for cp in cps {
        key.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> String {
        canonical_key(text)
    }

    #[test]
    fn table_lower_bounds_match_the_callers_fast_paths() {
        // The collation comparer's decomposition pass passes ASCII
        // through without a lookup and its combining-class pass short-
        // circuits below U+0300; the baked tables must start there.
        assert_eq!(table::KEYS[0], 0xC0);
        assert_eq!(table::CCC_KEYS[0], 0x0300);
    }

    #[test]
    fn precomposed_and_decomposed_forms_share_a_key() {
        assert_eq!(key("\u{E9}"), key("e\u{301}"));
        assert_eq!(key("caf\u{E9}"), key("cafe\u{301}"));
        assert_eq!(key("\u{1E14}"), key("E\u{304}\u{300}"));
        assert_eq!(key("a\u{323}\u{307}"), key("a\u{307}\u{323}"));
        assert_ne!(key("\u{E9}"), key("e"));
        assert_eq!(key("plain ascii"), "plain ascii");
    }

    #[test]
    fn hangul_syllables_decompose_algorithmically() {
        // U+AC00 가 = L U+1100 + V U+1161; U+AC01 각 adds T U+11A8.
        assert_eq!(key("\u{AC00}"), key("\u{1100}\u{1161}"));
        assert_eq!(key("\u{AC01}"), key("\u{1100}\u{1161}\u{11A8}"));
        assert_ne!(key("\u{AC00}"), key("\u{AC01}"));
        // The full range: U+AC1C (L index 0, V index 1), U+BC14 바
        // (L index 7), U+D7A3 힣 (L 18, V 20, T 27).
        assert_eq!(key("\u{AC1C}"), key("\u{1100}\u{1162}"));
        assert_eq!(key("\u{BC14}"), key("\u{1107}\u{1161}"));
        assert_eq!(key("\u{D7A3}"), key("\u{1112}\u{1175}\u{11C2}"));
    }

    #[test]
    fn every_table_entry_round_trips() {
        for (index, &cp) in table::KEYS.iter().enumerate() {
            let start = table::STARTS[index] as usize;
            let end = table::STARTS[index + 1] as usize;
            let expansion = &table::VALUES[start..end];
            let composed = char::from_u32(cp).expect("listed code point");
            let decomposed: String = expansion
                .iter()
                .map(|&d| char::from_u32(d).expect("decomposed code point"))
                .collect();
            assert_eq!(
                key(&composed.to_string()),
                key(&decomposed),
                "U+{cp:04X} does not key like its decomposition"
            );
            assert!(expansion.len() >= 1 && expansion.len() <= 4);
        }
    }

    #[test]
    fn combining_classes_order_runs_stably() {
        // U+0301 (acute, ccc 230) against U+0323 (dot below, ccc 220).
        assert_eq!(combining_class(0x301), 230);
        assert_eq!(combining_class(0x323), 220);
        assert_eq!(combining_class(b'a' as u32), 0);
        let mut cps = vec![b'a' as u32, 0x301, 0x323];
        canonical_order(&mut cps);
        assert_eq!(cps, vec![b'a' as u32, 0x323, 0x301]);
        // Equal classes keep their order (stable).
        let mut cps = vec![0x301, 0x300];
        canonical_order(&mut cps);
        assert_eq!(cps, vec![0x301, 0x300]);
    }

    #[test]
    fn canonical_order_sorts_leading_marks_and_blocks_on_starters() {
        // A run with no starter (a leading non-starter swaps down to
        // index 0), and a three-mark descending run (two swaps down).
        let mut cps = vec![0x301, 0x323];
        canonical_order(&mut cps);
        assert_eq!(cps, vec![0x323, 0x301]);
        let mut cps = vec![0x301, 0x323, 0x327];
        canonical_order(&mut cps);
        assert_eq!(cps, vec![0x327, 0x323, 0x301]);
        // A starter (ccc 0) is never reordered past a following mark.
        assert_eq!(key("a\u{301}b"), "a\u{301}b");
        assert_eq!(key("\u{301}a"), "\u{301}a");
    }
}

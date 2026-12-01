//! `Canvas::ICU.collation_key`: ICU 70's sort key bytes (root collation,
//! numeric ordering, tertiary strength, non-ignorable), which Rails puts in
//! name bookmarks. ICU4X builds the same key structure, and its secondary and
//! tertiary sections match ICU 70's, but its newer CLDR data moved primary
//! weights. So the primary section comes from ICU 70 weights captured from
//! Rails, which covers printable ASCII; other input gets `None`.

use icu_collator::options::{AlternateHandling, CollatorOptions, Strength};
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use std::sync::OnceLock;

fn collator() -> &'static CollatorBorrowed<'static> {
    static C: OnceLock<CollatorBorrowed<'static>> = OnceLock::new();
    C.get_or_init(|| {
        let mut prefs = CollatorPreferences::default();
        prefs.numeric_ordering = Some(CollationNumericOrdering::True);
        let mut o = CollatorOptions::default();
        o.strength = Some(Strength::Tertiary);
        o.alternate_handling = Some(AlternateHandling::NonIgnorable);
        Collator::try_new(prefs, o).expect("compiled collation data")
    })
}

fn icu4x_key(s: &str) -> Vec<u8> {
    let mut k = Vec::new();
    let _ = collator().write_sort_key_to(s, &mut k);
    k
}

// The primary section ends at the first level separator, 0x01.
fn primary(k: &[u8]) -> &[u8] {
    &k[..k.iter().position(|&b| b == 1).unwrap_or(k.len())]
}

const NUMERIC_LEAD_ICU4X: u8 = 0x10;
const NUMERIC_LEAD_ICU70: u8 = 0x0f;

/// `Canvas::ICU.collation_key(s)` as bytes, or `None` outside printable ASCII
/// or with a digit run whose number needs more than one collation element.
pub fn collation_key(s: &str) -> Option<Vec<u8>> {
    let key = icu4x_key(s);
    let mut p70 = Vec::new();
    let mut p4x = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            let j = b[i..].iter().position(|c| !c.is_ascii_digit()).map_or(b.len(), |n| i + n);
            let run = icu4x_key(&s[i..j]);
            let run = primary(&run);
            // one numeric CE (numbers below about a million): the lead
            // byte, then up to three bytes the two versions share
            if !(2..=4).contains(&run.len()) || run[0] != NUMERIC_LEAD_ICU4X {
                return None;
            }
            p4x.extend_from_slice(run);
            p70.push(NUMERIC_LEAD_ICU70);
            p70.extend_from_slice(&run[1..]);
            i = j;
        } else {
            let w = ICU70_PRIMARY.iter().find(|(c, _)| *c == b[i])?.1;
            p4x.extend_from_slice(primary(&icu4x_key(&s[i..i + 1])));
            p70.extend_from_slice(w);
            i += 1;
        }
    }
    // ICU4X's whole-string primary must be the concatenation of its parts,
    // so ICU 70's is too
    if primary(&key) != p4x.as_slice() {
        return None;
    }
    let primary_len = p70.len();
    p70.extend_from_slice(&key[p4x.len()..]);
    if s.contains('W') {
        w_tertiary(s, &mut p70[primary_len..])?;
    }
    Some(p70)
}

// ICU 70 gives `W` tertiary 0xe0 where ICU4X gives 0xdc. In printable ASCII
// only the uppercase letters have a non-common tertiary weight (0xdc), one
// byte each, so the k-th 0xdc of the tertiary level is the k-th uppercase
// letter.
fn w_tertiary(s: &str, rest: &mut [u8]) -> Option<()> {
    // `rest` is [0x01, secondary.., 0x01, tertiary..]
    let second = rest.iter().skip(1).position(|&b| b == 1)? + 1;
    let mut upper = s.bytes().filter(u8::is_ascii_uppercase);
    for b in &mut rest[second + 1..] {
        if *b == 0xdc && upper.next()? == b'W' {
            *b = 0xe0;
        }
    }
    upper.next().is_none().then_some(())
}

// `Canvas::ICU.collation_key(c)`'s primary section for each printable ASCII
// character but digits, from Ruby 3.4 with ICU 70.1.
const ICU70_PRIMARY: &[(u8, &[u8])] = &[
    (0x20, &[0x04]),
    (0x21, &[0x07, 0x5a]),
    (0x22, &[0x09, 0x7c]),
    (0x23, &[0x0a, 0xaa]),
    (0x24, &[0x0d, 0x8f]),
    (0x25, &[0x0a, 0xac]),
    (0x26, &[0x0a, 0xa4]),
    (0x27, &[0x09, 0x6e]),
    (0x28, &[0x09, 0x92]),
    (0x29, &[0x09, 0x94]),
    (0x2a, &[0x0a, 0x94]),
    (0x2b, &[0x0c, 0x7a]),
    (0x2c, &[0x06]),
    (0x2d, &[0x05, 0x0e]),
    (0x2e, &[0x08]),
    (0x2f, &[0x0a, 0x9e]),
    (0x3a, &[0x07, 0x36]),
    (0x3b, &[0x07, 0x2a]),
    (0x3c, &[0x0c, 0x82]),
    (0x3d, &[0x0c, 0x84]),
    (0x3e, &[0x0c, 0x86]),
    (0x3f, &[0x07, 0x64]),
    (0x40, &[0x0a, 0x92]),
    (0x41, &[0x2a]),
    (0x42, &[0x2c]),
    (0x43, &[0x2e]),
    (0x44, &[0x30]),
    (0x45, &[0x32]),
    (0x46, &[0x34]),
    (0x47, &[0x36]),
    (0x48, &[0x38]),
    (0x49, &[0x3a]),
    (0x4a, &[0x3c]),
    (0x4b, &[0x3e]),
    (0x4c, &[0x40]),
    (0x4d, &[0x42]),
    (0x4e, &[0x44]),
    (0x4f, &[0x46]),
    (0x50, &[0x48]),
    (0x51, &[0x4a]),
    (0x52, &[0x4c]),
    (0x53, &[0x4e]),
    (0x54, &[0x50]),
    (0x55, &[0x52]),
    (0x56, &[0x54]),
    (0x57, &[0x56]),
    (0x58, &[0x58]),
    (0x59, &[0x5a]),
    (0x5a, &[0x5c]),
    (0x5b, &[0x09, 0x96]),
    (0x5c, &[0x0a, 0xa0]),
    (0x5d, &[0x09, 0x98]),
    (0x5e, &[0x0c, 0x0a]),
    (0x5f, &[0x05, 0x0a]),
    (0x60, &[0x0c, 0x04]),
    (0x61, &[0x2a]),
    (0x62, &[0x2c]),
    (0x63, &[0x2e]),
    (0x64, &[0x30]),
    (0x65, &[0x32]),
    (0x66, &[0x34]),
    (0x67, &[0x36]),
    (0x68, &[0x38]),
    (0x69, &[0x3a]),
    (0x6a, &[0x3c]),
    (0x6b, &[0x3e]),
    (0x6c, &[0x40]),
    (0x6d, &[0x42]),
    (0x6e, &[0x44]),
    (0x6f, &[0x46]),
    (0x70, &[0x48]),
    (0x71, &[0x4a]),
    (0x72, &[0x4c]),
    (0x73, &[0x4e]),
    (0x74, &[0x50]),
    (0x75, &[0x52]),
    (0x76, &[0x54]),
    (0x77, &[0x56]),
    (0x78, &[0x58]),
    (0x79, &[0x5a]),
    (0x7a, &[0x5c]),
    (0x7b, &[0x09, 0x9a]),
    (0x7c, &[0x0c, 0x8a]),
    (0x7d, &[0x09, 0x9c]),
    (0x7e, &[0x0c, 0x8e]),
];

#[cfg(test)]
mod tests {
    // `hex(s) hex(Canvas::ICU.collation_key(s))` from Rails, for random
    // printable ASCII strings with digit runs
    #[test]
    fn matches_icu70() {
        let mut checked = 0;
        for line in include_str!("icu_collation_corpus.txt").lines() {
            let (s, want) = line.split_once(' ').unwrap();
            let s = String::from_utf8(hex(s)).unwrap();
            if let Some(got) = super::collation_key(&s) {
                assert_eq!(got, hex(want), "{s:?}");
                checked += 1;
            }
        }
        assert!(checked > 2000, "{checked}");
    }

    fn hex(h: &str) -> Vec<u8> {
        (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
    }
}

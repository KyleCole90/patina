//! `Canvas::ICU.collation_key`: the sort key bytes ICU 70 (the Rails image's
//! libicu) gives for Canvas's collator: root rules, numeric ordering,
//! tertiary strength, non-ignorable, normalization off.
//!
//! `icu70_ces.bin` holds ICU 70's own collation elements for every assigned
//! code point, dumped with `ucol_next` (rust/scripts/params-b/icu70). Keys
//! are written by a port of `CollationKeys::writeSortKeyUpToQuaternary` for
//! these settings, and numeric digit runs by `appendNumericSegmentCEs`.
//! Contractions match longest-first, including across non-blocking marks.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const NUMERIC_LEAD: u32 = 0x0f;
const COMMON: u32 = 0x0500_0500;
const NO_CE: (u32, u32) = (1, 0x0100_0100);
const SEC_COMMON: [u8; 4] = [5, 5 + 0x20, 5 + 0x40, 0x21];
const TER_COMMON: [u8; 4] = [5, 5 + 0x60, 5 + 0xc0, 0x61];

struct Table {
    compressible: [u32; 8],
    // (start, n, step, first primary), sorted by start
    runs: Vec<(u32, u32, u32, u32)>,
    singles: HashMap<u32, Vec<(u32, u32)>>,
    // contraction strings, and every proper prefix of one
    contractions: HashMap<Vec<u32>, Vec<(u32, u32)>>,
    prefixes: HashSet<Vec<u32>>,
    ccc: HashSet<u32>,
    digits: HashMap<u32, u8>,
}

struct Reader(&'static [u8], usize);

impl Reader {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let v = self.0[self.1..self.1 + N].try_into().unwrap();
        self.1 += N;
        v
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let mut r = Reader(include_bytes!("icu70_ces.bin"), 0);
        assert_eq!(&r.take::<8>(), b"ICU70CE2");
        let [nruns, nsingles, nces, npal, ncon, nccc, ndig] = [(); 7].map(|_| r.u32());
        let compressible = [(); 8].map(|_| r.u32());
        let runs = (0..nruns)
            .map(|_| {
                let (start, packed, p) = (r.u32(), r.u32(), r.u32());
                (start, packed & 0xf_ffff, packed >> 20, p)
            })
            .collect();
        let heads: Vec<u32> = (0..nsingles).map(|_| r.u32()).collect();
        let ces: Vec<(u32, u16)> = (0..nces).map(|_| (r.u32(), r.u16())).collect();
        let palette: Vec<u32> = (0..npal).map(|_| r.u32()).collect();
        let contractions: HashMap<Vec<u32>, Vec<(u32, u32)>> = (0..ncon)
            .map(|_| {
                let cps = [r.u32(), r.u32(), r.u32()].into_iter().filter(|&c| c != 0).collect();
                let n = r.u32();
                (cps, (0..n).map(|_| (r.u32(), r.u32())).collect())
            })
            .collect();
        let ccc = (0..nccc).map(|_| r.u32()).collect();
        let digits = (0..ndig).map(|_| r.u32()).map(|v| (v & 0xff_ffff, (v >> 24) as u8)).collect();
        assert_eq!(r.1, r.0.len());
        let mut singles = HashMap::with_capacity(heads.len());
        let mut k = 0;
        for head in heads {
            let n = (head >> 24) as usize;
            singles.insert(head & 0xff_ffff, ces[k..k + n].iter().map(|&(p, i)| (p, palette[i as usize])).collect());
            k += n;
        }
        let prefixes = contractions.keys().flat_map(|k| (1..k.len()).map(|n| k[..n].to_vec())).collect();
        Table { compressible, runs, singles, contractions, prefixes, ccc, digits }
    })
}

// `Collation::incThreeBytePrimaryByOffset`
fn inc3(base: u32, compressible: bool, offset: u32) -> u32 {
    let mut off = offset + ((base >> 8) & 0xff) - 2;
    let mut p = ((off % 254) + 2) << 8;
    off /= 254;
    if compressible {
        off += ((base >> 16) & 0xff) - 4;
        p |= ((off % 251) + 4) << 16;
        off /= 251;
    } else {
        off += ((base >> 16) & 0xff) - 2;
        p |= ((off % 254) + 2) << 16;
        off /= 254;
    }
    p | ((base & 0xff00_0000) + (off << 24))
}

impl Table {
    fn compressible(&self, lead: u32) -> bool {
        self.compressible[(lead >> 5) as usize] & (1 << (lead & 31)) != 0
    }

    fn push_char(&self, c: u32, out: &mut Vec<(u32, u32)>) {
        if (0xac00..=0xd7a3).contains(&c) {
            let i = c - 0xac00;
            self.push_char(0x1100 + i / 588, out);
            self.push_char(0x1161 + (i % 588) / 28, out);
            if i % 28 != 0 {
                self.push_char(0x11a7 + i % 28, out);
            }
        } else if let Some(list) = self.singles.get(&c) {
            out.extend_from_slice(list);
        } else if let Some(&(start, _, step, p)) =
            self.runs.partition_point(|r| r.0 <= c).checked_sub(1).map(|k| &self.runs[k]).filter(|r| c < r.0 + r.1)
        {
            out.push((inc3(p, self.compressible(p >> 24), step * (c - start)), COMMON));
        } else {
            out.push((unassigned_primary(c), COMMON));
        }
    }

    // The longest contraction at `cps[0]`: its length and elements.
    fn contraction(&self, cps: &[u32]) -> Option<(usize, &[(u32, u32)])> {
        (2..=cps.len().min(3)).rev().find_map(|n| self.contractions.get(&cps[..n]).map(|ces| (n, ces.as_slice())))
    }

    fn elements(&self, s: &str) -> Vec<(u32, u32)> {
        let cps: Vec<u32> = s.chars().map(u32::from).collect();
        let mut out = Vec::with_capacity(cps.len() + 1);
        let mut i = 0;
        while i < cps.len() {
            let c = cps[i];
            if self.prefixes.contains(&cps[i..=i]) {
                let (n, ces) = self.contraction(&cps[i..]).unwrap_or((1, &[]));
                // ICU nextCE32FromDiscontiguousContraction: a lower
                // combining class may be skipped, but an equal or higher
                // one blocks the match. Replay skipped marks after the CE.
                let mut matched = cps[i..i + n].to_vec();
                let mut consumed = n;
                let mut best = ces;
                let mut skipped = Vec::new();
                let mut replay = 0;
                let mut blocker = 0;
                for (offset, &mark) in cps[i + n..].iter().enumerate() {
                    if !self.ccc.contains(&mark) || !self.prefixes.contains(&matched) {
                        break;
                    }
                    let class = crate::unicode::combining_class(mark);
                    if blocker < class {
                        matched.push(mark);
                        if let Some(ces) = self.contractions.get(&matched) {
                            best = ces;
                            consumed = n + offset + 1;
                            replay = skipped.len();
                            continue;
                        }
                        if self.prefixes.contains(&matched) {
                            continue;
                        }
                        matched.pop();
                    }
                    blocker = class;
                    skipped.push(mark);
                }
                if consumed > 1 {
                    out.extend_from_slice(best);
                    for &mark in &skipped[..replay] {
                        self.push_char(mark, &mut out);
                    }
                    i += consumed;
                    continue;
                }
            }
            if self.digits.contains_key(&c) {
                let run: Vec<u8> = cps[i..].iter().map_while(|d| self.digits.get(d).copied()).collect();
                i += run.len();
                numeric_ces(&run, &mut out);
                continue;
            }
            self.push_char(c, &mut out);
            i += 1;
        }
        out
    }
}

// `Collation::unassignedPrimaryFromCodePoint`
fn unassigned_primary(c: u32) -> u32 {
    let c = c + 1;
    let p = 2 + (c % 18) * 14;
    let c = c / 18;
    0xfe00_0000 | ((4 + (c / 254) % 251) << 16) | ((2 + c % 254) << 8) | p
}

// `CollationIterator::appendNumericCEs` for one digit run
fn numeric_ces(digits: &[u8], out: &mut Vec<(u32, u32)>) {
    let np = NUMERIC_LEAD << 24;
    let mut push = |p: u32| out.push((p, COMMON));
    let mut rest = digits;
    while !rest.is_empty() {
        let nz = rest.iter().position(|&d| d != 0);
        rest = match nz {
            Some(k) => &rest[k..],
            None => &[0],
        };
        let (head, tail) = rest.split_at(rest.len().min(254));
        rest = tail;
        if head.len() <= 7 {
            let mut v = head.iter().fold(0u32, |v, &d| v * 10 + u32::from(d));
            if v < 74 {
                push(np | ((2 + v) << 16));
                continue;
            }
            v -= 74;
            if v < 40 * 254 {
                push(np | ((76 + v / 254) << 16) | ((2 + v % 254) << 8));
                continue;
            }
            v -= 40 * 254;
            if v < 16 * 254 * 254 {
                let mut p = np | (2 + v % 254);
                v /= 254;
                p |= (2 + v % 254) << 8;
                v /= 254;
                p |= (116 + v % 254) << 16;
                push(p);
                continue;
            }
        }
        let mut len = head.len();
        let pairs = len.div_ceil(2) as u32;
        let mut p = np | ((132 - 4 + pairs) << 16);
        while head[len - 1] == 0 && head[len - 2] == 0 {
            len -= 2;
        }
        let mut it = head[..len].iter().map(|&d| u32::from(d));
        let mut pair = if len & 1 == 1 { it.next().unwrap() } else { it.next().unwrap() * 10 + it.next().unwrap() };
        pair = 11 + 2 * pair;
        let mut shift = 8;
        while let (Some(l), Some(r)) = (it.next(), it.next()) {
            if shift == 0 {
                push(p | pair);
                p = np;
                shift = 16;
            } else {
                p |= pair << shift;
                shift -= 8;
            }
            pair = 11 + 2 * (l * 10 + r);
        }
        push(p | ((pair - 1) << shift));
    }
}

fn push16(buf: &mut Vec<u8>, w: u32) {
    buf.push((w >> 8) as u8);
    if w & 0xff != 0 {
        buf.push(w as u8);
    }
}

// flush a run of common weights before weight `w`
fn flush(buf: &mut Vec<u8>, common: &mut u32, w: u32, weights: [u8; 4]) {
    if *common == 0 {
        return;
    }
    let mut n = *common - 1;
    while n >= u32::from(weights[3]) {
        buf.push(weights[1]);
        n -= u32::from(weights[3]);
    }
    buf.push(if w < 0x500 { weights[0] + n as u8 } else { weights[2] - n as u8 });
    *common = 0;
}

/// Preserve the optional return type for existing callers.
pub fn collation_key(s: &str) -> Option<Vec<u8>> {
    Some(sort_key(s))
}

/// `Canvas::ICU.collation_key(s)` as bytes without the trailing NUL.
pub fn sort_key(s: &str) -> Vec<u8> {
    let t = table();
    let mut els = t.elements(s);
    els.push(NO_CE);
    let (mut out, mut secs, mut ters) = (Vec::new(), Vec::new(), Vec::new());
    let (mut prev, mut common_s, mut common_t) = (0u32, 0u32, 0u32);
    for (p, lo) in els {
        if p > 1 {
            let lead = p >> 24;
            let comp = t.compressible(lead);
            if !comp || lead != prev >> 24 {
                if prev != 0 {
                    if p < prev {
                        if lead > 2 {
                            out.push(3);
                        }
                    } else {
                        out.push(0xff);
                    }
                }
                out.push(lead as u8);
                prev = if comp { p } else { 0 };
            }
            for shift in [16, 8, 0] {
                let b = (p >> shift) as u8;
                if b == 0 {
                    break;
                }
                out.push(b);
            }
        }
        if lo == 0 {
            continue;
        }
        let sec = lo >> 16;
        if sec == 0x500 {
            common_s += 1;
        } else if sec != 0 {
            flush(&mut secs, &mut common_s, sec, SEC_COMMON);
            push16(&mut secs, sec);
        }
        let mut ter = lo & 0x3f3f;
        if ter == 0x500 {
            common_t += 1;
        } else {
            flush(&mut ters, &mut common_t, ter, TER_COMMON);
            if ter > 0x500 {
                ter += 0xc000;
            }
            push16(&mut ters, ter);
        }
    }
    // each level ends with NO_CE's separator byte, which ICU drops
    secs.pop();
    ters.pop();
    out.push(1);
    out.extend_from_slice(&secs);
    out.push(1);
    out.extend_from_slice(&ters);
    out
}

/// Whether `Canvas::ICU.collator(locale)` uses the root rules this module
/// implements: ICU 70 has no tailoring for these Canvas locales.
pub fn root_rules(locale: &str) -> bool {
    let base = locale.split("-x-").next().unwrap_or(locale);
    matches!(
        base,
        "en" | "en-AU" | "en-CA" | "en-GB" | "ca" | "de" | "fr" | "ga" | "ht" | "id" | "it" | "mi" | "ms" | "nl"
            | "pt" | "pt-BR" | "community" | "locales"
    )
}

/// `Canvas::ICU.collator(locale).compare(a, b)` under `locale`'s rules: the
/// ICU 70 root keys above, or ICU4X's tailoring for the locales ICU 70
/// tailors (checked against ICU 70's order by `matches_icu70_tailored`).
/// Canvas's options: numeric, tertiary, non-ignorable.
pub fn compare_in(locale: &str, a: &str, b: &str) -> Ordering {
    if root_rules(locale) {
        return sort_key(a).cmp(&sort_key(b));
    }
    tailored(locale).compare(a, b)
}

fn tailored(locale: &str) -> &'static icu_collator::CollatorBorrowed<'static> {
    use icu_collator::options::{AlternateHandling, CollatorOptions, Strength};
    use icu_collator::CollatorPreferences;
    use icu_collator::preferences::CollationNumericOrdering;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, &'static icu_collator::CollatorBorrowed<'static>>>> = OnceLock::new();
    let base = locale.split("-x-").next().unwrap_or(locale);
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = cache.get(base) {
        return c;
    }
    // an unknown tag falls back to the root collation, as ICU does
    let mut prefs = base
        .parse::<icu_locale_core::Locale>()
        .map(|loc| CollatorPreferences::from(&loc))
        .unwrap_or_default();
    prefs.numeric_ordering = Some(CollationNumericOrdering::True);
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Tertiary);
    options.alternate_handling = Some(AlternateHandling::NonIgnorable);
    let collator = icu_collator::Collator::try_new(prefs, options)
        .or_else(|_| icu_collator::Collator::try_new(CollatorPreferences::default(), options))
        .expect("compiled root collation data");
    let leaked: &'static _ = Box::leak(Box::new(collator));
    cache.insert(base.to_string(), leaked);
    leaked
}

/// `Canvas::ICU.compare(a, b)` (`ucol_strcoll`), or `None` where either side
/// has no key.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(collation_key(a)?.cmp(&collation_key(b)?))
}

#[cfg(test)]
mod tests {
    // `hex(s) hex(ucol_getSortKey(s))` from ICU 70.1 in the Rails image, for
    // random strings mixing scripts, combining marks, Hangul, Han and digits
    // (rust/scripts/params-b/icu70/corpus.py), plus the older ASCII corpus
    #[test]
    fn matches_icu70() {
        let mut checked = 0;
        let corpora = [include_str!("icu_collation_corpus.txt"), include_str!("icu70_corpus.txt")];
        for line in corpora.iter().flat_map(|c| c.lines()) {
            let (s, want) = line.split_once(' ').unwrap();
            let s = String::from_utf8(hex(s)).unwrap();
            if let Some(got) = super::collation_key(&s) {
                assert_eq!(got, hex(want), "{s:?}");
                checked += 1;
            }
        }
        assert!(checked > 5000, "{checked}");
    }

    // ICU70_CORPUS=path runs a larger corpus in the same format
    #[test]
    fn matches_icu70_external() {
        let Ok(path) = std::env::var("ICU70_CORPUS") else { return };
        let text = std::fs::read_to_string(path).unwrap();
        let (mut ok, mut none) = (0, 0);
        for line in text.lines() {
            let (s, want) = line.split_once(' ').unwrap();
            let s = String::from_utf8(hex(s)).unwrap();
            match super::collation_key(&s) {
                Some(got) => {
                    assert_eq!(got, hex(want), "{s:?}");
                    ok += 1;
                }
                None => none += 1,
            }
        }
        eprintln!("icu70 external corpus: {ok} identical, {none} refused");
    }

    // rust/scripts/w25-calendar-groups/icu_corpus.rb: each tailored locale's
    // strings in ICU 70's order, "=" where the key equals the previous one
    #[test]
    fn matches_icu70_tailored() {
        let mut prev: Option<(&str, String)> = None;
        let (mut checked, mut bad) = (0, Vec::new());
        for line in include_str!("icu_tailored_corpus.tsv").lines() {
            let mut f = line.split('\t');
            let (loc, s, rel) = (f.next().unwrap(), f.next().unwrap(), f.next().unwrap());
            let s = String::from_utf8(hex(s)).unwrap();
            if let Some((_, p)) = prev.as_ref().filter(|(l, _)| *l == loc) {
                let want = if rel == "=" { std::cmp::Ordering::Equal } else { std::cmp::Ordering::Less };
                let got = super::compare_in(loc, p, &s);
                if got != want {
                    bad.push(format!("{loc}: {p:?} vs {s:?}: want {want:?}, got {got:?}"));
                }
                checked += 1;
            }
            prev = Some((loc, s));
        }
        assert!(bad.is_empty(), "{} of {checked}:\n{}", bad.len(), bad.join("\n"));
        assert!(checked > 9000, "{checked}");
    }

    #[test]
    fn discontiguous_contractions() {
        assert_eq!(super::sort_key("и́̆"), hex("61460145888c0107"));
        assert_eq!(super::sort_key("й̧"), hex("614e0145a00106"));
        assert_eq!(super::sort_key("и̧́̆"), hex("61460145a0888c0108"));
        assert!(super::collation_key("l\u{b7}\u{e000}\u{438}\u{306}").is_some());
    }

    fn hex(h: &str) -> Vec<u8> {
        (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
    }
}

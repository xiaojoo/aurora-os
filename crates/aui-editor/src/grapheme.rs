//! Unicode 17.0.0 extended grapheme clusters (UAX #29 rev. 47, GB1–GB999).
//! Offsets are UTF-8 bytes. Only GB9c, GB11 and GB12/13 need left context.

use crate::grapheme_data::RUNS;

// Packing is shared with unicode/generate.py.
const GCB: u8 = 15;
const CR: u8 = 1;
const LF: u8 = 2;
const CONTROL: u8 = 3;
const EXTEND: u8 = 4;
const ZWJ: u8 = 5;
const RI: u8 = 6;
const PREPEND: u8 = 7;
const SPACING_MARK: u8 = 8;
const L: u8 = 9;
const V: u8 = 10;
const T: u8 = 11;
const LV: u8 = 12;
const LVT: u8 = 13;
const PICTOGRAPH: u8 = 16;
const INCB: u8 = 96;
const CONSONANT: u8 = 32;
const MARK: u8 = 64;
const LINKER: u8 = 96;

fn props(c: char) -> u8 {
    let cp = c as u32;
    match cp {
        0x20..=0x7e => 0,
        0xac00..=0xd7a3 => {
            if (cp - 0xac00).is_multiple_of(28) {
                LV
            } else {
                LVT
            }
        }
        _ => RUNS[RUNS.partition_point(|&entry| entry >> 8 <= cp) - 1] as u8,
    }
}

/// Is there a break just before `right`? `prefix` starts at a known boundary.
fn breaks(prefix: &str, right: char) -> bool {
    let mut left = prefix.chars().rev().map(props);
    let Some(last) = left.next() else { return true };
    let next = props(right);
    match (last & GCB, next & GCB) {
        (CR, LF) => false, // GB3
        (CR | LF | CONTROL, _) | (_, CR | LF | CONTROL) => true, // GB4/5
        (L, L | V | LV | LVT) | (LV | V, V | T) | (LVT | T, T) => false, // GB6–8
        (_, EXTEND | ZWJ | SPACING_MARK) | (PREPEND, _) => false, // GB9–9b
        _ if next & INCB == CONSONANT && matches!(last & INCB, LINKER | MARK) => {
            // GB9c: a consonant followed by marks containing at least one linker.
            let mut linked = last & INCB == LINKER;
            for prev in left {
                match prev & INCB {
                    MARK => continue,
                    LINKER => linked = true,
                    CONSONANT => return !linked,
                    _ => break,
                }
            }
            true
        }
        (ZWJ, _) if next & PICTOGRAPH != 0 => {
            // GB11: extended pictograph, zero or more Extend, ZWJ, pictograph.
            !left.find(|p| p & GCB != EXTEND).is_some_and(|p| p & PICTOGRAPH != 0)
        }
        (RI, RI) => left.take_while(|p| p & GCB == RI).count() % 2 == 1, // GB12/13
        _ => true,
    }
}

/// 迭代默认扩展字素簇。每个元素借用原文，不分配内存。
pub fn graphemes(mut text: &str) -> impl Iterator<Item = &str> {
    core::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let end = text
            .char_indices()
            .skip(1)
            .find(|&(i, c)| breaks(&text[..i], c))
            .map_or(text.len(), |(i, _)| i);
        let (cluster, rest) = text.split_at(end);
        text = rest;
        Some(cluster)
    })
}

pub(crate) fn is_boundary(text: &str, pos: usize) -> bool {
    if pos > text.len() {
        return false;
    }
    text.is_char_boundary(pos)
        && text[pos..].chars().next().is_none_or(|c| breaks(&text[..pos], c))
}

pub(crate) fn floor(text: &str, pos: usize) -> usize {
    let mut p = text.floor_char_boundary(pos.min(text.len()));
    while !is_boundary(text, p) {
        p = text.floor_char_boundary(p - 1);
    }
    p
}

pub(crate) fn ceil(text: &str, pos: usize) -> usize {
    let mut p = text.ceil_char_boundary(pos.min(text.len()));
    while !is_boundary(text, p) {
        p = text.ceil_char_boundary(p + 1);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_17_conformance_stream_and_random_access() {
        let mut cases = 0;
        for line in include_str!("../unicode/GraphemeBreakTest.txt").lines() {
            if line.starts_with('#') {
                continue;
            }
            let mut text = String::new();
            let mut expected = Vec::new();
            for token in line.split_whitespace() {
                match token {
                    "÷" => expected.push(text.len()),
                    "×" => (),
                    hex => text.push(char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap()),
                }
            }
            let mut actual = vec![0];
            for cluster in graphemes(&text) {
                actual.push(actual.last().unwrap() + cluster.len());
            }
            assert_eq!(actual, expected, "{line}");
            for i in 0..=text.len() {
                assert_eq!(is_boundary(&text, i), expected.contains(&i), "{line} @{i}");
                assert_eq!(floor(&text, i), *expected.iter().rfind(|&&p| p <= i).unwrap());
                assert_eq!(ceil(&text, i), *expected.iter().find(|&&p| p >= i).unwrap());
            }
            cases += 1;
        }
        assert_eq!(cases, 766);
    }
}

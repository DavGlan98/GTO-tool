//! Hand ranges in standard notation.
//!
//! Supported, comma separated, each optionally followed by `:weight`:
//! `AA` `AKs` `AKo` `AK` (pairs, suited, offsuit, both), `QQ+` `ATs+`
//! (and better), `QQ-99` `A5s-A2s` (spans), and exact combos like `AsKs`.
//! Later entries override earlier ones, so `AA,AsAh:0` removes one combo.

use std::collections::BTreeMap;

use super::cards::{Card, parse_rank, parse_suit, rank_char};

/// Two hole cards, higher card first.
pub type Hand = [Card; 2];

pub fn make_hand(a: Card, b: Card) -> Hand {
    if a > b { [a, b] } else { [b, a] }
}

/// The weight (0 to 1) of each hand in the range.
#[derive(Clone, Debug, Default)]
pub struct Range {
    pub weights: BTreeMap<Hand, f64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Pair,
    Suited,
    Offsuit,
    Any,
}

/// A hand class like "AKs": ranks high and low, and its kind.
#[derive(Clone, Copy)]
struct Class {
    high: u8,
    low: u8,
    kind: Kind,
}

impl Range {
    pub fn parse(text: &str) -> Result<Range, String> {
        let mut range = Range::default();
        for token in text.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            let (body, weight) = match token.split_once(':') {
                Some((b, w)) => (b.trim(), w.trim().parse::<f64>().map_err(|_| format!("Bad weight in {token}"))?),
                None => (token, 1.0),
            };
            if !(0.0..=1.0).contains(&weight) {
                return Err(format!("Weight must be between 0 and 1: {token}"));
            }
            for hand in expand(body)? {
                range.weights.insert(hand, weight);
            }
        }
        range.weights.retain(|_, w| *w > 0.0);
        Ok(range)
    }
}

fn expand(body: &str) -> Result<Vec<Hand>, String> {
    let chars: Vec<char> = body.chars().collect();
    // An exact combo such as "AsKs".
    if chars.len() == 4 && parse_suit(chars[1]).is_ok() && parse_suit(chars[3]).is_ok() {
        let a = parse_rank(chars[0])? * 4 + parse_suit(chars[1])?;
        let b = parse_rank(chars[2])? * 4 + parse_suit(chars[3])?;
        if a == b {
            return Err(format!("Same card twice: {body}"));
        }
        return Ok(vec![make_hand(a, b)]);
    }

    let classes = if let Some((from, to)) = body.split_once('-') {
        let (a, b) = (parse_class(from)?, parse_class(to)?);
        if a.kind != b.kind {
            return Err(format!("Both ends of a span must be the same kind: {body}"));
        }
        if a.kind == Kind::Pair {
            let (lo, hi) = (a.high.min(b.high), a.high.max(b.high));
            (lo..=hi).map(|r| Class { high: r, low: r, kind: Kind::Pair }).collect()
        } else {
            if a.high != b.high {
                return Err(format!("A span must keep its first card: {body}"));
            }
            let (lo, hi) = (a.low.min(b.low), a.low.max(b.low));
            (lo..=hi).map(|r| Class { high: a.high, low: r, kind: a.kind }).collect()
        }
    } else if let Some(base) = body.strip_suffix('+') {
        let c = parse_class(base)?;
        if c.kind == Kind::Pair {
            (c.high..13).map(|r| Class { high: r, low: r, kind: Kind::Pair }).collect()
        } else {
            (c.low..c.high).map(|r| Class { high: c.high, low: r, kind: c.kind }).collect()
        }
    } else {
        vec![parse_class(body)?]
    };

    Ok(classes.into_iter().flat_map(combos).collect())
}

fn parse_class(text: &str) -> Result<Class, String> {
    let chars: Vec<char> = text.trim().chars().collect();
    if chars.len() < 2 || chars.len() > 3 {
        return Err(format!("Bad hand: {text}"));
    }
    let (a, b) = (parse_rank(chars[0])?, parse_rank(chars[1])?);
    let (high, low) = (a.max(b), a.min(b));
    let kind = match (high == low, chars.get(2).map(|c| c.to_ascii_lowercase())) {
        (true, None) => Kind::Pair,
        (true, Some(_)) => return Err(format!("A pair cannot be suited or offsuit: {text}")),
        (false, None) => Kind::Any,
        (false, Some('s')) => Kind::Suited,
        (false, Some('o')) => Kind::Offsuit,
        _ => return Err(format!("Bad hand: {text}")),
    };
    Ok(Class { high, low, kind })
}

fn combos(class: Class) -> Vec<Hand> {
    let mut hands = Vec::new();
    for s1 in 0..4 {
        for s2 in 0..4 {
            let keep = match class.kind {
                Kind::Pair => s1 < s2,
                Kind::Suited => s1 == s2,
                Kind::Offsuit => s1 != s2,
                Kind::Any => true,
            };
            if keep {
                hands.push(make_hand(class.high * 4 + s1, class.low * 4 + s2));
            }
        }
    }
    hands
}

/// The class a hand belongs to, such as "AKs", "AKo" or "QQ".
pub fn class_name(hand: Hand) -> String {
    let (h, l) = (hand[0] / 4, hand[1] / 4);
    let suffix = if h == l {
        ""
    } else if hand[0] % 4 == hand[1] % 4 {
        "s"
    } else {
        "o"
    };
    format!("{}{}{suffix}", rank_char(h), rank_char(l))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holdem::cards::parse_cards;

    fn count(text: &str) -> usize {
        Range::parse(text).unwrap().weights.len()
    }

    #[test]
    fn combo_counts() {
        assert_eq!(count("AA"), 6);
        assert_eq!(count("AKs"), 4);
        assert_eq!(count("AKo"), 12);
        assert_eq!(count("AK"), 16);
        assert_eq!(count("QQ+"), 18);
        assert_eq!(count("22-44"), 18);
        assert_eq!(count("ATs+"), 16);
        assert_eq!(count("A5s-A2s"), 16);
        assert_eq!(count("AsKs, AA"), 7);
        assert_eq!(count("AA, AsAh:0"), 5);
        assert_eq!(count("AA,AA"), 6);
    }

    #[test]
    fn weights_and_errors() {
        let r = Range::parse("KK:0.5").unwrap();
        assert!(r.weights.values().all(|&w| w == 0.5));
        for bad in ["AAs", "AKx", "A5s-K2s", "QQ-AKs", "AA:2", "Z9"] {
            assert!(Range::parse(bad).is_err(), "{bad} should not parse");
        }
    }

    #[test]
    fn class_names() {
        let hand = |t: &str| {
            let c = parse_cards(t).unwrap();
            make_hand(c[0], c[1])
        };
        assert_eq!(class_name(hand("KsAs")), "AKs");
        assert_eq!(class_name(hand("AsKd")), "AKo");
        assert_eq!(class_name(hand("7h7c")), "77");
    }
}

//! Cards, parsing, and the hand evaluator.
//!
//! A card is a number 0..52: `rank * 4 + suit`, with ranks 0..13 meaning
//! 2..A and suits c, d, h, s.

pub type Card = u8;

const RANK_CHARS: &[u8; 13] = b"23456789TJQKA";
const SUIT_CHARS: &[u8; 4] = b"cdhs";

pub fn rank(card: Card) -> u8 {
    card / 4
}

pub fn suit(card: Card) -> u8 {
    card % 4
}

pub fn rank_char(rank: u8) -> char {
    RANK_CHARS[rank as usize] as char
}

pub fn parse_rank(c: char) -> Result<u8, String> {
    RANK_CHARS
        .iter()
        .position(|&r| r as char == c.to_ascii_uppercase())
        .map(|r| r as u8)
        .ok_or(format!("Bad rank: {c}"))
}

pub fn parse_suit(c: char) -> Result<u8, String> {
    SUIT_CHARS
        .iter()
        .position(|&s| s as char == c.to_ascii_lowercase())
        .map(|s| s as u8)
        .ok_or(format!("Bad suit: {c}"))
}

/// Parses cards written together or apart: "Ks7d2c", "Ks 7d 2c", "Ks,7d".
pub fn parse_cards(text: &str) -> Result<Vec<Card>, String> {
    let chars: Vec<char> = text.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if chars.len() % 2 != 0 {
        return Err(format!("Bad cards: {text}"));
    }
    let cards: Vec<Card> = chars
        .chunks(2)
        .map(|p| Ok(parse_rank(p[0])? * 4 + parse_suit(p[1])?))
        .collect::<Result<_, String>>()?;
    for (i, c) in cards.iter().enumerate() {
        if cards[..i].contains(c) {
            return Err(format!("Duplicate card: {}", card_name(*c)));
        }
    }
    Ok(cards)
}

pub fn card_name(card: Card) -> String {
    format!("{}{}", rank_char(rank(card)), SUIT_CHARS[suit(card) as usize] as char)
}

/// Strength of exactly five cards; a higher number is a better hand.
///
/// The top bits hold the category (8 = straight flush down to 0 = high card)
/// and the low 20 bits the ranks that break ties, most important first.
pub fn eval5(cards: &[Card; 5]) -> u32 {
    let mut counts = [0u8; 13];
    for &c in cards {
        counts[rank(c) as usize] += 1;
    }
    let flush = cards.iter().all(|&c| suit(c) == suit(cards[0]));

    // Ranks ordered by how many times they appear, then by rank.
    let mut groups: Vec<(u8, u8)> =
        (0..13u8).filter(|&r| counts[r as usize] > 0).map(|r| (counts[r as usize], r)).collect();
    groups.sort_unstable_by(|a, b| b.cmp(a));

    let straight_high = if groups.len() == 5 {
        let ranks: Vec<u8> = groups.iter().map(|g| g.1).collect();
        if ranks[0] - ranks[4] == 4 {
            Some(ranks[0])
        } else if ranks == [12, 3, 2, 1, 0] {
            Some(3) // A-2-3-4-5: the five is the high card
        } else {
            None
        }
    } else {
        None
    };

    let kickers = groups.iter().fold(0u32, |acc, g| (acc << 4) | g.1 as u32);
    let (category, tiebreak) = match (straight_high, flush, groups[0].0, groups.get(1).map(|g| g.0)) {
        (Some(high), true, _, _) => (8, high as u32),
        (_, _, 4, _) => (7, kickers),
        (_, _, 3, Some(2)) => (6, kickers),
        (_, true, _, _) => (5, kickers),
        (Some(high), false, _, _) => (4, high as u32),
        (_, _, 3, _) => (3, kickers),
        (_, _, 2, Some(2)) => (2, kickers),
        (_, _, 2, _) => (1, kickers),
        _ => (0, kickers),
    };
    (category << 20) | tiebreak
}

/// Strength of the best five-card hand among `cards` (at least five).
pub fn eval_best(cards: &[Card]) -> u32 {
    let n = cards.len();
    assert!(n >= 5, "need at least five cards");
    let mut best = 0;
    for a in 0..n {
        for b in a + 1..n {
            for c in b + 1..n {
                for d in c + 1..n {
                    for e in d + 1..n {
                        best = best.max(eval5(&[cards[a], cards[b], cards[c], cards[d], cards[e]]));
                    }
                }
            }
        }
    }
    best
}

/// The same strength as `eval_best` for 5 to 7 cards, read straight from
/// rank counts and per-suit rank bits instead of trying every five-card
/// hand. Flop spots need it for thousands of final boards.
pub fn eval_fast(cards: &[Card]) -> u32 {
    let mut counts = [0u8; 13];
    let mut suits = [0u16; 4];
    for &c in cards {
        counts[rank(c) as usize] += 1;
        suits[suit(c) as usize] |= 1 << rank(c);
    }
    let all = suits[0] | suits[1] | suits[2] | suits[3];
    // Ranks from the highest down, keeping those with `count` copies or more.
    let ranks_with = |min: u8| (0..13u32).rev().filter(move |&r| counts[r as usize] >= min);
    // The top `n` ranks in `mask`, leaving out `skip` ranks, packed 4 bits each.
    let top = |mask: u16, n: usize, skip: &[u32]| {
        (0..13u32).rev().filter(|&r| mask & (1 << r) != 0 && !skip.contains(&r)).take(n).fold(0u32, |acc, r| (acc << 4) | r)
    };
    let flush = suits.iter().copied().find(|m| m.count_ones() >= 5);

    if let Some(high) = flush.and_then(straight_high) {
        return (8 << 20) | high;
    }
    if let Some(q) = ranks_with(4).next() {
        return (7 << 20) | (q << 4) | top(all, 1, &[q]);
    }
    let mut trips = ranks_with(3);
    if let Some(t) = trips.next() {
        // The best other rank with two or more cards completes a full house.
        if let Some(p) = ranks_with(2).find(|&r| r != t) {
            return (6 << 20) | (t << 4) | p;
        }
    }
    if let Some(mask) = flush {
        return (5 << 20) | top(mask, 5, &[]);
    }
    if let Some(high) = straight_high(all) {
        return (4 << 20) | high;
    }
    if let Some(t) = ranks_with(3).next() {
        return (3 << 20) | (t << 8) | top(all, 2, &[t]);
    }
    let mut pairs = ranks_with(2);
    match (pairs.next(), pairs.next()) {
        (Some(p1), Some(p2)) => (2 << 20) | (p1 << 8) | (p2 << 4) | top(all, 1, &[p1, p2]),
        (Some(p), None) => (1 << 20) | (p << 12) | top(all, 3, &[p]),
        _ => top(all, 5, &[]),
    }
}

/// The highest straight in a set of ranks, by its top card (3 for A-2-3-4-5).
fn straight_high(mask: u16) -> Option<u32> {
    (4..13u32).rev().find(|&high| (mask >> (high - 4)) & 0x1F == 0x1F).or_else(|| (mask & 0x100F == 0x100F).then_some(3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(text: &str) -> u32 {
        eval_best(&parse_cards(text).unwrap())
    }

    /// The fast evaluator agrees with trying every five-card hand.
    #[test]
    fn fast_evaluation_matches_best_five() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for n in [5, 6, 7] {
            for _ in 0..200_000 / n {
                let mut cards = Vec::with_capacity(n);
                while cards.len() < n {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let c = (seed % 52) as Card;
                    if !cards.contains(&c) {
                        cards.push(c);
                    }
                }
                assert_eq!(eval_fast(&cards), eval_best(&cards), "{:?}", cards.iter().map(|&c| card_name(c)).collect::<Vec<_>>());
            }
        }
        // Rare hands, by hand: straight flushes, the wheel, quads, two trips.
        for text in ["As Ks Qs Js Ts 2c 3d", "5h 4h 3h 2h Ah Kd Kc", "Ac 2d 3h 4s 5c Kd Qh", "9c 9d 9h 9s Ac Ad Ah", "8c 8d 8h 7c 7d 7h 2s", "Ac Kc Qc Jc 9c 8c 7c", "6c 5d 4h 3s 2c Ac Ad"] {
            let cards = parse_cards(text).unwrap();
            assert_eq!(eval_fast(&cards), eval_best(&cards), "{text}");
        }
    }

    #[test]
    fn parses_and_names_cards() {
        let cards = parse_cards("As 2c, Td").unwrap();
        let names: Vec<String> = cards.into_iter().map(card_name).collect();
        assert_eq!(names, ["As", "2c", "Td"]);
        assert!(parse_cards("AsAs").is_err());
        assert!(parse_cards("Ax").is_err());
    }

    #[test]
    fn categories_rank_in_order() {
        let ladder = [
            "2c 4d 6h 8s Tc", // high card
            "2c 2d 6h 8s Tc", // pair
            "2c 2d 6h 6s Tc", // two pair
            "2c 2d 2h 8s Tc", // trips
            "Ac 2d 3h 4s 5c", // wheel straight
            "2c 3d 4h 5s 6c", // six-high straight
            "Ac Kd Qh Js Tc", // broadway
            "2c 4c 6c 8c Tc", // flush
            "2c 2d 2h 8s 8c", // full house
            "2c 2d 2h 2s Tc", // quads
            "Ac 2c 3c 4c 5c", // steel wheel
            "Ac Kc Qc Jc Tc", // royal flush
        ];
        for pair in ladder.windows(2) {
            assert!(eval(pair[0]) < eval(pair[1]), "{} should lose to {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn kickers_and_ties() {
        assert!(eval("Ac Ad 9h 5s 3c") > eval("Ac Ad 8h 7s 6c"));
        assert!(eval("Kc Kd 4h 4s Ac") > eval("Qc Qd Jh Js Ac"));
        assert_eq!(eval("Ac Kd 9h 5s 3c"), eval("Ad Kh 9s 5c 3d"));
    }

    #[test]
    fn best_five_of_seven() {
        // Board plays: both make the same broadway straight.
        assert_eq!(eval("Ac Kd Qh Js Tc 2d 3h"), eval("Ac Kd Qh Js Tc 4d 5h"));
        // Flush beats the straight also available.
        assert_eq!(eval("9h 8h 7h 6c 5h 2h Kd") >> 20, 5);
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(text: &str) -> u32 {
        eval_best(&parse_cards(text).unwrap())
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

//! Leduc hold'em: a small poker game with the structure of real hold'em.
//!
//! Six cards: J, Q, K in two suits. Each player antes 1 and gets one private
//! card. Two betting rounds; between them one public board card is dealt.
//! Bets are fixed at 2 in round 1 and 4 in round 2, with at most two raises
//! (a bet and a raise) per round. Player 0 acts first in both rounds. At
//! showdown a player whose card pairs the board wins; otherwise the higher
//! card wins, and equal ranks split the pot.
//!
//! New compared to Kuhn: a chance node in the middle of the game, a public
//! card, two streets, folds with different pot sizes, and split pots.
//!
//! Suits never matter, so information sets use ranks only. This is "suit
//! isomorphism": the 936 information sets of the full game collapse to 288
//! without losing anything. The same trick is essential for hold'em.

use crate::game::{Game, NodeKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeducAction {
    /// Chance deals private cards: (player 0's card, player 1's card).
    Deal(u8, u8),
    /// Chance deals the public board card.
    Board(u8),
    Fold,
    /// Check, or call when facing a bet.
    Call,
    /// Bet, or raise when facing a bet.
    Raise,
}

/// Cards are 0..6; rank is `card / 2` (J, Q, K) and suit is `card % 2`.
#[derive(Clone, Debug)]
pub struct LeducState {
    cards: Option<[u8; 2]>,
    board: Option<u8>,
    rounds: [Vec<LeducAction>; 2],
    round: usize,
    /// Chips each player has put in the pot, antes included.
    committed: [i32; 2],
    folded: Option<usize>,
}

pub struct Leduc;

const RANK_NAMES: [char; 3] = ['J', 'Q', 'K'];
const MAX_RAISES: usize = 2;

fn rank(card: u8) -> u8 {
    card / 2
}

impl LeducState {
    fn history(&self) -> &[LeducAction] {
        &self.rounds[self.round]
    }

    fn to_act(&self) -> usize {
        self.history().len() % 2
    }

    fn facing_bet(&self) -> bool {
        let me = self.to_act();
        self.committed[1 - me] > self.committed[me]
    }

    /// A round ends on a call, unless it was the opening check.
    fn round_complete(&self) -> bool {
        let h = self.history();
        h.len() >= 2 && h.last() == Some(&LeducAction::Call)
    }

    fn raise_size(&self) -> i32 {
        if self.round == 0 { 2 } else { 4 }
    }

    fn hand_strength(&self, player: usize) -> u8 {
        let card = rank(self.cards.expect("dealt")[player]);
        let board = rank(self.board.expect("board dealt"));
        if card == board { 10 + card } else { card }
    }
}

impl Game for Leduc {
    type State = LeducState;
    type Action = LeducAction;

    fn root(&self) -> LeducState {
        LeducState {
            cards: None,
            board: None,
            rounds: [Vec::new(), Vec::new()],
            round: 0,
            committed: [1, 1],
            folded: None,
        }
    }

    fn node_kind(&self, s: &LeducState) -> NodeKind {
        if s.cards.is_none() {
            NodeKind::Chance
        } else if s.folded.is_some() {
            NodeKind::Terminal
        } else if s.round_complete() {
            if s.round == 0 { NodeKind::Chance } else { NodeKind::Terminal }
        } else {
            NodeKind::Player(s.to_act())
        }
    }

    fn payoff(&self, s: &LeducState) -> f64 {
        let won = match s.folded {
            Some(0) => -s.committed[0],
            Some(_) => s.committed[1],
            None => {
                // Bets are matched at showdown, so the pot is split evenly.
                let (a, b) = (s.hand_strength(0), s.hand_strength(1));
                match a.cmp(&b) {
                    std::cmp::Ordering::Greater => s.committed[1],
                    std::cmp::Ordering::Less => -s.committed[0],
                    std::cmp::Ordering::Equal => 0,
                }
            }
        };
        won as f64
    }

    fn chance_outcomes(&self, s: &LeducState) -> Vec<(LeducAction, f64)> {
        match s.cards {
            None => {
                let mut deals = Vec::new();
                for a in 0..6 {
                    for b in 0..6 {
                        if a != b {
                            deals.push((LeducAction::Deal(a, b), 1.0 / 30.0));
                        }
                    }
                }
                deals
            }
            Some([a, b]) => (0..6)
                .filter(|&c| c != a && c != b)
                .map(|c| (LeducAction::Board(c), 0.25))
                .collect(),
        }
    }

    fn actions(&self, s: &LeducState) -> Vec<LeducAction> {
        let raises = s.history().iter().filter(|&&a| a == LeducAction::Raise).count();
        let mut actions = Vec::with_capacity(3);
        if s.facing_bet() {
            actions.push(LeducAction::Fold);
        }
        actions.push(LeducAction::Call);
        if raises < MAX_RAISES {
            actions.push(LeducAction::Raise);
        }
        actions
    }

    fn next(&self, s: &LeducState, a: LeducAction) -> LeducState {
        let mut n = s.clone();
        match a {
            LeducAction::Deal(c0, c1) => n.cards = Some([c0, c1]),
            LeducAction::Board(c) => {
                n.board = Some(c);
                n.round = 1;
            }
            LeducAction::Fold => {
                n.folded = Some(s.to_act());
                n.rounds[n.round].push(a);
            }
            LeducAction::Call => {
                let me = s.to_act();
                n.committed[me] = n.committed[1 - me];
                n.rounds[n.round].push(a);
            }
            LeducAction::Raise => {
                let me = s.to_act();
                n.committed[me] = n.committed[1 - me] + s.raise_size();
                n.rounds[n.round].push(a);
            }
        }
        n
    }

    /// For example "KQ:rc/r" means "I hold a King, the board is a Queen; round
    /// 1 went bet-call, and round 2 opened with a bet".
    fn info_set(&self, s: &LeducState) -> String {
        let me = s.to_act();
        let card = RANK_NAMES[rank(s.cards.expect("dealt")[me]) as usize];
        let encode = |h: &[LeducAction]| -> String {
            h.iter()
                .map(|a| match a {
                    LeducAction::Call => 'c',
                    LeducAction::Raise => 'r',
                    _ => '?',
                })
                .collect()
        };
        match s.board {
            None => format!("{card}:{}", encode(&s.rounds[0])),
            Some(b) => format!(
                "{card}{}:{}/{}",
                RANK_NAMES[rank(b) as usize],
                encode(&s.rounds[0]),
                encode(&s.rounds[1])
            ),
        }
    }

    fn action_label(&self, s: &LeducState, a: LeducAction) -> String {
        let label = match (a, s.facing_bet()) {
            (LeducAction::Fold, _) => "Fold",
            (LeducAction::Call, false) => "Check",
            (LeducAction::Call, true) => "Call",
            (LeducAction::Raise, false) => "Bet",
            (LeducAction::Raise, true) => "Raise",
            (LeducAction::Deal(..) | LeducAction::Board(_), _) => "Deal",
        };
        label.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cfr::{Solver, Variant};
    use crate::exploit::{expected_value, exploitability};
    use LeducAction::*;

    /// Player 0's equilibrium value, as published for Leduc hold'em.
    const GAME_VALUE: f64 = -0.0856;

    fn play(actions: &[LeducAction]) -> LeducState {
        actions.iter().fold(Leduc.root(), |s, &a| Leduc.next(&s, a))
    }

    #[test]
    fn fold_loses_what_was_put_in() {
        // P0 bets 2 (has 3 in), P1 raises to 5, P0 folds: P0 loses 3.
        let s = play(&[Deal(0, 4), Raise, Raise, Fold]);
        assert_eq!(Leduc.node_kind(&s), NodeKind::Terminal);
        assert_eq!(Leduc.payoff(&s), -3.0);
    }

    #[test]
    fn pair_beats_high_card_and_equal_ranks_split() {
        // P0 has J (card 0), P1 has K (card 4), board J (card 1): P0 pairs.
        // Round 1 check-check, round 2 bet-call: 1 + 4 each.
        let s = play(&[Deal(0, 4), Call, Call, Board(1), Raise, Call]);
        assert_eq!(Leduc.node_kind(&s), NodeKind::Terminal);
        assert_eq!(Leduc.payoff(&s), 5.0);

        // Both hold a Queen (cards 2 and 3): split.
        let s = play(&[Deal(2, 3), Call, Call, Board(0), Call, Call]);
        assert_eq!(Leduc.payoff(&s), 0.0);
    }

    #[test]
    fn raises_are_capped_per_round() {
        let s = play(&[Deal(0, 4), Raise, Raise]);
        assert_eq!(Leduc.actions(&s), vec![Fold, Call]);
        // A new round resets the cap.
        let s = play(&[Deal(0, 4), Raise, Raise, Call, Board(2)]);
        assert_eq!(Leduc.actions(&s), vec![Call, Raise]);
    }

    #[test]
    fn suit_isomorphism_gives_288_info_sets() {
        let mut solver = Solver::new(&Leduc, Variant::CfrPlus);
        solver.run(1);
        assert_eq!(solver.average_profile().len(), 288);
    }

    #[test]
    fn cfr_plus_converges_to_equilibrium() {
        let mut solver = Solver::new(&Leduc, Variant::CfrPlus);
        solver.run(2_000);
        let p = solver.average_profile();
        let exploit = exploitability(&Leduc, &p);
        assert!(exploit < 2e-3, "exploitability {exploit}");
        let value = expected_value(&Leduc, &p);
        assert!((value - GAME_VALUE).abs() < 2e-3, "value {value}");
    }
}

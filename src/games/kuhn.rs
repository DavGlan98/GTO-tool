//! Kuhn poker: the smallest real poker game, and the standard first test for
//! a CFR solver because its equilibrium is known exactly.
//!
//! Three cards (J, Q, K). Each player antes 1 and gets one card. Player 0
//! checks or bets 1; facing a bet, a player folds or calls. If player 0
//! checks, player 1 may check (showdown) or bet. The higher card wins at
//! showdown.
//!
//! Known equilibrium (player 0's value is -1/18 per hand):
//! - Player 0 bets J with some frequency a in [0, 1/3], bets K with 3a, never
//!   bets Q, and after check-bet calls with Q at a + 1/3.
//! - Player 1 bets J after a check 1/3 of the time and calls a bet with Q 1/3
//!   of the time. This part is unique.

use crate::game::{Game, NodeKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KuhnAction {
    /// Chance deals cards: (player 0's card, player 1's card).
    Deal(u8, u8),
    /// Check, or fold when facing a bet.
    Pass,
    /// Bet, or call when facing a bet.
    Bet,
}

#[derive(Clone, Debug)]
pub struct KuhnState {
    cards: Option<[u8; 2]>,
    history: Vec<KuhnAction>,
}

pub struct Kuhn;

const CARD_NAMES: [char; 3] = ['J', 'Q', 'K'];

impl KuhnState {
    fn facing_bet(&self) -> bool {
        self.history.last() == Some(&KuhnAction::Bet)
    }

    fn is_terminal(&self) -> bool {
        use KuhnAction::*;
        matches!(
            self.history.as_slice(),
            [Pass, Pass] | [Bet, Pass] | [Bet, Bet] | [Pass, Bet, Pass] | [Pass, Bet, Bet]
        )
    }
}

impl Game for Kuhn {
    type State = KuhnState;
    type Action = KuhnAction;

    fn root(&self) -> KuhnState {
        KuhnState { cards: None, history: Vec::new() }
    }

    fn node_kind(&self, s: &KuhnState) -> NodeKind {
        if s.cards.is_none() {
            NodeKind::Chance
        } else if s.is_terminal() {
            NodeKind::Terminal
        } else {
            NodeKind::Player(s.history.len() % 2)
        }
    }

    fn payoff(&self, s: &KuhnState) -> f64 {
        use KuhnAction::*;
        let [c0, c1] = s.cards.expect("terminal states have cards");
        let showdown = if c0 > c1 { 1.0 } else { -1.0 };
        match s.history.as_slice() {
            [Pass, Pass] => showdown,
            [Bet, Pass] => 1.0,
            [Pass, Bet, Pass] => -1.0,
            [Bet, Bet] | [Pass, Bet, Bet] => 2.0 * showdown,
            h => panic!("not a terminal history: {h:?}"),
        }
    }

    fn chance_outcomes(&self, _: &KuhnState) -> Vec<(KuhnAction, f64)> {
        let mut deals = Vec::new();
        for a in 0..3 {
            for b in 0..3 {
                if a != b {
                    deals.push((KuhnAction::Deal(a, b), 1.0 / 6.0));
                }
            }
        }
        deals
    }

    fn actions(&self, _: &KuhnState) -> Vec<KuhnAction> {
        vec![KuhnAction::Pass, KuhnAction::Bet]
    }

    fn next(&self, s: &KuhnState, a: KuhnAction) -> KuhnState {
        let mut n = s.clone();
        match a {
            KuhnAction::Deal(c0, c1) => n.cards = Some([c0, c1]),
            _ => n.history.push(a),
        }
        n
    }

    /// For example "K:pb" means "I hold the King; I checked and was bet into".
    fn info_set(&self, s: &KuhnState) -> String {
        let player = s.history.len() % 2;
        let card = CARD_NAMES[s.cards.expect("dealt")[player] as usize];
        let history: String = s
            .history
            .iter()
            .map(|a| if *a == KuhnAction::Bet { 'b' } else { 'p' })
            .collect();
        format!("{card}:{history}")
    }

    fn action_label(&self, s: &KuhnState, a: KuhnAction) -> String {
        let label = match (a, s.facing_bet()) {
            (KuhnAction::Pass, false) => "Check",
            (KuhnAction::Pass, true) => "Fold",
            (KuhnAction::Bet, false) => "Bet",
            (KuhnAction::Bet, true) => "Call",
            (KuhnAction::Deal(..), _) => "Deal",
        };
        label.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cfr::{Solver, Variant};
    use crate::exploit::{expected_value, exploitability};
    use crate::game::{InfoSetStrategy, Profile};

    const GAME_VALUE: f64 = -1.0 / 18.0;

    /// The analytic equilibrium, with player 0 bluffing J at frequency `alpha`.
    /// Each entry is the probability of the aggressive action (bet or call).
    fn known_equilibrium(alpha: f64) -> Profile {
        let aggressive = [
            ("J:", alpha),
            ("Q:", 0.0),
            ("K:", 3.0 * alpha),
            ("J:pb", 0.0),
            ("Q:pb", alpha + 1.0 / 3.0),
            ("K:pb", 1.0),
            ("J:p", 1.0 / 3.0),
            ("Q:p", 0.0),
            ("K:p", 1.0),
            ("J:b", 0.0),
            ("Q:b", 1.0 / 3.0),
            ("K:b", 1.0),
        ];
        aggressive
            .iter()
            .map(|&(key, x)| {
                let s = InfoSetStrategy { actions: vec![], probs: vec![1.0 - x, x] };
                (key.to_string(), s)
            })
            .collect()
    }

    fn aggressive_freq(profile: &Profile, key: &str) -> f64 {
        profile[key].probs[1]
    }

    #[test]
    fn known_equilibrium_is_unexploitable() {
        // Checks the exploitability code independently of the solver.
        for alpha in [0.0, 0.1, 1.0 / 3.0] {
            let eq = known_equilibrium(alpha);
            assert!(exploitability(&Kuhn, &eq) < 1e-12, "alpha {alpha}");
            assert!((expected_value(&Kuhn, &eq) - GAME_VALUE).abs() < 1e-12);
        }
    }

    #[test]
    fn non_equilibrium_is_exploitable() {
        let mut p = known_equilibrium(0.1);
        p.get_mut("Q:b").unwrap().probs = vec![0.0, 1.0]; // always call with Q
        assert!(exploitability(&Kuhn, &p) > 0.01);
    }

    #[test]
    fn cfr_plus_converges_to_equilibrium() {
        let mut solver = Solver::new(&Kuhn, Variant::CfrPlus);
        solver.run(20_000);
        let p = solver.average_profile();

        assert!(exploitability(&Kuhn, &p) < 1e-3);
        assert!((expected_value(&Kuhn, &p) - GAME_VALUE).abs() < 1e-3);

        // Player 1's equilibrium strategy is unique.
        let tol = 0.02;
        assert!((aggressive_freq(&p, "J:p") - 1.0 / 3.0).abs() < tol);
        assert!((aggressive_freq(&p, "Q:b") - 1.0 / 3.0).abs() < tol);
        assert!(aggressive_freq(&p, "K:b") > 1.0 - tol);
        assert!(aggressive_freq(&p, "J:b") < tol);

        // Player 0's strategy is a family; check that it is consistent with it.
        let alpha = aggressive_freq(&p, "J:");
        assert!(alpha <= 1.0 / 3.0 + tol);
        assert!((aggressive_freq(&p, "K:") - 3.0 * alpha).abs() < 3.0 * tol);
        assert!((aggressive_freq(&p, "Q:pb") - (alpha + 1.0 / 3.0)).abs() < tol);
        assert!(aggressive_freq(&p, "Q:") < tol);
    }

    #[test]
    fn vanilla_cfr_converges() {
        let mut solver = Solver::new(&Kuhn, Variant::Vanilla);
        solver.run(20_000);
        assert!(exploitability(&Kuhn, &solver.average_profile()) < 5e-3);
    }
}

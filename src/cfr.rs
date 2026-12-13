//! Counterfactual Regret Minimization: the algorithm that computes GTO.
//!
//! Each iteration walks the whole game tree once per player. At every
//! decision it asks "how much better would each action have done than what I
//! actually played?" (the regret) and shifts the strategy toward actions with
//! positive regret. The *average* strategy over all iterations converges to a
//! Nash equilibrium. No human input is involved.

use std::collections::HashMap;

use crate::game::{Game, InfoSetStrategy, NodeKind, Profile, utility};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// The original algorithm (Zinkevich et al., 2007).
    Vanilla,
    /// CFR+ (Tammelin, 2014): regrets are floored at zero and later
    /// iterations count more in the average. Converges much faster.
    CfrPlus,
}

struct Node {
    labels: Vec<String>,
    regret: Vec<f64>,
    /// Regret gathered during the current pass, applied when it ends, so the
    /// strategy stays fixed while an information set is visited once for
    /// each card the opponent might hold.
    pending_regret: Vec<f64>,
    strategy_sum: Vec<f64>,
}

impl Node {
    fn new(labels: Vec<String>) -> Self {
        let n = labels.len();
        Node { labels, regret: vec![0.0; n], pending_regret: vec![0.0; n], strategy_sum: vec![0.0; n] }
    }

    /// Regret matching: play each action in proportion to its positive regret.
    fn current_strategy(&self) -> Vec<f64> {
        let positive: f64 = self.regret.iter().map(|r| r.max(0.0)).sum();
        let n = self.regret.len();
        if positive > 0.0 {
            self.regret.iter().map(|r| r.max(0.0) / positive).collect()
        } else {
            vec![1.0 / n as f64; n]
        }
    }

    fn average_strategy(&self) -> Vec<f64> {
        let total: f64 = self.strategy_sum.iter().sum();
        let n = self.strategy_sum.len();
        if total > 0.0 {
            self.strategy_sum.iter().map(|s| s / total).collect()
        } else {
            vec![1.0 / n as f64; n]
        }
    }
}

pub struct Solver<'g, G: Game> {
    game: &'g G,
    variant: Variant,
    nodes: HashMap<String, Node>,
    iteration: u64,
}

impl<'g, G: Game> Solver<'g, G> {
    pub fn new(game: &'g G, variant: Variant) -> Self {
        Solver { game, variant, nodes: HashMap::new(), iteration: 0 }
    }

    pub fn iterations(&self) -> u64 {
        self.iteration
    }

    /// Run `n` more iterations. Players update in turn (alternating updates),
    /// so player 1 already responds to player 0's newest strategy.
    pub fn run(&mut self, n: u64) {
        let root = self.game.root();
        for _ in 0..n {
            self.iteration += 1;
            for traverser in 0..2 {
                self.cfr(&root, traverser, 1.0, 1.0);
                self.apply_pending_regret();
            }
        }
    }

    fn apply_pending_regret(&mut self) {
        let floor = self.variant == Variant::CfrPlus;
        for node in self.nodes.values_mut() {
            for (r, pending) in node.regret.iter_mut().zip(&mut node.pending_regret) {
                *r += *pending;
                *pending = 0.0;
                if floor {
                    *r = r.max(0.0);
                }
            }
        }
    }

    /// The average strategy so far: the approximate equilibrium.
    pub fn average_profile(&self) -> Profile {
        self.nodes
            .iter()
            .map(|(key, node)| {
                let s = InfoSetStrategy {
                    actions: node.labels.clone(),
                    probs: node.average_strategy(),
                };
                (key.clone(), s)
            })
            .collect()
    }

    /// Returns the expected value of `state` for `traverser`.
    /// `reach_self` is the probability that the traverser's own actions lead
    /// here; `reach_opp` is the same for the opponent and chance combined.
    fn cfr(&mut self, state: &G::State, traverser: usize, reach_self: f64, reach_opp: f64) -> f64 {
        let game = self.game;
        match game.node_kind(state) {
            NodeKind::Terminal => utility(game, state, traverser),

            NodeKind::Chance => game
                .chance_outcomes(state)
                .into_iter()
                .map(|(a, p)| p * self.cfr(&game.next(state, a), traverser, reach_self, reach_opp * p))
                .sum(),

            NodeKind::Player(player) => {
                let key = game.info_set(state);
                let actions = game.actions(state);
                let sigma = self
                    .nodes
                    .entry(key.clone())
                    .or_insert_with(|| {
                        Node::new(actions.iter().map(|&a| game.action_label(state, a)).collect())
                    })
                    .current_strategy();

                if player != traverser {
                    return actions
                        .iter()
                        .zip(&sigma)
                        .map(|(&a, &p)| {
                            p * self.cfr(&game.next(state, a), traverser, reach_self, reach_opp * p)
                        })
                        .sum();
                }

                let values: Vec<f64> = actions
                    .iter()
                    .zip(&sigma)
                    .map(|(&a, &p)| self.cfr(&game.next(state, a), traverser, reach_self * p, reach_opp))
                    .collect();
                let node_value: f64 = values.iter().zip(&sigma).map(|(v, p)| v * p).sum();

                let avg_weight = match self.variant {
                    Variant::Vanilla => 1.0,
                    Variant::CfrPlus => self.iteration as f64,
                };
                let node = self.nodes.get_mut(&key).expect("node inserted above");
                for i in 0..actions.len() {
                    node.pending_regret[i] += reach_opp * (values[i] - node_value);
                    node.strategy_sum[i] += avg_weight * reach_self * sigma[i];
                }
                node_value
            }
        }
    }
}

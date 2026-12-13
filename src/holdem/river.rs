//! A heads-up no-limit hold'em river solver.
//!
//! Unlike the general engine in `cfr.rs`, this one walks the *public* betting
//! tree once per iteration and handles every hand in both ranges together,
//! as vectors. At a showdown, sorting hands by strength and keeping running
//! totals per card gives each hand's result in O(n) instead of O(n^2), with
//! card removal handled exactly. This is the approach commercial solvers use.
//!
//! Strategies are updated with Discounted CFR (Brown & Sandholm, 2019),
//! which converges faster than CFR+ on poker.
//!
//! Values are zero-sum: each player is treated as having put half the
//! starting pot in, so a hand's value is chips won or lost from that point.

use super::cards::{Card, eval_best};
use super::range::{Hand, Range};
use super::tree::{Node, Tree, TreeConfig};

/// Everything fixed about a river spot: the board, both ranges, and the tree.
pub struct RiverGame {
    pub tree: Tree,
    pub board: Vec<Card>,
    /// Each player's possible hands (those not using a board card).
    pub hands: [Vec<Hand>; 2],
    /// Each hand's weight in its player's range.
    pub weights: [Vec<f64>; 2],
    pub strength: [Vec<u32>; 2],
    /// Hand indices sorted from weakest to strongest.
    by_strength: [Vec<usize>; 2],
    /// For each player, the index of each two-card combo, if they hold it.
    index_of: [Vec<Option<usize>>; 2],
}

fn combo_id(hand: Hand) -> usize {
    hand[0] as usize * 52 + hand[1] as usize
}

impl RiverGame {
    pub fn new(board: &[Card], ranges: [&Range; 2], config: TreeConfig) -> Result<RiverGame, String> {
        if board.len() != 5 {
            return Err(format!("A river board needs 5 cards, got {}", board.len()));
        }
        let mut hands: [Vec<Hand>; 2] = Default::default();
        let mut weights: [Vec<f64>; 2] = Default::default();
        let mut strength: [Vec<u32>; 2] = Default::default();
        let mut by_strength: [Vec<usize>; 2] = Default::default();
        let mut index_of: [Vec<Option<usize>>; 2] = [vec![None; 52 * 52], vec![None; 52 * 52]];
        for p in 0..2 {
            for (&hand, &w) in &ranges[p].weights {
                if board.contains(&hand[0]) || board.contains(&hand[1]) {
                    continue;
                }
                index_of[p][combo_id(hand)] = Some(hands[p].len());
                let mut seven = board.to_vec();
                seven.extend_from_slice(&hand);
                strength[p].push(eval_best(&seven));
                hands[p].push(hand);
                weights[p].push(w);
            }
            if hands[p].is_empty() {
                let who = if p == 0 { "OOP" } else { "IP" };
                return Err(format!("{who}'s range has no hands left on this board"));
            }
            let mut order: Vec<usize> = (0..hands[p].len()).collect();
            order.sort_by_key(|&i| strength[p][i]);
            by_strength[p] = order;
        }
        Ok(RiverGame { tree: Tree::build(config), board: board.to_vec(), hands, weights, strength, by_strength, index_of })
    }

    /// The index of `hand` in `player`'s range, if they can hold it.
    pub fn hand_index(&self, player: usize, hand: Hand) -> Option<usize> {
        self.index_of[player][combo_id(hand)]
    }

    pub fn pot(&self) -> f64 {
        self.tree.config.pot
    }

    /// For each of `player`'s hands, the opponent's total reach over hands
    /// that do not share a card with it.
    pub fn compatible_reach(&self, player: usize, opp_reach: &[f64]) -> Vec<f64> {
        let opp = 1 - player;
        let mut total = 0.0;
        let mut per_card = [0.0f64; 52];
        for (hand, &r) in self.hands[opp].iter().zip(opp_reach) {
            total += r;
            per_card[hand[0] as usize] += r;
            per_card[hand[1] as usize] += r;
        }
        self.hands[player]
            .iter()
            .map(|&h| {
                // The opponent holding this exact hand was subtracted twice.
                let same = self.index_of[opp][combo_id(h)].map_or(0.0, |j| opp_reach[j]);
                total - per_card[h[0] as usize] - per_card[h[1] as usize] + same
            })
            .collect()
    }

    /// Counterfactual value of each of `player`'s hands at a terminal node.
    fn terminal_values(&self, node: &Node, player: usize, opp_reach: &[f64]) -> Vec<f64> {
        let half_pot = self.pot() / 2.0;
        match *node {
            Node::Fold { folder, put_in } => {
                let amount = half_pot + put_in[folder];
                let sign = if folder == player { -1.0 } else { 1.0 };
                self.compatible_reach(player, opp_reach).into_iter().map(|r| sign * amount * r).collect()
            }
            Node::Showdown { put_in } => self.showdown_values(player, opp_reach, half_pot + put_in),
            Node::Decision { .. } => unreachable!("not a terminal node"),
        }
    }

    /// Wins `amount` against each weaker opponent hand and loses it against
    /// each stronger one, skipping opponent hands that share a card.
    fn showdown_values(&self, player: usize, opp_reach: &[f64], amount: f64) -> Vec<f64> {
        let opp = 1 - player;
        let (mine, theirs) = (&self.hands[player], &self.hands[opp]);
        let (my_str, their_str) = (&self.strength[player], &self.strength[opp]);
        let their_order = &self.by_strength[opp];
        let mut values = vec![0.0; mine.len()];

        // Weakest to strongest: add up the opponent hands we beat.
        let (mut total, mut per_card, mut j) = (0.0, [0.0f64; 52], 0);
        for &i in &self.by_strength[player] {
            while j < their_order.len() && their_str[their_order[j]] < my_str[i] {
                let k = their_order[j];
                total += opp_reach[k];
                per_card[theirs[k][0] as usize] += opp_reach[k];
                per_card[theirs[k][1] as usize] += opp_reach[k];
                j += 1;
            }
            let h = mine[i];
            values[i] += amount * (total - per_card[h[0] as usize] - per_card[h[1] as usize]);
        }

        // Strongest to weakest: add up the opponent hands that beat us.
        let (mut total, mut per_card, mut j) = (0.0, [0.0f64; 52], 0);
        for &i in self.by_strength[player].iter().rev() {
            while j < their_order.len() && their_str[their_order[their_order.len() - 1 - j]] > my_str[i] {
                let k = their_order[their_order.len() - 1 - j];
                total += opp_reach[k];
                per_card[theirs[k][0] as usize] += opp_reach[k];
                per_card[theirs[k][1] as usize] += opp_reach[k];
                j += 1;
            }
            let h = mine[i];
            values[i] -= amount * (total - per_card[h[0] as usize] - per_card[h[1] as usize]);
        }
        values
    }
}

/// Learned data at one decision node, laid out `[action * n_hands + hand]`.
#[derive(Clone, Default)]
struct NodeData {
    regret: Vec<f64>,
    strategy_sum: Vec<f64>,
}

pub struct RiverSolver {
    pub game: RiverGame,
    data: Vec<NodeData>,
    iteration: u32,
}

/// Turns per-hand regrets into a strategy: each action in proportion to its
/// positive regret, or uniform if none is positive.
fn regret_matching(regret: &[f64], n_actions: usize, n_hands: usize) -> Vec<f64> {
    let mut strategy = vec![0.0; regret.len()];
    for i in 0..n_hands {
        let total: f64 = (0..n_actions).map(|a| regret[a * n_hands + i].max(0.0)).sum();
        for a in 0..n_actions {
            strategy[a * n_hands + i] =
                if total > 0.0 { regret[a * n_hands + i].max(0.0) / total } else { 1.0 / n_actions as f64 };
        }
    }
    strategy
}

impl RiverSolver {
    pub fn new(game: RiverGame) -> RiverSolver {
        let data = game
            .tree
            .nodes
            .iter()
            .map(|node| match node {
                Node::Decision { player, actions, .. } => {
                    let size = actions.len() * game.hands[*player].len();
                    NodeData { regret: vec![0.0; size], strategy_sum: vec![0.0; size] }
                }
                _ => NodeData::default(),
            })
            .collect();
        RiverSolver { game, data, iteration: 0 }
    }

    pub fn iterations(&self) -> u32 {
        self.iteration
    }

    pub fn run(&mut self, iterations: u32) {
        for _ in 0..iterations {
            self.iteration += 1;
            for player in 0..2 {
                let own = self.game.weights[player].clone();
                let opp = self.game.weights[1 - player].clone();
                self.cfr(0, player, &own, &opp);
            }
        }
    }

    /// Returns the counterfactual value of each of `player`'s hands at `node`,
    /// and updates `player`'s regrets and average strategy below it.
    fn cfr(&mut self, node: usize, player: usize, own_reach: &[f64], opp_reach: &[f64]) -> Vec<f64> {
        let n_hands = self.game.hands[player].len();
        let (actor, children) = match &self.game.tree.nodes[node] {
            Node::Decision { player: p, children, .. } => (*p, children.clone()),
            terminal => return self.game.terminal_values(terminal, player, opp_reach),
        };
        if opp_reach.iter().all(|&r| r == 0.0) {
            return vec![0.0; n_hands];
        }
        let n_actions = children.len();
        let n_actor = self.game.hands[actor].len();
        let strategy = regret_matching(&self.data[node].regret, n_actions, n_actor);

        if actor != player {
            let mut values = vec![0.0; n_hands];
            for (a, &child) in children.iter().enumerate() {
                let reach: Vec<f64> =
                    opp_reach.iter().enumerate().map(|(j, r)| r * strategy[a * n_actor + j]).collect();
                for (v, cv) in values.iter_mut().zip(self.cfr(child, player, own_reach, &reach)) {
                    *v += cv;
                }
            }
            return values;
        }

        let mut action_values = Vec::with_capacity(n_actions);
        for (a, &child) in children.iter().enumerate() {
            let reach: Vec<f64> =
                own_reach.iter().enumerate().map(|(i, r)| r * strategy[a * n_hands + i]).collect();
            action_values.push(self.cfr(child, player, &reach, opp_reach));
        }
        let mut values = vec![0.0; n_hands];
        for (a, av) in action_values.iter().enumerate() {
            for i in 0..n_hands {
                values[i] += strategy[a * n_hands + i] * av[i];
            }
        }

        // Discounted CFR with alpha 1.5, beta 0, gamma 2: older regrets and
        // strategies fade, so early random play stops dragging the average.
        let t = (self.iteration - 1) as f64;
        let positive_discount = t.powf(1.5) / (t.powf(1.5) + 1.0);
        let negative_discount = 0.5;
        let strategy_discount = (t / (t + 1.0)).powi(2);
        let data = &mut self.data[node];
        for (a, av) in action_values.iter().enumerate() {
            for i in 0..n_hands {
                let k = a * n_hands + i;
                let r = data.regret[k];
                let discount = if r > 0.0 { positive_discount } else { negative_discount };
                data.regret[k] = r * discount + av[i] - values[i];
                data.strategy_sum[k] = data.strategy_sum[k] * strategy_discount + own_reach[i] * strategy[k];
            }
        }
        values
    }

    /// The average strategy at a decision node, `[action * n_hands + hand]`.
    /// This, not the current strategy, is what converges to equilibrium.
    pub fn average_strategy(&self, node: usize) -> Vec<f64> {
        let Node::Decision { player, actions, .. } = &self.game.tree.nodes[node] else {
            panic!("node {node} is not a decision");
        };
        let (n_actions, n_hands) = (actions.len(), self.game.hands[*player].len());
        let sums = &self.data[node].strategy_sum;
        let mut strategy = vec![0.0; sums.len()];
        for i in 0..n_hands {
            let total: f64 = (0..n_actions).map(|a| sums[a * n_hands + i]).sum();
            for a in 0..n_actions {
                strategy[a * n_hands + i] =
                    if total > 0.0 { sums[a * n_hands + i] / total } else { 1.0 / n_actions as f64 };
            }
        }
        strategy
    }

    /// Values of `player`'s hands when the opponent plays the average
    /// strategy, and `player` plays it too or, if `best_response`, plays the
    /// best possible counter-strategy.
    fn evaluate(&self, node: usize, player: usize, opp_reach: &[f64], best_response: bool) -> Vec<f64> {
        let n_hands = self.game.hands[player].len();
        let (actor, children) = match &self.game.tree.nodes[node] {
            Node::Decision { player: p, children, .. } => (*p, children),
            terminal => return self.game.terminal_values(terminal, player, opp_reach),
        };
        let strategy = self.average_strategy(node);
        let n_actor = self.game.hands[actor].len();

        let mut values = vec![if actor == player && best_response { f64::NEG_INFINITY } else { 0.0 }; n_hands];
        for (a, &child) in children.iter().enumerate() {
            if actor == player {
                let child_values = self.evaluate(child, player, opp_reach, best_response);
                for i in 0..n_hands {
                    if best_response {
                        values[i] = values[i].max(child_values[i]);
                    } else {
                        values[i] += strategy[a * n_hands + i] * child_values[i];
                    }
                }
            } else {
                let reach: Vec<f64> =
                    opp_reach.iter().enumerate().map(|(j, r)| r * strategy[a * n_actor + j]).collect();
                for (v, cv) in values.iter_mut().zip(self.evaluate(child, player, &reach, best_response)) {
                    *v += cv;
                }
            }
        }
        values
    }

    /// Average chips per hand for `player`, from their range as a whole.
    fn range_value(&self, player: usize, best_response: bool) -> f64 {
        let (own, opp) = (&self.game.weights[player], &self.game.weights[1 - player]);
        let values = self.evaluate(0, player, opp, best_response);
        let total: f64 = values.iter().zip(own).map(|(v, w)| v * w).sum();
        let pairs: f64 = self.game.compatible_reach(player, opp).iter().zip(own).map(|(c, w)| c * w).sum();
        total / pairs
    }

    /// Expected value for [OOP, IP] in chips, with both playing the solution.
    /// Counted from the start of the river, so they sum to zero.
    pub fn expected_values(&self) -> [f64; 2] {
        [self.range_value(0, false), self.range_value(1, false)]
    }

    /// How much a perfect counter-strategy would gain on average, as a
    /// percentage of the starting pot. Zero means exactly GTO.
    pub fn exploitability(&self) -> f64 {
        let gain = (self.range_value(0, true) + self.range_value(1, true)) / 2.0;
        gain / self.game.pot() * 100.0
    }

    /// Follows a line of actions from the root, such as ["Check", "Bet 10"].
    /// Returns the node reached and each player's hand reach there under the
    /// average strategy.
    pub fn follow(&self, line: &[&str]) -> Result<(usize, [Vec<f64>; 2]), String> {
        let mut node = 0;
        let mut reach = self.game.weights.clone();
        for step in line {
            let Node::Decision { player, actions, children, .. } = &self.game.tree.nodes[node] else {
                return Err(format!("The hand is already over before \"{step}\""));
            };
            let Some(a) = actions.iter().position(|act| act.label().eq_ignore_ascii_case(step.trim())) else {
                let options: Vec<String> = actions.iter().map(|act| act.label()).collect();
                return Err(format!("No action \"{step}\" here. Options: {}", options.join(", ")));
            };
            let strategy = self.average_strategy(node);
            let n = reach[*player].len();
            for (i, r) in reach[*player].iter_mut().enumerate() {
                *r *= strategy[a * n + i];
            }
            node = children[a];
        }
        Ok((node, reach))
    }

    /// For one hand of the player to act at the end of `line`: how often
    /// the solution takes each action with it, and what each action is worth.
    pub fn hand_detail(&self, line: &[&str], hand: usize) -> Result<HandDetail, String> {
        let (node, reach) = self.follow(line)?;
        let Node::Decision { player, children, .. } = &self.game.tree.nodes[node] else {
            return Err("The hand is already over".into());
        };
        let p = *player;
        let n = self.game.hands[p].len();
        if hand >= n {
            return Err("No such hand".into());
        }
        let compatible = self.game.compatible_reach(p, &reach[1 - p])[hand];
        if compatible <= 0.0 {
            return Err("The opponent can never be here against this hand".into());
        }
        let half_pot = self.game.pot() / 2.0;
        let evs = children
            .iter()
            .map(|&child| self.evaluate(child, p, &reach[1 - p], false)[hand] / compatible + half_pot)
            .collect();
        let strategy = self.average_strategy(node);
        let freqs = (0..children.len()).map(|a| strategy[a * n + hand]).collect();
        let reached = reach[p][hand] / self.game.weights[p][hand];
        Ok(HandDetail { player: p, freqs, evs, reached })
    }

    /// Plays on from `line` with both players holding `hands` (indices into
    /// their ranges) and following the solution, until `stop_at` must act or
    /// the hand ends. `pick` chooses an action index given its probabilities.
    pub fn play_on(
        &self,
        line: &[&str],
        hands: [usize; 2],
        stop_at: usize,
        mut pick: impl FnMut(&[f64]) -> usize,
    ) -> Result<Vec<String>, String> {
        let (mut node, _) = self.follow(line)?;
        let mut taken = Vec::new();
        while let Node::Decision { player, actions, children, .. } = &self.game.tree.nodes[node] {
            if *player == stop_at {
                break;
            }
            let strategy = self.average_strategy(node);
            let n = self.game.hands[*player].len();
            let probs: Vec<f64> = (0..actions.len()).map(|a| strategy[a * n + hands[*player]]).collect();
            let a = pick(&probs).min(actions.len() - 1);
            taken.push(actions[a].label());
            node = children[a];
        }
        Ok(taken)
    }

    /// What `player` gets back at the end of `line`, with the starting pot
    /// counted as no one's: the winner gains the pot plus the loser's river
    /// bets; the loser loses their river bets; a split returns half the pot.
    pub fn hand_result(&self, line: &[&str], hands: [usize; 2], player: usize) -> Result<f64, String> {
        let (node, _) = self.follow(line)?;
        let half_pot = self.game.pot() / 2.0;
        let won = match self.game.tree.nodes[node] {
            Node::Fold { folder, put_in } => {
                let amount = half_pot + put_in[folder];
                if folder == player { -amount } else { amount }
            }
            Node::Showdown { put_in } => {
                let mine = self.game.strength[player][hands[player]];
                let theirs = self.game.strength[1 - player][hands[1 - player]];
                (half_pot + put_in) * ((mine > theirs) as i32 - (mine < theirs) as i32) as f64
            }
            Node::Decision { .. } => return Err("The hand is not over yet".into()),
        };
        Ok(won + half_pot)
    }
}

/// One hand's options at a decision, from `RiverSolver::hand_detail`.
#[derive(Clone, Debug)]
pub struct HandDetail {
    pub player: usize,
    /// How often the solution takes each action with this hand.
    pub freqs: Vec<f64>,
    /// Each action's expected value, with the starting pot counted as no
    /// one's (so folding is worth minus what this player has bet so far).
    pub evs: Vec<f64>,
    /// The share of this hand's starting weight that the solution brings
    /// here; near 0 means the frequencies are not meaningful.
    pub reached: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::holdem::cards::parse_cards;

    fn config(oop_bets: Vec<f64>, ip_bets: Vec<f64>) -> TreeConfig {
        TreeConfig {
            pot: 10.0,
            stack: 100.0,
            bet_sizes: [oop_bets, ip_bets],
            raise_sizes: [vec![], vec![]],
            add_all_in: false,
            max_raises: 3,
        }
    }

    fn game(board: &str, oop: &str, ip: &str, cfg: TreeConfig) -> RiverGame {
        let board = parse_cards(board).unwrap();
        let (oop, ip) = (Range::parse(oop).unwrap(), Range::parse(ip).unwrap());
        RiverGame::new(&board, [&oop, &ip], cfg).unwrap()
    }

    /// Deterministic pseudo-random numbers in [0, 1) for tests.
    fn random_vec(n: usize, seed: &mut u64) -> Vec<f64> {
        (0..n)
            .map(|_| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                (*seed % 1000) as f64 / 1000.0
            })
            .collect()
    }

    #[test]
    fn fast_terminal_values_match_brute_force() {
        let g = game("Ks 7d 2c 9h 3s", "22+,A2s+,K9o+,QTs+,JTs,T9s,98s", "55+,A8s+,KTs+,KQo,QJs,87s", config(vec![1.0], vec![1.0]));
        let mut seed = 12345;
        for player in 0..2 {
            let opp = 1 - player;
            let opp_reach = random_vec(g.hands[opp].len(), &mut seed);
            let fast_showdown = g.showdown_values(player, &opp_reach, 3.0);
            let fast_compatible = g.compatible_reach(player, &opp_reach);
            for (i, h) in g.hands[player].iter().enumerate() {
                let (mut showdown, mut compatible) = (0.0, 0.0);
                for (j, o) in g.hands[opp].iter().enumerate() {
                    if h.iter().any(|c| o.contains(c)) {
                        continue;
                    }
                    compatible += opp_reach[j];
                    let (a, b) = (g.strength[player][i], g.strength[opp][j]);
                    showdown += 3.0 * opp_reach[j] * ((a > b) as i32 - (a < b) as i32) as f64;
                }
                assert!((fast_showdown[i] - showdown).abs() < 1e-9);
                assert!((fast_compatible[i] - compatible).abs() < 1e-9);
            }
        }
    }

    /// The classic polarized river: OOP has the nuts (88, a set) or air
    /// (QJ high) and may bet the pot; IP has only bluff-catchers (AK, top
    /// pair) and can only call or fold. Theory says:
    /// - IP calls half the time (pot / (pot + bet)), so bluffs break even;
    /// - OOP bluffs at 1 bluff per 2 value bets: 1.5 of its 4 QJs combos;
    /// - OOP's value is 10/7: 3/7 of the time it holds the nuts and wins
    ///   5 + 10 half the time and 5 otherwise; 4/7 of the time it loses 5.
    #[test]
    fn solves_the_polarized_river_game() {
        let g = game("Kh 8d 5c 3s 2h", "88,QJs", "AK", config(vec![1.0], vec![]));
        let mut solver = RiverSolver::new(g);
        solver.run(3000);

        assert!(solver.exploitability() < 0.1, "exploitability {}", solver.exploitability());
        let [oop_ev, ip_ev] = solver.expected_values();
        assert!((oop_ev - 10.0 / 7.0).abs() < 0.02, "OOP EV {oop_ev}");
        assert!((oop_ev + ip_ev).abs() < 1e-9);

        // Average over a class's combos, weighted by reach.
        let freq = |node: usize, player: usize, reach: &[f64], class: &str, action: usize| {
            let s = solver.average_strategy(node);
            let n = reach.len();
            let (mut num, mut den) = (0.0, 0.0);
            for (i, h) in solver.game.hands[player].iter().enumerate() {
                if crate::holdem::range::class_name(*h) == class {
                    num += reach[i] * s[action * n + i];
                    den += reach[i];
                }
            }
            num / den
        };
        let (root, reach) = solver.follow(&[]).unwrap();
        assert!(freq(root, 0, &reach[0], "88", 1) > 0.98);
        assert!((freq(root, 0, &reach[0], "QJs", 1) - 0.375).abs() < 0.02);
        let (facing, reach) = solver.follow(&["Bet 10"]).unwrap();
        assert!((freq(facing, 1, &reach[1], "AKo", 1) - 0.5).abs() < 0.02);
        assert!((freq(facing, 1, &reach[1], "AKs", 1) - 0.5).abs() < 0.02);
    }

    #[test]
    fn realistic_spot_converges() {
        let cfg = TreeConfig {
            pot: 20.0,
            stack: 90.0,
            bet_sizes: [vec![0.5, 1.0], vec![0.5, 1.0]],
            raise_sizes: [vec![1.0], vec![1.0]],
            add_all_in: true,
            max_raises: 3,
        };
        let g = game("Ks 7d 2c 9h 3s", "22+,A2s+,K9o+,QTs+,JTs,T9s,98s", "55+,A8s+,KTs+,KQo,QJs,87s", cfg);
        let mut solver = RiverSolver::new(g);
        let start = solver.exploitability();
        solver.run(300);
        let end = solver.exploitability();
        assert!(start > 10.0, "uniform random play should be very exploitable: {start}");
        assert!(end < 0.5, "exploitability after 300 iterations: {end}% of pot");
    }

    #[test]
    fn hand_detail_and_results_match_theory() {
        let g = game("Kh 8d 5c 3s 2h", "88,QJs", "AK", config(vec![1.0], vec![]));
        let mut solver = RiverSolver::new(g);
        solver.run(3000);
        let hand = |p: usize, text: &str| {
            let c = parse_cards(text).unwrap();
            solver.game.hand_index(p, crate::holdem::range::make_hand(c[0], c[1])).unwrap()
        };
        let (eights, air, ak) = (hand(0, "8c8h"), hand(0, "QcJc"), hand(1, "AsKs"));

        // OOP with air is indifferent: checking loses the showdown (0), and
        // bluffing 10 into 10 against 50% calls is also worth 0.
        let d = solver.hand_detail(&[], air).unwrap();
        assert_eq!(d.player, 0);
        assert!(d.evs[0].abs() < 0.05 && d.evs[1].abs() < 0.05, "{:?}", d.evs);
        // With the nuts, betting (5 + 5 + 10 when called half the time = 15)
        // beats checking (wins the 10 pot).
        let d = solver.hand_detail(&[], eights).unwrap();
        assert!((d.evs[0] - 10.0).abs() < 0.05 && (d.evs[1] - 15.0).abs() < 0.1, "{:?}", d.evs);
        // IP facing the bet with a bluff-catcher: folding is worth 0 and
        // calling breaks even (it wins 30 a third of the time, loses 10 two
        // thirds of the time).
        let d = solver.hand_detail(&["Bet 10"], ak).unwrap();
        assert!(d.evs[0].abs() < 1e-9 && d.evs[1].abs() < 0.1, "{:?}", d.evs);

        // Results: called with the nuts wins pot + call; a fold costs what
        // was bet; a check-check with air loses nothing more.
        assert_eq!(solver.hand_result(&["Bet 10", "Call"], [eights, ak], 0).unwrap(), 20.0);
        assert_eq!(solver.hand_result(&["Bet 10", "Call"], [eights, ak], 1).unwrap(), -10.0);
        assert_eq!(solver.hand_result(&["Bet 10", "Fold"], [air, ak], 0).unwrap(), 10.0);
        assert_eq!(solver.hand_result(&["Check", "Check"], [air, ak], 0).unwrap(), 0.0);
        assert!(solver.hand_result(&["Check"], [air, ak], 0).is_err());

        // Playing on: OOP's first move is chosen, then it stops for IP.
        let line = solver.play_on(&[], [eights, ak], 1, |p| if p[1] > 0.5 { 1 } else { 0 }).unwrap();
        assert_eq!(line, ["Bet 10"]);
    }

    #[test]
    fn hands_on_the_board_are_removed() {
        let g = game("As Ah 7d 2c 3s", "AA,KK", "QQ", config(vec![1.0], vec![]));
        assert_eq!(g.hands[0].len(), 1 + 6); // only AdAc survives
    }
}

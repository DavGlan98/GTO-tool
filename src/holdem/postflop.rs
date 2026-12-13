//! A heads-up no-limit hold'em solver for spots that start on the turn or
//! the river.
//!
//! Unlike the general engine in `cfr.rs`, this one walks the *public* betting
//! tree once per iteration and handles every hand in both ranges together,
//! as vectors. At a showdown, sorting hands by strength and keeping running
//! totals per card gives each hand's result in O(n) instead of O(n^2), with
//! card removal handled exactly. This is the approach commercial solvers use.
//!
//! A spot that starts on the turn has chance nodes where the river is dealt:
//! each possible card gets its own river tree, and hands holding that card
//! drop out of both ranges below it.
//!
//! Strategies are updated with Discounted CFR (Brown & Sandholm, 2019),
//! which converges faster than CFR+ on poker.
//!
//! Values are zero-sum: each player is treated as having put half the
//! starting pot in, so a hand's value is chips won or lost from that point.

use super::cards::{Card, card_name, eval_best, parse_cards};
use super::range::{Hand, Range};
use super::tree::{Node, Tree, TreeConfig};

use std::ops::{Add, AddAssign, Div, Mul, Sub};

/// The number types the solver computes in: f32 in the hot walks over the
/// tree (twice the numbers per SIMD instruction, half the memory traffic),
/// f64 where results are reported.
pub trait Real:
    Copy + PartialOrd + Add<Output = Self> + Sub<Output = Self> + Mul<Output = Self> + Div<Output = Self> + AddAssign
{
    const ZERO: Self;
    fn of(x: f64) -> Self;
    fn get(self) -> f64;
}

impl Real for f32 {
    const ZERO: f32 = 0.0;
    fn of(x: f64) -> f32 {
        x as f32
    }
    fn get(self) -> f64 {
        self as f64
    }
}

impl Real for f64 {
    const ZERO: f64 = 0.0;
    fn of(x: f64) -> f64 {
        x
    }
    fn get(self) -> f64 {
        self
    }
}

fn to_f32(values: &[f64]) -> Vec<f32> {
    values.iter().map(|&x| x as f32).collect()
}

/// A hand in showdown order, with what the showdown sweep needs kept
/// together in memory.
#[derive(Clone, Copy)]
struct Ranked {
    strength: u32,
    index: u32,
    cards: [u8; 2],
}

/// Hand strengths on one final (five-card) board.
struct BoardEval {
    /// 0 for hands that hold one of the board's cards.
    strength: [Vec<u32>; 2],
    /// The hands not blocked by the board, weakest to strongest.
    ranked: [Vec<Ranked>; 2],
}

impl BoardEval {
    fn new(strength: [Vec<u32>; 2], hands: &[Vec<Hand>; 2], board: &[Card]) -> BoardEval {
        let ranked = std::array::from_fn(|p| {
            let mut ranked: Vec<Ranked> = hands[p]
                .iter()
                .enumerate()
                .filter(|(_, h)| !board.contains(&h[0]) && !board.contains(&h[1]))
                .map(|(i, h)| Ranked { strength: strength[p][i], index: i as u32, cards: [h[0], h[1]] })
                .collect();
            ranked.sort_by_key(|r| r.strength);
            ranked
        });
        BoardEval { strength, ranked }
    }
}

/// Everything fixed about a spot: the board, both ranges, and the tree.
pub struct PostflopGame {
    pub tree: Tree,
    /// Four cards for a spot that starts on the turn, five on the river.
    pub board: Vec<Card>,
    /// The cards that can come on the river (empty for a river spot).
    /// A showdown's `board` number indexes this list.
    pub river_cards: Vec<Card>,
    /// Each player's possible hands (those not using a board card).
    pub hands: [Vec<Hand>; 2],
    /// Each hand's weight in its player's range.
    pub weights: [Vec<f64>; 2],
    /// Strength on the starting board (best five of six cards on the turn).
    pub strength: [Vec<u32>; 2],
    /// One per final board: just the board for a river spot, otherwise one
    /// per river card.
    evals: Vec<BoardEval>,
    /// For each player, the index of each two-card combo, if they hold it.
    index_of: [Vec<Option<usize>>; 2],
    /// For each player's hand, the index of the same two cards in the
    /// opponent's range, or `NONE`.
    same_hand: [Vec<usize>; 2],
}

const NONE: usize = usize::MAX;

fn combo_id(hand: Hand) -> usize {
    hand[0] as usize * 52 + hand[1] as usize
}

impl PostflopGame {
    pub fn new(board: &[Card], ranges: [&Range; 2], config: TreeConfig) -> Result<PostflopGame, String> {
        if board.len() != 4 && board.len() != 5 {
            return Err(format!("The board needs 4 cards (turn) or 5 (river), got {}", board.len()));
        }
        let mut hands: [Vec<Hand>; 2] = Default::default();
        let mut weights: [Vec<f64>; 2] = Default::default();
        let mut strength: [Vec<u32>; 2] = Default::default();
        let mut index_of: [Vec<Option<usize>>; 2] = [vec![None; 52 * 52], vec![None; 52 * 52]];
        for p in 0..2 {
            for (&hand, &w) in &ranges[p].weights {
                if board.contains(&hand[0]) || board.contains(&hand[1]) {
                    continue;
                }
                index_of[p][combo_id(hand)] = Some(hands[p].len());
                let mut cards = board.to_vec();
                cards.extend_from_slice(&hand);
                strength[p].push(eval_best(&cards));
                hands[p].push(hand);
                weights[p].push(w);
            }
            if hands[p].is_empty() {
                let who = if p == 0 { "OOP" } else { "IP" };
                return Err(format!("{who}'s range has no hands left on this board"));
            }
        }

        let river_cards: Vec<Card> =
            if board.len() == 4 { (0..52).filter(|c| !board.contains(c)).collect() } else { vec![] };
        let evals = if river_cards.is_empty() {
            vec![BoardEval::new(strength.clone(), &hands, board)]
        } else {
            river_cards
                .iter()
                .map(|&card| {
                    let strength: [Vec<u32>; 2] = std::array::from_fn(|p| {
                        hands[p]
                            .iter()
                            .map(|h| {
                                if h.contains(&card) {
                                    0
                                } else {
                                    let mut cards = board.to_vec();
                                    cards.extend_from_slice(&[card, h[0], h[1]]);
                                    eval_best(&cards)
                                }
                            })
                            .collect()
                    });
                    let mut final_board = board.to_vec();
                    final_board.push(card);
                    BoardEval::new(strength, &hands, &final_board)
                })
                .collect()
        };
        let tree = Tree::build(config, &river_cards);
        let same_hand = std::array::from_fn(|p| {
            hands[p].iter().map(|&h| index_of[1 - p][combo_id(h)].unwrap_or(NONE)).collect()
        });
        Ok(PostflopGame { tree, board: board.to_vec(), river_cards, hands, weights, strength, evals, index_of, same_hand })
    }

    /// The index of `hand` in `player`'s range, if they can hold it.
    pub fn hand_index(&self, player: usize, hand: Hand) -> Option<usize> {
        self.index_of[player][combo_id(hand)]
    }

    pub fn pot(&self) -> f64 {
        self.tree.config.pot
    }

    /// Hand strengths for `player` on final board `board`, or on the
    /// starting board if the river is not known yet.
    pub fn strengths(&self, player: usize, board: Option<usize>) -> &[u32] {
        match board {
            Some(k) => &self.evals[k].strength[player],
            None => &self.strength[player],
        }
    }

    /// `reach` with the hands that hold `card` taken out.
    fn without_card<F: Real>(&self, player: usize, reach: &[F], card: Card) -> Vec<F> {
        self.hands[player].iter().zip(reach).map(|(h, &r)| if h.contains(&card) { F::ZERO } else { r }).collect()
    }

    /// For each of `player`'s hands, the opponent's total reach over hands
    /// that do not share a card with it.
    pub fn compatible_reach<F: Real>(&self, player: usize, opp_reach: &[F]) -> Vec<F> {
        let opp = 1 - player;
        let mut total = F::ZERO;
        let mut per_card = [F::ZERO; 52];
        for (hand, &r) in self.hands[opp].iter().zip(opp_reach) {
            total += r;
            per_card[hand[0] as usize] += r;
            per_card[hand[1] as usize] += r;
        }
        self.hands[player]
            .iter()
            .zip(&self.same_hand[player])
            .map(|(&h, &same)| {
                // The opponent holding this exact hand was subtracted twice.
                let same = if same == NONE { F::ZERO } else { opp_reach[same] };
                total - per_card[h[0] as usize] - per_card[h[1] as usize] + same
            })
            .collect()
    }

    /// Counterfactual value of each of `player`'s hands at a terminal node.
    fn terminal_values<F: Real>(&self, node: &Node, player: usize, opp_reach: &[F]) -> Vec<F> {
        let half_pot = self.pot() / 2.0;
        match *node {
            Node::Fold { folder, put_in } => {
                let amount = half_pot + put_in[folder];
                let gain = F::of(if folder == player { -amount } else { amount });
                self.compatible_reach(player, opp_reach).into_iter().map(|r| gain * r).collect()
            }
            Node::Showdown { put_in, board } => {
                self.showdown_values(player, opp_reach, F::of(half_pot + put_in), board)
            }
            _ => unreachable!("not a terminal node"),
        }
    }

    /// Wins `amount` against each weaker opponent hand and loses it against
    /// each stronger one, skipping opponent hands that share a card.
    fn showdown_values<F: Real>(&self, player: usize, opp_reach: &[F], amount: F, board: usize) -> Vec<F> {
        let eval = &self.evals[board];
        let (mine, theirs) = (&eval.ranked[player], &eval.ranked[1 - player]);
        let mut values = vec![F::ZERO; self.hands[player].len()];

        // Weakest to strongest: add up the opponent hands we beat.
        let (mut total, mut per_card, mut j) = (F::ZERO, [F::ZERO; 52], 0);
        for m in mine {
            while j < theirs.len() && theirs[j].strength < m.strength {
                let t = theirs[j];
                let r = opp_reach[t.index as usize];
                total += r;
                per_card[t.cards[0] as usize] += r;
                per_card[t.cards[1] as usize] += r;
                j += 1;
            }
            values[m.index as usize] = total - per_card[m.cards[0] as usize] - per_card[m.cards[1] as usize];
        }

        // Strongest to weakest: take off the opponent hands that beat us.
        let (mut total, mut per_card, mut j) = (F::ZERO, [F::ZERO; 52], theirs.len());
        for m in mine.iter().rev() {
            while j > 0 && theirs[j - 1].strength > m.strength {
                let t = theirs[j - 1];
                let r = opp_reach[t.index as usize];
                total += r;
                per_card[t.cards[0] as usize] += r;
                per_card[t.cards[1] as usize] += r;
                j -= 1;
            }
            let v = &mut values[m.index as usize];
            *v = amount * (*v - (total - per_card[m.cards[0] as usize] - per_card[m.cards[1] as usize]));
        }
        values
    }

    /// Bytes the solver needs for its learned data: two f32 numbers per
    /// action per hand at every decision.
    pub fn memory_needed(&self) -> usize {
        self.tree
            .nodes
            .iter()
            .map(|node| match node {
                Node::Decision { player, actions, .. } => 2 * 4 * actions.len() * self.hands[*player].len(),
                _ => 0,
            })
            .sum()
    }
}

/// Learned data at one decision node, laid out `[action * n_hands + hand]`.
/// Stored as f32 to halve memory: turn trees hold one river tree per card.
#[derive(Clone, Default)]
struct NodeData {
    regret: Vec<f32>,
    strategy_sum: Vec<f32>,
}

pub struct PostflopSolver {
    pub game: PostflopGame,
    data: Vec<NodeData>,
    iteration: u32,
}

/// Turns per-hand regrets into a strategy: each action in proportion to its
/// positive regret, or uniform if none is positive. Loops run along hands,
/// which sit next to each other in memory.
fn regret_matching(regret: &[f32], n_actions: usize, n_hands: usize) -> Vec<f32> {
    normalize(regret, n_actions, n_hands, |r| r.max(0.0))
}

/// Each hand's `weight(x)` over the actions, scaled to sum to 1, or uniform
/// where they sum to 0.
fn normalize<F: Real>(data: &[f32], n_actions: usize, n_hands: usize, weight: impl Fn(f32) -> F) -> Vec<F> {
    let mut strategy: Vec<F> = data.iter().map(|&x| weight(x)).collect();
    let mut total = vec![F::ZERO; n_hands];
    for row in strategy.chunks_exact(n_hands) {
        for (t, &s) in total.iter_mut().zip(row) {
            *t += s;
        }
    }
    let uniform = F::of(1.0 / n_actions as f64);
    for row in strategy.chunks_exact_mut(n_hands) {
        for (s, &t) in row.iter_mut().zip(&total) {
            *s = if t > F::ZERO { *s / t } else { uniform };
        }
    }
    strategy
}

/// Discounted CFR with alpha 1.5, beta 0, gamma 2: older regrets and
/// strategies fade, so early random play stops dragging the average.
#[derive(Clone, Copy)]
struct Discounts {
    positive: f32,
    negative: f32,
    strategy: f32,
}

impl Discounts {
    fn for_iteration(iteration: u32) -> Discounts {
        let t = (iteration - 1) as f64;
        let positive = t.powf(1.5) / (t.powf(1.5) + 1.0);
        Discounts { positive: positive as f32, negative: 0.5, strategy: (t / (t + 1.0)).powi(2) as f32 }
    }
}

/// Returns the counterfactual value of each of `player`'s hands at `node`,
/// and updates `player`'s regrets and average strategy below it.
fn cfr(
    game: &PostflopGame,
    data: &mut [NodeData],
    d: Discounts,
    node: usize,
    player: usize,
    own_reach: &[f32],
    opp_reach: &[f32],
) -> Vec<f32> {
    let n_hands = game.hands[player].len();
    let (actor, children) = match &game.tree.nodes[node] {
        Node::Decision { player: p, children, .. } => (*p, children),
        Node::Chance { cards, children, .. } => {
            let weight = PostflopSolver::chance_weight(cards) as f32;
            let mut values = vec![0.0; n_hands];
            for (&card, &child) in cards.iter().zip(children) {
                let own = game.without_card(player, own_reach, card);
                let opp = game.without_card(1 - player, opp_reach, card);
                let child_values = cfr(game, data, d, child, player, &own, &opp);
                for ((v, cv), h) in values.iter_mut().zip(&child_values).zip(&game.hands[player]) {
                    if !h.contains(&card) {
                        *v += weight * cv;
                    }
                }
            }
            return values;
        }
        terminal => return game.terminal_values(terminal, player, opp_reach),
    };
    if opp_reach.iter().all(|&r| r == 0.0) {
        return vec![0.0; n_hands];
    }
    let n_actions = children.len();
    let n_actor = game.hands[actor].len();
    let strategy = regret_matching(&data[node].regret, n_actions, n_actor);
    let mut values = vec![0.0; n_hands];

    if actor != player {
        let mut reach = vec![0.0; n_actor];
        for (&child, s) in children.iter().zip(strategy.chunks_exact(n_actor)) {
            for ((r, &o), &p) in reach.iter_mut().zip(opp_reach).zip(s) {
                *r = o * p;
            }
            for (v, cv) in values.iter_mut().zip(cfr(game, data, d, child, player, own_reach, &reach)) {
                *v += cv;
            }
        }
        return values;
    }

    let mut action_values = vec![0.0; n_actions * n_hands];
    let mut reach = vec![0.0; n_hands];
    for ((&child, s), av) in children.iter().zip(strategy.chunks_exact(n_hands)).zip(action_values.chunks_exact_mut(n_hands)) {
        for ((r, &o), &p) in reach.iter_mut().zip(own_reach).zip(s) {
            *r = o * p;
        }
        av.copy_from_slice(&cfr(game, data, d, child, player, &reach, opp_reach));
        for ((v, &cv), &p) in values.iter_mut().zip(av.iter()).zip(s) {
            *v += p * cv;
        }
    }

    let NodeData { regret, strategy_sum } = &mut data[node];
    for a in 0..n_actions {
        let range = a * n_hands..(a + 1) * n_hands;
        let rows = regret[range.clone()].iter_mut().zip(&mut strategy_sum[range.clone()]);
        for ((((r, s), &av), &v), (&p, &o)) in
            rows.zip(&action_values[range.clone()]).zip(&values).zip(strategy[range].iter().zip(own_reach))
        {
            let discount = if *r > 0.0 { d.positive } else { d.negative };
            *r = *r * discount + av - v;
            *s = *s * d.strategy + o * p;
        }
    }
    values
}

/// Where a line of play leads, from `PostflopSolver::follow`.
#[derive(Clone, Debug)]
pub struct Followed {
    pub node: usize,
    /// Each player's hand reach under the average strategy (and zero for
    /// hands that hold the dealt river card).
    pub reach: [Vec<f64>; 2],
    /// The final board's number once the river is known (always 0 for a
    /// spot that starts on the river).
    pub board: Option<usize>,
    /// The river card, if it was dealt along the line.
    pub dealt: Option<Card>,
    /// Who took each step: 0 or 1 for actions, `None` for a dealt card.
    pub actors: Vec<Option<usize>>,
}

impl PostflopSolver {
    pub fn new(game: PostflopGame) -> PostflopSolver {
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
        PostflopSolver { game, data, iteration: 0 }
    }

    pub fn iterations(&self) -> u32 {
        self.iteration
    }

    pub fn run(&mut self, iterations: u32) {
        for _ in 0..iterations {
            self.iteration += 1;
            let d = Discounts::for_iteration(self.iteration);
            for player in 0..2 {
                let own = to_f32(&self.game.weights[player]);
                let opp = to_f32(&self.game.weights[1 - player]);
                cfr(&self.game, &mut self.data, d, 0, player, &own, &opp);
            }
        }
    }

    /// The weight of each river card: one over the cards that can come for
    /// a given pair of hands (48 unseen, less the 4 in the two hands).
    fn chance_weight(cards: &[Card]) -> f64 {
        1.0 / (cards.len() as f64 - 4.0)
    }

    /// The average strategy at a decision node, `[action * n_hands + hand]`.
    /// This, not the current strategy, is what converges to equilibrium.
    pub fn average_strategy(&self, node: usize) -> Vec<f64> {
        let Node::Decision { player, actions, .. } = &self.game.tree.nodes[node] else {
            panic!("node {node} is not a decision");
        };
        let (n_actions, n_hands) = (actions.len(), self.game.hands[*player].len());
        normalize(&self.data[node].strategy_sum, n_actions, n_hands, |x| x as f64)
    }

    /// The same in f32, for the walks over the tree.
    fn average_strategy_f32(&self, node: usize) -> Vec<f32> {
        let Node::Decision { player, actions, .. } = &self.game.tree.nodes[node] else {
            panic!("node {node} is not a decision");
        };
        normalize(&self.data[node].strategy_sum, actions.len(), self.game.hands[*player].len(), |x| x)
    }

    /// Values of `player`'s hands when the opponent plays the average
    /// strategy: `.0` with `player` playing it too, `.1` with `player`
    /// playing the best possible counter-strategy. Both come from one walk:
    /// the opponent's reach, and so every terminal value, is the same.
    fn evaluate(&self, node: usize, player: usize, opp_reach: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let n_hands = self.game.hands[player].len();
        let (actor, children) = match &self.game.tree.nodes[node] {
            Node::Decision { player: p, children, .. } => (*p, children),
            Node::Chance { cards, children, .. } => {
                let weight = Self::chance_weight(cards) as f32;
                let (mut ev, mut br) = (vec![0.0; n_hands], vec![0.0; n_hands]);
                for (&card, &child) in cards.iter().zip(children) {
                    let opp = self.game.without_card(1 - player, opp_reach, card);
                    let (child_ev, child_br) = self.evaluate(child, player, &opp);
                    for (i, h) in self.game.hands[player].iter().enumerate() {
                        if !h.contains(&card) {
                            ev[i] += weight * child_ev[i];
                            br[i] += weight * child_br[i];
                        }
                    }
                }
                return (ev, br);
            }
            terminal => {
                let values = self.game.terminal_values(terminal, player, opp_reach);
                return (values.clone(), values);
            }
        };
        let strategy = self.average_strategy_f32(node);
        let n_actor = self.game.hands[actor].len();

        let mut ev = vec![0.0; n_hands];
        let mut br = vec![if actor == player { f32::NEG_INFINITY } else { 0.0 }; n_hands];
        for (a, &child) in children.iter().enumerate() {
            if actor == player {
                let (child_ev, child_br) = self.evaluate(child, player, opp_reach);
                for i in 0..n_hands {
                    ev[i] += strategy[a * n_hands + i] * child_ev[i];
                    br[i] = br[i].max(child_br[i]);
                }
            } else {
                let reach: Vec<f32> =
                    opp_reach.iter().enumerate().map(|(j, r)| r * strategy[a * n_actor + j]).collect();
                let (child_ev, child_br) = self.evaluate(child, player, &reach);
                for i in 0..n_hands {
                    ev[i] += child_ev[i];
                    br[i] += child_br[i];
                }
            }
        }
        (ev, br)
    }

    /// Average chips per hand for `player` from their range as a whole:
    /// playing the solution, and playing a best response to it.
    fn range_values(&self, player: usize) -> (f64, f64) {
        let (own, opp) = (&self.game.weights[player], &self.game.weights[1 - player]);
        let (ev, br) = self.evaluate(0, player, &to_f32(opp));
        let pairs: f64 = self.game.compatible_reach(player, opp).iter().zip(own).map(|(c, w)| c * w).sum();
        let average = |values: &[f32]| values.iter().zip(own).map(|(&v, w)| v as f64 * w).sum::<f64>() / pairs;
        (average(&ev), average(&br))
    }

    /// Exploitability and expected values together, for the cost of one.
    pub fn measure(&self) -> Measure {
        let (ev0, br0) = self.range_values(0);
        let (ev1, br1) = self.range_values(1);
        Measure { exploitability: (br0 + br1) / 2.0 / self.game.pot() * 100.0, ev: [ev0, ev1] }
    }

    /// Expected value for [OOP, IP] in chips, with both playing the solution.
    /// Counted from the start of the spot, so they sum to zero.
    pub fn expected_values(&self) -> [f64; 2] {
        self.measure().ev
    }

    /// How much a perfect counter-strategy would gain on average, as a
    /// percentage of the starting pot. Zero means exactly GTO.
    pub fn exploitability(&self) -> f64 {
        self.measure().exploitability
    }

    /// Follows a line from the root: actions such as "Check" or "Bet 10",
    /// and at a chance node the river card, such as "Qh".
    pub fn follow(&self, line: &[&str]) -> Result<Followed, String> {
        let game = &self.game;
        let mut at = Followed {
            node: 0,
            reach: game.weights.clone(),
            board: if game.river_cards.is_empty() { Some(0) } else { None },
            dealt: None,
            actors: Vec::new(),
        };
        for step in line {
            let step = step.trim();
            match &game.tree.nodes[at.node] {
                Node::Decision { player, actions, children, .. } => {
                    let Some(a) = actions.iter().position(|act| act.label().eq_ignore_ascii_case(step)) else {
                        let options: Vec<String> = actions.iter().map(|act| act.label()).collect();
                        return Err(format!("No action \"{step}\" here. Options: {}", options.join(", ")));
                    };
                    let strategy = self.average_strategy(at.node);
                    let n = at.reach[*player].len();
                    for (i, r) in at.reach[*player].iter_mut().enumerate() {
                        *r *= strategy[a * n + i];
                    }
                    at.node = children[a];
                    at.actors.push(Some(*player));
                }
                Node::Chance { cards, children, .. } => {
                    let card = match parse_cards(step).as_deref() {
                        Ok([card]) => *card,
                        _ => return Err(format!("Expected a river card, got \"{step}\"")),
                    };
                    let Some(k) = cards.iter().position(|&c| c == card) else {
                        return Err(format!("{} is already on the board", card_name(card)));
                    };
                    for p in 0..2 {
                        at.reach[p] = game.without_card(p, &at.reach[p], card);
                    }
                    at.node = children[k];
                    at.board = Some(k);
                    at.dealt = Some(card);
                    at.actors.push(None);
                }
                _ => return Err(format!("The hand is already over before \"{step}\"")),
            }
        }
        Ok(at)
    }

    /// For one hand of the player to act at the end of `line`: how often
    /// the solution takes each action with it, and what each action is worth.
    pub fn hand_detail(&self, line: &[&str], hand: usize) -> Result<HandDetail, String> {
        let at = self.follow(line)?;
        let (p, children) = match &self.game.tree.nodes[at.node] {
            Node::Decision { player, children, .. } => (*player, children),
            Node::Chance { .. } => return Err("The river card has not been dealt".into()),
            _ => return Err("The hand is already over".into()),
        };
        let n = self.game.hands[p].len();
        if hand >= n {
            return Err("No such hand".into());
        }
        if at.dealt.is_some_and(|c| self.game.hands[p][hand].contains(&c)) {
            return Err("This hand holds the river card".into());
        }
        let compatible = self.game.compatible_reach(p, &at.reach[1 - p])[hand];
        if compatible <= 0.0 {
            return Err("The opponent can never be here against this hand".into());
        }
        let half_pot = self.game.pot() / 2.0;
        let evs = children
            .iter()
            .map(|&child| self.evaluate(child, p, &to_f32(&at.reach[1 - p])).0[hand] as f64 / compatible + half_pot)
            .collect();
        let strategy = self.average_strategy(at.node);
        let freqs = (0..children.len()).map(|a| strategy[a * n + hand]).collect();
        let reached = at.reach[p][hand] / self.game.weights[p][hand];
        Ok(HandDetail { player: p, freqs, evs, reached })
    }

    /// Plays on from `line` with both players holding `hands` (indices into
    /// their ranges), until `stop_at` must act or the hand ends. Players
    /// follow the solution, and the river comes from the cards neither
    /// holds. `pick` chooses an index given the probabilities.
    pub fn play_on(
        &self,
        line: &[&str],
        hands: [usize; 2],
        stop_at: usize,
        mut pick: impl FnMut(&[f64]) -> usize,
    ) -> Result<Vec<String>, String> {
        let mut node = self.follow(line)?.node;
        let mut taken = Vec::new();
        loop {
            match &self.game.tree.nodes[node] {
                Node::Decision { player, actions, children, .. } => {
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
                Node::Chance { cards, children, .. } => {
                    let held = [self.game.hands[0][hands[0]], self.game.hands[1][hands[1]]];
                    let probs: Vec<f64> =
                        cards.iter().map(|c| if held.iter().any(|h| h.contains(c)) { 0.0 } else { 1.0 }).collect();
                    let k = pick(&probs).min(cards.len() - 1);
                    taken.push(card_name(cards[k]));
                    node = children[k];
                }
                _ => break,
            }
        }
        Ok(taken)
    }

    /// What `player` gets back at the end of `line`, with the starting pot
    /// counted as no one's: the winner gains the pot plus the loser's bets;
    /// the loser loses their bets; a split returns half the pot.
    pub fn hand_result(&self, line: &[&str], hands: [usize; 2], player: usize) -> Result<f64, String> {
        let at = self.follow(line)?;
        let half_pot = self.game.pot() / 2.0;
        let won = match self.game.tree.nodes[at.node] {
            Node::Fold { folder, put_in } => {
                let amount = half_pot + put_in[folder];
                if folder == player { -amount } else { amount }
            }
            Node::Showdown { put_in, board } => {
                let strength = &self.game.evals[board].strength;
                let mine = strength[player][hands[player]];
                let theirs = strength[1 - player][hands[1 - player]];
                (half_pot + put_in) * ((mine > theirs) as i32 - (mine < theirs) as i32) as f64
            }
            _ => return Err("The hand is not over yet".into()),
        };
        Ok(won + half_pot)
    }
}

/// How good the current solution is.
#[derive(Clone, Copy, Debug)]
pub struct Measure {
    /// What a perfect counter-strategy would gain, in % of the starting pot.
    pub exploitability: f64,
    /// Expected chips for [OOP, IP] playing the solution; they sum to zero.
    pub ev: [f64; 2],
}

/// One hand's options at a decision, from `PostflopSolver::hand_detail`.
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
    use crate::holdem::range::make_hand;
    use crate::holdem::tree::StreetSizes;

    fn river_config(oop_bets: Vec<f64>, ip_bets: Vec<f64>) -> TreeConfig {
        TreeConfig {
            pot: 10.0,
            stack: 100.0,
            turn: StreetSizes::default(),
            river: StreetSizes { bets: [oop_bets, ip_bets], raises: [vec![], vec![]], all_in: false },
            max_raises: 3,
        }
    }

    fn game(board: &str, oop: &str, ip: &str, cfg: TreeConfig) -> PostflopGame {
        let board = parse_cards(board).unwrap();
        let (oop, ip) = (Range::parse(oop).unwrap(), Range::parse(ip).unwrap());
        PostflopGame::new(&board, [&oop, &ip], cfg).unwrap()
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
        let g = game(
            "Ks 7d 2c 9h 3s",
            "22+,A2s+,K9o+,QTs+,JTs,T9s,98s",
            "55+,A8s+,KTs+,KQo,QJs,87s",
            river_config(vec![1.0], vec![1.0]),
        );
        let mut seed = 12345;
        for player in 0..2 {
            let opp = 1 - player;
            let opp_reach = random_vec(g.hands[opp].len(), &mut seed);
            let fast_showdown = g.showdown_values(player, &opp_reach, 3.0, 0);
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
        let g = game("Kh 8d 5c 3s 2h", "88,QJs", "AK", river_config(vec![1.0], vec![]));
        let mut solver = PostflopSolver::new(g);
        solver.run(3000);

        assert!(solver.exploitability() < 0.1, "exploitability {}", solver.exploitability());
        let [oop_ev, ip_ev] = solver.expected_values();
        assert!((oop_ev - 10.0 / 7.0).abs() < 0.02, "OOP EV {oop_ev}");
        // The walks compute in f32, so exact identities hold to about 1e-6.
        assert!((oop_ev + ip_ev).abs() < 1e-4);

        // Average over a class's combos, weighted by reach.
        let freq = |line: &[&str], player: usize, class: &str, action: usize| {
            let at = solver.follow(line).unwrap();
            let s = solver.average_strategy(at.node);
            let reach = &at.reach[player];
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
        assert!(freq(&[], 0, "88", 1) > 0.98);
        assert!((freq(&[], 0, "QJs", 1) - 0.375).abs() < 0.02);
        assert!((freq(&["Bet 10"], 1, "AKo", 1) - 0.5).abs() < 0.02);
        assert!((freq(&["Bet 10"], 1, "AKs", 1) - 0.5).abs() < 0.02);
    }

    #[test]
    fn realistic_spot_converges() {
        let cfg = TreeConfig {
            pot: 20.0,
            stack: 90.0,
            turn: StreetSizes::default(),
            river: StreetSizes { bets: [vec![0.5, 1.0], vec![0.5, 1.0]], raises: [vec![1.0], vec![1.0]], all_in: true },
            max_raises: 3,
        };
        let g = game("Ks 7d 2c 9h 3s", "22+,A2s+,K9o+,QTs+,JTs,T9s,98s", "55+,A8s+,KTs+,KQo,QJs,87s", cfg);
        let mut solver = PostflopSolver::new(g);
        let start = solver.exploitability();
        solver.run(300);
        let end = solver.exploitability();
        assert!(start > 10.0, "uniform random play should be very exploitable: {start}");
        assert!(end < 0.5, "exploitability after 300 iterations: {end}% of pot");
    }

    #[test]
    fn hand_detail_and_results_match_theory() {
        let g = game("Kh 8d 5c 3s 2h", "88,QJs", "AK", river_config(vec![1.0], vec![]));
        let mut solver = PostflopSolver::new(g);
        solver.run(3000);
        let hand = |p: usize, text: &str| {
            let c = parse_cards(text).unwrap();
            solver.game.hand_index(p, make_hand(c[0], c[1])).unwrap()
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
        assert!(d.evs[0].abs() < 1e-4 && d.evs[1].abs() < 0.1, "{:?}", d.evs);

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
        let g = game("As Ah 7d 2c 3s", "AA,KK", "QQ", river_config(vec![1.0], vec![]));
        assert_eq!(g.hands[0].len(), 1 + 6); // only AdAc survives
    }

    /// With no betting allowed on the turn, a turn spot is just the average
    /// of the 48 river spots, each weighted by how many pairs of hands can
    /// see that river card.
    #[test]
    fn turn_without_betting_averages_the_rivers() {
        let (board, oop, ip) = ("Ks 7d 2c 9h", "AK,KQ,99,77,QJs,JTs,T8s", "AA,KJ,TT,QTs,86s");
        let turn_cfg = river_config(vec![1.0], vec![0.5]);
        let mut turn = PostflopSolver::new(game(board, oop, ip, turn_cfg.clone()));
        turn.run(1000);
        assert!(turn.exploitability() < 0.2, "turn exploitability {}", turn.exploitability());

        let (mut weighted_ev, mut total_pairs) = (0.0, 0.0);
        for &card in &turn.game.river_cards {
            let river_board = format!("{board} {}", card_name(card));
            let mut river = PostflopSolver::new(game(&river_board, oop, ip, turn_cfg.clone()));
            river.run(1000);
            let g = &river.game;
            let pairs: f64 = g.compatible_reach(0, &g.weights[1]).iter().zip(&g.weights[0]).map(|(c, w)| c * w).sum();
            weighted_ev += pairs * river.expected_values()[0];
            total_pairs += pairs;
        }
        let expected = weighted_ev / total_pairs;
        let got = turn.expected_values()[0];
        assert!((got - expected).abs() < 0.05, "turn EV {got}, average of rivers {expected}");
    }

    /// All-in on the turn: the call's value is exactly the equity over the
    /// 44 river cards that can come.
    #[test]
    fn turn_all_in_is_worth_its_equity() {
        let cfg = TreeConfig {
            pot: 10.0,
            stack: 100.0,
            turn: StreetSizes { bets: [vec![], vec![]], raises: [vec![], vec![]], all_in: true },
            river: StreetSizes::default(),
            max_raises: 3,
        };
        let g = game("As Kd 7c 2h", "QsQh", "AhJh", cfg);
        let solver = PostflopSolver::new(g);
        let detail = solver.hand_detail(&["All-in 100"], 0).unwrap();

        let (queens, ace_jack) = (parse_cards("QsQh").unwrap(), parse_cards("AhJh").unwrap());
        let board = parse_cards("As Kd 7c 2h").unwrap();
        let (mut wins, mut losses) = (0, 0);
        for river in (0..52).filter(|c| !board.contains(c) && !queens.contains(c) && !ace_jack.contains(c)) {
            // From IP's side: ace-jack against the queens.
            let mut a = board.clone();
            a.extend([river, ace_jack[0], ace_jack[1]]);
            let mut b = board.clone();
            b.extend([river, queens[0], queens[1]]);
            let (a, b) = (eval_best(&a), eval_best(&b));
            wins += (a > b) as i32;
            losses += (a < b) as i32;
        }
        // Zero-sum value of calling is (5 + 100) * (wins - losses) / 44;
        // hand_detail adds back half the pot.
        let call = 105.0 * (wins - losses) as f64 / 44.0 + 5.0;
        // Exact up to f32 rounding.
        assert!((detail.evs[1] - call).abs() < 1e-4, "call EV {}, expected {call}", detail.evs[1]);
        assert!(detail.evs[0].abs() < 1e-4, "fold EV {}", detail.evs[0]);
    }

    #[test]
    fn turn_spot_converges_and_follows_cards() {
        let cfg = TreeConfig {
            pot: 20.0,
            stack: 90.0,
            turn: StreetSizes { bets: [vec![0.66], vec![0.66]], raises: [vec![], vec![]], all_in: true },
            river: StreetSizes { bets: [vec![0.75], vec![0.75]], raises: [vec![], vec![]], all_in: true },
            max_raises: 2,
        };
        let g = game("Ks 7d 2c 9h", "AK,KQ,K9s,99,77,22,QJs,JTs,T8s,86s,A5s", "AA,KJ,KT,TT,88,QTs,86s,65s,A4s", cfg);
        let mut solver = PostflopSolver::new(g);
        solver.run(300);
        let e = solver.exploitability();
        assert!(e < 0.5, "turn exploitability after 300 iterations: {e}% of pot");

        let at = solver.follow(&["Check", "Check", "Qh"]).unwrap();
        assert_eq!(at.actors, [Some(0), Some(1), None]);
        assert_eq!(at.dealt, parse_cards("Qh").unwrap().first().copied());
        // KQ with the queen of hearts is gone from both players' reach.
        let kq = solver.game.hand_index(0, make_hand(parse_cards("Kh").unwrap()[0], parse_cards("Qh").unwrap()[0])).unwrap();
        assert_eq!(at.reach[0][kq], 0.0);
        assert!(solver.follow(&["Check", "Check", "Ks"]).is_err());
        assert!(solver.hand_detail(&["Check", "Check", "Qh"], kq).is_err());
    }
}

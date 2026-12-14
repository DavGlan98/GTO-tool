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

use super::cards::{Card, card_name, eval_fast, parse_cards};
use super::range::{Hand, Range};
use super::tree::{Node, Street, Tree, TreeConfig};

use std::collections::HashMap;
use std::sync::OnceLock;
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
    /// Three cards for a spot that starts on the flop, four on the turn,
    /// five on the river.
    pub board: Vec<Card>,
    /// The cards the first deal can bring: the turn for a flop spot, the
    /// river for a turn spot, none for a river spot.
    pub deal_cards: Vec<Card>,
    /// Each player's possible hands (those not using a board card).
    pub hands: [Vec<Hand>; 2],
    /// Each hand's weight in its player's range.
    pub weights: [Vec<f64>; 2],
    /// Strength on the starting board (best five of the cards so far).
    pub strength: [Vec<u32>; 2],
    /// One per final board (see `Tree::boards`), worked out the first time a
    /// showdown needs it: a flop spot has thousands, and a helper solving
    /// some turn cards needs only theirs.
    evals: Vec<OnceLock<BoardEval>>,
    /// For each player, the index of each two-card combo, if they hold it.
    index_of: [Vec<Option<usize>>; 2],
    /// For each player's hand, the index of the same two cards in the
    /// opponent's range, or `NONE`.
    same_hand: [Vec<usize>; 2],
    /// The first deals (chance nodes with none above them), in tree order.
    pub chances: Vec<usize>,
    /// For each node, one past the last node below it: the tree is built
    /// depth first, so a node's subtree is a contiguous block.
    subtree_end: Vec<usize>,
    /// For each node below a first deal, which card (index into
    /// `deal_cards`) it follows.
    node_card: Vec<Option<usize>>,
}

const NONE: usize = usize::MAX;

/// The first deals, each node's subtree end, and for each node below a first
/// deal, which of its cards it follows.
fn layout(tree: &Tree) -> (Vec<usize>, Vec<usize>, Vec<Option<usize>>) {
    let nodes = &tree.nodes;
    let children = |node: &Node| -> Vec<usize> {
        match node {
            Node::Decision { children, .. } | Node::Chance { children, .. } => children.clone(),
            _ => vec![],
        }
    };
    // Children always come after their parent, so walk backwards.
    let mut end = vec![0; nodes.len()];
    for i in (0..nodes.len()).rev() {
        end[i] = children(&nodes[i]).iter().map(|&c| end[c]).max().unwrap_or(i + 1).max(i + 1);
    }
    let mut chances = Vec::new();
    let mut node_card = vec![None; nodes.len()];
    for (i, node) in nodes.iter().enumerate() {
        // Deals below another deal (the river after the turn) belong to it.
        if node_card[i].is_some() {
            continue;
        }
        if let Node::Chance { children, .. } = node {
            chances.push(i);
            for (k, &c) in children.iter().enumerate() {
                for slot in &mut node_card[c..end[c]] {
                    *slot = Some(k);
                }
            }
        }
    }
    (chances, end, node_card)
}

fn sum_by_job(jobs: &[Job], results: Vec<Vec<Vec<f32>>>) -> HashMap<usize, Vec<f32>> {
    let mut results = results.into_iter();
    let mut total = results.next().unwrap_or_default();
    for more in results {
        for (t, v) in total.iter_mut().zip(&more) {
            add_to(t, v);
        }
    }
    jobs.iter().map(|j| j.node).zip(total).collect()
}

fn combo_id(hand: Hand) -> usize {
    hand[0] as usize * 52 + hand[1] as usize
}

impl PostflopGame {
    pub fn new(board: &[Card], ranges: [&Range; 2], config: TreeConfig) -> Result<PostflopGame, String> {
        let street = match board.len() {
            3 => Street::Flop,
            4 => Street::Turn,
            5 => Street::River,
            n => return Err(format!("The board needs 3 cards (flop), 4 (turn) or 5 (river), got {n}")),
        };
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
                strength[p].push(if cards.len() >= 5 { eval_fast(&cards) } else { 0 });
                hands[p].push(hand);
                weights[p].push(w);
            }
            if hands[p].is_empty() {
                let who = if p == 0 { "OOP" } else { "IP" };
                return Err(format!("{who}'s range has no hands left on this board"));
            }
        }

        let deck: Vec<Card> = (0..52).filter(|c| !board.contains(c)).collect();
        let tree = Tree::build(config, street, &deck);
        let deal_cards = if street == Street::River { vec![] } else { deck };
        let evals = tree.boards.iter().map(|_| OnceLock::new()).collect();
        let same_hand = std::array::from_fn(|p| {
            hands[p].iter().map(|&h| index_of[1 - p][combo_id(h)].unwrap_or(NONE)).collect()
        });
        let (chances, subtree_end, node_card) = layout(&tree);
        Ok(PostflopGame {
            tree,
            board: board.to_vec(),
            deal_cards,
            hands,
            weights,
            strength,
            evals,
            index_of,
            same_hand,
            chances,
            subtree_end,
            node_card,
        })
    }

    /// The index of `hand` in `player`'s range, if they can hold it.
    pub fn hand_index(&self, player: usize, hand: Hand) -> Option<usize> {
        self.index_of[player][combo_id(hand)]
    }

    pub fn pot(&self) -> f64 {
        self.tree.config.pot
    }

    /// Hand strengths for `player` with `dealt` added to the board (0 for
    /// hands that hold a dealt card). For display.
    pub fn strengths(&self, player: usize, dealt: &[Card]) -> Vec<u32> {
        if dealt.is_empty() {
            return self.strength[player].clone();
        }
        let mut cards: Vec<Card> = self.board.iter().chain(dealt).copied().collect();
        let n = cards.len();
        self.hands[player]
            .iter()
            .map(|h| {
                if dealt.iter().any(|c| h.contains(c)) {
                    return 0;
                }
                cards.truncate(n);
                cards.extend_from_slice(h);
                eval_fast(&cards)
            })
            .collect()
    }

    /// Hand strengths on final board `board`, worked out on first use.
    fn eval(&self, board: usize) -> &BoardEval {
        self.evals[board].get_or_init(|| {
            let final_board: Vec<Card> = self.board.iter().chain(&self.tree.boards[board]).copied().collect();
            let strength = std::array::from_fn(|p| {
                let mut cards = final_board.clone();
                self.hands[p]
                    .iter()
                    .map(|h| {
                        if final_board.contains(&h[0]) || final_board.contains(&h[1]) {
                            return 0;
                        }
                        cards.truncate(5);
                        cards.extend_from_slice(h);
                        eval_fast(&cards)
                    })
                    .collect()
            });
            BoardEval::new(strength, &self.hands, &final_board)
        })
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
        let eval = self.eval(board);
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

    /// Scales river values by how often the river card comes, and zeroes
    /// the hands that hold it.
    fn weigh_river(&self, player: usize, values: &mut [f32], cards: &[Card], card: Card) {
        let weight = PostflopSolver::chance_weight(cards) as f32;
        for (x, h) in values.iter_mut().zip(&self.hands[player]) {
            *x = if h.contains(&card) { 0.0 } else { weight * *x };
        }
    }

    /// Bytes the solver needs for its learned data: two 16-bit numbers per
    /// action per hand, and a byte per hand, at every decision.
    pub fn memory_needed(&self) -> usize {
        self.learned_bytes(4)
    }

    /// Bytes for the strategy sums alone: one 16-bit number per action per
    /// hand, and a byte per hand.
    pub fn sums_memory_needed(&self) -> usize {
        self.learned_bytes(2)
    }

    fn learned_bytes(&self, per_action: usize) -> usize {
        self.tree
            .nodes
            .iter()
            .map(|node| match node {
                Node::Decision { player, actions, .. } => (per_action * actions.len() + 1) * self.hands[*player].len(),
                _ => 0,
            })
            .sum()
    }
}

/// Learned data at one decision node, laid out `[action * n_hands + hand]`.
/// A flop tree holds a tree per turn and river card, so the numbers are kept
/// in 16 bits, half the f32 they are worked in. A visit unpacks them to f32,
/// updates them and packs them again.
///
/// Regrets are i16, scaled so the node's largest fills the range. Strategy
/// sums are u16 with a power-of-two scale per hand (one byte, its exponent):
/// they are weighted by how often each hand gets here, which can differ a
/// thousandfold between hands, and with one scale for the node the rare
/// hands' average strategies are too coarse to converge.
#[derive(Clone, Default)]
struct NodeData {
    regret: Vec<i16>,
    /// The regret one step of `regret` stands for.
    regret_scale: f32,
    strategy_sum: Vec<u16>,
    /// Per hand, the f32 exponent bits of twice its largest sum (0 when it
    /// has none): see `sum_step` for what one step of `strategy_sum` is.
    sum_exponent: Vec<u8>,
}

impl NodeData {
    fn zeros(n_actions: usize, n_hands: usize) -> NodeData {
        let size = n_actions * n_hands;
        NodeData { regret: vec![0; size], regret_scale: 0.0, strategy_sum: vec![0; size], sum_exponent: vec![0; n_hands] }
    }

    fn regrets(&self) -> Vec<f32> {
        self.regret.iter().map(|&r| r as f32 * self.regret_scale).collect()
    }

    fn sums(&self) -> Vec<f32> {
        let step: Vec<f32> = self.sum_exponent.iter().map(|&e| sum_step(e)).collect();
        let n_hands = step.len().max(1);
        let mut sums: Vec<f32> = self.strategy_sum.iter().map(|&s| s as f32).collect();
        for row in sums.chunks_exact_mut(n_hands) {
            for (x, &s) in row.iter_mut().zip(&step) {
                *x *= s;
            }
        }
        sums
    }

    fn set_regrets(&mut self, values: &[f32]) {
        let (scale, inverse) = packing_scale(values.iter().fold(0.0f32, |m, x| m.max(x.abs())), i16::MAX);
        self.regret_scale = scale;
        for (r, &x) in self.regret.iter_mut().zip(values) {
            // To the nearest step: `as` rounds toward zero.
            let y = x * inverse;
            *r = (y + 0.5f32.copysign(y)) as i16;
        }
    }

    /// `values` (`[action * n_hands + hand]`) must not be negative.
    fn set_sums(&mut self, values: &[f32], n_hands: usize) {
        let mut largest = vec![0.0f32; n_hands];
        for row in values.chunks_exact(n_hands) {
            for (m, &x) in largest.iter_mut().zip(row) {
                *m = m.max(x);
            }
        }
        // The exponent of 2 * largest, so largest / 2^(exponent - 127) < 1.
        self.sum_exponent = largest.iter().map(|&m| ((m.to_bits() >> 23) as u8).saturating_add(1)).collect();
        let inverse: Vec<f32> = self.sum_exponent.iter().map(|&e| sum_inverse_step(e)).collect();
        if self.strategy_sum.len() != values.len() {
            self.strategy_sum = vec![0; values.len()];
        }
        let seed = next_seed();
        for (a, (row, packed)) in values.chunks_exact(n_hands).zip(self.strategy_sum.chunks_exact_mut(n_hands)).enumerate() {
            for (i, ((s, &x), &inv)) in packed.iter_mut().zip(row).zip(&inverse).enumerate() {
                *s = (x * inv + dither(seed, a * n_hands + i)) as u16;
            }
        }
    }
}

/// What one step of a packed strategy sum stands for, 2^(exponent - 127 - 16),
/// or 0 when that is too small to bother with (sums below about 1e-33).
fn sum_step(exponent: u8) -> f32 {
    if exponent > 16 { f32::from_bits(((exponent - 16) as u32) << 23) } else { 0.0 }
}

/// The inverse of `sum_step`.
fn sum_inverse_step(exponent: u8) -> f32 {
    if exponent > 16 { f32::from_bits((254 + 16 - exponent as u32) << 23) } else { 0.0 }
}

// Strategy sums are rounded stochastically: up with probability equal to the
// fraction left over, down otherwise. Each iteration adds only a sliver to a
// sum built up over many, and rounding to the nearest step would bias those
// slivers every time; random rounding is right on average, so they add up.
// Regrets round to the nearest step: their updates are as large as they are.

/// A different seed for each packing, per thread.
fn next_seed() -> u32 {
    thread_local!(static SEED: std::cell::Cell<u32> = const { std::cell::Cell::new(0x2545_F491) });
    SEED.with(|s| {
        let seed = s.get().wrapping_add(0x6D2B_79F5);
        s.set(seed);
        seed
    })
}

/// A number in [0, 1) that looks random, from a hash of `seed` and `i`: no
/// state carried from one number to the next, so the loops still vectorize.
fn dither(seed: u32, i: usize) -> f32 {
    let h = ((i as u32).wrapping_mul(0x9E37_79B1) ^ seed).wrapping_mul(0x85EB_CA77);
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// The value of one step when `max` must fit in `steps` steps, and its
/// inverse; both zero when `max` is zero (or not finite).
fn packing_scale<T: Into<f32>>(max: f32, steps: T) -> (f32, f32) {
    if max > 0.0 && max.is_finite() {
        let scale = max / steps.into();
        (scale, 1.0 / scale)
    } else {
        (0.0, 0.0)
    }
}

pub struct PostflopSolver {
    pub game: PostflopGame,
    data: Vec<NodeData>,
    iteration: u32,
    role: Role,
    /// For a solution loaded from the library: each player's values (then
    /// best-response values) per hand at each first deal, saved when the
    /// whole spot was solved. With them, the first street can be measured
    /// and its hands valued without the rest of the tree.
    library: Option<[HashMap<usize, Vec<f32>>; 2]>,
}

/// Turns per-hand regrets into a strategy: each action in proportion to its
/// positive regret, or uniform if none is positive. Loops run along hands,
/// which sit next to each other in memory.
fn regret_matching(regret: &[i16], n_actions: usize, n_hands: usize) -> Vec<f32> {
    // The node's regret scale cancels out.
    normalize(regret, n_actions, n_hands, |r| r.max(0) as f32)
}

/// Each hand's `weight(x)` over the actions, scaled to sum to 1, or uniform
/// where they sum to 0.
fn normalize<T: Copy, F: Real>(data: &[T], n_actions: usize, n_hands: usize, weight: impl Fn(T) -> F) -> Vec<F> {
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

/// River values already computed elsewhere (by other threads or workers),
/// by chance node: one value per hand for CFR, values then best-response
/// values for evaluation.
type Given<'a> = Option<&'a HashMap<usize, Vec<f32>>>;

/// Returns the counterfactual value of each of `player`'s hands at `node`,
/// and updates `player`'s regrets and average strategy below it. `data`
/// holds the nodes from `base` on.
#[allow(clippy::too_many_arguments)]
fn cfr(
    game: &PostflopGame,
    data: &mut [NodeData],
    base: usize,
    d: Discounts,
    node: usize,
    player: usize,
    own_reach: &[f32],
    opp_reach: &[f32],
    given: Given,
) -> Vec<f32> {
    let n_hands = game.hands[player].len();
    let (actor, children) = match &game.tree.nodes[node] {
        Node::Decision { player: p, children, .. } => (*p, children),
        Node::Chance { cards, .. } => {
            if let Some(values) = given {
                return values.get(&node).cloned().unwrap_or_else(|| vec![0.0; n_hands]);
            }
            let mut values = vec![0.0; n_hands];
            for k in 0..cards.len() {
                let v = river_value(game, data, base, d, node, k, player, own_reach, opp_reach);
                add_to(&mut values, &v);
            }
            return values;
        }
        terminal => return game.terminal_values(terminal, player, opp_reach),
    };
    // No shortcut when the opponent never gets here: the values are all
    // zero, but the player's average strategy must still take in this
    // iteration's strategy (weighted by their own reach), or it freezes at
    // whatever it was when the opponent last came here, and a best response
    // exploits that.
    let n_actions = children.len();
    let n_actor = game.hands[actor].len();
    let strategy = regret_matching(&data[node - base].regret, n_actions, n_actor);
    let mut values = vec![0.0; n_hands];

    if actor != player {
        let mut reach = vec![0.0; n_actor];
        for (&child, s) in children.iter().zip(strategy.chunks_exact(n_actor)) {
            for ((r, &o), &p) in reach.iter_mut().zip(opp_reach).zip(s) {
                *r = o * p;
            }
            let v = cfr(game, data, base, d, child, player, own_reach, &reach, given);
            add_to(&mut values, &v);
        }
        return values;
    }

    let mut action_values = vec![0.0; n_actions * n_hands];
    let mut reach = vec![0.0; n_hands];
    for ((&child, s), av) in children.iter().zip(strategy.chunks_exact(n_hands)).zip(action_values.chunks_exact_mut(n_hands)) {
        for ((r, &o), &p) in reach.iter_mut().zip(own_reach).zip(s) {
            *r = o * p;
        }
        av.copy_from_slice(&cfr(game, data, base, d, child, player, &reach, opp_reach, given));
        for ((v, &cv), &p) in values.iter_mut().zip(av.iter()).zip(s) {
            *v += p * cv;
        }
    }

    let node_data = &mut data[node - base];
    let (mut regret, mut strategy_sum) = (node_data.regrets(), node_data.sums());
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
    node_data.set_regrets(&regret);
    node_data.set_sums(&strategy_sum, n_hands);
    values
}

/// River card `k`'s share of chance node `node`'s value: the river below,
/// with hands that hold the card removed, weighted by how often it comes.
#[allow(clippy::too_many_arguments)]
fn river_value(
    game: &PostflopGame,
    data: &mut [NodeData],
    base: usize,
    d: Discounts,
    node: usize,
    k: usize,
    player: usize,
    own_reach: &[f32],
    opp_reach: &[f32],
) -> Vec<f32> {
    let Node::Chance { cards, children, .. } = &game.tree.nodes[node] else { unreachable!("not a chance node") };
    let card = cards[k];
    let own = game.without_card(player, own_reach, card);
    let opp = game.without_card(1 - player, opp_reach, card);
    let mut values = cfr(game, data, base, d, children[k], player, &own, &opp, None);
    game.weigh_river(player, &mut values, cards, card);
    values
}

fn add_to(total: &mut [f32], values: &[f32]) {
    for (t, v) in total.iter_mut().zip(values) {
        *t += v;
    }
}

/// How many threads to solve rivers on.
fn thread_count() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        static COUNT: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        *COUNT.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
    }
}

/// Splits `0..n` into at most `parts` runs of consecutive numbers.
fn split_runs(n: usize, parts: usize) -> Vec<std::ops::Range<usize>> {
    let parts = parts.clamp(1, n.max(1));
    (0..parts).map(|g| g * n / parts..(g + 1) * n / parts).filter(|r| !r.is_empty()).collect()
}

/// Where a line of play leads, from `PostflopSolver::follow`.
#[derive(Clone, Debug)]
pub struct Followed {
    pub node: usize,
    /// Each player's hand reach under the average strategy (and zero for
    /// hands that hold the dealt river card).
    pub reach: [Vec<f64>; 2],
    /// The cards dealt along the line (turn, river).
    pub dealt: Vec<Card>,
    /// Who took each step: 0 or 1 for actions, `None` for a dealt card.
    pub actors: Vec<Option<usize>>,
}

/// Which part of the tree a solver instance learns. Solving a turn spot can
/// be split up: one instance takes the turn, others each take some of the
/// river cards, and they trade reach and values every pass (see
/// `chance_reach`, `river_pass` and `finish_pass`).
#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    /// The whole tree.
    Full,
    /// The turn only: the rivers' values come from elsewhere.
    Turn,
    /// The subtrees after these cards of the first deal (indices into
    /// `deal_cards`): river cards for a turn spot, turn cards for a flop spot.
    Rivers(Vec<usize>),
}

/// The two kinds of pass over the tree.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pass {
    /// Learn: update regrets and average strategies.
    Cfr,
    /// Measure: values of the average strategy, and of a best response.
    Evaluate,
}

/// Both players' reach at one chance node, for one pass.
struct Job {
    node: usize,
    /// Empty for evaluation, which needs only the opponent's reach.
    own: Vec<f32>,
    opp: Vec<f32>,
}

impl PostflopSolver {
    pub fn new(game: PostflopGame) -> PostflopSolver {
        PostflopSolver::with_role(game, Role::Full)
    }

    pub fn with_role(game: PostflopGame, role: Role) -> PostflopSolver {
        let owned = |node: usize| match (&role, game.node_card[node]) {
            (Role::Full, _) | (Role::Turn, None) => true,
            (Role::Rivers(ks), Some(k)) => ks.contains(&k),
            _ => false,
        };
        let data = game
            .tree
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| match node {
                Node::Decision { player, actions, .. } if owned(i) => {
                    NodeData::zeros(actions.len(), game.hands[*player].len())
                }
                _ => NodeData::default(),
            })
            .collect();
        PostflopSolver { game, data, iteration: 0, role, library: None }
    }

    pub fn role(&self) -> &Role {
        &self.role
    }

    pub fn iterations(&self) -> u32 {
        self.iteration
    }

    /// Runs `iterations` iterations, solving the rivers on several threads
    /// where the platform has them.
    pub fn run(&mut self, iterations: u32) {
        assert_eq!(self.role, Role::Full, "only a full solver can run on its own");
        for _ in 0..iterations {
            let d = Discounts::for_iteration(self.begin_iteration());
            for player in 0..2 {
                let jobs = self.jobs(player, Pass::Cfr);
                let values = self.rivers_cfr_threaded(&jobs, d, player);
                self.finish_cfr(d, player, &values);
            }
        }
    }

    /// Starts an iteration and returns its number, for split solving.
    pub fn begin_iteration(&mut self) -> u32 {
        self.iteration += 1;
        self.iteration
    }

    /// The weight of each river card: one over the cards that can come for
    /// a given pair of hands (48 unseen, less the 4 in the two hands).
    fn chance_weight(cards: &[Card]) -> f64 {
        1.0 / (cards.len() as f64 - 4.0)
    }

    /// Phase 1 of a pass: both players' reach at every chance node, walking
    /// the turn top-down with the current strategy (CFR) or the average
    /// strategy (evaluation). Chance nodes the opponent never reaches get
    /// zero reach.
    fn jobs(&self, player: usize, pass: Pass) -> Vec<Job> {
        let n = [self.game.hands[player].len(), self.game.hands[1 - player].len()];
        let mut found: HashMap<usize, Job> = HashMap::new();
        let own = if pass == Pass::Cfr { to_f32(&self.game.weights[player]) } else { vec![] };
        self.collect_jobs(0, player, pass, own, to_f32(&self.game.weights[1 - player]), &mut found);
        self.game
            .chances
            .iter()
            .map(|&node| {
                found.remove(&node).unwrap_or_else(|| Job {
                    node,
                    own: if pass == Pass::Cfr { vec![0.0; n[0]] } else { vec![] },
                    opp: vec![0.0; n[1]],
                })
            })
            .collect()
    }

    fn collect_jobs(&self, node: usize, player: usize, pass: Pass, own: Vec<f32>, opp: Vec<f32>, found: &mut HashMap<usize, Job>) {
        match &self.game.tree.nodes[node] {
            Node::Chance { .. } => {
                found.insert(node, Job { node, own, opp });
            }
            Node::Decision { player: actor, children, .. } => {
                let n = self.game.hands[*actor].len();
                let strategy = match pass {
                    Pass::Cfr => regret_matching(&self.data[node].regret, children.len(), n),
                    Pass::Evaluate => self.average_strategy_f32(node),
                };
                for (&child, s) in children.iter().zip(strategy.chunks_exact(n)) {
                    let scale = |reach: &[f32]| reach.iter().zip(s).map(|(r, p)| r * p).collect::<Vec<f32>>();
                    if *actor == player {
                        let own = if own.is_empty() { vec![] } else { scale(&own) };
                        self.collect_jobs(child, player, pass, own, opp.clone(), found);
                    } else {
                        self.collect_jobs(child, player, pass, own.clone(), scale(&opp), found);
                    }
                }
            }
            _ => {}
        }
    }

    /// Phase 2 of a CFR pass on this instance's threads: the summed river
    /// values at every job's chance node.
    fn rivers_cfr_threaded(&mut self, jobs: &[Job], d: Discounts, player: usize) -> HashMap<usize, Vec<f32>> {
        let n_cards = self.game.deal_cards.len();
        let n_hands = self.game.hands[player].len();
        if jobs.is_empty() {
            return HashMap::new();
        }
        let groups = split_runs(n_cards, thread_count());
        let game = &self.game;

        // Each group of cards gets, for every chance node, the contiguous
        // block of nodes under its cards: the tree is built depth first.
        let mut ranges: Vec<(usize, usize, usize, usize)> = Vec::new(); // start, end, group, job
        for (j, job) in jobs.iter().enumerate() {
            let Node::Chance { children, .. } = &game.tree.nodes[job.node] else { unreachable!() };
            for (g, ks) in groups.iter().enumerate() {
                let end = if ks.end < n_cards { children[ks.end] } else { game.subtree_end[job.node] };
                ranges.push((children[ks.start], end, g, j));
            }
        }
        ranges.sort_unstable();
        let mut pieces: Vec<Vec<(usize, usize, &mut [NodeData])>> = groups.iter().map(|_| Vec::new()).collect();
        let (mut rest, mut offset) = (&mut self.data[..], 0);
        for (start, end, g, j) in ranges {
            let (_, tail) = rest.split_at_mut(start - offset);
            let (piece, tail) = tail.split_at_mut(end - start);
            pieces[g].push((j, start, piece));
            rest = tail;
            offset = end;
        }

        let work = |ks: std::ops::Range<usize>, mine: Vec<(usize, usize, &mut [NodeData])>| {
            let mut out = vec![vec![0.0f32; n_hands]; jobs.len()];
            for (j, base, slice) in mine {
                let job = &jobs[j];
                for k in ks.clone() {
                    let v = river_value(game, slice, base, d, job.node, k, player, &job.own, &job.opp);
                    add_to(&mut out[j], &v);
                }
            }
            out
        };
        let results: Vec<Vec<Vec<f32>>> = if groups.len() == 1 {
            vec![work(groups[0].clone(), pieces.pop().unwrap())]
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> = groups
                    .iter()
                    .cloned()
                    .zip(pieces)
                    .map(|(ks, mine)| scope.spawn(move || work(ks, mine)))
                    .collect();
                handles.into_iter().map(|h| h.join().expect("river thread panicked")).collect()
            })
        };
        sum_by_job(jobs, results)
    }

    /// Phase 2 of an evaluation pass on this instance's threads.
    fn rivers_evaluate_threaded(&self, jobs: &[Job], player: usize) -> HashMap<usize, Vec<f32>> {
        if jobs.is_empty() {
            return HashMap::new();
        }
        let groups = split_runs(self.game.deal_cards.len(), thread_count());
        let work = |ks: std::ops::Range<usize>| -> Vec<Vec<f32>> {
            jobs.iter().map(|job| self.rivers_evaluate(job, ks.clone(), player)).collect()
        };
        let results: Vec<Vec<Vec<f32>>> = if groups.len() == 1 {
            vec![work(groups[0].clone())]
        } else {
            std::thread::scope(|scope| {
                let handles: Vec<_> = groups.iter().cloned().map(|ks| scope.spawn(move || work(ks))).collect();
                handles.into_iter().map(|h| h.join().expect("river thread panicked")).collect()
            })
        };
        sum_by_job(jobs, results)
    }

    /// Values then best-response values of the rivers `ks` at `job`.
    fn rivers_evaluate(&self, job: &Job, ks: impl Iterator<Item = usize>, player: usize) -> Vec<f32> {
        let n_hands = self.game.hands[player].len();
        let mut out = vec![0.0; 2 * n_hands];
        for k in ks {
            let (ev, br) = self.river_evaluate(job.node, k, player, &job.opp);
            add_to(&mut out[..n_hands], &ev);
            add_to(&mut out[n_hands..], &br);
        }
        out
    }

    /// River card `k`'s share of a chance node's values, as in `river_value`.
    fn river_evaluate(&self, node: usize, k: usize, player: usize, opp_reach: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let Node::Chance { cards, children, .. } = &self.game.tree.nodes[node] else { unreachable!() };
        let card = cards[k];
        let opp = self.game.without_card(1 - player, opp_reach, card);
        let (mut ev, mut br) = self.evaluate(children[k], player, &opp, None);
        self.game.weigh_river(player, &mut ev, cards, card);
        self.game.weigh_river(player, &mut br, cards, card);
        (ev, br)
    }

    /// Phase 3 of a CFR pass: the turn, bottom-up, with the rivers' values.
    fn finish_cfr(&mut self, d: Discounts, player: usize, rivers: &HashMap<usize, Vec<f32>>) {
        let own = to_f32(&self.game.weights[player]);
        let opp = to_f32(&self.game.weights[1 - player]);
        cfr(&self.game, &mut self.data, 0, d, 0, player, &own, &opp, Some(rivers));
    }

    /// Phase 3 of an evaluation pass: average chips per hand for `player`
    /// from their range as a whole, playing the solution and playing a best
    /// response to it.
    fn finish_evaluate(&self, player: usize, rivers: &HashMap<usize, Vec<f32>>) -> (f64, f64) {
        let (own, opp) = (&self.game.weights[player], &self.game.weights[1 - player]);
        let (ev, br) = self.evaluate(0, player, &to_f32(opp), Some(rivers));
        let pairs: f64 = self.game.compatible_reach(player, opp).iter().zip(own).map(|(c, w)| c * w).sum();
        let average = |values: &[f32]| values.iter().zip(own).map(|(&v, w)| v as f64 * w).sum::<f64>() / pairs;
        (average(&ev), average(&br))
    }

    // --- Split solving: the turn on one instance, rivers on others. --------
    //
    // Per iteration, call `begin_iteration` on every instance, then for each
    // player: `chance_reach` on the turn instance; `river_pass` on each river
    // instance with that reach; add up their outputs; `finish_pass` on the
    // turn instance with the sum. Evaluation passes work the same way, with
    // `finish_pass` returning the player's values. Numbers travel as flat f32
    // lists, one block per chance node in `game.chances` order.

    /// Phase 1 for split solving: per chance node, the player's reach (CFR
    /// only) then the opponent's.
    pub fn chance_reach(&self, player: usize, pass: Pass) -> Vec<f32> {
        self.jobs(player, pass).into_iter().flat_map(|job| job.own.into_iter().chain(job.opp)).collect()
    }

    /// Phase 2 for split solving, on a river instance: per chance node, the
    /// values of this instance's rivers (CFR), or values then best-response
    /// values (evaluation).
    pub fn river_pass(&mut self, iteration: u32, player: usize, pass: Pass, reach: &[f32]) -> Result<Vec<f32>, String> {
        let Role::Rivers(ks) = self.role.clone() else { return Err("Not a river instance".into()) };
        let jobs = self.split_jobs(player, pass, reach)?;
        self.iteration = iteration;
        let mut out = Vec::new();
        for job in &jobs {
            match pass {
                Pass::Cfr => {
                    let d = Discounts::for_iteration(iteration);
                    let mut values = vec![0.0; self.game.hands[player].len()];
                    for &k in &ks {
                        let v = river_value(&self.game, &mut self.data, 0, d, job.node, k, player, &job.own, &job.opp);
                        add_to(&mut values, &v);
                    }
                    out.extend(values);
                }
                Pass::Evaluate => out.extend(self.rivers_evaluate(job, ks.iter().copied(), player)),
            }
        }
        Ok(out)
    }

    /// Phase 3 for split solving, on the turn instance, with the river
    /// instances' outputs added up. An evaluation pass returns the player's
    /// average value and best-response value per hand, in chips.
    pub fn finish_pass(&mut self, player: usize, pass: Pass, values: &[f32]) -> Result<Option<(f64, f64)>, String> {
        if self.role != Role::Turn {
            return Err("Not the turn instance".into());
        }
        let n = self.game.hands[player].len() * if pass == Pass::Cfr { 1 } else { 2 };
        if values.len() != n * self.game.chances.len() {
            return Err("Wrong number of river values".into());
        }
        let rivers: HashMap<usize, Vec<f32>> =
            self.game.chances.iter().zip(values.chunks_exact(n.max(1))).map(|(&c, v)| (c, v.to_vec())).collect();
        Ok(match pass {
            Pass::Cfr => {
                self.finish_cfr(Discounts::for_iteration(self.iteration), player, &rivers);
                None
            }
            Pass::Evaluate => Some(self.finish_evaluate(player, &rivers)),
        })
    }

    fn split_jobs(&self, player: usize, pass: Pass, reach: &[f32]) -> Result<Vec<Job>, String> {
        let (n_own, n_opp) = (self.game.hands[player].len(), self.game.hands[1 - player].len());
        let n_own = if pass == Pass::Cfr { n_own } else { 0 };
        if reach.len() != (n_own + n_opp) * self.game.chances.len() {
            return Err("Wrong amount of reach".into());
        }
        Ok(self
            .game
            .chances
            .iter()
            .zip(reach.chunks_exact((n_own + n_opp).max(1)))
            .map(|(&node, block)| Job { node, own: block[..n_own].to_vec(), opp: block[n_own..].to_vec() })
            .collect())
    }

    /// The average-strategy sums a river instance has learned, to hand to
    /// the turn instance when solving ends.
    pub fn export_sums(&self) -> Vec<f32> {
        self.owned_nodes().flat_map(|i| self.data[i].sums()).collect()
    }

    /// Takes in a river instance's `export_sums`, so this instance holds
    /// the whole solution and can show it.
    pub fn import_sums(&mut self, cards: &[usize], sums: &[f32]) -> Result<(), String> {
        let mut at = 0;
        for i in 0..self.game.tree.nodes.len() {
            let Node::Decision { player, actions, .. } = &self.game.tree.nodes[i] else { continue };
            if !self.game.node_card[i].is_some_and(|k| cards.contains(&k)) {
                continue;
            }
            let size = actions.len() * self.game.hands[*player].len();
            let block = sums.get(at..at + size).ok_or("Too few strategy sums")?;
            self.data[i].set_sums(block, self.game.hands[*player].len());
            at += size;
        }
        if at != sums.len() {
            return Err("Too many strategy sums".into());
        }
        Ok(())
    }

    // --- The library: a whole solve kept as its first street. -------------
    //
    // A full solve of a flop needs every turn and river, far too much to
    // keep. The library keeps only the first street's strategy sums and the
    // values at each first deal: enough to show and train the first street,
    // and to start a solve of any turn from the ranges that reach it.

    /// Strategy sums of the decisions before the first deal, in node order.
    pub fn first_street_sums(&self) -> Vec<f32> {
        self.first_street().flat_map(|i| self.data[i].sums()).collect()
    }

    /// Each player's values then best-response values per hand at each first
    /// deal (in `game.chances` order), with both players playing the average
    /// strategy. Only a full solver has the rest of the tree to work them out.
    pub fn first_deal_values(&self) -> [Vec<f32>; 2] {
        [0, 1].map(|player| {
            let jobs = self.jobs(player, Pass::Evaluate);
            let values = self.rivers_evaluate_threaded(&jobs, player);
            self.game.chances.iter().flat_map(|c| values.get(c).cloned().unwrap_or_default()).collect()
        })
    }

    /// Loads a library solution into an instance that holds the first street
    /// (`Role::Turn`), from `first_street_sums` and `first_deal_values`.
    pub fn load_library(&mut self, sums: &[f32], values: [&[f32]; 2]) -> Result<(), String> {
        if self.role != Role::Turn {
            return Err("A library solution loads into a first-street instance".into());
        }
        let nodes: Vec<usize> = self.first_street().collect();
        let mut at = 0;
        for i in nodes {
            let (size, n_hands) = (self.data[i].strategy_sum.len(), self.data[i].sum_exponent.len());
            self.data[i].set_sums(sums.get(at..at + size).ok_or("Too few strategy sums")?, n_hands);
            at += size;
        }
        if at != sums.len() {
            return Err("Too many strategy sums".into());
        }
        let mut library = [HashMap::new(), HashMap::new()];
        for player in 0..2 {
            let n = 2 * self.game.hands[player].len();
            if values[player].len() != n * self.game.chances.len() {
                return Err("Wrong number of values".into());
            }
            for (&c, v) in self.game.chances.iter().zip(values[player].chunks_exact(n.max(1))) {
                library[player].insert(c, v.to_vec());
            }
        }
        self.library = Some(library);
        Ok(())
    }

    /// Whether this is a library solution, which ends at the first deal.
    pub fn is_library(&self) -> bool {
        self.library.is_some()
    }

    /// Decisions before the first deal.
    fn first_street(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.data.len()).filter(|&i| {
            self.game.node_card[i].is_none() && matches!(self.game.tree.nodes[i], Node::Decision { .. })
        })
    }

    /// The tree config, ranges and board that make the spot after `line`
    /// (ending with a dealt card) a spot of its own, as `solve_start`
    /// parameters: the board with the cards dealt, the pot and stacks there,
    /// and each player's range as the hands that reach it, weighted.
    pub fn subgame(&self, line: &[&str]) -> Result<Subgame, String> {
        let at = self.follow(line)?;
        if line.is_empty() || at.actors.last() != Some(&None) {
            return Err("A subgame starts just after a card is dealt".into());
        }
        let put_in = match &self.game.tree.nodes[at.node] {
            Node::Decision { put_in, .. } => put_in[0],
            Node::Chance { put_in, .. } => *put_in,
            Node::Showdown { put_in, .. } => *put_in,
            Node::Fold { .. } => return Err("The hand is over".into()),
        };
        let mut board = self.game.board.clone();
        board.extend(&at.dealt);
        let ranges = [0, 1].map(|p| {
            self.game.hands[p]
                .iter()
                .zip(&at.reach[p])
                .filter(|&(_, &w)| w > 1e-6)
                .map(|(h, &w)| (*h, w.min(1.0)))
                .collect::<Vec<_>>()
        });
        Ok(Subgame { board, pot: self.game.pot() + 2.0 * put_in, stack: self.game.tree.config.stack - put_in, ranges })
    }

    fn owned_nodes(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.data.len()).filter(|&i| !self.data[i].strategy_sum.is_empty())
    }

    /// The average strategy at a decision node, `[action * n_hands + hand]`.
    /// This, not the current strategy, is what converges to equilibrium.
    pub fn average_strategy(&self, node: usize) -> Vec<f64> {
        let Node::Decision { player, actions, .. } = &self.game.tree.nodes[node] else {
            panic!("node {node} is not a decision");
        };
        let (n_actions, n_hands) = (actions.len(), self.game.hands[*player].len());
        normalize(&self.sums(node, n_actions * n_hands), n_actions, n_hands, |x| x as f64)
    }

    /// A node's average-strategy sums, or zeros (a uniform strategy) where
    /// this instance has none, such as the rivers of a split solve that has
    /// not gathered them yet.
    fn sums(&self, node: usize, size: usize) -> Vec<f32> {
        let data = &self.data[node];
        if data.strategy_sum.len() == size { data.sums() } else { vec![0.0; size] }
    }

    /// The same in f32, for the walks over the tree.
    fn average_strategy_f32(&self, node: usize) -> Vec<f32> {
        let Node::Decision { player, actions, .. } = &self.game.tree.nodes[node] else {
            panic!("node {node} is not a decision");
        };
        let (n_actions, n_hands) = (actions.len(), self.game.hands[*player].len());
        normalize(&self.sums(node, n_actions * n_hands), n_actions, n_hands, |x| x)
    }

    /// Values of `player`'s hands when the opponent plays the average
    /// strategy: `.0` with `player` playing it too, `.1` with `player`
    /// playing the best possible counter-strategy. Both come from one walk:
    /// the opponent's reach, and so every terminal value, is the same.
    fn evaluate(&self, node: usize, player: usize, opp_reach: &[f32], given: Given) -> (Vec<f32>, Vec<f32>) {
        let n_hands = self.game.hands[player].len();
        let (actor, children) = match &self.game.tree.nodes[node] {
            Node::Decision { player: p, children, .. } => (*p, children),
            Node::Chance { cards, .. } => {
                if let Some(values) = given.or(self.library.as_ref().map(|l| &l[player])) {
                    return match values.get(&node) {
                        Some(v) => (v[..n_hands].to_vec(), v[n_hands..].to_vec()),
                        None => (vec![0.0; n_hands], vec![0.0; n_hands]),
                    };
                }
                let (mut ev, mut br) = (vec![0.0; n_hands], vec![0.0; n_hands]);
                for k in 0..cards.len() {
                    let (e, b) = self.river_evaluate(node, k, player, opp_reach);
                    add_to(&mut ev, &e);
                    add_to(&mut br, &b);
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
                let (child_ev, child_br) = self.evaluate(child, player, opp_reach, given);
                for i in 0..n_hands {
                    ev[i] += strategy[a * n_hands + i] * child_ev[i];
                    br[i] = br[i].max(child_br[i]);
                }
            } else {
                let reach: Vec<f32> =
                    opp_reach.iter().enumerate().map(|(j, r)| r * strategy[a * n_actor + j]).collect();
                let (child_ev, child_br) = self.evaluate(child, player, &reach, given);
                add_to(&mut ev, &child_ev);
                add_to(&mut br, &child_br);
            }
        }
        (ev, br)
    }

    /// Exploitability and expected values together, for the cost of one.
    pub fn measure(&self) -> Measure {
        let [(ev0, br0), (ev1, br1)] = [0, 1].map(|player| {
            if let Some(library) = &self.library {
                return self.finish_evaluate(player, &library[player]);
            }
            let jobs = self.jobs(player, Pass::Evaluate);
            let rivers = self.rivers_evaluate_threaded(&jobs, player);
            self.finish_evaluate(player, &rivers)
        });
        Measure::from_values([ev0, ev1], [br0, br1], self.game.pot())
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
            dealt: Vec::new(),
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
                        _ => return Err(format!("Expected a card to deal, got \"{step}\"")),
                    };
                    let Some(k) = cards.iter().position(|&c| c == card) else {
                        return Err(format!("{} is already on the board", card_name(card)));
                    };
                    for p in 0..2 {
                        at.reach[p] = game.without_card(p, &at.reach[p], card);
                    }
                    at.node = children[k];
                    at.dealt.push(card);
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
            Node::Chance { .. } => return Err("The next card has not been dealt".into()),
            _ => return Err("The hand is already over".into()),
        };
        let n = self.game.hands[p].len();
        if hand >= n {
            return Err("No such hand".into());
        }
        if at.dealt.iter().any(|c| self.game.hands[p][hand].contains(c)) {
            return Err("This hand holds a card that was dealt".into());
        }
        let compatible = self.game.compatible_reach(p, &at.reach[1 - p])[hand];
        if compatible <= 0.0 {
            return Err("The opponent can never be here against this hand".into());
        }
        let half_pot = self.game.pot() / 2.0;
        let evs = children
            .iter()
            .map(|&child| self.evaluate(child, p, &to_f32(&at.reach[1 - p]), None).0[hand] as f64 / compatible + half_pot)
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
                Node::Chance { .. } if self.library.is_some() => break,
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
                let strength = &self.game.eval(board).strength;
                let mine = strength[player][hands[player]];
                let theirs = strength[1 - player][hands[1 - player]];
                (half_pot + put_in) * ((mine > theirs) as i32 - (mine < theirs) as i32) as f64
            }
            _ => return Err("The hand is not over yet".into()),
        };
        Ok(won + half_pot)
    }
}

/// A spot within a spot, from `PostflopSolver::subgame`.
#[derive(Clone, Debug)]
pub struct Subgame {
    pub board: Vec<Card>,
    pub pot: f64,
    pub stack: f64,
    /// Each player's hands that reach it, with their weights.
    pub ranges: [Vec<(Hand, f64)>; 2],
}

/// How good the current solution is.
#[derive(Clone, Copy, Debug)]
pub struct Measure {
    /// What a perfect counter-strategy would gain, in % of the starting pot.
    pub exploitability: f64,
    /// Expected chips for [OOP, IP] playing the solution; they sum to zero.
    pub ev: [f64; 2],
}

impl Measure {
    /// From each player's average value playing the solution and playing a
    /// best response, in chips per hand.
    pub fn from_values(ev: [f64; 2], best_response: [f64; 2], pot: f64) -> Measure {
        Measure { exploitability: (best_response[0] + best_response[1]) / 2.0 / pot * 100.0, ev }
    }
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
    use crate::holdem::cards::eval_best;
    use crate::holdem::range::make_hand;
    use crate::holdem::tree::StreetSizes;

    fn river_config(oop_bets: Vec<f64>, ip_bets: Vec<f64>) -> TreeConfig {
        TreeConfig {
            pot: 10.0,
            stack: 100.0,
            flop: StreetSizes::default(),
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
            flop: StreetSizes::default(),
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
        for &card in &turn.game.deal_cards {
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
            flop: StreetSizes::default(),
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

    /// With no betting allowed on the flop, a flop spot is the average of the
    /// 49 turn spots, each weighted by how many pairs of hands can see that
    /// turn card; each turn spot has its own rivers and betting.
    #[test]
    fn flop_without_betting_averages_the_turns() {
        let (board, oop, ip) = ("Ks 7d 2c", "AK,KQ,99,77,QJs,T8s", "AA,KJ,TT,QTs,86s");
        let cfg = TreeConfig {
            pot: 10.0,
            stack: 100.0,
            flop: StreetSizes::default(),
            turn: StreetSizes { bets: [vec![0.66], vec![0.66]], raises: [vec![], vec![]], all_in: false },
            river: StreetSizes { bets: [vec![1.0], vec![1.0]], raises: [vec![], vec![]], all_in: false },
            max_raises: 2,
        };
        let mut flop = PostflopSolver::new(game(board, oop, ip, cfg.clone()));
        flop.run(400);
        assert!(flop.exploitability() < 0.1, "flop exploitability {}", flop.exploitability());

        let (mut weighted_ev, mut total_pairs) = (0.0, 0.0);
        for &card in &flop.game.deal_cards {
            let turn_board = format!("{board} {}", card_name(card));
            let mut turn = PostflopSolver::new(game(&turn_board, oop, ip, cfg.clone()));
            turn.run(400);
            let g = &turn.game;
            let pairs: f64 = g.compatible_reach(0, &g.weights[1]).iter().zip(&g.weights[0]).map(|(c, w)| c * w).sum();
            weighted_ev += pairs * turn.expected_values()[0];
            total_pairs += pairs;
        }
        let expected = weighted_ev / total_pairs;
        let got = flop.expected_values()[0];
        assert!((got - expected).abs() < 0.02, "flop EV {got}, average of turns {expected}");
    }

    /// All-in on the flop: the call's value is exactly the equity over every
    /// turn and river that can come (45 x 44 in order).
    #[test]
    fn flop_all_in_is_worth_its_equity() {
        let cfg = TreeConfig {
            pot: 10.0,
            stack: 100.0,
            flop: StreetSizes { bets: [vec![], vec![]], raises: [vec![], vec![]], all_in: true },
            turn: StreetSizes::default(),
            river: StreetSizes::default(),
            max_raises: 3,
        };
        let solver = PostflopSolver::new(game("As Kd 7c", "QsQh", "AhJh", cfg));
        let detail = solver.hand_detail(&["All-in 100"], 0).unwrap();

        let (queens, ace_jack) = (parse_cards("QsQh").unwrap(), parse_cards("AhJh").unwrap());
        let board = parse_cards("As Kd 7c").unwrap();
        let live: Vec<Card> = (0..52).filter(|c| !board.contains(c) && !queens.contains(c) && !ace_jack.contains(c)).collect();
        let (mut wins, mut losses, mut runouts) = (0, 0, 0);
        for &turn in &live {
            for &river in live.iter().filter(|&&r| r != turn) {
                let full = |hand: &[Card]| eval_best(&[&board[..], &[turn, river], hand].concat());
                let (a, b) = (full(&ace_jack), full(&queens));
                wins += (a > b) as i32;
                losses += (a < b) as i32;
                runouts += 1;
            }
        }
        assert_eq!(runouts, 45 * 44);
        let call = 105.0 * (wins - losses) as f64 / runouts as f64 + 5.0;
        assert!((detail.evs[1] - call).abs() < 1e-4, "call EV {}, expected {call}", detail.evs[1]);
    }

    /// A line the opponent stops taking still needs the player's average
    /// strategy kept up to date. Here AA always bets the turn after the first
    /// iteration, so IP's spot after a check goes unvisited; it must still
    /// settle on checking behind with KQ, or AA could exploit it by checking.
    /// This used to stay 7% of the pot exploitable.
    #[test]
    fn lines_the_opponent_abandons_still_converge() {
        let cfg = TreeConfig {
            pot: 20.0,
            stack: 90.0,
            flop: StreetSizes::default(),
            turn: StreetSizes { bets: [vec![0.66], vec![0.66]], raises: [vec![], vec![]], all_in: false },
            river: StreetSizes::default(),
            max_raises: 3,
        };
        let mut solver = PostflopSolver::new(game("Ks 7d 2c 9h", "AA", "KQ", cfg));
        solver.run(200);
        assert!(solver.exploitability() < 0.01, "exploitability {}", solver.exploitability());
    }

    /// Solves the same turn spot `iterations` times over two ways: in one
    /// instance, and split as the web app's workers do it (one instance for
    /// the turn, three for a third of the river cards each). Returns both,
    /// and the split instances' own measurement before gathering.
    fn solve_both_ways(iterations: u32) -> (PostflopSolver, PostflopSolver, Measure) {
        let cfg = TreeConfig {
            pot: 20.0,
            stack: 90.0,
            flop: StreetSizes::default(),
            turn: StreetSizes { bets: [vec![0.66], vec![0.66]], raises: [vec![], vec![]], all_in: true },
            river: StreetSizes { bets: [vec![0.75], vec![0.75]], raises: [vec![1.0], vec![1.0]], all_in: true },
            max_raises: 2,
        };
        let spot = || game("Ks 7d 2c 9h", "AK,KQ,K9s,99,77,22,QJs,JTs,T8s,86s,A5s", "AA,KJ,KT,TT,88,QTs,86s,65s,A4s", cfg.clone());

        let mut whole = PostflopSolver::new(spot());
        whole.run(iterations);

        let mut turn = PostflopSolver::with_role(spot(), Role::Turn);
        let n_cards = turn.game.deal_cards.len();
        let shares: Vec<Vec<usize>> = (0..3).map(|w| (w..n_cards).step_by(3).collect()).collect();
        let mut rivers: Vec<PostflopSolver> =
            shares.iter().map(|ks| PostflopSolver::with_role(spot(), Role::Rivers(ks.clone()))).collect();
        let pass = |turn: &mut PostflopSolver, rivers: &mut [PostflopSolver], it: u32, player: usize, pass: Pass| {
            let reach = turn.chance_reach(player, pass);
            let mut total: Vec<f32> = Vec::new();
            for r in rivers.iter_mut() {
                let v = r.river_pass(it, player, pass, &reach).unwrap();
                if total.is_empty() {
                    total = v;
                } else {
                    add_to(&mut total, &v);
                }
            }
            turn.finish_pass(player, pass, &total).unwrap()
        };
        for _ in 0..iterations {
            let it = turn.begin_iteration();
            for player in 0..2 {
                pass(&mut turn, &mut rivers, it, player, Pass::Cfr);
            }
        }
        let values: Vec<(f64, f64)> =
            (0..2).map(|p| pass(&mut turn, &mut rivers, iterations, p, Pass::Evaluate).unwrap()).collect();
        let split = Measure::from_values([values[0].0, values[1].0], [values[0].1, values[1].1], 20.0);
        for (r, ks) in rivers.iter().zip(&shares) {
            turn.import_sums(ks, &r.export_sums()).unwrap();
        }
        (whole, turn, split)
    }

    fn max_strategy_gap(a: &PostflopSolver, b: &PostflopSolver) -> f64 {
        let lines: [&[&str]; 3] = [&[], &["Check", "Check", "Qh"], &["Bet 13.2", "Call", "2s", "Check"]];
        lines
            .iter()
            .map(|line| {
                let (x, y) = (a.follow(line).unwrap(), b.follow(line).unwrap());
                let (sx, sy) = (a.average_strategy(x.node), b.average_strategy(y.node));
                sx.iter().zip(&sy).map(|(p, q)| (p - q).abs()).fold(0.0, f64::max)
            })
            .fold(0.0, f64::max)
    }

    /// Split solving is the same algorithm as solving in one piece.
    #[test]
    fn split_solving_matches_one_solver() {
        // Early on, the two agree up to rounding.
        let (whole, turn, split) = solve_both_ways(3);
        let (one, gathered) = (whole.measure(), turn.measure());
        assert!((split.exploitability - gathered.exploitability).abs() < 1e-4, "{split:?} vs {gathered:?}");
        assert!((one.exploitability - gathered.exploitability).abs() < 1e-3 * one.exploitability, "{one:?} vs {gathered:?}");
        assert!(max_strategy_gap(&whole, &turn) < 1e-4);

        // Later, f32 rounding (sums taken in a different order) sends them
        // down slightly different paths, to equally good solutions.
        let (whole, turn, split) = solve_both_ways(60);
        let (one, gathered) = (whole.measure(), turn.measure());
        assert!((split.exploitability - gathered.exploitability).abs() < 1e-4, "{split:?} vs {gathered:?}");
        assert!((one.exploitability - gathered.exploitability).abs() < 0.05, "{one:?} vs {gathered:?}");
        assert!((one.ev[0] - gathered.ev[0]).abs() < 0.01, "{one:?} vs {gathered:?}");
        assert!(max_strategy_gap(&whole, &turn) < 0.02);
    }

    #[test]
    fn turn_spot_converges_and_follows_cards() {
        let cfg = TreeConfig {
            pot: 20.0,
            stack: 90.0,
            flop: StreetSizes::default(),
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
        assert_eq!(at.dealt, parse_cards("Qh").unwrap());
        // KQ with the queen of hearts is gone from both players' reach.
        let kq = solver.game.hand_index(0, make_hand(parse_cards("Kh").unwrap()[0], parse_cards("Qh").unwrap()[0])).unwrap();
        assert_eq!(at.reach[0][kq], 0.0);
        assert!(solver.follow(&["Check", "Check", "Ks"]).is_err());
        assert!(solver.hand_detail(&["Check", "Check", "Qh"], kq).is_err());
    }
}

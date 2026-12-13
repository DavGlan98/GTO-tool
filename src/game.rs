//! The interface every game implements so the solver can work on it.
//!
//! The solver knows nothing about poker. It only needs to walk the game tree,
//! so any two-player zero-sum game with chance and hidden information (Kuhn,
//! Leduc, and later no-limit hold'em) plugs in through this trait.

use std::collections::BTreeMap;

/// Who acts at a node of the game tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    /// The hand is over; read the result with [`Game::payoff`].
    Terminal,
    /// Nature acts (dealing cards); see [`Game::chance_outcomes`].
    Chance,
    /// Player 0 or player 1 must choose an action.
    Player(usize),
}

pub trait Game {
    type State: Clone;
    type Action: Copy;

    /// The state before anything has happened.
    fn root(&self) -> Self::State;

    fn node_kind(&self, state: &Self::State) -> NodeKind;

    /// Payoff to player 0 at a terminal state. The game is zero-sum, so
    /// player 1 receives the negative.
    fn payoff(&self, state: &Self::State) -> f64;

    /// At a chance node: every outcome with its probability (summing to 1).
    fn chance_outcomes(&self, state: &Self::State) -> Vec<(Self::Action, f64)>;

    /// At a player node: the legal actions, always in the same order for
    /// every state in the same information set.
    fn actions(&self, state: &Self::State) -> Vec<Self::Action>;

    fn next(&self, state: &Self::State, action: Self::Action) -> Self::State;

    /// What the acting player knows: states they cannot tell apart must
    /// return the same key. This is what makes the game "hidden information".
    fn info_set(&self, state: &Self::State) -> String;

    /// A human-readable name for an action, such as "Bet" or "Fold".
    fn action_label(&self, state: &Self::State, action: Self::Action) -> String;
}

/// Payoff to `player` at a terminal state.
pub fn utility<G: Game>(game: &G, state: &G::State, player: usize) -> f64 {
    let p0 = game.payoff(state);
    if player == 0 { p0 } else { -p0 }
}

/// The mixed strategy at one information set.
#[derive(Clone, Debug)]
pub struct InfoSetStrategy {
    pub actions: Vec<String>,
    pub probs: Vec<f64>,
}

/// A full strategy for both players: information-set key to its mixed strategy.
pub type Profile = BTreeMap<String, InfoSetStrategy>;

/// The probabilities to play at `key`, or uniform random if the profile never
/// reached that information set.
pub fn probs_at(profile: &Profile, key: &str, n_actions: usize) -> Vec<f64> {
    match profile.get(key) {
        Some(s) => s.probs.clone(),
        None => vec![1.0 / n_actions as f64; n_actions],
    }
}

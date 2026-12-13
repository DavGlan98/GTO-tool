//! The betting tree: every sequence of actions the players may take, given
//! the allowed bet and raise sizes, from the flop, turn or river on.
//!
//! Player 0 is out of position (OOP) and acts first on each street; player 1
//! is in position (IP). A spot starts on the flop (3 board cards), the turn
//! (4) or the river (5). When a street's betting ends with both players
//! still in, a chance node deals the next card, and a separate tree follows
//! each card.

use std::collections::HashMap;

use super::cards::Card;

/// The sizes allowed on one street.
#[derive(Clone, Debug, Default)]
pub struct StreetSizes {
    /// Opening bets as fractions of the pot, for [OOP, IP].
    pub bets: [Vec<f64>; 2],
    /// Raises as fractions of the pot after calling, for [OOP, IP].
    pub raises: [Vec<f64>; 2],
    /// Whether going all-in is always an option.
    pub all_in: bool,
}

#[derive(Clone, Debug)]
pub struct TreeConfig {
    /// Chips in the pot when the spot starts.
    pub pot: f64,
    /// Chips each player has behind when the spot starts.
    pub stack: f64,
    /// Used only by spots that start on the flop.
    pub flop: StreetSizes,
    /// Used only by spots that start on the flop or turn.
    pub turn: StreetSizes,
    pub river: StreetSizes,
    /// The most bets and raises allowed on each street.
    pub max_raises: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Street {
    Flop,
    Turn,
    River,
}

impl Street {
    fn next(self) -> Street {
        match self {
            Street::Flop => Street::Turn,
            _ => Street::River,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Fold,
    Check,
    Call,
    /// Bet or raise *to* this amount on the current street.
    Bet(f64),
    Raise(f64),
    AllIn(f64),
}

impl Action {
    pub fn label(&self) -> String {
        match *self {
            Action::Fold => "Fold".into(),
            Action::Check => "Check".into(),
            Action::Call => "Call".into(),
            Action::Bet(x) => format!("Bet {}", chips(x)),
            Action::Raise(x) => format!("Raise {}", chips(x)),
            Action::AllIn(x) => format!("All-in {}", chips(x)),
        }
    }
}

/// Formats a chip amount without needless decimals: 10, 7.5, 3.33.
pub fn chips(x: f64) -> String {
    let s = format!("{x:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Parses sizes given in percent of the pot, "50,100" or "33%, 75%",
/// into fractions [0.5, 1.0]. An empty string means no sizes.
pub fn parse_sizes(text: &str) -> Result<Vec<f64>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match s.trim_end_matches('%').trim().parse::<f64>() {
            Ok(p) if p > 0.0 => Ok(p / 100.0),
            _ => Err(format!("Bad size: {s}")),
        })
        .collect()
}

/// Amounts in nodes (`put_in`) are each player's chips put in since the
/// spot started, across streets.
#[derive(Clone, Debug)]
pub enum Node {
    /// `folder` gave up.
    Fold { folder: usize, put_in: [f64; 2] },
    /// Both players put in `put_in`, then cards are compared on final board
    /// number `board`: the starting board plus `Tree::boards[board]`.
    Showdown { put_in: f64, board: usize },
    /// The next card is dealt: child `k` follows card `cards[k]`.
    Chance { put_in: f64, cards: Vec<Card>, children: Vec<usize> },
    Decision { player: usize, put_in: [f64; 2], actions: Vec<Action>, children: Vec<usize> },
}

#[derive(Clone, Debug)]
pub struct Tree {
    pub config: TreeConfig,
    /// Node 0 is the root, OOP's first decision.
    pub nodes: Vec<Node>,
    /// The cards dealt to reach each final board, in deal order: empty for
    /// a spot that starts on the river.
    pub boards: Vec<Vec<Card>>,
}

impl Tree {
    /// Builds the tree for a spot starting on `street`, where `deck` holds
    /// the cards not on the board (unused for a river spot).
    pub fn build(config: TreeConfig, street: Street, deck: &[Card]) -> Tree {
        let tree = Tree { config, nodes: Vec::new(), boards: Vec::new() };
        let mut builder = Builder { tree, deck: deck.to_vec(), board_ids: HashMap::new() };
        let start = Spot { street, dealt: [0; 2], n_dealt: 0, put_in: [0.0, 0.0], street_start: 0.0, raises: 0 };
        builder.add_decision(0, start, false);
        builder.tree
    }
}

/// Builds a tree, numbering final boards as it meets them.
struct Builder {
    tree: Tree,
    deck: Vec<Card>,
    board_ids: HashMap<Vec<Card>, usize>,
}

impl Builder {
    fn push(&mut self, node: Node) -> usize {
        self.tree.nodes.push(node);
        self.tree.nodes.len() - 1
    }

    fn board_id(&mut self, dealt: &[Card]) -> usize {
        if let Some(&id) = self.board_ids.get(dealt) {
            return id;
        }
        let id = self.tree.boards.len();
        self.tree.boards.push(dealt.to_vec());
        self.board_ids.insert(dealt.to_vec(), id);
        id
    }

    /// Betting on the current street is over with both players in for
    /// `put_in`: a showdown, or the next card. All-in players see the rest
    /// of the cards dealt with no more betting.
    fn end_street(&mut self, spot: Spot, put_in: f64) -> usize {
        if spot.street == Street::River {
            let board = self.board_id(spot.dealt());
            return self.push(Node::Showdown { put_in, board });
        }
        let cards: Vec<Card> = self.deck.iter().copied().filter(|c| !spot.dealt().contains(c)).collect();
        let index = self.push(Node::Chance { put_in, cards: cards.clone(), children: vec![] });
        let all_in = put_in >= self.tree.config.stack - 1e-9;
        let children = cards
            .iter()
            .map(|&card| {
                let mut next = spot;
                next.dealt[next.n_dealt] = card;
                next.n_dealt += 1;
                next.street = spot.street.next();
                next.put_in = [put_in; 2];
                next.street_start = put_in;
                next.raises = 0;
                if all_in { self.end_street(next, put_in) } else { self.add_decision(0, next, false) }
            })
            .collect();
        if let Node::Chance { children: c, .. } = &mut self.tree.nodes[index] {
            *c = children;
        }
        index
    }

    /// `checked_to` is true when OOP checked and IP is now to act.
    fn add_decision(&mut self, player: usize, spot: Spot, checked_to: bool) -> usize {
        let put_in = spot.put_in;
        let index = self.push(Node::Decision { player, put_in, actions: vec![], children: vec![] });
        let cfg = self.tree.config.clone();
        let sizes = match spot.street {
            Street::Flop => &cfg.flop,
            Street::Turn => &cfg.turn,
            Street::River => &cfg.river,
        };
        let opp = 1 - player;
        let facing = put_in[opp] > put_in[player];
        let mut actions = Vec::new();
        let mut children = Vec::new();

        if facing {
            actions.push(Action::Fold);
            children.push(self.push(Node::Fold { folder: player, put_in }));
            actions.push(Action::Call);
            children.push(self.end_street(spot, put_in[opp]));
        } else {
            actions.push(Action::Check);
            let child = if checked_to {
                self.end_street(spot, put_in[0])
            } else {
                self.add_decision(opp, spot, true)
            };
            children.push(child);
        }

        // Aggressive options, if the opponent is not all-in and the cap allows.
        if put_in[opp] < cfg.stack && spot.raises < cfg.max_raises {
            let pot_after_call = cfg.pot + 2.0 * put_in[opp];
            let fractions = if facing { &sizes.raises[player] } else { &sizes.bets[player] };
            let mut amounts: Vec<f64> = fractions.iter().map(|f| put_in[opp] + f * pot_after_call).collect();
            if sizes.all_in {
                amounts.push(cfg.stack);
            }
            let mut amounts: Vec<f64> = amounts
                .into_iter()
                .map(|a| a.min(cfg.stack))
                .filter(|&a| a > put_in[opp] + 1e-9)
                .collect();
            amounts.sort_by(f64::total_cmp);
            amounts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);

            for to in amounts {
                let on_street = to - spot.street_start;
                actions.push(if to >= cfg.stack {
                    Action::AllIn(on_street)
                } else if facing {
                    Action::Raise(on_street)
                } else {
                    Action::Bet(on_street)
                });
                let mut next = spot;
                next.put_in[player] = to;
                next.raises += 1;
                children.push(self.add_decision(opp, next, false));
            }
        }

        if let Node::Decision { actions: a, children: c, .. } = &mut self.tree.nodes[index] {
            *a = actions;
            *c = children;
        }
        index
    }
}

/// Where the betting stands while the tree is built.
#[derive(Clone, Copy)]
struct Spot {
    street: Street,
    /// The cards dealt since the spot started.
    dealt: [Card; 2],
    n_dealt: usize,
    put_in: [f64; 2],
    /// What each player had put in when this street began.
    street_start: f64,
    raises: usize,
}

impl Spot {
    fn dealt(&self) -> &[Card] {
        &self.dealt[..self.n_dealt]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(oop: Vec<f64>, ip: Vec<f64>, raises: Vec<f64>, all_in: bool) -> StreetSizes {
        StreetSizes { bets: [oop, ip], raises: [raises.clone(), raises], all_in }
    }

    fn config() -> TreeConfig {
        TreeConfig {
            pot: 10.0,
            stack: 100.0,
            flop: sizes(vec![0.33], vec![0.33], vec![], false),
            turn: sizes(vec![0.5], vec![0.5], vec![1.0], true),
            river: StreetSizes { bets: [vec![1.0], vec![0.5]], raises: [vec![1.0], vec![1.0]], all_in: true },
            max_raises: 3,
        }
    }

    fn labels(tree: &Tree, node: usize) -> Vec<String> {
        match &tree.nodes[node] {
            Node::Decision { actions, .. } => actions.iter().map(Action::label).collect(),
            other => panic!("not a decision: {other:?}"),
        }
    }

    fn child(tree: &Tree, node: usize, label: &str) -> usize {
        match &tree.nodes[node] {
            Node::Decision { actions, children, .. } => {
                children[actions.iter().position(|a| a.label() == label).unwrap()]
            }
            Node::Chance { cards, children, .. } => {
                children[cards.iter().position(|&c| super::super::cards::card_name(c) == label).unwrap()]
            }
            _ => panic!("not a decision"),
        }
    }

    #[test]
    fn sizes_and_all_in() {
        let tree = Tree::build(config(), Street::River, &[]);
        assert_eq!(labels(&tree, 0), ["Check", "Bet 10", "All-in 100"]);
        let ip = child(&tree, 0, "Check");
        assert_eq!(labels(&tree, ip), ["Check", "Bet 5", "All-in 100"]);
        // Facing 10 into 10: call makes the pot 30, so a pot raise is to 40.
        let facing = child(&tree, 0, "Bet 10");
        assert_eq!(labels(&tree, facing), ["Fold", "Call", "Raise 40", "All-in 100"]);
        let facing_all_in = child(&tree, 0, "All-in 100");
        assert_eq!(labels(&tree, facing_all_in), ["Fold", "Call"]);
    }

    #[test]
    fn raise_cap() {
        // Deep stacks, no all-in: bet, raise, re-raise, and then only calls.
        let mut cfg = config();
        cfg.stack = 1000.0;
        cfg.river.all_in = false;
        let tree = Tree::build(cfg, Street::River, &[]);
        let n = child(&tree, 0, "Bet 10");
        let n = child(&tree, n, "Raise 40");
        assert_eq!(labels(&tree, n), ["Fold", "Call", "Raise 130"]);
        let n = child(&tree, n, "Raise 130");
        assert_eq!(labels(&tree, n), ["Fold", "Call"]);

        // A raise bigger than the stack becomes all-in.
        let tree = Tree::build(config(), Street::River, &[]);
        let n = child(&tree, 0, "Bet 10");
        let n = child(&tree, n, "Raise 40");
        assert_eq!(labels(&tree, n), ["Fold", "Call", "All-in 100"]);
    }

    #[test]
    fn check_check_and_calls_end_at_showdown() {
        let tree = Tree::build(config(), Street::River, &[]);
        let ip = child(&tree, 0, "Check");
        let end = child(&tree, ip, "Check");
        assert!(matches!(tree.nodes[end], Node::Showdown { put_in, board: 0 } if put_in == 0.0));
        let facing = child(&tree, 0, "Bet 10");
        let call = child(&tree, facing, "Call");
        assert!(matches!(tree.nodes[call], Node::Showdown { put_in, .. } if put_in == 10.0));
    }

    #[test]
    fn turn_then_river() {
        // Two possible river cards are enough to see the structure: 2c, 3c.
        let tree = Tree::build(config(), Street::Turn, &[0, 4]);
        assert_eq!(labels(&tree, 0), ["Check", "Bet 5", "All-in 100"]);

        // Bet 5, call: the river starts with 10 + 5 + 5 = 20 in the pot, and
        // bet labels count only river chips.
        let facing = child(&tree, 0, "Bet 5");
        let chance = child(&tree, facing, "Call");
        let Node::Chance { put_in, cards, children } = &tree.nodes[chance] else { panic!("expected chance") };
        assert_eq!((*put_in, cards.len(), children.len()), (5.0, 2, 2));
        let river = child(&tree, chance, "3c");
        assert_eq!(labels(&tree, river), ["Check", "Bet 20", "All-in 95"]);
        // A river showdown uses that card's board.
        let ip = child(&tree, river, "Check");
        let end = child(&tree, ip, "Check");
        assert!(matches!(tree.nodes[end], Node::Showdown { put_in, board: 1 } if put_in == 5.0));

        // All-in and call on the turn: deal the river, then straight to showdown.
        let facing = child(&tree, 0, "All-in 100");
        let chance = child(&tree, facing, "Call");
        let Node::Chance { children, .. } = &tree.nodes[chance] else { panic!("expected chance") };
        assert!(children.iter().all(|&c| matches!(tree.nodes[c], Node::Showdown { put_in, .. } if put_in == 100.0)));
        assert_eq!(tree.boards, [vec![0], vec![4]]);
    }

    #[test]
    fn flop_then_turn_then_river() {
        // Three cards left to deal from: 2c, 3c, 4c.
        let tree = Tree::build(config(), Street::Flop, &[0, 4, 8]);
        assert_eq!(labels(&tree, 0), ["Check", "Bet 3.3"]);
        let ip = child(&tree, 0, "Check");
        let turn_deal = child(&tree, ip, "Check");
        let Node::Chance { cards, .. } = &tree.nodes[turn_deal] else { panic!("expected the turn deal") };
        assert_eq!(cards, &[0, 4, 8]);
        // On the 3c turn, the river can be 2c or 4c.
        let turn = child(&tree, turn_deal, "3c");
        assert_eq!(labels(&tree, turn), ["Check", "Bet 5", "All-in 100"]);
        let ip = child(&tree, turn, "Check");
        let river_deal = child(&tree, ip, "Check");
        let Node::Chance { cards, .. } = &tree.nodes[river_deal] else { panic!("expected the river deal") };
        assert_eq!(cards, &[0, 8]);
        let river = child(&tree, river_deal, "4c");
        let ip = child(&tree, river, "Check");
        let end = child(&tree, ip, "Check");
        let Node::Showdown { board, .. } = tree.nodes[end] else { panic!("expected a showdown") };
        assert_eq!(tree.boards[board], [4, 8]);
        // Six runouts, each one board, however many lines reach it.
        assert_eq!(tree.boards.len(), 6);

        // All-in on the turn: both cards still come, then a showdown.
        let facing = child(&tree, turn, "All-in 100");
        let river_deal = child(&tree, facing, "Call");
        let Node::Chance { children, .. } = &tree.nodes[river_deal] else { panic!("expected the river deal") };
        assert!(children.iter().all(|&c| matches!(tree.nodes[c], Node::Showdown { put_in, .. } if put_in == 100.0)));
    }
}

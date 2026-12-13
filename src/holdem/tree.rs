//! The river betting tree: every sequence of actions the players may take,
//! given the allowed bet and raise sizes.
//!
//! Player 0 is out of position (OOP) and acts first; player 1 is in position
//! (IP). Amounts are each player's total chips put in on the river so far.

#[derive(Clone, Debug)]
pub struct TreeConfig {
    /// Chips in the pot when the river is dealt.
    pub pot: f64,
    /// Chips each player has left behind.
    pub stack: f64,
    /// Opening bet sizes as fractions of the pot, for [OOP, IP].
    pub bet_sizes: [Vec<f64>; 2],
    /// Raise sizes as fractions of the pot after calling, for [OOP, IP].
    pub raise_sizes: [Vec<f64>; 2],
    /// Whether going all-in is always an option.
    pub add_all_in: bool,
    /// The most bets and raises allowed in total.
    pub max_raises: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Fold,
    Check,
    Call,
    /// Bet or raise *to* this total amount.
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

#[derive(Clone, Debug)]
pub enum Node {
    /// `folder` gave up; each player had put `put_in` in on the river.
    Fold { folder: usize, put_in: [f64; 2] },
    /// Both players put in `put_in` on the river, then cards are compared.
    Showdown { put_in: f64 },
    Decision { player: usize, put_in: [f64; 2], actions: Vec<Action>, children: Vec<usize> },
}

#[derive(Clone, Debug)]
pub struct Tree {
    pub config: TreeConfig,
    /// Node 0 is the root, OOP's first decision.
    pub nodes: Vec<Node>,
}

impl Tree {
    pub fn build(config: TreeConfig) -> Tree {
        let mut tree = Tree { config, nodes: Vec::new() };
        tree.add_decision(0, [0.0, 0.0], 0, false);
        tree
    }

    fn push(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    /// `checked_to` is true when OOP checked and IP is now to act.
    fn add_decision(&mut self, player: usize, put_in: [f64; 2], raises: usize, checked_to: bool) -> usize {
        let index = self.push(Node::Decision { player, put_in, actions: vec![], children: vec![] });
        let cfg = self.config.clone();
        let opp = 1 - player;
        let facing = put_in[opp] > put_in[player];
        let mut actions = Vec::new();
        let mut children = Vec::new();

        if facing {
            actions.push(Action::Fold);
            children.push(self.push(Node::Fold { folder: player, put_in }));
            actions.push(Action::Call);
            children.push(self.push(Node::Showdown { put_in: put_in[opp] }));
        } else {
            actions.push(Action::Check);
            let child = if checked_to {
                self.push(Node::Showdown { put_in: put_in[0] })
            } else {
                self.add_decision(opp, put_in, raises, true)
            };
            children.push(child);
        }

        // Aggressive options, if the opponent is not all-in and the cap allows.
        if put_in[opp] < cfg.stack && raises < cfg.max_raises {
            let pot_after_call = cfg.pot + 2.0 * put_in[opp];
            let mut amounts: Vec<f64> = if facing {
                cfg.raise_sizes[player].iter().map(|f| put_in[opp] + f * pot_after_call).collect()
            } else {
                cfg.bet_sizes[player].iter().map(|f| f * pot_after_call).collect()
            };
            if cfg.add_all_in {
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
                actions.push(if to >= cfg.stack {
                    Action::AllIn(to)
                } else if facing {
                    Action::Raise(to)
                } else {
                    Action::Bet(to)
                });
                let mut next = put_in;
                next[player] = to;
                children.push(self.add_decision(opp, next, raises + 1, false));
            }
        }

        if let Node::Decision { actions: a, children: c, .. } = &mut self.nodes[index] {
            *a = actions;
            *c = children;
        }
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> TreeConfig {
        TreeConfig {
            pot: 10.0,
            stack: 100.0,
            bet_sizes: [vec![1.0], vec![0.5]],
            raise_sizes: [vec![1.0], vec![1.0]],
            add_all_in: true,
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
            _ => panic!("not a decision"),
        }
    }

    #[test]
    fn sizes_and_all_in() {
        let tree = Tree::build(config());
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
        let tree = Tree::build(TreeConfig { stack: 1000.0, add_all_in: false, ..config() });
        let n = child(&tree, 0, "Bet 10");
        let n = child(&tree, n, "Raise 40");
        assert_eq!(labels(&tree, n), ["Fold", "Call", "Raise 130"]);
        let n = child(&tree, n, "Raise 130");
        assert_eq!(labels(&tree, n), ["Fold", "Call"]);

        // A raise bigger than the stack becomes all-in.
        let tree = Tree::build(config());
        let n = child(&tree, 0, "Bet 10");
        let n = child(&tree, n, "Raise 40");
        assert_eq!(labels(&tree, n), ["Fold", "Call", "All-in 100"]);
    }

    #[test]
    fn check_check_and_calls_end_at_showdown() {
        let tree = Tree::build(config());
        let ip = child(&tree, 0, "Check");
        let end = child(&tree, ip, "Check");
        assert!(matches!(tree.nodes[end], Node::Showdown { put_in } if put_in == 0.0));
        let facing = child(&tree, 0, "Bet 10");
        let call = child(&tree, facing, "Call");
        assert!(matches!(tree.nodes[call], Node::Showdown { put_in } if put_in == 10.0));
    }
}

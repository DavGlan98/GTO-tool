//! What a player sees at one point of a solved hand: who acts, the options,
//! and how often each hand class takes each option. Shared by the CLI and
//! the web app.

use std::collections::BTreeMap;

use super::cards::Card;
use super::postflop::PostflopSolver;
use super::range::class_name;
use super::tree::Node;

#[derive(Clone, Debug)]
pub struct ClassView {
    /// "AKs", "QQ", "T9o".
    pub class: String,
    /// Combos the acting player still holds here (reach-weighted).
    pub combos: f64,
    /// Frequency of each action, in the order of `NodeView::actions`.
    pub freqs: Vec<f64>,
    /// Strength of the class's best combo, for sorting.
    pub strength: u32,
}

#[derive(Clone, Debug)]
pub struct NodeView {
    /// 0 = OOP, 1 = IP; `None` if the hand is over or a card is due.
    pub player: Option<usize>,
    /// How the hand ended, if it did: "fold" or "showdown".
    pub ended: Option<&'static str>,
    /// The board so far, with any cards dealt along the line.
    pub board: Vec<Card>,
    /// Who took each step of the line: 0 or 1, or `None` for a dealt card.
    pub actors: Vec<Option<usize>>,
    /// The river cards that can come, when the river is to be dealt.
    pub deal: Vec<Card>,
    pub pot: f64,
    pub to_call: f64,
    pub actions: Vec<String>,
    /// Frequency of each action over the whole range.
    pub overall: Vec<f64>,
    /// Strongest class first.
    pub classes: Vec<ClassView>,
}

pub fn node_view(solver: &PostflopSolver, line: &[&str]) -> Result<NodeView, String> {
    let at = solver.follow(line)?;
    let game = &solver.game;
    let base_pot = game.tree.config.pot;
    let mut board = game.board.clone();
    board.extend(&at.dealt);
    let mut view = NodeView {
        player: None,
        ended: None,
        board,
        actors: at.actors.clone(),
        deal: vec![],
        pot: base_pot,
        to_call: 0.0,
        actions: vec![],
        overall: vec![],
        classes: vec![],
    };

    let (p, put_in, actions) = match &game.tree.nodes[at.node] {
        Node::Decision { player, put_in, actions, .. } => (*player, *put_in, actions),
        Node::Fold { put_in, .. } => {
            view.ended = Some("fold");
            view.pot += put_in[0] + put_in[1];
            return Ok(view);
        }
        Node::Showdown { put_in, .. } => {
            view.ended = Some("showdown");
            view.pot += 2.0 * put_in;
            return Ok(view);
        }
        Node::Chance { put_in, cards, .. } => {
            view.deal = cards.clone();
            view.pot += 2.0 * put_in;
            return Ok(view);
        }
    };
    let labels: Vec<String> = actions.iter().map(|a| a.label()).collect();
    let n_actions = labels.len();
    let reach = &at.reach;
    let strength = game.strengths(p, &at.dealt);

    // A hand's weight here: how often the player still holds it, times how
    // often the opponent still holds something it does not block.
    let n = game.hands[p].len();
    let compatible = game.compatible_reach(p, &reach[1 - p]);
    let weight: Vec<f64> = (0..n).map(|i| reach[p][i] * compatible[i]).collect();
    let total: f64 = weight.iter().sum();
    let strategy = solver.average_strategy(at.node);

    let overall = (0..n_actions)
        .map(|a| {
            if total > 0.0 { (0..n).map(|i| weight[i] * strategy[a * n + i]).sum::<f64>() / total } else { 0.0 }
        })
        .collect();

    struct Acc {
        combos: f64,
        weight: f64,
        freqs: Vec<f64>,
        strength: u32,
    }
    let mut groups: BTreeMap<String, Acc> = BTreeMap::new();
    for i in 0..n {
        if reach[p][i] <= 1e-9 {
            continue;
        }
        let acc = groups.entry(class_name(game.hands[p][i])).or_insert(Acc {
            combos: 0.0,
            weight: 0.0,
            freqs: vec![0.0; n_actions],
            strength: 0,
        });
        acc.combos += reach[p][i];
        acc.weight += weight[i];
        acc.strength = acc.strength.max(strength[i]);
        for (a, f) in acc.freqs.iter_mut().enumerate() {
            *f += weight[i] * strategy[a * n + i];
        }
    }
    let mut classes: Vec<ClassView> = groups
        .into_iter()
        .map(|(class, acc)| ClassView {
            class,
            combos: acc.combos,
            freqs: acc.freqs.iter().map(|f| if acc.weight > 0.0 { f / acc.weight } else { 0.0 }).collect(),
            strength: acc.strength,
        })
        .collect();
    classes.sort_by(|a, b| b.strength.cmp(&a.strength).then(a.class.cmp(&b.class)));

    view.player = Some(p);
    view.pot += put_in[0] + put_in[1];
    view.to_call = put_in[1 - p] - put_in[p];
    view.actions = labels;
    view.overall = overall;
    view.classes = classes;
    Ok(view)
}

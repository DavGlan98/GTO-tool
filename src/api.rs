//! The text-in, JSON-out interface the web app uses.
//!
//! A request is a command on the first line, then `key=value` lines:
//!
//! ```text
//! solve_start
//! board=Ks7d2c9h3s
//! oop=@bb-call-vs-btn
//! ```
//!
//! Every reply is a JSON object with `"ok": true` or `"ok": false` and an
//! `"error"` message. Kept free of WebAssembly details so it can be tested
//! natively; `wasm.rs` only moves the strings across.

use std::collections::HashMap;
use std::fmt::Write;

use crate::holdem::cards::{Card, card_name, parse_cards};
use crate::holdem::presets;
use crate::holdem::range::{Hand, class_name, make_hand};
use crate::holdem::postflop::{Pass, PostflopGame, PostflopSolver, Role};
use crate::holdem::tree::{Node, StreetSizes, TreeConfig, parse_sizes};
use crate::holdem::view::node_view;

pub struct Api {
    solver: Option<PostflopSolver>,
    /// The most memory one solve may use for its learned data.
    memory_limit: usize,
}

impl Default for Api {
    fn default() -> Api {
        Api { solver: None, memory_limit: MEMORY_LIMIT }
    }
}

impl Api {
    /// An interface with a different memory limit, such as for batch
    /// solving natively, where a big spot can use the machine's memory.
    pub fn with_memory_limit(bytes: usize) -> Api {
        Api { solver: None, memory_limit: bytes }
    }

    /// The solver, for native tools that drive it directly.
    pub fn solver_mut(&mut self) -> Option<&mut PostflopSolver> {
        self.solver.as_mut()
    }

    pub fn handle(&mut self, request: &str) -> String {
        let mut lines = request.lines();
        let command = lines.next().unwrap_or("").trim();
        let params: HashMap<&str, &str> = lines.filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
        let result = match command {
            "presets" => Ok(self.presets()),
            "range" => self.range(&params),
            "solve_start" => self.solve_start(&params),
            "solve_step" => self.solve_step(&params),
            "view" => self.view(&params),
            "deal" => self.deal(&params),
            "answer" => self.answer(&params),
            "subgame" => self.subgame(&params),
            "review" => self.review(&params),
            other => Err(format!("Unknown command: {other}")),
        };
        match result {
            Ok(body) => format!("{{\"ok\":true{body}}}"),
            Err(e) => format!("{{\"ok\":false,\"error\":{}}}", string(&e)),
        }
    }

    fn presets(&self) -> String {
        let items: Vec<String> = presets::all()
            .iter()
            .map(|p| {
                format!(
                    "{{\"id\":{},\"name\":{},\"quality\":{},\"source\":{},\"notes\":{},\"range\":{}}}",
                    string(&p.id),
                    string(&p.name),
                    string(&p.quality),
                    string(&p.source),
                    string(&p.notes),
                    string(&p.range)
                )
            })
            .collect();
        format!(",\"presets\":[{}]", items.join(","))
    }

    /// How much of each hand class a range holds, for drawing a 13x13 grid.
    fn range(&self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let range = presets::resolve(params.get("text").copied().unwrap_or(""))?;
        let mut classes: HashMap<String, f64> = HashMap::new();
        for (&hand, &w) in &range.weights {
            let class = class_name(hand);
            let total = match class.len() {
                2 => 6.0,
                _ if class.ends_with('s') => 4.0,
                _ => 12.0,
            };
            *classes.entry(class).or_default() += w / total;
        }
        let mut body = format!(",\"combos\":{},\"classes\":{{", number(presets::combos(&range)));
        let mut sorted: Vec<_> = classes.into_iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        let entries: Vec<String> = sorted.iter().map(|(c, f)| format!("{}:{}", string(c), number(*f))).collect();
        body.push_str(&entries.join(","));
        body.push('}');
        Ok(body)
    }

    fn solve_start(&mut self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let get = |k: &str, default: &'static str| params.get(k).copied().unwrap_or(default);
        let num = |k: &str, default: &'static str| -> Result<f64, String> {
            get(k, default).parse().map_err(|_| format!("Bad number for {k}: {}", get(k, default)))
        };
        let board = parse_cards(get("board", ""))?;
        let mut oop = presets::resolve(get("oop", "")).map_err(|e| format!("OOP range: {e}"))?;
        let mut ip = presets::resolve(get("ip", "")).map_err(|e| format!("IP range: {e}"))?;
        for (p, range) in [&mut oop, &mut ip].into_iter().enumerate() {
            if let Some(hand) = kept_hand(params, p)? {
                let w = range.weights.entry(hand).or_insert(0.0);
                *w = w.max(KEEP_WEIGHT);
            }
        }
        // River sizes keep their plain names; turn sizes add "turn_".
        let street = |prefix: &str, bets: &'static str, raises: &'static str| -> Result<StreetSizes, String> {
            let key = |k: &str| format!("{prefix}{k}");
            let value = |k: &str, default: &'static str| params.get(key(k).as_str()).copied().unwrap_or(default);
            Ok(StreetSizes {
                bets: [parse_sizes(value("oop_bets", bets))?, parse_sizes(value("ip_bets", bets))?],
                raises: [parse_sizes(value("oop_raises", raises))?, parse_sizes(value("ip_raises", raises))?],
                all_in: value("allin", "yes") != "no",
            })
        };
        let config = TreeConfig {
            pot: num("pot", "20")?,
            stack: num("stack", "90")?,
            flop: street("flop_", "33", "")?,
            turn: street("turn_", "66", "")?,
            river: street("", "50,100", "100")?,
            max_raises: get("max_raises", "3").parse().map_err(|_| "Bad max_raises".to_string())?,
        };
        if config.pot <= 0.0 || config.stack < 0.0 {
            return Err("The pot must be positive and the stack not negative".into());
        }
        // Drop the old solve first, so its memory can be reused.
        self.solver = None;
        let game = PostflopGame::new(&board, [&oop, &ip], config)?;
        let combos = [game.weights[0].iter().sum::<f64>(), game.weights[1].iter().sum::<f64>()];
        let nodes = game.tree.nodes.len();
        let deal_cards = game.deal_cards.len();
        let pot = number(game.pot());
        // A flop or turn spot can be solved split up: one instance for the
        // first street and others for some cards of the first deal each (see
        // `handle_binary`).
        let role = match get("role", "full") {
            "full" => Role::Full,
            // A library solution: the first street only, loaded with
            // LOAD_LIBRARY rather than solved.
            "turn" | "library" => Role::Turn,
            "rivers" => Role::Rivers(
                get("cards", "")
                    .split(',')
                    .filter(|c| !c.trim().is_empty())
                    .map(|c| c.trim().parse().ok().filter(|&k| k < deal_cards).ok_or(format!("Bad card number: {c}")))
                    .collect::<Result<_, _>>()?,
            ),
            other => return Err(format!("Unknown role: {other}")),
        };
        if role != Role::Full && deal_cards == 0 {
            return Err("Only a flop or turn spot can be split up".into());
        }
        // Each instance has its own memory, so the limit is per instance. A
        // split solve's first instance ends up holding every strategy sum
        // (about half the learned data) once the others send theirs; each other
        // instance holds the data for its own cards.
        let memory = game.memory_needed();
        let held = match &role {
            _ if get("role", "") == "library" => 0,
            Role::Full => memory,
            Role::Turn => game.sums_memory_needed(),
            Role::Rivers(ks) => memory / deal_cards.max(1) * ks.len(),
        };
        if held > self.memory_limit {
            let limit = match role {
                Role::Turn => 2 * self.memory_limit,
                _ => self.memory_limit,
            };
            return Err(format!(
                "This spot needs about {} MB, more than the {} MB limit. Use fewer bet sizes (especially on the earlier streets), fewer raises, or narrower ranges.",
                memory >> 20,
                limit >> 20
            ));
        }
        let solver = PostflopSolver::with_role(game, role);
        // Only a full instance can measure itself.
        let exploitability = if *solver.role() == Role::Full { solver.exploitability() } else { f64::NAN };
        self.solver = Some(solver);
        Ok(format!(
            ",\"combos\":[{},{}],\"nodes\":{nodes},\"deal_cards\":{deal_cards},\"pot\":{pot},\"memory_mb\":{},\"exploitability\":{}",
            number(combos[0]),
            number(combos[1]),
            number((memory as f64 / 1048576.0 * 10.0).round() / 10.0),
            number(exploitability)
        ))
    }

    fn solver(&self) -> Result<&PostflopSolver, String> {
        self.solver.as_ref().ok_or("No spot is being solved".into())
    }

    fn solve_step(&mut self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let iterations: u32 = params.get("iterations").copied().unwrap_or("10").parse().map_err(|_| "Bad iterations")?;
        let solver = self.solver.as_mut().ok_or("No spot is being solved")?;
        if *solver.role() != Role::Full {
            return Err("This instance solves only part of the spot".into());
        }
        solver.run(iterations);
        let mut out = format!(",\"iterations\":{}", solver.iterations());
        // Measuring costs about as much as an iteration, so the page asks
        // for it only now and then.
        if params.get("measure").copied() != Some("no") {
            let m = solver.measure();
            write!(out, ",\"exploitability\":{},\"ev\":[{},{}]", number(m.exploitability), number(m.ev[0]), number(m.ev[1]))
                .unwrap();
        }
        Ok(out)
    }

    fn view(&self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let line: Vec<&str> =
            params.get("line").copied().unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
        let v = node_view(self.solver()?, &line)?;
        let mut out = String::new();
        let player = v.player.map_or("null".to_string(), |p| p.to_string());
        let ended = v.ended.map_or("null".to_string(), string);
        write!(out, ",\"player\":{player},\"ended\":{ended},\"pot\":{},\"to_call\":{}", number(v.pot), number(v.to_call))
            .unwrap();
        write!(out, ",\"board\":{},\"actors\":{},\"deal\":{}", cards(&v.board), actors(&v.actors), cards(&v.deal)).unwrap();
        let actions: Vec<String> = v.actions.iter().map(|a| string(a)).collect();
        let overall: Vec<String> = v.overall.iter().map(|&f| number(f)).collect();
        write!(out, ",\"actions\":[{}],\"overall\":[{}],\"classes\":[", actions.join(","), overall.join(",")).unwrap();
        let classes: Vec<String> = v
            .classes
            .iter()
            .map(|c| {
                let freqs: Vec<String> = c.freqs.iter().map(|&f| number(f)).collect();
                format!("{{\"class\":{},\"combos\":{},\"freqs\":[{}]}}", string(&c.class), number(c.combos), freqs.join(","))
            })
            .collect();
        out.push_str(&classes.join(","));
        out.push(']');
        Ok(out)
    }

    /// The spot after `line` (ending with a dealt card) as `solve_start`
    /// parameters, with the same bet sizes: how a library flop goes on to a
    /// turn, solved from the ranges the flop line leaves.
    fn subgame(&self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let solver = self.solver()?;
        let line = split_line(params);
        let refs: Vec<&str> = line.iter().map(String::as_str).collect();
        let mut sub = solver.subgame(&refs)?;
        for (p, range) in sub.ranges.iter_mut().enumerate() {
            let Some(hand) = kept_hand(params, p)? else { continue };
            if sub.board.contains(&hand[0]) || sub.board.contains(&hand[1]) {
                continue;
            }
            match range.iter_mut().find(|(h, _)| *h == hand) {
                Some((_, w)) => *w = w.max(KEEP_WEIGHT),
                None => range.push((hand, KEEP_WEIGHT)),
            }
        }
        if sub.ranges.iter().any(Vec::is_empty) {
            return Err("The solution never reaches this point".into());
        }
        let config = &solver.game.tree.config;
        let board: String = sub.board.iter().map(|&c| card_name(c)).collect();
        let range = |p: usize| -> String {
            let items: Vec<String> = sub.ranges[p]
                .iter()
                .map(|&(h, w)| {
                    if w >= 0.99999 {
                        hand_name(h)
                    } else {
                        let weight = format!("{w:.5}");
                        format!("{}:{}", hand_name(h), weight.trim_end_matches('0').trim_end_matches('.'))
                    }
                })
                .collect();
            items.join(",")
        };
        let mut text = format!(
            "board={board}\npot={}\nstack={}\noop={}\nip={}\nmax_raises={}",
            number(sub.pot),
            number(sub.stack.max(0.0)),
            range(0),
            range(1),
            config.max_raises
        );
        for (prefix, sizes) in [("flop_", &config.flop), ("turn_", &config.turn), ("", &config.river)] {
            for (p, who) in ["oop", "ip"].iter().enumerate() {
                write!(text, "\n{prefix}{who}_bets={}\n{prefix}{who}_raises={}", percents(&sizes.bets[p]), percents(&sizes.raises[p]))
                    .unwrap();
            }
            write!(text, "\n{prefix}allin={}", if sizes.all_in { "yes" } else { "no" }).unwrap();
        }
        Ok(format!(",\"params\":{}", string(&text)))
    }
}

/// Sizes (fractions of the pot) as the percentages `parse_sizes` reads.
fn percents(sizes: &[f64]) -> String {
    let items: Vec<String> = sizes.iter().map(|x| number((x * 100.0 * 1000.0).round() / 1000.0)).collect();
    items.join(",")
}

// --- Split solving ---------------------------------------------------------

/// Binary operations for split solving; see `Api::handle_binary`.
const BEGIN_ITERATION: u32 = 1;
const CHANCE_REACH: u32 = 2;
const RIVER_PASS: u32 = 3;
const FINISH_PASS: u32 = 4;
const EXPORT_SUMS: u32 = 5;
const IMPORT_SUMS: u32 = 6;
const LOAD_LIBRARY: u32 = 7;

impl Api {
    /// Split solving's hot path, in binary to keep the numbers cheap to
    /// move. A request is little-endian u32 words, an operation and its
    /// arguments, then f32 numbers; the reply is f32 numbers (or u32/f64
    /// where noted).
    ///
    /// - `BEGIN_ITERATION` -> the iteration number (u32)
    /// - `CHANCE_REACH player pass` -> reach at each chance node
    /// - `RIVER_PASS iteration player pass` + reach -> river values
    /// - `FINISH_PASS player pass` + summed river values -> nothing, or for an
    ///   evaluation the player's value and best-response value (two f64)
    /// - `EXPORT_SUMS` -> this instance's average-strategy sums
    /// - `IMPORT_SUMS n card...` + sums -> nothing
    /// - `LOAD_LIBRARY sums values0 values1` + that many numbers of each
    ///   (see `library.rs`) -> nothing
    ///
    /// `pass` is 0 for CFR, 1 for evaluation.
    pub fn handle_binary(&mut self, request: &[u8]) -> Result<Vec<u8>, String> {
        let words = |n: usize| -> Result<Vec<u32>, String> {
            request
                .get(..4 * n)
                .ok_or_else(|| "Request too short".to_string())
                .map(|b| b.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect())
        };
        let floats = |from_word: usize| -> Vec<f32> {
            request[(4 * from_word).min(request.len())..]
                .chunks_exact(4)
                .map(|w| f32::from_le_bytes([w[0], w[1], w[2], w[3]]))
                .collect()
        };
        let pass = |code: u32| match code {
            0 => Ok(Pass::Cfr),
            1 => Ok(Pass::Evaluate),
            _ => Err(format!("Bad pass: {code}")),
        };
        let player = |p: u32| if p < 2 { Ok(p as usize) } else { Err(format!("Bad player: {p}")) };
        let solver = self.solver.as_mut().ok_or("No spot is being solved")?;
        let op = words(1)?[0];
        Ok(match op {
            BEGIN_ITERATION => solver.begin_iteration().to_le_bytes().to_vec(),
            CHANCE_REACH => {
                let w = words(3)?;
                f32_bytes(&solver.chance_reach(player(w[1])?, pass(w[2])?))
            }
            RIVER_PASS => {
                let w = words(4)?;
                f32_bytes(&solver.river_pass(w[1], player(w[2])?, pass(w[3])?, &floats(4))?)
            }
            FINISH_PASS => {
                let w = words(3)?;
                match solver.finish_pass(player(w[1])?, pass(w[2])?, &floats(3))? {
                    Some((ev, br)) => [ev.to_le_bytes(), br.to_le_bytes()].concat(),
                    None => vec![],
                }
            }
            EXPORT_SUMS => f32_bytes(&solver.export_sums()),
            IMPORT_SUMS => {
                let n = words(2)?[1] as usize;
                let cards: Vec<usize> = words(2 + n)?[2..].iter().map(|&k| k as usize).collect();
                solver.import_sums(&cards, &floats(2 + n))?;
                vec![]
            }
            LOAD_LIBRARY => {
                let w = words(4)?;
                let all = floats(4);
                let (a, b, c) = (w[1] as usize, w[2] as usize, w[3] as usize);
                if all.len() != a + b + c {
                    return Err("Wrong amount of library data".into());
                }
                solver.load_library(&all[..a], [&all[a..a + b], &all[a + b..]])?;
                vec![]
            }
            other => return Err(format!("Unknown operation: {other}")),
        })
    }
}

fn f32_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

// --- Trainer -------------------------------------------------------------

/// A small, fast random number generator (xorshift64*), seeded by the page.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next_f64(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// An index chosen with probability proportional to its weight.
    fn pick(&mut self, weights: &[f64]) -> usize {
        let total: f64 = weights.iter().sum();
        let mut x = self.next_f64() * total;
        for (i, w) in weights.iter().enumerate() {
            if x < *w {
                return i;
            }
            x -= w;
        }
        weights.iter().rposition(|&w| w > 0.0).unwrap_or(0)
    }
}

/// How a trainer decision is graded. Any action the solution takes at least
/// 5% of the time with the hand is fine: actions in a mix are worth the
/// same, and small EV gaps between them are solver noise. Otherwise the
/// grade depends on the EV given up, as a share of the pot at that moment.
pub fn grade(loss_pct: f64, chosen_freq: f64, best_freq: f64) -> &'static str {
    if chosen_freq >= best_freq - 1e-9 && chosen_freq > 0.0 {
        "best"
    } else if chosen_freq >= 0.05 || loss_pct <= 1.0 {
        "correct"
    } else if loss_pct <= 5.0 {
        "inaccuracy"
    } else if loss_pct <= 15.0 {
        "mistake"
    } else {
        "blunder"
    }
}

fn hand_name(hand: Hand) -> String {
    card_name(hand[0]) + &card_name(hand[1])
}

/// The weight a hand kept for review gets when its range lacks it: enough
/// for the solver to learn its strategy and values, too little to change
/// anyone's play.
const KEEP_WEIGHT: f64 = 0.001;

/// The hand `keep_oop` or `keep_ip` names for `player`, if any: the hand a
/// reviewed hand's hero holds, which stays in their range even where the
/// solution would not play it, so it can always be analysed.
fn kept_hand(params: &HashMap<&str, &str>, player: usize) -> Result<Option<Hand>, String> {
    let key = if player == 0 { "keep_oop" } else { "keep_ip" };
    let Some(text) = params.get(key).copied().filter(|t| !t.is_empty()) else { return Ok(None) };
    match parse_cards(text)?[..] {
        [a, b] if a != b => Ok(Some(make_hand(a, b))),
        _ => Err(format!("Bad {key}: {text}")),
    }
}

impl Api {
    fn find_hand(&self, player: usize, text: &str) -> Result<usize, String> {
        let cards = parse_cards(text)?;
        if cards.len() != 2 {
            return Err(format!("Bad hand: {text}"));
        }
        self.solver()?.game.hand_index(player, make_hand(cards[0], cards[1])).ok_or(format!("{text} is not in the range"))
    }

    fn trainer_hands(&self, params: &HashMap<&str, &str>) -> Result<(usize, [usize; 2]), String> {
        let hero: usize = match params.get("hero").copied() {
            Some("0") => 0,
            Some("1") => 1,
            other => return Err(format!("Bad hero: {other:?}")),
        };
        let mut hands = [0; 2];
        hands[hero] = self.find_hand(hero, params.get("hero_hand").copied().unwrap_or(""))?;
        hands[1 - hero] = self.find_hand(1 - hero, params.get("villain_hand").copied().unwrap_or(""))?;
        Ok((hero, hands))
    }

    fn rng(params: &HashMap<&str, &str>) -> Rng {
        Rng::new(params.get("seed").and_then(|s| s.parse().ok()).unwrap_or(1))
    }

    /// Deals a hand to each player in proportion to the ranges, then plays
    /// the opponent's actions until the hero must act.
    fn deal(&self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let solver = self.solver()?;
        let game = &solver.game;
        let mut rng = Self::rng(params);
        let hero = match params.get("hero").copied().unwrap_or("any") {
            "0" => 0,
            "1" => 1,
            _ => (rng.next_f64() < 0.5) as usize,
        };
        let villain = 1 - hero;
        let compatible = game.compatible_reach(hero, &game.weights[villain]);
        let hero_weights: Vec<f64> = game.weights[hero].iter().zip(&compatible).map(|(w, c)| w * c).collect();
        let h = rng.pick(&hero_weights);
        let hand = game.hands[hero][h];
        let villain_weights: Vec<f64> = game.hands[villain]
            .iter()
            .zip(&game.weights[villain])
            .map(|(v, &w)| if v.iter().any(|c| hand.contains(c)) { 0.0 } else { w })
            .collect();
        let v = rng.pick(&villain_weights);
        let mut hands = [0; 2];
        hands[hero] = h;
        hands[villain] = v;
        let line = solver.play_on(&[], hands, hero, |p| rng.pick(p))?;
        Ok(format!(
            ",\"hero\":{hero},\"hero_hand\":{},\"villain_hand\":{}{}",
            string(&hand_name(hand)),
            string(&hand_name(game.hands[villain][v])),
            self.trainer_state(&line, hands, hero)?
        ))
    }

    /// Grades the hero's `action` at the end of `line`, then plays on
    /// until the hero acts again or the hand ends.
    fn answer(&self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let solver = self.solver()?;
        let (hero, hands) = self.trainer_hands(params)?;
        let mut line: Vec<String> = split_line(params);
        let refs: Vec<&str> = line.iter().map(String::as_str).collect();
        if self.actor(&refs)? != Some(hero) {
            return Err("It is not the hero's turn".into());
        }
        let action = params.get("action").copied().unwrap_or("");
        let (report, chosen) = self.hand_report(&refs, hands[hero], Some(action))?;

        line.push(chosen.expect("an action was given"));
        let refs: Vec<&str> = line.iter().map(String::as_str).collect();
        let mut rng = Self::rng(params);
        line.extend(solver.play_on(&refs, hands, hero, |p| rng.pick(p))?);
        Ok(format!(",\"graded\":{report}{}", self.trainer_state(&line, hands, hero)?))
    }

    /// Who acts after `line`: `None` at a dealt card or the end of the hand.
    fn actor(&self, line: &[&str]) -> Result<Option<usize>, String> {
        let solver = self.solver()?;
        Ok(match &solver.game.tree.nodes[solver.follow(line)?.node] {
            Node::Decision { player, .. } => Some(*player),
            _ => None,
        })
    }

    /// One hand's options at the decision after `line`, as a JSON object:
    /// the actions, how often the solution takes each with this hand, and
    /// each one's EV for it. With `action`, also what choosing it gives up
    /// against the best action and its grade, and the action's label.
    fn hand_report(&self, line: &[&str], hand: usize, action: Option<&str>) -> Result<(String, Option<String>), String> {
        let solver = self.solver()?;
        let detail = solver.hand_detail(line, hand)?;
        let node = solver.follow(line)?.node;
        let Node::Decision { actions, put_in, .. } = &solver.game.tree.nodes[node] else { unreachable!() };
        let labels: Vec<String> = actions.iter().map(|a| a.label()).collect();
        let pot = solver.game.pot() + put_in[0] + put_in[1];
        let freqs: Vec<String> = detail.freqs.iter().map(|&f| number(f)).collect();
        let evs: Vec<String> = detail.evs.iter().map(|&e| number(e)).collect();
        let quoted: Vec<String> = labels.iter().map(|l| string(l)).collect();
        // The hand's weight in its range when the spot starts: about
        // KEEP_WEIGHT for a hand kept in only for review.
        let weight = solver.game.weights[detail.player][hand];
        let mut json = format!(
            "{{\"player\":{},\"actions\":[{}],\"freqs\":[{}],\"evs\":[{}],\"reached\":{},\"weight\":{},\"pot\":{}",
            detail.player,
            quoted.join(","),
            freqs.join(","),
            evs.join(","),
            number(detail.reached),
            number(weight),
            number(pot),
        );
        let mut label = None;
        if let Some(action) = action {
            let chosen = labels.iter().position(|l| l == action).ok_or(format!("No action {action} here"))?;
            let best_ev = detail.evs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            let loss = best_ev - detail.evs[chosen];
            let loss_pct = loss / pot * 100.0;
            let best_freq = detail.freqs.iter().cloned().fold(0.0, f64::max);
            // Frequencies mean nothing for a hand the solution never brings
            // here, or holds only because a review kept it in.
            let grade = if detail.reached < 0.02 || weight < 2.0 * KEEP_WEIGHT {
                grade(loss_pct, 0.0, 0.0)
            } else {
                grade(loss_pct, detail.freqs[chosen], best_freq)
            };
            write!(
                json,
                ",\"chosen\":{chosen},\"loss\":{},\"loss_pct\":{},\"grade\":{}",
                number(loss),
                number(loss_pct),
                string(grade)
            )
            .unwrap();
            label = Some(labels[chosen].clone());
        }
        json.push('}');
        Ok((json, label))
    }

    /// For hand review: how one exact hand (`hand`, e.g. "AhKd") does at the
    /// decision after `line`, for whoever acts there, and with `action` how
    /// that choice compares. The hand must be in that player's range: solve
    /// with `keep_oop` or `keep_ip` to make sure it is.
    fn review(&self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let line = split_line(params);
        let refs: Vec<&str> = line.iter().map(String::as_str).collect();
        let player = self.actor(&refs)?.ok_or("No one acts at this point")?;
        let hand = self.find_hand(player, params.get("hand").copied().unwrap_or(""))?;
        let action = params.get("action").copied().filter(|a| !a.is_empty());
        let (report, _) = self.hand_report(&refs, hand, action)?;
        Ok(format!(",\"review\":{report}"))
    }

    /// Where the trainer's hand stands after `line`: the options if the
    /// hero is to act, or the result if the hand is over.
    fn trainer_state(&self, line: &[String], hands: [usize; 2], hero: usize) -> Result<String, String> {
        let solver = self.solver()?;
        let refs: Vec<&str> = line.iter().map(String::as_str).collect();
        let at = solver.follow(&refs)?;
        let quoted: Vec<String> = line.iter().map(|l| string(l)).collect();
        let mut board = solver.game.board.clone();
        board.extend(&at.dealt);
        let mut out = format!(",\"line\":[{}],\"actors\":{},\"board\":{}", quoted.join(","), actors(&at.actors), cards(&board));
        match &solver.game.tree.nodes[at.node] {
            Node::Decision { actions, put_in, .. } => {
                let labels: Vec<String> = actions.iter().map(|a| string(&a.label())).collect();
                write!(
                    out,
                    ",\"ended\":null,\"pot\":{},\"to_call\":{},\"actions\":[{}]",
                    number(solver.game.pot() + put_in[0] + put_in[1]),
                    number(put_in[1 - hero] - put_in[hero]),
                    labels.join(",")
                )
                .unwrap();
            }
            Node::Chance { put_in, .. } if solver.is_library() => {
                write!(out, ",\"ended\":\"street\",\"pot\":{}", number(solver.game.pot() + 2.0 * put_in)).unwrap();
            }
            terminal => {
                let (how, pot) = match terminal {
                    Node::Fold { put_in, .. } => ("fold", put_in[0] + put_in[1]),
                    Node::Showdown { put_in, .. } => ("showdown", 2.0 * put_in),
                    _ => return Err("The river card has not been dealt".into()),
                };
                let result = solver.hand_result(&refs, hands, hero)?;
                let half_pot = solver.game.pot() / 2.0;
                let outcome = if (result - half_pot).abs() < 1e-9 {
                    "split"
                } else if result > half_pot {
                    "won"
                } else {
                    "lost"
                };
                write!(
                    out,
                    ",\"ended\":{},\"outcome\":{},\"pot\":{},\"result\":{}",
                    string(how),
                    string(outcome),
                    number(solver.game.pot() + pot),
                    number(result)
                )
                .unwrap();
            }
        }
        Ok(out)
    }
}

/// The most memory a solve may use for its learned data, by default: about
/// what a browser allows one WebAssembly instance.
const MEMORY_LIMIT: usize = 1 << 30;

fn cards(list: &[Card]) -> String {
    let names: Vec<String> = list.iter().map(|&c| string(&card_name(c))).collect();
    format!("[{}]", names.join(","))
}

fn actors(list: &[Option<usize>]) -> String {
    let items: Vec<String> = list.iter().map(|a| a.map_or("null".into(), |p| p.to_string())).collect();
    format!("[{}]", items.join(","))
}

fn split_line(params: &HashMap<&str, &str>) -> Vec<String> {
    params.get("line").copied().unwrap_or("").split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn number(x: f64) -> String {
    if x.is_finite() { format!("{}", (x * 1e6).round() / 1e6) } else { "null".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_session() {
        let mut api = Api::default();
        assert!(api.handle("presets").contains("\"id\":\"btn-rfi\""));

        let r = api.handle("range\ntext=AKs,QQ:0.5");
        assert!(r.contains("\"AKs\":1") && r.contains("\"QQ\":0.5") && r.contains("\"combos\":7"), "{r}");

        let r = api.handle("view");
        assert!(r.contains("\"ok\":false"), "{r}");

        let r = api.handle("solve_start\nboard=Kh8d5c3s2h\npot=10\nstack=100\noop=88,QJs\nip=AK\noop_bets=100\nip_bets=\noop_raises=\nip_raises=\nallin=no");
        assert!(r.contains("\"ok\":true"), "{r}");
        let r = api.handle("solve_step\niterations=500");
        assert!(r.contains("\"iterations\":500"), "{r}");

        let r = api.handle("view\nline=Bet 10");
        assert!(r.contains("\"player\":1") && r.contains("\"actions\":[\"Fold\",\"Call\"]"), "{r}");
        let r = api.handle("view\nline=Bet 10,Call");
        assert!(r.contains("\"ended\":\"showdown\""), "{r}");
        let r = api.handle("view\nline=Bet 99");
        assert!(r.contains("\"ok\":false") && r.contains("Options"), "{r}");
    }

    /// Pulls a field's raw JSON text out of a reply, good enough for tests.
    fn field<'a>(json: &'a str, key: &str) -> &'a str {
        let start = json.find(&format!("\"{key}\":")).unwrap_or_else(|| panic!("no {key} in {json}")) + key.len() + 3;
        let rest = &json[start..];
        let end = rest.find(|c| c == ',' || c == '}').unwrap();
        rest[..end].trim_matches('"')
    }

    #[test]
    fn trainer_plays_whole_hands() {
        let mut api = Api::default();
        api.handle("solve_start\nboard=Kh8d5c3s2h\npot=10\nstack=100\noop=88,QJs\nip=AK\noop_bets=100\nip_bets=\noop_raises=\nip_raises=\nallin=no");
        api.handle("solve_step\niterations=500");
        for seed in 1..40 {
            let r = api.handle(&format!("deal\nhero=any\nseed={seed}"));
            assert!(r.contains("\"ok\":true") && r.contains("\"ended\":null"), "{r}");
            let hero = field(&r, "hero").to_string();
            let (hh, vh) = (field(&r, "hero_hand").to_string(), field(&r, "villain_hand").to_string());
            let line_start = r.find("\"line\":[").unwrap() + 8;
            let line = r[line_start..r[line_start..].find(']').unwrap() + line_start].replace('"', "");
            // IP sees OOP's action first; OOP acts at once.
            assert_eq!(line.is_empty(), hero == "0", "{r}");
            // Answer with the first action on offer, until the hand ends.
            let mut line = line;
            let mut r = r;
            while field(&r, "ended") == "null" {
                let a_start = r.find("\"actions\":[\"").unwrap() + 12;
                let action = r[a_start..a_start + r[a_start..].find('"').unwrap()].to_string();
                r = api.handle(&format!(
                    "answer\nhero={hero}\nhero_hand={hh}\nvillain_hand={vh}\nline={line}\naction={action}\nseed={seed}"
                ));
                assert!(r.contains("\"graded\""), "{r}");
                let ls = r.rfind("\"line\":[").unwrap() + 8;
                line = r[ls..r[ls..].find(']').unwrap() + ls].replace('"', "");
            }
            assert!(r.contains("\"result\":") && r.contains("\"outcome\":"), "{r}");
        }
    }

    #[test]
    fn review_grades_a_kept_hand() {
        const SPOT: &str = "board=Kh8d5c3s2h\npot=10\nstack=100\noop=88,QJs\nip=AK\noop_bets=100\nip_bets=\noop_raises=\nip_raises=\nallin=no";
        let mut api = Api::default();
        // 6h4h, a straight, is not in OOP's range: without keep it cannot be reviewed.
        api.handle(&format!("solve_start\n{SPOT}"));
        api.handle("solve_step\niterations=300");
        let r = api.handle("review\nline=\nhand=6h4h\naction=Check");
        assert!(r.contains("\"ok\":false") && r.contains("not in the range"), "{r}");

        let r = api.handle(&format!("solve_start\n{SPOT}\nkeep_oop=6h4h"));
        assert!(r.contains("\"ok\":true"), "{r}");
        api.handle("solve_step\niterations=300");
        // Without an action: the hand's options only.
        let r = api.handle("review\nline=\nhand=6h4h");
        assert!(r.contains("\"player\":0") && r.contains("\"actions\":[\"Check\",\"Bet 10\"]") && !r.contains("\"grade\""), "{r}");
        // Checking the nuts gives up value: AK calls a bet with top pair.
        let r = api.handle("review\nline=\nhand=6h4h\naction=Check");
        assert!(r.contains("\"chosen\":0"), "{r}");
        assert!(field(&r, "loss").parse::<f64>().unwrap() > 0.0, "{r}");
        let r = api.handle("review\nline=\nhand=6h4h\naction=Bet 10");
        // Kept in at a token weight, it is graded on EV alone.
        assert_eq!(field(&r, "weight"), "0.001", "{r}");
        assert_eq!(field(&r, "grade"), "correct", "{r}");
        // IP's hands are reviewed at IP's decisions.
        let r = api.handle("review\nline=Check\nhand=AsKd\naction=Check");
        assert!(r.contains("\"player\":1"), "{r}");
        let r = api.handle("review\nline=Check,Check\nhand=AsKd");
        assert!(r.contains("No one acts"), "{r}");
    }

    #[test]
    fn subgames_keep_the_reviewed_hand() {
        let mut api = Api::default();
        api.handle("solve_start\nboard=Kh8d5c3s\npot=10\nstack=100\noop=88,QJs\nip=AK\nturn_oop_bets=100\nturn_ip_bets=\noop_bets=100\nip_bets=\noop_raises=\nip_raises=\nallin=no\nkeep_oop=6h4h");
        api.handle("solve_step\niterations=100");
        // OOP's 6h4h is in no one's preflop range, but it stays in for the river.
        let r = api.handle("subgame\nline=Check,Check,2d\nkeep_oop=6h4h");
        assert!(r.contains("6h4h:0.001") || r.contains("4h6h:0.001") || r.contains("6h4h,") || r.contains("4h6h,"), "{r}");
        let r = api.handle("subgame\nline=Check,Check,2d\nkeep_oop=6h4h\nkeep_ip=4h");
        assert!(r.contains("Bad keep_ip"), "{r}");
    }

    fn request(words: &[u32], floats: &[u8]) -> Vec<u8> {
        let mut bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        bytes.extend_from_slice(floats);
        bytes
    }

    fn add_floats(total: &mut Vec<u8>, more: &[u8]) {
        if total.is_empty() {
            *total = more.to_vec();
            return;
        }
        for (t, m) in total.chunks_exact_mut(4).zip(more.chunks_exact(4)) {
            let sum = f32::from_le_bytes([t[0], t[1], t[2], t[3]]) + f32::from_le_bytes([m[0], m[1], m[2], m[3]]);
            t.copy_from_slice(&sum.to_le_bytes());
        }
    }

    /// The web app's split solve: a turn instance and two river instances
    /// trading binary messages, then gathering, then showing the solution.
    #[test]
    fn split_solving_through_the_binary_interface() {
        let spot = "solve_start\nboard=Ks7d2c9h\npot=20\nstack=90\noop=AK,KQ,99,77,QJs,T8s\nip=AA,KJ,TT,QTs,86s\n\
                    oop_bets=75\nip_bets=75\noop_raises=\nip_raises=\nturn_oop_bets=66\nturn_ip_bets=66";
        let mut turn = Api::default();
        assert!(turn.handle(&format!("{spot}\nrole=turn")).contains("\"deal_cards\":48"));
        let shares = ["0,2,4,6,8,10,12,14,16,18,20,22,24,26,28,30,32,34,36,38,40,42,44,46", "1,3,5,7,9,11,13,15,17,19,21,23,25,27,29,31,33,35,37,39,41,43,45,47"];
        let mut rivers: Vec<Api> = shares
            .iter()
            .map(|cards| {
                let mut api = Api::default();
                let r = api.handle(&format!("{spot}\nrole=rivers\ncards={cards}"));
                assert!(r.contains("\"ok\":true"), "{r}");
                api
            })
            .collect();
        assert!(turn.handle("solve_step\niterations=1").contains("\"ok\":false"));

        let pass = |turn: &mut Api, rivers: &mut [Api], it: u32, player: u32, kind: u32| {
            let reach = turn.handle_binary(&request(&[CHANCE_REACH, player, kind], &[])).unwrap();
            let mut total = Vec::new();
            for r in rivers.iter_mut() {
                add_floats(&mut total, &r.handle_binary(&request(&[RIVER_PASS, it, player, kind], &reach)).unwrap());
            }
            turn.handle_binary(&request(&[FINISH_PASS, player, kind], &total)).unwrap()
        };
        let iterations = 200;
        for _ in 0..iterations {
            let it = turn.handle_binary(&request(&[BEGIN_ITERATION], &[])).unwrap();
            let it = u32::from_le_bytes([it[0], it[1], it[2], it[3]]);
            for player in 0..2 {
                assert!(pass(&mut turn, &mut rivers, it, player, 0).is_empty());
            }
        }
        let best: Vec<f64> = (0..2)
            .map(|p| {
                let out = pass(&mut turn, &mut rivers, iterations, p, 1);
                f64::from_le_bytes(out[8..16].try_into().unwrap())
            })
            .collect();
        let exploitability = (best[0] + best[1]) / 2.0 / 20.0 * 100.0;
        // The same as solving in one piece, up to f32 rounding.
        let mut whole = Api::default();
        whole.handle(spot);
        let r = whole.handle(&format!("solve_step\niterations={iterations}"));
        let one: f64 = field(&r, "exploitability").parse().unwrap();
        assert!((exploitability - one).abs() < 0.05, "split {exploitability}, whole {one}");

        for (r, cards) in rivers.iter_mut().zip(shares) {
            let sums = r.handle_binary(&request(&[EXPORT_SUMS], &[])).unwrap();
            let cards: Vec<u32> = cards.split(',').map(|c| c.parse().unwrap()).collect();
            let words = [vec![IMPORT_SUMS, cards.len() as u32], cards].concat();
            turn.handle_binary(&request(&words, &sums)).unwrap();
        }
        // The turn instance now holds the whole solution.
        let r = turn.handle("view\nline=Check,Check,Qh");
        assert!(r.contains("\"player\":0") && r.contains("\"Bet 15\""), "{r}");
        let r = turn.handle("deal\nhero=1\nseed=7");
        assert!(r.contains("\"ok\":true"), "{r}");
        assert!(turn.handle_binary(&request(&[99], &[])).is_err());
    }

    #[test]
    fn grades() {
        assert_eq!(grade(0.0, 0.7, 0.7), "best");
        assert_eq!(grade(0.5, 0.3, 0.7), "correct");
        // In the mix: fine even if noise makes it look slightly worse.
        assert_eq!(grade(3.0, 0.06, 0.56), "correct");
        // Never played, but worth about the same: fine too.
        assert_eq!(grade(0.8, 0.0, 1.0), "correct");
        assert_eq!(grade(3.0, 0.0, 1.0), "inaccuracy");
        assert_eq!(grade(10.0, 0.0, 1.0), "mistake");
        assert_eq!(grade(40.0, 0.0, 1.0), "blunder");
    }

    #[test]
    fn errors_are_json() {
        let mut api = Api::default();
        let r = api.handle("solve_start\nboard=Ks\noop=AA\nip=KK");
        assert!(r.starts_with("{\"ok\":false,\"error\":\""), "{r}");
        assert_eq!(string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }
}

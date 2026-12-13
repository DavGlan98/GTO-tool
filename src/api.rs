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
use crate::holdem::postflop::{PostflopGame, PostflopSolver};
use crate::holdem::tree::{Node, StreetSizes, TreeConfig, parse_sizes};
use crate::holdem::view::node_view;

#[derive(Default)]
pub struct Api {
    solver: Option<PostflopSolver>,
}

impl Api {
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
        let oop = presets::resolve(get("oop", "")).map_err(|e| format!("OOP range: {e}"))?;
        let ip = presets::resolve(get("ip", "")).map_err(|e| format!("IP range: {e}"))?;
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
        let memory = game.memory_needed();
        if memory > MEMORY_LIMIT {
            return Err(format!(
                "This spot needs about {} MB, more than the {} MB limit. Use fewer bet sizes (especially on the turn), fewer raises, or narrower ranges.",
                memory >> 20,
                MEMORY_LIMIT >> 20
            ));
        }
        let combos = [game.weights[0].iter().sum::<f64>(), game.weights[1].iter().sum::<f64>()];
        let nodes = game.tree.nodes.len();
        let solver = PostflopSolver::new(game);
        let exploitability = solver.exploitability();
        self.solver = Some(solver);
        Ok(format!(
            ",\"combos\":[{},{}],\"nodes\":{nodes},\"memory_mb\":{},\"exploitability\":{}",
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
        let detail = solver.hand_detail(&refs, hands[hero])?;
        if detail.player != hero {
            return Err("It is not the hero's turn".into());
        }
        let node = solver.follow(&refs)?.node;
        let Node::Decision { actions, put_in, .. } = &solver.game.tree.nodes[node] else { unreachable!() };
        let labels: Vec<String> = actions.iter().map(|a| a.label()).collect();
        let action = params.get("action").copied().unwrap_or("");
        let chosen = labels.iter().position(|l| l == action).ok_or(format!("No action {action} here"))?;
        let pot = solver.game.pot() + put_in[0] + put_in[1];
        let best_ev = detail.evs.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let loss = best_ev - detail.evs[chosen];
        let loss_pct = loss / pot * 100.0;
        let best_freq = detail.freqs.iter().cloned().fold(0.0, f64::max);
        // Frequencies mean nothing for a hand the solution never brings here.
        let grade = if detail.reached < 0.02 {
            grade(loss_pct, 0.0, 0.0)
        } else {
            grade(loss_pct, detail.freqs[chosen], best_freq)
        };

        line.push(labels[chosen].clone());
        let refs: Vec<&str> = line.iter().map(String::as_str).collect();
        let mut rng = Self::rng(params);
        line.extend(solver.play_on(&refs, hands, hero, |p| rng.pick(p))?);

        let freqs: Vec<String> = detail.freqs.iter().map(|&f| number(f)).collect();
        let evs: Vec<String> = detail.evs.iter().map(|&e| number(e)).collect();
        let quoted: Vec<String> = labels.iter().map(|l| string(l)).collect();
        Ok(format!(
            ",\"graded\":{{\"actions\":[{}],\"chosen\":{chosen},\"freqs\":[{}],\"evs\":[{}],\"loss\":{},\"loss_pct\":{},\"grade\":{},\"reached\":{},\"pot\":{}}}{}",
            quoted.join(","),
            freqs.join(","),
            evs.join(","),
            number(loss),
            number(loss_pct),
            string(grade),
            number(detail.reached),
            number(pot),
            self.trainer_state(&line, hands, hero)?
        ))
    }

    /// Where the trainer's hand stands after `line`: the options if the
    /// hero is to act, or the result if the hand is over.
    fn trainer_state(&self, line: &[String], hands: [usize; 2], hero: usize) -> Result<String, String> {
        let solver = self.solver()?;
        let refs: Vec<&str> = line.iter().map(String::as_str).collect();
        let at = solver.follow(&refs)?;
        let quoted: Vec<String> = line.iter().map(|l| string(l)).collect();
        let mut board = solver.game.board.clone();
        board.extend(at.dealt);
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

/// The most memory a solve may use for its learned data.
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

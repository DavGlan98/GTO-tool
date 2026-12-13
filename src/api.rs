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

use crate::holdem::cards::parse_cards;
use crate::holdem::presets;
use crate::holdem::range::class_name;
use crate::holdem::river::{RiverGame, RiverSolver};
use crate::holdem::tree::{TreeConfig, parse_sizes};
use crate::holdem::view::node_view;

#[derive(Default)]
pub struct Api {
    solver: Option<RiverSolver>,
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
        let config = TreeConfig {
            pot: num("pot", "20")?,
            stack: num("stack", "90")?,
            bet_sizes: [parse_sizes(get("oop_bets", "50,100"))?, parse_sizes(get("ip_bets", "50,100"))?],
            raise_sizes: [parse_sizes(get("oop_raises", "100"))?, parse_sizes(get("ip_raises", "100"))?],
            add_all_in: get("allin", "yes") != "no",
            max_raises: get("max_raises", "3").parse().map_err(|_| "Bad max_raises".to_string())?,
        };
        if config.pot <= 0.0 || config.stack < 0.0 {
            return Err("The pot must be positive and the stack not negative".into());
        }
        let game = RiverGame::new(&board, [&oop, &ip], config)?;
        let combos = [game.weights[0].iter().sum::<f64>(), game.weights[1].iter().sum::<f64>()];
        let nodes = game.tree.nodes.len();
        let solver = RiverSolver::new(game);
        let exploitability = solver.exploitability();
        self.solver = Some(solver);
        Ok(format!(
            ",\"combos\":[{},{}],\"nodes\":{nodes},\"exploitability\":{}",
            number(combos[0]),
            number(combos[1]),
            number(exploitability)
        ))
    }

    fn solver(&self) -> Result<&RiverSolver, String> {
        self.solver.as_ref().ok_or("No spot is being solved".into())
    }

    fn solve_step(&mut self, params: &HashMap<&str, &str>) -> Result<String, String> {
        let iterations: u32 = params.get("iterations").copied().unwrap_or("10").parse().map_err(|_| "Bad iterations")?;
        let solver = self.solver.as_mut().ok_or("No spot is being solved")?;
        solver.run(iterations);
        let [oop_ev, ip_ev] = solver.expected_values();
        Ok(format!(
            ",\"iterations\":{},\"exploitability\":{},\"ev\":[{},{}]",
            solver.iterations(),
            number(solver.exploitability()),
            number(oop_ev),
            number(ip_ev)
        ))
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

    #[test]
    fn errors_are_json() {
        let mut api = Api::default();
        let r = api.handle("solve_start\nboard=Ks\noop=AA\nip=KK");
        assert!(r.starts_with("{\"ok\":false,\"error\":\""), "{r}");
        assert_eq!(string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }
}

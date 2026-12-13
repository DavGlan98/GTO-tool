//! The library: spots solved ahead of time, natively, for the web app to
//! load at once.
//!
//! A full flop solution holds every turn and river, gigabytes. A library file
//! keeps only what the first street needs: its strategy sums, and both
//! players' values at each first deal (see `PostflopSolver::load_library`).
//! The web app shows and trains the first street from it, and solves a turn
//! on demand from the ranges the flop line leaves (`Api::subgame`).
//!
//! A file is:
//!
//! ```text
//! "GTOL"  u32 version (1)
//! u32 length, then the spot's solve_start parameters (UTF-8 text)
//! u32 length, then a JSON summary: iterations, exploitability, ev
//! a LOAD_LIBRARY request for Api::handle_binary: u32 7, u32 sums,
//!     u32 values0, u32 values1, then that many f32 numbers
//! ```
//!
//! All numbers little-endian. The spots to solve are listed in
//! `library/spots.txt`; `gto batch` solves them into `web/public/library`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use crate::api::Api;
use crate::holdem::postflop::PostflopSolver;

const MAGIC: &[u8; 4] = b"GTOL";
const VERSION: u32 = 1;
const LOAD_LIBRARY: u32 = 7;

/// One spot's file contents.
pub fn encode(params: &str, solver: &PostflopSolver, iterations: u32, exploitability: f64, ev: [f64; 2]) -> Vec<u8> {
    let sums = solver.first_street_sums();
    let values = solver.first_deal_values();
    let summary = format!(
        "{{\"iterations\":{iterations},\"exploitability\":{},\"ev\":[{},{}]}}",
        json_number(exploitability),
        json_number(ev[0]),
        json_number(ev[1])
    );
    let mut out = Vec::new();
    out.extend(MAGIC);
    let word = |out: &mut Vec<u8>, x: u32| out.extend(x.to_le_bytes());
    word(&mut out, VERSION);
    word(&mut out, params.len() as u32);
    out.extend(params.as_bytes());
    word(&mut out, summary.len() as u32);
    out.extend(summary.as_bytes());
    for x in [LOAD_LIBRARY, sums.len() as u32, values[0].len() as u32, values[1].len() as u32] {
        word(&mut out, x);
    }
    for v in sums.iter().chain(&values[0]).chain(&values[1]) {
        out.extend(v.to_le_bytes());
    }
    out
}

/// A file's parts: the parameters, the JSON summary, and the LOAD_LIBRARY
/// request.
pub fn decode(bytes: &[u8]) -> Result<(String, String, &[u8]), String> {
    let word = |at: usize| -> Result<u32, String> {
        bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| "File too short".to_string())
    };
    if bytes.get(..4) != Some(MAGIC) {
        return Err("Not a library file".into());
    }
    if word(4)? != VERSION {
        return Err("Unknown library file version".into());
    }
    let text = |at: usize| -> Result<(String, usize), String> {
        let n = word(at)? as usize;
        let raw = bytes.get(at + 4..at + 4 + n).ok_or("File too short")?;
        Ok((String::from_utf8(raw.to_vec()).map_err(|_| "Bad text in file")?, at + 4 + n))
    };
    let (params, at) = text(8)?;
    let (summary, at) = text(at)?;
    Ok((params, summary, &bytes[at..]))
}

fn json_number(x: f64) -> String {
    if x.is_finite() { format!("{}", (x * 1e6).round() / 1e6) } else { "null".into() }
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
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

/// A group of spots sharing everything but the board, from `spots.txt`.
#[derive(Clone, Debug)]
pub struct Group {
    pub id: String,
    pub title: String,
    /// solve_start parameters, less the board.
    pub params: BTreeMap<String, String>,
    pub boards: Vec<String>,
    /// Stop once exploitability is below this, in % of the pot.
    pub target: f64,
    pub max_iterations: u32,
}

impl Group {
    /// The solve_start parameters for one board, in a fixed order, so a
    /// file can tell whether it was solved with the same settings.
    pub fn spot_params(&self, board: &str) -> String {
        let mut lines = vec![format!("board={board}")];
        lines.extend(self.params.iter().map(|(k, v)| format!("{k}={v}")));
        lines.join("\n")
    }
}

/// Reads a spots file: `[id]` starts a group, then `key=value` lines. Keys
/// `title`, `target`, `max_iterations` and `boards` (comma separated) are the
/// library's; the rest are solve_start parameters. `#` starts a comment.
pub fn parse_spots(text: &str) -> Result<Vec<Group>, String> {
    let mut groups: Vec<Group> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(id) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            groups.push(Group {
                id: id.trim().to_string(),
                title: id.trim().to_string(),
                params: BTreeMap::new(),
                boards: vec![],
                target: 0.5,
                max_iterations: 1000,
            });
            continue;
        }
        let group = groups.last_mut().ok_or(format!("Line {}: a setting before any [group]", n + 1))?;
        let (key, value) = line.split_once('=').ok_or(format!("Line {}: expected key=value", n + 1))?;
        let (key, value) = (key.trim(), value.trim());
        match key {
            "title" => group.title = value.to_string(),
            "target" => group.target = value.parse().map_err(|_| format!("Line {}: bad target", n + 1))?,
            "max_iterations" => {
                group.max_iterations = value.parse().map_err(|_| format!("Line {}: bad max_iterations", n + 1))?
            }
            "boards" => group.boards.extend(value.split(',').map(str::trim).filter(|b| !b.is_empty()).map(String::from)),
            "board" | "role" | "cards" => return Err(format!("Line {}: {key} is set per spot", n + 1)),
            _ => {
                group.params.insert(key.to_string(), value.to_string());
            }
        }
    }
    Ok(groups)
}

/// Where a spot's file goes under the library folder.
pub fn spot_file(group: &Group, board: &str) -> String {
    format!("{}/{}.bin", group.id, board)
}

/// Solves every spot not already solved with the same settings, writing
/// each file as it finishes, then writes `index.json`. `only` limits it to
/// spot ids (`group` or `group/board`) that start with it; `dry_run` only
/// reports each spot's size.
pub fn batch(groups: &[Group], out: &Path, only: Option<&str>, dry_run: bool) -> Result<(), String> {
    let selected = |group: &Group, board: &str| only.is_none_or(|o| format!("{}/{}", group.id, board).starts_with(o));
    let total = groups.iter().map(|g| g.boards.iter().filter(|b| selected(g, b)).count()).sum::<usize>();
    let mut done = 0;
    for group in groups {
        for board in &group.boards {
            if !selected(group, board) {
                continue;
            }
            done += 1;
            let params = group.spot_params(board);
            let path = out.join(spot_file(group, board));
            if !dry_run && is_current(&path, &params, group.target) {
                println!("[{done}/{total}] {}/{board}: already solved", group.id);
                continue;
            }
            let mut api = Api::with_memory_limit(usize::MAX);
            let start = parse_reply(&api.handle(&format!("solve_start\n{params}")))?;
            println!("[{done}/{total}] {}/{board}: {} MB, {} nodes", group.id, field(&start, "memory_mb"), field(&start, "nodes"));
            if dry_run {
                continue;
            }
            let bytes = solve_spot(&mut api, &params, group)?;
            std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            println!("    wrote {} ({} KB)", path.display(), bytes.len() / 1024);
        }
    }
    if !dry_run {
        write_index(groups, out)?;
    }
    Ok(())
}

fn parse_reply(reply: &str) -> Result<String, String> {
    if reply.starts_with("{\"ok\":true") {
        Ok(reply.to_string())
    } else {
        Err(reply.to_string())
    }
}

/// A number field from a flat JSON reply, as text.
fn field<'a>(json: &'a str, key: &str) -> &'a str {
    let pat = format!("\"{key}\":");
    json.find(&pat).map_or("?", |i| {
        let rest = &json[i + pat.len()..];
        &rest[..rest.find([',', '}']).unwrap_or(rest.len())]
    })
}

fn is_current(path: &Path, params: &str, target: f64) -> bool {
    let Ok(bytes) = std::fs::read(path) else { return false };
    let Ok((saved, summary, _)) = decode(&bytes) else { return false };
    saved == params && field(&summary, "exploitability").parse::<f64>().is_ok_and(|e| e <= target)
}

fn solve_spot(api: &mut Api, params: &str, group: &Group) -> Result<Vec<u8>, String> {
    let solver = api.solver_mut().ok_or("No solver")?;
    let started = Instant::now();
    // Measuring costs about one iteration; every 25 keeps it near 4%.
    let mut measure = solver.measure();
    while measure.exploitability > group.target && solver.iterations() < group.max_iterations {
        solver.run(25.min(group.max_iterations - solver.iterations()));
        measure = solver.measure();
        println!(
            "    {:>5} iterations  {:>7.3}% pot  {:>6.0}s",
            solver.iterations(),
            measure.exploitability,
            started.elapsed().as_secs_f64()
        );
    }
    if measure.exploitability > group.target {
        println!("    stopped at {} iterations, above the {}% target", solver.iterations(), group.target);
    }
    Ok(encode(params, solver, solver.iterations(), measure.exploitability, measure.ev))
}

/// Lists every spot with a file, for the web app.
fn write_index(groups: &[Group], out: &Path) -> Result<(), String> {
    let mut items = Vec::new();
    for group in groups {
        let mut spots = Vec::new();
        for board in &group.boards {
            let file = spot_file(group, board);
            let Ok(bytes) = std::fs::read(out.join(&file)) else { continue };
            let (params, summary, _) = decode(&bytes)?;
            if params != group.spot_params(board) {
                continue;
            }
            spots.push(format!(
                "{{\"board\":{},\"file\":{},\"bytes\":{},\"summary\":{summary}}}",
                json_string(board),
                json_string(&file),
                bytes.len()
            ));
        }
        let params: Vec<String> = group.params.iter().map(|(k, v)| format!("{}:{}", json_string(k), json_string(v))).collect();
        items.push(format!(
            "{{\"id\":{},\"title\":{},\"params\":{{{}}},\"spots\":[{}]}}",
            json_string(&group.id),
            json_string(&group.title),
            params.join(","),
            spots.join(",")
        ));
    }
    let path = out.join("index.json");
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    std::fs::write(&path, format!("{{\"groups\":[{}]}}\n", items.join(","))).map_err(|e| e.to_string())?;
    println!("wrote {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOT: &str = "board=Ks7d2c\npot=20\nstack=90\noop=AK,KQ,99,77,QJs,T8s\nip=AA,KJ,TT,QTs,86s\n\
        flop_oop_bets=33\nflop_ip_bets=33\nflop_oop_raises=\nflop_ip_raises=\nflop_allin=no\n\
        turn_oop_bets=66\nturn_ip_bets=66\nturn_oop_raises=\nturn_ip_raises=\nturn_allin=no\n\
        oop_bets=75\nip_bets=75\noop_raises=\nip_raises=\nallin=yes";

    fn solved(iterations: u32) -> (Api, Vec<u8>) {
        let mut api = Api::default();
        parse_reply(&api.handle(&format!("solve_start\n{SPOT}"))).unwrap();
        let solver = api.solver_mut().unwrap();
        solver.run(iterations);
        let m = solver.measure();
        let bytes = encode(SPOT, solver, iterations, m.exploitability, m.ev);
        (api, bytes)
    }

    fn load(bytes: &[u8]) -> Api {
        let (params, _, request) = decode(bytes).unwrap();
        let mut api = Api::default();
        parse_reply(&api.handle(&format!("solve_start\n{params}\nrole=library"))).unwrap();
        api.handle_binary(request).unwrap();
        api
    }

    /// A loaded library solution shows the same flop, measures the same, and
    /// values hands the same as the full solve it came from.
    #[test]
    fn library_solution_matches_the_full_solve() {
        let (mut full, bytes) = solved(60);
        let mut lib = load(&bytes);
        assert_eq!(full.handle("view\nline=Check"), lib.handle("view\nline=Check"));
        assert_eq!(full.handle("view\nline=Bet 6.6"), lib.handle("view\nline=Bet 6.6"));
        let [a, b] = [full.solver_mut().unwrap().measure(), lib.solver_mut().unwrap().measure()];
        assert!((a.exploitability - b.exploitability).abs() < 1e-4, "{} vs {}", a.exploitability, b.exploitability);
        assert!((a.ev[0] - b.ev[0]).abs() < 1e-4);
        let (f, l) = (full.solver_mut().unwrap(), lib.solver_mut().unwrap());
        for hand in 0..f.game.hands[1].len() {
            let (x, y) = (f.hand_detail(&["Check"], hand), l.hand_detail(&["Check"], hand));
            if let (Ok(x), Ok(y)) = (x, y) {
                for (ex, ey) in x.evs.iter().zip(&y.evs) {
                    assert!((ex - ey).abs() < 1e-3, "hand {hand}: {ex} vs {ey}");
                }
            }
        }
    }

    /// The trainer on a library solution plays the flop and stops at the turn.
    #[test]
    fn library_trainer_stops_at_the_turn() {
        let (_, bytes) = solved(30);
        let mut lib = load(&bytes);
        for seed in 1..20 {
            let reply = lib.handle(&format!("deal\nhero=any\nseed={seed}"));
            assert!(reply.starts_with("{\"ok\":true"), "{reply}");
            assert!(reply.contains("\"board\":[\"Ks\",\"7d\",\"2c\"]"), "{reply}");
        }
        let reply = lib.handle("view\nline=Check,Check");
        assert!(reply.contains("\"deal\":[\""), "{reply}");
    }

    /// A turn solved from the subgame of a flop line starts from the ranges
    /// that reach it, with the pot and stacks there.
    #[test]
    fn subgame_is_a_spot_of_its_own() {
        let (_, bytes) = solved(30);
        let mut lib = load(&bytes);
        let reply = lib.handle("subgame\nline=Check,Bet 6.6,Call,9h");
        assert!(reply.contains("board=Ks7d2c9h\\npot=33.2\\nstack=83.4"), "{reply}");
        let params = reply.split("\"params\":\"").nth(1).unwrap().trim_end_matches("\"}").replace("\\n", "\n");
        // Hands holding the turn card are gone.
        for range in params.lines().filter(|l| l.starts_with("oop=") || l.starts_with("ip=")) {
            assert!(!range.contains("9h"), "{range}");
        }
        let mut turn = Api::default();
        let start = turn.handle(&format!("solve_start\n{params}"));
        assert!(start.starts_with("{\"ok\":true"), "{start}");
        assert!(turn.handle("solve_step\niterations=20").starts_with("{\"ok\":true"));
        // A subgame starts at a dealt card.
        assert!(lib.handle("subgame\nline=Check").contains("\"ok\":false"));
    }

    #[test]
    fn spots_file_parses() {
        let groups = parse_spots(
            "# comment\n[btn-vs-bb]\ntitle=BTN vs BB\npot=5.5\noop=@bb-call-vs-btn # inline\ntarget=0.4\nboards=Qs8d4c, Ah7d2c\n",
        )
        .unwrap();
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert_eq!((g.id.as_str(), g.title.as_str(), g.target), ("btn-vs-bb", "BTN vs BB", 0.4));
        assert_eq!(g.boards, ["Qs8d4c", "Ah7d2c"]);
        assert_eq!(g.spot_params("Qs8d4c"), "board=Qs8d4c\noop=@bb-call-vs-btn\npot=5.5");
        assert!(parse_spots("pot=5").is_err());
    }

    #[test]
    fn files_round_trip() {
        let (_, bytes) = solved(5);
        let (params, summary, request) = decode(&bytes).unwrap();
        assert_eq!(params, SPOT);
        assert!(summary.contains("\"iterations\":5"), "{summary}");
        assert_eq!(u32::from_le_bytes(request[..4].try_into().unwrap()), LOAD_LIBRARY);
        assert!(decode(b"nope").is_err());
    }
}

use std::collections::{BTreeMap, HashMap};
use std::process::ExitCode;
use std::time::Instant;

use gto::cfr::{Solver, Variant};
use gto::exploit::{expected_value, exploitability};
use gto::game::Game;
use gto::games::kuhn::Kuhn;
use gto::games::leduc::Leduc;
use gto::holdem::cards::{card_name, parse_cards};
use gto::holdem::presets;
use gto::holdem::range::class_name;
use gto::holdem::river::{RiverGame, RiverSolver};
use gto::holdem::tree::{Node, TreeConfig, chips};

const USAGE: &str = "\
Usage:
  gto river [options]     Solve a heads-up no-limit hold'em river spot
  gto ranges              List the preset preflop ranges (use them as @id)
  gto kuhn  [options]     Solve Kuhn poker (a test game)
  gto leduc [options]     Solve Leduc hold'em (a test game)

River options:
  --board CARDS     Five board cards        (default \"Ks7d2c9h3s\")
  --pot N           Pot at the river        (default 20)
  --stack N         Effective stack behind  (default 90)
  --oop RANGE       Out-of-position range, e.g. \"QQ+,AKs,AQo:0.5\" or a preset
                    like @bb-call-vs-btn
  --ip RANGE        In-position range
  --bets LIST       Bet sizes in % of pot   (default \"50,100\")
  --raises LIST     Raise sizes in % of pot (default \"100\")
  --allin yes|no    Always allow all-in     (default yes)
  --max-raises N    Bets + raises allowed   (default 3)
  --iters N         Most iterations to run  (default 1000)
  --target PCT      Stop once exploitability is below PCT% of pot (default 0.3)
  --line ACTIONS    Show the strategy after these actions, comma separated,
                    e.g. \"Check,Bet 10\" (default: the first decision)

Kuhn / Leduc options:
  --iters N         Iterations (default 100000 for kuhn, 1000 for leduc)
  --algo NAME       cfr (vanilla) or cfr+ (default)
  --spot PREFIX     Print only information sets starting with PREFIX";

const DEFAULT_OOP: &str = "22+,A2s+,K5s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,64s+,54s,A8o+,K9o+,Q9o+,J9o+,T9o";
const DEFAULT_IP: &str = "22+,A2s+,K7s+,Q9s+,J9s+,T8s+,98s,87s,76s,65s,A9o+,KTo+,QTo+,JTo";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("ranges") => list_presets(),
        Some(cmd @ ("river" | "kuhn" | "leduc")) => {
            parse_flags(&args[1..]).and_then(|flags| match cmd {
                "river" => run_river(&flags),
                _ => run_toy(cmd, &flags),
            })
        }
        Some(other) => Err(format!("Unknown command: {other}")),
        None => Err("Missing command.".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

type Flags = HashMap<String, String>;

fn parse_flags(args: &[String]) -> Result<Flags, String> {
    let mut flags = HashMap::new();
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let name = flag.strip_prefix("--").ok_or(format!("Expected an option, got {flag}"))?;
        let value = args.next().ok_or(format!("{flag} needs a value"))?;
        flags.insert(name.to_string(), value.clone());
    }
    Ok(flags)
}

fn flag<T: std::str::FromStr>(flags: &Flags, name: &str, default: T) -> Result<T, String> {
    match flags.get(name) {
        Some(v) => v.parse().map_err(|_| format!("Bad value for --{name}: {v}")),
        None => Ok(default),
    }
}

fn check_flags(flags: &Flags, allowed: &[&str]) -> Result<(), String> {
    match flags.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(format!("Unknown option: --{k}")),
        None => Ok(()),
    }
}

/// Parses "50,100" (percentages) into [0.5, 1.0].
fn sizes(text: &str) -> Result<Vec<f64>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('%').parse::<f64>().map(|p| p / 100.0).map_err(|_| format!("Bad size: {s}")))
        .collect()
}

fn run_river(flags: &Flags) -> Result<(), String> {
    check_flags(
        flags,
        &["board", "pot", "stack", "oop", "ip", "bets", "raises", "allin", "max-raises", "iters", "target", "line"],
    )?;
    let board = parse_cards(flags.get("board").map_or("Ks7d2c9h3s", String::as_str))?;
    let oop = presets::resolve(flags.get("oop").map_or(DEFAULT_OOP, String::as_str))?;
    let ip = presets::resolve(flags.get("ip").map_or(DEFAULT_IP, String::as_str))?;
    let bets = sizes(flags.get("bets").map_or("50,100", String::as_str))?;
    let raises = sizes(flags.get("raises").map_or("100", String::as_str))?;
    let config = TreeConfig {
        pot: flag(flags, "pot", 20.0)?,
        stack: flag(flags, "stack", 90.0)?,
        bet_sizes: [bets.clone(), bets],
        raise_sizes: [raises.clone(), raises],
        add_all_in: flag(flags, "allin", "yes".to_string())? != "no",
        max_raises: flag(flags, "max-raises", 3)?,
    };
    let iters: u32 = flag(flags, "iters", 1000)?;
    let target: f64 = flag(flags, "target", 0.3)?;
    let line: Vec<&str> = match flags.get("line") {
        Some(l) => l.split(',').map(str::trim).filter(|s| !s.is_empty()).collect(),
        None => vec![],
    };

    let pot = config.pot;
    let game = RiverGame::new(&board, [&oop, &ip], config)?;
    let board_text: Vec<String> = board.iter().map(|&c| card_name(c)).collect();
    println!("River: {}   pot {}   stacks {}", board_text.join(" "), chips(pot), chips(game.tree.config.stack));
    println!(
        "Ranges: OOP {} combos, IP {} combos.  Tree: {} nodes\n",
        chips(game.weights[0].iter().sum()),
        chips(game.weights[1].iter().sum()),
        game.tree.nodes.len()
    );

    let mut solver = RiverSolver::new(game);
    let start = Instant::now();
    println!("{:>10}  {:>22}  {:>8}", "iterations", "exploitability (% pot)", "seconds");
    let mut next_report = 10;
    loop {
        let step = next_report.min(iters) - solver.iterations();
        solver.run(step);
        let exploit = solver.exploitability();
        println!("{:>10}  {:>22.3}  {:>8.2}", solver.iterations(), exploit, start.elapsed().as_secs_f64());
        if exploit < target || solver.iterations() >= iters {
            break;
        }
        next_report = (next_report * 2).min(iters);
    }

    let [oop_ev, ip_ev] = solver.expected_values();
    println!(
        "\nExpected share of the {} pot:  OOP {:.2} ({:.1}%)   IP {:.2} ({:.1}%)",
        chips(pot),
        oop_ev + pot / 2.0,
        (oop_ev + pot / 2.0) / pot * 100.0,
        ip_ev + pot / 2.0,
        (ip_ev + pot / 2.0) / pot * 100.0
    );

    print_node(&solver, &line)
}

/// Prints who acts after `line`, their overall frequencies, and their
/// strategy for each hand class.
fn print_node(solver: &RiverSolver, line: &[&str]) -> Result<(), String> {
    let (node, reach) = solver.follow(line)?;
    let game = &solver.game;
    let shown = if line.is_empty() { "start of the river".to_string() } else { line.join(", ") };
    let Node::Decision { player, put_in, actions, .. } = &game.tree.nodes[node] else {
        println!("\nAfter {shown}: the hand is over.");
        return Ok(());
    };
    let p = *player;
    let labels: Vec<String> = actions.iter().map(|a| a.label()).collect();
    let pot_now = game.tree.config.pot + put_in[0] + put_in[1];
    let to_call = put_in[1 - p] - put_in[p];
    println!(
        "\n{} to act after: {shown}   (pot {}, to call {})",
        if p == 0 { "OOP" } else { "IP" },
        chips(pot_now),
        chips(to_call)
    );

    // A hand's weight here: how often the player still holds it, times how
    // often the opponent still holds something it does not block.
    let n = game.hands[p].len();
    let compatible = game.compatible_reach(p, &reach[1 - p]);
    let weight: Vec<f64> = (0..n).map(|i| reach[p][i] * compatible[i]).collect();
    let total: f64 = weight.iter().sum();
    if total <= 0.0 {
        println!("This line is never reached under the solution.");
        return Ok(());
    }
    let strategy = solver.average_strategy(node);

    let overall: Vec<String> = labels
        .iter()
        .enumerate()
        .map(|(a, l)| {
            let f: f64 = (0..n).map(|i| weight[i] * strategy[a * n + i]).sum::<f64>() / total;
            format!("{l} {:.1}%", f * 100.0)
        })
        .collect();
    println!("Overall: {}\n", overall.join("   "));

    // Group combos by hand class, strongest class first.
    let mut classes: BTreeMap<String, (u32, f64, f64, Vec<f64>)> = BTreeMap::new();
    for i in 0..n {
        if reach[p][i] <= 1e-9 {
            continue;
        }
        let entry = classes.entry(class_name(game.hands[p][i])).or_insert((0, 0.0, 0.0, vec![0.0; labels.len()]));
        entry.0 = entry.0.max(game.strength[p][i]);
        entry.1 += reach[p][i];
        entry.2 += weight[i];
        for (a, f) in entry.3.iter_mut().enumerate() {
            *f += weight[i] * strategy[a * n + i];
        }
    }
    let mut rows: Vec<_> = classes.into_iter().collect();
    rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));

    let width = labels.iter().map(|l| l.len()).max().unwrap_or(0).max(6);
    print!("{:<6} {:>7}", "Hand", "Combos");
    for l in &labels {
        print!("  {l:>width$}");
    }
    println!();
    for (class, (_, combos, w, freqs)) in rows {
        print!("{class:<6} {combos:>7.2}");
        for f in freqs {
            let pct = if w > 0.0 { f / w * 100.0 } else { 0.0 };
            print!("  {:>width$}", format!("{pct:.0}%"));
        }
        println!();
    }
    println!("\nTo look deeper, add --line \"{}\" with one of: {}", shown_prefix(line), labels.join(", "));
    Ok(())
}

fn shown_prefix(line: &[&str]) -> String {
    let mut parts: Vec<&str> = line.to_vec();
    parts.push("<action>");
    parts.join(",")
}

fn list_presets() -> Result<(), String> {
    for p in presets::all() {
        let range = presets::resolve(&format!("@{}", p.id))?;
        let combos = presets::combos(&range);
        println!("@{:<18} {:>6.1} combos ({:>4.1}%)  [{}]  {}", p.id, combos, combos / 13.26, p.quality, p.name);
    }
    println!("\nSources and notes: ranges/6max-100bb.txt");
    Ok(())
}

fn run_toy(name: &str, flags: &Flags) -> Result<(), String> {
    check_flags(flags, &["iters", "algo", "spot"])?;
    let iters = flag(flags, "iters", if name == "kuhn" { 100_000 } else { 1_000 })?;
    let variant = match flags.get("algo").map_or("cfr+", String::as_str) {
        "cfr" => Variant::Vanilla,
        "cfr+" => Variant::CfrPlus,
        other => return Err(format!("Unknown algorithm: {other}")),
    };
    let spot = flags.get("spot").map(String::as_str);
    match name {
        "kuhn" => solve_toy(&Kuhn, "Kuhn poker", -1.0 / 18.0, iters, variant, spot),
        _ => solve_toy(&Leduc, "Leduc hold'em", -0.0856, iters, variant, spot),
    }
    Ok(())
}

fn solve_toy<G: Game>(game: &G, name: &str, published: f64, iters: u64, variant: Variant, spot: Option<&str>) {
    let mut solver = Solver::new(game, variant);

    println!("Solving {name} with {variant:?}, {iters} iterations\n");
    println!("{:>12}  {:>16}  {:>14}", "iterations", "exploitability", "P0 value");
    let mut checkpoint = 10;
    loop {
        let target = checkpoint.min(iters);
        solver.run(target - solver.iterations());
        let profile = solver.average_profile();
        println!(
            "{:>12}  {:>16.7}  {:>14.6}",
            solver.iterations(),
            exploitability(game, &profile),
            expected_value(game, &profile)
        );
        if target == iters {
            break;
        }
        checkpoint *= 10;
    }
    println!("{:>12}  {:>16}  {:>14.6}", "published", "0", published);

    // By default show everything except Leduc's round 2, which has 270 spots.
    let show = |key: &str| match spot {
        Some(prefix) => key.starts_with(prefix),
        None => !key.contains('/'),
    };
    println!("\nStrategy (history: p/c = check or call, b/r = bet or raise; / = new round)\n");
    for (key, s) in solver.average_profile().into_iter().filter(|(k, _)| show(k)) {
        let mix: Vec<String> =
            s.actions.iter().zip(&s.probs).map(|(a, p)| format!("{a} {:>5.1}%", p * 100.0)).collect();
        println!("  {key:<11} {}", mix.join("   "));
    }
}

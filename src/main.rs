use std::collections::HashMap;
use std::process::ExitCode;
use std::time::Instant;

use gto::cfr::{Solver, Variant};
use gto::exploit::{expected_value, exploitability};
use gto::game::Game;
use gto::games::kuhn::Kuhn;
use gto::games::leduc::Leduc;
use gto::holdem::cards::{card_name, parse_cards};
use gto::holdem::presets;
use gto::holdem::postflop::{PostflopGame, PostflopSolver};
use gto::holdem::tree::{StreetSizes, TreeConfig, chips, parse_sizes};
use gto::holdem::view::node_view;
use gto::library;

const USAGE: &str = "\
Usage:
  gto river [options]     Solve a heads-up no-limit hold'em river spot
  gto turn  [options]     Solve a turn spot (and every river after it)
  gto flop  [options]     Solve a flop spot (and every turn and river)
  gto ranges              List the preset preflop ranges (use them as @id)
  gto batch [options]     Solve the library's spots for the web app
  gto kuhn  [options]     Solve Kuhn poker (a test game)
  gto leduc [options]     Solve Leduc hold'em (a test game)

River, turn and flop options:
  --board CARDS     Five board cards for the river (default \"Ks7d2c9h3s\"),
                    four for the turn (default \"Ks7d2c9h\"), three for the
                    flop (default \"Ks7d2c\")
  --pot N           Pot at the start        (default 20)
  --stack N         Effective stack behind  (default 90)
  --oop RANGE       Out-of-position range, e.g. \"QQ+,AKs,AQo:0.5\" or a preset
                    like @bb-call-vs-btn
  --ip RANGE        In-position range
  --bets LIST       Bet sizes in % of pot   (default \"50,100\")
  --raises LIST     Raise sizes in % of pot (default \"100\")
  --turn-bets LIST  Turn bet sizes          (default \"66\")
  --turn-raises LIST Turn raise sizes       (default none)
  --flop-bets LIST  Flop bet sizes          (default \"33\")
  --flop-raises LIST Flop raise sizes       (default none)
  --allin yes|no    Always allow all-in     (default yes)
  --max-raises N    Bets + raises allowed   (default 3)
  --iters N         Most iterations to run  (default 1000)
  --target PCT      Stop once exploitability is below PCT% of pot (default 0.3)
  --line ACTIONS    Show the strategy after these actions, comma separated,
                    e.g. \"Check,Bet 10\", with the river card as a step on
                    the turn, e.g. \"Check,Check,Qh,Bet 10\"
                    (default: the first decision)

Batch options:
  --spots FILE      The spots to solve      (default library/spots.txt)
  --out DIR         Where the files go      (default web/public/library)
  --only ID         Only spots whose id (group/board) starts with ID
  --dry-run yes     Only show each spot's size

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
        Some("batch") => parse_flags(&args[1..]).and_then(|flags| run_batch(&flags)),
        Some(cmd @ ("river" | "turn" | "flop" | "kuhn" | "leduc")) => {
            parse_flags(&args[1..]).and_then(|flags| match cmd {
                "river" | "turn" | "flop" => run_spot(cmd, &flags),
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

fn run_batch(flags: &Flags) -> Result<(), String> {
    check_flags(flags, &["spots", "out", "only", "dry-run"])?;
    let spots = flags.get("spots").map_or("library/spots.txt", String::as_str);
    let text = std::fs::read_to_string(spots).map_err(|e| format!("{spots}: {e}"))?;
    let groups = library::parse_spots(&text)?;
    let out = flags.get("out").map_or("web/public/library", String::as_str);
    let dry_run = flag(flags, "dry-run", "no".to_string())? == "yes";
    library::batch(&groups, std::path::Path::new(out), flags.get("only").map(String::as_str), dry_run)
}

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

fn run_spot(street: &str, flags: &Flags) -> Result<(), String> {
    check_flags(
        flags,
        &[
            "board", "pot", "stack", "oop", "ip", "bets", "raises", "turn-bets", "turn-raises", "flop-bets", "flop-raises",
            "allin", "max-raises",
            "iters", "target", "line",
        ],
    )?;
    let (default_board, wanted) = match street {
        "flop" => ("Ks7d2c", 3),
        "turn" => ("Ks7d2c9h", 4),
        _ => ("Ks7d2c9h3s", 5),
    };
    let board = parse_cards(flags.get("board").map_or(default_board, String::as_str))?;
    if board.len() != wanted {
        return Err(format!("A {street} spot needs {wanted} board cards"));
    }
    let oop = presets::resolve(flags.get("oop").map_or(DEFAULT_OOP, String::as_str))?;
    let ip = presets::resolve(flags.get("ip").map_or(DEFAULT_IP, String::as_str))?;
    let bets = parse_sizes(flags.get("bets").map_or("50,100", String::as_str))?;
    let raises = parse_sizes(flags.get("raises").map_or("100", String::as_str))?;
    let turn_bets = parse_sizes(flags.get("turn-bets").map_or("66", String::as_str))?;
    let turn_raises = parse_sizes(flags.get("turn-raises").map_or("", String::as_str))?;
    let flop_bets = parse_sizes(flags.get("flop-bets").map_or("33", String::as_str))?;
    let flop_raises = parse_sizes(flags.get("flop-raises").map_or("", String::as_str))?;
    let all_in = flag(flags, "allin", "yes".to_string())? != "no";
    let config = TreeConfig {
        pot: flag(flags, "pot", 20.0)?,
        stack: flag(flags, "stack", 90.0)?,
        flop: StreetSizes { bets: [flop_bets.clone(), flop_bets], raises: [flop_raises.clone(), flop_raises], all_in },
        turn: StreetSizes { bets: [turn_bets.clone(), turn_bets], raises: [turn_raises.clone(), turn_raises], all_in },
        river: StreetSizes { bets: [bets.clone(), bets], raises: [raises.clone(), raises], all_in },
        max_raises: flag(flags, "max-raises", 3)?,
    };
    let iters: u32 = flag(flags, "iters", 1000)?;
    let target: f64 = flag(flags, "target", 0.3)?;
    let line: Vec<&str> = match flags.get("line") {
        Some(l) => l.split(',').map(str::trim).filter(|s| !s.is_empty()).collect(),
        None => vec![],
    };

    let pot = config.pot;
    let game = PostflopGame::new(&board, [&oop, &ip], config)?;
    let board_text: Vec<String> = board.iter().map(|&c| card_name(c)).collect();
    let title = match street {
        "flop" => "Flop",
        "turn" => "Turn",
        _ => "River",
    };
    println!("{title}: {}   pot {}   stacks {}", board_text.join(" "), chips(pot), chips(game.tree.config.stack));
    println!(
        "Ranges: OOP {} combos, IP {} combos.  Tree: {} nodes, {:.0} MB\n",
        chips(game.weights[0].iter().sum()),
        chips(game.weights[1].iter().sum()),
        game.tree.nodes.len(),
        game.memory_needed() as f64 / 1048576.0
    );

    let mut solver = PostflopSolver::new(game);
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
fn print_node(solver: &PostflopSolver, line: &[&str]) -> Result<(), String> {
    let view = node_view(solver, line)?;
    let shown = if line.is_empty() { "the start".to_string() } else { line.join(", ") };
    if !view.deal.is_empty() {
        let cards: Vec<String> = view.deal.iter().map(|&c| card_name(c)).collect();
        println!("\nAfter {shown}: the river is dealt. Add one of: {}", cards.join(" "));
        return Ok(());
    }
    let Some(p) = view.player else {
        println!("\nAfter {shown}: the hand is over ({}).", view.ended.unwrap_or(""));
        return Ok(());
    };
    println!(
        "\n{} to act after: {shown}   (pot {}, to call {})",
        if p == 0 { "OOP" } else { "IP" },
        chips(view.pot),
        chips(view.to_call)
    );
    if view.classes.is_empty() {
        println!("This line is never reached under the solution.");
        return Ok(());
    }
    let overall: Vec<String> =
        view.actions.iter().zip(&view.overall).map(|(l, f)| format!("{l} {:.1}%", f * 100.0)).collect();
    println!("Overall: {}\n", overall.join("   "));

    let width = view.actions.iter().map(|l| l.len()).max().unwrap_or(0).max(6);
    print!("{:<6} {:>7}", "Hand", "Combos");
    for l in &view.actions {
        print!("  {l:>width$}");
    }
    println!();
    for c in &view.classes {
        print!("{:<6} {:>7.2}", c.class, c.combos);
        for f in &c.freqs {
            print!("  {:>width$}", format!("{:.0}%", f * 100.0));
        }
        println!();
    }
    println!("\nTo look deeper, add --line \"{}\" with one of: {}", shown_prefix(line), view.actions.join(", "));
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

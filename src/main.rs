use std::process::ExitCode;

use gto::cfr::{Solver, Variant};
use gto::exploit::{expected_value, exploitability};
use gto::game::Game;
use gto::games::kuhn::Kuhn;
use gto::games::leduc::Leduc;

const USAGE: &str = "\
Usage: gto <kuhn|leduc> [--iters N] [--algo cfr|cfr+] [--spot PREFIX]

  kuhn          Solve Kuhn poker and print the GTO strategy
  leduc         Solve Leduc hold'em and print the round 1 strategy
  --iters N     Iterations to run (default 100000 for kuhn, 1000 for leduc)
  --algo NAME   cfr (vanilla) or cfr+ (default)
  --spot PREFIX Print only information sets starting with PREFIX,
                for example \"KQ:\" for a King on a Queen board";

struct Options {
    game: String,
    iters: u64,
    variant: Variant,
    spot: Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args) {
        Ok(opts) => {
            match opts.game.as_str() {
                "kuhn" => solve(&Kuhn, "Kuhn poker", -1.0 / 18.0, &opts),
                _ => solve(&Leduc, "Leduc hold'em", -0.0856, &opts),
            }
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut args = args.iter();
    let game = match args.next().map(String::as_str) {
        Some(g @ ("kuhn" | "leduc")) => g.to_string(),
        Some(other) => return Err(format!("Unknown game: {other}")),
        None => return Err("Missing game.".into()),
    };
    let mut iters = if game == "kuhn" { 100_000 } else { 1_000 };
    let mut variant = Variant::CfrPlus;
    let mut spot = None;
    while let Some(flag) = args.next() {
        let value = args.next().ok_or(format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--iters" => iters = value.parse().map_err(|_| format!("Bad iteration count: {value}"))?,
            "--algo" => {
                variant = match value.as_str() {
                    "cfr" => Variant::Vanilla,
                    "cfr+" => Variant::CfrPlus,
                    _ => return Err(format!("Unknown algorithm: {value}")),
                }
            }
            "--spot" => spot = Some(value.clone()),
            _ => return Err(format!("Unknown option: {flag}")),
        }
    }
    Ok(Options { game, iters, variant, spot })
}

fn solve<G: Game>(game: &G, name: &str, theory_value: f64, opts: &Options) {
    let (iters, variant) = (opts.iters, opts.variant);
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
    println!("{:>12}  {:>16}  {:>14.6}", "published", "0", theory_value);

    // By default show everything except Leduc's round 2, which has 270 spots.
    let show = |key: &str| match &opts.spot {
        Some(prefix) => key.starts_with(prefix.as_str()),
        None => !key.contains('/'),
    };
    println!("\nStrategy (history: p/c = check or call, b/r = bet or raise; / = new round)\n");
    for (key, s) in solver.average_profile().into_iter().filter(|(k, _)| show(k)) {
        let mix: Vec<String> = s
            .actions
            .iter()
            .zip(&s.probs)
            .map(|(a, p)| format!("{a} {:>5.1}%", p * 100.0))
            .collect();
        println!("  {key:<11} {}", mix.join("   "));
    }
}

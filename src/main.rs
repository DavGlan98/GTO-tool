use std::process::ExitCode;

use gto::cfr::{Solver, Variant};
use gto::exploit::{expected_value, exploitability};
use gto::games::kuhn::Kuhn;

const USAGE: &str = "\
Usage: gto kuhn [--iters N] [--algo cfr|cfr+]

  kuhn          Solve Kuhn poker and print the GTO strategy
  --iters N     Iterations to run (default 100000)
  --algo NAME   cfr (vanilla) or cfr+ (default)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse(&args) {
        Ok((iters, variant)) => {
            solve_kuhn(iters, variant);
            ExitCode::SUCCESS
        }
        Err(msg) => {
            eprintln!("{msg}\n\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn parse(args: &[String]) -> Result<(u64, Variant), String> {
    let mut args = args.iter();
    match args.next().map(String::as_str) {
        Some("kuhn") => {}
        Some(other) => return Err(format!("Unknown game: {other}")),
        None => return Err("Missing game.".into()),
    }
    let mut iters = 100_000;
    let mut variant = Variant::CfrPlus;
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
            _ => return Err(format!("Unknown option: {flag}")),
        }
    }
    Ok((iters, variant))
}

fn solve_kuhn(iters: u64, variant: Variant) {
    let game = Kuhn;
    let mut solver = Solver::new(&game, variant);

    println!("Solving Kuhn poker with {variant:?}, {iters} iterations\n");
    println!("{:>12}  {:>16}  {:>14}", "iterations", "exploitability", "P0 value");
    let mut checkpoint = 10;
    loop {
        let target = checkpoint.min(iters);
        solver.run(target - solver.iterations());
        let profile = solver.average_profile();
        println!(
            "{:>12}  {:>16.7}  {:>14.6}",
            solver.iterations(),
            exploitability(&game, &profile),
            expected_value(&game, &profile)
        );
        if target == iters {
            break;
        }
        checkpoint *= 10;
    }
    println!("{:>12}  {:>16}  {:>14.6}", "theory", "0", -1.0 / 18.0);

    println!("\nStrategy (P0 acts at \"X:\" and \"X:pb\"; P1 at \"X:p\" and \"X:b\")\n");
    for (key, s) in solver.average_profile() {
        let mix: Vec<String> = s
            .actions
            .iter()
            .zip(&s.probs)
            .map(|(a, p)| format!("{a} {:>5.1}%", p * 100.0))
            .collect();
        println!("  {key:<6} {}", mix.join("   "));
    }
}

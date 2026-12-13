//! Times the solver on a realistic turn spot, to guide speed work:
//! `cargo run --example bench` (add `--release` where it is allowed to run).

use std::time::Instant;

use gto::holdem::cards::parse_cards;
use gto::holdem::postflop::{PostflopGame, PostflopSolver};
use gto::holdem::presets;
use gto::holdem::tree::{StreetSizes, TreeConfig};

fn main() {
    let sizes = |bets: Vec<f64>, raises: Vec<f64>| StreetSizes {
        bets: [bets.clone(), bets],
        raises: [raises.clone(), raises],
        all_in: true,
    };
    let config = TreeConfig {
        pot: 5.5,
        stack: 97.5,
        flop: StreetSizes::default(),
        turn: sizes(vec![0.66], vec![]),
        river: sizes(vec![0.33, 0.75, 1.5], vec![1.0]),
        max_raises: 3,
    };
    let board = parse_cards("Qs8d4c2h").unwrap();
    let oop = presets::resolve("@bb-call-vs-btn").unwrap();
    let ip = presets::resolve("@btn-rfi").unwrap();

    let start = Instant::now();
    let game = PostflopGame::new(&board, [&oop, &ip], config).unwrap();
    println!("setup: {:.2}s, {} nodes, {} MB", start.elapsed().as_secs_f64(), game.tree.nodes.len(), game.memory_needed() >> 20);
    let mut solver = PostflopSolver::new(game);

    // Best of several rounds: this machine's clock speed varies a lot.
    let best = |f: &mut dyn FnMut()| {
        (0..5)
            .map(|_| {
                let start = Instant::now();
                f();
                start.elapsed().as_secs_f64() * 1000.0
            })
            .fold(f64::INFINITY, f64::min)
    };
    solver.run(5);
    let iteration = best(&mut || solver.run(4)) / 4.0;
    println!("iteration: {iteration:.0} ms");
    let measure = best(&mut || {
        solver.measure();
    });
    let m = solver.measure();
    println!("measure: {measure:.0} ms ({:.3}% pot, EV {:.4})", m.exploitability, m.ev[0]);
}

# GTO-tool

A poker study tool for the 2NLChillGrind grind.

A self-computing GTO solver: strategies come from Counterfactual Regret
Minimization (CFR), not from hand-entered "correct" plays. Correctness is
measured by exploitability, which is how much a perfect opponent could win
against the strategy (0 means exactly GTO).

## Run

Needs Rust (https://rustup.rs).

    cargo test --release                  # check the solver against known answers
    cargo run --release -- kuhn           # solve Kuhn poker with CFR+
    cargo run --release -- kuhn --algo cfr --iters 1000000
    cargo run --release -- leduc          # solve Leduc hold'em (round 1 shown)
    cargo run --release -- leduc --spot KQ:   # King on a Queen board

On Windows with Smart App Control on, a freshly built test binary is
sometimes blocked (os error 4551). Running `cargo test` without
`--release` builds a different binary, which usually gets through.

## Layout

- `src/game.rs`: the `Game` trait that any poker variant implements
- `src/cfr.rs`: the solver (vanilla CFR and CFR+)
- `src/exploit.rs`: expected value, best response, and exploitability
- `src/games/kuhn.rs`: Kuhn poker, with tests against its known equilibrium
- `src/games/leduc.rs`: Leduc hold'em, with tests against its published game value

## Roadmap

1. Kuhn poker (done)
2. Leduc hold'em (done)
3. River solver for no-limit hold'em
4. Turn and flop solving, with performance work
5. Batch-solve a library of common spots
6. Trainer front end

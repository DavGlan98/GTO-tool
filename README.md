# GTO-tool

A poker study tool for the 2NLChillGrind grind.

A self-computing GTO solver: strategies come from Counterfactual Regret
Minimization (CFR), not from hand-entered "correct" plays. Correctness is
measured by exploitability, which is how much a perfect opponent could win
against the strategy (0 means exactly GTO).

## Web app

Live at https://davglan98.github.io/GTO-tool/ (rebuilt on every push to main).

The solver compiled to WebAssembly, with a browser interface. The Library
tab opens flops solved ahead of time at once (single-raised pots BTN vs BB,
CO vs BB and BTN vs SB; 3-bet pots SB vs BTN and BB vs CO); pick a
turn card and that turn is solved in the browser in seconds. Or set up a
custom spot: pick a board, set ranges (presets or paint a 13x13 grid), choose
bet sizes, solve, then click through the strategy. The Trainer tab deals you hands against the solution and
grades each decision by the EV it gives up. Everything runs in the browser; no server.

    cd web
    npm install        # first time only
    npm run dev        # builds the solver, then opens at http://localhost:5173
    npm run build      # a static site in web/dist, ready to host anywhere

Needs the WebAssembly target once: `rustup target add wasm32-unknown-unknown`.

## Command line

Needs Rust (https://rustup.rs).

    cargo test                            # check the solver against known answers
    cargo run --release -- river          # solve a sample hold'em river spot
    cargo run --release -- river --line "Bet 10"   # IP's response to a half-pot bet
    cargo run --release -- river --board AhKd7c4s2h --pot 30 --stack 70 \
        --oop "AK,KQ,77,44,QJs,JTs" --ip "AA,KJ+,QQ" --bets "33,75"
    cargo run --release -- turn           # solve a turn spot and every river after it
    cargo run --release -- turn --line "Check,Check,Qh"   # OOP on the Qh river
    cargo run --release -- flop --oop "AK,KQ,99,77,QJs,T8s" --ip "AA,KJ,TT,QTs,86s" \
        --pot 20 --stack 90 --flop-bets 33 --turn-bets 66 --bets 75 --raises ""
    cargo run --release -- kuhn           # solve Kuhn poker with CFR+
    cargo run --release -- kuhn --algo cfr --iters 1000000
    cargo run --release -- leduc          # solve Leduc hold'em (round 1 shown)
    cargo run --release -- leduc --spot KQ:   # King on a Queen board

On Windows with Smart App Control on, a freshly built test binary is
sometimes blocked (os error 4551). Running `cargo test` without
`--release` builds a different binary, which usually gets through.

## The library

`library/spots.txt` lists spots to solve ahead of time: groups of shared
settings (ranges, pot, bet sizes) and their flops. `gto batch` solves each
natively, on every core, and saves only what the flop needs (about 40 KB a
spot, against about 1 GB for the whole solve) in `web/public/library`:

    cargo run --release -- batch                  # solve what is missing or changed
    cargo run --release -- batch --dry-run yes    # each spot's size, solving nothing
    cargo run --release -- batch --only btn-vs-bb-srp/Qs8d4c

A flop takes about two minutes on a 12-thread machine. In the web app a
library flop shows its strategy and trains flop decisions; picking a turn card
solves that turn from the ranges the flop line leaves, the same way GTO Wizard
handles turns it has not stored.

## Preflop ranges

`ranges/6max-100bb.txt` holds 6-max 100bb preflop ranges, each with its
source and quality (solver, simplified, or derived). List them with
`cargo run --release -- ranges` and use them as `@id`:

    cargo run --release -- river --board Qs8d4c2h7s --pot 5.5 --stack 97.5 \
        --oop @bb-call-vs-btn --ip @btn-rfi

They cover every opening position, the flat-call and 3-bet ranges against
each open (`@bb-call-vs-co`, `@btn-3bet-vs-co`, ...), and the opener's calls
of a 3-bet (`@co-call-vs-btn-3bet`, ...), so single-raised and 3-bet pots
between any two seats can be set up. Openings are solver output; most
responses are PokerStrategy's hand-made Big Stack Strategy ranges, tighter
than a solver's, and the file says which is which. Tests check each against
the combo counts its source prints. They are a stopgap until the tool solves
preflop itself.

## Layout

- `src/api.rs`: the text-in, JSON-out interface the web app calls
- `src/wasm.rs`: WebAssembly entry points around `api.rs`
- `src/library.rs`: the library's file format and the batch solver
- `web/`: the Svelte web app; the solver runs in a Web Worker
- `src/game.rs`: the `Game` trait that any poker variant implements
- `src/cfr.rs`: the solver (vanilla CFR and CFR+)
- `src/exploit.rs`: expected value, best response, and exploitability
- `src/games/kuhn.rs`: Kuhn poker, with tests against its known equilibrium
- `src/games/leduc.rs`: Leduc hold'em, with tests against its published game value
- `src/holdem/`: no-limit hold'em
  - `cards.rs`: card parsing and the hand evaluator
  - `range.rs`: ranges in standard notation (`QQ+,ATs+,KQo:0.5`)
  - `presets.rs`: the named ranges in `ranges/`
  - `tree.rs`: the betting tree from bet and raise sizes
  - `view.rs`: the strategy at one point of the hand, per hand class
  - `postflop.rs`: the flop, turn and river solver (Discounted CFR over
    whole ranges at once, with a chance node for each card dealt), tested
    against the polarized-river toy game's exact solution, exact all-in
    equity, and the average of separately solved rivers (for a turn) or
    turns (for a flop). Flop and turn spots solve the cards of the first deal
    in parallel: on threads natively, and in the browser on helper web
    workers (`web/src/lib/river.worker.ts`) that trade reach and values with
    the main solver worker every pass

Flop spots are large: every turn and river is solved. The solver keeps
what it learns in 16 bits, which halves the memory for about a fifth more
time (`NodeData` in `src/holdem/postflop.rs` explains how). With narrow
ranges and one size per street a flop solves in the browser in about 20
seconds; with full preflop ranges (BTN open vs BB call) it needs about 1 GB
and takes minutes per hundred iterations. The browser allows about 1 GB per
solver instance (2 GB in all when the spot is split across helpers).

## Roadmap

1. Kuhn poker (done)
2. Leduc hold'em (done)
3. River solver for no-limit hold'em (done)
4. Turn and flop solving, with performance work (done, with 16-bit storage.
   Suit isomorphism would save little: nothing on rainbow unpaired flops,
   about 1.3x on average, and only with ranges that name no single combos)
5. Batch-solve a library of common spots (done: 20 flops in each of five
   matchups, three single-raised pots and two 3-bet pots; next: more flops,
   and BB vs SB, which now fits in about 700 MB)
6. Trainer front end (web app with flop, turn and river solver, strategy browser and trainer)

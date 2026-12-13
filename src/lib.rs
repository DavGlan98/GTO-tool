//! A GTO poker solver that computes strategies itself with CFR.

pub mod api;
pub mod cfr;
pub mod exploit;
pub mod game;
pub mod games;
pub mod holdem;

#[cfg(target_arch = "wasm32")]
pub mod wasm;

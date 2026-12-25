//! Bilanx — Standalone pure-`std` Rust differential equivalence runner,
//! bounded delta-debugging shrinker, and property/fuzz oracle (Backend `#17`).
//!
//! Zero external crate dependencies (`Cargo.lock` == 1 package) and zero `unsafe`.

#![forbid(unsafe_code)]

pub mod adapters;
pub mod cli;
pub mod compare;
pub mod corpus;
pub mod dual_runner;
pub mod git_exec;
pub mod mcp;
pub mod mutator;
pub mod path_guard;
pub mod ready;
pub mod receipt;
pub mod shrinker;
pub mod velum;

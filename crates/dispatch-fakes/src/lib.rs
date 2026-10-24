//! Test doubles for the works' edges. The `dispatch-fakes` binary plays `rad`,
//! `claude` and `codex` according to the name it is run as; the library holds
//! the forge they read and lets tests build that forge.
//!
//! The doubles panic when their own files cannot be read or written, and
//! their public functions say so only here.
#![allow(
    clippy::missing_panics_doc,
    clippy::missing_errors_doc,
    clippy::must_use_candidate
)]

pub mod forge;
pub mod harness;
pub mod rad;
pub mod tools;

/// Names the directory of the fake forge.
pub const FORGE: &str = "DISPATCH_FAKE_FORGE";
/// Names the directory where fakes read plans and write journals.
pub const STATE: &str = "DISPATCH_FAKE_STATE";

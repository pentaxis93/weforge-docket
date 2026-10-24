//! The loop's ledger: its records as versioned files in a checkout of the
//! ledger repository.

pub mod git;
pub mod index;
pub mod readme;
pub mod records;
pub mod store;

pub use store::Ledger;

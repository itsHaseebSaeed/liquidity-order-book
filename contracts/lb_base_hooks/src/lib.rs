//! # Liquidity Book Base Hooks Contract
//!
//! Base contract for LBPair hooks: it accepts every call of its pair and does nothing.
//!
//! To write your own hooks, copy this crate and fill in the functions of the `execute` module. By
//! the time they run, `contract::execute` has checked that the caller is the linked pair.
//!
//! An error in a hook reverts the action of the user too. Hooks that can fail can stop deposits,
//! swaps and withdrawals.

pub mod contract;
pub mod execute;
pub mod query;
pub mod state;

// Use this crate's custom Error type
pub use liquidity_book::interfaces::lb_hooks::LbHooksError as Error;

/// Alias for Result<T, LbHooksError>
pub type Result<T, E = Error> = core::result::Result<T, E>;

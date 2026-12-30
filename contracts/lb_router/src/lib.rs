//! # Liquidity Book Router
//!
//! Main contract to interact with to swap and manage liquidity.
//!
//! The router never owns anything between two transactions. It takes what the user pays, passes it
//! on to the pairs, and checks at the end that the user got what they asked for.

mod contract;
mod execute;
mod query;
mod state;

pub use contract::{execute, instantiate, query, reply};

// Use this crate's custom Error type
pub use liquidity_book::interfaces::lb_router::LbRouterError as Error;

/// Alias for Result<T, LbRouterError>
pub type Result<T, E = Error> = core::result::Result<T, E>;

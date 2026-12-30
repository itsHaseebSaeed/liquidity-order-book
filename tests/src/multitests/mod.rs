//! The integration tests that came with this project, now running its own contracts.
//!
//! `interfaces` has the functions that they call. Tests of things that are not in this repository
//! (staking, rewards, native coins, a separate contract for the LP token) are gone.

mod interfaces;
mod test_helper;

mod lb_factory;
mod lb_pair_fees;
mod lb_pair_initial_state;
mod lb_pair_liquidity;
mod lb_pair_queries;
mod lb_pair_swap;
mod lb_pair_trivial;
mod lb_token;

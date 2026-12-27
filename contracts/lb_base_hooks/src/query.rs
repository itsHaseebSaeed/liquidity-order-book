use crate::{state::LB_PAIR, Result};
use cosmwasm_std::{Deps, Env};
use liquidity_book::interfaces::lb_hooks::*;

/// Returns the LBPair contract.
pub fn get_lb_pair(deps: Deps) -> Result<GetLbPairResponse> {
    Ok(GetLbPairResponse {
        lb_pair: LB_PAIR.load(deps.storage)?.0,
    })
}

/// Checks if the pair uses these hooks at the moment.
pub fn is_linked(deps: Deps, env: Env) -> Result<IsLinkedResponse> {
    let is_linked = LB_PAIR
        .load(deps.storage)?
        .get_lb_hooks_parameters(deps.querier)?
        .is_some_and(|hooks| hooks.address == env.contract.address);

    Ok(IsLinkedResponse { is_linked })
}

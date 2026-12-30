use crate::{state::FACTORY_V2_2, Result};
use cosmwasm_std::{ContractInfo, Deps, Uint128, Uint256};
use liquidity_book::interfaces::{
    lb_pair::{self, ILbPair, IdFromPriceResponse, PriceFromIdResponse},
    lb_router::*,
};

/// Get the factory address.
pub fn get_factory(deps: Deps) -> Result<GetFactoryResponse> {
    Ok(GetFactoryResponse {
        factory: FACTORY_V2_2.load(deps.storage)?.0.address,
    })
}

/// Returns the approximate id corresponding to the inputted price.
///
/// Warning, the returned id may be inaccurate close to the start price of a bin.
pub fn get_id_from_price(
    deps: Deps,
    lb_pair: ContractInfo,
    price: Uint256,
) -> Result<GetIdFromPriceResponse> {
    let IdFromPriceResponse { id } = deps.querier.query_wasm_smart(
        lb_pair.code_hash,
        lb_pair.address,
        &lb_pair::QueryMsg::GetIdFromPrice { price },
    )?;

    Ok(GetIdFromPriceResponse { id })
}

/// Returns the price corresponding to the inputted id.
pub fn get_price_from_id(
    deps: Deps,
    lb_pair: ContractInfo,
    id: u32,
) -> Result<GetPriceFromIdResponse> {
    let PriceFromIdResponse { price } = deps.querier.query_wasm_smart(
        lb_pair.code_hash,
        lb_pair.address,
        &lb_pair::QueryMsg::GetPriceFromId { id },
    )?;

    Ok(GetPriceFromIdResponse { price })
}

/// Simulate a swap in.
pub fn get_swap_in(
    deps: Deps,
    lb_pair: ContractInfo,
    amount_out: Uint128,
    swap_for_y: bool,
) -> Result<GetSwapInResponse> {
    let quote = ILbPair(lb_pair).get_swap_in(deps.querier, amount_out, swap_for_y)?;

    Ok(GetSwapInResponse {
        amount_in: quote.amount_in,
        amount_out_left: quote.amount_out_left,
        fee: quote.fee,
    })
}

/// Simulate a swap out.
pub fn get_swap_out(
    deps: Deps,
    lb_pair: ContractInfo,
    amount_in: Uint128,
    swap_for_y: bool,
) -> Result<GetSwapOutResponse> {
    let quote = ILbPair(lb_pair).get_swap_out(deps.querier, amount_in, swap_for_y)?;

    Ok(GetSwapOutResponse {
        amount_in_left: quote.amount_in_left,
        amount_out: quote.amount_out,
        fee: quote.fee,
    })
}

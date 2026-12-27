use super::lb_router::Version;
use crate::core::{RawContract, TokenType};
use cosmwasm_schema::{cw_serde, QueryResponses};
use cosmwasm_std::{ContractInfo, Uint128};

#[derive(thiserror::Error, Debug)]
pub enum LbQuoterError {
    #[error("A route needs at least two tokens!")]
    InvalidLength,
    #[error("No pair can swap this amount of {token_in} for {token_out}!")]
    NoRoute { token_in: String, token_out: String },

    #[error(transparent)]
    CwErr(#[from] cosmwasm_std::StdError),
}

/// The best way to swap along a route. `route`, `bin_steps` and `versions` are what the router needs
/// as its `Path`.
#[cw_serde]
#[derive(Default)]
pub struct Quote {
    pub route: Vec<TokenType>,
    /// The pair of each swap.
    pub pairs: Vec<ContractInfo>,
    pub bin_steps: Vec<u16>,
    pub versions: Vec<Version>,
    /// The amount of each token on the route, from what goes in to what comes out.
    pub amounts: Vec<Uint128>,
    /// The same, if every swap happened at the current price of its pair.
    pub virtual_amounts_without_slippage: Vec<Uint128>,
    /// The fee of each swap, as a part of the amount that goes in: 1e18 is 100%.
    pub fees: Vec<Uint128>,
}

#[cw_serde]
pub struct InstantiateMsg {
    pub factory_v2_2: RawContract,
    pub router_v2_2: RawContract,
}

#[cw_serde]
#[derive(QueryResponses)]
pub enum QueryMsg {
    #[returns(FactoryV2_2Response)]
    GetFactoryV2_2 {},
    #[returns(RouterV2_2Response)]
    GetRouterV2_2 {},
    #[returns(Quote)]
    FindBestPathFromAmountIn {
        route: Vec<TokenType>,
        amount_in: Uint128,
    },
    #[returns(Quote)]
    FindBestPathFromAmountOut {
        route: Vec<TokenType>,
        amount_out: Uint128,
    },
}

#[cw_serde]
pub struct FactoryV2_2Response {
    pub factory_v2_2: ContractInfo,
}

#[cw_serde]
pub struct RouterV2_2Response {
    pub router_v2_2: ContractInfo,
}

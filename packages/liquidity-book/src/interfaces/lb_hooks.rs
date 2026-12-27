use crate::{libraries::hooks::HooksParameters, Bytes32};
use cosmwasm_schema::{cw_serde, QueryResponses};
use cosmwasm_std::{Addr, Binary, ContractInfo, QuerierWrapper, StdError, StdResult, Uint256};
use std::ops::Deref;

#[derive(thiserror::Error, Debug)]
pub enum LbHooksError {
    #[error("Only the linked LB pair can call the hooks! caller: {0}")]
    InvalidCaller(Addr),
    #[error(transparent)]
    CwErr(#[from] StdError),
}

#[cw_serde]
pub struct InstantiateMsg {
    /// The only pair that these hooks work for.
    pub lb_pair: ContractInfo,
}

#[cw_serde]
pub enum ExecuteMsg {
    OnHooksSet {
        hooks_parameters: HooksParameters,
        on_hooks_set_data: Option<Binary>,
    },
    BeforeSwap {
        sender: String,
        to: String,
        swap_for_y: bool,
        amounts_in: Bytes32,
    },
    AfterSwap {
        sender: String,
        to: String,
        swap_for_y: bool,
        amounts_out: Bytes32,
    },
    BeforeMint {
        sender: String,
        to: String,
        liquidity_configs: Vec<Bytes32>,
        amounts_received: Bytes32,
    },
    AfterMint {
        sender: String,
        to: String,
        liquidity_configs: Vec<Bytes32>,
        amounts_in: Bytes32,
    },
    BeforeBurn {
        sender: String,
        from: String,
        to: String,
        ids: Vec<u32>,
        amounts_to_burn: Vec<Uint256>,
    },
    AfterBurn {
        sender: String,
        from: String,
        to: String,
        ids: Vec<u32>,
        amounts_to_burn: Vec<Uint256>,
    },
    BeforeBatchTransferFrom {
        sender: String,
        from: String,
        to: String,
        ids: Vec<u32>,
        amounts: Vec<Uint256>,
    },
    AfterBatchTransferFrom {
        sender: String,
        from: String,
        to: String,
        ids: Vec<u32>,
        amounts: Vec<Uint256>,
    },
}

#[cw_serde]
#[derive(QueryResponses)]
pub enum QueryMsg {
    /// The pair that these hooks work for.
    #[returns(GetLbPairResponse)]
    GetLbPair {},
    /// Whether that pair uses these hooks at the moment.
    #[returns(IsLinkedResponse)]
    IsLinked {},
}

#[cw_serde]
pub struct GetLbPairResponse {
    pub lb_pair: ContractInfo,
}

#[cw_serde]
pub struct IsLinkedResponse {
    pub is_linked: bool,
}

/// A thin wrapper around `ContractInfo` that provides additional
/// methods to interact with an LB Hooks contract.
#[cw_serde]
pub struct ILbHooks(pub ContractInfo);

impl Deref for ILbHooks {
    type Target = ContractInfo;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ILbHooks {
    pub fn get_lb_pair(&self, querier: QuerierWrapper) -> StdResult<ContractInfo> {
        querier
            .query_wasm_smart::<GetLbPairResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetLbPair {},
            )
            .map(|response| response.lb_pair)
    }
}

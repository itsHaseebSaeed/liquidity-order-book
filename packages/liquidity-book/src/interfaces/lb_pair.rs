use super::lb_factory::StaticFeeParameters;
use crate::core::TokenType;
use crate::libraries::{hooks::HooksParameters, Bytes32, LiquidityConfigurations};
use base64::prelude::{Engine as _, BASE64_STANDARD};
use cosmwasm_schema::{cw_serde, QueryResponses};
use cosmwasm_std::{
    to_binary, Addr, Binary, ContractInfo, Event, QuerierWrapper, StdResult, Uint128, Uint256,
    WasmMsg,
};
use std::fmt::{Debug, Display};
use std::ops::Deref;

use crate::libraries::{
    bin_helper::BinError,
    fee_helper::FeeError,
    math::{
        liquidity_configurations::LiquidityConfigurationsError,
        packed_u128_math::PackedUint128MathError, u128x128_math::U128x128MathError,
        u256x256_math::U256x256MathError,
    },
    oracle_helper::OracleError,
    pair_parameter_helper::PairParametersError,
};
use std::str::Utf8Error;
use std::string::FromUtf8Error;

#[derive(thiserror::Error, Debug)]
pub enum LbPairError {
    #[error("Empty liquidity configurations!")]
    EmptyMarketConfigs,
    #[error("Insufficient amount in!")]
    InsufficientAmountIn,
    #[error("Insufficient amount out!")]
    InsufficientAmountOut,
    #[error("Invalid input!")]
    InvalidInput,
    #[error("Invalid static fee parameters!")]
    InvalidStaticFeeParameters,
    #[error("Only the Factory can do that!")]
    OnlyFactory,
    #[error("Only the Protocol Fee Recipient can do that!")]
    OnlyProtocolFeeRecipient,
    #[error("Not enough liquidity!")]
    OutOfLiquidity,
    #[error("Only SNIP-20 tokens are supported!")]
    TokenNotSupported,
    #[error("Zero amount for bin {id}!")]
    ZeroAmount { id: u32 },
    #[error(
        "Zero amounts out for bin {id}! amount to burn: {amount_to_burn} total supply: {total_supply}"
    )]
    ZeroAmountsOut {
        id: u32,
        amount_to_burn: Uint256,
        total_supply: Uint256,
    },
    #[error("Zero Shares for bin {id}!")]
    ZeroShares { id: u32 },
    #[error("Max total fee exceeded!")]
    MaxTotalFeeExceeded,
    #[error("Invalid hooks!")]
    InvalidHooks,

    // --- not in joe-v2 ---
    //
    #[error("{0}!")]
    Generic(String),
    #[error("Transaction is blocked by contract status!")]
    TransactionBlock,
    #[error("Unknown reply id: {id}!")]
    UnknownReplyId { id: u64 },
    #[error("Only the owner of the Factory can do that!")]
    OnlyFactoryOwner,
    #[error("The LB pair cannot be the recipient!")]
    InvalidRecipient,
    #[error("The LB pair is in the middle of something!")]
    Locked,
    #[error("Only the pair itself can do that!")]
    OnlySelf,
    #[error("Native coins are not accepted!")]
    NativeCoins,
    #[error("The block has no random number!")]
    MissingRandomness,

    // Error Wrappings from Dependencies
    #[error(transparent)]
    StdError(#[from] cosmwasm_std::StdError),
    #[error(transparent)]
    ConversionOverflowError(#[from] cosmwasm_std::ConversionOverflowError),

    #[error(transparent)]
    LbTokenError(#[from] super::lb_token::LbTokenError),
    #[error(transparent)]
    LbErr(#[from] crate::libraries::Error),
    #[error(transparent)]
    BinErr(#[from] BinError),
    #[error(transparent)]
    FeeErr(#[from] FeeError),
    #[error(transparent)]
    OracleErr(#[from] OracleError),
    #[error(transparent)]
    ParamsErr(#[from] PairParametersError),
    #[error(transparent)]
    LiquidityConfigErr(#[from] LiquidityConfigurationsError),
    #[error(transparent)]
    U128Err(#[from] U128x128MathError),
    #[error(transparent)]
    U256Err(#[from] U256x256MathError),
    #[error(transparent)]
    PackedUint128MathError(#[from] PackedUint128MathError),

    #[error(transparent)]
    FromUtf8Error(#[from] FromUtf8Error),
    #[error(transparent)]
    Utf8Error(#[from] Utf8Error),
}

#[cw_serde]
pub struct LbPair {
    pub token_x: TokenType,
    pub token_y: TokenType,
    pub bin_step: u16,
    pub contract: ContractInfo,
}

/// Everybody can read what happens to the bins, as they can with the queries of the pair. The
/// addresses of users are encrypted: only the sender of the transaction can read them.
///
/// All `Bytes32` values are represented as Base64 strings.
pub trait LbPairEventExt {
    fn deposited_to_bins(sender: &Addr, to: &Addr, ids: &[u32], amounts: &[Bytes32]) -> Event {
        let amounts: Vec<String> = amounts
            .iter()
            .map(|amount| BASE64_STANDARD.encode(amount))
            .collect();

        Event::new("deposited_to_bins")
            .add_attribute("sender", sender)
            .add_attribute("to", to)
            .add_attribute_plaintext("ids", serde_json_wasm::to_string(&ids).unwrap())
            .add_attribute_plaintext("amounts", serde_json_wasm::to_string(&amounts).unwrap())
    }

    fn withdrawn_from_bins(sender: &Addr, to: &Addr, ids: &[u32], amounts: &[Bytes32]) -> Event {
        let amounts: Vec<String> = amounts
            .iter()
            .map(|amount| BASE64_STANDARD.encode(amount))
            .collect();

        Event::new("withdrawn_from_bins")
            .add_attribute("sender", sender)
            .add_attribute("to", to)
            .add_attribute_plaintext("ids", serde_json_wasm::to_string(&ids).unwrap())
            .add_attribute_plaintext("amounts", serde_json_wasm::to_string(&amounts).unwrap())
    }

    fn composition_fees(
        sender: &Addr,
        id: u32,
        total_fees: &Bytes32,
        protocol_fees: &Bytes32,
    ) -> Event {
        Event::new("composition_fees")
            .add_attribute("sender", sender)
            .add_attribute_plaintext("id", id.to_string())
            .add_attribute_plaintext("total_fees", BASE64_STANDARD.encode(total_fees))
            .add_attribute_plaintext("protocol_fees", BASE64_STANDARD.encode(protocol_fees))
    }

    fn collected_protocol_fees(fee_recipient: &Addr, protocol_fees: &Bytes32) -> Event {
        Event::new("collected_protocol_fees")
            .add_attribute_plaintext("fee_recipient", fee_recipient)
            .add_attribute_plaintext("protocol_fees", BASE64_STANDARD.encode(protocol_fees))
    }

    fn swap(
        sender: &Addr,
        to: &Addr,
        id: u32,
        amounts_in: Bytes32,
        amounts_out: Bytes32,
        volatility_accumulator: u32,
        total_fees: Bytes32,
        protocol_fees: Bytes32,
    ) -> Event {
        Event::new("swap")
            .add_attribute("sender", sender)
            .add_attribute("to", to)
            .add_attribute_plaintext("id", id.to_string())
            .add_attribute_plaintext("amounts_in", BASE64_STANDARD.encode(amounts_in))
            .add_attribute_plaintext("amounts_out", BASE64_STANDARD.encode(amounts_out))
            .add_attribute_plaintext("volatility_accumulator", volatility_accumulator.to_string())
            .add_attribute_plaintext("total_fees", BASE64_STANDARD.encode(total_fees))
            .add_attribute_plaintext("protocol_fees", BASE64_STANDARD.encode(protocol_fees))
    }

    fn static_fee_parameters_set(
        sender: &Addr,
        base_factor: u16,
        filter_period: u16,
        decay_period: u16,
        reduction_factor: u16,
        variable_fee_control: u32,
        protocol_share: u16,
        max_volatility_accumulator: u32,
    ) -> Event {
        Event::new("static_fee_parameters_set")
            .add_attribute_plaintext("sender", sender)
            .add_attribute_plaintext("base_factor", base_factor.to_string())
            .add_attribute_plaintext("filter_period", filter_period.to_string())
            .add_attribute_plaintext("decay_period", decay_period.to_string())
            .add_attribute_plaintext("reduction_factor", reduction_factor.to_string())
            .add_attribute_plaintext("variable_fee_control", variable_fee_control.to_string())
            .add_attribute_plaintext("protocol_share", protocol_share.to_string())
            .add_attribute_plaintext(
                "max_volatility_accumulator",
                max_volatility_accumulator.to_string(),
            )
    }

    fn hooks_parameters_set(sender: &Addr, hooks_parameters: &Option<HooksParameters>) -> Event {
        Event::new("hooks_parameters_set")
            .add_attribute_plaintext("sender", sender)
            .add_attribute_plaintext(
                "hooks_parameters",
                serde_json_wasm::to_string(&hooks_parameters).unwrap(),
            )
    }

    fn oracle_length_increased(sender: &Addr, oracle_length: u16) -> Event {
        Event::new("oracle_length_increased")
            .add_attribute("sender", sender)
            .add_attribute_plaintext("oracle_length", oracle_length.to_string())
    }

    fn forced_decay(sender: &Addr, id_reference: u32, volatility_reference: u32) -> Event {
        Event::new("forced_decay")
            .add_attribute_plaintext("sender", sender)
            .add_attribute_plaintext("id_reference", id_reference.to_string())
            .add_attribute_plaintext("volatility_reference", volatility_reference.to_string())
    }

    fn code_hash_updated(token: &ContractInfo) -> Event {
        Event::new("code_hash_updated")
            .add_attribute_plaintext("token", &token.address)
            .add_attribute_plaintext("code_hash", &token.code_hash)
    }
}

impl LbPairEventExt for Event {}

#[cw_serde]
pub struct InstantiateMsg {
    pub factory: ContractInfo,
    pub token_x: TokenType,
    pub token_y: TokenType,
    pub bin_step: u16,
    pub pair_parameters: StaticFeeParameters,
    pub active_id: u32,
}

#[cw_serde]
pub enum ExecuteMsg {
    Swap {
        swap_for_y: bool,
        to: String,
    },
    Mint {
        to: String,
        liquidity_configs: Vec<LiquidityConfigurations>,
        refund_to: String,
    },
    Burn {
        from: String,
        to: String,
        ids: Vec<u32>,
        amounts_to_burn: Vec<Uint256>,
    },
    CollectProtocolFees {},
    IncreaseOracleLength {
        new_length: u16,
    },
    SetStaticFeeParameters {
        base_factor: u16,
        filter_period: u16,
        decay_period: u16,
        reduction_factor: u16,
        variable_fee_control: u32,
        protocol_share: u16,
        max_volatility_accumulator: u32,
    },
    SetHooksParameters {
        hooks_parameters: Option<HooksParameters>,
        on_hooks_set_data: Option<Binary>,
    },
    ForceDecay {},
    /// Replaces the code hashes of the tokens and of the factory. Their addresses never change.
    UpdateCodeHashes {
        token_x_code_hash: String,
        token_y_code_hash: String,
        factory_code_hash: String,
    },

    // lb-token
    BatchTransferFrom {
        from: String,
        to: String,
        ids: Vec<u32>,
        amounts: Vec<Uint256>,
    },
    ApproveForAll {
        spender: String,
        approved: bool,
    },
    CreateViewingKey {
        entropy: String,
        padding: Option<String>,
    },
    SetViewingKey {
        key: String,
        padding: Option<String>,
    },
    RevokePermit {
        permit_name: String,
        padding: Option<String>,
    },

    // not in joe-v2
    SetContractStatus {
        contract_status: ContractStatus,
    },
    /// Only the pair sends this, to itself: two payments are done, and the pair is open again.
    FinishPayout {},
}

/// What users can do at the moment. The owner of the factory decides.
///
/// Changes to the configuration, viewing keys and permits are always possible.
#[cw_serde]
pub enum ContractStatus {
    /// Everything is possible.
    Active,
    /// Nothing moves: no swaps, deposits, withdrawals, transfers or fee collection.
    FreezeAll,
    /// Liquidity providers can withdraw and protocol fees can be collected, and that is all.
    LpWithdrawOnly,
}

impl Display for ContractStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Debug::fmt(self, f)
    }
}

#[cw_serde]
pub struct MintResponse {
    pub amounts_received: Bytes32,
    pub amounts_left: Bytes32,
    pub liquidity_minted: Vec<Uint256>,
}

#[cw_serde]
pub struct BurnResponse {
    pub amounts: Vec<Bytes32>,
}

#[cw_serde]
#[derive(QueryResponses)]
pub enum QueryMsg {
    #[returns(FactoryResponse)]
    GetFactory {},
    #[returns(TokenXResponse)]
    GetTokenX {},
    #[returns(TokenYResponse)]
    GetTokenY {},
    #[returns(BinStepResponse)]
    GetBinStep {},
    #[returns(ReservesResponse)]
    GetReserves {},
    #[returns(ActiveIdResponse)]
    GetActiveId {},
    #[returns(BinResponse)]
    GetBin { id: u32 },
    #[returns(NextNonEmptyBinResponse)]
    GetNextNonEmptyBin { swap_for_y: bool, id: u32 },
    #[returns(ProtocolFeesResponse)]
    GetProtocolFees {},
    #[returns(StaticFeeParametersResponse)]
    GetStaticFeeParameters {},
    #[returns(LbHooksParametersResponse)]
    GetLbHooksParameters {},
    #[returns(VariableFeeParametersResponse)]
    GetVariableFeeParameters {},
    #[returns(OracleParametersResponse)]
    GetOracleParameters {},
    #[returns(OracleSampleAtResponse)]
    GetOracleSampleAt { lookup_timestamp: u64 },
    #[returns(PriceFromIdResponse)]
    GetPriceFromId { id: u32 },
    #[returns(IdFromPriceResponse)]
    GetIdFromPrice { price: Uint256 },
    #[returns(SwapInResponse)]
    GetSwapIn {
        amount_out: Uint128,
        swap_for_y: bool,
    },
    #[returns(SwapOutResponse)]
    GetSwapOut {
        amount_in: Uint128,
        swap_for_y: bool,
    },

    // lb-token
    #[returns(String)]
    Name {},
    #[returns(String)]
    Symbol {},
    #[returns(Uint256)]
    TotalSupply { id: u32 },
    #[returns(Uint256)]
    BalanceOf {
        account: String,
        key: String,
        id: u32,
    },
    #[returns(Vec<Uint256>)]
    BalanceOfBatch {
        account: String,
        key: String,
        ids: Vec<u32>,
    },
    /// All bins in which the account has liquidity.
    #[returns(super::lb_token::UserBalancesResponse)]
    UserBalances {
        account: String,
        key: String,
        page: Option<u32>,
        page_size: Option<u32>,
    },
    /// The viewing key is the one of the owner.
    #[returns(bool)]
    IsApprovedForAll {
        owner: String,
        key: String,
        spender: String,
    },
    /// The answer has the type of the query with the same name.
    #[returns(cosmwasm_std::Binary)]
    WithPermit {
        permit: super::lb_token::Permit,
        query: super::lb_token::QueryWithPermit,
    },

    // not in joe-v2
    #[returns(ContractStatusResponse)]
    GetContractStatus {},
    #[returns(BinsResponse)]
    GetBins { ids: Vec<u32> },
    /// Lists the bins that have liquidity, from low to high ids.
    #[returns(AllBinsResponse)]
    GetAllBins {
        /// Only bins above this one. Use the `last_id` of the previous answer to continue.
        id: Option<u32>,
        /// Skip this many pages, counted from 0.
        page: Option<u32>,
        page_size: Option<u32>,
    },
}

#[cw_serde]
pub struct FactoryResponse {
    pub factory: Addr,
}

#[cw_serde]
pub struct TokenXResponse {
    pub token_x: TokenType,
}

#[cw_serde]
pub struct TokenYResponse {
    pub token_y: TokenType,
}

#[cw_serde]
pub struct BinStepResponse {
    pub bin_step: u16,
}

#[cw_serde]
pub struct ReservesResponse {
    pub reserve_x: Uint128,
    pub reserve_y: Uint128,
}

#[cw_serde]
pub struct ActiveIdResponse {
    pub active_id: u32,
}

#[cw_serde]
pub struct BinResponse {
    pub bin_id: u32,
    pub bin_reserve_x: Uint128,
    pub bin_reserve_y: Uint128,
}

#[cw_serde]
pub struct NextNonEmptyBinResponse {
    pub next_id: u32,
}

#[cw_serde]
pub struct ProtocolFeesResponse {
    pub protocol_fee_x: Uint128,
    pub protocol_fee_y: Uint128,
}

#[cw_serde]
pub struct StaticFeeParametersResponse {
    pub base_factor: u16,
    pub filter_period: u16,
    pub decay_period: u16,
    pub reduction_factor: u16,
    pub variable_fee_control: u32,
    pub protocol_share: u16,
    pub max_volatility_accumulator: u32,
}

#[cw_serde]
pub struct LbHooksParametersResponse {
    pub hooks_parameters: Option<HooksParameters>,
}

#[cw_serde]
pub struct VariableFeeParametersResponse {
    pub volatility_accumulator: u32,
    pub volatility_reference: u32,
    pub id_reference: u32,
    pub time_of_last_update: u64,
}

#[cw_serde]
#[derive(Default)]
pub struct OracleParametersResponse {
    pub sample_lifetime: u8,
    pub size: u16,
    pub active_size: u16,
    pub last_updated: u64,
    pub first_timestamp: u64,
}

#[cw_serde]
pub struct OracleSampleResponse {
    pub cumulative_id: u64,
    pub cumulative_volatility: u64,
    pub cumulative_bin_crossed: u64,
}

#[cw_serde]
pub struct OracleSampleAtResponse {
    pub sample: OracleSampleResponse,
}

#[cw_serde]
pub struct PriceFromIdResponse {
    pub price: Uint256,
}

#[cw_serde]
pub struct IdFromPriceResponse {
    pub id: u32,
}

#[cw_serde]
pub struct SwapInResponse {
    pub amount_in: Uint128,
    pub amount_out_left: Uint128,
    pub fee: Uint128,
}

#[cw_serde]
pub struct SwapOutResponse {
    pub amount_in_left: Uint128,
    pub amount_out: Uint128,
    pub fee: Uint128,
}

#[cw_serde]
pub struct ContractStatusResponse {
    pub contract_status: ContractStatus,
}

#[cw_serde]
pub struct BinsResponse(pub Vec<BinResponse>);

#[cw_serde]
pub struct AllBinsResponse {
    pub reserves: Vec<BinResponse>,
    /// The last bin of this answer, or 0 if there are no more bins after it.
    pub last_id: u32,
    pub current_block_height: u64,
}

/// A thin wrapper around `ContractInfo` that provides additional
/// methods to interact with an LB Pair contract.
#[cw_serde]
pub struct ILbPair(pub ContractInfo);

impl Deref for ILbPair {
    type Target = ContractInfo;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ILbPair {
    pub fn get_token_x(&self, querier: QuerierWrapper) -> StdResult<TokenType> {
        querier
            .query_wasm_smart::<TokenXResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetTokenX {},
            )
            .map(|response| response.token_x)
    }
    pub fn get_token_y(&self, querier: QuerierWrapper) -> StdResult<TokenType> {
        querier
            .query_wasm_smart::<TokenYResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetTokenY {},
            )
            .map(|response| response.token_y)
    }
    pub fn get_active_id(&self, querier: QuerierWrapper) -> StdResult<u32> {
        querier
            .query_wasm_smart::<ActiveIdResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetActiveId {},
            )
            .map(|response| response.active_id)
    }
    pub fn get_lb_hooks_parameters(
        &self,
        querier: QuerierWrapper,
    ) -> StdResult<Option<HooksParameters>> {
        querier
            .query_wasm_smart::<LbHooksParametersResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetLbHooksParameters {},
            )
            .map(|response| response.hooks_parameters)
    }

    pub fn get_swap_in(
        &self,
        querier: QuerierWrapper,
        amount_out: Uint128,
        swap_for_y: bool,
    ) -> StdResult<SwapInResponse> {
        querier.query_wasm_smart(
            self.0.code_hash.clone(),
            self.0.address.clone(),
            &QueryMsg::GetSwapIn {
                amount_out,
                swap_for_y,
            },
        )
    }

    pub fn get_swap_out(
        &self,
        querier: QuerierWrapper,
        amount_in: Uint128,
        swap_for_y: bool,
    ) -> StdResult<SwapOutResponse> {
        querier.query_wasm_smart(
            self.0.code_hash.clone(),
            self.0.address.clone(),
            &QueryMsg::GetSwapOut {
                amount_in,
                swap_for_y,
            },
        )
    }

    pub fn get_contract_status(&self, querier: QuerierWrapper) -> StdResult<ContractStatus> {
        querier
            .query_wasm_smart::<ContractStatusResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetContractStatus {},
            )
            .map(|response| response.contract_status)
    }

    /// The message that makes this call to the pair.
    pub fn execute(&self, msg: &ExecuteMsg) -> StdResult<WasmMsg> {
        Ok(WasmMsg::Execute {
            contract_addr: self.address.to_string(),
            code_hash: self.code_hash.clone(),
            msg: to_binary(msg)?,
            funds: vec![],
        })
    }
}

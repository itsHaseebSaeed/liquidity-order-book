use super::lb_pair::LbPair;
use crate::core::{RawContract, TokenType};
use cosmwasm_schema::{cw_serde, QueryResponses};
use cosmwasm_std::{
    Addr, Binary, ContractInfo, QuerierWrapper, StdResult, Uint128, Uint256, Uint64,
};

#[derive(thiserror::Error, Debug)]
pub enum LbRouterError {
    #[error("Not factory owner!")]
    NotFactoryOwner,
    #[error("Bin id overflows: {id}!")]
    IdOverflows { id: i64 },
    #[error("Path lengths mismatch!")]
    LengthsMismatch,
    #[error("Wrong token order!")]
    WrongTokenOrder,
    #[error(
        "Id slippage caught! Active id desired: {active_id_desired}, Id slippage: {id_slippage}, Active id: {active_id}"
    )]
    IdSlippageCaught {
        active_id_desired: u32,
        id_slippage: u32,
        active_id: u32,
    },
    #[error(
        "Amount slippage caught! Amount x min: {amount_x_min}, Amount x: {amount_x}, Amount y min: {amount_y_min}, Amount y: {amount_y}"
    )]
    AmountSlippageCaught {
        amount_x_min: Uint128,
        amount_x: Uint128,
        amount_y_min: Uint128,
        amount_y: Uint128,
    },
    #[error("ID desired overflows! ID desired: {id_desired}, ID slippage: {id_slippage}")]
    IdDesiredOverflows { id_desired: u32, id_slippage: u32 },
    #[error("Deadline exceeded: {timestamp} > {deadline}!")]
    DeadlineExceeded { deadline: u64, timestamp: u64 },
    #[error("Insufficient amount out! Amount out min: {amount_out_min}, Amount out: {amount_out}")]
    InsufficientAmountOut {
        amount_out_min: Uint128,
        amount_out: Uint128,
    },
    #[error("Max amount in exceeded! Amount in max: {amount_in_max}, Amount in: {amount_in}")]
    MaxAmountInExceeded {
        amount_in_max: Uint128,
        amount_in: Uint128,
    },

    // --- not in joe-v2 ---
    //
    #[error("Not enough liquidity! Amount out left: {amount_out_left}")]
    OutOfLiquidity { amount_out_left: Uint128 },
    #[error("The payment must come from the first token of the path!")]
    WrongPayment,
    #[error("Received {received} tokens, but the swap needs {needed}!")]
    WrongPaymentAmount { received: Uint128, needed: Uint128 },
    #[error("Only swaps can be paid by sending tokens!")]
    NotASwap,
    #[error("The amount cannot be zero!")]
    ZeroAmount,
    #[error("Native coins are not accepted!")]
    NativeCoins,
    #[error("Only SNIP-20 tokens are supported!")]
    TokenNotSupported,
    #[error("The router is in the middle of something!")]
    Locked,
    #[error("The block has no random number!")]
    MissingRandomness,
    #[error("Unknown reply id: {id}!")]
    UnknownReplyId { id: u64 },
    #[error("Reply data is missing or invalid!")]
    InvalidReplyData,

    #[error(transparent)]
    StdError(#[from] cosmwasm_std::StdError),
    #[error(transparent)]
    PackedUint128MathError(
        #[from] crate::libraries::math::packed_u128_math::PackedUint128MathError,
    ),
    #[error(transparent)]
    LiquidityConfigurationsError(
        #[from] crate::libraries::math::liquidity_configurations::LiquidityConfigurationsError,
    ),
}

/// The version of a pair. There is only one at the moment, with the number that it has in joe-v2.
#[cw_serde]
pub enum Version {
    V2_2,
}

/// The liquidity parameters, such as:
/// - tokenX: The address of token X
/// - tokenY: The address of token Y
/// - binStep: The bin step of the pair
/// - amountX: The amount to send of token X
/// - amountY: The amount to send of token Y
/// - amountXMin: The min amount of token X added to liquidity
/// - amountYMin: The min amount of token Y added to liquidity
/// - activeIdDesired: The active id that user wants to add liquidity from
/// - idSlippage: The number of id that are allowed to slip
/// - deltaIds: The list of delta ids to add liquidity (`deltaId = activeId - desiredId`)
/// - distributionX: The distribution of tokenX with sum(distributionX) = 1e18 (100%) or 0 (0%)
/// - distributionY: The distribution of tokenY with sum(distributionY) = 1e18 (100%) or 0 (0%)
/// - to: The address of the recipient
/// - refundTo: The address of the recipient of the refunded tokens if too much tokens are sent
/// - deadline: The deadline of the transaction
#[cw_serde]
pub struct LiquidityParameters {
    pub token_x: TokenType,
    pub token_y: TokenType,
    pub bin_step: u16,
    pub amount_x: Uint128,
    pub amount_y: Uint128,
    pub amount_x_min: Uint128,
    pub amount_y_min: Uint128,
    pub active_id_desired: u32,
    pub id_slippage: u32,
    pub delta_ids: Vec<i64>,
    pub distribution_x: Vec<Uint64>,
    pub distribution_y: Vec<Uint64>,
    pub to: String,
    pub refund_to: String,
    pub deadline: Uint64,
}

/// The path parameters, such as:
/// - pairBinSteps: The list of bin steps of the pairs to go through
/// - versions: The list of versions of the pairs to go through
/// - tokenPath: The list of tokens in the path to go through
#[cw_serde]
pub struct Path {
    pub pair_bin_steps: Vec<u16>,
    pub versions: Vec<Version>,
    pub token_path: Vec<TokenType>,
}

#[cw_serde]
pub struct InstantiateMsg {
    pub factory: ContractInfo,
}

#[cw_serde]
pub enum ExecuteMsg {
    /// Works for open presets only: to the factory, the router is an ordinary user.
    CreateLbPair {
        token_x: TokenType,
        token_y: TokenType,
        active_id: u32,
        bin_step: u16,
    },
    /// The router takes the tokens from the sender, who must have given it an allowance.
    AddLiquidity {
        liquidity_parameters: LiquidityParameters,
    },
    /// The sender must have approved the router as a spender on the pair (`ApproveForAll`).
    RemoveLiquidity {
        token_x: ContractInfo,
        token_y: ContractInfo,
        bin_step: u16,
        amount_x_min: Uint128,
        amount_y_min: Uint128,
        ids: Vec<u32>,
        amounts: Vec<Uint256>,
        to: String,
        deadline: Uint64,
    },
    /// There are two ways to pay for a swap:
    /// - send this message to the router, which then takes the tokens with an allowance
    /// - send the tokens to the router with this message inside (SNIP-20 `Send`)
    SwapExactTokensForTokens {
        amount_in: Uint128,
        amount_out_min: Uint128,
        path: Path,
        to: String,
        deadline: Uint64,
    },
    /// Can be paid like `SwapExactTokensForTokens`. Tokens that were sent but are not needed go
    /// back to the owner.
    SwapTokensForExactTokens {
        amount_out: Uint128,
        amount_in_max: Uint128,
        path: Path,
        to: String,
        deadline: Uint64,
    },
    /// Rescues tokens that somebody sent to the router by mistake. Only for the factory owner.
    /// The highest possible amount means everything, and works for tokens that are registered.
    Sweep {
        token: TokenType,
        to: String,
        amount: Uint128,
    },
    /// Rescues liquidity that somebody sent to the router by mistake. Only for the factory owner.
    SweepLbToken {
        /// The pair that the liquidity belongs to.
        token: ContractInfo,
        to: String,
        ids: Vec<u32>,
        amounts: Vec<Uint256>,
    },

    // not in joe-v2
    /// Lets a token tell the router about payments. Anybody can do this, once for each token.
    Register {
        address: String,
        code_hash: String,
    },
    RegisterBatch {
        tokens: Vec<RawContract>,
    },
    /// SNIP-20 receiver interface. Only token contracts send this message.
    Receive {
        sender: Addr,
        from: Addr,
        amount: Uint128,
        memo: Option<String>,
        msg: Binary,
    },
}

#[cw_serde]
pub struct CreateLbPairResponse {
    pub lb_pair: LbPair,
}

#[cw_serde]
pub struct AddLiquidityResponse {
    pub amount_x_added: Uint128,
    pub amount_y_added: Uint128,
    pub amount_x_left: Uint128,
    pub amount_y_left: Uint128,
    pub deposit_ids: Vec<u32>,
    pub liquidity_minted: Vec<Uint256>,
}

#[cw_serde]
pub struct RemoveLiquidityResponse {
    pub amount_x: Uint128,
    pub amount_y: Uint128,
}

#[cw_serde]
pub struct SwapResponse {
    pub amount_in: Uint128,
    pub amount_out: Uint128,
}

#[cw_serde]
#[derive(QueryResponses)]
pub enum QueryMsg {
    #[returns(GetFactoryResponse)]
    GetFactory {},

    #[returns(GetIdFromPriceResponse)]
    GetIdFromPrice {
        lb_pair: ContractInfo,
        price: Uint256,
    },

    #[returns(GetPriceFromIdResponse)]
    GetPriceFromId { lb_pair: ContractInfo, id: u32 },

    #[returns(GetSwapInResponse)]
    GetSwapIn {
        lb_pair: ContractInfo,
        amount_out: Uint128,
        swap_for_y: bool,
    },

    #[returns(GetSwapOutResponse)]
    GetSwapOut {
        lb_pair: ContractInfo,
        amount_in: Uint128,
        swap_for_y: bool,
    },
}

#[cw_serde]
pub struct GetFactoryResponse {
    pub factory: Addr,
}

#[cw_serde]
pub struct GetIdFromPriceResponse {
    pub id: u32,
}

#[cw_serde]
pub struct GetPriceFromIdResponse {
    pub price: Uint256,
}

#[cw_serde]
pub struct GetSwapInResponse {
    pub amount_in: Uint128,
    pub amount_out_left: Uint128,
    pub fee: Uint128,
}

#[cw_serde]
pub struct GetSwapOutResponse {
    pub amount_in_left: Uint128,
    pub amount_out: Uint128,
    pub fee: Uint128,
}

/// A thin wrapper around `ContractInfo` that provides additional
/// methods to interact with an LB Router contract.
pub struct ILbRouter(pub ContractInfo);

impl std::ops::Deref for ILbRouter {
    type Target = ContractInfo;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ILbRouter {
    pub fn get_factory(&self, querier: QuerierWrapper) -> StdResult<GetFactoryResponse> {
        querier.query_wasm_smart::<GetFactoryResponse>(
            self.0.code_hash.clone(),
            self.0.address.clone(),
            &QueryMsg::GetFactory {},
        )
    }

    pub fn get_id_from_price(
        &self,
        querier: QuerierWrapper,
        lb_pair: ContractInfo,
        price: Uint256,
    ) -> StdResult<u32> {
        querier
            .query_wasm_smart::<GetIdFromPriceResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetIdFromPrice { lb_pair, price },
            )
            .map(|response| response.id)
    }

    /// remember that price is a 128x128 fixed point number represented by a Uint256
    pub fn get_price_from_id(
        &self,
        querier: QuerierWrapper,
        lb_pair: ContractInfo,
        id: u32,
    ) -> StdResult<Uint256> {
        querier
            .query_wasm_smart::<GetPriceFromIdResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetPriceFromId { lb_pair, id },
            )
            .map(|response| response.price)
    }

    pub fn get_swap_in(
        &self,
        querier: QuerierWrapper,
        lb_pair: ContractInfo,
        amount_out: Uint128,
        swap_for_y: bool,
    ) -> StdResult<GetSwapInResponse> {
        querier.query_wasm_smart::<GetSwapInResponse>(
            self.0.code_hash.clone(),
            self.0.address.clone(),
            &QueryMsg::GetSwapIn {
                lb_pair,
                amount_out,
                swap_for_y,
            },
        )
    }

    pub fn get_swap_out(
        &self,
        querier: QuerierWrapper,
        lb_pair: ContractInfo,
        amount_in: Uint128,
        swap_for_y: bool,
    ) -> StdResult<GetSwapOutResponse> {
        querier.query_wasm_smart::<GetSwapOutResponse>(
            self.0.code_hash.clone(),
            self.0.address.clone(),
            &QueryMsg::GetSwapOut {
                lb_pair,
                amount_in,
                swap_for_y,
            },
        )
    }
}

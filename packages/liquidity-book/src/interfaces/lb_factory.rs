use super::lb_pair::LbPair;
use crate::core::TokenType;
use crate::libraries::{
    bin_helper::BinError,
    fee_helper::FeeError,
    hooks::HooksParameters,
    math::{
        liquidity_configurations::LiquidityConfigurationsError, u128x128_math::U128x128MathError,
        u256x256_math::U256x256MathError,
    },
    oracle_helper::OracleError,
    pair_parameter_helper::PairParametersError,
};
use cosmwasm_schema::{cw_serde, QueryResponses};
use cosmwasm_std::{
    to_binary, Addr, Binary, ContractInfo, CosmosMsg, Event, QuerierWrapper, StdResult, WasmMsg,
};
use serde::{Deserialize, Serialize};

#[derive(thiserror::Error, Debug)]
pub enum LbFactoryError {
    #[error("Tokens are identical! Both addresses are {token}!")]
    IdenticalAddresses { token: String },

    #[error("Quote Asset {quote_asset} is not whitelisted!")]
    QuoteAssetNotWhitelisted { quote_asset: String },

    #[error("Quote Asset {quote_asset} is already whitelisted!")]
    QuoteAssetAlreadyWhitelisted { quote_asset: String },

    #[error("LbPair ({token_x}, {token_y}, bin_step: {bin_step}) already exists!")]
    LbPairAlreadyExists {
        token_x: String,
        token_y: String,
        bin_step: u16,
    },

    #[error("LbPair ({token_x}, {token_y}, bin_step: {bin_step}) does not exist!")]
    LbPairDoesNotExist {
        token_x: String,
        token_y: String,
        bin_step: u16,
    },

    #[error("LbPair ({token_x}, {token_y}, bin_step: {bin_step}) not created!")]
    LbPairNotCreated {
        token_x: String,
        token_y: String,
        bin_step: u16,
    },

    #[error("Bin step {bin_step} is too low!")]
    BinStepTooLow { bin_step: u16 },

    #[error("Preset {bin_step} is locked for users! {user} is not the owner!")]
    PresetIsLockedForUsers { user: Addr, bin_step: u16 },

    #[error("LbPair.ignored is already in the same state!")]
    LbPairIgnoredIsAlreadyInTheSameState,

    #[error("Bin step {bin_step} has no preset!")]
    BinStepHasNoPreset { bin_step: u16 },

    #[error("Preset open state is already in the same state!")]
    PresetOpenStateIsAlreadyInTheSameState,

    #[error("Fee recipient is already {fee_recipient}!")]
    SameFeeRecipient { fee_recipient: Addr },

    #[error("Lb implementation is already set to code ID {code_id}!")]
    SameImplementation { code_id: u64 },

    #[error("The LbPair implementation has not been set yet!")]
    ImplementationNotSet,

    #[error("Hooks parameters ({0:?}) are the same!")]
    SameHooksParameters(Option<HooksParameters>),

    #[error("Invalid hooks parameters!")]
    InvalidHooksParameters,

    #[error("Invalid static fee parameters!")]
    InvalidStaticFeeParameters,

    #[error("Max total fee exceeded!")]
    MaxTotalFeeExceeded,

    // not in joe-v2
    #[error("Only the owner can do that!")]
    OnlyOwner,
    #[error("Only the new owner can accept the ownership!")]
    OnlyPendingOwner,
    #[error("Only SNIP-20 tokens are supported!")]
    TokenNotSupported,
    #[error("Native coins are not accepted!")]
    NativeCoins,
    #[error("There is nothing at index {index}!")]
    IndexOutOfBounds { index: u32 },
    #[error("Transaction is blocked by contract status!")]
    TransactionBlock,
    #[error("Unknown reply id: {id}")]
    UnknownReplyId { id: u64 },
    #[error("Reply data is missing!")]
    ReplyDataMissing,
    #[error("The block has no random number!")]
    MissingRandomness,

    // from cosmwasm
    #[error(transparent)]
    StdError(#[from] cosmwasm_std::StdError),

    // from liquidity-book
    #[error(transparent)]
    BinError(#[from] BinError),
    #[error(transparent)]
    FeeError(#[from] FeeError),
    #[error(transparent)]
    OracleError(#[from] OracleError),
    #[error(transparent)]
    PairParameters(#[from] PairParametersError),
    #[error(transparent)]
    LiquidityConfigError(#[from] LiquidityConfigurationsError),
    #[error(transparent)]
    U128MathError(#[from] U128x128MathError),
    #[error(transparent)]
    U256MathError(#[from] U256x256MathError),

    // misc
    #[error(transparent)]
    FromUtf8Error(#[from] std::string::FromUtf8Error),
}

#[cw_serde]
pub struct LbPairInformation {
    pub bin_step: u16,
    pub lb_pair: LbPair,
    pub created_by_owner: bool,
    pub ignored_for_routing: bool,
}

#[cw_serde]
pub struct Implementation {
    pub id: u64,
    pub code_hash: String,
}

impl Implementation {
    pub fn empty() -> Self {
        Implementation {
            id: 0,
            code_hash: "".to_string(),
        }
    }
}

#[cw_serde]
pub struct StaticFeeParameters {
    pub base_factor: u16,
    pub filter_period: u16,
    pub decay_period: u16,
    pub reduction_factor: u16,
    pub variable_fee_control: u32,
    pub protocol_share: u16,
    pub max_volatility_accumulator: u32,
}

pub trait LbFactoryEventExt {
    fn lb_pair_created(
        token_x: String,
        token_y: String,
        bin_step: u16,
        lb_pair: String,
        pid: u32,
    ) -> Event {
        Event::new("lb_pair_created")
            .add_attribute_plaintext("token_x", token_x)
            .add_attribute_plaintext("token_y", token_y)
            .add_attribute_plaintext("bin_step", bin_step.to_string())
            .add_attribute_plaintext("lb_pair", lb_pair)
            .add_attribute_plaintext("pid", pid.to_string())
    }

    fn fee_recipient_set(old_recipient: Addr, new_recipient: Addr) -> Event {
        Event::new("fee_recipient_set")
            .add_attribute_plaintext("old_recipient", old_recipient)
            .add_attribute_plaintext("new_recipient", new_recipient)
    }

    fn lb_pair_implementation_set(
        old_lb_pair_implementation: u64,
        new_lb_pair_implementation: u64,
    ) -> Event {
        Event::new("lb_pair_implementation_set")
            .add_attribute_plaintext(
                "old_lb_pair_implementation",
                old_lb_pair_implementation.to_string(),
            )
            .add_attribute_plaintext(
                "new_lb_pair_implementation",
                new_lb_pair_implementation.to_string(),
            )
    }

    fn lb_pair_ignored_state_changed(lb_pair: String, ignored: bool) -> Event {
        Event::new("lb_pair_ignored_state_changed")
            .add_attribute_plaintext("lb_pair", lb_pair)
            .add_attribute_plaintext("ignored", ignored.to_string())
    }

    fn preset_set(
        bin_step: u16,
        base_factor: u16,
        filter_period: u16,
        decay_period: u16,
        reduction_factor: u16,
        variable_fee_control: u32,
        protocol_share: u16,
        max_volatility_accumulator: u32,
    ) -> Event {
        Event::new("preset_set")
            .add_attribute_plaintext("bin_step", bin_step.to_string())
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

    fn preset_open_state_changed(bin_step: u16, is_open: bool) -> Event {
        Event::new("preset_open_state_changed")
            .add_attribute_plaintext("bin_step", bin_step.to_string())
            .add_attribute_plaintext("is_open", is_open.to_string())
    }

    fn preset_removed(bin_step: u16) -> Event {
        Event::new("preset_removed").add_attribute_plaintext("bin_step", bin_step.to_string())
    }

    fn quote_asset_added(quote_asset: String) -> Event {
        Event::new("quote_asset_added").add_attribute_plaintext("quote_asset", quote_asset)
    }

    fn quote_asset_removed(quote_asset: String) -> Event {
        Event::new("quote_asset_removed").add_attribute_plaintext("quote_asset", quote_asset)
    }

    fn ownership_transfer_started(owner: &Addr, new_owner: &Addr) -> Event {
        Event::new("ownership_transfer_started")
            .add_attribute_plaintext("owner", owner)
            .add_attribute_plaintext("new_owner", new_owner)
    }

    fn ownership_transferred(old_owner: &Addr, new_owner: &Addr) -> Event {
        Event::new("ownership_transferred")
            .add_attribute_plaintext("old_owner", old_owner)
            .add_attribute_plaintext("new_owner", new_owner)
    }

    fn contract_status_set(contract_status: &ContractStatus) -> Event {
        Event::new("contract_status_set")
            .add_attribute_plaintext("contract_status", format!("{contract_status:?}"))
    }
}

impl LbFactoryEventExt for Event {}

#[cw_serde]
pub struct InstantiateMsg {
    /// Who controls the factory and its pairs. The sender of the message if left out.
    pub owner: Option<String>,
    pub fee_recipient: String,
}

#[cw_serde]
pub enum ContractStatus {
    /// Everything is possible.
    Active,
    /// Nobody can create pairs. Pairs that exist are not affected: each has its own status.
    FreezeAll,
}

#[cw_serde]
pub enum ExecuteMsg {
    SetLbPairImplementation {
        implementation: Implementation,
    },
    CreateLbPair {
        token_x: TokenType,
        token_y: TokenType,
        active_id: u32, // u24
        bin_step: u16,
    },
    SetLbPairIgnored {
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
        ignored: bool,
    },
    SetPreset {
        bin_step: u16,
        base_factor: u16,
        filter_period: u16,
        decay_period: u16,
        reduction_factor: u16,
        variable_fee_control: u32, // u24
        protocol_share: u16,
        max_volatility_accumulator: u32, // u24
        is_open: bool,
    },
    SetPresetOpenState {
        bin_step: u16,
        is_open: bool,
    },
    RemovePreset {
        bin_step: u16,
    },
    SetFeeParametersOnPair {
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
        base_factor: u16,
        filter_period: u16,
        decay_period: u16,
        reduction_factor: u16,
        variable_fee_control: u32, // u24
        protocol_share: u16,
        max_volatility_accumulator: u32, // u24
    },
    SetLbHooksParametersOnPair {
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
        hooks_parameters: HooksParameters,
        on_hooks_set_data: Option<Binary>,
    },
    RemoveLbHooksOnPair {
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
    },
    SetFeeRecipient {
        fee_recipient: String,
    },
    AddQuoteAsset {
        asset: TokenType,
    },
    RemoveQuoteAsset {
        asset: TokenType,
    },
    ForceDecay {
        pair: LbPair,
    },

    // not in joe-v2
    /// Tells a pair that the code of a token was replaced (`MsgMigrateContract`). Every message
    /// and query carries the code hash of its target, so until then the pair cannot use the token,
    /// and nobody can withdraw it.
    ///
    /// Send the tokens with their current code hashes. If one of them is a quote asset, remove it
    /// and add it again as well, for the pairs that are created later.
    UpdateCodeHashesOnPair {
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
    },
    SetContractStatus {
        contract_status: ContractStatus,
    },
    /// Offer the ownership to somebody else. The owner stays the owner until it is accepted.
    TransferOwnership {
        new_owner: String,
    },
    AcceptOwnership {},
}

#[cw_serde]
#[derive(QueryResponses)]
pub enum QueryMsg {
    #[returns(MinBinStepResponse)]
    GetMinBinStep {},
    #[returns(FeeRecipientResponse)]
    GetFeeRecipient {},
    #[returns(LbPairImplementationResponse)]
    GetLbPairImplementation {},
    #[returns(NumberOfLbPairsResponse)]
    GetNumberOfLbPairs {},
    #[returns(LbPairAtIndexResponse)]
    GetLbPairAtIndex { index: u32 },
    #[returns(NumberOfQuoteAssetsResponse)]
    GetNumberOfQuoteAssets {},
    #[returns(QuoteAssetAtIndexResponse)]
    GetQuoteAssetAtIndex { index: u32 },
    #[returns(IsQuoteAssetResponse)]
    IsQuoteAsset { token: TokenType },
    #[returns(LbPairInformationResponse)]
    GetLbPairInformation {
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
    },
    #[returns(PresetResponse)]
    GetPreset { bin_step: u16 },
    #[returns(AllBinStepsResponse)]
    GetAllBinSteps {},
    #[returns(OpenBinStepsResponse)]
    GetOpenBinSteps {},
    #[returns(AllLbPairsResponse)]
    GetAllLbPairs {
        token_x: TokenType,
        token_y: TokenType,
    },

    // not in joe-v2
    #[returns(OwnerResponse)]
    GetOwner {},
    #[returns(ContractStatusResponse)]
    GetContractStatus {},
}

#[cw_serde]
pub struct OwnerResponse {
    pub owner: Addr,
    /// Who can accept the ownership, if it was offered to somebody.
    pub pending_owner: Option<Addr>,
}

#[cw_serde]
pub struct ContractStatusResponse {
    pub contract_status: ContractStatus,
}

#[cw_serde]
pub struct MinBinStepResponse {
    pub min_bin_step: u8,
}

#[cw_serde]
pub struct FeeRecipientResponse {
    pub fee_recipient: Addr,
}

#[cw_serde]
pub struct LbPairImplementationResponse {
    pub lb_pair_implementation: Implementation,
}

#[cw_serde]
pub struct NumberOfLbPairsResponse {
    pub lb_pair_number: u32,
}

#[cw_serde]
pub struct LbPairAtIndexResponse {
    pub lb_pair: LbPair,
}

#[cw_serde]
pub struct NumberOfQuoteAssetsResponse {
    pub number_of_quote_assets: u32,
}

#[cw_serde]
pub struct QuoteAssetAtIndexResponse {
    pub asset: TokenType,
}

#[cw_serde]
pub struct IsQuoteAssetResponse {
    pub is_quote: bool,
}

#[cw_serde]
pub struct LbPairInformationResponse {
    pub lb_pair_information: LbPairInformation,
}

#[cw_serde]
pub struct PresetResponse {
    pub base_factor: u16,
    pub filter_period: u16,
    pub decay_period: u16,
    pub reduction_factor: u16,
    // u24
    pub variable_fee_control: u32,
    pub protocol_share: u16,
    // u24
    pub max_volatility_accumulator: u32,
    pub is_open: bool,
}

#[cw_serde]
pub struct AllBinStepsResponse {
    pub bin_step_with_preset: Vec<u16>,
}

#[cw_serde]
pub struct OpenBinStepsResponse {
    pub open_bin_steps: Vec<u16>,
}

#[cw_serde]
pub struct AllLbPairsResponse {
    pub lb_pairs_available: Vec<LbPairInformation>,
}

/// A thin wrapper around `ContractInfo` that provides additional
/// methods to interact with the LB Factory contract.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ILbFactory(pub ContractInfo);

impl std::ops::Deref for ILbFactory {
    type Target = ContractInfo;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl ILbFactory {
    pub fn create_lb_pair(
        &self,
        token_x: TokenType,
        token_y: TokenType,
        active_id: u32,
        bin_step: u16,
    ) -> StdResult<CosmosMsg> {
        let msg = ExecuteMsg::CreateLbPair {
            token_x,
            token_y,
            active_id,
            bin_step,
        };

        Ok(CosmosMsg::Wasm(WasmMsg::Execute {
            contract_addr: self.address.to_string(),
            code_hash: self.code_hash.clone(),
            msg: to_binary(&msg)?,
            funds: vec![],
        }))
    }

    pub fn get_fee_recipient(&self, querier: QuerierWrapper) -> StdResult<Addr> {
        querier
            .query_wasm_smart::<FeeRecipientResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetFeeRecipient {},
            )
            .map(|response| response.fee_recipient)
    }

    pub fn get_owner(&self, querier: QuerierWrapper) -> StdResult<Addr> {
        querier
            .query_wasm_smart::<OwnerResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetOwner {},
            )
            .map(|response| response.owner)
    }

    pub fn get_all_lb_pairs(
        &self,
        querier: QuerierWrapper,
        token_x: TokenType,
        token_y: TokenType,
    ) -> StdResult<Vec<LbPairInformation>> {
        querier
            .query_wasm_smart::<AllLbPairsResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetAllLbPairs { token_x, token_y },
            )
            .map(|response| response.lb_pairs_available)
    }

    pub fn get_lb_pair_information(
        &self,
        querier: QuerierWrapper,
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
    ) -> StdResult<LbPairInformation> {
        querier
            .query_wasm_smart::<LbPairInformationResponse>(
                self.0.code_hash.clone(),
                self.0.address.clone(),
                &QueryMsg::GetLbPairInformation {
                    token_x,
                    token_y,
                    bin_step,
                },
            )
            .map(|response| response.lb_pair_information)
    }
}

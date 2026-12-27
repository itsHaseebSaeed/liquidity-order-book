//! The functions that the older integration tests call, on top of the contracts of this repository.
//!
//! These tests were written for a version of the exchange in which users talked to the pair. Now
//! they talk to the router, which moves the tokens and then calls the pair.

#![allow(clippy::too_many_arguments)]

use crate::{compat, harness};
use cosmwasm_std::{to_binary, Addr, ContractInfo, StdError, StdResult, Uint128, Uint256, Uint64};
use liquidity_book::{core::TokenType, interfaces::lb_router};
use serde::{de::DeserializeOwned, Serialize};
use shade_protocol::multi_test::{App, AppResponse, Executor};
use std::cell::RefCell;

pub use shade_multi_test::interfaces::utils;

thread_local! {
    static ROUTER: RefCell<Option<ContractInfo>> = const { RefCell::new(None) };
}

/// Creates the router that all users of this test talk to.
pub fn init_router(app: &mut App, sender: &str, factory: &ContractInfo) {
    let code = app.store_code(compat::router());
    let msg = lb_router::InstantiateMsg {
        factory: factory.clone(),
    };
    let router = app
        .instantiate_contract(code, Addr::unchecked(sender), &msg, &[], "router", None)
        .unwrap();
    ROUTER.with(|cell| cell.replace(Some(router)));
}

fn router() -> ContractInfo {
    ROUTER.with(|cell| cell.borrow().clone().expect("no router"))
}

fn error(err: anyhow::Error) -> StdError {
    StdError::generic_err(harness::root(err))
}

fn exec<T: Serialize + std::fmt::Debug>(
    app: &mut App,
    sender: &str,
    contract: &ContractInfo,
    msg: &T,
) -> StdResult<AppResponse> {
    app.execute_contract(Addr::unchecked(sender), contract, msg, &[])
        .map_err(error)
}

fn query<T: DeserializeOwned>(
    app: &App,
    contract: &ContractInfo,
    msg: &impl Serialize,
) -> StdResult<T> {
    app.wrap()
        .query_wasm_smart(&contract.code_hash, &contract.address, msg)
}

pub mod lb_factory {
    use super::*;
    use liquidity_book::interfaces::{lb_factory::*, lb_pair::LbPair};

    pub fn init(app: &mut App, sender: &str, fee_recipient: Addr) -> StdResult<ContractInfo> {
        let code = app.store_code(compat::factory());
        let msg = InstantiateMsg {
            owner: Some(sender.to_string()),
            fee_recipient: fee_recipient.to_string(),
        };
        app.instantiate_contract(code, Addr::unchecked(sender), &msg, &[], "lb_factory", None)
            .map_err(error)
    }

    pub fn set_lb_pair_implementation(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        id: u64,
        code_hash: String,
    ) -> StdResult<()> {
        let implementation = Implementation { id, code_hash };
        let msg = ExecuteMsg::SetLbPairImplementation { implementation };
        exec(app, sender, lb_factory, &msg).map(|_| ())
    }

    pub fn set_pair_preset(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        bin_step: u16,
        base_factor: u16,
        filter_period: u16,
        decay_period: u16,
        reduction_factor: u16,
        variable_fee_control: u32,
        protocol_share: u16,
        max_volatility_accumulator: u32,
        is_open: bool,
    ) -> StdResult<()> {
        let msg = ExecuteMsg::SetPreset {
            bin_step,
            base_factor,
            filter_period,
            decay_period,
            reduction_factor,
            variable_fee_control,
            protocol_share,
            max_volatility_accumulator,
            is_open,
        };
        exec(app, sender, lb_factory, &msg).map(|_| ())
    }

    pub fn remove_preset(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        bin_step: u16,
    ) -> StdResult<()> {
        exec(
            app,
            sender,
            lb_factory,
            &ExecuteMsg::RemovePreset { bin_step },
        )
        .map(|_| ())
    }

    pub fn add_quote_asset(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        asset: TokenType,
    ) -> StdResult<()> {
        exec(
            app,
            sender,
            lb_factory,
            &ExecuteMsg::AddQuoteAsset { asset },
        )
        .map(|_| ())
    }

    pub fn remove_quote_asset(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        asset: TokenType,
    ) -> StdResult<()> {
        exec(
            app,
            sender,
            lb_factory,
            &ExecuteMsg::RemoveQuoteAsset { asset },
        )
        .map(|_| ())
    }

    pub fn create_lb_pair(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        bin_step: u16,
        active_id: u32,
        token_x: TokenType,
        token_y: TokenType,
    ) -> StdResult<()> {
        let msg = ExecuteMsg::CreateLbPair {
            token_x,
            token_y,
            active_id,
            bin_step,
        };
        exec(app, sender, lb_factory, &msg).map(|_| ())
    }

    pub fn set_fees_parameters_on_pair(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
        base_factor: u16,
        filter_period: u16,
        decay_period: u16,
        reduction_factor: u16,
        variable_fee_control: u32,
        protocol_share: u16,
        max_volatility_accumulator: u32,
    ) -> StdResult<()> {
        let msg = ExecuteMsg::SetFeeParametersOnPair {
            token_x,
            token_y,
            bin_step,
            base_factor,
            filter_period,
            decay_period,
            reduction_factor,
            variable_fee_control,
            protocol_share,
            max_volatility_accumulator,
        };
        exec(app, sender, lb_factory, &msg).map(|_| ())
    }

    pub fn set_preset_open_state(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        bin_step: u16,
        is_open: bool,
    ) -> StdResult<()> {
        let msg = ExecuteMsg::SetPresetOpenState { bin_step, is_open };
        exec(app, sender, lb_factory, &msg).map(|_| ())
    }

    pub fn set_fee_recipient(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        fee_recipient: Addr,
    ) -> StdResult<()> {
        let fee_recipient = fee_recipient.to_string();
        exec(
            app,
            sender,
            lb_factory,
            &ExecuteMsg::SetFeeRecipient { fee_recipient },
        )
        .map(|_| ())
    }

    pub fn force_decay(
        app: &mut App,
        sender: &str,
        lb_factory: &ContractInfo,
        pair: LbPair,
    ) -> StdResult<()> {
        exec(app, sender, lb_factory, &ExecuteMsg::ForceDecay { pair }).map(|_| ())
    }

    pub fn query_lb_pair_implementation(
        app: &mut App,
        lb_factory: &ContractInfo,
    ) -> StdResult<Implementation> {
        query(app, lb_factory, &QueryMsg::GetLbPairImplementation {})
            .map(|res: LbPairImplementationResponse| res.lb_pair_implementation)
    }

    pub fn query_min_bin_step(app: &mut App, lb_factory: &ContractInfo) -> StdResult<u8> {
        query(app, lb_factory, &QueryMsg::GetMinBinStep {})
            .map(|res: MinBinStepResponse| res.min_bin_step)
    }

    pub fn query_fee_recipient(app: &mut App, lb_factory: &ContractInfo) -> StdResult<Addr> {
        query(app, lb_factory, &QueryMsg::GetFeeRecipient {})
            .map(|res: FeeRecipientResponse| res.fee_recipient)
    }

    pub fn query_all_lb_pairs(
        app: &mut App,
        lb_factory: &ContractInfo,
        token_x: TokenType,
        token_y: TokenType,
    ) -> StdResult<Vec<LbPairInformation>> {
        query(
            app,
            lb_factory,
            &QueryMsg::GetAllLbPairs { token_x, token_y },
        )
        .map(|res: AllLbPairsResponse| res.lb_pairs_available)
    }

    pub fn query_lb_pair_information(
        app: &mut App,
        lb_factory: &ContractInfo,
        token_x: TokenType,
        token_y: TokenType,
        bin_step: u16,
    ) -> StdResult<LbPairInformation> {
        let msg = QueryMsg::GetLbPairInformation {
            token_x,
            token_y,
            bin_step,
        };
        query(app, lb_factory, &msg).map(|res: LbPairInformationResponse| res.lb_pair_information)
    }

    pub fn query_all_bin_steps(app: &mut App, lb_factory: &ContractInfo) -> StdResult<Vec<u16>> {
        query(app, lb_factory, &QueryMsg::GetAllBinSteps {})
            .map(|res: AllBinStepsResponse| res.bin_step_with_preset)
    }

    pub fn query_preset(
        app: &mut App,
        lb_factory: &ContractInfo,
        bin_step: u16,
    ) -> StdResult<PresetResponse> {
        query(app, lb_factory, &QueryMsg::GetPreset { bin_step })
    }

    pub fn query_number_of_quote_assets(
        app: &mut App,
        lb_factory: &ContractInfo,
    ) -> StdResult<u32> {
        query(app, lb_factory, &QueryMsg::GetNumberOfQuoteAssets {})
            .map(|res: NumberOfQuoteAssetsResponse| res.number_of_quote_assets)
    }

    pub fn query_is_quote_asset(
        app: &mut App,
        lb_factory: &ContractInfo,
        token: TokenType,
    ) -> StdResult<bool> {
        query(app, lb_factory, &QueryMsg::IsQuoteAsset { token })
            .map(|res: IsQuoteAssetResponse| res.is_quote)
    }

    pub fn query_quote_asset_at_index(
        app: &mut App,
        lb_factory: &ContractInfo,
        index: u32,
    ) -> StdResult<TokenType> {
        query(app, lb_factory, &QueryMsg::GetQuoteAssetAtIndex { index })
            .map(|res: QuoteAssetAtIndexResponse| res.asset)
    }
}

pub mod lb_pair {
    use super::*;
    use base64::prelude::*;
    use liquidity_book::{interfaces::lb_pair::*, libraries::Bytes32};

    /// What a user wants to deposit. `to` and `refund_to` are always the user.
    #[derive(Clone, Debug)]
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
        pub distribution_x: Vec<u64>,
        pub distribution_y: Vec<u64>,
        pub deadline: u64,
    }

    /// What a user wants to withdraw. `to` is always the user.
    #[derive(Clone, Debug)]
    pub struct RemoveLiquidity {
        pub token_x: TokenType,
        pub token_y: TokenType,
        pub bin_step: u16,
        pub amount_x_min: Uint128,
        pub amount_y_min: Uint128,
        pub ids: Vec<u32>,
        pub amounts: Vec<Uint256>,
        pub deadline: u64,
    }

    pub fn set_contract_status(
        app: &mut App,
        sender: &str,
        lb_pair: &ContractInfo,
        contract_status: ContractStatus,
    ) -> StdResult<()> {
        let msg = ExecuteMsg::SetContractStatus { contract_status };
        exec(app, sender, lb_pair, &msg).map(|_| ())
    }

    /// The router finds the pair by its tokens and bin step.
    pub fn add_liquidity(
        app: &mut App,
        sender: &str,
        _lb_pair: &ContractInfo,
        parameters: LiquidityParameters,
    ) -> StdResult<()> {
        let numbers = |list: Vec<u64>| list.into_iter().map(Uint64::new).collect();
        let msg = lb_router::ExecuteMsg::AddLiquidity {
            liquidity_parameters: lb_router::LiquidityParameters {
                token_x: parameters.token_x,
                token_y: parameters.token_y,
                bin_step: parameters.bin_step,
                amount_x: parameters.amount_x,
                amount_y: parameters.amount_y,
                amount_x_min: parameters.amount_x_min,
                amount_y_min: parameters.amount_y_min,
                active_id_desired: parameters.active_id_desired,
                id_slippage: parameters.id_slippage,
                delta_ids: parameters.delta_ids,
                distribution_x: numbers(parameters.distribution_x),
                distribution_y: numbers(parameters.distribution_y),
                to: sender.to_string(),
                refund_to: sender.to_string(),
                deadline: parameters.deadline.into(),
            },
        };
        exec(app, sender, &router(), &msg).map(|_| ())
    }

    pub fn remove_liquidity(
        app: &mut App,
        sender: &str,
        lb_pair: &ContractInfo,
        parameters: RemoveLiquidity,
    ) -> StdResult<()> {
        let approve = ExecuteMsg::ApproveForAll {
            spender: router().address.to_string(),
            approved: true,
        };
        exec(app, sender, lb_pair, &approve)?;
        let contract = |token: TokenType| token.into_contract_info().unwrap();
        let msg = lb_router::ExecuteMsg::RemoveLiquidity {
            token_x: contract(parameters.token_x),
            token_y: contract(parameters.token_y),
            bin_step: parameters.bin_step,
            amount_x_min: parameters.amount_x_min,
            amount_y_min: parameters.amount_y_min,
            ids: parameters.ids,
            amounts: parameters.amounts,
            to: sender.to_string(),
            deadline: parameters.deadline.into(),
        };
        exec(app, sender, &router(), &msg).map(|_| ())
    }

    /// Sends tokens to the router to swap them with this pair. Returns the fee.
    pub fn swap_snip_20(
        app: &mut App,
        sender: &str,
        lb_pair: &ContractInfo,
        to: Option<String>,
        token_in: &ContractInfo,
        amount: Uint128,
    ) -> StdResult<Uint128> {
        let (token_x, token_y) = query_tokens(app, lb_pair)?;
        let mut token_path = vec![token_x, token_y];
        let swap_for_y = token_path[0].unique_key() == token_in.address.as_str();
        if !swap_for_y {
            token_path.reverse();
        }
        let router = router();
        let swap = lb_router::ExecuteMsg::SwapExactTokensForTokens {
            amount_in: amount,
            amount_out_min: Uint128::zero(),
            path: lb_router::Path {
                pair_bin_steps: vec![query_bin_step(app, lb_pair)?],
                versions: vec![lb_router::Version::V2_2],
                token_path,
            },
            to: to.unwrap_or(sender.to_string()),
            deadline: Uint64::MAX,
        };
        let register = lb_router::ExecuteMsg::Register {
            address: token_in.address.to_string(),
            code_hash: token_in.code_hash.clone(),
        };
        exec(app, sender, &router, &register)?;
        let send = shade_protocol::snip20::ExecuteMsg::Send {
            recipient: router.address.to_string(),
            recipient_code_hash: Some(router.code_hash),
            amount,
            msg: Some(to_binary(&swap)?),
            memo: None,
            padding: None,
        };
        let res = exec(app, sender, token_in, &send)?;

        let fees = harness::event_attributes(&res, "swap", "total_fees");
        let fee = |encoded: &String| {
            let bytes: Bytes32 = BASE64_STANDARD.decode(encoded).unwrap().try_into().unwrap();
            let (x, y) = harness::decode(&bytes);
            if swap_for_y {
                x
            } else {
                y
            }
        };
        Ok(fees.iter().map(fee).sum::<u128>().into())
    }

    pub fn collect_protocol_fees(
        app: &mut App,
        sender: &str,
        lb_pair: &ContractInfo,
    ) -> StdResult<()> {
        exec(app, sender, lb_pair, &ExecuteMsg::CollectProtocolFees {}).map(|_| ())
    }

    /// Each pair is its own LP token.
    pub fn query_lb_token(_app: &App, lb_pair: &ContractInfo) -> StdResult<ContractInfo> {
        Ok(lb_pair.clone())
    }

    pub fn query_total_supply(app: &App, lb_pair: &ContractInfo, id: u32) -> StdResult<Uint256> {
        query(app, lb_pair, &QueryMsg::TotalSupply { id })
    }

    pub fn query_static_fee_params(
        app: &App,
        lb_pair: &ContractInfo,
    ) -> StdResult<(u16, u16, u16, u16, u32, u16, u32)> {
        query(app, lb_pair, &QueryMsg::GetStaticFeeParameters {}).map(
            |res: StaticFeeParametersResponse| {
                (
                    res.base_factor,
                    res.filter_period,
                    res.decay_period,
                    res.reduction_factor,
                    res.variable_fee_control,
                    res.protocol_share,
                    res.max_volatility_accumulator,
                )
            },
        )
    }

    pub fn query_variable_fee_params(
        app: &App,
        lb_pair: &ContractInfo,
    ) -> StdResult<(u32, u32, u32, u64)> {
        query(app, lb_pair, &QueryMsg::GetVariableFeeParameters {}).map(
            |res: VariableFeeParametersResponse| {
                (
                    res.volatility_accumulator,
                    res.volatility_reference,
                    res.id_reference,
                    res.time_of_last_update,
                )
            },
        )
    }

    pub fn query_factory(app: &App, lb_pair: &ContractInfo) -> StdResult<Addr> {
        query(app, lb_pair, &QueryMsg::GetFactory {}).map(|res: FactoryResponse| res.factory)
    }

    pub fn query_tokens(app: &App, lb_pair: &ContractInfo) -> StdResult<(TokenType, TokenType)> {
        Ok((query_token_x(app, lb_pair)?, query_token_y(app, lb_pair)?))
    }

    pub fn query_token_x(app: &App, lb_pair: &ContractInfo) -> StdResult<TokenType> {
        query(app, lb_pair, &QueryMsg::GetTokenX {}).map(|res: TokenXResponse| res.token_x)
    }

    pub fn query_token_y(app: &App, lb_pair: &ContractInfo) -> StdResult<TokenType> {
        query(app, lb_pair, &QueryMsg::GetTokenY {}).map(|res: TokenYResponse| res.token_y)
    }

    pub fn query_bin_step(app: &App, lb_pair: &ContractInfo) -> StdResult<u16> {
        query(app, lb_pair, &QueryMsg::GetBinStep {}).map(|res: BinStepResponse| res.bin_step)
    }

    pub fn query_reserves(app: &App, lb_pair: &ContractInfo) -> StdResult<(u128, u128)> {
        query(app, lb_pair, &QueryMsg::GetReserves {})
            .map(|res: ReservesResponse| (res.reserve_x.u128(), res.reserve_y.u128()))
    }

    pub fn query_active_id(app: &App, lb_pair: &ContractInfo) -> StdResult<u32> {
        query(app, lb_pair, &QueryMsg::GetActiveId {}).map(|res: ActiveIdResponse| res.active_id)
    }

    pub fn query_bin_reserves(
        app: &App,
        lb_pair: &ContractInfo,
        id: u32,
    ) -> StdResult<(u128, u128, u32)> {
        query(app, lb_pair, &QueryMsg::GetBin { id }).map(|res: BinResponse| {
            (
                res.bin_reserve_x.u128(),
                res.bin_reserve_y.u128(),
                res.bin_id,
            )
        })
    }

    pub fn query_bins_reserves(
        app: &App,
        lb_pair: &ContractInfo,
        ids: Vec<u32>,
    ) -> StdResult<Vec<BinResponse>> {
        query(app, lb_pair, &QueryMsg::GetBins { ids }).map(|res: BinsResponse| res.0)
    }

    pub fn query_all_bins_reserves(
        app: &App,
        lb_pair: &ContractInfo,
        id: Option<u32>,
        page: Option<u32>,
        page_size: Option<u32>,
    ) -> StdResult<(Vec<BinResponse>, u32, u64)> {
        let msg = QueryMsg::GetAllBins {
            id,
            page,
            page_size,
        };
        query(app, lb_pair, &msg)
            .map(|res: AllBinsResponse| (res.reserves, res.last_id, res.current_block_height))
    }

    pub fn query_next_non_empty_bin(
        app: &App,
        lb_pair: &ContractInfo,
        swap_for_y: bool,
        id: u32,
    ) -> StdResult<u32> {
        query(
            app,
            lb_pair,
            &QueryMsg::GetNextNonEmptyBin { swap_for_y, id },
        )
        .map(|res: NextNonEmptyBinResponse| res.next_id)
    }

    pub fn query_protocol_fees(app: &App, lb_pair: &ContractInfo) -> StdResult<(u128, u128)> {
        query(app, lb_pair, &QueryMsg::GetProtocolFees {})
            .map(|res: ProtocolFeesResponse| (res.protocol_fee_x.u128(), res.protocol_fee_y.u128()))
    }

    pub fn query_oracle_parameters(
        app: &App,
        lb_pair: &ContractInfo,
    ) -> StdResult<OracleParametersResponse> {
        query(app, lb_pair, &QueryMsg::GetOracleParameters {})
    }

    pub fn query_oracle_sample_at(
        app: &App,
        lb_pair: &ContractInfo,
        lookup_timestamp: u64,
    ) -> StdResult<OracleSampleResponse> {
        query(
            app,
            lb_pair,
            &QueryMsg::GetOracleSampleAt { lookup_timestamp },
        )
        .map(|res: OracleSampleAtResponse| res.sample)
    }

    pub fn query_price_from_id(app: &App, lb_pair: &ContractInfo, id: u32) -> StdResult<Uint256> {
        query(app, lb_pair, &QueryMsg::GetPriceFromId { id })
            .map(|res: PriceFromIdResponse| res.price)
    }

    pub fn query_id_from_price(
        app: &App,
        lb_pair: &ContractInfo,
        price: Uint256,
    ) -> StdResult<u32> {
        query(app, lb_pair, &QueryMsg::GetIdFromPrice { price })
            .map(|res: IdFromPriceResponse| res.id)
    }

    pub fn query_swap_out(
        app: &App,
        lb_pair: &ContractInfo,
        amount_in: Uint128,
        swap_for_y: bool,
    ) -> StdResult<(Uint128, Uint128, Uint128)> {
        let msg = QueryMsg::GetSwapOut {
            amount_in,
            swap_for_y,
        };
        query(app, lb_pair, &msg)
            .map(|res: SwapOutResponse| (res.amount_out, res.amount_in_left, res.fee))
    }

    pub fn query_swap_in(
        app: &App,
        lb_pair: &ContractInfo,
        amount_out: Uint128,
        swap_for_y: bool,
    ) -> StdResult<(Uint128, Uint128, Uint128)> {
        let msg = QueryMsg::GetSwapIn {
            amount_out,
            swap_for_y,
        };
        query(app, lb_pair, &msg)
            .map(|res: SwapInResponse| (res.amount_in, res.amount_out_left, res.fee))
    }
}

pub mod lb_token {
    use super::*;
    use liquidity_book::interfaces::lb_pair::{ExecuteMsg, QueryMsg};

    pub fn set_viewing_key(
        app: &mut App,
        sender: &str,
        lb_token: &ContractInfo,
        key: String,
    ) -> StdResult<()> {
        exec(
            app,
            sender,
            lb_token,
            &ExecuteMsg::SetViewingKey { key, padding: None },
        )
        .map(|_| ())
    }

    pub fn query_balance(
        app: &App,
        lb_token: &ContractInfo,
        owner: Addr,
        _viewer: Addr,
        key: String,
        token_id: String,
    ) -> StdResult<Uint256> {
        let msg = QueryMsg::BalanceOf {
            account: owner.to_string(),
            key,
            id: token_id.parse().unwrap(),
        };
        query(app, lb_token, &msg)
    }
}

pub mod snip20 {
    use super::*;
    pub use shade_multi_test::interfaces::snip20::*;
    use utils::DeployedContracts;

    /// What the token says that the pair has. Only the pair knows its viewing key, so this gives it
    /// another one.
    pub fn pair_balance(
        app: &mut App,
        lb_pair: &ContractInfo,
        contracts: &DeployedContracts,
        symbol: &str,
    ) -> StdResult<Uint128> {
        let pair = lb_pair.address.as_str();
        let key = "viewing_key".to_string();
        set_viewing_key_exec(app, pair, contracts, symbol, key.clone())?;
        balance_query(app, pair, contracts, symbol, key)
    }

    /// The tests give an allowance to the pair, but the router is what takes the tokens.
    pub fn set_allowance_exec(
        app: &mut App,
        sender: &str,
        contracts: &DeployedContracts,
        symbol: &str,
        _spender: String,
        amount: Uint128,
        expiration: Option<u64>,
    ) -> StdResult<()> {
        shade_multi_test::interfaces::snip20::set_allowance_exec(
            app,
            sender,
            contracts,
            symbol,
            router().address.to_string(),
            amount,
            expiration,
        )
    }
}

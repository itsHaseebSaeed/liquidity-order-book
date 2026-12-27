use crate::{helper::*, lb_token, state::*, Error, Result};
use cosmwasm_std::{
    to_binary, Addr, Binary, ContractInfo, Deps, DepsMut, Env, Event, MessageInfo, Response,
    Storage, Uint256, WasmMsg,
};
use ethnum::U256;
use liquidity_book::{
    core::TokenType,
    interfaces::{
        lb_hooks::{self, ILbHooks},
        lb_pair::*,
        lb_token::LbTokenEventExt,
    },
    libraries::{
        hooks::{self, HooksParameters},
        math::{
            sample_math::OracleSample,
            u24::U24,
            uint256_to_u256::{ConvertU256, ConvertUint256},
        },
        BinHelper, Bytes32, LiquidityConfigurations, OracleMap, PackedUint128Math, PairParameters,
        PriceHelper, U256x256Math,
    },
};

const ZERO: Bytes32 = [0u8; 32];

/// The call to the hooks contract that must happen before this action, if there is one.
///
/// Nothing is checked here: if the action turns out to be impossible, the call is reverted too.
pub fn before_hook(
    deps: Deps,
    env: &Env,
    sender: &Addr,
    msg: &ExecuteMsg,
) -> Result<Option<WasmMsg>> {
    let Some(hooks) = HOOKS_PARAMETERS.load(deps.storage)? else {
        return Ok(None);
    };
    let sender = sender.to_string();

    let (flag, call) = match msg.clone() {
        ExecuteMsg::Swap { swap_for_y, to } if hooks.has_flag(hooks::BEFORE_SWAP) => (
            hooks::BEFORE_SWAP,
            lb_hooks::ExecuteMsg::BeforeSwap {
                sender,
                to,
                swap_for_y,
                amounts_in: received_for_swap(deps, env, swap_for_y)?,
            },
        ),
        ExecuteMsg::Mint {
            to,
            liquidity_configs,
            ..
        } if hooks.has_flag(hooks::BEFORE_MINT) => (
            hooks::BEFORE_MINT,
            lb_hooks::ExecuteMsg::BeforeMint {
                sender,
                to,
                liquidity_configs: liquidity_configs.into_iter().map(|c| c.0).collect(),
                amounts_received: received(deps, env)?,
            },
        ),
        ExecuteMsg::Burn {
            from,
            to,
            ids,
            amounts_to_burn,
        } => (
            hooks::BEFORE_BURN,
            lb_hooks::ExecuteMsg::BeforeBurn {
                sender,
                from,
                to,
                ids,
                amounts_to_burn,
            },
        ),
        ExecuteMsg::BatchTransferFrom {
            from,
            to,
            ids,
            amounts,
        } => (
            hooks::BEFORE_TRANSFER,
            lb_hooks::ExecuteMsg::BeforeBatchTransferFrom {
                sender,
                from,
                to,
                ids,
                amounts,
            },
        ),
        _ => return Ok(None),
    };

    Ok(hooks::notify(&Some(hooks), flag, || call)?)
}

/// Runs one of the actions that can have a hook before them, after that hook.
pub fn run(deps: DepsMut, env: Env, info: MessageInfo, msg: ExecuteMsg) -> Result<Response> {
    match msg {
        ExecuteMsg::Swap { swap_for_y, to } => swap(deps, env, info, swap_for_y, to),
        ExecuteMsg::Mint {
            to,
            liquidity_configs,
            refund_to,
        } => mint(deps, env, info, to, liquidity_configs, refund_to),
        ExecuteMsg::Burn {
            from,
            to,
            ids,
            amounts_to_burn,
        } => burn(deps, env, info, from, to, ids, amounts_to_burn),
        ExecuteMsg::BatchTransferFrom {
            from,
            to,
            ids,
            amounts,
        } => batch_transfer_from(deps, env, info, from, to, ids, amounts),
        _ => Err(Error::InvalidInput),
    }
}

/// The tokens that somebody has sent to the pair, and that are not accounted for yet.
fn received(deps: Deps, env: &Env) -> Result<Bytes32> {
    let (balance_x, balance_y) = query_balances(deps, env)?;

    Ok(RESERVES
        .load(deps.storage)?
        .received(balance_x, balance_y)?)
}

/// Like `received`, but only for the token that a swap in this direction takes.
fn received_for_swap(deps: Deps, env: &Env, swap_for_y: bool) -> Result<Bytes32> {
    let received = received(deps, env)?;

    Ok(Bytes32::encode_alt(
        received.decode_alt(swap_for_y),
        swap_for_y,
    ))
}

/// Swap tokens iterating over the bins until the entire amount is swapped.
///
/// Token X will be swapped for token Y if `swap_for_y` is true, and token Y for token X if `swap_for_y` is false.
///
/// This function will not transfer the tokens from the caller, it is expected that the tokens have already been
/// transferred to this contract through another contract, most likely the router.
/// That is why this function shouldn't be called directly, but only through one of the swap functions of a router
/// that will also perform safety checks, such as minimum amounts and slippage.
///
/// The variable fee is updated throughout the swap, it increases with the number of bins crossed.
/// The oracle is updated at the end of the swap.
///
/// # Arguments
///
/// * `swap_for_y` - Whether you're swapping token X for token Y (true) or token Y for token X (false)
/// * `to` - The address to send the tokens to
///
/// # Returns
///
/// * `amounts_out` - The encoded amounts of token X and token Y sent to `to`
fn swap(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    swap_for_y: bool,
    to: String,
) -> Result<Response> {
    let to = validate_recipient(deps.as_ref(), &env, &to)?;

    let mut amounts_left = received_for_swap(deps.as_ref(), &env, swap_for_y)?;
    if amounts_left == ZERO {
        return Err(Error::InsufficientAmountIn);
    }

    let reserves = RESERVES.load(deps.storage)?.add(amounts_left)?;
    let mut protocol_fees = PROTOCOL_FEES.load(deps.storage)?;
    let mut amounts_out = ZERO;

    let mut parameters = PARAMETERS.load(deps.storage)?;
    let bin_step = BIN_STEP.load(deps.storage)?;
    let mut active_id = parameters.get_active_id();

    parameters.update_references(env.block.time.seconds())?;

    let mut events: Vec<Event> = Vec::new();

    loop {
        let bin_reserves = BINS.get(deps.storage, &active_id).unwrap_or_default();

        if !bin_reserves.is_empty(!swap_for_y) {
            parameters.update_volatility_accumulator(active_id)?;

            let (mut amounts_in_with_fees, amounts_out_of_bin, total_fees) = bin_reserves
                .get_amounts(parameters, bin_step, swap_for_y, active_id, amounts_left)?;

            if amounts_in_with_fees != ZERO {
                amounts_left = amounts_left.sub(amounts_in_with_fees)?;
                amounts_out = amounts_out.add(amounts_out_of_bin)?;

                let p_fees = total_fees.scalar_mul_div_basis_point_round_down(
                    parameters.get_protocol_share().into(),
                )?;

                if p_fees != ZERO {
                    protocol_fees = protocol_fees.add(p_fees)?;
                    amounts_in_with_fees = amounts_in_with_fees.sub(p_fees)?;
                }

                BINS.insert(
                    deps.storage,
                    &active_id,
                    &bin_reserves
                        .add(amounts_in_with_fees)?
                        .sub(amounts_out_of_bin)?,
                )?;

                events.push(Event::swap(
                    &info.sender,
                    &to,
                    active_id,
                    amounts_in_with_fees,
                    amounts_out_of_bin,
                    parameters.get_volatility_accumulator(),
                    total_fees,
                    p_fees,
                ));
            }
        }

        if amounts_left == ZERO {
            break;
        }

        let next_id = next_non_empty_bin(deps.storage, swap_for_y, active_id);
        if next_id == 0 || next_id == U24::MAX {
            return Err(Error::OutOfLiquidity);
        }
        active_id = next_id;
    }

    if amounts_out == ZERO {
        return Err(Error::InsufficientAmountOut);
    }

    RESERVES.save(deps.storage, &reserves.sub(amounts_out)?)?;
    PROTOCOL_FEES.save(deps.storage, &protocol_fees)?;

    let mut parameters = ORACLE.update_oracle(
        deps.storage,
        env.block.time.seconds(),
        parameters,
        active_id,
    )?;
    PARAMETERS.save(deps.storage, parameters.set_active_id(active_id)?)?;

    let after_hook = hooks::notify(
        &HOOKS_PARAMETERS.load(deps.storage)?,
        hooks::AFTER_SWAP,
        || lb_hooks::ExecuteMsg::AfterSwap {
            sender: info.sender.to_string(),
            to: to.to_string(),
            swap_for_y,
            amounts_out,
        },
    )?;

    let response = Response::new().set_data(amounts_out).add_events(events);

    Ok(pay_out(deps.storage, &env, response, amounts_out, &to)?.add_messages(after_hook))
}

/// Mint liquidity tokens by depositing tokens into the pool.
///
/// It will mint Liquidity Book (LB) tokens for each bin where the user adds liquidity.
/// This function will not transfer the tokens from the caller, it is expected that the tokens have already been
/// transferred to this contract through another contract, most likely the router.
/// That is why this function shouldn't be called directly, but through one of the add liquidity functions of a
/// router that will also perform safety checks.
///
/// Any excess amount of token will be sent to the `refund_to` address.
///
/// # Arguments
///
/// * `to` - The address that will receive the LB tokens
/// * `liquidity_configs` - The encoded liquidity configurations, each one containing the id of the bin and the
///   percentage of token X and token Y to add to the bin.
/// * `refund_to` - The address that will receive the excess amount of tokens
///
/// # Returns
///
/// * `amounts_received` - The amounts of token X and token Y received by the pool
/// * `amounts_left` - The amounts of token X and token Y that were not added to the pool and were sent to `refund_to`
/// * `liquidity_minted` - The amounts of LB tokens minted for each bin
fn mint(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    to: String,
    liquidity_configs: Vec<LiquidityConfigurations>,
    refund_to: String,
) -> Result<Response> {
    if liquidity_configs.is_empty() {
        return Err(Error::EmptyMarketConfigs);
    }

    let to = validate_recipient(deps.as_ref(), &env, &to)?;
    let refund_to = validate_recipient(deps.as_ref(), &env, &refund_to)?;

    let amounts_received = received(deps.as_ref(), &env)?;

    let bin_step = BIN_STEP.load(deps.storage)?;
    let parameters = PARAMETERS.load(deps.storage)?;

    let mut amounts_left = amounts_received;
    let mut events: Vec<Event> = Vec::new();
    let mut ids = Vec::with_capacity(liquidity_configs.len());
    let mut amounts = Vec::with_capacity(liquidity_configs.len());
    let mut liquidity_minted = Vec::with_capacity(liquidity_configs.len());

    for liquidity_config in &liquidity_configs {
        let (max_amounts_in_to_bin, id) = liquidity_config.get_amounts_and_id(amounts_received)?;

        let (shares, amounts_in, amounts_in_to_bin) = update_bin(
            deps.storage,
            &env,
            &info,
            &mut events,
            bin_step,
            id,
            max_amounts_in_to_bin,
            parameters,
        )?;
        let shares = shares.u256_to_uint256();

        amounts_left = amounts_left.sub(amounts_in)?;
        lb_token::mint(deps.storage, &to, id, shares)?;

        ids.push(id);
        amounts.push(amounts_in_to_bin);
        liquidity_minted.push(shares);
    }

    let amounts_added = amounts_received.sub(amounts_left)?;
    let reserves = RESERVES.load(deps.storage)?.add(amounts_added)?;
    RESERVES.save(deps.storage, &reserves)?;

    events.push(Event::transfer_batch(
        &info.sender,
        None,
        Some(&to),
        &ids,
        &liquidity_minted,
    ));
    events.push(Event::deposited_to_bins(&info.sender, &to, &ids, &amounts));

    let after_hook = hooks::notify(
        &HOOKS_PARAMETERS.load(deps.storage)?,
        hooks::AFTER_MINT,
        || lb_hooks::ExecuteMsg::AfterMint {
            sender: info.sender.to_string(),
            to: to.to_string(),
            liquidity_configs: liquidity_configs.into_iter().map(|c| c.0).collect(),
            amounts_in: amounts_added,
        },
    )?;

    let response = Response::new()
        .set_data(to_binary(&MintResponse {
            amounts_received,
            amounts_left,
            liquidity_minted,
        })?)
        .add_events(events);

    Ok(pay_out(deps.storage, &env, response, amounts_left, &refund_to)?.add_messages(after_hook))
}

/// Helper function to update a bin during minting.
///
/// # Arguments
///
/// * `bin_step` - The bin step of the pair
/// * `id` - The id of the bin
/// * `max_amounts_in_to_bin` - The maximum amounts in to the bin
/// * `parameters` - The parameters of the pair
///
/// # Returns
///
/// * `shares` - The amount of shares minted
/// * `amounts_in` - The amounts in
/// * `amounts_in_to_bin` - The amounts in to the bin, which is less if the protocol gets a part of the composition fee
fn update_bin(
    storage: &mut dyn Storage,
    env: &Env,
    info: &MessageInfo,
    events: &mut Vec<Event>,
    bin_step: u16,
    id: u32,
    max_amounts_in_to_bin: Bytes32,
    mut parameters: PairParameters,
) -> Result<(U256, Bytes32, Bytes32)> {
    let active_id = parameters.get_active_id();
    let bin_reserves = BINS.get(storage, &id).unwrap_or_default();

    let price = PriceHelper::get_price_from_id(id, bin_step)?;
    let supply = lb_token::total_supply(storage, id).uint256_to_u256();

    let (mut shares, amounts_in) =
        bin_reserves.get_shares_and_effective_amounts_in(max_amounts_in_to_bin, price, supply)?;
    let mut amounts_in_to_bin = amounts_in;

    if id == active_id {
        let now = env.block.time.seconds();
        parameters.update_volatility_parameters(id, now)?;

        // There is a fee if the deposit has another composition than the bin, since that is an
        // implicit swap.
        let fees =
            bin_reserves.get_composition_fees(parameters, bin_step, amounts_in, supply, shares)?;

        if fees != ZERO {
            let user_liquidity = amounts_in.sub(fees)?.get_liquidity(price)?;
            let protocol_c_fees =
                fees.scalar_mul_div_basis_point_round_down(parameters.get_protocol_share().into())?;

            if protocol_c_fees != ZERO {
                amounts_in_to_bin = amounts_in_to_bin.sub(protocol_c_fees)?;
                let protocol_fees = PROTOCOL_FEES.load(storage)?.add(protocol_c_fees)?;
                PROTOCOL_FEES.save(storage, &protocol_fees)?;
            }

            let bin_liquidity = bin_reserves
                .add(fees.sub(protocol_c_fees)?)?
                .get_liquidity(price)?;
            shares = user_liquidity.mul_div_round_down(supply, bin_liquidity)?;

            parameters = ORACLE.update_oracle(storage, now, parameters, id)?;
            PARAMETERS.save(storage, &parameters)?;

            events.push(Event::composition_fees(
                &info.sender,
                id,
                &fees,
                &protocol_c_fees,
            ));
        }
    } else {
        amounts_in.verify_amounts(active_id, id)?;
    }

    if shares == 0 || amounts_in_to_bin == ZERO {
        return Err(Error::ZeroShares { id });
    }

    if supply == 0 {
        TREE.add(storage, id)?;
    }

    BINS.insert(storage, &id, &bin_reserves.add(amounts_in_to_bin)?)?;

    Ok((shares, amounts_in, amounts_in_to_bin))
}

/// Burn Liquidity Book (LB) tokens and withdraw tokens from the pool.
///
/// The caller must be `from`, or somebody that `from` has approved.
///
/// # Arguments
///
/// * `from` - The address that will burn the LB tokens
/// * `to` - The address that will receive the tokens
/// * `ids` - The ids of the bins from which to withdraw
/// * `amounts_to_burn` - The amounts of LB tokens to burn for each bin
///
/// # Returns
///
/// * `amounts` - The amounts of token X and token Y received by the user
fn burn(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    from: String,
    to: String,
    ids: Vec<u32>,
    amounts_to_burn: Vec<Uint256>,
) -> Result<Response> {
    let from = deps.api.addr_validate(&from)?;
    lb_token::check_approval(deps.storage, &from, &info.sender)?;

    let to = validate_recipient(deps.as_ref(), &env, &to)?;

    if ids.is_empty() || ids.len() != amounts_to_burn.len() {
        return Err(Error::InvalidInput);
    }

    let mut amounts = Vec::with_capacity(ids.len());
    let mut amounts_out = ZERO;

    for (id, amount_to_burn) in ids.iter().copied().zip(amounts_to_burn.iter().copied()) {
        if amount_to_burn.is_zero() {
            return Err(Error::ZeroAmount { id });
        }

        let bin_reserves = BINS.get(deps.storage, &id).unwrap_or_default();
        let supply = lb_token::total_supply(deps.storage, id);

        lb_token::burn(deps.storage, &from, id, amount_to_burn)?;

        let amounts_out_from_bin = bin_reserves
            .get_amount_out_of_bin(amount_to_burn.uint256_to_u256(), supply.uint256_to_u256())?;

        if amounts_out_from_bin == ZERO {
            return Err(Error::ZeroAmountsOut {
                id,
                amount_to_burn,
                total_supply: supply,
            });
        }

        if supply == amount_to_burn {
            TREE.remove(deps.storage, id)?;
        }

        BINS.insert(deps.storage, &id, &bin_reserves.sub(amounts_out_from_bin)?)?;
        amounts.push(amounts_out_from_bin);
        amounts_out = amounts_out.add(amounts_out_from_bin)?;
    }

    let reserves = RESERVES.load(deps.storage)?.sub(amounts_out)?;
    RESERVES.save(deps.storage, &reserves)?;

    let events = [
        Event::transfer_batch(&info.sender, Some(&from), None, &ids, &amounts_to_burn),
        Event::withdrawn_from_bins(&info.sender, &to, &ids, &amounts),
    ];

    let after_hook = hooks::notify(
        &HOOKS_PARAMETERS.load(deps.storage)?,
        hooks::AFTER_BURN,
        || lb_hooks::ExecuteMsg::AfterBurn {
            sender: info.sender.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            ids,
            amounts_to_burn,
        },
    )?;

    let response = Response::new()
        .set_data(to_binary(&BurnResponse { amounts })?)
        .add_events(events);

    Ok(pay_out(deps.storage, &env, response, amounts_out, &to)?.add_messages(after_hook))
}

/// Transfers liquidity to somebody else.
///
/// The caller must be `from`, or somebody that `from` has approved.
fn batch_transfer_from(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    from: String,
    to: String,
    ids: Vec<u32>,
    amounts: Vec<Uint256>,
) -> Result<Response> {
    let from = deps.api.addr_validate(&from)?;
    lb_token::check_approval(deps.storage, &from, &info.sender)?;

    let to = deps.api.addr_validate(&to)?;
    if to == env.contract.address {
        return Err(lb_token::Error::AddressThis.into());
    }

    lb_token::batch_transfer(deps.storage, &from, &to, &ids, &amounts)?;

    let event = Event::transfer_batch(&info.sender, Some(&from), Some(&to), &ids, &amounts);

    let after_hook = hooks::notify(
        &HOOKS_PARAMETERS.load(deps.storage)?,
        hooks::AFTER_TRANSFER,
        || lb_hooks::ExecuteMsg::AfterBatchTransferFrom {
            sender: info.sender.to_string(),
            from: from.to_string(),
            to: to.to_string(),
            ids,
            amounts,
        },
    )?;

    Ok(Response::new().add_event(event).add_messages(after_hook))
}

/// Collect the protocol fees from the pool.
///
/// Can only be called by the fee recipient, which the factory knows.
///
/// # Returns
///
/// * `collected_protocol_fees` - The amounts of token X and token Y, as 32 bytes
pub fn collect_protocol_fees(deps: DepsMut, env: &Env, info: MessageInfo) -> Result<Response> {
    let recipient = FACTORY
        .load(deps.storage)?
        .get_fee_recipient(deps.querier)?;

    if info.sender != recipient {
        return Err(Error::OnlyProtocolFeeRecipient);
    }

    let protocol_fees = PROTOCOL_FEES.load(deps.storage)?;

    // Always leave 1 unit of each token behind, as joe-v2 does.
    let (x, y) = protocol_fees.decode();
    let ones = Bytes32::encode(x.min(1), y.min(1));
    let collected_protocol_fees = protocol_fees.sub(ones)?;

    let response = Response::new().set_data(collected_protocol_fees);
    if collected_protocol_fees == ZERO {
        return Ok(response);
    }

    let reserves = RESERVES.load(deps.storage)?.sub(collected_protocol_fees)?;
    RESERVES.save(deps.storage, &reserves)?;
    PROTOCOL_FEES.save(deps.storage, &ones)?;

    let response = response.add_event(Event::collected_protocol_fees(
        &info.sender,
        &collected_protocol_fees,
    ));

    pay_out(
        deps.storage,
        env,
        response,
        collected_protocol_fees,
        &info.sender,
    )
}

/// Increase the length of the oracle used by the pool.
///
/// # Arguments
///
/// * `new_length` - The new length of the oracle
pub fn increase_oracle_length(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    new_length: u16,
) -> Result<Response> {
    let mut parameters = PARAMETERS.load(deps.storage)?;

    let mut oracle_id = parameters.get_oracle_id();

    // activate the oracle if it is not active yet
    if oracle_id == 0 {
        oracle_id = 1;
        PARAMETERS.save(deps.storage, parameters.set_oracle_id(oracle_id))?;

        // The history starts now. An empty sample would be one from the year 1970, and the oracle
        // would answer for all the time since then, with the price of today.
        let first_sample = OracleSample::encode(0, 0, 0, 0, 0, env.block.time.seconds());
        ORACLE.set_sample(deps.storage, oracle_id, first_sample)?;
    }

    ORACLE.increase_length(deps.storage, oracle_id, new_length)?;

    let event = Event::oracle_length_increased(&info.sender, new_length);

    Ok(Response::new().add_event(event))
}

/// Sets the static fee parameters of the pool.
///
/// Can only be called by the factory.
///
/// # Arguments
///
/// * `base_factor` - The base factor of the static fee
/// * `filter_period` - The filter period of the static fee
/// * `decay_period` - The decay period of the static fee
/// * `reduction_factor` - The reduction factor of the static fee
/// * `variable_fee_control` - The variable fee control of the static fee
/// * `protocol_share` - The protocol share of the static fee
/// * `max_volatility_accumulator` - The max volatility accumulator of the static fee
pub fn set_static_fee_parameters(
    deps: DepsMut,
    info: MessageInfo,
    base_factor: u16,
    filter_period: u16,
    decay_period: u16,
    reduction_factor: u16,
    variable_fee_control: u32,
    protocol_share: u16,
    max_volatility_accumulator: u32,
) -> Result<Response> {
    only_factory(deps.as_ref(), &info.sender)?;

    let mut parameters = PARAMETERS.load(deps.storage)?;
    parameters.set_static_fee_parameters(
        base_factor,
        filter_period,
        decay_period,
        reduction_factor,
        variable_fee_control,
        protocol_share,
        max_volatility_accumulator,
    )?;
    validate_fee_parameters(&parameters, BIN_STEP.load(deps.storage)?)?;

    PARAMETERS.save(deps.storage, &parameters)?;

    let event = Event::static_fee_parameters_set(
        &info.sender,
        base_factor,
        filter_period,
        decay_period,
        reduction_factor,
        variable_fee_control,
        protocol_share,
        max_volatility_accumulator,
    );

    Ok(Response::new().add_event(event))
}

/// Forces the decay of the volatility reference variables.
///
/// Can only be called by the factory.
pub fn force_decay(deps: DepsMut, info: MessageInfo) -> Result<Response> {
    only_factory(deps.as_ref(), &info.sender)?;

    let mut parameters = PARAMETERS.load(deps.storage)?;
    parameters
        .update_id_reference()
        .update_volatility_reference()?;
    PARAMETERS.save(deps.storage, &parameters)?;

    let event = Event::forced_decay(
        &info.sender,
        parameters.get_id_reference(),
        parameters.get_volatility_reference(),
    );

    Ok(Response::new().add_event(event))
}

/// Replaces the code hashes of the tokens and of the factory, after somebody has replaced their code.
/// With an old one, the chain refuses all messages and queries of the pair.
///
/// Can only be called by the factory.
///
/// # Arguments
///
/// * `token_x_code_hash` - The code hash of token X
/// * `token_y_code_hash` - The code hash of token Y
/// * `factory_code_hash` - The code hash of the factory
pub fn update_code_hashes(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    token_x_code_hash: String,
    token_y_code_hash: String,
    factory_code_hash: String,
) -> Result<Response> {
    only_factory(deps.as_ref(), &info.sender)?;

    let mut factory = FACTORY.load(deps.storage)?;
    factory.0.code_hash = factory_code_hash;
    FACTORY.save(deps.storage, &factory)?;

    let mut response = Response::new();
    for (token, viewing_key, code_hash) in [
        (&TOKEN_X, &VIEWING_KEY_X, token_x_code_hash),
        (&TOKEN_Y, &VIEWING_KEY_Y, token_y_code_hash),
    ] {
        let mut contract = token
            .load(deps.storage)?
            .into_contract_info()
            .ok_or(Error::TokenNotSupported)?;
        // The other token may be broken. That must not stop the repair of this one.
        if contract.code_hash == code_hash {
            continue;
        }
        contract.code_hash = code_hash;
        response = response.add_event(Event::code_hash_updated(&contract));
        token.save(deps.storage, &TokenType::from(contract))?;

        // The chain refuses a wrong code hash, and then this fails.
        query_balance(deps.as_ref(), &env, token, viewing_key)?;
    }

    Ok(response)
}

/// Sets the hooks parameters of the pool, or removes the hooks.
///
/// Can only be called by the factory.
///
/// # Arguments
///
/// * `hooks_parameters` - The hooks contract and the calls that it wants to receive
/// * `on_hooks_set_data` - The data to be passed to the `OnHooksSet` message of the hooks contract
pub fn set_hooks_parameters(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    hooks_parameters: Option<HooksParameters>,
    on_hooks_set_data: Option<Binary>,
) -> Result<Response> {
    only_factory(deps.as_ref(), &info.sender)?;

    let mut response =
        Response::new().add_event(Event::hooks_parameters_set(&info.sender, &hooks_parameters));

    if let Some(hooks_parameters) = &hooks_parameters {
        if !hooks_parameters.is_valid() {
            return Err(Error::InvalidHooks);
        }

        let hooks = ILbHooks(ContractInfo {
            address: deps.api.addr_validate(&hooks_parameters.address)?,
            code_hash: hooks_parameters.code_hash.clone(),
        });

        // The hooks contract must be made for this pair.
        if hooks.get_lb_pair(deps.querier)?.address != env.contract.address {
            return Err(Error::InvalidHooks);
        }

        response =
            response.add_message(hooks_parameters.call(&lb_hooks::ExecuteMsg::OnHooksSet {
                hooks_parameters: hooks_parameters.clone(),
                on_hooks_set_data,
            })?);
    }

    HOOKS_PARAMETERS.save(deps.storage, &hooks_parameters)?;

    Ok(response)
}

/// Changes what users can do. See `ContractStatus`.
///
/// Can only be called by the owner of the factory.
pub fn set_contract_status(
    deps: DepsMut,
    info: MessageInfo,
    contract_status: ContractStatus,
) -> Result<Response> {
    only_factory_owner(deps.as_ref(), &info.sender)?;

    CONTRACT_STATUS.save(deps.storage, &contract_status)?;

    Ok(Response::new().add_event(
        Event::new("contract_status_set")
            .add_attribute_plaintext("contract_status", contract_status.to_string()),
    ))
}

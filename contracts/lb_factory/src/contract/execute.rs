//! All messages of the factory. `execute` in the parent module has already checked that the sender
//! is the owner, except for `create_lb_pair` and `accept_ownership`.

pub use super::helper::only_owner;
use super::{helper::*, state::*, CREATE_LB_PAIR_REPLY_ID, OFFSET_IS_PRESET_OPEN};
use crate::{Error, Result};
use cosmwasm_std::{
    to_binary, Binary, ContractInfo, DepsMut, Env, Event, MessageInfo, Response, SubMsg, WasmMsg,
};
use liquidity_book::{
    core::TokenType,
    interfaces::{
        lb_factory::*,
        lb_pair::{self, ILbPair, LbPair},
    },
    libraries::{hooks::HooksParameters, Encoded, PriceHelper},
};

/// Set the LbPair implementation details.
///
/// Needs to be called by the owner.
pub fn set_lb_pair_implementation(
    deps: DepsMut,
    new_lb_pair_implementation: Implementation,
) -> Result<Response> {
    let old_lb_pair_implementation = LB_PAIR_IMPLEMENTATION.load(deps.storage)?;
    if old_lb_pair_implementation == new_lb_pair_implementation {
        return Err(Error::SameImplementation {
            code_id: old_lb_pair_implementation.id,
        });
    }

    LB_PAIR_IMPLEMENTATION.save(deps.storage, &new_lb_pair_implementation)?;

    let event = Event::lb_pair_implementation_set(
        old_lb_pair_implementation.id,
        new_lb_pair_implementation.id,
    );

    Ok(Response::new().add_event(event))
}

/// Creates a liquidity bin LbPair for token_x and token_y.
///
/// Anybody can do this if the preset of the bin step is open, otherwise only the owner.
pub fn create_lb_pair(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    token_x: TokenType,
    token_y: TokenType,
    active_id: u32,
    bin_step: u16,
) -> Result<Response> {
    if CONTRACT_STATUS.load(deps.storage)? != ContractStatus::Active {
        return Err(Error::TransactionBlock);
    }

    let preset = PRESETS
        .get(deps.storage, &bin_step)
        .ok_or(Error::BinStepHasNoPreset { bin_step })?;

    let is_owner = info.sender == OWNER.load(deps.storage)?;

    if !is_preset_open(&preset) && !is_owner {
        return Err(Error::PresetIsLockedForUsers {
            user: info.sender,
            bin_step,
        });
    }

    // the owner has checked the code hash of the quote asset, so use that one
    let token_y = quote_asset_whitelist()
        .get(deps.storage, &token_y.unique_key())
        .ok_or_else(|| Error::QuoteAssetNotWhitelisted {
            quote_asset: token_y.unique_key(),
        })?;
    let token_x: TokenType = token_x
        .validate_snip20(deps.api)?
        .ok_or(Error::TokenNotSupported)?
        .into();

    if token_x.unique_key() == token_y.unique_key() {
        return Err(Error::IdenticalAddresses {
            token: token_x.unique_key(),
        });
    }

    // safety check, making sure that the price can be calculated
    PriceHelper::get_price_from_id(active_id, bin_step)?;

    if find_lb_pair(deps.as_ref(), &token_x, &token_y, bin_step).is_some() {
        return Err(Error::LbPairAlreadyExists {
            token_x: token_x.unique_key(),
            token_y: token_y.unique_key(),
            bin_step,
        });
    }

    let implementation = LB_PAIR_IMPLEMENTATION.load(deps.storage)?;
    if implementation == Implementation::empty() {
        return Err(Error::ImplementationNotSet);
    }

    EPHEMERAL_LB_PAIR.save(
        deps.storage,
        &EphemeralLbPair {
            token_x: token_x.clone(),
            token_y: token_y.clone(),
            bin_step,
            code_hash: implementation.code_hash.clone(),
            created_by_owner: is_owner,
        },
    )?;

    let msg = WasmMsg::Instantiate {
        code_id: implementation.id,
        code_hash: implementation.code_hash,
        label: format!(
            "{}-{}-{}-pair-{}-{}-{}",
            token_x.unique_key(),
            token_y.unique_key(),
            bin_step,
            env.contract.address,
            implementation.id,
            random_suffix(&env)?,
        ),
        msg: to_binary(&lb_pair::InstantiateMsg {
            factory: env.contract,
            token_x,
            token_y,
            bin_step,
            pair_parameters: decode_fee_parameters(&preset),
            active_id,
        })?,
        funds: vec![],
        // nobody can replace the code of a pair
        admin: None,
    };

    Ok(Response::new().add_submessage(SubMsg::reply_on_success(msg, CREATE_LB_PAIR_REPLY_ID)))
}

/// Adds the new LbPair to the registry, after it has reported its address.
pub fn register_lb_pair(deps: DepsMut, reply_data: Binary) -> Result<Response> {
    let address = deps
        .api
        .addr_validate(&String::from_utf8(reply_data.to_vec())?)?;
    let EphemeralLbPair {
        token_x,
        token_y,
        bin_step,
        code_hash,
        created_by_owner,
    } = EPHEMERAL_LB_PAIR.load(deps.storage)?;
    EPHEMERAL_LB_PAIR.remove(deps.storage);

    let event = |pid| {
        Event::lb_pair_created(
            token_x.unique_key(),
            token_y.unique_key(),
            bin_step,
            address.to_string(),
            pid,
        )
    };

    let lb_pair = LbPair {
        token_x: token_x.clone(),
        token_y: token_y.clone(),
        bin_step,
        contract: ContractInfo {
            address: address.clone(),
            code_hash,
        },
    };

    let pairs = all_lb_pairs();
    let event = event(pairs.get_len(deps.storage)?);
    pairs.push(deps.storage, &lb_pair)?;

    let (key_a, key_b) = sorted_keys(&token_x, &token_y);

    LB_PAIRS_INFO.insert(
        deps.storage,
        &(key_a.clone(), key_b.clone(), bin_step),
        &LbPairInformation {
            bin_step,
            lb_pair: lb_pair.clone(),
            created_by_owner,
            ignored_for_routing: false,
        },
    )?;

    let tokens = (key_a, key_b);
    let mut bin_steps = AVAILABLE_LB_PAIR_BIN_STEPS
        .get(deps.storage, &tokens)
        .unwrap_or_default();
    bin_steps.insert(bin_step);
    AVAILABLE_LB_PAIR_BIN_STEPS.insert(deps.storage, &tokens, &bin_steps)?;

    Ok(Response::default()
        .set_data(to_binary(&lb_pair)?)
        .add_event(event))
}

/// Function to set whether the pair is ignored or not for routing. The quoter does not suggest pairs
/// that are ignored, but whoever names one in a path can still use it. To stop a pair, use the
/// `SetContractStatus` message of the pair.
/// Needs to be called by the owner.
///
/// Reverts if:
/// - The pair doesn't exist
/// - The ignored state is already in the same state
pub fn set_lb_pair_ignored(
    deps: DepsMut,
    token_x: TokenType,
    token_y: TokenType,
    bin_step: u16,
    ignored: bool,
) -> Result<Response> {
    let mut pair_information = get_lb_pair(deps.as_ref(), &token_x, &token_y, bin_step)?;

    if pair_information.ignored_for_routing == ignored {
        return Err(Error::LbPairIgnoredIsAlreadyInTheSameState);
    }

    pair_information.ignored_for_routing = ignored;

    let (key_a, key_b) = sorted_keys(&token_x, &token_y);
    LB_PAIRS_INFO.insert(deps.storage, &(key_a, key_b, bin_step), &pair_information)?;

    let event = Event::lb_pair_ignored_state_changed(
        pair_information.lb_pair.contract.address.to_string(),
        ignored,
    );

    Ok(Response::new().add_event(event))
}

/// Sets the preset parameters of a bin step
/// Needs to be called by the owner.
///
/// Reverts if:
/// - The binStep is lower than the minimum bin step
/// - A pair would refuse the parameters, because the fee can become too high or everything is zero
///
/// # Arguments
///
/// * `bin_step` - The bin step in basis point, used to calculate the price
/// * `parameters.base_factor` - The base factor, used to calculate the base fee, baseFee = baseFactor * binStep
/// * `parameters.filter_period` - The period where the accumulator value is untouched, prevent spam
/// * `parameters.decay_period` - The period where the accumulator value is decayed, by the reduction factor
/// * `parameters.reduction_factor` - The reduction factor, used to calculate the reduction of the accumulator
/// * `parameters.variable_fee_control` - The variable fee control, used to control the variable fee, can be 0 to disable it
/// * `parameters.protocol_share` - The share of the fees received by the protocol
/// * `parameters.max_volatility_accumulator` - The max value of the volatility accumulator
/// * `is_open` - Whether the preset is open or not to be used by users
pub fn set_preset(
    deps: DepsMut,
    bin_step: u16,
    parameters: StaticFeeParameters,
    is_open: bool,
) -> Result<Response> {
    let mut preset = encode_fee_parameters(bin_step, &parameters)?;
    preset.0.set_bool(is_open, OFFSET_IS_PRESET_OPEN);

    preset_bin_steps().insert(deps.storage, &bin_step)?;
    PRESETS.insert(deps.storage, &bin_step, &preset)?;

    let event = Event::preset_set(
        bin_step,
        parameters.base_factor,
        parameters.filter_period,
        parameters.decay_period,
        parameters.reduction_factor,
        parameters.variable_fee_control,
        parameters.protocol_share,
        parameters.max_volatility_accumulator,
    );

    Ok(Response::new()
        .add_event(event)
        .add_event(Event::preset_open_state_changed(bin_step, is_open)))
}

/// Sets if the preset is open or not to be used by users.
/// Needs to be called by the owner.
pub fn set_preset_open_state(deps: DepsMut, bin_step: u16, is_open: bool) -> Result<Response> {
    let mut preset = PRESETS
        .get(deps.storage, &bin_step)
        .ok_or(Error::BinStepHasNoPreset { bin_step })?;

    if is_preset_open(&preset) == is_open {
        return Err(Error::PresetOpenStateIsAlreadyInTheSameState);
    }

    preset.0.set_bool(is_open, OFFSET_IS_PRESET_OPEN);
    PRESETS.insert(deps.storage, &bin_step, &preset)?;

    let event = Event::preset_open_state_changed(bin_step, is_open);

    Ok(Response::new().add_event(event))
}

/// Remove the preset linked to a bin step.
/// Needs to be called by the owner.
pub fn remove_preset(deps: DepsMut, bin_step: u16) -> Result<Response> {
    if !PRESETS.contains(deps.storage, &bin_step) {
        return Err(Error::BinStepHasNoPreset { bin_step });
    }

    PRESETS.remove(deps.storage, &bin_step)?;
    preset_bin_steps().remove(deps.storage, &bin_step)?;

    let event = Event::preset_removed(bin_step);

    Ok(Response::new().add_event(event))
}

/// Function to set the fee parameters of a LbPair.
/// Needs to be called by the owner.
///
/// The arguments have the same meaning as in `set_preset`.
pub fn set_fee_parameters_on_pair(
    deps: DepsMut,
    token_x: TokenType,
    token_y: TokenType,
    bin_step: u16,
    parameters: StaticFeeParameters,
) -> Result<Response> {
    let lb_pair = get_lb_pair(deps.as_ref(), &token_x, &token_y, bin_step)?.lb_pair;

    let msg = ILbPair(lb_pair.contract).execute(&lb_pair::ExecuteMsg::SetStaticFeeParameters {
        base_factor: parameters.base_factor,
        filter_period: parameters.filter_period,
        decay_period: parameters.decay_period,
        reduction_factor: parameters.reduction_factor,
        variable_fee_control: parameters.variable_fee_control,
        protocol_share: parameters.protocol_share,
        max_volatility_accumulator: parameters.max_volatility_accumulator,
    })?;

    Ok(Response::new().add_message(msg))
}

/// Function to set the hooks parameters of a pair.
/// Needs to be called by the owner.
///
/// Reverts if:
/// - The pair doesn't exist
/// - The hooks is an invalid address, the hooks flags are all false or have no meaning
pub fn set_lb_hooks_parameters_on_pair(
    deps: DepsMut,
    token_x: TokenType,
    token_y: TokenType,
    bin_step: u16,
    hooks_parameters: HooksParameters,
    on_hooks_set_data: Option<Binary>,
) -> Result<Response> {
    if deps.api.addr_validate(&hooks_parameters.address).is_err()
        || hooks_parameters.flags == 0
        || !hooks_parameters.is_valid()
    {
        return Err(Error::InvalidHooksParameters);
    }

    set_hooks_on_pair(
        deps,
        token_x,
        token_y,
        bin_step,
        Some(hooks_parameters),
        on_hooks_set_data,
    )
}

/// Function to remove the hooks contract from the pair.
/// Needs to be called by the owner.
///
/// Reverts if:
/// - The pair doesn't exist
pub fn remove_lb_hooks_on_pair(
    deps: DepsMut,
    token_x: TokenType,
    token_y: TokenType,
    bin_step: u16,
) -> Result<Response> {
    set_hooks_on_pair(deps, token_x, token_y, bin_step, None, None)
}

/// Function to set the recipient of the fees. This address needs to be able to receive SNIP20s.
/// Needs to be called by the owner.
pub fn set_fee_recipient(deps: DepsMut, fee_recipient: String) -> Result<Response> {
    let fee_recipient = deps.api.addr_validate(&fee_recipient)?;

    let old_fee_recipient = FEE_RECIPIENT.load(deps.storage)?;
    if old_fee_recipient == fee_recipient {
        return Err(Error::SameFeeRecipient { fee_recipient });
    }

    FEE_RECIPIENT.save(deps.storage, &fee_recipient)?;

    let event = Event::fee_recipient_set(old_fee_recipient, fee_recipient);

    Ok(Response::new().add_event(event))
}

/// Function to add an asset to the whitelist of quote assets
/// Needs to be called by the owner.
pub fn add_quote_asset(deps: DepsMut, asset: TokenType) -> Result<Response> {
    let asset: TokenType = asset
        .validate_snip20(deps.api)?
        .ok_or(Error::TokenNotSupported)?
        .into();
    let quote_asset = asset.unique_key();

    let whitelist = quote_asset_whitelist();
    if whitelist.contains(deps.storage, &quote_asset) {
        return Err(Error::QuoteAssetAlreadyWhitelisted { quote_asset });
    }
    whitelist.insert(deps.storage, &quote_asset, &asset)?;

    Ok(Response::new().add_event(Event::quote_asset_added(quote_asset)))
}

/// Function to remove an asset from the whitelist of quote assets
/// Needs to be called by the owner.
pub fn remove_quote_asset(deps: DepsMut, asset: TokenType) -> Result<Response> {
    let quote_asset = asset.unique_key();

    let whitelist = quote_asset_whitelist();
    if !whitelist.contains(deps.storage, &quote_asset) {
        return Err(Error::QuoteAssetNotWhitelisted { quote_asset });
    }
    whitelist.remove(deps.storage, &quote_asset)?;

    Ok(Response::new().add_event(Event::quote_asset_removed(quote_asset)))
}

/// Function to force the decay of the volatility accumulator of a pair.
/// Needs to be called by the owner.
pub fn force_decay(deps: DepsMut, pair: LbPair) -> Result<Response> {
    let lb_pair = get_lb_pair(deps.as_ref(), &pair.token_x, &pair.token_y, pair.bin_step)?.lb_pair;

    let msg = ILbPair(lb_pair.contract).execute(&lb_pair::ExecuteMsg::ForceDecay {})?;

    Ok(Response::new().add_message(msg))
}

/// Tells a pair that the code of one of its tokens, or of the factory itself, was replaced.
/// Needs to be called by the owner.
///
/// The router gets the code hashes of the tokens from here, so the registry changes too.
///
/// Reverts if:
/// - The pair doesn't exist
/// - A new code hash is wrong
pub fn update_code_hashes_on_pair(
    deps: DepsMut,
    env: Env,
    token_a: TokenType,
    token_b: TokenType,
    bin_step: u16,
) -> Result<Response> {
    let mut information = get_lb_pair(deps.as_ref(), &token_a, &token_b, bin_step)?;
    let lb_pair = &mut information.lb_pair;

    let is_token_x = |token: &ContractInfo| token.address.as_str() == lb_pair.token_x.unique_key();
    let [token_a, token_b] = [token_a, token_b].map(|token| {
        token
            .validate_snip20(deps.api)?
            .ok_or(Error::TokenNotSupported)
    });
    let (token_x, token_y) = match (token_a?, token_b?) {
        (a, b) if is_token_x(&a) => (a, b),
        (a, b) => (b, a),
    };

    let msg =
        ILbPair(lb_pair.contract.clone()).execute(&lb_pair::ExecuteMsg::UpdateCodeHashes {
            token_x_code_hash: token_x.code_hash.clone(),
            token_y_code_hash: token_y.code_hash.clone(),
            factory_code_hash: env.contract.code_hash,
        })?;

    lb_pair.token_x = token_x.into();
    lb_pair.token_y = token_y.into();
    let (key_a, key_b) = sorted_keys(&lb_pair.token_x, &lb_pair.token_y);
    LB_PAIRS_INFO.insert(deps.storage, &(key_a, key_b, bin_step), &information)?;

    Ok(Response::new().add_message(msg))
}

/// Stops or allows the creation of pairs.
/// Needs to be called by the owner.
pub fn set_contract_status(deps: DepsMut, contract_status: ContractStatus) -> Result<Response> {
    CONTRACT_STATUS.save(deps.storage, &contract_status)?;

    Ok(Response::new().add_event(Event::contract_status_set(&contract_status)))
}

/// Offers the ownership to somebody. Nothing changes until they accept it, so a mistake in the
/// address does not lock everybody out.
/// Needs to be called by the owner.
pub fn transfer_ownership(deps: DepsMut, new_owner: String) -> Result<Response> {
    let new_owner = deps.api.addr_validate(&new_owner)?;
    PENDING_OWNER.save(deps.storage, &new_owner)?;

    let owner = OWNER.load(deps.storage)?;

    Ok(Response::new().add_event(Event::ownership_transfer_started(&owner, &new_owner)))
}

/// Completes the transfer of the ownership.
/// Needs to be called by the new owner.
pub fn accept_ownership(deps: DepsMut, info: MessageInfo) -> Result<Response> {
    if PENDING_OWNER.may_load(deps.storage)?.as_ref() != Some(&info.sender) {
        return Err(Error::OnlyPendingOwner);
    }

    let old_owner = OWNER.load(deps.storage)?;
    OWNER.save(deps.storage, &info.sender)?;
    PENDING_OWNER.remove(deps.storage);

    Ok(Response::new().add_event(Event::ownership_transferred(&old_owner, &info.sender)))
}

/// Internal function to set a hooks contract to the pair
fn set_hooks_on_pair(
    deps: DepsMut,
    token_x: TokenType,
    token_y: TokenType,
    bin_step: u16,
    hooks_parameters: Option<HooksParameters>,
    on_hooks_set_data: Option<Binary>,
) -> Result<Response> {
    let lb_pair = get_lb_pair(deps.as_ref(), &token_x, &token_y, bin_step)?.lb_pair;
    let lb_pair = ILbPair(lb_pair.contract);

    if lb_pair.get_lb_hooks_parameters(deps.querier)? == hooks_parameters {
        return Err(Error::SameHooksParameters(hooks_parameters));
    }

    let msg = lb_pair.execute(&lb_pair::ExecuteMsg::SetHooksParameters {
        hooks_parameters,
        on_hooks_set_data,
    })?;

    Ok(Response::new().add_message(msg))
}

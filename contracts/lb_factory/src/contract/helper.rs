use super::{LB_PAIRS_INFO, MIN_BIN_STEP, OFFSET_IS_PRESET_OPEN, OWNER};
use crate::{Error, Result};
use cosmwasm_std::{Addr, Deps, Env};
use liquidity_book::{
    core::TokenType,
    interfaces::lb_factory::{LbPairInformation, StaticFeeParameters},
    libraries::{constants::MAX_FEE, Encoded, PairParameters},
};
use secret_toolkit::crypto::ContractPrng;

pub fn only_owner(deps: Deps, sender: &Addr) -> Result<()> {
    if OWNER.load(deps.storage)? != *sender {
        return Err(Error::OnlyOwner);
    }
    Ok(())
}

pub fn is_preset_open(preset: &PairParameters) -> bool {
    preset.0.decode_bool(OFFSET_IS_PRESET_OPEN)
}

/// Encodes the parameters if a pair would accept them.
pub fn encode_fee_parameters(
    bin_step: u16,
    parameters: &StaticFeeParameters,
) -> Result<PairParameters> {
    if bin_step < MIN_BIN_STEP as u16 {
        return Err(Error::BinStepTooLow { bin_step });
    }

    let mut encoded = PairParameters::default();
    encoded.set_static_fee_parameters(
        parameters.base_factor,
        parameters.filter_period,
        parameters.decay_period,
        parameters.reduction_factor,
        parameters.variable_fee_control,
        parameters.protocol_share,
        parameters.max_volatility_accumulator,
    )?;

    if !encoded.has_static_fee_parameters() {
        return Err(Error::InvalidStaticFeeParameters);
    }
    if encoded.get_max_total_fee(bin_step)? > MAX_FEE {
        return Err(Error::MaxTotalFeeExceeded);
    }

    Ok(encoded)
}

pub fn decode_fee_parameters(parameters: &PairParameters) -> StaticFeeParameters {
    StaticFeeParameters {
        base_factor: parameters.get_base_factor(),
        filter_period: parameters.get_filter_period(),
        decay_period: parameters.get_decay_period(),
        reduction_factor: parameters.get_reduction_factor(),
        variable_fee_control: parameters.get_variable_fee_control(),
        protocol_share: parameters.get_protocol_share(),
        max_volatility_accumulator: parameters.get_max_volatility_accumulator(),
    }
}

/// Returns the LBPairInformation if it exists. The order of the tokens doesn't matter.
pub fn find_lb_pair(
    deps: Deps,
    token_x: &TokenType,
    token_y: &TokenType,
    bin_step: u16,
) -> Option<LbPairInformation> {
    let (key_a, key_b) = sorted_keys(token_x, token_y);
    LB_PAIRS_INFO.get(deps.storage, &(key_a, key_b, bin_step))
}

/// Like `find_lb_pair`, but it is an error if the pair does not exist.
pub fn get_lb_pair(
    deps: Deps,
    token_x: &TokenType,
    token_y: &TokenType,
    bin_step: u16,
) -> Result<LbPairInformation> {
    find_lb_pair(deps, token_x, token_y, bin_step).ok_or_else(|| Error::LbPairDoesNotExist {
        token_x: token_x.unique_key(),
        token_y: token_y.unique_key(),
        bin_step,
    })
}

/// The storage keys of 2 tokens in ascending order.
pub fn sorted_keys(token_a: &TokenType, token_b: &TokenType) -> (String, String) {
    let (key_a, key_b) = (token_a.unique_key(), token_b.unique_key());
    if key_a < key_b {
        (key_a, key_b)
    } else {
        (key_b, key_a)
    }
}

/// The last part of the label of a new pair.
///
/// The chain uses a label only once. Somebody who can guess it can block the pair, by giving the
/// label to a contract of their own.
pub fn random_suffix(env: &Env) -> Result<String> {
    let random = env.block.random.as_ref().ok_or(Error::MissingRandomness)?;
    let bytes = ContractPrng::new(random.as_slice(), b"pair_label").rand_bytes();
    let number = bytes[..8]
        .iter()
        .fold(0, |number, byte| (number << 8) | u64::from(*byte));
    Ok(format!("{number:016x}"))
}

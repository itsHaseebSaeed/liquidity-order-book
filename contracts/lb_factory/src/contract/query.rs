use super::{helper::*, state::*, MIN_BIN_STEP};
use crate::{Error, Result};
use cosmwasm_std::{Deps, StdResult};
use liquidity_book::{core::TokenType, interfaces::lb_factory::*};

/// Get the minimum bin step a pair can have.
pub fn get_min_bin_step() -> MinBinStepResponse {
    MinBinStepResponse {
        min_bin_step: MIN_BIN_STEP,
    }
}

/// Get the protocol fee recipient.
pub fn get_fee_recipient(deps: Deps) -> Result<FeeRecipientResponse> {
    Ok(FeeRecipientResponse {
        fee_recipient: FEE_RECIPIENT.load(deps.storage)?,
    })
}

/// Get the code ID and hash of the LbPair implementation.
pub fn get_lb_pair_implementation(deps: Deps) -> Result<LbPairImplementationResponse> {
    Ok(LbPairImplementationResponse {
        lb_pair_implementation: LB_PAIR_IMPLEMENTATION.load(deps.storage)?,
    })
}

/// Returns the number of LbPairs created.
pub fn get_number_of_lb_pairs(deps: Deps) -> Result<NumberOfLbPairsResponse> {
    Ok(NumberOfLbPairsResponse {
        lb_pair_number: all_lb_pairs().get_len(deps.storage)?,
    })
}

/// Returns the LbPair created at the given index.
pub fn get_lb_pair_at_index(deps: Deps, index: u32) -> Result<LbPairAtIndexResponse> {
    let pairs = all_lb_pairs();
    if index >= pairs.get_len(deps.storage)? {
        return Err(Error::IndexOutOfBounds { index });
    }

    // the list still has the first code hashes of the tokens
    let lb_pair = pairs.get_at(deps.storage, index)?;
    let lb_pair = get_lb_pair(deps, &lb_pair.token_x, &lb_pair.token_y, lb_pair.bin_step)?.lb_pair;

    Ok(LbPairAtIndexResponse { lb_pair })
}

/// Returns the number of quote assets whitelisted.
pub fn get_number_of_quote_assets(deps: Deps) -> Result<NumberOfQuoteAssetsResponse> {
    Ok(NumberOfQuoteAssetsResponse {
        number_of_quote_assets: quote_asset_whitelist().get_len(deps.storage)?,
    })
}

/// Returns the quote asset whitelisted at the given index.
///
/// The index of an asset can change when another one is removed.
pub fn get_quote_asset_at_index(deps: Deps, index: u32) -> Result<QuoteAssetAtIndexResponse> {
    let asset = quote_asset_whitelist()
        .iter(deps.storage)?
        .nth(index as usize)
        .ok_or(Error::IndexOutOfBounds { index })??
        .1;

    Ok(QuoteAssetAtIndexResponse { asset })
}

/// Returns whether a token is a quote asset (true) or not (false).
pub fn is_quote_asset(deps: Deps, token: TokenType) -> IsQuoteAssetResponse {
    IsQuoteAssetResponse {
        is_quote: quote_asset_whitelist().contains(deps.storage, &token.unique_key()),
    }
}

/// Returns the LbPairInformation. The order of the tokens doesn't matter.
pub fn get_lb_pair_information(
    deps: Deps,
    token_x: TokenType,
    token_y: TokenType,
    bin_step: u16,
) -> Result<LbPairInformationResponse> {
    Ok(LbPairInformationResponse {
        lb_pair_information: get_lb_pair(deps, &token_x, &token_y, bin_step)?,
    })
}

/// Returns the different parameters of the preset.
pub fn get_preset(deps: Deps, bin_step: u16) -> Result<PresetResponse> {
    let preset = PRESETS
        .get(deps.storage, &bin_step)
        .ok_or(Error::BinStepHasNoPreset { bin_step })?;

    Ok(PresetResponse {
        base_factor: preset.get_base_factor(),
        filter_period: preset.get_filter_period(),
        decay_period: preset.get_decay_period(),
        reduction_factor: preset.get_reduction_factor(),
        variable_fee_control: preset.get_variable_fee_control(),
        protocol_share: preset.get_protocol_share(),
        max_volatility_accumulator: preset.get_max_volatility_accumulator(),
        is_open: is_preset_open(&preset),
    })
}

/// Returns the list of available bin steps with a preset.
pub fn get_all_bin_steps(deps: Deps) -> Result<AllBinStepsResponse> {
    Ok(AllBinStepsResponse {
        bin_step_with_preset: bin_steps(deps)?,
    })
}

/// Returns the list of open bin steps.
pub fn get_open_bin_steps(deps: Deps) -> Result<OpenBinStepsResponse> {
    let mut open_bin_steps = bin_steps(deps)?;
    open_bin_steps.retain(|bin_step| {
        PRESETS
            .get(deps.storage, bin_step)
            .is_some_and(|preset| is_preset_open(&preset))
    });

    Ok(OpenBinStepsResponse { open_bin_steps })
}

/// Returns all the LbPair of a pair of tokens.
pub fn get_all_lb_pairs(deps: Deps, token_x: TokenType, token_y: TokenType) -> AllLbPairsResponse {
    let lb_pairs_available = AVAILABLE_LB_PAIR_BIN_STEPS
        .get(deps.storage, &sorted_keys(&token_x, &token_y))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|bin_step| find_lb_pair(deps, &token_x, &token_y, bin_step))
        .collect();

    AllLbPairsResponse { lb_pairs_available }
}

/// Returns who controls the factory, its pairs and the router.
pub fn get_owner(deps: Deps) -> Result<OwnerResponse> {
    Ok(OwnerResponse {
        owner: OWNER.load(deps.storage)?,
        pending_owner: PENDING_OWNER.may_load(deps.storage)?,
    })
}

pub fn get_contract_status(deps: Deps) -> Result<ContractStatusResponse> {
    Ok(ContractStatusResponse {
        contract_status: CONTRACT_STATUS.load(deps.storage)?,
    })
}

fn bin_steps(deps: Deps) -> StdResult<Vec<u16>> {
    let mut bin_steps = preset_bin_steps()
        .iter(deps.storage)?
        .collect::<StdResult<Vec<_>>>()?;
    bin_steps.sort_unstable();
    Ok(bin_steps)
}

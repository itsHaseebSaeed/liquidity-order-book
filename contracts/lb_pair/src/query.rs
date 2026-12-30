use crate::{
    helper::*,
    lb_token::{DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE},
    state::*,
    Error, Result,
};
use cosmwasm_std::{Deps, Env, Uint128, Uint256};
use ethnum::U256;
use liquidity_book::{
    interfaces::lb_pair::*,
    libraries::{
        bin_helper::BinError,
        constants::SCALE_OFFSET,
        math::{
            u24::U24,
            uint256_to_u256::{ConvertU256, ConvertUint256},
        },
        oracle_helper, BinHelper, Bytes32, FeeHelper, OracleMap, PackedUint128Math, PriceHelper,
        U256x256Math,
    },
};

/// Returns the Liquidity Book Factory.
pub fn get_factory(deps: Deps) -> Result<FactoryResponse> {
    Ok(FactoryResponse {
        factory: FACTORY.load(deps.storage)?.0.address,
    })
}

/// Returns the token X of the Liquidity Book Pair.
pub fn get_token_x(deps: Deps) -> Result<TokenXResponse> {
    Ok(TokenXResponse {
        token_x: TOKEN_X.load(deps.storage)?,
    })
}

/// Returns the token Y of the Liquidity Book Pair.
pub fn get_token_y(deps: Deps) -> Result<TokenYResponse> {
    Ok(TokenYResponse {
        token_y: TOKEN_Y.load(deps.storage)?,
    })
}

/// Returns the bin step of the Liquidity Book Pair.
///
/// The bin step is the increase in price between two consecutive bins, in basis points.
/// For example, a bin step of 1 means that the price of the next bin is 0.01% higher than the price of the previous bin.
pub fn get_bin_step(deps: Deps) -> Result<BinStepResponse> {
    Ok(BinStepResponse {
        bin_step: BIN_STEP.load(deps.storage)?,
    })
}

/// Returns the reserves of the Liquidity Book Pair.
///
/// This is the sum of the reserves of all bins, minus the protocol fees.
pub fn get_reserves(deps: Deps) -> Result<ReservesResponse> {
    let reserves = RESERVES.load(deps.storage)?;
    let protocol_fees = PROTOCOL_FEES.load(deps.storage)?;
    let (reserve_x, reserve_y) = reserves.sub(protocol_fees)?.decode();

    Ok(ReservesResponse {
        reserve_x: reserve_x.into(),
        reserve_y: reserve_y.into(),
    })
}

/// Returns the active id of the Liquidity Book Pair.
///
/// The active id is the id of the bin that is currently being used for swaps.
/// The price of the active bin is the price of the Liquidity Book Pair and can be calculated as follows:
/// `price = (1 + binStep / 10_000) ^ (activeId - 2^23)`
pub fn get_active_id(deps: Deps) -> Result<ActiveIdResponse> {
    let active_id = PARAMETERS.load(deps.storage)?.get_active_id();

    Ok(ActiveIdResponse { active_id })
}

/// Returns what users can do at the moment.
pub fn get_contract_status(deps: Deps) -> Result<ContractStatusResponse> {
    Ok(ContractStatusResponse {
        contract_status: CONTRACT_STATUS.load(deps.storage)?,
    })
}

/// Returns the reserves of a bin.
pub fn get_bin(deps: Deps, id: u32) -> BinResponse {
    let (bin_reserve_x, bin_reserve_y) = BINS.get(deps.storage, &id).unwrap_or_default().decode();

    BinResponse {
        bin_reserve_x: bin_reserve_x.into(),
        bin_reserve_y: bin_reserve_y.into(),
        bin_id: id,
    }
}

/// Returns the reserves of many bins.
pub fn get_bins(deps: Deps, ids: Vec<u32>) -> BinsResponse {
    BinsResponse(ids.into_iter().map(|id| get_bin(deps, id)).collect())
}

/// Lists the bins that have liquidity from low to high ids, in pages.
///
/// # Arguments
///
/// * `page` - How many pages to skip
/// * `page_size` - How many bins to return at most. The default is 10 and the maximum is 100
/// * `id` - Only list bins above this one
pub fn get_all_bins(
    deps: Deps,
    env: Env,
    page: Option<u32>,
    page_size: Option<u32>,
    id: Option<u32>,
) -> AllBinsResponse {
    let page_size = page_size.unwrap_or(DEFAULT_PAGE_SIZE).min(MAX_PAGE_SIZE);
    // `usize` is as small as `u32` on the chain
    let skip = page.unwrap_or(0).saturating_mul(page_size) as usize;

    // `false` looks for the next bin with a higher id
    let next = |id: &u32| Some(next_non_empty_bin(deps.storage, false, *id)).filter(is_bin);
    let start = Some(id.unwrap_or(0)).filter(|id| *id < U24::MAX);
    let mut ids = std::iter::successors(start.and_then(|id| next(&id)), next).skip(skip);

    let reserves: Vec<BinResponse> = ids
        .by_ref()
        .take(page_size as usize)
        .map(|id| get_bin(deps, id))
        .collect();
    let has_more = ids.next().is_some();

    AllBinsResponse {
        last_id: match reserves.last() {
            Some(bin) if has_more => bin.bin_id,
            _ => 0,
        },
        reserves,
        current_block_height: env.block.height,
    }
}

/// Returns the next non-empty bin.
///
/// The next non-empty bin is the bin with a lower (if swap_for_y is true) or higher (if swap_for_y is false)
/// id that has a non-zero reserve of token X or Y.
pub fn get_next_non_empty_bin(
    deps: Deps,
    swap_for_y: bool,
    id: u32,
) -> Result<NextNonEmptyBinResponse> {
    // the tree only looks at the lowest 24 bits
    if id > U24::MAX {
        return Err(Error::InvalidInput);
    }

    Ok(NextNonEmptyBinResponse {
        next_id: next_non_empty_bin(deps.storage, swap_for_y, id),
    })
}

/// The tree of bins answers with the lowest or the highest id if there are no more bins.
fn is_bin(id: &u32) -> bool {
    *id != 0 && *id != U24::MAX
}

/// Returns the protocol fees of the Liquidity Book Pair.
pub fn get_protocol_fees(deps: Deps) -> Result<ProtocolFeesResponse> {
    let (protocol_fee_x, protocol_fee_y) = PROTOCOL_FEES.load(deps.storage)?.decode();

    Ok(ProtocolFeesResponse {
        protocol_fee_x: protocol_fee_x.into(),
        protocol_fee_y: protocol_fee_y.into(),
    })
}

/// Returns the static fee parameters of the Liquidity Book Pair.
pub fn get_static_fee_parameters(deps: Deps) -> Result<StaticFeeParametersResponse> {
    let parameters = PARAMETERS.load(deps.storage)?;

    Ok(StaticFeeParametersResponse {
        base_factor: parameters.get_base_factor(),
        filter_period: parameters.get_filter_period(),
        decay_period: parameters.get_decay_period(),
        reduction_factor: parameters.get_reduction_factor(),
        variable_fee_control: parameters.get_variable_fee_control(),
        protocol_share: parameters.get_protocol_share(),
        max_volatility_accumulator: parameters.get_max_volatility_accumulator(),
    })
}

/// Gets the hooks parameters of the Liquidity Book Pair.
pub fn get_lb_hooks_parameters(deps: Deps) -> Result<LbHooksParametersResponse> {
    Ok(LbHooksParametersResponse {
        hooks_parameters: HOOKS_PARAMETERS.load(deps.storage)?,
    })
}

/// Returns the variable fee parameters of the Liquidity Book Pair.
pub fn get_variable_fee_parameters(deps: Deps) -> Result<VariableFeeParametersResponse> {
    let parameters = PARAMETERS.load(deps.storage)?;

    Ok(VariableFeeParametersResponse {
        volatility_accumulator: parameters.get_volatility_accumulator(),
        volatility_reference: parameters.get_volatility_reference(),
        id_reference: parameters.get_id_reference(),
        time_of_last_update: parameters.get_time_of_last_update(),
    })
}

/// Returns the oracle parameters of the Liquidity Book Pair.
pub fn get_oracle_params(deps: Deps) -> Result<OracleParametersResponse> {
    let parameters = PARAMETERS.load(deps.storage)?;

    let sample_lifetime = oracle_helper::MAX_SAMPLE_LIFETIME;

    let oracle_id = parameters.get_oracle_id();

    if oracle_id > 0 {
        let (mut sample, mut active_size) =
            ORACLE.get_active_sample_and_size(deps.storage, oracle_id)?;

        let size = sample.get_oracle_length();
        let last_updated = sample.get_sample_last_update();

        if last_updated == 0 {
            active_size = 0;
        }

        let mut first_timestamp = 0u64;

        if active_size > 0 {
            sample = ORACLE.get_sample(deps.storage, 1 + (oracle_id % active_size))?;
            first_timestamp = sample.get_sample_last_update();
        }

        Ok(OracleParametersResponse {
            sample_lifetime,
            size,
            active_size,
            last_updated,
            first_timestamp,
        })
    } else {
        Ok(OracleParametersResponse {
            sample_lifetime,
            ..Default::default()
        })
    }
}

/// Returns the cumulative values of the Liquidity Book Pair at a given timestamp.
pub fn get_oracle_sample_at(
    deps: Deps,
    env: Env,
    lookup_timestamp: u64,
) -> Result<OracleSampleAtResponse> {
    let mut parameters = PARAMETERS.load(deps.storage)?;

    let oracle_id = parameters.get_oracle_id();

    if oracle_id == 0 || lookup_timestamp > env.block.time.seconds() {
        return Ok(OracleSampleAtResponse {
            sample: OracleSampleResponse {
                cumulative_id: 0,
                cumulative_volatility: 0,
                cumulative_bin_crossed: 0,
            },
        });
    }

    let (time_of_last_update, mut cumulative_id, mut cumulative_volatility, cumulative_bin_crossed) =
        ORACLE.get_sample_at(deps.storage, oracle_id, lookup_timestamp)?;

    if time_of_last_update < lookup_timestamp {
        parameters.update_volatility_parameters(parameters.get_active_id(), lookup_timestamp)?;

        let delta_time = lookup_timestamp - time_of_last_update;

        cumulative_id += parameters.get_active_id() as u64 * delta_time;
        cumulative_volatility += parameters.get_volatility_accumulator() as u64 * delta_time;
    }

    Ok(OracleSampleAtResponse {
        sample: OracleSampleResponse {
            cumulative_id,
            cumulative_volatility,
            cumulative_bin_crossed,
        },
    })
}

/// Returns the price corresponding to the given id, as a 128.128-binary fixed-point number.
///
/// This is the trusted source of price information, always trust this rather than get_id_from_price.
pub fn get_price_from_id(deps: Deps, id: u32) -> Result<PriceFromIdResponse> {
    let bin_step = BIN_STEP.load(deps.storage)?;
    let price = PriceHelper::get_price_from_id(id, bin_step)?.u256_to_uint256();

    Ok(PriceFromIdResponse { price })
}

/// Returns the id corresponding to the given price.
///
/// The id may be inaccurate due to rounding issues, always trust get_price_from_id rather than query_id_from_price.
pub fn get_id_from_price(deps: Deps, price: Uint256) -> Result<IdFromPriceResponse> {
    let bin_step = BIN_STEP.load(deps.storage)?;
    let id = PriceHelper::get_id_from_price(price.uint256_to_u256(), bin_step)?;

    Ok(IdFromPriceResponse { id })
}

/// Simulates a swap in.
///
/// # Note
///
/// If `amount_out_left` is greater than zero, the swap in is not possible,
/// and the maximum amount that can be swapped from `amountIn` is `amountOut - amountOutLeft`.
///
/// # Arguments
///
/// * `amount_out` - The amount of token X or Y to swap in
/// * `swap_for_y` - Whether the swap is for token Y (true) or token X (false)
///
/// # Returns
/// * `amount_in` - The amount of token X or Y that can be swapped in, including the fee
/// * `amount_out_left` - The amount of token Y or X that cannot be swapped out
/// * `fee` - The fee of the swap
pub fn get_swap_in(
    deps: Deps,
    env: Env,
    amount_out: u128,
    swap_for_y: bool,
) -> Result<SwapInResponse> {
    let mut amount_in = 0u128;
    let mut amount_out_left = amount_out;
    let mut fee = 0u128;

    let bin_step = BIN_STEP.load(deps.storage)?;

    let mut parameters = PARAMETERS.load(deps.storage)?;

    let mut id = parameters.get_active_id();

    parameters.update_references(env.block.time.seconds())?;

    loop {
        let bin_reserves = BINS
            .get(deps.storage, &id)
            .unwrap_or_default()
            .decode_alt(!swap_for_y);

        if bin_reserves > 0 {
            let price = PriceHelper::get_price_from_id(id, bin_step)?;

            let amount_out_of_bin = bin_reserves.min(amount_out_left);

            parameters.update_volatility_accumulator(id)?;

            let amount_in_without_fee = if swap_for_y {
                U256::from(amount_out_of_bin).shift_div_round_up(SCALE_OFFSET, price)?
            } else {
                U256::from(amount_out_of_bin).mul_shift_round_up(price, SCALE_OFFSET)?
            };
            // `as_u128` would cut off the top and make the price look low
            let amount_in_without_fee =
                u128::try_from(amount_in_without_fee).map_err(|_| BinError::AmountOverflow)?;

            let total_fee = parameters.get_total_fee(bin_step)?;
            let fee_amount = amount_in_without_fee.get_fee_amount(total_fee)?;

            amount_in = add(amount_in, add(amount_in_without_fee, fee_amount)?)?;
            amount_out_left -= amount_out_of_bin;

            fee += fee_amount;
        }

        if amount_out_left == 0 {
            break;
        } else {
            let next_id = next_non_empty_bin(deps.storage, swap_for_y, id);

            if !is_bin(&next_id) {
                break;
            }

            id = next_id;
        }
    }

    Ok(SwapInResponse {
        amount_in: Uint128::from(amount_in),
        amount_out_left: Uint128::from(amount_out_left),
        fee: Uint128::from(fee),
    })
}

/// Simulates a swap out.
///
/// # Note
///
/// If amount_in_left is greater than zero, the swap out is not possible,
/// and the maximum amount that can be swapped is `amount_in - amount_in_left` for `amount_out`.
///
/// # Arguments
///
/// * `amount_in` - The amount of token X or Y to swap in
/// * `swap_for_y` - Whether the swap is for token Y (true) or token X (false)
///
/// # Returns
/// * `amount_in_left` - The amount of token X or Y that cannot be swapped in
/// * `amount_out` - The amount of token Y or X that can be swapped out
/// * `fee` - The fee of the swap
pub fn get_swap_out(
    deps: Deps,
    env: Env,
    amount_in: u128,
    swap_for_y: bool,
) -> Result<SwapOutResponse> {
    let mut amounts_in_left = Bytes32::encode_alt(amount_in, swap_for_y);
    let mut amounts_out = 0u128;
    let mut fee = 0u128;

    let bin_step = BIN_STEP.load(deps.storage)?;

    let mut parameters = PARAMETERS.load(deps.storage)?;

    let mut id = parameters.get_active_id();

    parameters.update_references(env.block.time.seconds())?;

    loop {
        let bin_reserves = BINS.get(deps.storage, &id).unwrap_or_default();
        if !bin_reserves.is_empty(!swap_for_y) {
            parameters.update_volatility_accumulator(id)?;

            let (amounts_in_with_fees, amounts_out_of_bin, total_fees) =
                bin_reserves.get_amounts(parameters, bin_step, swap_for_y, id, amounts_in_left)?;

            if amounts_in_with_fees > [0u8; 32] {
                amounts_in_left = amounts_in_left.sub(amounts_in_with_fees)?;
                amounts_out = add(amounts_out, amounts_out_of_bin.decode_alt(!swap_for_y))?;
                fee += total_fees.decode_alt(swap_for_y);
            }
        }

        if amounts_in_left == [0u8; 32] {
            break;
        } else {
            let next_id = next_non_empty_bin(deps.storage, swap_for_y, id);

            if !is_bin(&next_id) {
                break;
            }

            id = next_id;
        }
    }

    let amount_in_left = Bytes32::decode_alt(&amounts_in_left, swap_for_y);

    Ok(SwapOutResponse {
        amount_in_left: Uint128::from(amount_in_left),
        amount_out: Uint128::from(amounts_out),
        fee: Uint128::from(fee),
    })
}

fn add(a: u128, b: u128) -> Result<u128> {
    a.checked_add(b).ok_or(BinError::AmountOverflow.into())
}

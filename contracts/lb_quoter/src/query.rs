use crate::{state::FACTORY_V2_2, Error, Result};
use cosmwasm_std::{ContractInfo, Deps, StdResult, Uint128};
use ethnum::U256;
use liquidity_book::{
    core::TokenType,
    interfaces::{
        lb_factory::ILbFactory,
        lb_pair::{ContractStatus, ILbPair},
        lb_quoter::Quote,
        lb_router::Version,
    },
    libraries::{constants::SCALE_OFFSET, PriceHelper, U256x256Math},
};

const PRECISION: u128 = 1_000_000_000_000_000_000;

/// A pair that can do one of the swaps on the route.
struct Candidate {
    pair: ContractInfo,
    bin_step: u16,
    /// What goes in or what comes out, whichever the user did not choose.
    amount: Uint128,
    virtual_amount: Uint128,
    /// The fee as a part of the amount in.
    fee: Uint128,
}

/// Finds the best path given a list of tokens and the input amount wanted from the swap
///
/// # Arguments
///
/// * `route` - List of the tokens to go through
/// * `amount_in` - Swap amount in
pub fn find_best_path_from_amount_in(
    deps: Deps,
    route: Vec<TokenType>,
    amount_in: Uint128,
) -> Result<Quote> {
    let mut quote = empty_quote(route)?;
    quote.amounts.push(amount_in);
    quote.virtual_amounts_without_slippage.push(amount_in);

    for i in 0..quote.route.len() - 1 {
        let (amount_in, virtual_in) = (quote.amounts[i], quote.virtual_amounts_without_slippage[i]);

        let best = candidates(
            deps,
            &quote.route[i],
            &quote.route[i + 1],
            |pair, bin_step, swap_for_y| {
                let swap = pair
                    .get_swap_out(deps.querier, amount_in, swap_for_y)
                    .ok()?;
                if !swap.amount_in_left.is_zero() || swap.amount_out.is_zero() {
                    return None;
                }
                let price = current_price(deps, pair, bin_step)?;
                Some(Candidate {
                    pair: pair.0.clone(),
                    bin_step,
                    amount: swap.amount_out,
                    virtual_amount: convert(
                        virtual_in.saturating_sub(swap.fee),
                        price,
                        swap_for_y,
                    )?,
                    fee: share(swap.fee, amount_in)?,
                })
            },
        )?
        .into_iter()
        // `min_by_key` returns the first one if there are several
        .min_by_key(|candidate| std::cmp::Reverse(candidate.amount));

        let best = best.ok_or_else(|| no_route(&quote.route, i))?;
        quote.amounts.push(best.amount);
        quote
            .virtual_amounts_without_slippage
            .push(best.virtual_amount);
        quote.pairs.push(best.pair);
        quote.bin_steps.push(best.bin_step);
        quote.fees.push(best.fee);
    }

    Ok(quote)
}

/// Finds the best path given a list of tokens and the output amount wanted from the swap
///
/// # Arguments
///
/// * `route` - List of the tokens to go through
/// * `amount_out` - Swap amount out
pub fn find_best_path_from_amount_out(
    deps: Deps,
    route: Vec<TokenType>,
    amount_out: Uint128,
) -> Result<Quote> {
    // This goes from the last token to the first, so everything is in reverse until the end.
    let mut quote = empty_quote(route)?;
    let (mut amount, mut virtual_amount) = (amount_out, amount_out);
    quote.amounts.push(amount);
    quote.virtual_amounts_without_slippage.push(virtual_amount);

    for i in (0..quote.route.len() - 1).rev() {
        let best = candidates(
            deps,
            &quote.route[i],
            &quote.route[i + 1],
            |pair, bin_step, swap_for_y| {
                let swap = pair.get_swap_in(deps.querier, amount, swap_for_y).ok()?;
                if !swap.amount_out_left.is_zero() || swap.amount_in.is_zero() {
                    return None;
                }
                let price = current_price(deps, pair, bin_step)?;
                Some(Candidate {
                    pair: pair.0.clone(),
                    bin_step,
                    amount: swap.amount_in,
                    virtual_amount: convert(virtual_amount, price, !swap_for_y)?
                        .checked_add(swap.fee)
                        .ok()?,
                    fee: share(swap.fee, swap.amount_in)?,
                })
            },
        )?
        .into_iter()
        .min_by_key(|candidate| candidate.amount);

        let best = best.ok_or_else(|| no_route(&quote.route, i))?;
        (amount, virtual_amount) = (best.amount, best.virtual_amount);
        quote.amounts.push(amount);
        quote.virtual_amounts_without_slippage.push(virtual_amount);
        quote.pairs.push(best.pair);
        quote.bin_steps.push(best.bin_step);
        quote.fees.push(best.fee);
    }

    quote.amounts.reverse();
    quote.virtual_amounts_without_slippage.reverse();
    quote.pairs.reverse();
    quote.bin_steps.reverse();
    quote.fees.reverse();

    Ok(quote)
}

fn empty_quote(route: Vec<TokenType>) -> Result<Quote> {
    if route.len() < 2 {
        return Err(Error::InvalidLength);
    }
    Ok(Quote {
        versions: vec![Version::V2_2; route.len() - 1],
        route,
        ..Default::default()
    })
}

fn no_route(route: &[TokenType], i: usize) -> Error {
    Error::NoRoute {
        token_in: route[i].unique_key(),
        token_out: route[i + 1].unique_key(),
    }
}

/// Asks for a quote from every pair of these tokens that users can swap with.
///
/// Pairs that cannot answer are left out, since another pair may be able to.
fn candidates(
    deps: Deps,
    token_in: &TokenType,
    token_out: &TokenType,
    quote: impl Fn(&ILbPair, u16, bool) -> Option<Candidate>,
) -> StdResult<Vec<Candidate>> {
    let pairs = ILbFactory(FACTORY_V2_2.load(deps.storage)?).get_all_lb_pairs(
        deps.querier,
        token_in.clone(),
        token_out.clone(),
    )?;

    Ok(pairs
        .into_iter()
        .filter(|information| !information.ignored_for_routing)
        .filter_map(|information| {
            let swap_for_y = information.lb_pair.token_y.unique_key() == token_out.unique_key();
            let pair = ILbPair(information.lb_pair.contract);

            match pair.get_contract_status(deps.querier) {
                Ok(ContractStatus::Active) => quote(&pair, information.bin_step, swap_for_y),
                _ => None,
            }
        })
        .collect())
}

/// How many Y one X costs in the active bin, as a 128.128-binary fixed-point number.
fn current_price(deps: Deps, pair: &ILbPair, bin_step: u16) -> Option<U256> {
    let active_id = pair.get_active_id(deps.querier).ok()?;
    PriceHelper::get_price_from_id(active_id, bin_step).ok()
}

/// Converts an amount of X to Y at this price, or the other way around.
fn convert(amount: Uint128, price: U256, x_to_y: bool) -> Option<Uint128> {
    let amount = U256::from(amount.u128());
    let converted = if x_to_y {
        price.mul_shift_round_down(amount, SCALE_OFFSET)
    } else {
        amount.shift_div_round_down(SCALE_OFFSET, price)
    };
    u128::try_from(converted.ok()?).ok().map(Uint128::new)
}

/// `part / whole`, where 1e18 is 100%.
fn share(part: Uint128, whole: Uint128) -> Option<Uint128> {
    part.checked_multiply_ratio(PRECISION, whole).ok()
}

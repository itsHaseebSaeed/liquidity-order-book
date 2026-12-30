use crate::{state::*, Error, Result};
use cosmwasm_std::{
    from_binary, to_binary, Addr, BankMsg, Binary, Coin, ContractInfo, Deps, DepsMut, Env,
    MessageInfo, Response, StdResult, SubMsg, Uint128, Uint256, Uint64,
};
use liquidity_book::{
    core::TokenType,
    interfaces::{
        lb_pair::{self, ILbPair, LbPair},
        lb_router::*,
    },
    libraries::{math::u24::U24, Bytes32, LiquidityConfigurations, PackedUint128Math},
};
use secret_toolkit::{
    crypto::sha_256,
    snip20::{register_receive_msg, set_viewing_key_msg},
};

pub const CREATE_LB_PAIR_REPLY_ID: u64 = 1;
pub const MINT_REPLY_ID: u64 = 2;
pub const BURN_REPLY_ID: u64 = 3;
pub const SWAP_REPLY_ID: u64 = 10;

/// How the user pays for a swap.
pub enum Payment {
    /// The router takes the tokens from this address, which has called the router and given it an
    /// allowance.
    Allowance(Addr),
    /// The router has the tokens already, according to the `token` contract.
    Received {
        token: Addr,
        owner: Addr,
        amount: Uint128,
    },
}

/// Create a liquidity bin LBPair for token_x and token_y using the factory.
pub fn create_lb_pair(
    deps: DepsMut,
    token_x: TokenType,
    token_y: TokenType,
    active_id: u32,
    bin_step: u16,
) -> Result<Response> {
    let msg = FACTORY_V2_2
        .load(deps.storage)?
        .create_lb_pair(token_x, token_y, active_id, bin_step)?;

    PENDING.save(deps.storage, &Pending::CreateLbPair)?;

    Ok(Response::new().add_submessage(SubMsg::reply_on_success(msg, CREATE_LB_PAIR_REPLY_ID)))
}

/// The factory has created the pair. Makes sure that its tokens can be sent to the router.
pub fn lb_pair_created(deps: Deps, env: &Env, data: Binary) -> Result<Response> {
    let lb_pair: LbPair = from_binary(&data)?;

    let mut response = Response::new();
    for token in [&lb_pair.token_x, &lb_pair.token_y] {
        let token = token.into_contract_info().ok_or(Error::TokenNotSupported)?;
        let messages = register(deps, env, token.address.as_str(), token.code_hash)?.messages;
        response = response.add_submessages(messages);
    }

    Ok(response.set_data(to_binary(&CreateLbPairResponse { lb_pair })?))
}

/// Add liquidity while performing safety checks.
///
/// The router takes the tokens from the sender, who must have given it an allowance for both.
pub fn add_liquidity(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    liq: LiquidityParameters,
) -> Result<Response> {
    ensure(&env, liq.deadline)?;

    let LbPair {
        token_x,
        token_y,
        contract,
        ..
    } = get_lb_pair(deps.as_ref(), &liq.token_x, &liq.token_y, liq.bin_step)?;

    if liq.token_x.unique_key() != token_x.unique_key() {
        return Err(Error::WrongTokenOrder);
    }

    if liq.delta_ids.len() != liq.distribution_x.len()
        || liq.delta_ids.len() != liq.distribution_y.len()
    {
        return Err(Error::LengthsMismatch);
    }

    if liq.active_id_desired > U24::MAX || liq.id_slippage > U24::MAX {
        return Err(Error::IdDesiredOverflows {
            id_desired: liq.active_id_desired,
            id_slippage: liq.id_slippage,
        });
    }

    let pair = ILbPair(contract);
    let active_id = pair.get_active_id(deps.querier)?;

    if liq.active_id_desired.abs_diff(active_id) > liq.id_slippage {
        return Err(Error::IdSlippageCaught {
            active_id_desired: liq.active_id_desired,
            id_slippage: liq.id_slippage,
            active_id,
        });
    }

    let deposit_ids = liq
        .delta_ids
        .iter()
        .map(|delta_id| {
            let id = delta_id.saturating_add(active_id.into());
            u32::try_from(id)
                .ok()
                .filter(|id| *id <= U24::MAX)
                .ok_or(Error::IdOverflows { id })
        })
        .collect::<Result<Vec<u32>>>()?;

    let liquidity_configs = deposit_ids
        .iter()
        .zip(liq.distribution_x.iter().zip(&liq.distribution_y))
        .map(|(id, (x, y))| Ok(LiquidityConfigurations::new(x.u64(), y.u64(), *id)?))
        .collect::<Result<Vec<_>>>()?;

    PENDING.save(
        deps.storage,
        &Pending::AddLiquidity(AddLiquidity {
            amount_x_min: liq.amount_x_min,
            amount_y_min: liq.amount_y_min,
            deposit_ids,
        }),
    )?;

    let mint = pair.execute(&lb_pair::ExecuteMsg::Mint {
        to: liq.to,
        liquidity_configs,
        refund_to: liq.refund_to,
    })?;

    Ok(Response::new()
        .add_messages(token_x.transfer_from(liq.amount_x, &info.sender, &pair.address)?)
        .add_messages(token_y.transfer_from(liq.amount_y, &info.sender, &pair.address)?)
        .add_submessage(SubMsg::reply_on_success(mint, MINT_REPLY_ID)))
}

/// The pair has minted the liquidity. Checks that it is as much as the user wanted.
pub fn liquidity_added(state: AddLiquidity, data: Binary) -> Result<Response> {
    let lb_pair::MintResponse {
        amounts_received,
        amounts_left,
        liquidity_minted,
    } = from_binary(&data)?;

    let (amount_x_added, amount_y_added) = amounts_received.sub(amounts_left)?.decode();
    let (amount_x_left, amount_y_left) = amounts_left.decode();

    check_amounts(
        (amount_x_added.into(), amount_y_added.into()),
        (state.amount_x_min, state.amount_y_min),
    )?;

    Ok(Response::new().set_data(to_binary(&AddLiquidityResponse {
        amount_x_added: amount_x_added.into(),
        amount_y_added: amount_y_added.into(),
        amount_x_left: amount_x_left.into(),
        amount_y_left: amount_y_left.into(),
        deposit_ids: state.deposit_ids,
        liquidity_minted,
    })?))
}

/// Remove liquidity while performing safety checks.
///
/// The router burns the liquidity of the sender, who must have approved the router on the pair.
///
/// `token_x` and `token_y` can be in any order. `amount_x_min` belongs to `token_x`, and so does
/// `amount_x` in the answer.
pub fn remove_liquidity(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    token_x: ContractInfo,
    token_y: ContractInfo,
    bin_step: u16,
    amount_x_min: Uint128,
    amount_y_min: Uint128,
    ids: Vec<u32>,
    amounts: Vec<Uint256>,
    to: String,
    deadline: Uint64,
) -> Result<Response> {
    ensure(&env, deadline)?;

    let (token_x, token_y): (TokenType, TokenType) = (token_x.into(), token_y.into());
    let lb_pair = get_lb_pair(deps.as_ref(), &token_x, &token_y, bin_step)?;

    PENDING.save(
        deps.storage,
        &Pending::RemoveLiquidity(RemoveLiquidity {
            amount_x_min,
            amount_y_min,
            is_wrong_order: token_x.unique_key() != lb_pair.token_x.unique_key(),
        }),
    )?;

    let burn = ILbPair(lb_pair.contract).execute(&lb_pair::ExecuteMsg::Burn {
        from: info.sender.to_string(),
        to,
        ids,
        amounts_to_burn: amounts,
    })?;

    Ok(Response::new().add_submessage(SubMsg::reply_on_success(burn, BURN_REPLY_ID)))
}

/// The pair has burned the liquidity. Checks that it paid as much as the user wanted.
pub fn liquidity_removed(state: RemoveLiquidity, data: Binary) -> Result<Response> {
    let lb_pair::BurnResponse { amounts } = from_binary(&data)?;

    let mut total = Bytes32::default();
    for amount in amounts {
        total = total.add(amount)?;
    }

    let (mut amount_x, mut amount_y) = total.decode();
    if state.is_wrong_order {
        (amount_x, amount_y) = (amount_y, amount_x);
    }
    let (amount_x, amount_y) = (amount_x.into(), amount_y.into());

    check_amounts(
        (amount_x, amount_y),
        (state.amount_x_min, state.amount_y_min),
    )?;

    Ok(Response::new().set_data(to_binary(&RemoveLiquidityResponse { amount_x, amount_y })?))
}

/// Swaps tokens while performing safety checks, either for an exact amount in or for an exact
/// amount out.
pub fn swap(deps: DepsMut, env: Env, payment: Payment, msg: ExecuteMsg) -> Result<Response> {
    match msg {
        ExecuteMsg::SwapExactTokensForTokens {
            amount_in,
            amount_out_min,
            path,
            to,
            deadline,
        } => {
            ensure(&env, deadline)?;
            let (token_in, hops) = get_hops(deps.as_ref(), &path)?;

            // The user has decided how much to swap, so there cannot be any change.
            if let Payment::Received { amount, .. } = &payment {
                if *amount != amount_in {
                    return Err(Error::WrongPaymentAmount {
                        received: *amount,
                        needed: amount_in,
                    });
                }
            }

            start_swap(deps, payment, token_in, hops, amount_in, amount_out_min, to)
        }
        ExecuteMsg::SwapTokensForExactTokens {
            amount_out,
            amount_in_max,
            path,
            to,
            deadline,
        } => {
            ensure(&env, deadline)?;
            let (token_in, hops) = get_hops(deps.as_ref(), &path)?;
            let amount_in = get_amount_in(deps.as_ref(), &hops, amount_out)?;

            if amount_in > amount_in_max {
                return Err(Error::MaxAmountInExceeded {
                    amount_in_max,
                    amount_in,
                });
            }

            start_swap(deps, payment, token_in, hops, amount_in, amount_out, to)
        }
        _ => Err(Error::NotASwap),
    }
}

/// Pays the first pair and asks it to swap.
fn start_swap(
    deps: DepsMut,
    payment: Payment,
    token_in: TokenType,
    hops: Vec<Hop>,
    amount_in: Uint128,
    amount_out_min: Uint128,
    to: String,
) -> Result<Response> {
    if amount_in.is_zero() {
        return Err(Error::ZeroAmount);
    }

    let to = deps.api.addr_validate(&to)?;
    let first_pair = &hops[0].pair.address;

    let response = match payment {
        Payment::Allowance(owner) => {
            Response::new().add_messages(token_in.transfer_from(amount_in, &owner, first_pair)?)
        }
        Payment::Received {
            token,
            owner,
            amount,
        } => {
            if token.as_str() != token_in.unique_key() {
                return Err(Error::WrongPayment);
            }
            let change = amount
                .checked_sub(amount_in)
                .map_err(|_| Error::WrongPaymentAmount {
                    received: amount,
                    needed: amount_in,
                })?;

            Response::new()
                .add_messages(token_in.transfer(amount_in, first_pair)?)
                .add_messages(token_in.transfer(change, &owner)?)
        }
    };

    let state = Swap {
        amount_in,
        amount_out_min,
        hops,
        position: 0,
        to,
    };

    Ok(response.add_submessage(next_swap(deps, state)?))
}

/// Asks the pair at the current position to swap what it has received.
fn next_swap(deps: DepsMut, state: Swap) -> Result<SubMsg> {
    let position = state.position as usize;
    let Hop { pair, swap_for_y } = &state.hops[position];

    // Each pair pays the next one directly.
    let recipient = match state.hops.get(position + 1) {
        Some(next) => &next.pair.address,
        None => &state.to,
    };

    let msg = pair.execute(&lb_pair::ExecuteMsg::Swap {
        swap_for_y: *swap_for_y,
        to: recipient.to_string(),
    })?;
    PENDING.save(deps.storage, &Pending::Swap(state))?;

    Ok(SubMsg::reply_on_success(msg, SWAP_REPLY_ID))
}

/// A pair has swapped. Goes on with the next one, or checks that the user got enough.
pub fn swapped(deps: DepsMut, mut state: Swap, data: Binary) -> Result<Response> {
    state.position += 1;

    if (state.position as usize) < state.hops.len() {
        return Ok(Response::new().add_submessage(next_swap(deps, state)?));
    }

    let amounts_out: Bytes32 = data
        .as_slice()
        .try_into()
        .map_err(|_| Error::InvalidReplyData)?;
    // One of the two is zero.
    let (amount_x_out, amount_y_out) = amounts_out.decode();
    let amount_out = Uint128::new(amount_x_out.max(amount_y_out));

    if amount_out < state.amount_out_min {
        return Err(Error::InsufficientAmountOut {
            amount_out_min: state.amount_out_min,
            amount_out,
        });
    }

    Ok(Response::new().set_data(to_binary(&SwapResponse {
        amount_in: state.amount_in,
        amount_out,
    })?))
}

/// Unstuck tokens that are sent to this contract by mistake.
///
/// Only callable by the factory owner.
pub fn sweep(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    token: TokenType,
    to: String,
    amount: Uint128,
) -> Result<Response> {
    only_factory_owner(deps.as_ref(), &info.sender)?;
    let to = deps.api.addr_validate(&to)?;

    let amount = if amount == Uint128::MAX {
        let viewing_key = viewing_key(deps.as_ref(), &token.unique_key())?;
        token.query_balance(deps.as_ref(), env.contract.address.to_string(), viewing_key)?
    } else {
        amount
    };
    if amount.is_zero() {
        return Err(Error::ZeroAmount);
    }

    Ok(match token {
        // The router does not accept native coins, but nobody can stop a plain bank transfer.
        TokenType::NativeToken { denom } => Response::new().add_message(BankMsg::Send {
            to_address: to.to_string(),
            amount: vec![Coin { denom, amount }],
        }),
        token => Response::new().add_messages(token.transfer(amount, &to)?),
    })
}

/// Unstuck LBTokens that are sent to this contract by mistake.
///
/// Only callable by the factory owner.
pub fn sweep_lb_token(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    token: ContractInfo,
    to: String,
    ids: Vec<u32>,
    amounts: Vec<Uint256>,
) -> Result<Response> {
    only_factory_owner(deps.as_ref(), &info.sender)?;

    let msg = ILbPair(token).execute(&lb_pair::ExecuteMsg::BatchTransferFrom {
        from: env.contract.address.to_string(),
        to,
        ids,
        amounts,
    })?;

    Ok(Response::new().add_message(msg))
}

/// Lets a token tell the router about payments, and lets the router look up its own balance.
///
/// Anybody can do this for any contract.
pub fn register(deps: Deps, env: &Env, address: &str, code_hash: String) -> Result<Response> {
    let token = deps.api.addr_validate(address)?;

    Ok(Response::new()
        .add_message(register_receive_msg(
            env.contract.code_hash.clone(),
            None,
            0,
            code_hash.clone(),
            token.to_string(),
        )?)
        .add_message(set_viewing_key_msg(
            viewing_key(deps, token.as_str())?,
            None,
            0,
            code_hash,
            token.to_string(),
        )?))
}

/// The key to the balance of the router in this token.
///
/// The transfers of all users who swap can be read with it, so every contract gets its own. It
/// could be a malicious one that only pretends to be a token.
fn viewing_key(deps: Deps, token: &str) -> StdResult<String> {
    let mut input = SECRET.load(deps.storage)?.to_vec();
    input.extend_from_slice(token.as_bytes());
    Ok(Binary::from(sha_256(&input)).to_base64())
}

fn only_factory_owner(deps: Deps, sender: &Addr) -> Result<()> {
    if FACTORY_V2_2.load(deps.storage)?.get_owner(deps.querier)? != *sender {
        return Err(Error::NotFactoryOwner);
    }
    Ok(())
}

/// Returns an error if the deadline has passed.
fn ensure(env: &Env, deadline: Uint64) -> Result<()> {
    let (deadline, timestamp) = (deadline.u64(), env.block.time.seconds());
    if timestamp > deadline {
        return Err(Error::DeadlineExceeded {
            deadline,
            timestamp,
        });
    }
    Ok(())
}

/// Returns an error if there is less of a token than the user wants.
fn check_amounts(amounts: (Uint128, Uint128), minimums: (Uint128, Uint128)) -> Result<()> {
    if amounts.0 < minimums.0 || amounts.1 < minimums.1 {
        return Err(Error::AmountSlippageCaught {
            amount_x_min: minimums.0,
            amount_x: amounts.0,
            amount_y_min: minimums.1,
            amount_y: amounts.1,
        });
    }
    Ok(())
}

/// The pair as the factory knows it. An error if the factory has not created it.
fn get_lb_pair(
    deps: Deps,
    token_x: &TokenType,
    token_y: &TokenType,
    bin_step: u16,
) -> Result<LbPair> {
    Ok(FACTORY_V2_2
        .load(deps.storage)?
        .get_lb_pair_information(deps.querier, token_x.clone(), token_y.clone(), bin_step)?
        .lb_pair)
}

/// Looks up the pairs of a path. Returns them with the first token of the path, which has the code
/// hash that the factory knows.
fn get_hops(deps: Deps, path: &Path) -> Result<(TokenType, Vec<Hop>)> {
    if path.pair_bin_steps.is_empty()
        || path.versions.len() != path.pair_bin_steps.len()
        || path.token_path.len() != path.pair_bin_steps.len() + 1
    {
        return Err(Error::LengthsMismatch);
    }

    let mut token_in = None;
    let mut hops = Vec::with_capacity(path.pair_bin_steps.len());

    for (tokens, bin_step) in path.token_path.windows(2).zip(&path.pair_bin_steps) {
        let lb_pair = get_lb_pair(deps, &tokens[0], &tokens[1], *bin_step)?;
        let swap_for_y = tokens[1].unique_key() == lb_pair.token_y.unique_key();

        token_in.get_or_insert(if swap_for_y {
            lb_pair.token_x
        } else {
            lb_pair.token_y
        });
        hops.push(Hop {
            pair: ILbPair(lb_pair.contract),
            swap_for_y,
        });
    }

    Ok((token_in.ok_or(Error::LengthsMismatch)?, hops))
}

/// How much has to go in, so that `amount_out` comes out after the last swap.
fn get_amount_in(deps: Deps, hops: &[Hop], amount_out: Uint128) -> Result<Uint128> {
    let mut amount = amount_out;

    for Hop { pair, swap_for_y } in hops.iter().rev() {
        let quote = pair.get_swap_in(deps.querier, amount, *swap_for_y)?;
        if !quote.amount_out_left.is_zero() {
            return Err(Error::OutOfLiquidity {
                amount_out_left: quote.amount_out_left,
            });
        }
        amount = quote.amount_in;
    }

    Ok(amount)
}

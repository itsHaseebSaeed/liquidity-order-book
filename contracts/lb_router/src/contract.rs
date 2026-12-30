use crate::{execute::*, query::*, state::*, Error, Result};
use cosmwasm_std::{
    entry_point, from_binary, to_binary, Binary, Deps, DepsMut, Env, MessageInfo, Reply, Response,
    SubMsgResult,
};
use liquidity_book::interfaces::{lb_factory::ILbFactory, lb_router::*};
use secret_toolkit::crypto::ContractPrng;

#[entry_point]
pub fn instantiate(
    deps: DepsMut,
    env: Env,
    _info: MessageInfo,
    msg: InstantiateMsg,
) -> Result<Response> {
    deps.api.addr_validate(msg.factory.address.as_str())?;
    FACTORY_V2_2.save(deps.storage, &ILbFactory(msg.factory))?;

    let random = env.block.random.ok_or(Error::MissingRandomness)?;
    SECRET.save(
        deps.storage,
        &ContractPrng::new(random.as_slice(), b"secret").rand_bytes(),
    )?;

    Ok(Response::default())
}

#[entry_point]
pub fn execute(deps: DepsMut, env: Env, info: MessageInfo, msg: ExecuteMsg) -> Result<Response> {
    if !info.funds.is_empty() {
        return Err(Error::NativeCoins);
    }
    // A pair, a token or a hooks contract could call back in the middle of a swap.
    if PENDING.may_load(deps.storage)?.is_some() {
        return Err(Error::Locked);
    }

    match msg {
        ExecuteMsg::CreateLbPair {
            token_x,
            token_y,
            active_id,
            bin_step,
        } => create_lb_pair(deps, token_x, token_y, active_id, bin_step),
        ExecuteMsg::AddLiquidity {
            liquidity_parameters,
        } => add_liquidity(deps, env, info, liquidity_parameters),
        ExecuteMsg::RemoveLiquidity {
            token_x,
            token_y,
            bin_step,
            amount_x_min,
            amount_y_min,
            ids,
            amounts,
            to,
            deadline,
        } => remove_liquidity(
            deps,
            env,
            info,
            token_x,
            token_y,
            bin_step,
            amount_x_min,
            amount_y_min,
            ids,
            amounts,
            to,
            deadline,
        ),
        ExecuteMsg::SwapExactTokensForTokens { .. }
        | ExecuteMsg::SwapTokensForExactTokens { .. } => {
            swap(deps, env, Payment::Allowance(info.sender), msg)
        }
        ExecuteMsg::Sweep { token, to, amount } => sweep(deps, env, info, token, to, amount),
        ExecuteMsg::SweepLbToken {
            token,
            to,
            ids,
            amounts,
        } => sweep_lb_token(deps, env, info, token, to, ids, amounts),

        // not in joe-v2
        ExecuteMsg::Register { address, code_hash } => {
            register(deps.as_ref(), &env, &address, code_hash)
        }
        ExecuteMsg::RegisterBatch { tokens } => {
            let mut response = Response::new();
            for token in tokens {
                let messages =
                    register(deps.as_ref(), &env, &token.address, token.code_hash)?.messages;
                response = response.add_submessages(messages);
            }
            Ok(response)
        }
        ExecuteMsg::Receive {
            from, amount, msg, ..
        } => {
            // Everything here but `info.sender` is only as true as the caller is honest. `swap`
            // checks that the caller is the token that is being swapped.
            let payment = Payment::Received {
                token: info.sender,
                owner: from,
                amount,
            };
            swap(deps, env, payment, from_binary(&msg)?)
        }
    }
}

#[entry_point]
pub fn reply(deps: DepsMut, env: Env, msg: Reply) -> Result<Response> {
    let SubMsgResult::Ok(response) = msg.result else {
        return Err(Error::UnknownReplyId { id: msg.id });
    };
    let data = response.data.ok_or(Error::InvalidReplyData)?;

    let pending = PENDING.load(deps.storage)?;
    PENDING.remove(deps.storage);

    match (msg.id, pending) {
        (CREATE_LB_PAIR_REPLY_ID, Pending::CreateLbPair) => {
            lb_pair_created(deps.as_ref(), &env, data)
        }
        (MINT_REPLY_ID, Pending::AddLiquidity(state)) => liquidity_added(state, data),
        (BURN_REPLY_ID, Pending::RemoveLiquidity(state)) => liquidity_removed(state, data),
        (SWAP_REPLY_ID, Pending::Swap(state)) => swapped(deps, state, data),
        _ => Err(Error::UnknownReplyId { id: msg.id }),
    }
}

#[entry_point]
pub fn query(deps: Deps, _env: Env, msg: QueryMsg) -> Result<Binary> {
    match msg {
        QueryMsg::GetFactory {} => to_binary(&get_factory(deps)?),
        QueryMsg::GetIdFromPrice { lb_pair, price } => {
            to_binary(&get_id_from_price(deps, lb_pair, price)?)
        }
        QueryMsg::GetPriceFromId { lb_pair, id } => {
            to_binary(&get_price_from_id(deps, lb_pair, id)?)
        }
        QueryMsg::GetSwapIn {
            lb_pair,
            amount_out,
            swap_for_y,
        } => to_binary(&get_swap_in(deps, lb_pair, amount_out, swap_for_y)?),
        QueryMsg::GetSwapOut {
            lb_pair,
            amount_in,
            swap_for_y,
        } => to_binary(&get_swap_out(deps, lb_pair, amount_in, swap_for_y)?),
    }
    .map_err(Error::StdError)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmwasm_std::{
        testing::{mock_dependencies, mock_env},
        SubMsgResponse,
    };

    #[test]
    fn a_reply_must_fit_what_the_router_waits_for() {
        let mut deps = mock_dependencies();
        let ok = |data| {
            SubMsgResult::Ok(SubMsgResponse {
                events: vec![],
                data,
            })
        };
        let data = Some(Binary::from([0u8; 32]));
        let error = SubMsgResult::Err("error".into());

        for (id, result, expected) in [
            (
                MINT_REPLY_ID,
                error,
                Error::UnknownReplyId { id: MINT_REPLY_ID },
            ),
            (MINT_REPLY_ID, ok(None), Error::InvalidReplyData),
            (
                MINT_REPLY_ID,
                ok(data.clone()),
                Error::UnknownReplyId { id: MINT_REPLY_ID },
            ),
            (99, ok(data), Error::UnknownReplyId { id: 99 }),
        ] {
            PENDING
                .save(deps.as_mut().storage, &Pending::CreateLbPair)
                .unwrap();
            let error = reply(deps.as_mut(), mock_env(), Reply { id, result }).unwrap_err();
            assert_eq!(error.to_string(), expected.to_string());
        }
    }
}

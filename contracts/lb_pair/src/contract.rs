use crate::{
    execute::*,
    helper::*,
    lb_token::{self, private},
    query::*,
    state::*,
    Error, Result,
};
use cosmwasm_std::{
    entry_point, to_binary, Binary, Deps, DepsMut, Env, MessageInfo, Reply, Response, SubMsg,
};
use liquidity_book::{
    core::TokenType,
    interfaces::{lb_factory::ILbFactory, lb_pair::*},
    libraries::{Bytes32, PairParameters, PriceHelper},
};
use secret_toolkit::{snip20::set_viewing_key_msg, viewing_key::VIEWING_KEY_PREFIX};

/// The hooks contract knows about the pending action.
const BEFORE_HOOK_REPLY_ID: u64 = 1;

#[entry_point]
pub fn instantiate(
    deps: DepsMut,
    env: Env,
    info: MessageInfo,
    msg: InstantiateMsg,
) -> Result<Response> {
    // The factory is the only one that can create a pair, as in joe-v2. Otherwise anybody could
    // make one that claims to belong to this factory.
    if info.sender != msg.factory.address {
        return Err(Error::OnlyFactory);
    }

    let mut parameters = PairParameters::default();
    parameters.set_static_fee_parameters(
        msg.pair_parameters.base_factor,
        msg.pair_parameters.filter_period,
        msg.pair_parameters.decay_period,
        msg.pair_parameters.reduction_factor,
        msg.pair_parameters.variable_fee_control,
        msg.pair_parameters.protocol_share,
        msg.pair_parameters.max_volatility_accumulator,
    )?;
    validate_fee_parameters(&parameters, msg.bin_step)?;
    // makes sure that there is a price
    PriceHelper::get_price_from_id(msg.active_id, msg.bin_step)?;
    parameters.set_active_id(msg.active_id)?;
    parameters.update_id_reference();

    let mut messages = vec![];
    for (item, key_item, token) in [
        (&TOKEN_X, &VIEWING_KEY_X, msg.token_x),
        (&TOKEN_Y, &VIEWING_KEY_Y, msg.token_y),
    ] {
        let token = token
            .validate_snip20(deps.api)?
            .ok_or(Error::TokenNotSupported)?;

        // The pair looks up its own token balance with this key. Whoever knows it can read all
        // transfers from and to the pair, so nobody gets to choose it or to see it. Each token has
        // its own key, or else a malicious token could look into the other one.
        let viewing_key = VIEWING_KEY_PREFIX.to_string()
            + &Binary::from(random_bytes(&env, token.address.as_bytes())?).to_base64();

        messages.push(set_viewing_key_msg(
            viewing_key.clone(),
            None,
            0,
            token.code_hash.clone(),
            token.address.to_string(),
        )?);
        key_item.save(deps.storage, &viewing_key)?;
        item.save(deps.storage, &TokenType::from(token))?;
    }

    FACTORY.save(deps.storage, &ILbFactory(msg.factory))?;
    CONTRACT_STATUS.save(deps.storage, &ContractStatus::Active)?;
    lb_token::set_viewing_key_seed(deps.storage, &random_bytes(&env, b"user_viewing_keys")?);

    BIN_STEP.save(deps.storage, &msg.bin_step)?;
    PARAMETERS.save(deps.storage, &parameters)?;
    RESERVES.save(deps.storage, &Bytes32::default())?;
    PROTOCOL_FEES.save(deps.storage, &Bytes32::default())?;
    HOOKS_PARAMETERS.save(deps.storage, &None)?;

    // the factory reads the address of the new pair from here
    Ok(Response::new()
        .add_messages(messages)
        .set_data(env.contract.address.as_bytes()))
}

#[entry_point]
pub fn execute(deps: DepsMut, env: Env, info: MessageInfo, msg: ExecuteMsg) -> Result<Response> {
    if !info.funds.is_empty() {
        return Err(Error::NativeCoins);
    }
    let locked = PENDING.may_load(deps.storage)?.is_some();
    if locked && msg != (ExecuteMsg::FinishPayout {}) {
        return Err(Error::Locked);
    }
    check_status(deps.as_ref(), &msg)?;

    match msg {
        // These four can have a hook that runs before them.
        ExecuteMsg::Swap { .. }
        | ExecuteMsg::Mint { .. }
        | ExecuteMsg::Burn { .. }
        | ExecuteMsg::BatchTransferFrom { .. } => {
            match before_hook(deps.as_ref(), &env, &info.sender, &msg)? {
                Some(hook) => {
                    PENDING.save(
                        deps.storage,
                        &Pending::Action {
                            sender: info.sender,
                            msg,
                        },
                    )?;
                    Ok(Response::new()
                        .add_submessage(SubMsg::reply_on_success(hook, BEFORE_HOOK_REPLY_ID)))
                }
                None => run(deps, env, info, msg),
            }
        }
        ExecuteMsg::CollectProtocolFees {} => collect_protocol_fees(deps, &env, info),
        ExecuteMsg::IncreaseOracleLength { new_length } => {
            increase_oracle_length(deps, env, info, new_length)
        }

        // for the factory
        ExecuteMsg::SetStaticFeeParameters {
            base_factor,
            filter_period,
            decay_period,
            reduction_factor,
            variable_fee_control,
            protocol_share,
            max_volatility_accumulator,
        } => set_static_fee_parameters(
            deps,
            info,
            base_factor,
            filter_period,
            decay_period,
            reduction_factor,
            variable_fee_control,
            protocol_share,
            max_volatility_accumulator,
        ),
        ExecuteMsg::SetHooksParameters {
            hooks_parameters,
            on_hooks_set_data,
        } => set_hooks_parameters(deps, env, info, hooks_parameters, on_hooks_set_data),
        ExecuteMsg::ForceDecay {} => force_decay(deps, info),
        ExecuteMsg::UpdateCodeHashes {
            token_x_code_hash,
            token_y_code_hash,
            factory_code_hash,
        } => update_code_hashes(
            deps,
            env,
            info,
            token_x_code_hash,
            token_y_code_hash,
            factory_code_hash,
        ),

        // lb-token
        ExecuteMsg::ApproveForAll { spender, approved } => {
            lb_token::approve_for_all(deps, info, spender, approved).map_err(Error::from)
        }
        ExecuteMsg::CreateViewingKey { entropy, .. } => {
            lb_token::create_viewing_key(deps, &env, &info, entropy).map_err(Error::from)
        }
        ExecuteMsg::SetViewingKey { key, .. } => Ok(lb_token::set_viewing_key(deps, &info, &key)),
        ExecuteMsg::RevokePermit { permit_name, .. } => {
            Ok(lb_token::revoke_permit(deps, &info, &permit_name))
        }

        // not in joe-v2
        ExecuteMsg::SetContractStatus { contract_status } => {
            set_contract_status(deps, info, contract_status)
        }
        ExecuteMsg::FinishPayout {} => finish_payout(deps, &env, &info),
    }
}

/// Both payments are done, so the pair is open again.
fn finish_payout(deps: DepsMut, env: &Env, info: &MessageInfo) -> Result<Response> {
    if info.sender != env.contract.address {
        return Err(Error::OnlySelf);
    }
    match PENDING.may_load(deps.storage)? {
        Some(Pending::Payout) => PENDING.remove(deps.storage),
        _ => return Err(Error::InvalidInput),
    }
    Ok(Response::new())
}

/// Returns an error if the contract status does not allow this message at the moment.
fn check_status(deps: Deps, msg: &ExecuteMsg) -> Result<()> {
    let status = CONTRACT_STATUS.load(deps.storage)?;

    let allowed = match msg {
        ExecuteMsg::Swap { .. }
        | ExecuteMsg::Mint { .. }
        | ExecuteMsg::BatchTransferFrom { .. }
        | ExecuteMsg::IncreaseOracleLength { .. } => status == ContractStatus::Active,

        ExecuteMsg::Burn { .. }
        | ExecuteMsg::ApproveForAll { .. }
        | ExecuteMsg::CollectProtocolFees {} => status != ContractStatus::FreezeAll,

        ExecuteMsg::SetStaticFeeParameters { .. }
        | ExecuteMsg::SetHooksParameters { .. }
        | ExecuteMsg::ForceDecay {}
        | ExecuteMsg::UpdateCodeHashes { .. }
        | ExecuteMsg::CreateViewingKey { .. }
        | ExecuteMsg::SetViewingKey { .. }
        | ExecuteMsg::RevokePermit { .. }
        | ExecuteMsg::SetContractStatus { .. }
        | ExecuteMsg::FinishPayout {} => true,
    };

    if allowed {
        Ok(())
    } else {
        Err(Error::TransactionBlock)
    }
}

#[entry_point]
pub fn reply(deps: DepsMut, env: Env, msg: Reply) -> Result<Response> {
    let pending = PENDING.load(deps.storage)?;
    PENDING.remove(deps.storage);

    match (msg.id, pending) {
        (BEFORE_HOOK_REPLY_ID, Pending::Action { sender, msg }) => {
            let info = MessageInfo {
                sender,
                funds: vec![],
            };
            run(deps, env, info, msg)
        }
        _ => Err(Error::UnknownReplyId { id: msg.id }),
    }
}

#[entry_point]
pub fn query(deps: Deps, env: Env, msg: QueryMsg) -> Result<Binary> {
    match msg {
        QueryMsg::GetFactory {} => to_binary(&get_factory(deps)?),
        QueryMsg::GetTokenX {} => to_binary(&get_token_x(deps)?),
        QueryMsg::GetTokenY {} => to_binary(&get_token_y(deps)?),
        QueryMsg::GetBinStep {} => to_binary(&get_bin_step(deps)?),
        QueryMsg::GetReserves {} => to_binary(&get_reserves(deps)?),
        QueryMsg::GetActiveId {} => to_binary(&get_active_id(deps)?),
        QueryMsg::GetBin { id } => to_binary(&get_bin(deps, id)),
        QueryMsg::GetNextNonEmptyBin { swap_for_y, id } => {
            to_binary(&get_next_non_empty_bin(deps, swap_for_y, id)?)
        }
        QueryMsg::GetProtocolFees {} => to_binary(&get_protocol_fees(deps)?),
        QueryMsg::GetStaticFeeParameters {} => to_binary(&get_static_fee_parameters(deps)?),
        QueryMsg::GetLbHooksParameters {} => to_binary(&get_lb_hooks_parameters(deps)?),
        QueryMsg::GetVariableFeeParameters {} => to_binary(&get_variable_fee_parameters(deps)?),
        QueryMsg::GetOracleParameters {} => to_binary(&get_oracle_params(deps)?),
        QueryMsg::GetOracleSampleAt { lookup_timestamp } => {
            to_binary(&get_oracle_sample_at(deps, env, lookup_timestamp)?)
        }
        QueryMsg::GetPriceFromId { id } => to_binary(&get_price_from_id(deps, id)?),
        QueryMsg::GetIdFromPrice { price } => to_binary(&get_id_from_price(deps, price)?),
        QueryMsg::GetSwapIn {
            amount_out,
            swap_for_y,
        } => to_binary(&get_swap_in(deps, env, amount_out.u128(), swap_for_y)?),
        QueryMsg::GetSwapOut {
            amount_in,
            swap_for_y,
        } => to_binary(&get_swap_out(deps, env, amount_in.u128(), swap_for_y)?),

        // lb-token
        QueryMsg::Name {} => to_binary(&lb_token::name()),
        QueryMsg::Symbol {} => to_binary(&lb_token::symbol()),
        QueryMsg::TotalSupply { id } => to_binary(&lb_token::total_supply(deps.storage, id)),
        QueryMsg::BalanceOf { account, key, id } => {
            let account = lb_token::authenticate(deps, &account, &key)?;
            private(&lb_token::balance_of(deps.storage, &account, id))
        }
        QueryMsg::BalanceOfBatch { account, key, ids } => {
            let account = lb_token::authenticate(deps, &account, &key)?;
            private(&lb_token::balance_of_batch(deps.storage, &account, &ids))
        }
        QueryMsg::UserBalances {
            account,
            key,
            page,
            page_size,
        } => {
            let account = lb_token::authenticate(deps, &account, &key)?;
            private(&lb_token::user_balances(
                deps.storage,
                &account,
                page,
                page_size,
            )?)
        }
        QueryMsg::IsApprovedForAll {
            owner,
            key,
            spender,
        } => {
            let owner = lb_token::authenticate(deps, &owner, &key)?;
            let spender = deps.api.addr_validate(&spender)?;
            private(&lb_token::is_approved_for_all(
                deps.storage,
                &owner,
                &spender,
            ))
        }
        QueryMsg::WithPermit { permit, query } => {
            Ok(lb_token::query_with_permit(deps, &env, permit, query)?)
        }

        // not in joe-v2
        QueryMsg::GetContractStatus {} => to_binary(&get_contract_status(deps)?),
        QueryMsg::GetBins { ids } => to_binary(&get_bins(deps, ids)),
        QueryMsg::GetAllBins {
            id,
            page,
            page_size,
        } => to_binary(&get_all_bins(deps, env, page, page_size, id)),
    }
    .map_err(Error::StdError)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmwasm_std::{
        testing::{mock_dependencies, mock_env, mock_info},
        Addr, SubMsgResponse, SubMsgResult,
    };

    #[test]
    fn a_reply_must_fit_what_the_pair_waits_for() {
        let reply_with = |deps: DepsMut, id| {
            let result = SubMsgResult::Ok(SubMsgResponse {
                events: vec![],
                data: None,
            });
            reply(deps, mock_env(), Reply { id, result })
        };
        let mut deps = mock_dependencies();
        reply_with(deps.as_mut(), BEFORE_HOOK_REPLY_ID).expect_err("it waits for nothing");

        let action = Pending::Action {
            sender: Addr::unchecked("alice"),
            msg: ExecuteMsg::ForceDecay {},
        };
        for (id, pending) in [(BEFORE_HOOK_REPLY_ID, &Pending::Payout), (99, &action)] {
            PENDING.save(deps.as_mut().storage, pending).unwrap();
            let error = reply_with(deps.as_mut(), id).unwrap_err();
            assert!(matches!(error, Error::UnknownReplyId { id: found } if found == id));
        }

        // only actions of users have hooks
        PENDING.save(deps.as_mut().storage, &action).unwrap();
        let error = reply_with(deps.as_mut(), BEFORE_HOOK_REPLY_ID).unwrap_err();
        assert!(matches!(error, Error::InvalidInput));
    }

    #[test]
    fn only_the_pair_itself_can_finish_a_payout() {
        let mut deps = mock_dependencies();
        let env = mock_env();
        CONTRACT_STATUS
            .save(&mut deps.storage, &ContractStatus::Active)
            .unwrap();
        let mut finish = |sender: &str, pending: Option<Pending>| {
            match pending {
                Some(pending) => PENDING.save(&mut deps.storage, &pending).unwrap(),
                None => PENDING.remove(&mut deps.storage),
            }
            let info = mock_info(sender, &[]);
            let result = execute(
                deps.as_mut(),
                env.clone(),
                info,
                ExecuteMsg::FinishPayout {},
            );
            (result, PENDING.may_load(&deps.storage).unwrap())
        };
        let action = Pending::Action {
            sender: Addr::unchecked("alice"),
            msg: ExecuteMsg::ForceDecay {},
        };
        let itself = env.contract.address.as_str();

        let (result, left) = finish("alice", Some(Pending::Payout));
        assert!(matches!(result, Err(Error::OnlySelf)));
        assert_eq!(left, Some(Pending::Payout));
        assert!(matches!(finish("alice", None).0, Err(Error::OnlySelf)));

        // it does not end the wait for a hook
        let (result, left) = finish(itself, Some(action.clone()));
        assert!(matches!(result, Err(Error::InvalidInput)));
        assert_eq!(left, Some(action));
        assert!(matches!(finish(itself, None).0, Err(Error::InvalidInput)));

        let (result, left) = finish(itself, Some(Pending::Payout));
        assert_eq!(result.unwrap(), Response::new());
        assert_eq!(left, None);
    }
}

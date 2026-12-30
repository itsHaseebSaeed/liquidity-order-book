use crate::{Error, Result};
use cosmwasm_std::{
    entry_point, to_binary, Binary, Deps, DepsMut, Env, MessageInfo, Reply, Response, SubMsgResult,
};
use liquidity_book::interfaces::lb_factory::*;

mod execute;
mod helper;
mod query;
mod state;

use execute::*;
use query::*;
use state::*;

const OFFSET_IS_PRESET_OPEN: u8 = 255;
const MIN_BIN_STEP: u8 = 1; // 0.01%

const CREATE_LB_PAIR_REPLY_ID: u64 = 1;

#[entry_point]
pub fn instantiate(
    deps: DepsMut,
    _env: Env,
    info: MessageInfo,
    msg: InstantiateMsg,
) -> Result<Response> {
    let owner = match msg.owner {
        Some(owner) => deps.api.addr_validate(&owner)?,
        None => info.sender,
    };

    OWNER.save(deps.storage, &owner)?;
    CONTRACT_STATUS.save(deps.storage, &ContractStatus::Active)?;
    FEE_RECIPIENT.save(deps.storage, &deps.api.addr_validate(&msg.fee_recipient)?)?;
    LB_PAIR_IMPLEMENTATION.save(deps.storage, &Implementation::empty())?;

    Ok(Response::default())
}

#[entry_point]
pub fn execute(deps: DepsMut, env: Env, info: MessageInfo, msg: ExecuteMsg) -> Result<Response> {
    if !info.funds.is_empty() {
        return Err(Error::NativeCoins);
    }

    // Two messages are not for the owner: anybody can create a pair from an open preset, and a new
    // owner accepts the ownership.
    match &msg {
        ExecuteMsg::CreateLbPair { .. } | ExecuteMsg::AcceptOwnership {} => {}
        _ => only_owner(deps.as_ref(), &info.sender)?,
    }

    match msg {
        ExecuteMsg::SetLbPairImplementation { implementation } => {
            set_lb_pair_implementation(deps, implementation)
        }
        ExecuteMsg::CreateLbPair {
            token_x,
            token_y,
            active_id,
            bin_step,
        } => create_lb_pair(deps, env, info, token_x, token_y, active_id, bin_step),
        ExecuteMsg::SetLbPairIgnored {
            token_x,
            token_y,
            bin_step,
            ignored,
        } => set_lb_pair_ignored(deps, token_x, token_y, bin_step, ignored),
        ExecuteMsg::SetPreset {
            bin_step,
            base_factor,
            filter_period,
            decay_period,
            reduction_factor,
            variable_fee_control,
            protocol_share,
            max_volatility_accumulator,
            is_open,
        } => set_preset(
            deps,
            bin_step,
            StaticFeeParameters {
                base_factor,
                filter_period,
                decay_period,
                reduction_factor,
                variable_fee_control,
                protocol_share,
                max_volatility_accumulator,
            },
            is_open,
        ),
        ExecuteMsg::SetPresetOpenState { bin_step, is_open } => {
            set_preset_open_state(deps, bin_step, is_open)
        }
        ExecuteMsg::RemovePreset { bin_step } => remove_preset(deps, bin_step),
        ExecuteMsg::SetFeeParametersOnPair {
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
        } => set_fee_parameters_on_pair(
            deps,
            token_x,
            token_y,
            bin_step,
            StaticFeeParameters {
                base_factor,
                filter_period,
                decay_period,
                reduction_factor,
                variable_fee_control,
                protocol_share,
                max_volatility_accumulator,
            },
        ),
        ExecuteMsg::SetLbHooksParametersOnPair {
            token_x,
            token_y,
            bin_step,
            hooks_parameters,
            on_hooks_set_data,
        } => set_lb_hooks_parameters_on_pair(
            deps,
            token_x,
            token_y,
            bin_step,
            hooks_parameters,
            on_hooks_set_data,
        ),
        ExecuteMsg::RemoveLbHooksOnPair {
            token_x,
            token_y,
            bin_step,
        } => remove_lb_hooks_on_pair(deps, token_x, token_y, bin_step),
        ExecuteMsg::SetFeeRecipient { fee_recipient } => set_fee_recipient(deps, fee_recipient),
        ExecuteMsg::AddQuoteAsset { asset } => add_quote_asset(deps, asset),
        ExecuteMsg::RemoveQuoteAsset { asset } => remove_quote_asset(deps, asset),
        ExecuteMsg::ForceDecay { pair } => force_decay(deps, pair),

        // not in joe-v2
        ExecuteMsg::UpdateCodeHashesOnPair {
            token_x,
            token_y,
            bin_step,
        } => update_code_hashes_on_pair(deps, env, token_x, token_y, bin_step),
        ExecuteMsg::SetContractStatus { contract_status } => {
            set_contract_status(deps, contract_status)
        }
        ExecuteMsg::TransferOwnership { new_owner } => transfer_ownership(deps, new_owner),
        ExecuteMsg::AcceptOwnership {} => accept_ownership(deps, info),
    }
}

#[entry_point]
pub fn query(deps: Deps, _env: Env, msg: QueryMsg) -> Result<Binary> {
    match msg {
        QueryMsg::GetMinBinStep {} => to_binary(&get_min_bin_step()),
        QueryMsg::GetFeeRecipient {} => to_binary(&get_fee_recipient(deps)?),
        QueryMsg::GetLbPairImplementation {} => to_binary(&get_lb_pair_implementation(deps)?),
        QueryMsg::GetNumberOfLbPairs {} => to_binary(&get_number_of_lb_pairs(deps)?),
        QueryMsg::GetLbPairAtIndex { index } => to_binary(&get_lb_pair_at_index(deps, index)?),
        QueryMsg::GetNumberOfQuoteAssets {} => to_binary(&get_number_of_quote_assets(deps)?),
        QueryMsg::GetQuoteAssetAtIndex { index } => {
            to_binary(&get_quote_asset_at_index(deps, index)?)
        }
        QueryMsg::IsQuoteAsset { token } => to_binary(&is_quote_asset(deps, token)),
        QueryMsg::GetLbPairInformation {
            token_x,
            token_y,
            bin_step,
        } => to_binary(&get_lb_pair_information(deps, token_x, token_y, bin_step)?),
        QueryMsg::GetPreset { bin_step } => to_binary(&get_preset(deps, bin_step)?),
        QueryMsg::GetAllBinSteps {} => to_binary(&get_all_bin_steps(deps)?),
        QueryMsg::GetOpenBinSteps {} => to_binary(&get_open_bin_steps(deps)?),
        QueryMsg::GetAllLbPairs { token_x, token_y } => {
            to_binary(&get_all_lb_pairs(deps, token_x, token_y))
        }

        // not in joe-v2
        QueryMsg::GetOwner {} => to_binary(&get_owner(deps)?),
        QueryMsg::GetContractStatus {} => to_binary(&get_contract_status(deps)?),
    }
    .map_err(Error::StdError)
}

#[entry_point]
pub fn reply(deps: DepsMut, _env: Env, msg: Reply) -> Result<Response> {
    match (msg.id, msg.result) {
        (CREATE_LB_PAIR_REPLY_ID, SubMsgResult::Ok(response)) => match response.data {
            Some(data) => register_lb_pair(deps, data),
            None => Err(Error::ReplyDataMissing),
        },
        _ => Err(Error::UnknownReplyId { id: msg.id }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmwasm_std::{
        testing::{mock_dependencies, mock_env},
        SubMsgResponse,
    };

    #[test]
    fn a_reply_must_have_the_address_of_the_pair() {
        let mut deps = mock_dependencies();
        let mut reply_with = |id, result| reply(deps.as_mut(), mock_env(), Reply { id, result });
        let ok = |data| {
            SubMsgResult::Ok(SubMsgResponse {
                events: vec![],
                data,
            })
        };
        let error = SubMsgResult::Err("error".into());

        for (id, result, expected) in [
            (99, ok(None), Error::UnknownReplyId { id: 99 }),
            (1, error, Error::UnknownReplyId { id: 1 }),
            (1, ok(None), Error::ReplyDataMissing),
        ] {
            assert_eq!(
                reply_with(id, result).unwrap_err().to_string(),
                expected.to_string()
            );
        }
        // no pair is being created
        reply_with(1, ok(Some(Binary::from(b"pair")))).unwrap_err();
    }
}

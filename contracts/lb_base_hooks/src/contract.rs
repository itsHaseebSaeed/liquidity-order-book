use crate::{execute::*, query::*, state::LB_PAIR, Error, Result};
use cosmwasm_std::{
    entry_point, to_binary, Binary, ContractInfo, Deps, DepsMut, Env, MessageInfo, Response,
};
use liquidity_book::interfaces::{lb_hooks::*, lb_pair::ILbPair};

#[entry_point]
pub fn instantiate(
    deps: DepsMut,
    _env: Env,
    _info: MessageInfo,
    msg: InstantiateMsg,
) -> Result<Response> {
    let lb_pair = ContractInfo {
        address: deps.api.addr_validate(msg.lb_pair.address.as_str())?,
        code_hash: msg.lb_pair.code_hash,
    };
    LB_PAIR.save(deps.storage, &ILbPair(lb_pair))?;

    Ok(Response::new())
}

#[entry_point]
pub fn execute(deps: DepsMut, env: Env, info: MessageInfo, msg: ExecuteMsg) -> Result<Response> {
    // Everything the hooks do depends on the pair telling the truth.
    if info.sender != LB_PAIR.load(deps.storage)?.address {
        return Err(Error::InvalidCaller(info.sender));
    }

    match msg {
        ExecuteMsg::OnHooksSet {
            hooks_parameters,
            on_hooks_set_data,
        } => on_hooks_set(deps, env, hooks_parameters, on_hooks_set_data),
        ExecuteMsg::BeforeSwap {
            sender,
            to,
            swap_for_y,
            amounts_in,
        } => before_swap(deps, env, sender, to, swap_for_y, amounts_in),
        ExecuteMsg::AfterSwap {
            sender,
            to,
            swap_for_y,
            amounts_out,
        } => after_swap(deps, env, sender, to, swap_for_y, amounts_out),
        ExecuteMsg::BeforeMint {
            sender,
            to,
            liquidity_configs,
            amounts_received,
        } => before_mint(deps, env, sender, to, liquidity_configs, amounts_received),
        ExecuteMsg::AfterMint {
            sender,
            to,
            liquidity_configs,
            amounts_in,
        } => after_mint(deps, env, sender, to, liquidity_configs, amounts_in),
        ExecuteMsg::BeforeBurn {
            sender,
            from,
            to,
            ids,
            amounts_to_burn,
        } => before_burn(deps, env, sender, from, to, ids, amounts_to_burn),
        ExecuteMsg::AfterBurn {
            sender,
            from,
            to,
            ids,
            amounts_to_burn,
        } => after_burn(deps, env, sender, from, to, ids, amounts_to_burn),
        ExecuteMsg::BeforeBatchTransferFrom {
            sender,
            from,
            to,
            ids,
            amounts,
        } => before_batch_transfer_from(deps, env, sender, from, to, ids, amounts),
        ExecuteMsg::AfterBatchTransferFrom {
            sender,
            from,
            to,
            ids,
            amounts,
        } => after_batch_transfer_from(deps, env, sender, from, to, ids, amounts),
    }
}

#[entry_point]
pub fn query(deps: Deps, env: Env, msg: QueryMsg) -> Result<Binary> {
    match msg {
        QueryMsg::GetLbPair {} => to_binary(&get_lb_pair(deps)?),
        QueryMsg::IsLinked {} => to_binary(&is_linked(deps, env)?),
    }
    .map_err(Error::CwErr)
}

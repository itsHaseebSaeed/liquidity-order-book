use crate::{query::*, state::*, Error, Result};
use cosmwasm_std::{entry_point, to_binary, Binary, Deps, DepsMut, Env, MessageInfo, Response};
use liquidity_book::interfaces::lb_quoter::*;

#[entry_point]
pub fn instantiate(
    deps: DepsMut,
    _env: Env,
    _info: MessageInfo,
    msg: InstantiateMsg,
) -> Result<Response> {
    FACTORY_V2_2.save(deps.storage, &msg.factory_v2_2.validate(deps.api)?)?;
    ROUTER_V2_2.save(deps.storage, &msg.router_v2_2.validate(deps.api)?)?;

    Ok(Response::new())
}

#[entry_point]
pub fn query(deps: Deps, _env: Env, msg: QueryMsg) -> Result<Binary> {
    match msg {
        QueryMsg::GetFactoryV2_2 {} => to_binary(&FactoryV2_2Response {
            factory_v2_2: FACTORY_V2_2.load(deps.storage)?,
        }),
        QueryMsg::GetRouterV2_2 {} => to_binary(&RouterV2_2Response {
            router_v2_2: ROUTER_V2_2.load(deps.storage)?,
        }),
        QueryMsg::FindBestPathFromAmountIn { route, amount_in } => {
            to_binary(&find_best_path_from_amount_in(deps, route, amount_in)?)
        }
        QueryMsg::FindBestPathFromAmountOut { route, amount_out } => {
            to_binary(&find_best_path_from_amount_out(deps, route, amount_out)?)
        }
    }
    .map_err(Error::CwErr)
}

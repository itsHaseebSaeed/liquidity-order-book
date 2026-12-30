//! A contract that pretends to be a token, and writes down the viewing keys that it is given.

use crate::harness::{wrap, World};
use cosmwasm_schema::cw_serde;
use cosmwasm_std::{
    to_binary, Binary, ContractInfo, Deps, DepsMut, Empty, Env, MessageInfo, Response, StdResult,
};
use secret_toolkit::storage::Item;
use shade_protocol::{multi_test::Executor, snip20};

static KEY: Item<String> = Item::new(b"key");

#[cw_serde]
enum SpyQuery {
    Key {},
}

fn instantiate(_: DepsMut, _: Env, _: MessageInfo, _: Empty) -> StdResult<Response> {
    Ok(Response::new())
}

fn execute(deps: DepsMut, _: Env, _: MessageInfo, msg: snip20::ExecuteMsg) -> StdResult<Response> {
    if let snip20::ExecuteMsg::SetViewingKey { key, .. } = msg {
        KEY.save(deps.storage, &key)?;
    }
    Ok(Response::new())
}

fn query(deps: Deps, _: Env, _: SpyQuery) -> StdResult<Binary> {
    to_binary(&KEY.load(deps.storage)?)
}

/// The key that the last contract has set.
pub fn key(w: &World, spy: &ContractInfo) -> String {
    w.query(spy, &SpyQuery::Key {}).unwrap()
}

pub fn deploy(w: &mut World) -> ContractInfo {
    let code = w
        .app
        .store_code(Box::new(wrap(execute, instantiate, query)));
    w.app
        .instantiate_contract(code, w.admin.clone(), &Empty {}, &[], "spy", None)
        .unwrap()
}

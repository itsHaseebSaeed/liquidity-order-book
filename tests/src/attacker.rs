//! A contract that calls back into the exchange whenever it is paid.

use crate::harness::{addr, BoxedContract, World};
use cosmwasm_schema::cw_serde;
use cosmwasm_std::{
    to_binary, Addr, Binary, ContractInfo, CosmosMsg, Deps, DepsMut, Env, MessageInfo, Response,
    StdError, StdResult, Uint128, WasmMsg,
};
use secret_toolkit::{serialization::Json, storage::Item};
use serde::Serialize;
use shade_protocol::{
    multi_test::{ContractWrapper, Executor},
    snip20,
};
use std::cell::RefCell;

thread_local! {
    pub static ATTACKERS: RefCell<Vec<Addr>> = const { RefCell::new(vec![]) };
}

static ON_RECEIVE: Item<Vec<Call>, Json> = Item::new(b"on_receive");

#[cw_serde]
pub struct Call {
    pub contract: ContractInfo,
    pub msg: Binary,
}

impl Call {
    pub fn new(contract: &ContractInfo, msg: &impl Serialize) -> Self {
        Call {
            contract: contract.clone(),
            msg: to_binary(msg).unwrap(),
        }
    }

    pub fn into_message(self) -> CosmosMsg {
        WasmMsg::Execute {
            contract_addr: self.contract.address.to_string(),
            code_hash: self.contract.code_hash,
            msg: self.msg,
            funds: vec![],
        }
        .into()
    }
}

#[cw_serde]
pub struct Empty {}

#[cw_serde]
pub enum AttackerMsg {
    /// Make these calls the next time a token contract reports a payment.
    Arm { calls: Vec<Call> },
    /// Make these calls now.
    Run { calls: Vec<Call> },
    /// SNIP-20 receiver interface.
    Receive {
        sender: Addr,
        from: Addr,
        amount: Uint128,
        memo: Option<String>,
        msg: Option<Binary>,
    },
}

fn instantiate(_: DepsMut, _: Env, _: MessageInfo, _: Empty) -> StdResult<Response> {
    Ok(Response::new())
}

fn execute(deps: DepsMut, _: Env, _: MessageInfo, msg: AttackerMsg) -> StdResult<Response> {
    let calls = match msg {
        AttackerMsg::Arm { calls } => {
            ON_RECEIVE.save(deps.storage, &calls)?;
            vec![]
        }
        AttackerMsg::Run { calls } => calls,
        AttackerMsg::Receive { .. } => {
            let calls = ON_RECEIVE.may_load(deps.storage)?.unwrap_or_default();
            ON_RECEIVE.save(deps.storage, &vec![])?;
            calls
        }
    };
    Ok(Response::new().add_messages(calls.into_iter().map(Call::into_message)))
}

fn query(_: Deps, _: Env, _: Empty) -> StdResult<Binary> {
    Err(StdError::generic_err("nothing to query"))
}

fn contract() -> BoxedContract {
    Box::new(ContractWrapper::new_with_empty(execute, instantiate, query))
}

/// Deploy the attacker and register it as a receiver of both tokens of the pair.
pub fn deploy(world: &mut World) -> ContractInfo {
    let code = world.app.store_code(contract());
    let info = world
        .app
        .instantiate_contract(code, addr("mallory"), &Empty {}, &[], "attacker", None)
        .unwrap();
    ATTACKERS.with(|list| list.borrow_mut().push(info.address.clone()));

    let register = snip20::ExecuteMsg::RegisterReceive {
        code_hash: info.code_hash.clone(),
        padding: None,
    };
    let calls = vec![
        Call::new(&world.token_x, &register),
        Call::new(&world.token_y, &register),
    ];
    run(world, &info, calls).unwrap();
    info
}

pub fn run(
    world: &mut World,
    attacker: &ContractInfo,
    calls: Vec<Call>,
) -> anyhow::Result<shade_protocol::multi_test::AppResponse> {
    world.exec(&addr("mallory"), attacker, &AttackerMsg::Run { calls })
}

pub fn arm(world: &mut World, attacker: &ContractInfo, calls: Vec<Call>) {
    world
        .exec(&addr("mallory"), attacker, &AttackerMsg::Arm { calls })
        .unwrap();
}

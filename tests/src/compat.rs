//! The parts of the setup that know how this version of the contracts is configured.

use crate::harness::{addr, as_on_chain, wrap, BoxedContract, World};
use anyhow::Result as AnyResult;
use cosmwasm_std::{
    Addr, ContractInfo, DepsMut, Empty, Env, MessageInfo, Reply, Response, StdResult, Uint256,
};
use liquidity_book::{
    core::TokenType,
    interfaces::{
        lb_factory::{self, Implementation},
        lb_hooks, lb_pair, lb_quoter, lb_router,
    },
    libraries::hooks::HooksParameters,
};
use shade_protocol::multi_test::{App, AppResponse, Executor};

pub const VIEWING_KEY: &str = "test";

pub fn factory() -> BoxedContract {
    Box::new(
        wrap(
            ::lb_factory::execute,
            ::lb_factory::instantiate,
            ::lb_factory::query,
        )
        .with_reply(::lb_factory::reply),
    )
}

pub fn pair() -> BoxedContract {
    Box::new(
        wrap(::lb_pair::execute, ::lb_pair::instantiate, ::lb_pair::query)
            .with_reply(::lb_pair::reply),
    )
}

pub fn router() -> BoxedContract {
    fn reply(deps: DepsMut, env: Env, msg: Reply) -> ::lb_router::Result<Response> {
        ::lb_router::reply(deps, env, as_on_chain(msg))
    }
    Box::new(
        wrap(
            ::lb_router::execute,
            ::lb_router::instantiate,
            ::lb_router::query,
        )
        .with_reply(reply),
    )
}

/// The quoter only answers questions, but the simulator wants an `execute` function.
fn no_execute(_: DepsMut, _: Env, _: MessageInfo, _: Empty) -> StdResult<Response> {
    unreachable!()
}

pub fn init_factory(app: &mut App, admin: &Addr, fee_recipient: &Addr) -> ContractInfo {
    let code = app.store_code(factory());
    let factory = app
        .instantiate_contract(
            code,
            admin.clone(),
            &lb_factory::InstantiateMsg {
                owner: None,
                fee_recipient: fee_recipient.to_string(),
            },
            &[],
            "factory",
            None,
        )
        .unwrap();
    let pair = app.store_code(pair());
    app.execute_contract(
        admin.clone(),
        &factory,
        &lb_factory::ExecuteMsg::SetLbPairImplementation {
            implementation: Implementation {
                id: pair.code_id,
                code_hash: pair.code_hash,
            },
        },
        &[],
    )
    .unwrap();
    factory
}

pub fn init_quoter(
    app: &mut App,
    admin: &Addr,
    factory: &ContractInfo,
    router: &ContractInfo,
) -> ContractInfo {
    let code = app.store_code(Box::new(wrap(
        no_execute,
        ::lb_quoter::instantiate,
        ::lb_quoter::query,
    )));
    app.instantiate_contract(
        code,
        admin.clone(),
        &lb_quoter::InstantiateMsg {
            factory_v2_2: factory.clone().into(),
            router_v2_2: router.clone().into(),
        },
        &[],
        "quoter",
        None,
    )
    .unwrap()
}

pub fn create_lb_pair_msg(
    token_x: TokenType,
    token_y: TokenType,
    active_id: u32,
    bin_step: u16,
) -> lb_factory::ExecuteMsg {
    lb_factory::ExecuteMsg::CreateLbPair {
        token_x,
        token_y,
        active_id,
        bin_step,
    }
}

pub fn lp_balance(world: &mut World, pair: &ContractInfo, user: &Addr, id: u32) -> Uint256 {
    let set_key = lb_pair::ExecuteMsg::SetViewingKey {
        key: VIEWING_KEY.to_string(),
        padding: None,
    };
    world.exec(user, pair, &set_key).unwrap();
    world
        .query(
            pair,
            &lb_pair::QueryMsg::BalanceOf {
                account: user.to_string(),
                key: VIEWING_KEY.to_string(),
                id,
            },
        )
        .unwrap()
}

pub fn protocol_fees(world: &World) -> (u128, u128) {
    let fees: lb_pair::ProtocolFeesResponse =
        world.query_pair(&lb_pair::QueryMsg::GetProtocolFees {});
    (fees.protocol_fee_x.u128(), fees.protocol_fee_y.u128())
}

pub fn set_pair_status(w: &mut World, status: lb_pair::ContractStatus) -> AnyResult<AppResponse> {
    let admin = w.admin.clone();
    w.exec_pair(
        &admin,
        &lb_pair::ExecuteMsg::SetContractStatus {
            contract_status: status,
        },
    )
}

pub fn set_hooks_msg(
    token_x: TokenType,
    token_y: TokenType,
    hooks_parameters: HooksParameters,
) -> lb_factory::ExecuteMsg {
    lb_factory::ExecuteMsg::SetLbHooksParametersOnPair {
        token_x,
        token_y,
        bin_step: 10,
        hooks_parameters,
        on_hooks_set_data: None,
    }
}

pub fn remove_hooks_msg(token_x: TokenType, token_y: TokenType) -> lb_factory::ExecuteMsg {
    lb_factory::ExecuteMsg::RemoveLbHooksOnPair {
        token_x,
        token_y,
        bin_step: 10,
    }
}

pub fn register_tokens(w: &mut World) {
    let tokens = [&w.token_x, &w.token_y, &w.token_z]
        .map(|token| token.clone().into())
        .to_vec();
    // needs no permission
    w.exec_router(
        &addr("carol"),
        &lb_router::ExecuteMsg::RegisterBatch { tokens },
    )
    .unwrap();
}

pub fn approve_router(w: &mut World, user: &Addr) {
    let spender = w.router.address.to_string();
    w.exec_pair(
        user,
        &lb_pair::ExecuteMsg::ApproveForAll {
            spender,
            approved: true,
        },
    )
    .unwrap();
}

pub fn deploy_hooks(w: &mut World) -> ContractInfo {
    let code = w.app.store_code(Box::new(wrap(
        lb_base_hooks::contract::execute,
        lb_base_hooks::contract::instantiate,
        lb_base_hooks::contract::query,
    )));
    w.app
        .instantiate_contract(
            code,
            w.admin.clone(),
            &lb_hooks::InstantiateMsg {
                lb_pair: w.pair.clone(),
            },
            &[],
            "hooks",
            None,
        )
        .unwrap()
}

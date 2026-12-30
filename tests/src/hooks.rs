//! Pairs that tell a hooks contract what they do.

use crate::{attacker::Call, compat, harness::*};
use anyhow::Result as AnyResult;
use cosmwasm_schema::cw_serde;
use cosmwasm_std::{
    to_binary, Binary, ContractInfo, Deps, DepsMut, Env, MessageInfo, Response, StdError,
    StdResult, Uint256,
};
use liquidity_book::{
    interfaces::{
        lb_factory,
        lb_hooks::{ExecuteMsg, GetLbPairResponse, IsLinkedResponse, QueryMsg},
        lb_pair::{self, ILbPair},
    },
    libraries::{hooks::*, PackedUint128Math},
};
use secret_toolkit::{serialization::Json, storage::Item};
use shade_protocol::multi_test::{AppResponse, Executor};

const IDS: std::ops::Range<u32> = ID_ONE - 60..ID_ONE + 60;

// ---- a hooks contract that remembers every call ----

static SETUP: Item<Setup, Json> = Item::new(b"setup");
static CALLS: Item<Vec<Record>, Json> = Item::new(b"calls");

#[cw_serde]
struct Setup {
    lb_pair: ContractInfo,
    /// Return an error when this hook is called.
    fail_on: Option<String>,
    /// Make this call when this hook is called.
    react: Option<(String, Call)>,
}

#[cw_serde]
struct Record {
    msg: ExecuteMsg,
    /// The reserves of the pair at that moment.
    reserves: (u128, u128),
}

#[cw_serde]
enum RecorderQuery {
    GetLbPair {},
    Calls {},
}

fn name(msg: &ExecuteMsg) -> String {
    let text = format!("{msg:?}");
    text.split(' ').next().unwrap().to_string()
}

fn instantiate(deps: DepsMut, _: Env, _: MessageInfo, msg: Setup) -> StdResult<Response> {
    SETUP.save(deps.storage, &msg)?;
    CALLS.save(deps.storage, &vec![])?;
    Ok(Response::new())
}

fn execute(deps: DepsMut, _: Env, _: MessageInfo, msg: ExecuteMsg) -> StdResult<Response> {
    let setup = SETUP.load(deps.storage)?;
    let name = name(&msg);
    if setup.fail_on == Some(name.clone()) {
        return Err(StdError::generic_err("the hook says no"));
    }

    let reserves: lb_pair::ReservesResponse = deps.querier.query_wasm_smart(
        setup.lb_pair.code_hash,
        setup.lb_pair.address,
        &lb_pair::QueryMsg::GetReserves {},
    )?;
    let mut calls = CALLS.load(deps.storage)?;
    calls.push(Record {
        msg,
        reserves: (reserves.reserve_x.u128(), reserves.reserve_y.u128()),
    });
    CALLS.save(deps.storage, &calls)?;

    let mut response = Response::new();
    if let Some((when, call)) = setup.react {
        if when == name {
            response = response.add_message(call.into_message());
        }
    }
    Ok(response)
}

fn query(deps: Deps, _: Env, msg: RecorderQuery) -> StdResult<Binary> {
    match msg {
        RecorderQuery::GetLbPair {} => to_binary(&GetLbPairResponse {
            lb_pair: SETUP.load(deps.storage)?.lb_pair,
        }),
        RecorderQuery::Calls {} => to_binary(&CALLS.load(deps.storage)?),
    }
}

fn deploy(w: &mut World, fail_on: Option<&str>, react: Option<(&str, Call)>) -> ContractInfo {
    let setup = Setup {
        lb_pair: w.pair.clone(),
        fail_on: fail_on.map(str::to_string),
        react: react.map(|(when, call)| (when.to_string(), call)),
    };
    let code = w
        .app
        .store_code(Box::new(wrap(execute, instantiate, query)));
    w.app
        .instantiate_contract(code, w.admin.clone(), &setup, &[], "recorder", None)
        .unwrap()
}

fn attach(
    w: &mut World,
    hooks: &ContractInfo,
    flags: u16,
    data: Option<Binary>,
) -> AnyResult<AppResponse> {
    let msg = lb_factory::ExecuteMsg::SetLbHooksParametersOnPair {
        token_x: token(&w.token_x),
        token_y: token(&w.token_y),
        bin_step: 10,
        hooks_parameters: HooksParameters {
            address: hooks.address.to_string(),
            code_hash: hooks.code_hash.clone(),
            flags,
        },
        on_hooks_set_data: data,
    };
    let admin = w.admin.clone();
    w.exec_factory(&admin, &msg)
}

fn calls(w: &World, hooks: &ContractInfo) -> Vec<Record> {
    w.query(hooks, &RecorderQuery::Calls {}).unwrap()
}

fn names(w: &World, hooks: &ContractInfo) -> Vec<String> {
    calls(w, hooks).iter().map(|call| name(&call.msg)).collect()
}

fn world() -> World {
    let mut w = World::new();
    let alice = addr("alice");
    w.deposit(
        &alice,
        &alice,
        1_000_000_000,
        1_000_000_000,
        spread(ID_ONE, 3),
    )
    .unwrap();
    w
}

/// A swap, a deposit, a withdrawal and a transfer.
fn do_everything(w: &mut World) {
    let (alice, bob) = (addr("alice"), addr("bob"));
    w.swap(&bob, true, 1_000_000).unwrap();
    w.deposit(
        &alice,
        &alice,
        0,
        1_000_000,
        vec![config(ID_ONE - 1, 0, 100)],
    )
    .unwrap();
    let share = w.lp_balance(&alice, ID_ONE - 1) / Uint256::from(2u8);
    w.burn(&alice, &alice, &alice, vec![ID_ONE - 1], vec![share])
        .unwrap();
    let transfer = lb_pair::ExecuteMsg::BatchTransferFrom {
        from: "alice".into(),
        to: "bob".into(),
        ids: vec![ID_ONE - 1],
        amounts: vec![share],
    };
    w.exec_pair(&alice, &transfer).unwrap();
    w.assert_solvent(IDS);
}

// ---- tests ----

#[test]
fn hooks_run_before_and_after_every_action() {
    let mut w = world();
    let hooks = deploy(&mut w, None, None);
    let data = to_binary(&"hello").unwrap();
    attach(&mut w, &hooks, ALL_FLAGS, Some(data.clone())).unwrap();
    do_everything(&mut w);

    let calls = calls(&w, &hooks);
    let names: Vec<_> = calls.iter().map(|call| name(&call.msg)).collect();
    assert_eq!(
        names,
        [
            "OnHooksSet",
            "BeforeSwap",
            "AfterSwap",
            "BeforeMint",
            "AfterMint",
            "BeforeBurn",
            "AfterBurn",
            "BeforeBatchTransferFrom",
            "AfterBatchTransferFrom"
        ]
    );
    assert!(
        matches!(&calls[0].msg, ExecuteMsg::OnHooksSet { on_hooks_set_data, .. }
        if *on_hooks_set_data == Some(data))
    );

    // "before" sees the pair as it was, "after" as it is
    let start = calls[0].reserves;
    assert_eq!(calls[1].reserves, start);
    assert_eq!(
        calls[2].reserves,
        (start.0 + 1_000_000 - 50, start.1 - 999_500)
    );
    assert_eq!(calls[3].reserves, calls[2].reserves);
    assert_eq!(calls[4].reserves.1, calls[3].reserves.1 + 1_000_000);
    assert_eq!(calls[5].reserves, calls[4].reserves);
    assert!(calls[6].reserves.1 < calls[5].reserves.1);

    // and both know the facts
    assert_eq!(
        calls[1].msg,
        ExecuteMsg::BeforeSwap {
            sender: "bob".into(),
            to: "bob".into(),
            swap_for_y: true,
            amounts_in: PackedUint128Math::encode(1_000_000, 0),
        }
    );
    assert_eq!(
        calls[2].msg,
        ExecuteMsg::AfterSwap {
            sender: "bob".into(),
            to: "bob".into(),
            swap_for_y: true,
            amounts_out: PackedUint128Math::encode(0, 999_500),
        }
    );
    let configs = vec![config(ID_ONE - 1, 0, 100).0];
    assert_eq!(
        calls[3].msg,
        ExecuteMsg::BeforeMint {
            sender: "alice".into(),
            to: "alice".into(),
            liquidity_configs: configs.clone(),
            amounts_received: PackedUint128Math::encode(0, 1_000_000),
        }
    );
    assert_eq!(
        calls[4].msg,
        ExecuteMsg::AfterMint {
            sender: "alice".into(),
            to: "alice".into(),
            liquidity_configs: configs,
            amounts_in: PackedUint128Math::encode(0, 1_000_000),
        }
    );
}

#[test]
fn hooks_get_only_the_calls_that_they_ask_for() {
    for (flag, expected) in [
        (BEFORE_SWAP, "BeforeSwap"),
        (AFTER_SWAP, "AfterSwap"),
        (BEFORE_MINT, "BeforeMint"),
        (AFTER_MINT, "AfterMint"),
        (BEFORE_BURN, "BeforeBurn"),
        (AFTER_BURN, "AfterBurn"),
        (BEFORE_TRANSFER, "BeforeBatchTransferFrom"),
        (AFTER_TRANSFER, "AfterBatchTransferFrom"),
    ] {
        let mut w = world();
        let hooks = deploy(&mut w, None, None);
        attach(&mut w, &hooks, flag, None).unwrap();
        do_everything(&mut w);
        assert_eq!(names(&w, &hooks), ["OnHooksSet", expected]);
    }
}

#[test]
fn hooks_do_not_change_the_result() {
    let run = |flags: Option<u16>| {
        let mut w = world();
        if let Some(flags) = flags {
            let hooks = deploy(&mut w, None, None);
            attach(&mut w, &hooks, flags, None).unwrap();
        }
        let bob = addr("bob");
        let swap = w.swap(&bob, true, 1_000_000).unwrap().data;
        let mint = w
            .deposit(
                &bob,
                &bob,
                1_000_000,
                1_000_000,
                vec![config(ID_ONE, 50, 50)],
            )
            .unwrap()
            .data;
        let shares = w.lp_balance(&bob, ID_ONE);
        let burn = w
            .burn(&bob, &bob, &bob, vec![ID_ONE], vec![shares])
            .unwrap()
            .data;
        assert!(swap.is_some() && mint.is_some() && burn.is_some());
        (swap, mint, burn, w.reserves(), w.protocol_fees())
    };
    let plain = run(None);
    assert_eq!(plain, run(Some(ALL_FLAGS)));
    assert_eq!(plain, run(Some(BEFORE_SWAP | BEFORE_MINT | BEFORE_BURN)));
}

#[test]
fn permission_checks_still_apply_after_a_hook() {
    let mut w = world();
    let (alice, mallory, y) = (addr("alice"), addr("mallory"), w.token_y.clone());
    let hooks = deploy(&mut w, None, None);
    attach(&mut w, &hooks, ALL_FLAGS, None).unwrap();
    let shares = w.lp_balance(&alice, ID_ONE);
    let steal = w.burn(&mallory, &alice, &mallory, vec![ID_ONE], vec![shares]);
    assert_fails(steal, "not approved");
    let transfer = lb_pair::ExecuteMsg::BatchTransferFrom {
        from: "alice".into(),
        to: "mallory".into(),
        ids: vec![ID_ONE],
        amounts: vec![shares],
    };
    assert_fails(w.exec_pair(&mallory, &transfer), "not approved");
    let swap = lb_pair::ExecuteMsg::Swap {
        swap_for_y: true,
        to: "mallory".into(),
    };
    assert_fails(w.exec_pair(&mallory, &swap), "Insufficient amount in");

    assert_eq!(w.balance(&mallory, &y), 0);
    // the calls to the hooks were reverted, and the pair is not stuck
    assert_eq!(names(&w, &hooks), ["OnHooksSet"]);
    do_everything(&mut w);
}

#[test]
fn a_hook_can_stop_an_action() {
    for hook in ["BeforeSwap", "AfterSwap"] {
        let mut w = world();
        let hooks = deploy(&mut w, Some(hook), None);
        attach(&mut w, &hooks, ALL_FLAGS, None).unwrap();
        let reserves = w.reserves();
        let bob = addr("bob");
        assert_fails(w.swap(&bob, true, 1_000_000), "the hook says no");
        assert_eq!(w.reserves(), reserves);

        // the owner can remove the hooks, and then the payment from before is still there
        let remove = compat::remove_hooks_msg(token(&w.token_x), token(&w.token_y));
        let admin = w.admin.clone();
        w.exec_factory(&admin, &remove).unwrap();
        let swap = lb_pair::ExecuteMsg::Swap {
            swap_for_y: true,
            to: "bob".into(),
        };
        w.exec_pair(&bob, &swap).unwrap();
        assert_eq!(names(&w, &hooks), ["OnHooksSet"]);
        w.assert_solvent(IDS);
    }
}

#[test]
fn a_hook_cannot_use_the_pair_before_the_action() {
    let messages = [
        lb_pair::ExecuteMsg::Swap {
            swap_for_y: true,
            to: "mallory".into(),
        },
        lb_pair::ExecuteMsg::CollectProtocolFees {},
        lb_pair::ExecuteMsg::SetViewingKey {
            key: "key".into(),
            padding: None,
        },
        lb_pair::ExecuteMsg::IncreaseOracleLength { new_length: 9 },
    ];
    for msg in messages {
        let mut w = world();
        // the payment of bob is in the pair at this moment
        let call = Call::new(&w.pair, &msg);
        let hooks = deploy(&mut w, None, Some(("BeforeSwap", call)));
        attach(&mut w, &hooks, ALL_FLAGS, None).unwrap();
        assert_fails(
            w.swap(&addr("bob"), true, 1_000_000),
            "in the middle of something",
        );
    }
}

#[test]
fn a_hook_can_use_the_pair_after_the_action() {
    let mut w = world();
    let (alice, bob) = (addr("alice"), addr("bob"));
    let call = Call::new(
        &w.pair,
        &lb_pair::ExecuteMsg::IncreaseOracleLength { new_length: 9 },
    );
    let hooks = deploy(&mut w, None, Some(("AfterBurn", call)));
    attach(&mut w, &hooks, ALL_FLAGS, None).unwrap();
    // this withdrawal has two payments
    let shares = w.lp_balance(&alice, ID_ONE);
    w.burn(&alice, &alice, &bob, vec![ID_ONE], vec![shares])
        .unwrap();
    let oracle: lb_pair::OracleParametersResponse =
        w.query_pair(&lb_pair::QueryMsg::GetOracleParameters {});
    assert_eq!(oracle.size, 9);
}

#[test]
fn hooks_of_another_pair_are_refused() {
    let mut w = world();
    let first = w.pair.clone();
    let (y, z) = (w.token_y.clone(), w.token_z.clone());
    w.pair = w.create_pair(&y, &z, ID_ONE, 10).unwrap();
    let hooks = deploy(&mut w, None, None);
    w.pair = first;
    assert_fails(attach(&mut w, &hooks, ALL_FLAGS, None), "Invalid hooks!");
    let no_hooks = w.token_x.clone();
    attach(&mut w, &no_hooks, ALL_FLAGS, None).expect_err("a token is not a hooks contract");
}

#[test]
fn unknown_flags_are_refused() {
    let mut w = world();
    let hooks = deploy(&mut w, None, None);
    for flag in (0..16)
        .map(|bit| 1u16 << bit)
        .filter(|flag| ALL_FLAGS & flag == 0)
    {
        assert_fails(
            attach(&mut w, &hooks, flag, None),
            "Invalid hooks parameters!",
        );
        assert_fails(
            attach(&mut w, &hooks, ALL_FLAGS | flag, None),
            "Invalid hooks parameters!",
        );
    }
    attach(&mut w, &hooks, ALL_FLAGS, None).unwrap();
}

#[test]
fn the_base_hooks_know_their_pair() {
    let mut w = world();
    let hooks = compat::deploy_hooks(&mut w);
    let is_linked = |w: &World| {
        w.query::<IsLinkedResponse>(&hooks, &QueryMsg::IsLinked {})
            .unwrap()
            .is_linked
    };
    let pair: GetLbPairResponse = w.query(&hooks, &QueryMsg::GetLbPair {}).unwrap();
    assert_eq!(pair.lb_pair, w.pair);
    assert!(!is_linked(&w));
    attach(&mut w, &hooks, ALL_FLAGS, None).unwrap();
    assert!(is_linked(&w));
    // they accept every call of the pair, and do nothing
    do_everything(&mut w);

    let parameters = ILbPair(w.pair.clone())
        .get_lb_hooks_parameters(w.app.wrap())
        .unwrap();
    assert_eq!(parameters.unwrap().address, hooks.address.to_string());
}

#[test]
fn the_base_hooks_refuse_every_message_of_others() {
    let mut w = world();
    let hooks = compat::deploy_hooks(&mut w);
    attach(&mut w, &hooks, ALL_FLAGS, None).unwrap();
    let recorder = deploy(&mut w, None, None);
    let remove = compat::remove_hooks_msg(token(&w.token_x), token(&w.token_y));
    let admin = w.admin.clone();
    w.exec_factory(&admin, &remove).unwrap();
    attach(&mut w, &recorder, ALL_FLAGS, None).unwrap();
    do_everything(&mut w);
    // the recorder has seen one of each message
    for call in calls(&w, &recorder) {
        for sender in ["mallory", "admin"] {
            assert_fails(
                w.exec(&addr(sender), &hooks, &call.msg),
                "Only the linked LB pair",
            );
        }
    }
}

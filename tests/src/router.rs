//! Every message and query of the router.

use crate::{
    attacker::{self, Call},
    compat,
    harness::*,
};
use cosmwasm_std::{to_binary, ContractInfo, Uint128, Uint256, Uint64};
use liquidity_book::{
    core::{RawContract, TokenType},
    interfaces::{lb_factory, lb_pair, lb_router::*},
};
use shade_protocol::snip20;

const IDS: std::ops::Range<u32> = ID_ONE - 60..ID_ONE + 60;
const LATER: Uint64 = Uint64::new(START_TIME);

fn path(bin_steps: &[u16], tokens: &[&ContractInfo]) -> Path {
    Path {
        pair_bin_steps: bin_steps.to_vec(),
        versions: vec![Version::V2_2; bin_steps.len()],
        token_path: tokens.iter().map(|info| token(info)).collect(),
    }
}

fn exact_in(amount_in: u128, min: u128, path: Path, to: &str, deadline: Uint64) -> ExecuteMsg {
    ExecuteMsg::SwapExactTokensForTokens {
        amount_in: Uint128::new(amount_in),
        amount_out_min: Uint128::new(min),
        path,
        to: to.to_string(),
        deadline,
    }
}

fn exact_out(amount_out: u128, max: u128, path: Path, to: &str, deadline: Uint64) -> ExecuteMsg {
    ExecuteMsg::SwapTokensForExactTokens {
        amount_out: Uint128::new(amount_out),
        amount_in_max: Uint128::new(max),
        path,
        to: to.to_string(),
        deadline,
    }
}

/// The pairs X/Y and Y/Z with liquidity from alice. The router knows all tokens. Bob has 10,000,000
/// of each token, and the router may take them.
fn world() -> World {
    let mut w = World::new();
    let (alice, bob) = (addr("alice"), addr("bob"));
    let (x, y, z) = (w.token_x.clone(), w.token_y.clone(), w.token_z.clone());
    w.deposit(
        &alice,
        &alice,
        1_000_000_000,
        1_000_000_000,
        spread(ID_ONE, 5),
    )
    .unwrap();

    let second = w.create_pair(&y, &z, ID_ONE, DEFAULT_BIN_STEP).unwrap();
    for t in [&y, &z] {
        w.fund(&alice, t, 1_000_000_000);
        w.transfer(&alice, &second.address, t, 1_000_000_000);
    }
    let mint = lb_pair::ExecuteMsg::Mint {
        to: "alice".into(),
        liquidity_configs: spread(ID_ONE, 5),
        refund_to: "alice".into(),
    };
    w.exec(&alice, &second, &mint).unwrap();

    compat::register_tokens(&mut w);
    let router = w.router.address.clone();
    for t in [&x, &y, &z] {
        w.fund(&bob, t, 10_000_000);
        w.allow(&bob, &router, t, 10_000_000);
    }
    w
}

fn deposit_of(w: &World) -> LiquidityParameters {
    let half = Uint64::new(PRECISION / 2);
    LiquidityParameters {
        token_x: token(&w.token_x),
        token_y: token(&w.token_y),
        bin_step: 10,
        amount_x: Uint128::new(1_000_000),
        amount_y: Uint128::new(2_000_000),
        amount_x_min: Uint128::new(1_000_000),
        amount_y_min: Uint128::new(1_000_000),
        active_id_desired: ID_ONE,
        id_slippage: 0,
        delta_ids: vec![-1, 1],
        distribution_x: vec![Uint64::zero(), Uint64::new(PRECISION)],
        distribution_y: vec![half, Uint64::zero()],
        to: "bob".into(),
        refund_to: "carol".into(),
        deadline: LATER,
    }
}

fn add(liquidity_parameters: LiquidityParameters) -> ExecuteMsg {
    ExecuteMsg::AddLiquidity {
        liquidity_parameters,
    }
}

/// The router keeps nothing.
#[track_caller]
fn assert_router_is_empty(w: &mut World) {
    let router = w.router.address.clone();
    for t in [w.token_x.clone(), w.token_y.clone(), w.token_z.clone()] {
        // the viewing key of the router belongs to the router, so look at its balance another way
        let sweep = ExecuteMsg::Sweep {
            token: token(&t),
            to: "admin".into(),
            amount: Uint128::MAX,
        };
        assert_fails(w.exec_router(&addr("admin"), &sweep), "cannot be zero");
    }
    assert_eq!(w.balance(&router, &w.token_x.clone()), 0);
    compat::register_tokens(w); // looking has changed the viewing key
}

// ---- create pair ----

#[test]
fn users_can_create_pairs_through_the_router() {
    let mut w = World::without_pair();
    let (bob, x, y) = (addr("bob"), w.token_x.clone(), w.token_y.clone());
    let create = |token_y: TokenType, bin_step| ExecuteMsg::CreateLbPair {
        token_x: token(&x),
        token_y,
        active_id: ID_ONE,
        bin_step,
    };
    assert_fails(
        w.exec_router(&bob, &create(token(&y), 10)),
        "locked for users",
    );
    // the owner has no privileges here, since the factory only sees the router
    let admin = w.admin.clone();
    assert_fails(
        w.exec_router(&admin, &create(token(&y), 10)),
        "locked for users",
    );
    w.set_preset(25, true).unwrap();
    assert_fails(
        w.exec_router(&bob, &create(token(&x), 25)),
        "Tokens are identical",
    );
    let native = TokenType::NativeToken {
        denom: "uscrt".into(),
    };
    w.exec_router(&bob, &create(native, 25))
        .expect_err("native coins are not supported");

    let res = w.exec_router(&bob, &create(token(&y), 25)).unwrap();
    let created: CreateLbPairResponse = data(&res);
    assert_eq!(created.lb_pair, w.pair_info(&x, &y, 25).unwrap().lb_pair);

    // the new pair can be used at once, also by sending tokens to the router
    w.pair = created.lb_pair.contract;
    let alice = addr("alice");
    w.deposit(
        &alice,
        &alice,
        1_000_000_000,
        1_000_000_000,
        spread(ID_ONE, 5),
    )
    .unwrap();
    w.fund(&bob, &x, 1_000_000);
    let swap = exact_in(1_000_000, 1, path(&[25], &[&x, &y]), "bob", LATER);
    let router = w.router.clone();
    w.send(&bob, &router, &x, 1_000_000, to_binary(&swap).unwrap())
        .unwrap();
    assert!(w.balance(&bob, &y) > 990_000);
}

// ---- liquidity ----

#[test]
fn liquidity_can_be_added() {
    let mut w = world();
    let (bob, carol, x, y) = (
        addr("bob"),
        addr("carol"),
        w.token_x.clone(),
        w.token_y.clone(),
    );
    let msg = add(deposit_of(&w));
    let added: AddLiquidityResponse = data(&w.exec_router(&bob, &msg).unwrap());

    assert_eq!(
        (added.amount_x_added.u128(), added.amount_y_added.u128()),
        (1_000_000, 1_000_000)
    );
    assert_eq!(
        (added.amount_x_left.u128(), added.amount_y_left.u128()),
        (0, 1_000_000)
    );
    assert_eq!(added.deposit_ids, [ID_ONE - 1, ID_ONE + 1]);
    for (id, minted) in added.deposit_ids.iter().zip(added.liquidity_minted) {
        assert_eq!(w.lp_balance(&bob, *id), minted);
    }
    assert_eq!(
        (w.balance(&bob, &x), w.balance(&bob, &y)),
        (9_000_000, 8_000_000)
    );
    assert_eq!(
        (w.balance(&carol, &x), w.balance(&carol, &y)),
        (0, 1_000_000)
    );
    w.assert_solvent(IDS);
}

#[test]
fn bad_deposits_are_refused() {
    let mut w = world();
    let (bob, alice, x, y, z) = (
        addr("bob"),
        addr("alice"),
        w.token_x.clone(),
        w.token_y.clone(),
        w.token_z.clone(),
    );
    type Change = Box<dyn Fn(&mut LiquidityParameters)>;
    let cases: Vec<(Change, &str)> = vec![
        (
            Box::new(|p| p.deadline = Uint64::new(START_TIME - 1)),
            "Deadline exceeded",
        ),
        (
            Box::new(|p| std::mem::swap(&mut p.token_x, &mut p.token_y)),
            "Wrong token order",
        ),
        (Box::new(move |p| p.token_y = token(&z)), "does not exist"),
        (Box::new(|p| p.bin_step = 25), "does not exist"),
        (Box::new(|p| p.delta_ids = vec![0]), "Lengths mismatch"),
        (Box::new(|p| p.distribution_x = vec![]), "Lengths mismatch"),
        (Box::new(|p| p.distribution_y = vec![]), "Lengths mismatch"),
        (
            Box::new(|p| p.active_id_desired = 1 << 24),
            "ID desired overflows",
        ),
        (
            Box::new(|p| p.id_slippage = 1 << 24),
            "ID desired overflows",
        ),
        (
            Box::new(|p| p.active_id_desired = ID_ONE + 1),
            "Id slippage caught",
        ),
        (
            Box::new(|p| p.active_id_desired = ID_ONE - 1),
            "Id slippage caught",
        ),
        (
            Box::new(|p| p.delta_ids = vec![-1, i64::MAX]),
            "Bin id overflows",
        ),
        (
            Box::new(|p| p.delta_ids = vec![i64::MIN, 1]),
            "Bin id overflows",
        ),
        (
            Box::new(|p| p.delta_ids = vec![-1, 1 << 23]),
            "Bin id overflows",
        ),
        (
            Box::new(|p| p.distribution_x[1] = Uint64::new(PRECISION + 1)),
            "must not exceed",
        ),
        (
            Box::new(|p| p.amount_y_min = Uint128::new(1_000_001)),
            "Amount slippage caught",
        ),
        (
            Box::new(|p| {
                p.distribution_x[1] = Uint64::new(PRECISION / 2);
            }),
            "Amount slippage caught",
        ),
        (
            Box::new(|p| (p.amount_x, p.amount_y) = Default::default()),
            "Zero Shares",
        ),
        (
            Box::new(|p| p.amount_x = Uint128::new(10_000_001)),
            "allowance",
        ),
        (Box::new(|p| p.to = "X".into()), ""),
        (Box::new(|p| p.refund_to = "X".into()), ""),
    ];
    for (i, (change, error)) in cases.into_iter().enumerate() {
        let mut parameters = deposit_of(&w);
        change(&mut parameters);
        let message = root(
            w.exec_router(&bob, &add(parameters))
                .expect_err("should fail"),
        );
        assert!(
            message.contains(error),
            "case {i}: expected {error:?}, got {message:?}"
        );
    }
    // alice has not given an allowance
    let msg = add(deposit_of(&w));
    w.fund(&alice, &x, 1_000_000);
    w.fund(&alice, &y, 2_000_000);
    assert_fails(w.exec_router(&alice, &msg), "llowance");
    assert_eq!(w.balance(&bob, &x), 10_000_000);

    // the router is not stuck, and a little slippage is fine if the user says so
    let mut parameters = deposit_of(&w);
    (parameters.active_id_desired, parameters.id_slippage) = (ID_ONE + 2, 2);
    w.exec_router(&bob, &add(parameters)).unwrap();
}

#[test]
fn liquidity_can_be_removed() {
    let mut w = world();
    let (alice, bob, carol) = (addr("alice"), addr("bob"), addr("carol"));
    let (x, y, z) = (w.token_x.clone(), w.token_y.clone(), w.token_z.clone());
    let shares = vec![
        w.lp_balance(&alice, ID_ONE),
        w.lp_balance(&alice, ID_ONE + 1) / Uint256::from(50_000_000u32),
    ];
    let remove = |a: &ContractInfo, b: &ContractInfo, min_a: u128, min_b: u128, deadline| {
        ExecuteMsg::RemoveLiquidity {
            token_x: a.clone(),
            token_y: b.clone(),
            bin_step: 10,
            amount_x_min: Uint128::new(min_a),
            amount_y_min: Uint128::new(min_b),
            ids: vec![ID_ONE, ID_ONE + 1],
            amounts: shares.clone(),
            to: "carol".into(),
            deadline,
        }
    };

    // bin ID_ONE has 200,000,000 of both, and the shares of the next one are worth 4 X
    let good = remove(&x, &y, 200_000_003, 200_000_000, LATER);
    assert_fails(w.exec_router(&alice, &good), "not approved");
    compat::approve_router(&mut w, &alice);
    // the approval of alice is not for bob
    assert_fails(w.exec_router(&bob, &good), "not approved");
    compat::approve_router(&mut w, &bob);
    assert_fails(w.exec_router(&bob, &good), "Burn exceeds balance");

    let early = Uint64::new(START_TIME - 1);
    for (msg, error) in [
        (remove(&x, &y, 0, 0, early), "Deadline exceeded"),
        (remove(&x, &z, 0, 0, LATER), "does not exist"),
        (
            remove(&x, &y, 200_000_005, 0, LATER),
            "Amount slippage caught",
        ),
        (
            remove(&x, &y, 0, 200_000_001, LATER),
            "Amount slippage caught",
        ),
        (
            remove(&y, &x, 200_000_001, 0, LATER),
            "Amount slippage caught",
        ),
        (
            remove(&y, &x, 0, 200_000_005, LATER),
            "Amount slippage caught",
        ),
    ] {
        assert_fails(w.exec_router(&alice, &msg), error);
    }

    let removed: RemoveLiquidityResponse = data(
        &w.exec_router(&alice, &remove(&y, &x, 200_000_000, 200_000_003, LATER))
            .unwrap(),
    );
    assert_eq!(removed.amount_x.u128(), 200_000_000); // the first token of the request
    assert!(
        (200_000_003..=200_000_004).contains(&removed.amount_y.u128()),
        "{removed:?}"
    );
    assert_eq!(w.balance(&carol, &y), removed.amount_x.u128());
    assert_eq!(w.balance(&carol, &x), removed.amount_y.u128());
    w.assert_solvent(IDS);
}

// ---- swaps ----

/// Pay with an allowance or by sending the tokens.
fn pay(
    w: &mut World,
    by_sending: bool,
    token_in: &ContractInfo,
    amount: u128,
    msg: &ExecuteMsg,
) -> anyhow::Result<SwapResponse> {
    let (bob, router) = (addr("bob"), w.router.clone());
    if by_sending {
        // the answer goes to the token contract, so the caller looks at balances instead
        w.send(&bob, &router, token_in, amount, to_binary(msg).unwrap())?;
        Ok(SwapResponse {
            amount_in: Uint128::zero(),
            amount_out: Uint128::zero(),
        })
    } else {
        Ok(data(&w.exec_router(&bob, msg)?))
    }
}

#[test]
fn swaps_work_in_every_direction_and_both_ways_to_pay() {
    for letters in ["xy", "yx", "yz", "xyz", "zyx"] {
        for by_sending in [false, true] {
            let mut w = world();
            let carol = addr("carol");
            let tokens = w.tokens(letters);
            let tokens: Vec<&ContractInfo> = tokens.iter().collect();
            let steps = vec![10; tokens.len() - 1];
            let (first, last) = (tokens[0], tokens[tokens.len() - 1]);

            // a fee of 0.05% on each hop, at the price 1
            let expected = if tokens.len() == 2 { 999_500 } else { 999_000 };
            let msg = exact_in(1_000_000, expected, path(&steps, &tokens), "carol", LATER);
            let answer = pay(&mut w, by_sending, first, 1_000_000, &msg).unwrap();
            assert_eq!(w.balance(&carol, last), expected);
            assert_eq!(w.balance(&addr("bob"), first), 9_000_000);
            if !by_sending {
                assert_eq!(answer.amount_in.u128(), 1_000_000);
                assert_eq!(answer.amount_out.u128(), expected);
            }

            let msg = exact_out(500_000, 600_000, path(&steps, &tokens), "carol", LATER);
            let answer = pay(&mut w, by_sending, first, 600_000, &msg).unwrap();
            let got = w.balance(&carol, last) - expected;
            assert!((500_000..=500_001).contains(&got), "{got}");
            // whatever is not needed stays with bob or comes back
            let paid = 9_000_000 - w.balance(&addr("bob"), first);
            assert!((500_250..=500_502).contains(&paid), "{paid}");
            if !by_sending {
                assert_eq!(
                    (answer.amount_in.u128(), answer.amount_out.u128()),
                    (paid, got)
                );
            }
            assert_router_is_empty(&mut w);
            w.assert_solvent(IDS);
        }
    }
}

#[test]
fn bad_swaps_are_refused() {
    let mut w = world();
    let (x, y, z) = (w.token_x.clone(), w.token_y.clone(), w.token_z.clone());
    let fake = ContractInfo {
        address: addr("fake"),
        code_hash: "hash".into(),
    };
    let good = || path(&[10], &[&x, &y]);
    let early = Uint64::new(START_TIME - 1);
    let mut wrong_versions = good();
    wrong_versions.versions = vec![];

    let cases = vec![
        (
            exact_in(1_000, 0, good(), "bob", early),
            "Deadline exceeded",
        ),
        (
            exact_out(1_000, 9_999, good(), "bob", early),
            "Deadline exceeded",
        ),
        (
            exact_in(1_000, 0, path(&[], &[&x]), "bob", LATER),
            "Lengths mismatch",
        ),
        (
            exact_in(1_000, 0, path(&[], &[]), "bob", LATER),
            "Lengths mismatch",
        ),
        (
            exact_in(1_000, 0, path(&[10], &[&x]), "bob", LATER),
            "Lengths mismatch",
        ),
        (
            exact_in(1_000, 0, path(&[10], &[&x, &y, &z]), "bob", LATER),
            "Lengths mismatch",
        ),
        (
            exact_in(1_000, 0, wrong_versions, "bob", LATER),
            "Lengths mismatch",
        ),
        (
            exact_in(1_000, 0, path(&[10], &[&x, &z]), "bob", LATER),
            "does not exist",
        ),
        (
            exact_in(1_000, 0, path(&[10], &[&x, &x]), "bob", LATER),
            "does not exist",
        ),
        (
            exact_in(1_000, 0, path(&[10, 10], &[&x, &y, &fake]), "bob", LATER),
            "does not exist",
        ),
        // back through the same pair, which can only lose money
        (
            exact_in(1_000, 0, path(&[10, 10], &[&x, &y, &x]), "bob", LATER),
            "The LB pair cannot be the recipient",
        ),
        (exact_in(0, 0, good(), "bob", LATER), "cannot be zero"),
        (exact_out(0, 1_000, good(), "bob", LATER), "cannot be zero"),
        (exact_in(1_000, 0, good(), "X", LATER), ""),
        (
            exact_in(1_000_000, 999_501, good(), "bob", LATER),
            "Insufficient amount out",
        ),
        (
            exact_out(1_000_000, 1_000_500, good(), "bob", LATER),
            "Max amount in exceeded",
        ),
        (
            exact_out(2_000_000_000, u128::MAX, good(), "bob", LATER),
            "Not enough liquidity",
        ),
        (exact_in(10_000_001, 0, good(), "bob", LATER), "llowance"),
    ];
    for (msg, error) in &cases {
        assert_fails(w.exec_router(&addr("bob"), msg), error);
    }
    // somebody who has given no allowance
    w.fund(&addr("carol"), &x, 1_000);
    let msg = exact_in(1_000, 0, good(), "carol", LATER);
    assert_fails(w.exec_router(&addr("carol"), &msg), "llowance");

    assert_eq!(w.balance(&addr("bob"), &x), 10_000_000);
    w.exec_router(&addr("bob"), &exact_in(1_000, 0, good(), "bob", LATER))
        .unwrap();
}

#[test]
fn bad_payments_are_refused() {
    let mut w = world();
    let (bob, router) = (addr("bob"), w.router.clone());
    let (x, y) = (w.token_x.clone(), w.token_y.clone());
    let swap = |amount| exact_in(amount, 0, path(&[10], &[&x, &y]), "bob", LATER);
    let exact = exact_out(1_000, 5_000, path(&[10], &[&x, &y]), "bob", LATER);
    let sweep = ExecuteMsg::Sweep {
        token: token(&x),
        to: "bob".into(),
        amount: Uint128::MAX,
    };

    let cases = [
        (
            &y,
            1_000,
            to_binary(&swap(1_000)).unwrap(),
            "must come from the first token",
        ),
        (
            &y,
            5_000,
            to_binary(&exact).unwrap(),
            "must come from the first token",
        ),
        (
            &x,
            999,
            to_binary(&swap(1_000)).unwrap(),
            "but the swap needs 1000",
        ),
        (
            &x,
            1_001,
            to_binary(&swap(1_000)).unwrap(),
            "but the swap needs 1000",
        ),
        (
            &x,
            1_000,
            to_binary(&exact).unwrap(),
            "but the swap needs 1001",
        ),
        (
            &x,
            1_000,
            to_binary(&sweep).unwrap(),
            "Only swaps can be paid",
        ),
        (&x, 1_000, to_binary("nonsense").unwrap(), ""),
    ];
    for (token_in, amount, msg, error) in cases {
        assert_fails(w.send(&bob, &router, token_in, amount, msg), error);
    }
    assert_eq!(
        (w.balance(&bob, &x), w.balance(&bob, &y)),
        (10_000_000, 10_000_000)
    );
    assert_router_is_empty(&mut w);
}

#[test]
fn the_router_does_one_thing_at_a_time() {
    // the recipient of a swap is a contract that hears about its payment, and calls the router
    // before the swap has ended
    let mut w = World::with_talkative_tokens();
    let (alice, bob) = (addr("alice"), addr("bob"));
    let (x, y, router) = (w.token_x.clone(), w.token_y.clone(), w.router.clone());
    w.deposit(
        &alice,
        &alice,
        1_000_000_000,
        1_000_000_000,
        spread(ID_ONE, 5),
    )
    .unwrap();
    w.fund(&bob, &x, 1_000_000);
    w.allow(&bob, &router.address, &x, 1_000_000);
    let contract = attacker::deploy(&mut w);
    let register = ExecuteMsg::Register {
        address: x.address.to_string(),
        code_hash: x.code_hash.clone(),
    };
    attacker::arm(&mut w, &contract, vec![Call::new(&router, &register)]);

    let to = contract.address.as_str();
    let swap = exact_in(1_000, 0, path(&[10], &[&x, &y]), to, LATER);
    assert_fails(
        w.exec_router(&bob, &swap),
        "The router is in the middle of something!",
    );
    // without the call it works
    attacker::arm(&mut w, &contract, vec![]);
    w.exec_router(&bob, &swap).unwrap();
}

// ---- register and sweep ----

#[test]
fn anybody_can_register_tokens() {
    let mut w = World::new();
    let (carol, x, y) = (addr("carol"), w.token_x.clone(), w.token_y.clone());
    let register = |address: &str| ExecuteMsg::Register {
        address: address.into(),
        code_hash: x.code_hash.clone(),
    };
    w.exec_router(&carol, &register("X"))
        .expect_err("not an address");
    w.exec_router(&carol, &register("unknown"))
        .expect_err("not a contract");
    w.exec_router(&carol, &register(x.address.as_str()))
        .unwrap();
    w.exec_router(&carol, &register(x.address.as_str()))
        .unwrap(); // again is fine

    let bad = RawContract {
        address: "X".into(),
        code_hash: "hash".into(),
    };
    let batch = |tokens| ExecuteMsg::RegisterBatch { tokens };
    w.exec_router(&carol, &batch(vec![y.clone().into(), bad]))
        .expect_err("not an address");
    w.exec_router(&carol, &batch(vec![])).unwrap();
    w.exec_router(&carol, &batch(vec![x.clone().into(), y.clone().into()]))
        .unwrap();

    // the router can read its own balance now
    let router = w.router.address.clone();
    w.fund(&router, &y, 5);
    let sweep = ExecuteMsg::Sweep {
        token: token(&y),
        to: "carol".into(),
        amount: Uint128::MAX,
    };
    w.exec_router(&addr("admin"), &sweep).unwrap();
    assert_eq!(w.balance(&carol, &y), 5);
}

#[test]
fn only_the_factory_owner_can_sweep() {
    let mut w = world();
    let (admin, x, router) = (w.admin.clone(), w.token_x.clone(), w.router.address.clone());
    let sweep = |to: &str, amount| ExecuteMsg::Sweep {
        token: token(&x),
        to: to.into(),
        amount: Uint128::new(amount),
    };
    w.fund(&router, &x, 1_000);
    for sender in ["bob", "fee_recipient", "mallory"] {
        assert_fails(
            w.exec_router(&addr(sender), &sweep(sender, 1)),
            "Not factory owner",
        );
    }
    assert_fails(w.exec_router(&admin, &sweep("carol", 0)), "cannot be zero");
    w.exec_router(&admin, &sweep("carol", 1_001))
        .expect_err("more than there is");
    w.exec_router(&admin, &sweep("X", 1))
        .expect_err("not an address");
    w.exec_router(&admin, &sweep("carol", 400)).unwrap();
    w.exec_router(&admin, &sweep("carol", u128::MAX)).unwrap();
    assert_eq!(w.balance(&addr("carol"), &x), 1_000);

    // ownership moves with the factory
    let offer = lb_factory::ExecuteMsg::TransferOwnership {
        new_owner: "bob".into(),
    };
    w.exec_factory(&admin, &offer).unwrap();
    w.exec_factory(&addr("bob"), &lb_factory::ExecuteMsg::AcceptOwnership {})
        .unwrap();
    w.fund(&router, &x, 10);
    assert_fails(
        w.exec_router(&admin, &sweep("admin", 10)),
        "Not factory owner",
    );
    w.exec_router(&addr("bob"), &sweep("carol", 10)).unwrap();
}

#[test]
fn native_coins_can_be_swept() {
    let mut w = World::new();
    let router = w.router.address.clone();
    let coins = cosmwasm_std::coins(77, "uscrt");
    w.app.init_modules(|modules, _, storage| {
        modules
            .bank
            .init_balance(storage, &router, coins.clone())
            .unwrap()
    });
    let sweep = |amount| ExecuteMsg::Sweep {
        token: TokenType::NativeToken {
            denom: "uscrt".into(),
        },
        to: "carol".into(),
        amount: Uint128::new(amount),
    };
    assert_fails(w.exec_router(&addr("bob"), &sweep(1)), "Not factory owner");
    w.exec_router(&addr("admin"), &sweep(7)).unwrap();
    w.exec_router(&addr("admin"), &sweep(u128::MAX)).unwrap();
    assert_eq!(
        w.app
            .wrap()
            .query_balance("carol", "uscrt")
            .unwrap()
            .amount
            .u128(),
        77
    );
}

#[test]
fn lost_liquidity_can_be_swept() {
    let mut w = world();
    let (alice, carol, router) = (addr("alice"), addr("carol"), w.router.address.to_string());
    let shares = w.lp_balance(&alice, ID_ONE);
    let mistake = lb_pair::ExecuteMsg::BatchTransferFrom {
        from: "alice".into(),
        to: router,
        ids: vec![ID_ONE],
        amounts: vec![shares],
    };
    w.exec_pair(&alice, &mistake).unwrap();
    let sweep = |amount| ExecuteMsg::SweepLbToken {
        token: w.pair.clone(),
        to: "carol".into(),
        ids: vec![ID_ONE],
        amounts: vec![amount],
    };
    let (all, more) = (sweep(shares), sweep(shares + Uint256::one()));
    for sender in ["alice", "mallory"] {
        assert_fails(w.exec_router(&addr(sender), &all), "Not factory owner");
    }
    assert_fails(
        w.exec_router(&addr("admin"), &more),
        "Transfer exceeds balance",
    );
    w.exec_router(&addr("admin"), &all).unwrap();
    assert_eq!(w.lp_balance(&carol, ID_ONE), shares);
}

// ---- queries ----

#[test]
fn the_router_passes_questions_on_to_the_pair() {
    let w = world();
    let lb_pair = w.pair.clone();
    let factory: GetFactoryResponse = w.query(&w.router, &QueryMsg::GetFactory {}).unwrap();
    assert_eq!(factory.factory, w.factory.address);

    let price = Uint256::from(1u8) << 128;
    let query = QueryMsg::GetPriceFromId {
        lb_pair: lb_pair.clone(),
        id: ID_ONE,
    };
    let answer: GetPriceFromIdResponse = w.query(&w.router, &query).unwrap();
    assert_eq!(answer.price, price);
    let query = QueryMsg::GetIdFromPrice {
        lb_pair: lb_pair.clone(),
        price,
    };
    let answer: GetIdFromPriceResponse = w.query(&w.router, &query).unwrap();
    assert_eq!(answer.id, ID_ONE);

    for swap_for_y in [true, false] {
        let amount = Uint128::new(300_000_000);
        let ours: GetSwapOutResponse = w
            .query(
                &w.router,
                &QueryMsg::GetSwapOut {
                    lb_pair: lb_pair.clone(),
                    amount_in: amount,
                    swap_for_y,
                },
            )
            .unwrap();
        let theirs: lb_pair::SwapOutResponse = w.query_pair(&lb_pair::QueryMsg::GetSwapOut {
            amount_in: amount,
            swap_for_y,
        });
        assert_eq!(
            (ours.amount_in_left, ours.amount_out, ours.fee),
            (theirs.amount_in_left, theirs.amount_out, theirs.fee)
        );
        let ours: GetSwapInResponse = w
            .query(
                &w.router,
                &QueryMsg::GetSwapIn {
                    lb_pair: lb_pair.clone(),
                    amount_out: amount,
                    swap_for_y,
                },
            )
            .unwrap();
        let theirs: lb_pair::SwapInResponse = w.query_pair(&lb_pair::QueryMsg::GetSwapIn {
            amount_out: amount,
            swap_for_y,
        });
        assert_eq!(
            (ours.amount_in, ours.amount_out_left, ours.fee),
            (theirs.amount_in, theirs.amount_out_left, theirs.fee)
        );
    }
}

/// Other contracts can ask through these functions.
#[test]
fn the_query_helpers_give_the_same_answers() {
    let w = world();
    let (querier, lb_pair) = (|| w.app.wrap(), w.pair.clone());
    let router = ILbRouter(w.router.clone());
    assert_eq!(router.address, w.router.address);
    let factory = router.get_factory(querier()).unwrap().factory;
    assert_eq!(factory, w.factory.address);

    let price = Uint256::from(1u8) << 128;
    let answer = router.get_price_from_id(querier(), lb_pair.clone(), ID_ONE);
    assert_eq!(answer.unwrap(), price);
    let answer = router.get_id_from_price(querier(), lb_pair.clone(), price);
    assert_eq!(answer.unwrap(), ID_ONE);

    let pair = lb_pair::ILbPair(lb_pair.clone());
    assert_eq!(pair.get_token_x(querier()).unwrap(), token(&w.token_x));
    assert_eq!(pair.get_token_y(querier()).unwrap(), token(&w.token_y));

    let amount = Uint128::new(300_000_000);
    let ours = router.get_swap_out(querier(), lb_pair.clone(), amount, true);
    let theirs = pair.get_swap_out(querier(), amount, true).unwrap();
    assert_eq!(ours.unwrap().amount_out, theirs.amount_out);
    let ours = router.get_swap_in(querier(), lb_pair, amount, true);
    let theirs = pair.get_swap_in(querier(), amount, true).unwrap();
    assert_eq!(ours.unwrap().amount_in, theirs.amount_in);
}

/// A contract that pretends to be a token, and writes down the viewing keys that it is given.
mod spy {
    use crate::harness::{wrap, World};
    use cosmwasm_schema::cw_serde;
    use cosmwasm_std::{
        to_binary, Binary, ContractInfo, Deps, DepsMut, Empty, Env, MessageInfo, Response,
        StdResult,
    };
    use secret_toolkit::storage::Item;
    use shade_protocol::{multi_test::Executor, snip20};

    static KEY: Item<String> = Item::new(b"key");

    #[cw_serde]
    pub enum SpyQuery {
        Key {},
    }

    fn instantiate(_: DepsMut, _: Env, _: MessageInfo, _: Empty) -> StdResult<Response> {
        Ok(Response::new())
    }

    fn execute(
        deps: DepsMut,
        _: Env,
        _: MessageInfo,
        msg: snip20::ExecuteMsg,
    ) -> StdResult<Response> {
        if let snip20::ExecuteMsg::SetViewingKey { key, .. } = msg {
            KEY.save(deps.storage, &key)?;
        }
        Ok(Response::new())
    }

    fn query(deps: Deps, _: Env, _: SpyQuery) -> StdResult<Binary> {
        to_binary(&KEY.load(deps.storage)?)
    }

    pub fn deploy(w: &mut World) -> ContractInfo {
        let code = w
            .app
            .store_code(Box::new(wrap(execute, instantiate, query)));
        w.app
            .instantiate_contract(code, w.admin.clone(), &Empty {}, &[], "spy", None)
            .unwrap()
    }
}

#[test]
fn a_false_token_cannot_read_other_balances_of_the_router() {
    let mut w = world();
    let (x, router) = (w.token_x.clone(), w.router.clone());
    let (first, second) = (spy::deploy(&mut w), spy::deploy(&mut w));
    let keys: Vec<String> = [&first, &second, &first]
        .iter()
        .map(|spy| {
            let register = ExecuteMsg::Register {
                address: spy.address.to_string(),
                code_hash: spy.code_hash.clone(),
            };
            w.exec_router(&addr("mallory"), &register).unwrap();
            w.query(spy, &spy::SpyQuery::Key {}).unwrap()
        })
        .collect();
    assert_eq!(keys[0], keys[2]);
    assert_ne!(keys[0], keys[1]);
    assert_eq!(keys[0].len(), 44, "not 32 bytes in base64");

    for key in keys {
        let query = snip20::QueryMsg::Balance {
            address: router.address.to_string(),
            key,
        };
        let answer = w.query::<snip20::QueryAnswer>(&x, &query);
        assert!(
            !matches!(answer, Ok(snip20::QueryAnswer::Balance { .. })),
            "the key works for another token"
        );
    }
}

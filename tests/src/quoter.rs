//! The quoter finds the best pair for each swap on a route.

use crate::{compat, harness::*};
use cosmwasm_std::{to_binary, ContractInfo, StdResult, Uint128, Uint64};
use liquidity_book::interfaces::{
    lb_factory,
    lb_pair::{self, ContractStatus},
    lb_quoter::*,
    lb_router,
};

/// Three pairs of X and Y, and one of Y and Z:
/// - bin step 10: a fee of 0.05%, and little liquidity
/// - bin step 25: a fee of 0.125%, and a lot of liquidity
/// - bin step 15: no liquidity
fn world() -> World {
    let mut w = World::new();
    let alice = addr("alice");
    let (x, y, z) = (w.token_x.clone(), w.token_y.clone(), w.token_z.clone());
    w.deposit(&alice, &alice, 1_000_000, 1_000_000, spread(ID_ONE, 1))
        .unwrap();
    w.set_preset(25, false).unwrap();
    w.set_preset(15, false).unwrap();
    w.create_pair(&x, &y, ID_ONE, 15).unwrap();
    for (a, b, bin_step) in [(&x, &y, 25), (&y, &z, 10)] {
        let pair = w.create_pair(a, b, ID_ONE, bin_step).unwrap();
        for t in [a, b] {
            w.fund(&alice, t, 1_000_000_000);
            w.transfer(&alice, &pair.address, t, 1_000_000_000);
        }
        let mint = lb_pair::ExecuteMsg::Mint {
            to: "alice".into(),
            liquidity_configs: spread(ID_ONE, 1),
            refund_to: "alice".into(),
        };
        w.exec(&alice, &pair, &mint).unwrap();
    }
    compat::register_tokens(&mut w);
    w
}

fn amount_in(w: &World, route: &[&ContractInfo], amount_in: u128) -> StdResult<Quote> {
    let route = route.iter().map(|info| token(info)).collect();
    let amount_in = Uint128::new(amount_in);
    w.query(
        &w.quoter,
        &QueryMsg::FindBestPathFromAmountIn { route, amount_in },
    )
}

fn amount_out(w: &World, route: &[&ContractInfo], amount_out: u128) -> StdResult<Quote> {
    let route = route.iter().map(|info| token(info)).collect();
    let amount_out = Uint128::new(amount_out);
    w.query(
        &w.quoter,
        &QueryMsg::FindBestPathFromAmountOut { route, amount_out },
    )
}

fn amounts(quote: &Quote) -> Vec<u128> {
    quote.amounts.iter().map(|amount| amount.u128()).collect()
}

#[test]
fn the_quoter_knows_its_contracts() {
    let w = world();
    let factory: FactoryV2_2Response = w.query(&w.quoter, &QueryMsg::GetFactoryV2_2 {}).unwrap();
    let router: RouterV2_2Response = w.query(&w.quoter, &QueryMsg::GetRouterV2_2 {}).unwrap();
    assert_eq!(
        (factory.factory_v2_2, router.router_v2_2),
        (w.factory.clone(), w.router.clone())
    );
}

#[test]
fn the_cheapest_pair_that_is_big_enough_wins() {
    let w = world();
    let (x, y) = (w.token_x.clone(), w.token_y.clone());
    for route in [[&x, &y], [&y, &x]] {
        // the small pair is cheaper
        let quote = amount_in(&w, &route, 100_000).unwrap();
        assert_eq!(
            (quote.bin_steps.as_slice(), amounts(&quote)),
            (&[10][..], vec![100_000, 99_950])
        );
        assert_eq!(quote.fees[0].u128(), 500_000_000_000_000); // 0.05% of 1e18
        assert_eq!(quote.pairs, [w.pair.clone()]);
        let quote = amount_out(&w, &route, 99_950).unwrap();
        assert_eq!(
            (quote.bin_steps.as_slice(), amounts(&quote)),
            (&[10][..], vec![100_000, 99_950])
        );

        // and cannot do this
        let quote = amount_in(&w, &route, 10_000_000).unwrap();
        assert_eq!(quote.bin_steps, [25]);
        assert_eq!(amounts(&quote), [10_000_000, 9_987_500]);
        let quote = amount_out(&w, &route, 9_987_500).unwrap();
        assert_eq!(quote.bin_steps, [25]);
        assert_eq!(amounts(&quote), [10_000_000, 9_987_500]);
    }
}

#[test]
fn virtual_amounts_have_fees_but_no_slippage() {
    let mut w = world();
    let (alice, x, y) = (addr("alice"), w.token_x.clone(), w.token_y.clone());
    // the first pair gets more bins, so that a swap can move its price
    w.deposit(&alice, &alice, 5_000_000, 5_000_000, spread(ID_ONE, 5))
        .unwrap();
    let small = amount_in(&w, &[&x, &y], 100_000).unwrap();
    assert_eq!(small.virtual_amounts_without_slippage, small.amounts);

    for quote in [
        amount_in(&w, &[&x, &y], 4_000_000).unwrap(),
        amount_out(&w, &[&x, &y], 4_000_000).unwrap(),
    ] {
        let (real, without) = (&quote.amounts, &quote.virtual_amounts_without_slippage);
        if quote.bin_steps == [10] {
            // slippage makes the real result worse
            assert!(real[1] < without[1] || real[0] > without[0], "{quote:?}");
        }
        assert_eq!(quote.versions, [lb_router::Version::V2_2]);
    }
}

/// One X costs two Y. A swap inside of one bin has no slippage, in any direction.
#[test]
fn virtual_amounts_follow_the_price() {
    let two = ID_ONE + 694; // 1.001^694 = 2.001
    let mut w = World::with_active_id(two);
    let (alice, x, y) = (addr("alice"), w.token_x.clone(), w.token_y.clone());
    w.deposit(&alice, &alice, 1_000_000, 1_000_000, spread(two, 1))
        .unwrap();
    for (route, expected) in [([&x, &y], 200_000), ([&y, &x], 50_000)] {
        for quote in [
            amount_in(&w, &route, 100_000).unwrap(),
            amount_out(&w, &route, expected).unwrap(),
        ] {
            let real = amounts(&quote);
            assert!(real[0].abs_diff(100_000) < 200, "{real:?}");
            assert!(real[1].abs_diff(expected) < 200, "{real:?}");
            for (i, without) in quote.virtual_amounts_without_slippage.iter().enumerate() {
                assert!(without.u128().abs_diff(real[i]) <= 2, "{quote:?}");
            }
        }
    }
}

#[test]
fn a_quote_is_a_path_for_the_router() {
    for letters in ["xyz", "zyx", "xy"] {
        for exact_out in [false, true] {
            let mut w = world();
            let (bob, router) = (addr("bob"), w.router.clone());
            let route = w.tokens(letters);
            let route: Vec<&ContractInfo> = route.iter().collect();
            let quote = if exact_out {
                amount_out(&w, &route, 77_777).unwrap()
            } else {
                amount_in(&w, &route, 77_777).unwrap()
            };
            let (pay, get) = (quote.amounts[0], *quote.amounts.last().unwrap());
            let path = lb_router::Path {
                pair_bin_steps: quote.bin_steps.clone(),
                versions: quote.versions.clone(),
                token_path: quote.route.clone(),
            };
            let (to, deadline) = ("carol".to_string(), Uint64::new(START_TIME));
            let msg = if exact_out {
                lb_router::ExecuteMsg::SwapTokensForExactTokens {
                    amount_out: get,
                    amount_in_max: pay,
                    path,
                    to,
                    deadline,
                }
            } else {
                lb_router::ExecuteMsg::SwapExactTokensForTokens {
                    amount_in: pay,
                    amount_out_min: get,
                    path,
                    to,
                    deadline,
                }
            };
            w.fund(&bob, route[0], pay.u128());
            w.send(
                &bob,
                &router,
                route[0],
                pay.u128(),
                to_binary(&msg).unwrap(),
            )
            .unwrap();
            assert!(w.balance(&addr("carol"), route[route.len() - 1]) >= get.u128());
        }
    }
}

#[test]
fn pairs_that_cannot_be_used_are_left_out() {
    let mut w = world();
    let (admin, x, y) = (w.admin.clone(), w.token_x.clone(), w.token_y.clone());
    let step = |w: &World| {
        let there = amount_in(w, &[&x, &y], 1_000).unwrap().bin_steps;
        assert_eq!(there, amount_out(w, &[&x, &y], 1_000).unwrap().bin_steps);
        there[0]
    };
    let ignore = |bin_step, ignored| lb_factory::ExecuteMsg::SetLbPairIgnored {
        token_x: token(&x),
        token_y: token(&y),
        bin_step,
        ignored,
    };
    assert_eq!(step(&w), 10);
    w.exec_factory(&admin, &ignore(10, true)).unwrap();
    assert_eq!(step(&w), 25);
    w.exec_factory(&admin, &ignore(10, false)).unwrap();

    for status in [ContractStatus::FreezeAll, ContractStatus::LpWithdrawOnly] {
        compat::set_pair_status(&mut w, status).unwrap();
        assert_eq!(step(&w), 25);
    }
    // nothing is left
    w.exec_factory(&admin, &ignore(25, true)).unwrap();
    for quote in [
        amount_in(&w, &[&x, &y], 1_000),
        amount_out(&w, &[&x, &y], 1_000),
    ] {
        let error = quote.unwrap_err().to_string();
        assert!(error.contains("No pair can swap this amount"), "{error}");
    }
}

#[test]
fn impossible_routes_are_errors() {
    let w = world();
    let (x, y, z) = (&w.token_x, &w.token_y, &w.token_z);
    let check = |route: &[&ContractInfo], amount: u128, expected: &str| {
        for quote in [amount_in(&w, route, amount), amount_out(&w, route, amount)] {
            let error = quote.unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    };
    check(&[], 1_000, "at least two tokens");
    check(&[x], 1_000, "at least two tokens");
    // the error names the step of the route that is impossible
    let no_pair = |from: &ContractInfo, to: &ContractInfo| {
        format!(
            "No pair can swap this amount of {} for {}!",
            from.address, to.address
        )
    };
    check(&[x, z], 1_000, &no_pair(x, z)); // no such pair
    check(&[x, y, x, z], 1_000, &no_pair(x, z));
    check(&[x, z, y, x], 1_000, &no_pair(x, z));
    for amount in [0, 2_000_000_000, u128::MAX] {
        check(&[x, y], amount, &no_pair(x, y));
    }
}

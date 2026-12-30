//! Every message of the pair, apart from the ones about its liquidity tokens.

use crate::{attacker, compat, harness::*, spy};
use cosmwasm_std::{Addr, Uint128, Uint256};
use liquidity_book::{
    interfaces::{lb_factory, lb_pair::*},
    libraries::{Bytes32, LiquidityConfigurations},
};

const IDS: std::ops::Range<u32> = ID_ONE - 60..ID_ONE + 60;

fn swap_msg(swap_for_y: bool, to: &Addr) -> ExecuteMsg {
    ExecuteMsg::Swap {
        swap_for_y,
        to: to.to_string(),
    }
}

fn mint_msg(
    to: &str,
    liquidity_configs: Vec<LiquidityConfigurations>,
    refund_to: &str,
) -> ExecuteMsg {
    ExecuteMsg::Mint {
        to: to.to_string(),
        liquidity_configs,
        refund_to: refund_to.to_string(),
    }
}

/// Alice has liquidity in five bins on each side.
fn world() -> World {
    let mut w = World::new();
    let alice = addr("alice");
    w.deposit(
        &alice,
        &alice,
        1_000_000_000,
        1_000_000_000,
        spread(ID_ONE, 5),
    )
    .unwrap();
    w
}

fn raw_amounts(res: &shade_protocol::multi_test::AppResponse) -> (u128, u128) {
    let bytes: Bytes32 = res.data.as_ref().unwrap().as_slice().try_into().unwrap();
    decode(&bytes)
}

/// The fees of all bins, as the events tell them.
fn swap_fees(res: &shade_protocol::multi_test::AppResponse) -> u128 {
    let fees = event_attributes(res, "swap", "total_fees");
    fees.iter()
        .map(|fee| {
            let bytes = cosmwasm_std::Binary::from_base64(fee).unwrap();
            let (x, y) = decode(&bytes.as_slice().try_into().unwrap());
            x + y
        })
        .sum()
}

// ---- swap ----

#[test]
fn swaps_work_in_both_directions() {
    let mut w = world();
    let (bob, x, y) = (addr("bob"), w.token_x.clone(), w.token_y.clone());

    for swap_for_y in [true, false] {
        // the active bin has the price 1 and a fee of 0.05%
        let quote: SwapOutResponse = w.query_pair(&QueryMsg::GetSwapOut {
            amount_in: Uint128::new(1_000_000),
            swap_for_y,
        });
        assert_eq!((quote.amount_out.u128(), quote.fee.u128()), (999_500, 500));
        let before = (w.balance(&bob, &x), w.balance(&bob, &y));
        let res = w.swap(&bob, swap_for_y, 1_000_000).unwrap();
        let out = if swap_for_y {
            (0, 999_500)
        } else {
            (999_500, 0)
        };
        assert_eq!(raw_amounts(&res), out);
        assert_eq!(
            (w.balance(&bob, &x), w.balance(&bob, &y)),
            (before.0 + out.0, before.1 + out.1)
        );
        // the protocol gets 10% of the fee
        let fees = w.protocol_fees();
        assert_eq!(if swap_for_y { fees.0 } else { fees.1 }, 50);
        w.assert_solvent(IDS);
    }
}

#[test]
fn a_swap_can_cross_bins_and_pay_somebody_else() {
    let mut w = world();
    let (bob, carol, y) = (addr("bob"), addr("carol"), w.token_y.clone());
    w.pay_pair(&bob, 500_000_000, 0);
    let res = w.exec_pair(&bob, &swap_msg(true, &carol)).unwrap();
    let out = raw_amounts(&res).1;
    assert_eq!(w.balance(&carol, &y), out);
    assert_eq!(w.balance(&bob, &y), 0);
    assert_eq!(w.active_id(), ID_ONE - 2);
    // each bin further down has a lower price, and more volatility means a higher fee
    assert!(out < 499_750_000 && out > 495_000_000, "{out}");
    let ids = event_attributes(&res, "swap", "id");
    assert_eq!(
        ids,
        [ID_ONE, ID_ONE - 1, ID_ONE - 2].map(|id| id.to_string())
    );
    w.assert_solvent(IDS);
}

#[test]
fn a_swap_needs_a_payment_in_the_right_token() {
    let mut w = world();
    let bob = addr("bob");
    for swap_for_y in [true, false] {
        assert_fails(
            w.exec_pair(&bob, &swap_msg(swap_for_y, &bob)),
            "Insufficient amount in",
        );
    }
    w.pay_pair(&bob, 1_000, 0);
    assert_fails(
        w.exec_pair(&bob, &swap_msg(false, &bob)),
        "Insufficient amount in",
    );
    // too little to buy anything
    let mut w = world();
    w.pay_pair(&bob, 1, 0);
    assert_fails(
        w.exec_pair(&bob, &swap_msg(true, &bob)),
        "Insufficient amount out",
    );
}

#[test]
fn a_swap_cannot_take_more_than_there_is() {
    let mut w = world();
    let (bob, x) = (addr("bob"), w.token_x.clone());
    w.pay_pair(&bob, 2_000_000_000, 0);
    assert_fails(
        w.exec_pair(&bob, &swap_msg(true, &bob)),
        "Not enough liquidity",
    );
    assert_eq!(w.balance(&bob, &x), 0); // sent to the pair, which is why there is a router
    w.assert_solvent(IDS);

    let mut empty = World::new();
    empty.pay_pair(&bob, 1_000, 0);
    assert_fails(
        empty.exec_pair(&bob, &swap_msg(true, &bob)),
        "Not enough liquidity",
    );
}

#[test]
fn swaps_need_a_valid_recipient() {
    let mut w = world();
    let (bob, pair) = (addr("bob"), w.pair.address.clone());
    w.pay_pair(&bob, 1_000_000, 0);
    assert_fails(
        w.exec_pair(&bob, &swap_msg(true, &pair)),
        "cannot be the recipient",
    );
    w.exec_pair(&bob, &swap_msg(true, &addr("X")))
        .expect_err("not an address");
    w.exec_pair(&bob, &swap_msg(true, &bob)).unwrap();
}

#[test]
fn quotes_match_real_swaps() {
    for (swap_for_y, amount) in [
        (true, 1_000),
        (true, 199_999_999),
        (true, 900_000_000),
        (false, 7),
        (false, 654_321_987),
    ] {
        let mut w = world();
        let bob = addr("bob");
        let quote: SwapOutResponse = w.query_pair(&QueryMsg::GetSwapOut {
            amount_in: Uint128::new(amount),
            swap_for_y,
        });
        assert_eq!(quote.amount_in_left.u128(), 0);
        let res = w.swap(&bob, swap_for_y, amount).unwrap();
        let (out_x, out_y) = raw_amounts(&res);
        assert_eq!(out_x + out_y, quote.amount_out.u128());
        assert_eq!(swap_fees(&res), quote.fee.u128());

        // paying what the other quote asks for gives at least that amount
        let mut w = world();
        let quote: SwapInResponse = w.query_pair(&QueryMsg::GetSwapIn {
            amount_out: Uint128::new(amount),
            swap_for_y,
        });
        assert_eq!(quote.amount_out_left.u128(), 0);
        let res = w.swap(&bob, swap_for_y, quote.amount_in.u128()).unwrap();
        let (out_x, out_y) = raw_amounts(&res);
        // the fee of the last bin is calculated the other way round
        let fee = quote.fee.u128();
        assert!(fee > 0 && swap_fees(&res).abs_diff(fee) <= 1, "{fee}");
        assert!(
            out_x + out_y >= amount,
            "asked for {amount}, got {}",
            out_x + out_y
        );
    }
}

#[test]
fn quotes_say_what_is_missing() {
    let w = world();
    let quote: SwapOutResponse = w.query_pair(&QueryMsg::GetSwapOut {
        amount_in: Uint128::new(5_000_000_000),
        swap_for_y: true,
    });
    assert_eq!(quote.amount_out.u128(), 1_000_000_000);
    assert!(quote.amount_in_left.u128() > 3_900_000_000);
    let quote: SwapInResponse = w.query_pair(&QueryMsg::GetSwapIn {
        amount_out: Uint128::new(5_000_000_000),
        swap_for_y: false,
    });
    assert_eq!(quote.amount_out_left.u128(), 4_000_000_000);
}

// ---- mint ----

#[test]
fn a_deposit_returns_what_it_does_not_use() {
    let mut w = World::new();
    let (alice, bob, x, y) = (
        addr("alice"),
        addr("bob"),
        w.token_x.clone(),
        w.token_y.clone(),
    );
    w.pay_pair(&alice, 1_000_000, 2_000_000);
    let msg = mint_msg(
        "alice",
        vec![config(ID_ONE, 60, 50), config(ID_ONE + 1, 30, 0)],
        "bob",
    );
    let res = w.exec_pair(&alice, &msg).unwrap();

    let answer: MintResponse = data(&res);
    assert_eq!(decode(&answer.amounts_received), (1_000_000, 2_000_000));
    assert_eq!(decode(&answer.amounts_left), (100_000, 1_000_000));
    assert_eq!(
        (w.balance(&bob, &x), w.balance(&bob, &y)),
        (100_000, 1_000_000)
    );
    assert_eq!(w.bin(ID_ONE), (600_000, 1_000_000));
    assert_eq!(w.bin(ID_ONE + 1), (300_000, 0));
    for (id, minted) in [ID_ONE, ID_ONE + 1]
        .into_iter()
        .zip(answer.liquidity_minted)
    {
        assert_eq!(w.lp_balance(&alice, id), minted);
        assert_eq!(w.total_supply(id), minted);
    }
    w.assert_solvent(IDS);
}

#[test]
fn bad_deposits_are_refused() {
    let mut w = world();
    let (bob, pair) = (addr("bob"), w.pair.address.to_string());
    w.pay_pair(&bob, 1_000_000, 1_000_000);
    let good = vec![config(ID_ONE, 100, 100)];
    // 101% of X in one entry, which `new` refuses to build
    let mut over = Bytes32::default();
    over[..3].copy_from_slice(&ID_ONE.to_le_bytes()[..3]);
    over[11..19].copy_from_slice(&(PRECISION / 100 * 101).to_le_bytes());

    let cases = [
        (
            mint_msg("bob", vec![], "bob"),
            "Empty liquidity configurations",
        ),
        (mint_msg("X", good.clone(), "bob"), ""),
        (mint_msg("bob", good.clone(), "X"), ""),
        (
            mint_msg(&pair, good.clone(), "bob"),
            "cannot be the recipient",
        ),
        (
            mint_msg("bob", good.clone(), &pair),
            "cannot be the recipient",
        ),
        (
            mint_msg("bob", vec![LiquidityConfigurations(over)], "bob"),
            "must not exceed",
        ),
        // more than everything, in two entries
        (
            mint_msg(
                "bob",
                vec![config(ID_ONE + 1, 60, 0), config(ID_ONE + 2, 60, 0)],
                "bob",
            ),
            "",
        ),
        // X belongs above the price, and Y below it
        (
            mint_msg("bob", vec![config(ID_ONE - 1, 1, 0)], "bob"),
            "Composition Factor Flawed",
        ),
        (
            mint_msg("bob", vec![config(ID_ONE + 1, 0, 1)], "bob"),
            "Composition Factor Flawed",
        ),
        (
            mint_msg("bob", vec![config(ID_ONE + 1, 0, 0)], "bob"),
            "Zero Shares",
        ),
        // no price for this bin
        (
            mint_msg("bob", vec![config((1 << 24) - 1, 1, 0)], "bob"),
            "",
        ),
    ];
    for (msg, error) in cases {
        assert_fails(w.exec_pair(&bob, &msg), error);
    }
    w.exec_pair(&bob, &mint_msg("bob", good, "bob")).unwrap();
    w.assert_solvent(IDS);
}

#[test]
fn a_deposit_without_a_payment_is_refused() {
    let mut w = world();
    let bob = addr("bob");
    let msg = mint_msg("bob", vec![config(ID_ONE, 100, 100)], "bob");
    assert_fails(w.exec_pair(&bob, &msg), "Zero Shares");
}

// ---- burn ----

#[test]
fn a_withdrawal_returns_the_share_of_the_bin() {
    let mut w = World::new();
    let (alice, bob, x, y) = (
        addr("alice"),
        addr("bob"),
        w.token_x.clone(),
        w.token_y.clone(),
    );
    w.deposit(&alice, &alice, 4_000_000, 8_000_000, spread(ID_ONE, 1))
        .unwrap();
    let quarter = w.lp_balance(&alice, ID_ONE) / Uint256::from(4u8);
    let res = w
        .burn(&alice, &alice, &bob, vec![ID_ONE], vec![quarter])
        .unwrap();
    let answer: BurnResponse = data(&res);
    assert_eq!(
        answer.amounts.iter().map(decode).collect::<Vec<_>>(),
        [(1_000_000, 2_000_000)]
    );
    assert_eq!(
        (w.balance(&bob, &x), w.balance(&bob, &y)),
        (1_000_000, 2_000_000)
    );
    assert_eq!(w.bin(ID_ONE), (3_000_000, 6_000_000));
    assert_eq!(w.total_supply(ID_ONE), w.lp_balance(&alice, ID_ONE));
    w.assert_solvent(IDS);
}

#[test]
fn everything_can_be_withdrawn() {
    let mut w = world();
    let alice = addr("alice");
    let ids: Vec<u32> = (ID_ONE - 4..=ID_ONE + 4).collect();
    let amounts = ids.iter().map(|id| w.lp_balance(&alice, *id)).collect();
    w.burn(&alice, &alice, &alice, ids, amounts).unwrap();
    assert_eq!(w.reserves(), (0, 0));
    assert_eq!(w.pair_balances(), (0, 0));
    let bins: AllBinsResponse = w.query_pair(&QueryMsg::GetAllBins {
        id: None,
        page: None,
        page_size: None,
    });
    assert_eq!(bins.reserves, []);
    // and the pair still works afterwards
    w.deposit(&alice, &alice, 1_000_000, 1_000_000, spread(ID_ONE, 2))
        .unwrap();
    w.swap(&alice, true, 100_000).unwrap();
    w.assert_solvent(IDS);
}

#[test]
fn bad_withdrawals_are_refused() {
    let mut w = world();
    let (alice, bob, pair) = (addr("alice"), addr("bob"), w.pair.address.clone());
    let all = w.lp_balance(&alice, ID_ONE);
    let one = Uint256::one();
    let cases: Vec<(&Addr, Vec<u32>, Vec<Uint256>, &str)> = vec![
        (&alice, vec![], vec![], "Invalid input"),
        (&alice, vec![ID_ONE, ID_ONE + 1], vec![one], "Invalid input"),
        (&alice, vec![ID_ONE], vec![one, one], "Invalid input"),
        (
            &alice,
            vec![ID_ONE],
            vec![Uint256::zero()],
            "Zero amount for bin",
        ),
        (&alice, vec![ID_ONE], vec![one], "Zero amounts out for bin"),
        (&alice, vec![ID_ONE], vec![all + one], "exceed"),
        (&alice, vec![ID_ONE, ID_ONE], vec![all, all], "exceed"), // the same bin twice
        (&alice, vec![ID_ONE + 50], vec![one], "exceed"),
        (&pair, vec![ID_ONE], vec![all], "cannot be the recipient"),
    ];
    for (to, ids, amounts, error) in cases {
        assert_fails(w.burn(&alice, &alice, to, ids, amounts), error);
    }
    assert_fails(
        w.burn(&bob, &alice, &bob, vec![ID_ONE], vec![all]),
        "not approved",
    );
    assert_eq!(w.lp_balance(&alice, ID_ONE), all);
}

// ---- protocol fees ----

#[test]
fn protocol_fees_go_to_the_fee_recipient_only() {
    let mut w = world();
    let (recipient, x, y) = (
        w.fee_recipient.clone(),
        w.token_x.clone(),
        w.token_y.clone(),
    );
    let collect = ExecuteMsg::CollectProtocolFees {};
    // nothing to collect is not an error, because the fee recipient may be a contract that does
    // this for many pairs at once
    assert_eq!(
        raw_amounts(&w.exec_pair(&recipient, &collect).unwrap()),
        (0, 0)
    );

    w.swap(&addr("bob"), true, 100_000_000).unwrap();
    w.swap(&addr("bob"), false, 50_000_000).unwrap();
    for sender in ["alice", "admin", "mallory"] {
        assert_fails(
            w.exec_pair(&addr(sender), &collect),
            "Only the Protocol Fee Recipient",
        );
    }
    let fees = w.protocol_fees();
    assert!(fees.0 > 1 && fees.1 > 1);
    let reserves = w.reserves();
    let res = w.exec_pair(&recipient, &collect).unwrap();
    assert_eq!(raw_amounts(&res), (fees.0 - 1, fees.1 - 1));
    assert_eq!(
        (w.balance(&recipient, &x), w.balance(&recipient, &y)),
        (fees.0 - 1, fees.1 - 1)
    );
    assert_eq!(w.protocol_fees(), (1, 1));
    assert_eq!(w.reserves(), reserves, "liquidity providers paid for this");
    w.assert_solvent(IDS);
    assert_eq!(
        raw_amounts(&w.exec_pair(&recipient, &collect).unwrap()),
        (0, 0)
    );
}

// ---- oracle ----

#[test]
fn the_oracle_can_grow_but_not_shrink() {
    let mut w = world();
    let bob = addr("bob");
    let grow = |new_length| ExecuteMsg::IncreaseOracleLength { new_length };
    let oracle =
        |w: &World| w.query_pair::<OracleParametersResponse>(&QueryMsg::GetOracleParameters {});
    assert_eq!((oracle(&w).size, oracle(&w).active_size), (0, 0));

    assert_fails(w.exec_pair(&bob, &grow(0)), "New length too small");
    w.exec_pair(&bob, &grow(3)).unwrap(); // anybody can pay for more storage
    assert_fails(w.exec_pair(&bob, &grow(3)), "New length too small");
    assert_fails(w.exec_pair(&bob, &grow(2)), "New length too small");
    w.exec_pair(&bob, &grow(5)).unwrap();
    assert_eq!(oracle(&w).size, 5);

    for _ in 0..7 {
        w.advance_time(130);
        w.swap(&bob, true, 1_000_000).unwrap();
    }
    let parameters = oracle(&w);
    assert_eq!((parameters.size, parameters.active_size), (5, 5));
    assert!(parameters.last_updated > parameters.first_timestamp);
    let sample: OracleSampleAtResponse = w.query_pair(&QueryMsg::GetOracleSampleAt {
        lookup_timestamp: parameters.last_updated,
    });
    assert!(sample.sample.cumulative_id > 0);
    let old = QueryMsg::GetOracleSampleAt {
        lookup_timestamp: parameters.first_timestamp - 1,
    };
    let error = w.query_error(&w.pair, &old);
    assert!(error.contains("too old"), "{error}");
}

// ---- messages of the factory ----

#[test]
fn only_the_factory_can_configure_a_pair() {
    let mut w = world();
    let messages = [
        ExecuteMsg::SetStaticFeeParameters {
            base_factor: 1,
            filter_period: 0,
            decay_period: 0,
            reduction_factor: 0,
            variable_fee_control: 0,
            protocol_share: 0,
            max_volatility_accumulator: 0,
        },
        ExecuteMsg::SetHooksParameters {
            hooks_parameters: None,
            on_hooks_set_data: None,
        },
        ExecuteMsg::ForceDecay {},
        ExecuteMsg::UpdateCodeHashes {
            token_x_code_hash: "x".into(),
            token_y_code_hash: "y".into(),
            factory_code_hash: "factory".into(),
        },
    ];
    for msg in &messages {
        // not even its owner, who has to go through the factory
        for sender in ["admin", "mallory", "fee_recipient"] {
            assert_fails(
                w.exec_pair(&addr(sender), msg),
                "Only the Factory can do that!",
            );
        }
    }
}

#[test]
fn only_a_factory_can_create_a_pair() {
    use shade_protocol::multi_test::Executor;
    let mut w = World::new();
    let msg = InstantiateMsg {
        factory: w.factory.clone(),
        token_x: token(&w.token_x),
        token_y: token(&w.token_y),
        bin_step: 10,
        pair_parameters: liquidity_book::interfaces::lb_factory::StaticFeeParameters {
            base_factor: 1,
            filter_period: 0,
            decay_period: 0,
            reduction_factor: 0,
            variable_fee_control: 0,
            protocol_share: 0,
            max_volatility_accumulator: 0,
        },
        active_id: ID_ONE,
    };
    let code = w.app.store_code(compat::pair());
    let res = w
        .app
        .instantiate_contract(code, addr("mallory"), &msg, &[], "fake", None);
    assert_fails(res, "Only the Factory can do that!");
}

#[test]
fn a_forced_decay_lowers_the_fee() {
    let mut w = world();
    let (admin, bob) = (w.admin.clone(), addr("bob"));
    let volatility = |w: &World| {
        w.query_pair::<VariableFeeParametersResponse>(&QueryMsg::GetVariableFeeParameters {})
    };
    w.swap(&bob, true, 700_000_000).unwrap();
    let before = volatility(&w);
    assert!(before.volatility_accumulator >= 30_000, "{before:?}");
    let pair = w
        .pair_info(&w.token_x.clone(), &w.token_y.clone(), 10)
        .unwrap()
        .lb_pair;
    let decay = liquidity_book::interfaces::lb_factory::ExecuteMsg::ForceDecay { pair };
    w.exec_factory(&admin, &decay).unwrap();
    let after = volatility(&w);
    assert_eq!(after.id_reference, w.active_id());
    // the reduction factor is 50%
    assert_eq!(
        after.volatility_reference,
        before.volatility_accumulator / 2
    );
}

// ---- status ----

#[test]
fn only_the_owner_of_the_factory_can_pause_a_pair() {
    let mut w = world();
    let freeze = ExecuteMsg::SetContractStatus {
        contract_status: ContractStatus::FreezeAll,
    };
    for sender in [
        addr("mallory"),
        addr("alice"),
        w.fee_recipient.clone(),
        w.factory.address.clone(),
    ] {
        assert_fails(
            w.exec_pair(&sender, &freeze),
            "Only the owner of the Factory",
        );
    }
    w.exec_pair(&addr("admin"), &freeze).unwrap();
    let status: ContractStatusResponse = w.query_pair(&QueryMsg::GetContractStatus {});
    assert_eq!(status.contract_status, ContractStatus::FreezeAll);
}

#[test]
fn a_pause_stops_the_right_messages() {
    let blocked = "blocked by contract status";
    let (alice, bob) = (addr("alice"), addr("bob"));
    for status in [
        ContractStatus::Active,
        ContractStatus::LpWithdrawOnly,
        ContractStatus::FreezeAll,
    ] {
        let trade = status == ContractStatus::Active;
        let withdraw = status != ContractStatus::FreezeAll;
        let mut w = world();
        let recipient = w.fee_recipient.clone();
        let shares = w.lp_balance(&alice, ID_ONE);
        compat::set_pair_status(&mut w, status).unwrap();
        w.pay_pair(&bob, 1_000_000, 1_000_000);

        let cases = [
            (trade, &bob, swap_msg(true, &bob)),
            (
                trade,
                &bob,
                mint_msg("bob", vec![config(ID_ONE, 0, 100)], "bob"),
            ),
            (
                trade,
                &alice,
                ExecuteMsg::BatchTransferFrom {
                    from: "alice".into(),
                    to: "bob".into(),
                    ids: vec![ID_ONE],
                    amounts: vec![Uint256::one()],
                },
            ),
            (
                trade,
                &bob,
                ExecuteMsg::IncreaseOracleLength { new_length: 2 },
            ),
            (
                withdraw,
                &alice,
                ExecuteMsg::Burn {
                    from: "alice".into(),
                    to: "alice".into(),
                    ids: vec![ID_ONE],
                    amounts_to_burn: vec![shares / Uint256::from(2u8)],
                },
            ),
            (
                withdraw,
                &alice,
                ExecuteMsg::ApproveForAll {
                    spender: "bob".into(),
                    approved: true,
                },
            ),
            (withdraw, &recipient, ExecuteMsg::CollectProtocolFees {}),
            (
                true,
                &alice,
                ExecuteMsg::SetViewingKey {
                    key: "key".into(),
                    padding: None,
                },
            ),
            (
                true,
                &alice,
                ExecuteMsg::CreateViewingKey {
                    entropy: "e".into(),
                    padding: None,
                },
            ),
            (
                true,
                &alice,
                ExecuteMsg::RevokePermit {
                    permit_name: "p".into(),
                    padding: None,
                },
            ),
        ];
        for (allowed, sender, msg) in cases {
            let res = w.exec_pair(sender, &msg);
            if allowed {
                res.unwrap();
            } else {
                assert_fails(res, blocked);
            }
        }
        // the owner can always go back
        compat::set_pair_status(&mut w, ContractStatus::Active).unwrap();
        w.swap(&bob, false, 1_000_000).unwrap();
    }
}

// ---- queries ----

#[test]
fn bins_can_be_looked_up() {
    let w = world();
    let bins: BinsResponse = w.query_pair(&QueryMsg::GetBins {
        ids: vec![ID_ONE + 1, 5, ID_ONE],
    });
    let found: Vec<_> = bins
        .0
        .iter()
        .map(|bin| {
            (
                bin.bin_id,
                bin.bin_reserve_x.u128(),
                bin.bin_reserve_y.u128(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (ID_ONE + 1, 200_000_000, 0),
            (5, 0, 0),
            (ID_ONE, 200_000_000, 200_000_000)
        ]
    );

    let next = |swap_for_y, id| {
        w.query_pair::<NextNonEmptyBinResponse>(&QueryMsg::GetNextNonEmptyBin { swap_for_y, id })
            .next_id
    };
    assert_eq!(
        (next(true, ID_ONE), next(false, ID_ONE)),
        (ID_ONE - 1, ID_ONE + 1)
    );
    assert_eq!(next(false, ID_ONE + 4), 0);

    let price: PriceFromIdResponse = w.query_pair(&QueryMsg::GetPriceFromId { id: ID_ONE });
    assert_eq!(price.price, Uint256::from(1u8) << 128);
    let id: IdFromPriceResponse = w.query_pair(&QueryMsg::GetIdFromPrice { price: price.price });
    assert_eq!(id.id, ID_ONE);
    w.query_error(&w.pair, &QueryMsg::GetPriceFromId { id: 0 });
    w.query_error(
        &w.pair,
        &QueryMsg::GetIdFromPrice {
            price: Uint256::zero(),
        },
    );
}

#[test]
fn the_list_of_bins_can_be_continued() {
    let w = world();
    let list = |id, page_size| {
        let bins: AllBinsResponse = w.query_pair(&QueryMsg::GetAllBins {
            id,
            page: None,
            page_size,
        });
        (
            bins.reserves
                .iter()
                .map(|bin| bin.bin_id)
                .collect::<Vec<_>>(),
            bins.last_id,
        )
    };
    let (first, last) = list(None, Some(5));
    assert_eq!((first, last), ((ID_ONE - 4..=ID_ONE).collect(), ID_ONE));
    let (second, last) = list(Some(last), Some(5));
    assert_eq!((second, last), ((ID_ONE + 1..=ID_ONE + 4).collect(), 0));
}

#[test]
fn nobody_can_pay_with_the_tokens_of_others() {
    // tokens in the pair that are in no bin belong to whoever calls first, so contracts have to
    // pay and swap in one transaction. The attacker contract shows that this works.
    let mut w = world();
    let attacker = attacker::deploy(&mut w);
    let x = w.token_x.clone();
    w.fund(&attacker.address, &x, 1_000_000);
    let pay = shade_protocol::snip20::ExecuteMsg::Transfer {
        recipient: w.pair.address.to_string(),
        amount: Uint128::new(1_000_000),
        memo: None,
        padding: None,
    };
    let pair = w.pair.clone();
    let calls = vec![
        attacker::Call::new(&x, &pay),
        attacker::Call::new(&pair, &swap_msg(true, &attacker.address)),
    ];
    attacker::run(&mut w, &attacker, calls).unwrap();
    let y = w.token_y.clone();
    assert_eq!(w.balance(&attacker.address, &y), 999_500);
}

/// Somebody can withdraw all shares but one, and then raise the price of that share with the fees
/// of small swaps. Whoever deposits less than one share is worth must not pay for nothing.
#[test]
fn a_deposit_that_is_too_small_for_a_share_is_refused() {
    let mut refused = vec![];
    for amount in 1..100 {
        let mut w = World::without_pair();
        let (alice, bob) = (addr("alice"), addr("bob"));
        let (x, y) = (w.token_x.clone(), w.token_y.clone());
        // a fee of 10%, so that small amounts pay one too
        let preset = lb_factory::ExecuteMsg::SetPreset {
            bin_step: 200,
            base_factor: 50_000,
            filter_period: 30,
            decay_period: 600,
            reduction_factor: 5_000,
            variable_fee_control: 0,
            protocol_share: 0,
            max_volatility_accumulator: 350_000,
            is_open: false,
        };
        w.exec_factory(&w.admin.clone(), &preset).unwrap();
        w.pair = w.create_pair(&x, &y, ID_ONE, 200).unwrap();

        w.deposit(&alice, &alice, 0, 1_000, vec![config(ID_ONE, 0, 100)])
            .unwrap();
        let shares = w.lp_balance(&alice, ID_ONE) - Uint256::from(1u8);
        w.burn(&alice, &alice, &alice, vec![ID_ONE], vec![shares])
            .unwrap();
        assert_eq!(w.total_supply(ID_ONE), Uint256::from(1u8));

        // the bin has only one token at a time, and every swap buys all of it
        while w.bin(ID_ONE).0 < 50 {
            let (reserve_x, reserve_y) = w.bin(ID_ONE);
            let swap_for_y = reserve_x == 0;
            let quote: SwapInResponse = w.query_pair(&QueryMsg::GetSwapIn {
                amount_out: Uint128::new(reserve_x + reserve_y),
                swap_for_y,
            });
            w.swap(&alice, swap_for_y, quote.amount_in.u128()).unwrap();
        }
        assert_eq!(w.bin(ID_ONE).1, 0);

        let configs = vec![config(ID_ONE, 0, 100)];
        match w.deposit(&bob, &bob, 0, amount, configs) {
            Ok(_) => {
                assert!(
                    !w.lp_balance(&bob, ID_ONE).is_zero(),
                    "{amount} for nothing"
                );
                w.assert_solvent([ID_ONE]);
            }
            Err(err) => {
                assert!(root(err).contains("Zero Shares"), "{amount}");
                refused.push((amount, w.bin(ID_ONE).0));
            }
        }
    }
    let (highest, share) = *refused.last().unwrap();
    assert!(highest > share, "no deposit was refused because of its fee");
}

/// Whoever knows a viewing key of the pair can read all of its transfers.
#[test]
fn the_viewing_keys_of_the_pair_are_all_different() {
    let mut w = World::without_pair();
    let (first, second) = (spy::deploy(&mut w), spy::deploy(&mut w));
    w.set_preset(25, false).unwrap();
    let quote = lb_factory::ExecuteMsg::AddQuoteAsset {
        asset: token(&second),
    };
    w.exec_factory(&w.admin.clone(), &quote).unwrap();

    let mut keys = vec![];
    for (bin_step, random) in [(10, 7), (25, 8)] {
        w.app
            .update_block(|block| block.random = Some(vec![random; 32].into()));
        w.create_pair(&first, &second, ID_ONE, bin_step).unwrap();
        keys.extend([spy::key(&w, &first), spy::key(&w, &second)]);
    }
    for (i, key) in keys.iter().enumerate() {
        assert_eq!(key.len(), "api_key_".len() + 44, "not 32 bytes in base64");
        assert!(!keys[..i].contains(key), "a key was used twice");
    }
}

/// The tree of bins only looks at the lowest 24 bits, so it would answer for another bin.
#[test]
fn an_id_that_cannot_exist_has_no_next_bin() {
    let w = world();
    let max = (1 << 24) - 1;
    for swap_for_y in [true, false] {
        let next = |id| QueryMsg::GetNextNonEmptyBin { swap_for_y, id };
        w.query_pair::<NextNonEmptyBinResponse>(&next(max));
        for id in [max + 1, max + 1 + ID_ONE, u32::MAX] {
            let error = w.query_error(&w.pair, &next(id));
            assert!(error.contains("Invalid input"), "{error}");
        }
    }
}

/// A user of the oracle may be a contract that acts for somebody.
#[test]
fn events_do_not_tell_who_the_user_is() {
    let mut w = world();
    let bob = addr("bob");
    let grow = ExecuteMsg::IncreaseOracleLength { new_length: 5 };
    let mut events = w.exec_pair(&bob, &grow).unwrap().events;
    events.extend(w.swap(&bob, true, 1_000).unwrap().events);
    events.extend(
        w.deposit(&bob, &bob, 1_000, 1_000, spread(ID_ONE, 1))
            .unwrap()
            .events,
    );
    let shares = w.lp_balance(&bob, ID_ONE);
    let burn = w.burn(&bob, &bob, &bob, vec![ID_ONE], vec![shares]);
    events.extend(burn.unwrap().events);

    let mut secret = 0;
    for event in events.iter().filter(|event| event.ty.starts_with("wasm-")) {
        for attribute in &event.attributes {
            if attribute.value.contains("bob") {
                assert!(attribute.encrypted, "{}: {}", event.ty, attribute.key);
                secret += 1;
            }
        }
    }
    assert!(secret >= 4, "{secret}");
}

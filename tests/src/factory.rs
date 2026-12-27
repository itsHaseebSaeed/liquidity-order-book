//! Every message and query of the factory: when it works, who may use it, and what it refuses.

use crate::{compat, harness::*, spy};
use cosmwasm_std::{Addr, ContractInfo};
use liquidity_book::{
    core::TokenType,
    interfaces::{lb_factory::*, lb_pair},
    libraries::hooks::HooksParameters,
};

const NATIVE: &str = "uscrt";

fn preset() -> [u64; 9] {
    // bin step, then the parameters in the order of `SetPreset`
    [10, 5_000, 30, 600, 5_000, 40_000, 1_000, 350_000, 0]
}

fn set_preset_msg(p: [u64; 9]) -> ExecuteMsg {
    ExecuteMsg::SetPreset {
        bin_step: p[0] as u16,
        base_factor: p[1] as u16,
        filter_period: p[2] as u16,
        decay_period: p[3] as u16,
        reduction_factor: p[4] as u16,
        variable_fee_control: p[5] as u32,
        protocol_share: p[6] as u16,
        max_volatility_accumulator: p[7] as u32,
        is_open: p[8] == 1,
    }
}

fn set_fees_msg(token_x: &ContractInfo, token_y: &ContractInfo, p: [u64; 9]) -> ExecuteMsg {
    ExecuteMsg::SetFeeParametersOnPair {
        token_x: token(token_x),
        token_y: token(token_y),
        bin_step: p[0] as u16,
        base_factor: p[1] as u16,
        filter_period: p[2] as u16,
        decay_period: p[3] as u16,
        reduction_factor: p[4] as u16,
        variable_fee_control: p[5] as u32,
        protocol_share: p[6] as u16,
        max_volatility_accumulator: p[7] as u32,
    }
}

fn update_hashes_msg(token_x: &ContractInfo, token_y: &ContractInfo) -> ExecuteMsg {
    ExecuteMsg::UpdateCodeHashesOnPair {
        token_x: token(token_x),
        token_y: token(token_y),
        bin_step: 10,
    }
}

/// Parameters that are out of range, and the error that they give.
fn bad_parameters() -> Vec<([u64; 9], &'static str)> {
    let with = |changes: &[(usize, u64)]| {
        let mut p = preset();
        for (i, value) in changes {
            p[*i] = *value;
        }
        p
    };
    vec![
        (with(&[(2, 601)]), "Invalid Parameter"), // filter period above decay period
        (with(&[(3, 4_096)]), "Invalid Parameter"), // decay period above 12 bits
        (with(&[(4, 10_001)]), "Invalid Parameter"), // reduction factor above 100%
        (with(&[(5, 1 << 24)]), "Invalid Parameter"), // variable fee control above 24 bits
        (with(&[(6, 2_501)]), "Invalid Parameter"), // protocol share above 25%
        (with(&[(7, 1 << 20)]), "Invalid Parameter"), // volatility above 20 bits
        (
            [10, 0, 0, 0, 0, 0, 0, 0, 0],
            "Invalid static fee parameters",
        ),
        // at the highest volatility: (350,000 * 10)^2 * 16,777,215 / 100 / 1e18 is far above 10%
        (with(&[(5, (1 << 24) - 1)]), "Max total fee exceeded"),
    ]
}

fn frozen(w: &mut World, contract_status: ContractStatus) {
    let admin = w.admin.clone();
    w.exec_factory(&admin, &ExecuteMsg::SetContractStatus { contract_status })
        .unwrap();
}

fn create(x: &ContractInfo, y: &ContractInfo, active_id: u32, bin_step: u16) -> ExecuteMsg {
    ExecuteMsg::CreateLbPair {
        token_x: token(x),
        token_y: token(y),
        active_id,
        bin_step,
    }
}

// ---- who may do what ----

#[test]
fn only_the_owner_can_change_settings() {
    let mut w = World::new();
    let (x, y) = (w.token_x.clone(), w.token_y.clone());
    let lb_pair = w.pair_info(&x, &y, 10).unwrap().lb_pair;
    let hooks_parameters = HooksParameters {
        address: "hooks".into(),
        code_hash: "hash".into(),
        flags: 1,
    };

    let messages = vec![
        ExecuteMsg::SetLbPairImplementation {
            implementation: Implementation {
                id: 9,
                code_hash: "hash".into(),
            },
        },
        ExecuteMsg::SetLbPairIgnored {
            token_x: token(&x),
            token_y: token(&y),
            bin_step: 10,
            ignored: true,
        },
        set_preset_msg(preset()),
        ExecuteMsg::SetPresetOpenState {
            bin_step: 10,
            is_open: true,
        },
        ExecuteMsg::RemovePreset { bin_step: 10 },
        set_fees_msg(&x, &y, preset()),
        compat::set_hooks_msg(token(&x), token(&y), hooks_parameters),
        compat::remove_hooks_msg(token(&x), token(&y)),
        ExecuteMsg::SetFeeRecipient {
            fee_recipient: "mallory".into(),
        },
        ExecuteMsg::AddQuoteAsset { asset: token(&x) },
        ExecuteMsg::RemoveQuoteAsset { asset: token(&x) },
        ExecuteMsg::ForceDecay { pair: lb_pair },
        update_hashes_msg(&x, &y),
        ExecuteMsg::SetContractStatus {
            contract_status: ContractStatus::FreezeAll,
        },
        ExecuteMsg::TransferOwnership {
            new_owner: "mallory".into(),
        },
    ];
    // the fee recipient has no say either, and neither do pairs and the router
    for sender in [
        addr("mallory"),
        w.fee_recipient.clone(),
        w.pair.address.clone(),
        w.router.address.clone(),
    ] {
        for msg in &messages {
            assert_fails(w.exec_factory(&sender, msg), "Only the owner can do that!");
        }
    }
}

#[test]
fn the_ownership_moves_in_two_steps() {
    let mut w = World::new();
    let (admin, bob, carol) = (w.admin.clone(), addr("bob"), addr("carol"));
    let offer = |to: &Addr| ExecuteMsg::TransferOwnership {
        new_owner: to.to_string(),
    };
    let accept = ExecuteMsg::AcceptOwnership {};
    let freeze = ExecuteMsg::SetContractStatus {
        contract_status: ContractStatus::FreezeAll,
    };
    let owner = |w: &World| {
        w.query_factory::<OwnerResponse>(&QueryMsg::GetOwner {})
            .unwrap()
    };

    assert_fails(w.exec_factory(&bob, &accept), "Only the new owner");
    w.exec_factory(&admin, &offer(&carol)).unwrap();
    w.exec_factory(&admin, &offer(&bob)).unwrap(); // replaces the first offer
    assert_eq!(
        owner(&w),
        OwnerResponse {
            owner: admin.clone(),
            pending_owner: Some(bob.clone())
        }
    );
    assert_fails(w.exec_factory(&carol, &accept), "Only the new owner");
    assert_fails(w.exec_factory(&bob, &freeze), "Only the owner");

    w.exec_factory(&bob, &accept).unwrap();
    assert_eq!(
        owner(&w),
        OwnerResponse {
            owner: bob.clone(),
            pending_owner: None
        }
    );
    assert_fails(w.exec_factory(&admin, &freeze), "Only the owner");
    assert_fails(w.exec_factory(&bob, &accept), "Only the new owner");
    w.exec_factory(&bob, &freeze).unwrap();

    // pairs and the router ask the factory
    let status = lb_pair::ExecuteMsg::SetContractStatus {
        contract_status: lb_pair::ContractStatus::FreezeAll,
    };
    assert_fails(
        w.exec_pair(&admin, &status),
        "Only the owner of the Factory",
    );
    w.exec_pair(&bob, &status).unwrap();
}

#[test]
fn the_owner_can_be_somebody_else_than_the_creator() {
    let mut w = World::without_pair();
    let (admin, bob) = (w.admin.clone(), addr("bob"));
    let code = w.app.store_code(compat::factory());
    let mut deploy = |owner: Option<String>, fee_recipient: &str| {
        use shade_protocol::multi_test::Executor;
        let msg = InstantiateMsg {
            owner,
            fee_recipient: fee_recipient.to_string(),
        };
        w.app
            .instantiate_contract(code.clone(), admin.clone(), &msg, &[], "factory", None)
    };
    deploy(Some("X".into()), "bob").expect_err("not an address");
    deploy(None, "X").expect_err("not an address");
    let factory = deploy(Some("bob".into()), "carol").unwrap();

    let owner: OwnerResponse = w.query(&factory, &QueryMsg::GetOwner {}).unwrap();
    assert_eq!(owner.owner, bob);
}

#[test]
fn no_message_accepts_coins() {
    let mut w = World::new();
    let (admin, pair, router) = (w.admin.clone(), w.pair.clone(), w.router.clone());
    // the simulator needs the message to fail for the coins to come back
    let swap = lb_pair::ExecuteMsg::Swap {
        swap_for_y: true,
        to: admin.to_string(),
    };
    assert_fails(
        w.exec_with_coin(&admin, &pair, &swap),
        "Native coins are not accepted",
    );
    let sweep = liquidity_book::interfaces::lb_router::ExecuteMsg::RegisterBatch { tokens: vec![] };
    assert_fails(
        w.exec_with_coin(&admin, &router, &sweep),
        "Native coins are not accepted",
    );
    let factory = w.factory.clone();
    let msg = ExecuteMsg::SetPresetOpenState {
        bin_step: 10,
        is_open: true,
    };
    assert_fails(
        w.exec_with_coin(&admin, &factory, &msg),
        "Native coins are not accepted",
    );
}

// ---- pairs ----

#[test]
fn pairs_are_registered() {
    let mut w = World::new();
    let (admin, x, y, z) = (
        w.admin.clone(),
        w.token_x.clone(),
        w.token_y.clone(),
        w.token_z.clone(),
    );
    w.set_preset(25, false).unwrap();
    let first = w.pair_info(&x, &y, 10).unwrap();
    let second = w.create_pair(&y, &x, ID_ONE, 25).unwrap(); // the other way around
    w.create_pair(&x, &z, ID_ONE, 10).unwrap();

    assert_eq!(first.lb_pair.contract, w.pair);
    assert!(first.created_by_owner && !first.ignored_for_routing);
    assert_eq!(first, w.pair_info(&y, &x, 10).unwrap());

    let number: NumberOfLbPairsResponse =
        w.query_factory(&QueryMsg::GetNumberOfLbPairs {}).unwrap();
    assert_eq!(number.lb_pair_number, 3);
    let at: LbPairAtIndexResponse = w
        .query_factory(&QueryMsg::GetLbPairAtIndex { index: 1 })
        .unwrap();
    assert_eq!(at.lb_pair.contract, second);
    assert_eq!(
        (at.lb_pair.token_x, at.lb_pair.token_y),
        (token(&y), token(&x))
    );
    let missing = w.query_error(&w.factory, &QueryMsg::GetLbPairAtIndex { index: 3 });
    assert!(missing.contains("nothing at index 3"), "{missing}");

    let all = |a: &ContractInfo, b: &ContractInfo| {
        let query = QueryMsg::GetAllLbPairs {
            token_x: token(a),
            token_y: token(b),
        };
        w.query_factory::<AllLbPairsResponse>(&query)
            .unwrap()
            .lb_pairs_available
    };
    assert_eq!(
        all(&x, &y)
            .iter()
            .map(|pair| pair.bin_step)
            .collect::<Vec<_>>(),
        [10, 25]
    );
    assert_eq!(all(&x, &y), all(&y, &x));
    assert_eq!(all(&y, &z), []);

    // one pair per bin step, whatever the order of the tokens
    for (a, b) in [(&x, &y), (&y, &x)] {
        assert_fails(
            w.exec_factory(&admin, &create(a, b, ID_ONE, 10)),
            "already exists",
        );
    }
}

#[test]
fn a_new_pair_has_the_settings_of_the_preset() {
    let w = World::with_active_id(ID_ONE + 77);
    let fees: lb_pair::StaticFeeParametersResponse =
        w.query_pair(&lb_pair::QueryMsg::GetStaticFeeParameters {});
    let p = preset();
    assert_eq!(
        fees,
        lb_pair::StaticFeeParametersResponse {
            base_factor: p[1] as u16,
            filter_period: p[2] as u16,
            decay_period: p[3] as u16,
            reduction_factor: p[4] as u16,
            variable_fee_control: p[5] as u32,
            protocol_share: p[6] as u16,
            max_volatility_accumulator: p[7] as u32,
        }
    );
    assert_eq!(w.active_id(), ID_ONE + 77);
    let step: lb_pair::BinStepResponse = w.query_pair(&lb_pair::QueryMsg::GetBinStep {});
    let x: lb_pair::TokenXResponse = w.query_pair(&lb_pair::QueryMsg::GetTokenX {});
    let y: lb_pair::TokenYResponse = w.query_pair(&lb_pair::QueryMsg::GetTokenY {});
    let factory: lb_pair::FactoryResponse = w.query_pair(&lb_pair::QueryMsg::GetFactory {});
    assert_eq!(step.bin_step, 10);
    assert_eq!(
        (x.token_x, y.token_y),
        (token(&w.token_x), token(&w.token_y))
    );
    assert_eq!(factory.factory, w.factory.address);
}

#[test]
fn users_can_create_pairs_from_open_presets_only() {
    let mut w = World::without_pair();
    let (bob, x, y) = (addr("bob"), w.token_x.clone(), w.token_y.clone());
    assert_fails(
        w.exec_factory(&bob, &create(&x, &y, ID_ONE, 10)),
        "locked for users",
    );
    w.set_preset(25, true).unwrap();
    w.exec_factory(&bob, &create(&x, &y, ID_ONE, 25)).unwrap();
    assert!(!w.pair_info(&x, &y, 25).unwrap().created_by_owner);
}

#[test]
fn impossible_pairs_are_refused() {
    let mut w = World::without_pair();
    let (admin, x, y) = (w.admin.clone(), w.token_x.clone(), w.token_y.clone());
    let unknown = ContractInfo {
        address: addr("unknown"),
        code_hash: "hash".into(),
    };
    let invalid = ContractInfo {
        address: addr("X"),
        code_hash: "hash".into(),
    };

    assert_fails(
        w.exec_factory(&admin, &create(&x, &y, ID_ONE, 11)),
        "has no preset",
    );
    assert_fails(
        w.exec_factory(&admin, &create(&x, &unknown, ID_ONE, 10)),
        "not whitelisted",
    );
    w.exec_factory(&admin, &create(&unknown, &y, ID_ONE, 10))
        .expect_err("not a token");
    w.exec_factory(&admin, &create(&invalid, &y, ID_ONE, 10))
        .expect_err("not an address");
    // there is no price this far from the middle, nor above 24 bits
    for id in [0, (1 << 24) - 1, 1 << 24, u32::MAX] {
        w.exec_factory(&admin, &create(&x, &y, id, 10))
            .expect_err("impossible price");
    }
    let native = ExecuteMsg::CreateLbPair {
        token_x: TokenType::NativeToken {
            denom: NATIVE.into(),
        },
        token_y: token(&y),
        active_id: ID_ONE,
        bin_step: 10,
    };
    assert_fails(w.exec_factory(&admin, &native), "Only SNIP-20 tokens");

    // nothing is left behind by the failures
    let number: NumberOfLbPairsResponse =
        w.query_factory(&QueryMsg::GetNumberOfLbPairs {}).unwrap();
    assert_eq!(number.lb_pair_number, 0);
    w.create_pair(&x, &y, ID_ONE, 10).unwrap();
}

#[test]
fn the_quote_asset_keeps_the_code_hash_that_the_owner_checked() {
    let mut w = World::without_pair();
    let (x, y) = (w.token_x.clone(), w.token_y.clone());
    let wrong = ContractInfo {
        address: y.address.clone(),
        code_hash: "wrong".into(),
    };
    w.create_pair(&x, &wrong, ID_ONE, 10).unwrap();
    assert_eq!(w.pair_info(&x, &y, 10).unwrap().lb_pair.token_y, token(&y));
}

#[test]
fn a_pause_stops_new_pairs() {
    let mut w = World::without_pair();
    let (admin, x, y) = (w.admin.clone(), w.token_x.clone(), w.token_y.clone());
    frozen(&mut w, ContractStatus::FreezeAll);
    let status: ContractStatusResponse = w.query_factory(&QueryMsg::GetContractStatus {}).unwrap();
    assert_eq!(status.contract_status, ContractStatus::FreezeAll);
    assert_fails(
        w.exec_factory(&admin, &create(&x, &y, ID_ONE, 10)),
        "blocked by contract status",
    );
    frozen(&mut w, ContractStatus::Active);
    w.create_pair(&x, &y, ID_ONE, 10).unwrap();
}

#[test]
fn a_pair_needs_an_implementation() {
    let mut w = World::without_pair();
    let (admin, x, y) = (w.admin.clone(), w.token_x.clone(), w.token_y.clone());
    let current: LbPairImplementationResponse = w
        .query_factory(&QueryMsg::GetLbPairImplementation {})
        .unwrap();
    let set = |implementation| ExecuteMsg::SetLbPairImplementation { implementation };

    let again = set(current.lb_pair_implementation.clone());
    assert_fails(w.exec_factory(&admin, &again), "already set to code ID");
    w.exec_factory(&admin, &set(Implementation::empty()))
        .unwrap();
    assert_fails(
        w.exec_factory(&admin, &create(&x, &y, ID_ONE, 10)),
        "has not been set",
    );
    w.exec_factory(&admin, &set(current.lb_pair_implementation))
        .unwrap();
    w.create_pair(&x, &y, ID_ONE, 10).unwrap();
}

#[test]
fn pairs_can_be_ignored_for_routing() {
    let mut w = World::new();
    let (admin, x, y, z) = (
        w.admin.clone(),
        w.token_x.clone(),
        w.token_y.clone(),
        w.token_z.clone(),
    );
    let ignore = |a: &ContractInfo, b: &ContractInfo, ignored| ExecuteMsg::SetLbPairIgnored {
        token_x: token(a),
        token_y: token(b),
        bin_step: 10,
        ignored,
    };
    assert_fails(
        w.exec_factory(&admin, &ignore(&x, &y, false)),
        "already in the same state",
    );
    assert_fails(
        w.exec_factory(&admin, &ignore(&x, &z, true)),
        "does not exist",
    );
    w.exec_factory(&admin, &ignore(&y, &x, true)).unwrap();
    assert!(w.pair_info(&x, &y, 10).unwrap().ignored_for_routing);
    w.exec_factory(&admin, &ignore(&x, &y, false)).unwrap();
    assert!(!w.pair_info(&x, &y, 10).unwrap().ignored_for_routing);
}

// ---- presets and fees ----

#[test]
fn presets_can_be_set_opened_and_removed() {
    let mut w = World::without_pair();
    let admin = w.admin.clone();
    let steps = |w: &World| {
        let all: AllBinStepsResponse = w.query_factory(&QueryMsg::GetAllBinSteps {}).unwrap();
        let open: OpenBinStepsResponse = w.query_factory(&QueryMsg::GetOpenBinSteps {}).unwrap();
        (all.bin_step_with_preset, open.open_bin_steps)
    };
    let open = |bin_step, is_open| ExecuteMsg::SetPresetOpenState { bin_step, is_open };

    w.set_preset(25, true).unwrap();
    w.set_preset(1, false).unwrap();
    assert_eq!(steps(&w), (vec![1, 10, 25], vec![25]));
    let min: MinBinStepResponse = w.query_factory(&QueryMsg::GetMinBinStep {}).unwrap();
    assert_eq!(min.min_bin_step, 1);

    assert_fails(
        w.exec_factory(&admin, &open(25, true)),
        "already in the same state",
    );
    assert_fails(
        w.exec_factory(&admin, &open(2, true)),
        "Bin step 2 has no preset",
    );
    w.exec_factory(&admin, &open(1, true)).unwrap();
    w.exec_factory(&admin, &open(25, false)).unwrap();
    assert_eq!(steps(&w), (vec![1, 10, 25], vec![1]));

    // opening a preset does not change its parameters, and setting it again replaces them
    let get = |w: &World, bin_step| {
        w.query_factory::<PresetResponse>(&QueryMsg::GetPreset { bin_step })
            .unwrap()
    };
    assert!(get(&w, 1).is_open);
    assert_eq!(get(&w, 1).max_volatility_accumulator, 350_000);
    let mut changed = preset();
    (changed[0], changed[1]) = (1, 123);
    w.exec_factory(&admin, &set_preset_msg(changed)).unwrap();
    assert_eq!((get(&w, 1).base_factor, get(&w, 1).is_open), (123, false));
    assert_eq!(steps(&w), (vec![1, 10, 25], vec![]));

    let remove = ExecuteMsg::RemovePreset { bin_step: 10 };
    w.exec_factory(&admin, &remove).unwrap();
    assert_fails(w.exec_factory(&admin, &remove), "has no preset");
    assert_eq!(steps(&w).0, [1, 25]);
    let missing = w.query_error(&w.factory, &QueryMsg::GetPreset { bin_step: 10 });
    assert!(missing.contains("has no preset"), "{missing}");
}

#[test]
fn bad_fee_parameters_are_refused() {
    let mut w = World::new();
    let (admin, x, y) = (w.admin.clone(), w.token_x.clone(), w.token_y.clone());
    for (parameters, error) in bad_parameters() {
        assert_fails(w.exec_factory(&admin, &set_preset_msg(parameters)), error);
        assert_fails(
            w.exec_factory(&admin, &set_fees_msg(&x, &y, parameters)),
            error,
        );
    }
    let mut zero_step = preset();
    zero_step[0] = 0;
    assert_fails(
        w.exec_factory(&admin, &set_preset_msg(zero_step)),
        "Bin step 0 is too low",
    );
}

#[test]
fn the_fee_limit_is_exactly_ten_percent() {
    let mut w = World::without_pair();
    let admin = w.admin.clone();
    // base fee = 100 bin steps of 1%, times base_factor / 10,000
    let with = |base_factor| [1_000, base_factor, 0, 0, 0, 0, 0, 0, 0];
    w.exec_factory(&admin, &set_preset_msg(with(10_000)))
        .unwrap();
    assert_fails(
        w.exec_factory(&admin, &set_preset_msg(with(10_001))),
        "Max total fee exceeded",
    );
}

#[test]
fn fees_change_on_existing_pairs_only() {
    let mut w = World::new();
    let (admin, x, y, z) = (
        w.admin.clone(),
        w.token_x.clone(),
        w.token_y.clone(),
        w.token_z.clone(),
    );
    assert_fails(
        w.exec_factory(&admin, &set_fees_msg(&x, &z, preset())),
        "does not exist",
    );
    let mut other = preset();
    other[1] = 777;
    w.exec_factory(&admin, &set_fees_msg(&y, &x, other))
        .unwrap();
    let fees: lb_pair::StaticFeeParametersResponse =
        w.query_pair(&lb_pair::QueryMsg::GetStaticFeeParameters {});
    assert_eq!(fees.base_factor, 777);
    // the rest of the parameters is stored in the same 32 bytes
    assert_eq!(w.active_id(), ID_ONE);

    let mut pair = w.pair_info(&x, &y, 10).unwrap().lb_pair;
    pair.bin_step = 11;
    assert_fails(
        w.exec_factory(&admin, &ExecuteMsg::ForceDecay { pair }),
        "does not exist",
    );
}

// ---- fee recipient and quote assets ----

#[test]
fn the_fee_recipient_can_change() {
    let mut w = World::new();
    let (admin, old, bob, alice) = (
        w.admin.clone(),
        w.fee_recipient.clone(),
        addr("bob"),
        addr("alice"),
    );
    let set = |to: &str| ExecuteMsg::SetFeeRecipient {
        fee_recipient: to.to_string(),
    };
    assert_fails(
        w.exec_factory(&admin, &set(old.as_str())),
        "Fee recipient is already",
    );
    w.exec_factory(&admin, &set("X"))
        .expect_err("not an address");
    w.exec_factory(&admin, &set("bob")).unwrap();
    let recipient: FeeRecipientResponse = w.query_factory(&QueryMsg::GetFeeRecipient {}).unwrap();
    assert_eq!(recipient.fee_recipient, bob);

    // pairs that exist already notice it too
    w.deposit(
        &alice,
        &alice,
        1_000_000_000,
        1_000_000_000,
        spread(ID_ONE, 3),
    )
    .unwrap();
    w.swap(&alice, true, 100_000_000).unwrap();
    let collect = lb_pair::ExecuteMsg::CollectProtocolFees {};
    assert_fails(
        w.exec_pair(&old, &collect),
        "Only the Protocol Fee Recipient",
    );
    w.exec_pair(&bob, &collect).unwrap();
}

#[test]
fn quote_assets_are_a_list_of_the_owner() {
    let mut w = World::new();
    let (admin, x, y, z) = (
        w.admin.clone(),
        w.token_x.clone(),
        w.token_y.clone(),
        w.token_z.clone(),
    );
    let add = |t: &ContractInfo| ExecuteMsg::AddQuoteAsset { asset: token(t) };
    let remove = |t: &ContractInfo| ExecuteMsg::RemoveQuoteAsset { asset: token(t) };
    let is_quote = |w: &World, t: &ContractInfo| {
        let query = QueryMsg::IsQuoteAsset { token: token(t) };
        w.query_factory::<IsQuoteAssetResponse>(&query)
            .unwrap()
            .is_quote
    };

    assert_fails(w.exec_factory(&admin, &add(&y)), "already whitelisted");
    assert!(is_quote(&w, &y));
    w.exec_factory(&admin, &remove(&y)).unwrap();
    assert!(!is_quote(&w, &y));
    assert_fails(w.exec_factory(&admin, &remove(&y)), "not whitelisted");
    assert_fails(
        w.exec_factory(&admin, &create(&z, &y, ID_ONE, 10)),
        "not whitelisted",
    );

    let number: NumberOfQuoteAssetsResponse = w
        .query_factory(&QueryMsg::GetNumberOfQuoteAssets {})
        .unwrap();
    assert_eq!(number.number_of_quote_assets, 2);
    let mut listed: Vec<TokenType> = (0..2)
        .map(|index| {
            let query = QueryMsg::GetQuoteAssetAtIndex { index };
            w.query_factory::<QuoteAssetAtIndexResponse>(&query)
                .unwrap()
                .asset
        })
        .collect();
    listed.sort_by_key(TokenType::unique_key);
    let mut expected = vec![token(&x), token(&z)];
    expected.sort_by_key(TokenType::unique_key);
    assert_eq!(listed, expected);
    let missing = w.query_error(&w.factory, &QueryMsg::GetQuoteAssetAtIndex { index: 2 });
    assert!(missing.contains("nothing at index 2"), "{missing}");

    // pairs that exist already stay as they are
    let alice = addr("alice");
    w.deposit(&alice, &alice, 1_000_000, 1_000_000, spread(ID_ONE, 1))
        .unwrap();
}

#[test]
fn bad_hooks_parameters_are_refused() {
    let mut w = World::new();
    let (admin, x, y, z) = (
        w.admin.clone(),
        w.token_x.clone(),
        w.token_y.clone(),
        w.token_z.clone(),
    );
    let hooks = compat::deploy_hooks(&mut w);
    let with = |address: &str, flags| HooksParameters {
        address: address.to_string(),
        code_hash: hooks.code_hash.clone(),
        flags,
    };
    let good = with(hooks.address.as_str(), 1);
    let set = |b: &ContractInfo, parameters: &HooksParameters| {
        compat::set_hooks_msg(token(&x), token(b), parameters.clone())
    };
    // no calls at all, a flag without a meaning, no address
    for bad in [
        with(hooks.address.as_str(), 0),
        with(hooks.address.as_str(), 1 << 2),
        with("X", 1),
    ] {
        assert_fails(
            w.exec_factory(&admin, &set(&y, &bad)),
            "Invalid hooks parameters",
        );
    }
    assert_fails(w.exec_factory(&admin, &set(&z, &good)), "does not exist");
    let remove = compat::remove_hooks_msg(token(&x), token(&y));
    assert_fails(w.exec_factory(&admin, &remove), "are the same");
    w.exec_factory(&admin, &set(&y, &good)).unwrap();
    assert_fails(w.exec_factory(&admin, &set(&y, &good)), "are the same");
    w.exec_factory(&admin, &remove).unwrap();
}

#[test]
fn a_fee_of_exactly_ten_percent_is_allowed() {
    let mut w = World::without_pair();
    let (admin, x, y) = (w.admin.clone(), w.token_x.clone(), w.token_y.clone());
    let with_base_factor = |base_factor| [200, base_factor, 30, 600, 5_000, 0, 1_000, 350_000, 0];
    let (highest, too_high) = (with_base_factor(50_000), with_base_factor(50_001));

    w.exec_factory(&admin, &set_preset_msg(highest)).unwrap();
    w.pair = w.create_pair(&x, &y, ID_ONE, 200).unwrap();
    w.exec_factory(&admin, &set_fees_msg(&x, &y, highest))
        .unwrap();
    for msg in [set_preset_msg(too_high), set_fees_msg(&x, &y, too_high)] {
        assert_fails(w.exec_factory(&admin, &msg), "Max total fee exceeded");
    }

    let alice = addr("alice");
    w.deposit(
        &alice,
        &alice,
        10_000,
        10_000,
        vec![config(ID_ONE, 100, 100)],
    )
    .unwrap();
    let res = w.swap(&addr("bob"), true, 1_000).unwrap();
    let bytes: [u8; 32] = res.data.unwrap().as_slice().try_into().unwrap();
    assert_eq!(decode(&bytes), (0, 900));
}

/// A label can only be used once on the whole chain. If people knew the label of the next pair,
/// they could take it with a contract of their own, and nobody could create that pair.
#[test]
fn the_label_of_a_new_pair_cannot_be_guessed() {
    let mut w = World::without_pair();
    let (x, y) = (w.token_x.clone(), w.token_y.clone());
    w.set_preset(25, false).unwrap();
    let labels = [(10, 7), (25, 8)].map(|(bin_step, random)| {
        w.app
            .update_block(|block| block.random = Some(vec![random; 32].into()));
        let pair = w.create_pair(&x, &y, ID_ONE, bin_step).unwrap();
        w.app.contract_data(&pair.address).unwrap().label
    });
    let start = format!("{}-{}-25-pair-", x.address, y.address);
    assert!(labels[1].starts_with(&start), "{}", labels[1]);
    assert_ne!(labels[0].replacen("-10-pair-", "-25-pair-", 1), labels[1]);
    assert!(labels[1].len() <= 512, "too long for the chain");
    // 16 digits, and not only the last ones
    for label in &labels {
        let (_, random) = label.rsplit_once('-').unwrap();
        assert!(u64::from_str_radix(random, 16).unwrap() > 1 << 32);
        assert_eq!(random.len(), 16);
    }
}

// ---- tokens with new code ----

fn code_hashes(w: &World) -> (TokenType, TokenType) {
    let x: lb_pair::TokenXResponse = w.query_pair(&lb_pair::QueryMsg::GetTokenX {});
    let y: lb_pair::TokenYResponse = w.query_pair(&lb_pair::QueryMsg::GetTokenY {});
    (x.token_x, y.token_y)
}

/// The simulated chain does not check code hashes. The real one refuses a wrong one, and then
/// nobody could withdraw the token.
#[test]
fn a_pair_can_follow_a_token_to_its_new_code() {
    let mut w = World::new();
    let (admin, alice) = (w.admin.clone(), addr("alice"));
    w.deposit(&alice, &alice, 1_000, 1_000, spread(ID_ONE, 1))
        .unwrap();
    // also in an emergency
    let freeze = lb_pair::ExecuteMsg::SetContractStatus {
        contract_status: lb_pair::ContractStatus::FreezeAll,
    };
    w.exec_pair(&admin, &freeze).unwrap();

    let (mut x, mut y, z) = (w.token_x.clone(), w.token_y.clone(), w.token_z.clone());
    y.code_hash = "new y".into();
    let res = w.exec_factory(&admin, &update_hashes_msg(&x, &y)).unwrap();
    assert_eq!(code_hashes(&w), (token(&x), token(&y)));
    let changed = event_attributes(&res, "code_hash_updated", "token");
    assert_eq!(changed, [y.address.to_string()], "x did not change");

    // in the other order, and both at once
    (x.code_hash, y.code_hash) = ("new x".into(), "newer y".into());
    w.exec_factory(&admin, &update_hashes_msg(&y, &x)).unwrap();
    assert_eq!(code_hashes(&w), (token(&x), token(&y)));

    // the router asks the factory for the code hashes
    let info = w.pair_info(&x, &y, 10).unwrap();
    assert_eq!(info.lb_pair.token_x, token(&x));
    assert_eq!(info.lb_pair.token_y, token(&y));
    assert_eq!(info.lb_pair.contract, w.pair);
    let query = QueryMsg::GetLbPairAtIndex { index: 0 };
    let first: LbPairAtIndexResponse = w.query_factory(&query).unwrap();
    assert_eq!(first.lb_pair, info.lb_pair);

    // other tokens are other pairs
    assert_fails(
        w.exec_factory(&admin, &update_hashes_msg(&x, &z)),
        "does not exist",
    );
    let native = ExecuteMsg::UpdateCodeHashesOnPair {
        token_x: token(&x),
        token_y: TokenType::NativeToken {
            denom: y.address.to_string(),
        },
        bin_step: 10,
    };
    assert_fails(w.exec_factory(&admin, &native), "Only SNIP-20 tokens");
    assert_eq!(code_hashes(&w), (token(&x), token(&y)));
}

/// The new code hash is tried out. Here the token gives no answer at all.
#[test]
fn a_new_code_hash_must_work() {
    let mut w = World::without_pair();
    let (admin, mut broken, mut y) = (w.admin.clone(), spy::deploy(&mut w), w.token_y.clone());
    w.pair = w.create_pair(&broken, &y, ID_ONE, 10).unwrap();

    // a broken token does not stop the repair of the other one
    y.code_hash = "new y".into();
    w.exec_factory(&admin, &update_hashes_msg(&broken, &y))
        .unwrap();
    let before = code_hashes(&w);
    assert_eq!(before, (token(&broken), token(&y)));

    broken.code_hash = "new".into();
    w.exec_factory(&admin, &update_hashes_msg(&broken, &y))
        .expect_err("nobody has tried the new code hash");
    assert_eq!(code_hashes(&w), before);
    let info = w.pair_info(&broken, &y, 10).unwrap();
    assert_eq!((info.lb_pair.token_x, info.lb_pair.token_y), before);
}

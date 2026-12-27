use super::{
    interfaces::{lb_factory, lb_pair, lb_token, utils::DeployedContracts},
    test_helper::*,
};
use anyhow::Ok;
use cosmwasm_std::{ContractInfo, Uint128, Uint256};
use liquidity_book::interfaces::lb_factory::LbPairInformation;
use shade_protocol::multi_test::App;
use std::cmp::Ordering;

pub const PRECISION: u128 = 1_000_000_000_000_000_000;
pub const MARGIN_OF_ERROR: u128 = 1_000_000_000_000_000; //0.1%
pub const ACTIVE_ID: u32 = ID_ONE;
pub const NB_BINS_X: u32 = 10;
pub const NB_BINS_Y: u32 = 10;
pub const DEPOSIT_AMOUNT: u128 = 1_000_000_000_000_000_000_u128;

pub fn lb_pair_setup() -> Result<
    (
        App,
        ContractInfo,
        DeployedContracts,
        LbPairInformation,
        ContractInfo,
    ),
    anyhow::Error,
> {
    let addrs = init_addrs();
    let (mut app, lb_factory, deployed_contracts) = setup(None)?;

    let silk = extract_contract_info(&deployed_contracts, SILK)?;
    let shade = extract_contract_info(&deployed_contracts, SHADE)?;
    let token_x = token_type_snip20_generator(&silk)?;
    let token_y = token_type_snip20_generator(&shade)?;

    lb_factory::create_lb_pair(
        &mut app,
        addrs.admin().as_str(),
        &lb_factory.clone(),
        DEFAULT_BIN_STEP,
        ACTIVE_ID,
        token_x.clone(),
        token_y.clone(),
    )?;
    let all_pairs =
        lb_factory::query_all_lb_pairs(&mut app, &lb_factory.clone(), token_x, token_y)?;
    let lb_pair = all_pairs[0].clone();

    let lb_token = lb_pair::query_lb_token(&app, &lb_pair.lb_pair.contract)?;

    lb_token::set_viewing_key(
        &mut app,
        addrs.batman().as_str(),
        &lb_token,
        "viewing_key".to_owned(),
    )?;
    let amount_x = Uint128::from(DEPOSIT_AMOUNT); //10^8
    let amount_y = Uint128::from(DEPOSIT_AMOUNT);

    let token_x = extract_contract_info(&deployed_contracts, SILK)?;
    let token_y = extract_contract_info(&deployed_contracts, SHADE)?;

    let tokens_to_mint = vec![(SILK, amount_x), (SHADE, amount_y)];

    mint_token_helper(
        &mut app,
        &deployed_contracts,
        &addrs,
        addrs.batman().into_string(),
        tokens_to_mint.clone(),
    )?;

    increase_allowance_helper(
        &mut app,
        &deployed_contracts,
        addrs.batman().into_string(),
        lb_pair.lb_pair.contract.address.to_string(),
        tokens_to_mint,
    )?;

    //Adding liquidity
    let liquidity_parameters = liquidity_parameters_generator(
        &deployed_contracts,
        ACTIVE_ID,
        token_x,
        token_y,
        amount_x,
        amount_y,
        NB_BINS_X,
        NB_BINS_Y,
    )?;

    lb_pair::add_liquidity(
        &mut app,
        addrs.batman().as_str(),
        &lb_pair.lb_pair.contract,
        liquidity_parameters,
    )?;

    Ok((app, lb_factory, deployed_contracts, lb_pair, lb_token))
}

#[test]
pub fn test_query_bin_reserves() -> Result<(), anyhow::Error> {
    let addrs = init_addrs();
    let (app, _lb_factory, _deployed_contracts, lb_pair, lb_token) = lb_pair_setup()?;

    let total_bins = get_total_bins(NB_BINS_X, NB_BINS_Y);
    let amount_x = Uint128::from(DEPOSIT_AMOUNT); //10^8
    let amount_y = Uint128::from(DEPOSIT_AMOUNT);

    let mut ids = vec![];
    let mut reserves: Vec<(u128, u128)> = vec![];

    for i in 0..total_bins {
        let id = get_id(ACTIVE_ID, i, NB_BINS_Y);
        ids.push(id);
        let (reserves_x, reserves_y, _bin_id) =
            lb_pair::query_bin_reserves(&app, &lb_pair.lb_pair.contract, id)?;
        reserves.push((reserves_x, reserves_y));
        match id.cmp(&ACTIVE_ID) {
            Ordering::Less => {
                assert_eq!(reserves_x, 0u128, "test_sample_mint::3");
                assert_eq!(
                    reserves_y,
                    ((amount_y * Uint128::from(PRECISION / NB_BINS_Y as u128))
                        / Uint128::from(PRECISION))
                    .u128(),
                    "test_sample_mint::4"
                );
            }
            Ordering::Equal => {
                assert_approx_eq_rel(
                    Uint256::from(reserves_x),
                    Uint256::from(
                        ((amount_x * Uint128::from(PRECISION / NB_BINS_X as u128))
                            / Uint128::from(PRECISION))
                        .u128(),
                    ),
                    Uint256::from(MARGIN_OF_ERROR),
                    "test_sample_mint::5",
                );
                assert_approx_eq_rel(
                    Uint256::from(reserves_y),
                    Uint256::from(
                        ((amount_y * Uint128::from(PRECISION / NB_BINS_Y as u128))
                            / Uint128::from(PRECISION))
                        .u128(),
                    ),
                    Uint256::from(MARGIN_OF_ERROR),
                    "test_sample_mint::6",
                )
            }
            Ordering::Greater => {
                assert_eq!(reserves_y, 0u128, "test_sample_mint::7");
                assert_eq!(
                    reserves_x,
                    ((amount_x * Uint128::from(PRECISION / NB_BINS_X as u128))
                        / Uint128::from(PRECISION))
                    .u128(),
                    "test_sample_mint::8"
                );
            }
        }

        let balance = lb_token::query_balance(
            &app,
            &lb_token,
            addrs.batman(),
            addrs.batman(),
            String::from("viewing_key"),
            id.to_string(),
        )?;

        assert!(balance > Uint256::MIN, "test_sample_mint::9");
    }

    Ok(())
}

#[test]
pub fn test_query_bins_reserves() -> Result<(), anyhow::Error> {
    let addrs = init_addrs();
    let (app, _lb_factory, _deployed_contracts, lb_pair, lb_token) = lb_pair_setup()?;

    let total_bins = get_total_bins(NB_BINS_X, NB_BINS_Y);
    let amount_x = Uint128::from(DEPOSIT_AMOUNT); //10^8
    let amount_y = Uint128::from(DEPOSIT_AMOUNT);

    let mut ids = vec![];
    let mut reserves: Vec<(u128, u128)> = vec![];

    for i in 0..total_bins {
        let id = get_id(ACTIVE_ID, i, NB_BINS_Y);
        ids.push(id);
    }

    let multiple_reserves =
        lb_pair::query_bins_reserves(&app, &lb_pair.lb_pair.contract, ids.clone())?;

    for (res, id) in multiple_reserves.iter().zip(ids.clone()) {
        let (reserves_x, reserves_y) = (res.bin_reserve_x.u128(), res.bin_reserve_y.u128());

        reserves.push((reserves_x, reserves_y));

        match id.cmp(&ACTIVE_ID) {
            Ordering::Less => {
                assert_eq!(reserves_x, 0u128, "test_sample_mint::3");
                assert_eq!(
                    reserves_y,
                    ((amount_y * Uint128::from(PRECISION / NB_BINS_Y as u128))
                        / Uint128::from(PRECISION))
                    .u128(),
                    "test_sample_mint::4"
                );
            }
            Ordering::Equal => {
                assert_approx_eq_rel(
                    Uint256::from(reserves_x),
                    Uint256::from(
                        ((amount_x * Uint128::from(PRECISION / NB_BINS_X as u128))
                            / Uint128::from(PRECISION))
                        .u128(),
                    ),
                    Uint256::from(MARGIN_OF_ERROR),
                    "test_sample_mint::5",
                );
                assert_approx_eq_rel(
                    Uint256::from(reserves_y),
                    Uint256::from(
                        ((amount_y * Uint128::from(PRECISION / NB_BINS_Y as u128))
                            / Uint128::from(PRECISION))
                        .u128(),
                    ),
                    Uint256::from(MARGIN_OF_ERROR),
                    "test_sample_mint::6",
                )
            }
            Ordering::Greater => {
                assert_eq!(reserves_y, 0u128, "test_sample_mint::7");
                assert_eq!(
                    reserves_x,
                    ((amount_x * Uint128::from(PRECISION / NB_BINS_X as u128))
                        / Uint128::from(PRECISION))
                    .u128(),
                    "test_sample_mint::8"
                );
            }
        }

        let balance = lb_token::query_balance(
            &app,
            &lb_token,
            addrs.batman(),
            addrs.batman(),
            String::from("viewing_key"),
            id.to_string(),
        )?;

        assert!(balance > Uint256::MIN, "test_sample_mint::9");
    }

    Ok(())
}

#[test]
pub fn test_query_all_bins_reserves() -> Result<(), anyhow::Error> {
    let addrs = init_addrs();
    let (app, _lb_factory, _deployed_contracts, lb_pair, lb_token) = lb_pair_setup()?;

    let total_bins = get_total_bins(NB_BINS_X, NB_BINS_Y);
    let amount_x = Uint128::from(DEPOSIT_AMOUNT); //10^8
    let amount_y = Uint128::from(DEPOSIT_AMOUNT);

    let mut ids = vec![];
    let mut reserves: Vec<(u128, u128)> = vec![];

    for i in 0..total_bins {
        let id = get_id(ACTIVE_ID, i, NB_BINS_Y);
        ids.push(id);
    }

    let (multiple_reserves, last_id, _) =
        lb_pair::query_all_bins_reserves(&app, &lb_pair.lb_pair.contract, None, None, Some(5))?;

    //checking pagination
    assert_eq!(last_id, ids[4]);
    assert_eq!(multiple_reserves.len(), 5);

    let (multiple_reserves, last_id, _) = lb_pair::query_all_bins_reserves(
        &app,
        &lb_pair.lb_pair.contract,
        Some(last_id),
        None,
        Some(5),
    )?;

    //checking pagination
    assert_eq!(last_id, ids[9]);
    assert_eq!(multiple_reserves.len(), 5);

    let (multiple_reserves, last_id, _) = lb_pair::query_all_bins_reserves(
        &app,
        &lb_pair.lb_pair.contract,
        Some(last_id),
        None,
        Some(5),
    )?;

    //checking pagination
    assert_eq!(last_id, ids[14]);
    assert_eq!(multiple_reserves.len(), 5);

    let (multiple_reserves, last_id, _) = lb_pair::query_all_bins_reserves(
        &app,
        &lb_pair.lb_pair.contract,
        Some(last_id),
        None,
        Some(5),
    )?;

    //checking pagination
    assert_eq!(last_id, 0);
    assert_eq!(multiple_reserves.len(), 4);

    let (multiple_reserves, last_id, _) =
        lb_pair::query_all_bins_reserves(&app, &lb_pair.lb_pair.contract, None, None, Some(50))?;
    assert_eq!(last_id, 0);

    for res in multiple_reserves.iter() {
        let (reserves_x, reserves_y) = (res.bin_reserve_x.u128(), res.bin_reserve_y.u128());
        let id = res.bin_id;

        ids.push(id);
        reserves.push((reserves_x, reserves_y));

        match id.cmp(&ACTIVE_ID) {
            Ordering::Less => {
                assert_eq!(reserves_x, 0u128, "test_sample_mint::3");
                assert_eq!(
                    reserves_y,
                    ((amount_y * Uint128::from(PRECISION / NB_BINS_Y as u128))
                        / Uint128::from(PRECISION))
                    .u128(),
                    "test_sample_mint::4"
                );
            }
            Ordering::Equal => {
                assert_approx_eq_rel(
                    Uint256::from(reserves_x),
                    Uint256::from(
                        ((amount_x * Uint128::from(PRECISION / NB_BINS_X as u128))
                            / Uint128::from(PRECISION))
                        .u128(),
                    ),
                    Uint256::from(MARGIN_OF_ERROR),
                    "test_sample_mint::5",
                );
                assert_approx_eq_rel(
                    Uint256::from(reserves_y),
                    Uint256::from(
                        ((amount_y * Uint128::from(PRECISION / NB_BINS_Y as u128))
                            / Uint128::from(PRECISION))
                        .u128(),
                    ),
                    Uint256::from(MARGIN_OF_ERROR),
                    "test_sample_mint::6",
                )
            }
            Ordering::Greater => {
                assert_eq!(reserves_y, 0u128, "test_sample_mint::7");
                assert_eq!(
                    reserves_x,
                    ((amount_x * Uint128::from(PRECISION / NB_BINS_X as u128))
                        / Uint128::from(PRECISION))
                    .u128(),
                    "test_sample_mint::8"
                );
            }
        }

        let balance = lb_token::query_balance(
            &app,
            &lb_token,
            addrs.batman(),
            addrs.batman(),
            String::from("viewing_key"),
            id.to_string(),
        )?;

        assert!(balance > Uint256::MIN, "test_sample_mint::9");
    }

    Ok(())
}

#[test]
pub fn test_query_total_supply() -> Result<(), anyhow::Error> {
    let (app, _lb_factory, _deployed_contracts, lb_pair, _lb_tokenn) = lb_pair_setup()?;

    let supply = lb_pair::query_total_supply(&app, &lb_pair.lb_pair.contract, ACTIVE_ID)?;

    assert!(supply > Uint256::zero());

    Ok(())
}

#[test]
pub fn test_query_tokens() -> Result<(), anyhow::Error> {
    let (app, _lb_factory, deployed_contracts, lb_pair, _lb_tokenn) = lb_pair_setup()?;

    let silk = extract_contract_info(&deployed_contracts, SILK)?;
    let shade = extract_contract_info(&deployed_contracts, SHADE)?;
    let token_x = token_type_snip20_generator(&silk)?;
    let token_y = token_type_snip20_generator(&shade)?;

    let (t_x, t_y) = lb_pair::query_tokens(&app, &lb_pair.lb_pair.contract)?;

    assert_eq!(t_x, token_x);
    assert_eq!(t_y, token_y);

    Ok(())
}

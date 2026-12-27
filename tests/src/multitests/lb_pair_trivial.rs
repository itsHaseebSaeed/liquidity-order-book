use super::{
    interfaces::{
        lb_factory,
        lb_pair::{self, RemoveLiquidity},
        lb_token,
        utils::DeployedContracts,
    },
    test_helper::*,
};
use anyhow::Ok;
use cosmwasm_std::{ContractInfo, StdError::GenericErr, Uint128, Uint256};
use liquidity_book::interfaces::lb_factory::LbPairInformation;
use shade_protocol::multi_test::App;

pub const ACTIVE_ID: u32 = ID_ONE - 24647;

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
    Ok((app, lb_factory, deployed_contracts, lb_pair, lb_token))
}

#[test]
pub fn test_contract_status() -> Result<(), anyhow::Error> {
    let addrs = init_addrs();
    let (mut app, _lb_factory, deployed_contracts, lb_pair, _lb_token) = lb_pair_setup()?;

    let amount_x = Uint128::from(600 * 100_000_000_u128); //10^8
    let amount_y = Uint128::from(100 * 100_000_000_u128);
    let nb_bins_x = 6u32;
    let nb_bins_y = 6u32;

    let token_x = extract_contract_info(&deployed_contracts, SILK)?;
    let token_y = extract_contract_info(&deployed_contracts, SHADE)?;

    let two = Uint128::new(2);
    let tokens_to_mint = vec![(SILK, amount_x * two), (SHADE, amount_y * two)];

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
        token_x.clone(),
        token_y.clone(),
        amount_x,
        amount_y,
        nb_bins_x,
        nb_bins_y,
    )?;

    // Set to lb_withdraw only
    lb_pair::set_contract_status(
        &mut app,
        addrs.admin().as_str(),
        &lb_pair.lb_pair.contract,
        liquidity_book::interfaces::lb_pair::ContractStatus::LpWithdrawOnly,
    )?;

    let res = lb_pair::add_liquidity(
        &mut app,
        addrs.batman().as_str(),
        &lb_pair.lb_pair.contract,
        liquidity_parameters.clone(),
    );

    // query balance for token_minted and calculating the residue
    assert_eq!(
        res,
        Err(GenericErr {
            msg: "Transaction is blocked by contract status!".to_string()
        })
    );

    // Set back to ACTIVE
    lb_pair::set_contract_status(
        &mut app,
        addrs.admin().as_str(),
        &lb_pair.lb_pair.contract,
        liquidity_book::interfaces::lb_pair::ContractStatus::Active,
    )?;

    //add_liquidity workds fine now:
    lb_pair::add_liquidity(
        &mut app,
        addrs.batman().as_str(),
        &lb_pair.lb_pair.contract,
        liquidity_parameters.clone(),
    )?;

    // Set to FREEZEALL
    lb_pair::set_contract_status(
        &mut app,
        addrs.admin().as_str(),
        &lb_pair.lb_pair.contract,
        liquidity_book::interfaces::lb_pair::ContractStatus::FreezeAll,
    )?;

    let res = lb_pair::add_liquidity(
        &mut app,
        addrs.batman().as_str(),
        &lb_pair.lb_pair.contract,
        liquidity_parameters.clone(),
    );

    assert_eq!(
        res,
        Err(GenericErr {
            msg: "Transaction is blocked by contract status!".to_string()
        })
    );

    let res: Result<(), cosmwasm_std::StdError> = lb_pair::remove_liquidity(
        &mut app,
        addrs.batman().as_str(),
        &lb_pair.lb_pair.contract,
        RemoveLiquidity {
            token_x: token_x.into(),
            token_y: token_y.into(),
            bin_step: DEFAULT_BIN_STEP,
            amount_x_min: Uint128::default(),
            amount_y_min: Uint128::default(),
            ids: vec![ACTIVE_ID],
            amounts: vec![Uint256::from(1u128)],
            deadline: 99999999999,
        },
    );

    assert_eq!(
        res,
        Err(GenericErr {
            msg: "Transaction is blocked by contract status!".to_string()
        })
    );

    Ok(())
}

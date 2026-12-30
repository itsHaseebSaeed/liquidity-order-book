use super::interfaces::{
    init_router, lb_factory,
    lb_pair::LiquidityParameters,
    snip20,
    utils::{DeployedContracts, SupportedContracts},
};
use crate::compat;
use cosmwasm_std::{Addr, Binary, BlockInfo, ContractInfo, StdResult, Timestamp, Uint128, Uint256};
use liquidity_book::{
    core::TokenType,
    libraries::{constants::PRECISION, math::u24::U24},
};
use rand::{rngs::StdRng, Rng, SeedableRng};
use shade_protocol::multi_test::App;
use std::cell::RefCell;

pub const ID_ONE: u32 = 1 << 23;
/// 1995-11-13
pub const START: u64 = 816_220_800;
pub const BASIS_POINT_MAX: u128 = 10_000;

// Avalanche market config for 10bps
pub const DEFAULT_BIN_STEP: u16 = 10;
pub const DEFAULT_BASE_FACTOR: u16 = 5_000;
pub const DEFAULT_FILTER_PERIOD: u16 = 30;
pub const DEFAULT_DECAY_PERIOD: u16 = 600;
pub const DEFAULT_REDUCTION_FACTOR: u16 = 5_000;
pub const DEFAULT_VARIABLE_FEE_CONTROL: u32 = 40_000;
pub const DEFAULT_PROTOCOL_SHARE: u16 = 1_000;
pub const DEFAULT_MAX_VOLATILITY_ACCUMULATOR: u32 = 350_000;
pub const DEFAULT_OPEN_STATE: bool = false;

pub const SHADE: &str = "SHD";
pub const SSCRT: &str = "SSCRT";
pub const SILK: &str = "SILK";
pub const USDC: &str = "USDC";
pub const SBTC: &str = "SBTC";
pub struct Addrs {
    addrs: Vec<Addr>,
}

impl Addrs {
    pub fn admin(&self) -> Addr {
        self.addrs[0].clone()
    }

    pub fn batman(&self) -> Addr {
        self.addrs[3].clone()
    }

    pub fn scare_crow(&self) -> Addr {
        self.addrs[4].clone()
    }

    pub fn joker(&self) -> Addr {
        self.addrs[5].clone()
    }
}

pub fn init_addrs() -> Addrs {
    let addrs = (0..6).map(|i| Addr::unchecked(format!("addr{i}")));
    Addrs {
        addrs: addrs.collect(),
    }
}

/// input delta anything between 0 to 10000. 1 == 0.01%
/// `delta` is a part of 10^18, so 10^16 is 1%.
pub fn assert_approx_eq_rel(a: Uint256, b: Uint256, delta: Uint256, error_message: &str) {
    let abs_delta = (a).abs_diff(b);
    let percent_delta = abs_delta.multiply_ratio(Uint256::from(10_u128.pow(18)), b);

    if percent_delta > delta {
        panic!(
            "{}: expected delta {:?}, got {:?}",
            error_message, delta, percent_delta
        );
    }
}

pub fn assert_approx_eq_abs(a: Uint256, b: Uint256, delta: Uint256, error_message: &str) {
    let abs_delta = (a).abs_diff(b);
    if abs_delta > delta {
        panic!(
            "{}: expected delta {:?}, got {:?}",
            error_message, delta, abs_delta
        );
    }
}

/// Five tokens that all can be quote assets, a factory with one preset, and a router.
pub fn setup(
    bin_step: Option<u16>,
) -> Result<(App, ContractInfo, DeployedContracts), anyhow::Error> {
    // init snip-20's
    let mut app = App::default();
    let addrs = init_addrs();
    let mut deployed_contracts = DeployedContracts::new();
    app.set_block(BlockInfo {
        height: 1,
        time: Timestamp::from_seconds(START),
        chain_id: "chain_id".to_string(),
        random: Some(Binary::from([7u8; 32])),
    });
    //1. Initialize the tokens
    snip20::init(
        &mut app,
        addrs.admin().as_str(),
        &mut deployed_contracts,
        SSCRT,
        SSCRT,
        6,
        Some(shade_protocol::snip20::InitConfig {
            public_total_supply: Some(true),
            enable_deposit: None,
            enable_redeem: None,
            enable_mint: Some(true),
            enable_burn: None,
            enable_transfer: Some(true),
        }),
    )
    .unwrap();
    snip20::init(
        &mut app,
        addrs.admin().as_str(),
        &mut deployed_contracts,
        SHADE,
        SHADE,
        8,
        Some(shade_protocol::snip20::InitConfig {
            public_total_supply: Some(true),
            enable_deposit: None,
            enable_redeem: None,
            enable_mint: Some(true),
            enable_burn: None,
            enable_transfer: Some(true),
        }),
    )
    .unwrap();
    snip20::init(
        &mut app,
        addrs.admin().as_str(),
        &mut deployed_contracts,
        SILK,
        SILK,
        8,
        Some(shade_protocol::snip20::InitConfig {
            public_total_supply: Some(true),
            enable_deposit: None,
            enable_redeem: None,
            enable_mint: Some(true),
            enable_burn: None,
            enable_transfer: Some(true),
        }),
    )
    .unwrap();

    snip20::init(
        &mut app,
        addrs.admin().as_str(),
        &mut deployed_contracts,
        USDC,
        USDC,
        6,
        Some(shade_protocol::snip20::InitConfig {
            public_total_supply: Some(true),
            enable_deposit: None,
            enable_redeem: None,
            enable_mint: Some(true),
            enable_burn: None,
            enable_transfer: Some(true),
        }),
    )
    .unwrap();
    snip20::init(
        &mut app,
        addrs.admin().as_str(),
        &mut deployed_contracts,
        SBTC,
        SBTC,
        8,
        Some(shade_protocol::snip20::InitConfig {
            public_total_supply: Some(true),
            enable_deposit: None,
            enable_redeem: None,
            enable_mint: Some(true),
            enable_burn: None,
            enable_transfer: Some(true),
        }),
    )
    .unwrap();

    //2. init factory
    let lb_factory = lb_factory::init(&mut app, addrs.admin().as_str(), addrs.joker())?;
    let pair = app.store_code(compat::pair());
    lb_factory::set_lb_pair_implementation(
        &mut app,
        addrs.admin().as_str(),
        &lb_factory,
        pair.code_id,
        pair.code_hash,
    )?;
    init_router(&mut app, addrs.admin().as_str(), &lb_factory);

    lb_factory::set_pair_preset(
        &mut app,
        addrs.admin().as_str(),
        &lb_factory.clone(),
        bin_step.unwrap_or(DEFAULT_BIN_STEP),
        DEFAULT_BASE_FACTOR,
        DEFAULT_FILTER_PERIOD,
        DEFAULT_DECAY_PERIOD,
        DEFAULT_REDUCTION_FACTOR,
        DEFAULT_VARIABLE_FEE_CONTROL,
        DEFAULT_PROTOCOL_SHARE,
        DEFAULT_MAX_VOLATILITY_ACCUMULATOR,
        DEFAULT_OPEN_STATE,
    )?;

    // add quote asset
    let shd: ContractInfo = deployed_contracts
        .get(&SupportedContracts::Snip20(SHADE.to_string()))
        .unwrap()
        .clone()
        .into();

    lb_factory::add_quote_asset(
        &mut app,
        addrs.admin().as_str(),
        &lb_factory.clone(),
        TokenType::CustomToken {
            contract_addr: shd.address,
            token_code_hash: shd.code_hash,
        },
    )?;
    let sscrt: ContractInfo = deployed_contracts
        .get(&SupportedContracts::Snip20(SSCRT.to_string()))
        .unwrap()
        .clone()
        .into();
    lb_factory::add_quote_asset(
        &mut app,
        addrs.admin().as_str(),
        &lb_factory.clone(),
        TokenType::CustomToken {
            contract_addr: sscrt.address,
            token_code_hash: sscrt.code_hash,
        },
    )?;

    let silk: ContractInfo = deployed_contracts
        .get(&SupportedContracts::Snip20(SILK.to_string()))
        .unwrap()
        .clone()
        .into();
    lb_factory::add_quote_asset(
        &mut app,
        addrs.admin().as_str(),
        &lb_factory.clone(),
        TokenType::CustomToken {
            contract_addr: silk.address,
            token_code_hash: silk.code_hash,
        },
    )?;

    let usdc: ContractInfo = deployed_contracts
        .get(&SupportedContracts::Snip20(USDC.to_string()))
        .unwrap()
        .clone()
        .into();
    lb_factory::add_quote_asset(
        &mut app,
        addrs.admin().as_str(),
        &lb_factory.clone(),
        TokenType::CustomToken {
            contract_addr: usdc.address,
            token_code_hash: usdc.code_hash,
        },
    )?;

    let sbtc: ContractInfo = deployed_contracts
        .get(&SupportedContracts::Snip20(SBTC.to_string()))
        .unwrap()
        .clone()
        .into();
    lb_factory::add_quote_asset(
        &mut app,
        addrs.admin().as_str(),
        &lb_factory.clone(),
        TokenType::CustomToken {
            contract_addr: sbtc.address,
            token_code_hash: sbtc.code_hash,
        },
    )?;

    Ok((app, lb_factory, deployed_contracts))
}

pub fn extract_contract_info(
    deployed_contracts: &DeployedContracts,
    symbol: &str,
) -> StdResult<ContractInfo> {
    Ok(deployed_contracts
        .get(&SupportedContracts::Snip20(symbol.to_string()))
        .unwrap()
        .clone()
        .into())
}

pub fn token_type_snip20_generator(contract: &ContractInfo) -> StdResult<TokenType> {
    Ok(TokenType::CustomToken {
        contract_addr: contract.address.clone(),
        token_code_hash: contract.code_hash.clone(),
    })
}

fn safe64_divide(numerator: u128, denominator: u64) -> u64 {
    (numerator / denominator as u128) as u64
}

pub fn get_id(active_id: u32, i: u32, nb_bin_y: u32) -> u32 {
    let mut id: u32 = active_id + i;

    if nb_bin_y > 0 {
        id = id - nb_bin_y + 1;
    };

    safe24(id)
}

pub fn get_total_bins(nb_bin_x: u32, nb_bin_y: u32) -> u32 {
    if nb_bin_x > 0 && nb_bin_y > 0 {
        return nb_bin_x + nb_bin_y - 1; // Convert to u256
    }
    nb_bin_x + nb_bin_y
}

// Placeholder function for safe24
// Ensure the value fits into 24 bits.
fn safe24(value: u32) -> u32 {
    if value >= (1 << 24) {
        panic!("Value too large for 24 bits");
    }
    value
}

// Utility function to bound a value within a range [min, max]
pub fn bound<T: PartialOrd>(value: T, min: T, max: T) -> T {
    if value < min {
        return min;
    }
    if value > max {
        return max;
    }
    value
}

thread_local! {
    /// Each test has its own thread, so each has its own random numbers. A failed test prints the
    /// seed. `LB_TEST_SEED=<seed>` repeats it.
    static RNG: RefCell<StdRng> = {
        let seed = match std::env::var("LB_TEST_SEED") {
            Ok(seed) => seed.parse().expect("LB_TEST_SEED is not a number"),
            Err(_) => rand::random(),
        };
        println!("LB_TEST_SEED={seed}");
        RefCell::new(StdRng::seed_from_u64(seed))
    };
}

pub fn generate_random<T>(min: T, max: T) -> T
where
    T: rand::distributions::uniform::SampleUniform + PartialOrd,
{
    RNG.with(|rng| rng.borrow_mut().gen_range(min..=max))
}

#[allow(clippy::too_many_arguments)]
pub fn liquidity_parameters_generator(
    // Assuming lbPair has methods to get tokenX and tokenY
    // lbPair: &LBPair,
    _deployed_contracts: &DeployedContracts,
    active_id: u32,
    token_x: ContractInfo,
    token_y: ContractInfo,
    amount_x: Uint128,
    amount_y: Uint128,
    nb_bins_x: u32,
    nb_bins_y: u32,
) -> StdResult<LiquidityParameters> {
    liquidity_parameters_generator_custom(
        // Assuming lbPair has methods to get tokenX and tokenY
        // lbPair: &LBPair,
        _deployed_contracts,
        active_id,
        token_x,
        token_y,
        amount_x,
        amount_y,
        nb_bins_x,
        nb_bins_y,
        DEFAULT_BIN_STEP,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn liquidity_parameters_generator_custom(
    // Assuming lbPair has methods to get tokenX and tokenY
    // lbPair: &LBPair,
    _deployed_contracts: &DeployedContracts,
    active_id: u32,
    token_x: ContractInfo,
    token_y: ContractInfo,
    amount_x: Uint128,
    amount_y: Uint128,
    nb_bins_x: u32,
    nb_bins_y: u32,
    bin_step: u16,
) -> StdResult<LiquidityParameters> {
    let total = get_total_bins(nb_bins_x, nb_bins_y);

    if active_id > U24::MAX {
        panic!("active_id too big");
    }

    let mut distribution_x: Vec<u64> = Vec::new();
    let mut distribution_y: Vec<u64> = Vec::new();

    let mut delta_ids = Vec::new();

    for i in 0..total {
        if nb_bins_y > 0 {
            delta_ids.push(i as i64 - nb_bins_y as i64 + 1_i64);
        } else {
            delta_ids.push(i as i64);
        }
        let id = get_id(active_id, i, nb_bins_y);
        let distrib_x = if id >= active_id && nb_bins_x > 0 {
            safe64_divide(PRECISION, nb_bins_x as u64)
        } else {
            0
        };

        distribution_x.push(distrib_x);

        let distrib_y = if id <= active_id && nb_bins_y > 0 {
            safe64_divide(PRECISION, nb_bins_y as u64)
        } else {
            0
        };
        distribution_y.push(distrib_y);
    }

    // without bins for a token, all of it comes back to the user
    let min = |amount: Uint128, bins: u32| match bins {
        0 => Uint128::zero(),
        _ => amount.multiply_ratio(90u128, 100u128),
    };

    let liquidity_parameters = LiquidityParameters {
        token_x: TokenType::CustomToken {
            contract_addr: token_x.address,
            token_code_hash: token_x.code_hash,
        },
        token_y: TokenType::CustomToken {
            contract_addr: token_y.address,
            token_code_hash: token_y.code_hash,
        },
        bin_step,
        amount_x,
        amount_y,
        amount_x_min: min(amount_x, nb_bins_x),
        amount_y_min: min(amount_y, nb_bins_y),
        active_id_desired: active_id,
        id_slippage: 15,
        delta_ids,
        distribution_x,
        distribution_y,
        deadline: 99999999999,
    };

    Ok(liquidity_parameters)
}

pub fn mint_token_helper(
    app: &mut App,
    deployed_contracts: &DeployedContracts,
    addrs: &Addrs,
    user: String,
    tokens_to_mint: Vec<(&str, Uint128)>,
) -> StdResult<()> {
    let admin = &addrs.admin().to_string();

    // Adding minters and minting for SSCRT and SHADE
    for (token, amount) in tokens_to_mint {
        snip20::add_minters_exec(
            app,
            admin,
            deployed_contracts,
            token,
            vec![admin.to_string()],
        )?;
        snip20::mint_exec(
            app,
            admin,
            deployed_contracts,
            token,
            &vec![],
            user.clone(),
            amount,
        )?;
        snip20::set_viewing_key_exec(
            app,
            &user.clone(),
            deployed_contracts,
            token,
            "viewing_key".to_owned(),
        )?;
    }
    Ok(())
}

pub fn increase_allowance_helper(
    app: &mut App,
    deployed_contracts: &DeployedContracts,
    sender: String,
    spender: String,
    tokens_to_mint: Vec<(&str, Uint128)>,
) -> StdResult<()> {
    for (token, _) in tokens_to_mint {
        snip20::set_allowance_exec(
            app,
            &sender.clone(),
            deployed_contracts,
            token,
            spender.clone(),
            Uint128::MAX,
            None,
        )?;
    }

    Ok(())
}

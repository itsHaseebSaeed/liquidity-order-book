//! One test per bug found in the pre-release review of the math libraries.
//! Every test here failed before the matching fix.

use cosmwasm_std::testing::mock_dependencies;
use ethnum::{I256, U256};
use liquidity_book::libraries::{
    bin_helper::BinError,
    constants::{MAX_LIQUIDITY_PER_BIN, SCALE},
    math::{
        liquidity_configurations::LiquidityConfigurations, tree_math::MockTreeUint24, u24::U24,
        u256x256_math::U256x256Math,
    },
    BinHelper, Bytes32, OracleMap, OracleSample, PackedUint128Math, PairParameters, PriceHelper,
    TreeUint24, U128x128Math,
};
use secret_toolkit::{
    serialization::Bincode2,
    storage::{Keymap, KeymapBuilder, WithoutIter},
};

const CENTER: u32 = 1 << 23;

static ORACLE: Keymap<u16, OracleSample, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"oracle").without_iter().build();

/// `x * price` nearly fills 256 bits, so adding `y` wraps to a small number.
#[test]
fn get_liquidity_rejects_overflow_from_y() {
    let price = U256::MAX / U256::from(u128::MAX);
    let amounts = Bytes32::encode(u128::MAX, 2);

    assert!(amounts.get_liquidity(price).is_err());
}

/// Bins this far from the center have no representable price. They used to be priced at 1.0.
#[test]
fn price_is_an_error_when_the_exponent_is_out_of_range() {
    for id in [CENTER + (1 << 20), CENTER - (1 << 20), 0, U24::MAX] {
        for bin_step in [1, 25, 100] {
            assert!(
                PriceHelper::get_price_from_id(id, bin_step).is_err(),
                "id {id}, bin step {bin_step}"
            );
        }
    }
}

/// log2(2^-128) is -128 in 128.128 fixed point, not the bare integer -128.
#[test]
fn log2_of_the_smallest_price_is_scaled() {
    assert_eq!(U256::ONE.log2().unwrap(), I256::from(-128) << 128);
}

/// A swapper must never receive more than the bin price allows.
#[test]
fn swap_cannot_drain_a_bin_when_the_full_price_exceeds_u128() {
    let bin_step = 100;
    let id = CENTER - 7_000; // price is about 2^-100
    let price = PriceHelper::get_price_from_id(id, bin_step).unwrap();
    let amount_in = u128::MAX / 4;

    for k in 0..32u128 {
        let reserves = Bytes32::encode(0, (1 << 40) + k * 8_589_934_583);
        let (_, out, _) = reserves
            .get_amounts(
                PairParameters::default(),
                bin_step,
                true,
                id,
                Bytes32::encode_first(amount_in),
            )
            .unwrap();

        let fair = (U256::from(amount_in) * price) >> 128u8;
        assert!(
            U256::from(out.decode_y()) <= fair + 1,
            "k {k}: got {} but the price allows {fair}",
            out.decode_y()
        );
    }
}

#[test]
fn deposits_above_the_bin_liquidity_cap_are_rejected() {
    let price = SCALE; // 1.0
    let cap = (MAX_LIQUIDITY_PER_BIN >> 128u8).as_u128();

    // into an empty bin
    assert!([0u8; 32]
        .get_shares_and_effective_amounts_in(Bytes32::encode(0, cap + 1), price, U256::ZERO)
        .is_err());
    // on top of existing liquidity
    let reserves = Bytes32::encode(0, cap);
    let supply = reserves.get_liquidity(price).unwrap();
    assert!(reserves
        .get_shares_and_effective_amounts_in(Bytes32::encode(0, cap / 2), price, supply)
        .is_err());
}

/// The first deposit mints sqrt(liquidity) shares, as in Joe v2.2.
#[test]
fn first_deposit_mints_the_square_root_of_liquidity() {
    let (shares, amounts) = [0u8; 32]
        .get_shares_and_effective_amounts_in(Bytes32::encode(0, 1_000_000), SCALE, U256::ZERO)
        .unwrap();

    assert_eq!(shares, U256::from(1_000u128) << 64);
    assert_eq!(amounts, Bytes32::encode(0, 1_000_000));
}

/// A large move between bins must cap the volatility, not overflow.
#[test]
fn volatility_accumulator_is_capped_for_large_moves() {
    let mut params = PairParameters::default();
    params
        .set_static_fee_parameters(5_000, 30, 600, 5_000, 40_000, 1_000, 350_000)
        .unwrap();

    params.update_volatility_accumulator(U24::MAX).unwrap();
    assert_eq!(params.get_volatility_accumulator(), 350_000);
}

/// The field is 24 bits wide. Larger values used to be cut down without an error.
#[test]
fn variable_fee_control_wider_than_24_bits_is_rejected() {
    let mut params = PairParameters::default();
    assert!(params
        .set_static_fee_parameters(5_000, 30, 600, 5_000, 1 << 24, 1_000, 350_000)
        .is_err());
}

/// Removing the last bin under a branch must clear the branch, or searches find a ghost bin.
#[test]
fn removed_bins_leave_no_trace_in_the_tree() {
    let mut tree = MockTreeUint24::new();
    tree.add(0x050505);
    tree.remove(0x050505);

    assert_eq!(tree.find_first_right(U24::MAX), U24::MAX);
    assert_eq!(tree.find_first_left(0), 0);
    assert_eq!(tree.level0, [0u8; 32]);
}

/// Moving to a new oracle sample must restart its lifetime.
#[test]
fn a_new_oracle_sample_starts_with_no_lifetime() {
    let mut deps = mock_dependencies();
    let storage = deps.as_mut().storage;
    let mut params = PairParameters::default();
    params.set_oracle_id(1).set_active_id(CENTER).unwrap();
    ORACLE.increase_length(storage, 1, 3).unwrap();

    let now = 1_700_000_199; // not a multiple of 256: the old cast to u8 hid the bug there
    let params = ORACLE.update_oracle(storage, now, params, CENTER).unwrap();
    let sample = ORACLE.get_sample(storage, params.get_oracle_id()).unwrap();
    assert_eq!(sample.get_sample_lifetime(), 0);
    assert_eq!(sample.get_sample_last_update(), now);

    // and an update one second later is recorded rather than skipped
    let params = ORACLE
        .update_oracle(storage, now + 1, params, CENTER)
        .unwrap();
    let later = ORACLE.get_sample(storage, params.get_oracle_id()).unwrap();
    assert_eq!(later.get_sample_last_update(), now + 1);
    assert_eq!(
        later.get_cumulative_id() - sample.get_cumulative_id(),
        CENTER as u64
    );
}

/// Real cumulative ids are about 1.4e16, so weighting them needs more than 64 bits.
#[test]
fn weighted_average_does_not_overflow() {
    let c1 = CENTER as u64 * 1_700_000_000;
    let hour = 3_600;
    let c2 = c1 + CENTER as u64 * 2 * hour;
    let s1 = OracleSample::encode(2, c1, 0, 0, 0, 1_700_000_000);
    let s2 = OracleSample::encode(2, c2, 0, 0, 0, 1_700_000_000 + 2 * hour);

    let (id, _, _) = OracleSample::get_weighted_average(s1, s2, hour, hour);
    assert_eq!(id, c1 + CENTER as u64 * hour);
}

/// A distribution above 100%, or stray high bits, must be refused.
#[test]
fn invalid_liquidity_configurations_are_rejected() {
    let one = 1_000_000_000_000_000_000;
    let amounts = Bytes32::encode(1_000, 1_000);
    for config in [
        LiquidityConfigurations::encode_params(one + 1, 0, CENTER),
        LiquidityConfigurations::encode_params(0, one + 1, CENTER),
        LiquidityConfigurations((U256::ONE << 200u8).to_le_bytes()),
    ] {
        assert!(config.get_amounts_and_id(amounts).is_err());
    }
}

/// Rounding up the largest possible result used to wrap around to 0 in release builds.
#[test]
fn rounding_up_past_the_maximum_is_an_error() {
    // both exact results are U256::MAX plus a fraction
    let half = U256::ONE << 255u8;
    assert!((U256::MAX - 2)
        .mul_div_round_up(half - 1, half - 2)
        .is_err());
    assert!((U256::MAX - 1).mul_shift_round_up(half + 1, 255).is_err());
}

#[test]
fn division_by_zero_is_an_error_and_not_a_crash() {
    assert!(U256::ONE.mul_div_round_down(U256::ONE, U256::ZERO).is_err());
    // three equal numbers were an exception
    assert!(U256::ZERO
        .mul_div_round_down(U256::ZERO, U256::ZERO)
        .is_err());
    assert!(U256::ONE.shift_div_round_down(128, U256::ZERO).is_err());
}

#[test]
fn sqrt_is_exact_at_the_edges() {
    assert_eq!(U256::ZERO.sqrt(), U256::ZERO);
    for root in [
        U256::from(1u8),
        U256::from(2u8),
        U256::from(1_000_003u32),
        U256::from(u64::MAX),
        U256::from(u128::MAX),
    ] {
        assert_eq!((root * root).sqrt(), root);
        assert_eq!((root * root - 1).sqrt(), root - 1);
    }
    assert_eq!(U256::MAX.sqrt(), U256::from(u128::MAX));
}

/// Why this library uses `checked_*` calls: the `U256` operators ignore `overflow-checks = true`
/// and wrap around without any error in release builds.
#[cfg(not(debug_assertions))]
#[test]
fn u256_operators_wrap_silently_in_release_builds() {
    let max = std::hint::black_box(U256::MAX);
    assert_eq!(max + U256::ONE, U256::ZERO);
}

/// Burning more than the supply must not cut the payout down to 128 bits.
#[test]
fn withdrawals_above_128_bits_are_rejected() {
    let bin = Bytes32::encode(u128::MAX, 0);
    assert!(bin
        .get_amount_out_of_bin(U256::from(3u8), U256::from(2u8))
        .is_err());
}

// ---- Not bugs, but no other test noticed when these were changed. ----

/// The fee of a swap stays in the bin, so a swap can fill it up too.
#[test]
fn swaps_that_exceed_the_bin_liquidity_cap_are_rejected() {
    let cap = (MAX_LIQUIDITY_PER_BIN >> 128u8).as_u128();
    let mut parameters = PairParameters::default();
    parameters
        .set_static_fee_parameters(5_000, 0, 0, 0, 0, 0, 0)
        .unwrap();
    for swap_for_y in [true, false] {
        // the price is 1, and the fee of this swap is 0.05%
        let swap = |liquidity: u128| {
            Bytes32::encode_alt(liquidity, !swap_for_y).get_amounts(
                parameters,
                10,
                swap_for_y,
                CENTER,
                Bytes32::encode_alt(1_000_000, swap_for_y),
            )
        };
        assert!(swap(cap - 500).is_ok());
        assert_eq!(swap(cap - 499), Err(BinError::MaxLiquidityPerBinExceeded));
    }
}

#[test]
fn a_bin_can_be_empty_on_one_side() {
    let bin = Bytes32::encode(1, 0);
    assert!(!bin.is_empty(true) && bin.is_empty(false));
    let bin = Bytes32::encode(0, 1);
    assert!(bin.is_empty(true) && !bin.is_empty(false));
}

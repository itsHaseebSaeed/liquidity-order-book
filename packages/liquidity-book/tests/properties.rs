//! Randomized tests for the math libraries.
//!
//! The expected values come from exact 512-bit arithmetic or from a much simpler model
//! (for example a sorted set for the bin tree), never from the code under test.

use std::collections::BTreeSet;

use cosmwasm_std::testing::mock_dependencies;
use ethnum::U256;
use liquidity_book::libraries::{
    constants::MAX_LIQUIDITY_PER_BIN,
    math::{tree_math::MockTreeUint24, u24::U24, u256x256_math::U256x256Math},
    BinHelper, Bytes32, FeeHelper, OracleMap, OracleSample, PackedUint128Math, PairParameters,
    PriceHelper, TreeUint24,
};
use primitive_types::U512;
use proptest::prelude::*;
use secret_toolkit::{
    serialization::Bincode2,
    storage::{Keymap, KeymapBuilder, WithoutIter},
};

const CENTER: u32 = 1 << 23;
const ONE_E18: u128 = 1_000_000_000_000_000_000;
const MAX_FEE: u128 = ONE_E18 / 10;

static ORACLE: Keymap<u16, OracleSample, Bincode2, WithoutIter> =
    KeymapBuilder::new(b"oracle").without_iter().build();

fn wide(a: U256) -> U512 {
    U512::from_little_endian(&a.to_le_bytes())
}

fn w(a: u128) -> U512 {
    U512::from(a)
}

fn two_pow(n: usize) -> U512 {
    U512::one() << n
}

/// `price * x + y * 2^128`, exact
fn liquidity(x: u128, y: u128, price: U256) -> U512 {
    wide(price) * w(x) + (w(y) << 128)
}

fn div_up(a: U512, b: U512) -> U512 {
    (a + b - 1) / b
}

/// All sizes are equally likely, with extra weight on the edges.
fn amount() -> impl Strategy<Value = u128> {
    prop_oneof![
        1 => Just(0u128),
        1 => Just(u128::MAX),
        2 => 0u128..1000,
        6 => (any::<u128>(), 0u32..128).prop_map(|(v, s)| v >> s),
    ]
}

fn any_u256() -> impl Strategy<Value = U256> {
    prop_oneof![
        1 => Just(U256::MAX),
        1 => (0u32..256).prop_map(|s| U256::ONE << s),
        8 => (any::<u128>(), any::<u128>(), 0u32..256)
            .prop_map(|(h, l, s)| U256::from_words(h, l) >> s),
    ]
}

/// (id, bin step, price) over every id that has a price
fn bin() -> impl Strategy<Value = (u32, u16, U256)> {
    (1u16..=100).prop_flat_map(|step| {
        let max = (128.0 * 2f64.ln() / (f64::from(step) / 1e4).ln_1p()) as i64;
        let max = max.min(0xfffff);
        prop_oneof![
            3 => -max..=max,
            2 => -2000i64..=2000,
            1 => Just(max - 1),
            1 => Just(-max + 1)
        ]
        .prop_filter_map("price exists", move |e| {
            let id = (i64::from(CENTER) + e) as u32;
            PriceHelper::get_price_from_id(id, step)
                .ok()
                .map(|p| (id, step, p))
        })
    })
}

/// Pair parameters whose total fee is within the 10% limit for bin steps up to 100
fn params() -> impl Strategy<Value = PairParameters> {
    (0u16..=50_000, 0u32..=0xffffff, 0u16..=2500, 0u32..=5000).prop_map(|(base, vfc, ps, va)| {
        let mut p = PairParameters::default();
        p.set_static_fee_parameters(base, 0, 0, 0, vfc, ps, 0xfffff)
            .unwrap();
        p.set_volatility_accumulator(va).unwrap();
        p
    })
}

/// (reserve x, reserve y) within the liquidity cap at this price
fn reserves(price: U256) -> impl Strategy<Value = (u128, u128)> {
    (amount(), amount()).prop_map(move |(mut x, mut y)| {
        while liquidity(x, y, price) > wide(MAX_LIQUIDITY_PER_BIN) {
            x >>= 1;
            y >>= 1;
        }
        (x, y)
    })
}

/// Compares a 256-bit result with the exact one: equal if it fits, an error if it does not.
macro_rules! assert_exact {
    ($got:expr, $exact:expr) => {
        let exact = $exact;
        match $got {
            Ok(got) => prop_assert_eq!(wide(got), exact),
            Err(e) => prop_assert!(exact >= two_pow(256), "unexpected error {}", e),
        }
    };
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 10_000,
        failure_persistence: None,
        max_global_rejects: 1_000_000,
        ..ProptestConfig::default()
    })]

    // ---- 256-bit math

    #[test]
    fn mul_div_is_exact(x in any_u256(), y in any_u256(), d in any_u256()) {
        prop_assume!(d > U256::ZERO);
        let product = wide(x) * wide(y);
        assert_exact!(x.mul_div_round_down(y, d), product / wide(d));
        // the sum in div_up could pass 512 bits, so round up by hand
        let up = product / wide(d) + u8::from(!(product % wide(d)).is_zero());
        assert_exact!(x.mul_div_round_up(y, d), up);
    }

    #[test]
    fn mul_shift_is_exact(x in any_u256(), y in any_u256(), offset: u8) {
        let product = wide(x) * wide(y);
        let down = product >> usize::from(offset);
        assert_exact!(x.mul_shift_round_down(y, offset), down);
        let up = down + u8::from((down << usize::from(offset)) != product);
        assert_exact!(x.mul_shift_round_up(y, offset), up);
    }

    #[test]
    fn shift_div_is_exact(x in any_u256(), offset: u8, d in any_u256()) {
        prop_assume!(d > U256::ZERO);
        let shifted = wide(x) << usize::from(offset);
        assert_exact!(x.shift_div_round_down(offset, d), shifted / wide(d));
        let up = shifted / wide(d) + u8::from(!(shifted % wide(d)).is_zero());
        assert_exact!(x.shift_div_round_up(offset, d), up);
    }

    #[test]
    fn sqrt_is_the_floor(x in any_u256()) {
        let root = wide(x.sqrt());
        prop_assert!(root * root <= wide(x));
        prop_assert!((root + 1) * (root + 1) > wide(x));
    }

    // ---- packed amounts

    #[test]
    fn packed_amounts_add_and_subtract(a in amount(), b in amount(), c in amount(), d in amount()) {
        let (left, right) = (Bytes32::encode(a, b), Bytes32::encode(c, d));
        prop_assert_eq!(left.decode(), (a, b));

        let sum = a.checked_add(c).zip(b.checked_add(d));
        prop_assert_eq!(left.add(right).ok().map(|r| r.decode()), sum);
        let difference = a.checked_sub(c).zip(b.checked_sub(d));
        prop_assert_eq!(left.sub(right).ok().map(|r| r.decode()), difference);
    }

    // ---- prices

    #[test]
    fn price_and_id_round_trip((id, step, price) in bin()) {
        // Prices near the ends of the range keep only a few significant bits (the smallest one is
        // the integer 1), so neighbouring bins share a price there. Joe has the same limit.
        if price.min(U256::MAX / price) >= U256::ONE << 20u8 {
            // log2 is approximate, so the neighbouring bin is acceptable
            let back = PriceHelper::get_id_from_price(price, step).unwrap();
            prop_assert!(back.abs_diff(id) <= 1, "{} became {}", id, back);
        }

        if let Ok(next) = PriceHelper::get_price_from_id(id + 1, step) {
            prop_assert!(next >= price, "prices must rise with the id");
        }
    }

    // ---- fees

    #[test]
    fn fees_round_in_favour_of_the_pool(amount in amount(), rate in 0u128..=MAX_FEE) {
        let from = amount.get_fee_amount_from(rate).unwrap();
        prop_assert_eq!(w(from), div_up(w(amount) * w(rate), w(ONE_E18)));
        let on_top = amount.get_fee_amount(rate).unwrap();
        prop_assert_eq!(w(on_top), div_up(w(amount) * w(rate), w(ONE_E18 - rate)));
        prop_assert!(amount.get_fee_amount_from(rate + MAX_FEE + 1).is_err());
    }

    // ---- bins

    #[test]
    fn liquidity_is_exact(x in amount(), y in amount(), (_, _, price) in bin()) {
        assert_exact!(Bytes32::encode(x, y).get_liquidity(price), liquidity(x, y, price));
    }

    #[test]
    fn withdrawals_pay_the_exact_share(
        rx in amount(), ry in amount(), a in any_u256(), b in any_u256(), c in any_u256()
    ) {
        let mut v = [a, b, c];
        v.sort();
        let [part, both, supply] = v;
        prop_assume!(supply > U256::ZERO);
        let bin = Bytes32::encode(rx, ry);
        let out = |shares| bin.get_amount_out_of_bin(shares, supply).unwrap().decode();

        let (x, y) = out(both);
        prop_assert_eq!(w(x), wide(both) * w(rx) / wide(supply));
        prop_assert_eq!(w(y), wide(both) * w(ry) / wide(supply));

        // splitting a withdrawal never pays more, and the last share takes everything
        let (first, second) = (out(part), out(both - part));
        prop_assert!(w(first.0) + w(second.0) <= w(x) && w(first.1) + w(second.1) <= w(y));
        prop_assert_eq!(out(supply), (rx, ry));
    }

    #[test]
    fn deposits_are_exact_and_cannot_profit(
        ((_, _, price), (rx, ry)) in bin().prop_flat_map(|b| (Just(b), reserves(b.2))),
        x in amount(), y in amount(), supply in any_u256(),
    ) {
        let bin = Bytes32::encode(rx, ry);
        let (user, before) = (liquidity(x, y, price), liquidity(rx, ry, price));
        let first = before.is_zero() || supply == U256::ZERO;
        let result = bin.get_shares_and_effective_amounts_in(Bytes32::encode(x, y), price, supply);

        let Ok((shares, amounts)) = result else {
            // Only three reasons to refuse: the cap, a sum above 128 bits or shares above 256 bits.
            let cap = wide(MAX_LIQUIDITY_PER_BIN);
            let overflow = rx.checked_add(x).is_none() || ry.checked_add(y).is_none();
            prop_assert!(
                before + user > cap || overflow || user * wide(supply) / before >= two_pow(256)
            );
            return Ok(());
        };

        let (ex, ey) = amounts.decode();
        prop_assert!(ex <= x && ey <= y);
        if user.is_zero() {
            prop_assert_eq!((shares, ex, ey), (U256::ZERO, 0, 0));
            return Ok(());
        }
        if first {
            let root = wide(shares);
            prop_assert!(root * root <= user && (root + 1) * (root + 1) > user);
            prop_assert_eq!((ex, ey), (x, y));
            prop_assert!(user <= wide(MAX_LIQUIDITY_PER_BIN));
            return Ok(());
        }

        prop_assert_eq!(wide(shares), user * wide(supply) / before);
        let paid = liquidity(ex, ey, price);
        let owed = div_up(wide(shares) * before, wide(supply));
        prop_assert!(paid >= owed, "the depositor underpaid");
        prop_assert!(paid - owed < wide(price.max(U256::ONE << 128u8)), "the depositor overpaid");
        prop_assert!(before + paid <= wide(MAX_LIQUIDITY_PER_BIN));

        // withdrawing straight away never returns more value than was paid
        if let Some(total) = supply.checked_add(shares) {
            let after = Bytes32::encode(rx + ex, ry + ey);
            let (ox, oy) = after.get_amount_out_of_bin(shares, total).unwrap().decode();
            prop_assert!(liquidity(ox, oy, price) <= paid);
        }
    }

    #[test]
    fn swaps_are_exact(
        ((id, step, price), (rx, ry)) in bin().prop_flat_map(|b| (Just(b), reserves(b.2))),
        input in amount(), swap_for_y: bool, p in params(),
    ) {
        let rate = p.get_total_fee(step).unwrap();
        prop_assume!(rate <= MAX_FEE);
        let reserve_out = if swap_for_y { ry } else { rx };
        prop_assume!(reserve_out > 0); // the pair skips empty bins

        // what it costs to empty the bin
        let net = if swap_for_y {
            div_up(w(reserve_out) << 128, wide(price))
        } else {
            div_up(w(reserve_out) * wide(price), two_pow(128))
        };
        let max_fee = div_up(net * w(rate), w(ONE_E18 - rate));
        let (paid, fee, out) = if w(input) >= net + max_fee {
            (net + max_fee, max_fee, w(reserve_out))
        } else {
            let fee = div_up(w(input) * w(rate), w(ONE_E18));
            let net = w(input) - fee;
            let out = if swap_for_y {
                (net * wide(price)) >> 128
            } else {
                (net << 128) / wide(price)
            };
            (w(input), fee, out.min(w(reserve_out)))
        };

        // the output is never worth more than the input after fees
        if swap_for_y {
            prop_assert!(out << 128 <= wide(price) * (paid - fee));
        } else {
            prop_assert!(out * wide(price) <= (paid - fee) << 128);
        }

        let pack = |amount: u128, x: bool| if x { Bytes32::encode(amount, 0) } else { Bytes32::encode(0, amount) };
        let bin = Bytes32::encode(rx, ry);
        match bin.get_amounts(p, step, swap_for_y, id, pack(input, swap_for_y)) {
            Ok((got_in, got_out, got_fee)) => {
                prop_assert_eq!(got_in, pack(paid.as_u128(), swap_for_y));
                prop_assert_eq!(got_out, pack(out.as_u128(), !swap_for_y));
                prop_assert_eq!(got_fee, pack(fee.as_u128(), swap_for_y));
            }
            Err(e) => {
                let (nx, ny) = if swap_for_y {
                    (w(rx) + paid, w(ry) - out)
                } else {
                    (w(rx) - out, w(ry) + paid)
                };
                let after = wide(price) * nx + (ny << 128);
                prop_assert!(
                    nx >= two_pow(128) || ny >= two_pow(128) || after > wide(MAX_LIQUIDITY_PER_BIN),
                    "unexpected error {}", e
                );
            }
        }
    }

    /// Depositing off-ratio into the active bin is a hidden swap, so it must pay a swap's fee.
    #[test]
    fn composition_fees_never_exceed_the_deposit(
        ((_, step, price), (rx, ry)) in bin().prop_flat_map(|b| (Just(b), reserves(b.2))),
        x in amount(), y in amount(), shift in 0u32..64, p in params(),
    ) {
        let bin = Bytes32::encode(rx, ry);
        let supply = bin.get_liquidity(price).unwrap().sqrt() >> shift;
        prop_assume!(supply > U256::ZERO);
        prop_assume!(p.get_total_fee(step).unwrap() <= MAX_FEE);
        let Ok((shares, amounts)) =
            bin.get_shares_and_effective_amounts_in(Bytes32::encode(x, y), price, supply)
        else {
            return Ok(());
        };
        let (fx, fy) = bin
            .get_composition_fees(p, step, amounts, supply, shares)
            .unwrap()
            .decode();
        let (ex, ey) = amounts.decode();
        prop_assert!(fx <= ex && fy <= ey);
        prop_assert!(fx == 0 || fy == 0);
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 1_000,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// The tree must behave like a sorted set.
    #[test]
    fn tree_behaves_like_a_sorted_set(
        ops in prop::collection::vec((any::<bool>(), tree_id()), 1..60),
        lookups in prop::collection::vec(tree_id(), 1..20),
    ) {
        let mut tree = MockTreeUint24::new();
        let mut set = BTreeSet::new();
        for (add, id) in ops {
            if add {
                prop_assert_eq!(tree.add(id), set.insert(id));
            } else {
                prop_assert_eq!(tree.remove(id), set.remove(&id));
            }
            for &id in &lookups {
                prop_assert_eq!(tree.contains(id), set.contains(&id));
                let below = set.range(..id).next_back().copied().unwrap_or(U24::MAX);
                prop_assert_eq!(tree.find_first_right(id), below);
                let above = set.range(id + 1..).next().copied().unwrap_or(0);
                prop_assert_eq!(tree.find_first_left(id), above);
            }
        }
    }

    /// Whatever the history, the average bin between two times lies among the bins that were
    /// active, and the total up to now is the exact time-weighted sum.
    #[test]
    fn oracle_averages_stay_within_the_active_bins(
        length in 1u16..12,
        moves in prop::collection::vec((0u64..400, 0u32..=U24::MAX), 1..60),
        times in prop::collection::vec((0.0..1.0f64, 0.0..1.0f64), 10),
    ) {
        let mut deps = mock_dependencies();
        let storage = deps.as_mut().storage;
        let mut now = 1_700_000_199u64;
        let mut p = PairParameters::default();
        p.set_oracle_id(1).set_active_id(CENTER).unwrap();
        ORACLE.increase_length(storage, 1, length).unwrap();
        p = ORACLE.update_oracle(storage, now, p, CENTER).unwrap();

        let mut total = u128::from(CENTER) * u128::from(now);
        let (mut min, mut max) = (CENTER, CENTER);
        for (wait, id) in moves {
            now += wait;
            total += u128::from(p.get_active_id()) * u128::from(wait);
            p = ORACLE.update_oracle(storage, now, p, id).unwrap();
            // the new bin counts only once time has passed in it
            p.set_active_id(id).unwrap();
            min = min.min(id);
            max = max.max(id);
        }

        let at = |t| ORACLE.get_sample_at(storage, p.get_oracle_id(), t);
        let (time, cumulative, ..) = at(now).unwrap();
        prop_assert_eq!((time, u128::from(cumulative)), (now, total));

        for (a, b) in times {
            let span = 1_500.0;
            let (mut t1, mut t2) = (now - (a * span) as u64, now - (b * span) as u64);
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            // times before the oldest sample are refused
            let (Ok(one), Ok(two)) = (at(t1), at(t2)) else { continue };
            let (moved, dt) = (two.1 - one.1, t2 - t1);
            prop_assert!(moved + 1 >= u64::from(min) * dt && moved <= u64::from(max) * dt + 1);
        }
    }
}

/// Ids that often share branches of the tree
fn tree_id() -> impl Strategy<Value = u32> {
    prop_oneof![
        2 => 0u32..=U24::MAX,
        3 => (0u32..3, 0u32..3, 0u32..3).prop_map(|(a, b, c)| ((a * 127) << 16) | ((b * 127) << 8) | (c * 127)),
        1 => prop_oneof![Just(0), Just(U24::MAX), Just(CENTER)],
    ]
}

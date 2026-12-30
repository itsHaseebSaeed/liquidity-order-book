//! Random sequences of what users and the owner can do with a pair. After every step, the test
//! checks that no money is missing and that nobody took something from the liquidity providers.
//!
//! `PROPTEST_CASES=10000 cargo test --release sequences` runs that many sequences in each market.

use crate::{compat, harness::*};
use cosmwasm_std::{to_binary, Addr, ContractInfo, Uint128, Uint256, Uint64};
use liquidity_book::{
    interfaces::{lb_factory, lb_pair::*, lb_router},
    libraries::{LiquidityConfigurations, PriceHelper},
};
use primitive_types::U512;
use proptest::{
    prelude::*,
    test_runner::{TestError, TestRunner},
};
use shade_protocol::snip20;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

const USERS: [&str; 3] = ["alice", "bob", "carol"];
const KEY: &str = "key";

/// Part of a deposit for one bin: how far it is from the active one, and percentages of X and Y.
type Part = (i8, u8, u8);

#[derive(Clone, Debug)]
enum Step {
    Deposit {
        user: usize,
        x: u128,
        y: u128,
        parts: Vec<Part>,
        through_router: bool,
    },
    /// Give back a part (of 255) of the shares in some bins.
    Withdraw {
        user: usize,
        part: u8,
        bins: u64,
        through_router: bool,
    },
    Swap {
        user: usize,
        swap_for_y: bool,
        amount: u128,
        through_router: bool,
    },
    /// Swap for a part (of 255) of what the pair has.
    SwapForExact {
        user: usize,
        swap_for_y: bool,
        part: u8,
        extra: u8,
    },
    /// Tokens that somebody sends to the pair by mistake. The next user gets them.
    Lose {
        x: u128,
        y: u128,
    },
    GiveShares {
        from: usize,
        to: usize,
        part: u8,
        bins: u64,
    },
    /// Mallory deposits and withdraws everything at once.
    InAndOut {
        x: u128,
        y: u128,
        parts: Vec<Part>,
    },
    /// Mallory swaps and swaps back at once.
    ThereAndBack {
        swap_for_y: bool,
        amount: u128,
    },
    CollectFees,
    ForceDecay,
    SetFees {
        base_factor: u16,
        filter_period: u16,
        decay_period: u16,
        reduction_factor: u16,
        variable_fee_control: u32,
        protocol_share: u16,
        max_volatility_accumulator: u32,
    },
    GrowOracle(u16),
    Wait(u16),
}

// ---- random values ----

/// All sizes from 0 to 2^70 are equally likely.
fn amount() -> impl Strategy<Value = u128> {
    (0u32..70, any::<u128>()).prop_map(|(bits, random)| random >> (127 - bits))
}

/// Percentages that together are not above 100 for each token.
fn parts() -> impl Strategy<Value = Vec<Part>> {
    let part = (-12i8..=12, 0u8..=100, 0u8..=100);
    prop::collection::vec(part, 1..5).prop_map(|parts| {
        let mut left = (100, 100);
        let mut bins = BTreeMap::new();
        for (delta, x, y) in parts {
            let (x, y) = (
                if delta >= 0 { x.min(left.0) } else { 0 },
                if delta <= 0 { y.min(left.1) } else { 0 },
            );
            if (x, y) != (0, 0) && !bins.contains_key(&delta) {
                left = (left.0 - x, left.1 - y);
                bins.insert(delta, (delta, x, y));
            }
        }
        bins.into_values().collect()
    })
}

/// A bin can hold liquidity worth 2^107 Y. When one X is worth a lot, everybody uses less of it.
fn scale(step: &Step, active_id: u32) -> Step {
    let bits_of_price = (active_id as f64 - ID_ONE as f64) * (1.001f64).log2();
    let shift = (bits_of_price - 35.0).max(0.0) as u32;
    let mut step = step.clone();
    match &mut step {
        Step::Deposit { x, .. } | Step::InAndOut { x, .. } | Step::Lose { x, .. } => *x >>= shift,
        Step::Swap {
            swap_for_y: true,
            amount,
            ..
        }
        | Step::ThereAndBack {
            swap_for_y: true,
            amount,
        } => *amount >>= shift,
        _ => {}
    }
    step
}

fn step() -> impl Strategy<Value = Step> {
    let user = || 0..USERS.len();
    prop_oneof![
        5 => (user(), amount(), amount(), parts(), any::<bool>()).prop_map(
            |(user, x, y, parts, through_router)| Step::Deposit { user, x, y, parts, through_router }
        ),
        3 => (user(), prop_oneof![Just(255), any::<u8>()], any::<u64>(), any::<bool>()).prop_map(
            |(user, part, bins, through_router)| Step::Withdraw { user, part, bins, through_router }
        ),
        5 => (user(), any::<bool>(), amount(), any::<bool>()).prop_map(
            |(user, swap_for_y, amount, through_router)| Step::Swap { user, swap_for_y, amount, through_router }
        ),
        3 => (user(), any::<bool>(), any::<u8>(), any::<u8>()).prop_map(
            |(user, swap_for_y, part, extra)| Step::SwapForExact { user, swap_for_y, part, extra }
        ),
        1 => (amount(), amount()).prop_map(|(x, y)| Step::Lose { x, y }),
        1 => (user(), user(), any::<u8>(), any::<u64>()).prop_map(
            |(from, to, part, bins)| Step::GiveShares { from, to, part, bins }
        ),
        2 => (amount(), amount(), parts()).prop_map(|(x, y, parts)| Step::InAndOut { x, y, parts }),
        2 => (any::<bool>(), amount()).prop_map(
            |(swap_for_y, amount)| Step::ThereAndBack { swap_for_y, amount }
        ),
        1 => Just(Step::CollectFees),
        1 => Just(Step::ForceDecay),
        1 => (0u16..20_000, 0u16..100, 1u16..1_000, 0u16..=10_000, 0u32..100_000, 0u16..=2_500, 0u32..350_000)
            .prop_map(|(base_factor, filter_period, longer, reduction_factor, variable_fee_control, protocol_share, max_volatility_accumulator)| {
                Step::SetFees {
                    base_factor,
                    filter_period,
                    decay_period: filter_period + longer,
                    reduction_factor,
                    variable_fee_control,
                    protocol_share,
                    max_volatility_accumulator,
                }
            }),
        1 => (1u16..20).prop_map(Step::GrowOracle),
        2 => prop_oneof![Just(1), 1u16..2_000].prop_map(Step::Wait),
    ]
}

// ---- what the test sees ----

#[derive(Clone, Debug, PartialEq)]
struct Bin {
    reserves: (u128, u128),
    supply: Uint256,
}

#[derive(Clone, Debug, PartialEq)]
struct Snapshot {
    bins: BTreeMap<u32, Bin>,
    /// Tokens of the pair that are neither in a bin nor a protocol fee.
    unclaimed: (u128, u128),
    fees: (u128, u128),
}

struct Market {
    w: World,
    /// Every bin that ever had liquidity.
    seen: BTreeSet<u32>,
}

fn u512(value: Uint256) -> U512 {
    U512::from_big_endian(&value.to_be_bytes())
}

impl Market {
    fn new(active_id: u32) -> Self {
        let mut w = World::with_active_id(active_id);
        compat::register_tokens(&mut w);
        let (x, y) = (w.token_x.clone(), w.token_y.clone());
        let router = w.router.address.clone();
        for name in USERS.iter().chain(&["mallory", "fee_recipient", "admin"]) {
            let user = addr(name);
            let msg = ExecuteMsg::SetViewingKey {
                key: KEY.into(),
                padding: None,
            };
            w.exec_pair(&user, &msg).unwrap();
            compat::approve_router(&mut w, &user);
            for token in [&x, &y] {
                let msg = snip20::ExecuteMsg::SetViewingKey {
                    key: KEY.into(),
                    padding: None,
                };
                w.exec(&user, token, &msg).unwrap();
                w.allow(&user, &router, token, u128::MAX);
            }
        }
        Self {
            w,
            seen: BTreeSet::new(),
        }
    }

    fn balance(&self, user: &Addr, token: &ContractInfo) -> u128 {
        let msg = snip20::QueryMsg::Balance {
            address: user.to_string(),
            key: KEY.into(),
        };
        match self.w.query(token, &msg).unwrap() {
            snip20::QueryAnswer::Balance { amount } => amount.u128(),
            other => panic!("unexpected answer {other:?}"),
        }
    }

    fn balances(&self, user: &Addr) -> (u128, u128) {
        (
            self.balance(user, &self.w.token_x),
            self.balance(user, &self.w.token_y),
        )
    }

    fn shares(&self, user: &Addr, id: u32) -> Uint256 {
        let msg = QueryMsg::BalanceOf {
            account: user.to_string(),
            key: KEY.into(),
            id,
        };
        self.w.query_pair(&msg)
    }

    /// What the pair and the router have together: everything that no user has.
    fn held(&self) -> (u128, u128) {
        let supply = |token: &ContractInfo| {
            let msg = snip20::QueryMsg::TokenInfo {};
            match self.w.query(token, &msg).unwrap() {
                snip20::QueryAnswer::TokenInfo { total_supply, .. } => total_supply.unwrap().u128(),
                other => panic!("unexpected answer {other:?}"),
            }
        };
        let mut held = (supply(&self.w.token_x), supply(&self.w.token_y));
        for name in USERS.iter().chain(&["mallory", "fee_recipient", "admin"]) {
            let (x, y) = self.balances(&addr(name));
            held = (held.0 - x, held.1 - y);
        }
        held
    }

    fn price(&self, id: u32) -> U512 {
        let price = PriceHelper::get_price_from_id(id, DEFAULT_BIN_STEP).unwrap();
        U512::from_big_endian(&price.to_be_bytes())
    }

    /// What the tokens are worth in the bin `id`, in Y times 2^128.
    fn value(&self, id: u32, (x, y): (u128, u128)) -> U512 {
        U512::from(x) * self.price(id) + (U512::from(y) << 128)
    }

    /// Reads everything and checks what must be true at any time.
    fn look(&mut self) -> Snapshot {
        let mut bins = BTreeMap::new();
        let mut start = None;
        loop {
            let page: AllBinsResponse = self.w.query_pair(&QueryMsg::GetAllBins {
                id: start,
                page: None,
                page_size: Some(100),
            });
            for bin in page.reserves {
                let reserves = (bin.bin_reserve_x.u128(), bin.bin_reserve_y.u128());
                bins.insert(bin.bin_id, reserves);
            }
            if page.last_id == 0 {
                break;
            }
            start = Some(page.last_id);
        }
        self.seen.extend(bins.keys());

        // the list of bins with liquidity is complete, and every share belongs to a user
        let active_id = self.w.active_id();
        let mut total = (0, 0);
        let mut snapshot = BTreeMap::new();
        for id in self.seen.iter().copied() {
            let reserves = self.w.bin(id);
            let supply = self.w.total_supply(id);
            let owned = USERS.iter().chain(&["mallory"]);
            let owned = owned.fold(Uint256::zero(), |sum, name| {
                sum + self.shares(&addr(name), id)
            });
            assert_eq!(supply, owned, "the shares of bin {id} do not add up");
            assert_eq!(
                supply.is_zero(),
                reserves == (0, 0),
                "bin {id} has {supply} shares of {reserves:?}"
            );
            assert_eq!(bins.get(&id).copied().unwrap_or_default(), reserves);
            // bins below the active one only have Y, and bins above it only have X
            assert!(id >= active_id || reserves.0 == 0, "bin {id} has X");
            assert!(id <= active_id || reserves.1 == 0, "bin {id} has Y");
            total = (total.0 + reserves.0, total.1 + reserves.1);
            if !supply.is_zero() {
                snapshot.insert(id, Bin { reserves, supply });
            }
        }
        assert_eq!(total, self.w.reserves(), "the bins are not the reserves");

        // the pair can pay everybody
        let fees = self.w.protocol_fees();
        let held = self.held();
        let left = |held: u128, reserves: u128, fees: u128| {
            held.checked_sub(reserves + fees)
                .unwrap_or_else(|| panic!("the pair has {held} but owes {reserves} + {fees}"))
        };
        Snapshot {
            bins: snapshot,
            unclaimed: (left(held.0, total.0, fees.0), left(held.1, total.1, fees.1)),
            fees,
        }
    }

    fn ids(&self, parts: &[Part]) -> Vec<u32> {
        let active_id = self.w.active_id() as i64;
        let id = |part: &Part| (active_id + part.0 as i64) as u32;
        parts.iter().map(id).collect()
    }

    fn configs(&self, parts: &[Part]) -> Vec<LiquidityConfigurations> {
        let percent = PRECISION / 100;
        let config = |(id, part): (u32, &Part)| {
            LiquidityConfigurations::new(part.1 as u64 * percent, part.2 as u64 * percent, id)
        };
        let bins = self.ids(parts).into_iter().zip(parts);
        bins.map(|bin| config(bin).unwrap()).collect()
    }

    /// The bins that a bit of `bins` stands for, and a part of the user's shares in them.
    fn choose(&self, user: &Addr, part: u8, bins: u64) -> (Vec<u32>, Vec<Uint256>) {
        let chosen = self.seen.iter().enumerate();
        let chosen = chosen.filter(|(i, _)| bins >> (i % 64) & 1 == 1);
        let part = Uint256::from(part as u128);
        chosen
            .map(|(_, id)| (*id, self.shares(user, *id)))
            .map(|(id, shares)| (id, shares.multiply_ratio(part, 255u128)))
            .filter(|(_, shares)| !shares.is_zero())
            .unzip()
    }

    /// This user, or the next one who has shares.
    fn owner(&self, user: usize) -> usize {
        let has_shares = |user: &usize| {
            let user = addr(USERS[*user]);
            let mut ids = self.seen.iter();
            ids.any(|id| !self.shares(&user, *id).is_zero())
        };
        let mut users = (user..user + USERS.len()).map(|user| user % USERS.len());
        users.find(has_shares).unwrap_or(user)
    }

    fn swap_out(&self, amount_in: u128, swap_for_y: bool) -> SwapOutResponse {
        self.try_swap_out(amount_in, swap_for_y).unwrap()
    }

    /// Fails if a bin would have too much liquidity after the swap.
    fn try_swap_out(&self, amount_in: u128, swap_for_y: bool) -> Option<SwapOutResponse> {
        let msg = QueryMsg::GetSwapOut {
            amount_in: Uint128::new(amount_in),
            swap_for_y,
        };
        let res = self.w.query(&self.w.pair, &msg);
        accepted(res.map_err(Into::into), &["Max Liquidity Per Bin"])
    }

    /// Mallory and the users always have enough tokens.
    fn fund(&mut self, user: &Addr, x: u128, y: u128) {
        for (token, amount) in [(self.w.token_x.clone(), x), (self.w.token_y.clone(), y)] {
            if amount > 0 {
                self.w.fund(user, &token, amount);
            }
        }
    }
}

// ---- steps ----

/// Refusals that are correct. Everything else fails the test, above all errors of the math.
fn accepted<T: std::fmt::Debug>(res: anyhow::Result<T>, refusals: &[&str]) -> Option<T> {
    match res {
        Ok(value) => Some(value),
        Err(err) => {
            let err = root(err);
            let known = refusals.iter().any(|text| err.contains(text));
            assert!(known, "unexpected error: {err}");
            None
        }
    }
}

/// Runs a step. Returns whether the contracts accepted it.
fn run(m: &mut Market, step: &Step, before: &Snapshot) -> bool {
    const DEPOSIT: &[&str] = &[
        "Zero Shares for bin",
        "Zero amount for bin",
        "Max Liquidity Per Bin",
    ];
    const WITHDRAW: &[&str] = &["Zero amounts out for bin"];

    let unclaimed = |swap_for_y: bool| match swap_for_y {
        true => before.unclaimed.0,
        false => before.unclaimed.1,
    };
    let path = |m: &Market, swap_for_y: bool| {
        let (x, y) = (token(&m.w.token_x), token(&m.w.token_y));
        lb_router::Path {
            pair_bin_steps: vec![DEFAULT_BIN_STEP],
            versions: vec![lb_router::Version::V2_2],
            token_path: if swap_for_y { vec![x, y] } else { vec![y, x] },
        }
    };
    let pick = |(x, y): (u128, u128), first: bool| if first { x } else { y };
    let tokens = (m.w.token_x.clone(), m.w.token_y.clone());

    match step.clone() {
        Step::Deposit {
            user,
            x,
            y,
            parts,
            through_router,
        } => {
            if parts.is_empty() || (x, y) == (0, 0) {
                return false;
            }
            let user = addr(USERS[user]);
            let configs = m.configs(&parts);
            let ids = m.ids(&parts);
            let old: Vec<Uint256> = ids.iter().map(|id| m.shares(&user, *id)).collect();
            let minted = if through_router {
                m.fund(&user, x, y);
                let percent = PRECISION / 100;
                let part = |percents: u8| Uint64::new(percents as u64 * percent);
                let msg = lb_router::ExecuteMsg::AddLiquidity {
                    liquidity_parameters: lb_router::LiquidityParameters {
                        token_x: token(&tokens.0),
                        token_y: token(&tokens.1),
                        bin_step: DEFAULT_BIN_STEP,
                        amount_x: Uint128::new(x),
                        amount_y: Uint128::new(y),
                        amount_x_min: Uint128::zero(),
                        amount_y_min: Uint128::zero(),
                        active_id_desired: m.w.active_id(),
                        id_slippage: 0,
                        delta_ids: parts.iter().map(|part| part.0 as i64).collect(),
                        distribution_x: parts.iter().map(|p| part(p.1)).collect(),
                        distribution_y: parts.iter().map(|p| part(p.2)).collect(),
                        to: user.to_string(),
                        refund_to: user.to_string(),
                        deadline: Uint64::MAX,
                    },
                };
                let res = m.w.exec_router(&user, &msg);
                let Some(res) = accepted(res, DEPOSIT) else {
                    return false;
                };
                data::<lb_router::AddLiquidityResponse>(&res).liquidity_minted
            } else {
                m.w.pay_pair(&user, x, y);
                let msg = ExecuteMsg::Mint {
                    to: user.to_string(),
                    liquidity_configs: configs,
                    refund_to: user.to_string(),
                };
                let res = m.w.exec_pair(&user, &msg);
                let Some(res) = accepted(res, DEPOSIT) else {
                    return false;
                };
                data::<MintResponse>(&res).liquidity_minted
            };
            for ((id, old), minted) in ids.iter().zip(old).zip(minted) {
                assert!(!minted.is_zero());
                assert_eq!(m.shares(&user, *id), old + minted, "shares of bin {id}");
            }
            // the user got everything back that is not in a bin
            assert_eq!(m.look().unclaimed, (0, 0));
        }
        Step::Withdraw {
            user,
            part,
            bins,
            through_router,
        } => {
            let user = addr(USERS[m.owner(user)]);
            let (ids, amounts) = m.choose(&user, part, bins);
            if ids.is_empty() {
                return false;
            }
            let old = m.balances(&user);
            // what the shares are worth, rounded down
            let owed = ids.iter().zip(&amounts).fold((0, 0), |sum, (id, amount)| {
                let bin = &before.bins[id];
                let part = |reserve: u128| {
                    let part = u512(*amount) * U512::from(reserve) / u512(bin.supply);
                    part.as_u128()
                };
                (sum.0 + part(bin.reserves.0), sum.1 + part(bin.reserves.1))
            });
            let res = if through_router {
                let msg = lb_router::ExecuteMsg::RemoveLiquidity {
                    token_x: tokens.0.clone(),
                    token_y: tokens.1.clone(),
                    bin_step: DEFAULT_BIN_STEP,
                    amount_x_min: Uint128::new(owed.0),
                    amount_y_min: Uint128::new(owed.1),
                    ids,
                    amounts,
                    to: user.to_string(),
                    deadline: Uint64::MAX,
                };
                m.w.exec_router(&user, &msg)
            } else {
                m.w.burn(&user, &user, &user, ids, amounts)
            };
            if accepted(res, WITHDRAW).is_none() {
                return false;
            }
            let new = m.balances(&user);
            assert_eq!((new.0 - old.0, new.1 - old.1), owed);
        }
        Step::Swap {
            user,
            swap_for_y,
            amount,
            through_router,
        } => {
            let user = addr(USERS[user]);
            if amount == 0 {
                return false;
            }
            // the pair also swaps what somebody has lost
            let lost = unclaimed(swap_for_y);
            let mut amount = amount;
            let Some(mut quote) = m.try_swap_out(amount + lost, swap_for_y) else {
                return false;
            };
            let msg = |m: &Market, amount: u128, min: Uint128| {
                lb_router::ExecuteMsg::SwapExactTokensForTokens {
                    amount_in: Uint128::new(amount),
                    amount_out_min: min,
                    path: path(m, swap_for_y),
                    to: user.to_string(),
                    deadline: Uint64::MAX,
                }
            };
            let fund = |m: &mut Market, amount: u128| {
                m.fund(
                    &user,
                    if swap_for_y { amount } else { 0 },
                    if swap_for_y { 0 } else { amount },
                )
            };
            // the pair takes all or nothing, so try again with what it can take
            if !quote.amount_in_left.is_zero() {
                fund(m, amount);
                let msg = msg(m, amount, Uint128::zero());
                assert_fails(m.w.exec_router(&user, &msg), "Not enough liquidity!");
                amount = amount.saturating_sub(quote.amount_in_left.u128());
                quote = m.swap_out(amount + lost, swap_for_y);
            }
            if amount == 0 || !quote.amount_in_left.is_zero() {
                // somebody has lost more than the pair can take, and the next deposit gets it
                assert!(amount == 0 || lost > 0);
                return false;
            }
            if quote.amount_out.is_zero() {
                fund(m, amount);
                let msg = msg(m, amount, Uint128::zero());
                assert_fails(m.w.exec_router(&user, &msg), "Insufficient amount out!");
                return false;
            }
            let old = m.balances(&user);
            if through_router {
                fund(m, amount);
                let msg = msg(m, amount, quote.amount_out);
                m.w.exec_router(&user, &msg).unwrap();
            } else {
                m.w.swap(&user, swap_for_y, amount).unwrap();
            }
            let new = m.balances(&user);
            let (paid, received) = (
                pick(new, swap_for_y) - pick(old, swap_for_y),
                pick(new, !swap_for_y) - pick(old, !swap_for_y),
            );
            // the user had the new tokens only for the swap
            assert_eq!((paid, received), (0, quote.amount_out.u128()));
        }
        Step::SwapForExact {
            user,
            swap_for_y,
            part,
            extra,
        } => {
            let user = addr(USERS[user]);
            let has = pick(m.w.reserves(), !swap_for_y);
            let amount_out = has / 255 * part as u128;
            if amount_out == 0 || unclaimed(swap_for_y) > 0 {
                return false;
            }
            let msg = QueryMsg::GetSwapIn {
                amount_out: Uint128::new(amount_out),
                swap_for_y,
            };
            let quote: SwapInResponse = match m.w.query(&m.w.pair, &msg) {
                Ok(quote) => quote,
                Err(err) => {
                    // only when the user would need more than 2^128 of a token that is worth nothing
                    let err = err.to_string();
                    assert!(err.contains("Amount does not fit in 128 bits"), "{err}");
                    let price = m.price(m.w.active_id() - 100);
                    assert!(swap_for_y);
                    assert!((U512::from(amount_out) << 128) / price > U512::from(u128::MAX));
                    return false;
                }
            };
            assert!(quote.amount_out_left.is_zero(), "the pair has {has}");
            let amount_in = quote.amount_in.u128();
            if amount_in >> 118 > 0 {
                return false; // there can't be so many tokens
            }
            // one unit less does not buy it, or the quote is too high
            let Some(real) = m.try_swap_out(amount_in, swap_for_y) else {
                return false;
            };
            assert!(real.amount_in_left.is_zero());
            assert!(real.amount_out.u128() >= amount_out);

            let sent = amount_in + extra as u128;
            m.fund(
                &user,
                if swap_for_y { sent } else { 0 },
                if swap_for_y { 0 } else { sent },
            );
            let old = m.balances(&user);
            let msg = lb_router::ExecuteMsg::SwapTokensForExactTokens {
                amount_out: Uint128::new(amount_out),
                amount_in_max: Uint128::new(sent),
                path: path(m, swap_for_y),
                to: user.to_string(),
                deadline: Uint64::MAX,
            };
            if extra % 2 == 0 {
                m.w.exec_router(&user, &msg).unwrap();
            } else {
                let token_in = if swap_for_y { &tokens.0 } else { &tokens.1 };
                let router = m.w.router.clone();
                m.w.send(&user, &router, token_in, sent, to_binary(&msg).unwrap())
                    .unwrap();
            }
            let new = m.balances(&user);
            assert_eq!(pick(old, swap_for_y) - pick(new, swap_for_y), amount_in);
            let received = pick(new, !swap_for_y) - pick(old, !swap_for_y);
            assert_eq!(received, real.amount_out.u128());
        }
        Step::Lose { x, y } => {
            m.w.pay_pair(&addr("carol"), x, y);
        }
        Step::GiveShares {
            from,
            to,
            part,
            bins,
        } => {
            let from = m.owner(from);
            let to = if to == from {
                (to + 1) % USERS.len()
            } else {
                to
            };
            let (from, to) = (addr(USERS[from]), addr(USERS[to]));
            let (ids, amounts) = m.choose(&from, part, bins);
            if ids.is_empty() {
                return false;
            }
            let old: Vec<Uint256> = ids.iter().map(|id| m.shares(&to, *id)).collect();
            let msg = ExecuteMsg::BatchTransferFrom {
                from: from.to_string(),
                to: to.to_string(),
                ids: ids.clone(),
                amounts: amounts.clone(),
            };
            m.w.exec_pair(&from, &msg).unwrap();
            for ((id, amount), old) in ids.iter().zip(amounts).zip(old) {
                assert_eq!(m.shares(&to, *id), old + amount);
            }
        }
        Step::InAndOut { x, y, parts } => {
            let mallory = addr("mallory");
            if parts.is_empty() || (x, y) == (0, 0) {
                return false;
            }
            let configs = m.configs(&parts);
            let ids = m.ids(&parts);
            let old = m.balances(&mallory);
            m.w.pay_pair(&mallory, x, y);
            let msg = ExecuteMsg::Mint {
                to: mallory.to_string(),
                liquidity_configs: configs,
                refund_to: mallory.to_string(),
            };
            let Some(res) = accepted(m.w.exec_pair(&mallory, &msg), DEPOSIT) else {
                return false;
            };
            let minted = data::<MintResponse>(&res).liquidity_minted;
            let mut value = m.value(m.w.active_id(), (0, 0));
            for (id, amount) in ids.into_iter().zip(minted) {
                // a share may be worth nothing, and then she can't withdraw it
                let res =
                    m.w.burn(&mallory, &mallory, &mallory, vec![id], vec![amount]);
                if accepted(res, WITHDRAW).is_none() {
                    let to = addr(USERS[0]);
                    let msg = ExecuteMsg::BatchTransferFrom {
                        from: mallory.to_string(),
                        to: to.to_string(),
                        ids: vec![id],
                        amounts: vec![amount],
                    };
                    m.w.exec_pair(&mallory, &msg).unwrap();
                }
            }
            let new = m.balances(&mallory);
            let active_id = m.w.active_id();
            let paid = (x + before.unclaimed.0, y + before.unclaimed.1);
            value += m.value(active_id, (new.0 - old.0, new.1 - old.1));
            assert!(value <= m.value(active_id, paid), "Mallory made a profit");
        }
        Step::ThereAndBack { swap_for_y, amount } => {
            let mallory = addr("mallory");
            // no more than the pair can take
            let Some(quote) = m.try_swap_out(amount, swap_for_y) else {
                return false;
            };
            let amount = amount - quote.amount_in_left.u128();
            let quote = m.swap_out(amount, swap_for_y);
            if before.unclaimed != (0, 0) || quote.amount_out.is_zero() {
                return false;
            }
            let old = m.balances(&mallory);
            m.w.swap(&mallory, swap_for_y, amount).unwrap();
            let received = quote.amount_out.u128();
            let back = m.swap_out(received, !swap_for_y);
            if back.amount_out.is_zero() {
                return true;
            }
            // everything is still there, because she just paid it
            assert!(back.amount_in_left.is_zero());
            assert!(back.amount_out.u128() <= amount, "Mallory made a profit");
            m.w.swap(&mallory, !swap_for_y, received).unwrap();
            let new = m.balances(&mallory);
            let gained = pick(new, swap_for_y) - pick(old, swap_for_y);
            assert_eq!(gained, back.amount_out.u128());
        }
        Step::CollectFees => {
            let recipient = m.w.fee_recipient.clone();
            let old = m.balances(&recipient);
            let msg = ExecuteMsg::CollectProtocolFees {};
            m.w.exec_pair(&recipient, &msg).unwrap();
            let new = m.balances(&recipient);
            let expected = (
                before.fees.0.saturating_sub(1),
                before.fees.1.saturating_sub(1),
            );
            assert_eq!((new.0 - old.0, new.1 - old.1), expected);
        }
        Step::ForceDecay => {
            let msg = lb_factory::ExecuteMsg::ForceDecay {
                pair: LbPair {
                    token_x: token(&tokens.0),
                    token_y: token(&tokens.1),
                    bin_step: DEFAULT_BIN_STEP,
                    contract: m.w.pair.clone(),
                },
            };
            m.w.exec_factory(&addr("admin"), &msg).unwrap();
        }
        Step::SetFees {
            base_factor,
            filter_period,
            decay_period,
            reduction_factor,
            variable_fee_control,
            protocol_share,
            max_volatility_accumulator,
        } => {
            let msg = lb_factory::ExecuteMsg::SetFeeParametersOnPair {
                token_x: token(&tokens.0),
                token_y: token(&tokens.1),
                bin_step: DEFAULT_BIN_STEP,
                base_factor,
                filter_period,
                decay_period,
                reduction_factor,
                variable_fee_control,
                protocol_share,
                max_volatility_accumulator,
            };
            let res = m.w.exec_factory(&addr("admin"), &msg);
            return accepted(res, &["Max total fee exceeded", "Invalid static fee"]).is_some();
        }
        Step::GrowOracle(new_length) => {
            let msg = ExecuteMsg::IncreaseOracleLength { new_length };
            let res = m.w.exec_pair(&addr("carol"), &msg);
            return accepted(res, &["New length too small"]).is_some();
        }
        Step::Wait(seconds) => m.w.advance_time(seconds as u64),
    }
    true
}

/// The shares of a bin never lose value, whatever other people do.
fn assert_nobody_lost(m: &Market, before: &Snapshot, after: &Snapshot) {
    for (id, old) in &before.bins {
        if let Some(new) = after.bins.get(id) {
            let (old_value, new_value) = (m.value(*id, old.reserves), m.value(*id, new.reserves));
            assert!(
                new_value * u512(old.supply) >= old_value * u512(new.supply),
                "a share of bin {id} lost value: {old:?} -> {new:?}"
            );
        }
    }
}

fn play(active_id: u32, steps: &[Step], count: &mut BTreeMap<String, (u32, u32)>) {
    let mut m = Market::new(active_id);
    let mut before = m.look();
    for step in steps {
        let step = &scale(step, active_id);
        let done = run(&mut m, step, &before);
        let after = m.look();
        assert_nobody_lost(&m, &before, &after);

        let name = format!("{step:?}");
        let name = name.split([' ', '(', '{']).next().unwrap().to_string();
        let count = count.entry(name).or_default();
        count.0 += done as u32;
        count.1 += 1;

        // these must not touch tokens
        if matches!(
            step,
            Step::ForceDecay | Step::SetFees { .. } | Step::GrowOracle(_) | Step::Wait(_)
        ) {
            assert_eq!(before, after);
        }
        before = after;
    }

    // everybody can leave, and then the pair is empty
    for name in USERS {
        let user = addr(name);
        let (ids, amounts) = m.choose(&user, 255, u64::MAX);
        for (id, amount) in ids.into_iter().zip(amounts) {
            // dust that is worth less than one unit can stay until the last user leaves
            if let Err(err) = m.w.burn(&user, &user, &user, vec![id], vec![amount]) {
                let err = root(err);
                assert!(err.contains("Zero amounts out"), "{err}");
                let heir = addr(USERS[2]);
                let msg = ExecuteMsg::BatchTransferFrom {
                    from: name.to_string(),
                    to: heir.to_string(),
                    ids: vec![id],
                    amounts: vec![amount],
                };
                m.w.exec_pair(&user, &msg).unwrap();
            }
        }
    }
    let end = m.look();
    assert!(end.bins.is_empty(), "{:?}", end.bins);
    assert_eq!(end.unclaimed, before.unclaimed);
}

/// Plays random sequences and checks that at least one in `one_in` steps of each kind worked.
fn market(ids: impl Strategy<Value = u32>, steps: std::ops::Range<usize>, one_in: u32) {
    let mut config = ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    };
    // PROPTEST_CASES, or 256 in release and 32 in debug, which is much slower
    if cfg!(debug_assertions) && std::env::var("PROPTEST_CASES").is_err() {
        config.cases = 32;
    }
    let mut runner = TestRunner::new(config);
    let count = RefCell::new(BTreeMap::new());
    let sequences = (ids, prop::collection::vec(step(), steps));
    let result = runner.run(&sequences, |(id, steps)| {
        play(id, &steps, &mut count.borrow_mut());
        Ok(())
    });
    match result {
        Ok(()) => {}
        Err(TestError::Fail(reason, (id, steps))) => {
            panic!("{reason}\nactive id: {id}\nsteps: {steps:#?}")
        }
        Err(err) => panic!("{err}"),
    }
    for (name, (done, all)) in count.into_inner() {
        println!("{name}: {done} of {all}");
        assert!(
            done * one_in >= all || all < 1_000,
            "{name} worked only {done} of {all} times"
        );
    }
}

#[test]
fn at_price_one() {
    market(Just(ID_ONE), 1..25, 5);
}

/// One X is worth between 10^-17 and 10^17 Y.
#[test]
fn at_any_price() {
    market(ID_ONE - 40_000..ID_ONE + 40_000, 1..25, 5);
}

#[test]
fn at_the_lowest_and_highest_prices() {
    let far = 80_000..88_000u32;
    let ids =
        (far, any::<bool>()).prop_map(|(far, up)| if up { ID_ONE + far } else { ID_ONE - far });
    // one of the tokens is worth nothing here, so many swaps are too small
    market(ids, 1..15, 50);
}

#[test]
fn over_a_long_time() {
    market(Just(ID_ONE + 7_000), 60..90, 5);
}

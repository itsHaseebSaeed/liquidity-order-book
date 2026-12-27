//! The price history of a pair, compared with a list of everything that happened.

use crate::harness::*;
use cosmwasm_std::Uint128;
use liquidity_book::interfaces::lb_pair::*;
use rand::{rngs::StdRng, Rng, SeedableRng};

/// One sample, as the contract should have it.
#[derive(Clone, Copy, Debug)]
struct Sample {
    created: u64,
    updated: u64,
    id: u64,
    volatility: u64,
    crossed: u64,
}

/// All samples, including those that the contract has overwritten.
struct History(Vec<Sample>);

impl History {
    /// The first sample of a new oracle is empty.
    fn new() -> Self {
        Self(vec![Sample {
            created: 0,
            updated: 0,
            id: 0,
            volatility: 0,
            crossed: 0,
        }])
    }

    fn last(&self) -> Sample {
        *self.0.last().unwrap()
    }

    /// A swap at `now` that moved the pair from the bin `before` to the bin `after`.
    fn record(&mut self, now: u64, before: u32, after: u32, volatility: u32) {
        let last = self.last();
        if now == last.updated {
            return;
        }
        let seconds = now - last.updated;
        let mut next = Sample {
            created: last.created,
            updated: now,
            id: last.id + before as u64 * seconds,
            volatility: last.volatility + volatility as u64 * seconds,
            crossed: last.crossed + before.abs_diff(after) as u64 * seconds,
        };
        // a sample can be updated for two minutes
        if now - last.created > 120 {
            next.created = now;
            self.0.push(next);
        } else {
            *self.0.last_mut().unwrap() = next;
        }
    }

    /// Between two samples, the values lie on a straight line.
    fn at(&self, time: u64) -> (u64, u64, u64) {
        let i = self.0.partition_point(|sample| sample.updated < time);
        let next = self.0[i];
        if next.updated == time {
            return (next.id, next.volatility, next.crossed);
        }
        let prev = self.0[i - 1];
        let (part, whole) = (
            (time - prev.updated) as u128,
            (next.updated - prev.updated) as u128,
        );
        let between =
            |a: u64, b: u64| ((a as u128 * (whole - part) + b as u128 * part) / whole) as u64;
        (
            between(prev.id, next.id),
            between(prev.volatility, next.volatility),
            between(prev.crossed, next.crossed),
        )
    }
}

fn world() -> World {
    let mut w = World::new();
    let alice = addr("alice");
    w.deposit(
        &alice,
        &alice,
        1_000_000_000,
        1_000_000_000,
        spread(ID_ONE, 10),
    )
    .unwrap();
    w
}

fn now(w: &World) -> u64 {
    w.app.block_info().time.seconds()
}

fn parameters(w: &World) -> OracleParametersResponse {
    w.query_pair(&QueryMsg::GetOracleParameters {})
}

fn volatility(w: &World) -> u32 {
    w.query_pair::<VariableFeeParametersResponse>(&QueryMsg::GetVariableFeeParameters {})
        .volatility_accumulator
}

fn sample_at(w: &World, lookup_timestamp: u64) -> (u64, u64, u64) {
    let sample = w
        .query_pair::<OracleSampleAtResponse>(&QueryMsg::GetOracleSampleAt { lookup_timestamp })
        .sample;
    (
        sample.cumulative_id,
        sample.cumulative_volatility,
        sample.cumulative_bin_crossed,
    )
}

fn grow(w: &mut World, new_length: u16) {
    w.exec_pair(
        &addr("bob"),
        &ExecuteMsg::IncreaseOracleLength { new_length },
    )
    .unwrap();
}

/// Swaps, if the pair has enough liquidity, and writes it down.
fn swap(w: &mut World, history: &mut History, swap_for_y: bool, amount: u128) {
    let quote: SwapOutResponse = w.query_pair(&QueryMsg::GetSwapOut {
        amount_in: Uint128::new(amount),
        swap_for_y,
    });
    if !quote.amount_in_left.is_zero() || quote.amount_out.is_zero() {
        return;
    }
    let before = w.active_id();
    w.swap(&addr("bob"), swap_for_y, amount).unwrap();
    history.record(now(w), before, w.active_id(), volatility(w));
}

#[test]
fn an_oracle_without_space_has_no_history() {
    let mut w = world();
    let mut ignored = History::new();
    swap(&mut w, &mut ignored, true, 300_000_000);
    w.advance_time(200);
    assert_eq!(sample_at(&w, now(&w)), (0, 0, 0));
    assert_eq!(parameters(&w).size, 0);
}

/// The average price of a period is what a user of the oracle wants to know.
#[test]
fn the_oracle_gives_the_average_price() {
    let mut w = world();
    let mut history = History::new();
    grow(&mut w, 10);
    swap(&mut w, &mut history, true, 1_000);
    let start = now(&w);

    // 300 seconds at one price, then 100 seconds at another
    w.advance_time(300);
    swap(&mut w, &mut history, true, 450_000_000);
    let lower = w.active_id();
    assert!(lower < ID_ONE);
    w.advance_time(100);
    let end = now(&w);

    let ids = sample_at(&w, end).0 - sample_at(&w, start).0;
    assert_eq!(ids, ID_ONE as u64 * 300 + lower as u64 * 100);
    // nobody can ask about the future
    assert_eq!(sample_at(&w, end + 1), (0, 0, 0));
}

/// Random swaps at random times, in an oracle that sometimes grows.
#[test]
fn the_oracle_remembers_what_happened() {
    let (mut overwritten, mut inside, mut crossed) = (0, 0, 0);
    for seed in 0..24 {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut w = world();
        let mut history = History::new();
        let mut length = rng.gen_range(1..5);
        grow(&mut w, length);

        for _ in 0..30 {
            // often in the same second or in the life of one sample
            w.advance_time([0, 1, 7, 50, 119, 120, 121, 400, 5_000][rng.gen_range(0..9)]);
            if rng.gen_ratio(1, 8) {
                length += rng.gen_range(1..4);
                grow(&mut w, length);
            }
            let amount = rng.gen_range(1_000..400_000_000);
            swap(&mut w, &mut history, rng.gen(), amount);

            let oracle = parameters(&w);
            let last = history.last();
            assert_eq!(oracle.size, length);
            assert_eq!(oracle.last_updated, last.updated);
            if last.updated == 0 {
                continue; // no swap yet
            }

            // the contract still has the newest samples
            let kept = oracle.active_size as usize;
            assert!(kept <= length as usize && kept <= history.0.len());
            let first = history.0[history.0.len() - kept];
            assert_eq!(oracle.first_timestamp, first.updated, "seed {seed}");
            if first.updated > 0 {
                overwritten += 1;
                let msg = QueryMsg::GetOracleSampleAt {
                    lookup_timestamp: first.updated - 1,
                };
                let error = w.query_error(&w.pair, &msg);
                assert!(error.contains("too old"), "{error}");
            }

            // and answers for every moment since then
            let times = [first.updated, last.updated, now(&w)].into_iter();
            let samples = history.0[history.0.len() - kept..].iter();
            let near =
                samples.flat_map(|s| [s.updated.saturating_sub(1), s.updated, s.updated + 1]);
            let random = (0..10).map(|_| rng.gen_range(first.updated..=last.updated));
            let times: Vec<u64> = times
                .chain(near)
                .chain(random.collect::<Vec<_>>())
                .collect();
            for time in times {
                if time < first.updated || time > now(&w) {
                    continue;
                }
                if time <= last.updated {
                    assert_eq!(sample_at(&w, time), history.at(time), "seed {seed}, {time}");
                    inside += 1;
                } else {
                    let (id, _, bins) = sample_at(&w, time);
                    let seconds = time - last.updated;
                    assert_eq!(id, last.id + w.active_id() as u64 * seconds);
                    assert_eq!(bins, last.crossed);
                }
            }
        }
        crossed += history.last().crossed;
    }
    // the test did see the interesting cases
    assert!(overwritten > 100, "{overwritten}");
    assert!(inside > 5_000, "{inside}");
    assert!(crossed > 500, "{crossed}");
}

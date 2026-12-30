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
struct History {
    samples: Vec<Sample>,
    /// The oracle is a ring of places. It only gets longer when a new sample needs the space.
    length: u16,
    place: u16,
    used: u16,
}

impl History {
    /// The oracle starts with a sample of the moment when it is switched on.
    fn new(start: u64, length: u16) -> Self {
        Self {
            samples: vec![Sample {
                created: start,
                updated: start,
                id: 0,
                volatility: 0,
                crossed: 0,
            }],
            length,
            place: 1,
            used: 1,
        }
    }

    fn last(&self) -> Sample {
        *self.samples.last().unwrap()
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
            self.samples.push(next);
            self.place = self.place % self.length + 1;
            self.used = self.used.max(self.place);
        } else {
            *self.samples.last_mut().unwrap() = next;
        }
    }

    /// Between two samples, the values lie on a straight line.
    fn at(&self, time: u64) -> (u64, u64, u64) {
        let i = self.samples.partition_point(|sample| sample.updated < time);
        let next = self.samples[i];
        if next.updated == time {
            return (next.id, next.volatility, next.crossed);
        }
        let prev = self.samples[i - 1];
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
    let mut ignored = History::new(now(&w), 1);
    swap(&mut w, &mut ignored, true, 300_000_000);
    w.advance_time(200);
    assert_eq!(sample_at(&w, now(&w)), (0, 0, 0));
    assert_eq!(parameters(&w).size, 0);
}

/// If it answered for the time before, then somebody could move the price, switch the oracle on, and
/// the average price of the last day would be the price of that moment.
#[test]
fn the_history_starts_when_the_oracle_is_switched_on() {
    let mut w = world();
    let bob = addr("bob");
    w.advance_time(100_000);
    // there was a swap before
    w.swap(&bob, true, 850_000_000).unwrap();
    let active_id = w.active_id();
    assert!(active_id < ID_ONE);
    let swapped = now(&w);
    w.advance_time(1_000);
    grow(&mut w, 10);

    let start = now(&w);
    let too_old = |w: &World, lookup_timestamp| {
        let msg = QueryMsg::GetOracleSampleAt { lookup_timestamp };
        let error = w.query_error(&w.pair, &msg);
        assert!(error.contains("too old"), "{error}");
    };
    let check = |w: &World| {
        for time in [start - 1, swapped, swapped - 1, start - 50_000, 1, 0] {
            too_old(w, time);
        }
        assert_eq!(parameters(w).first_timestamp, start);
    };
    check(&w);
    assert_eq!(sample_at(&w, start), (0, 0, 0));

    // in the same second
    w.swap(&bob, true, 1_000).unwrap();
    check(&w);

    w.advance_time(500);
    assert_eq!(sample_at(&w, now(&w)).0, active_id as u64 * 500);
    w.swap(&bob, true, 1_000).unwrap();
    check(&w);
    assert_eq!(sample_at(&w, now(&w)).0, active_id as u64 * 500);
    assert_eq!(sample_at(&w, start + 100).0, active_id as u64 * 100);

    // more space does not start it again
    grow(&mut w, 20);
    check(&w);
}

/// The average price of a period is what a user of the oracle wants to know.
#[test]
fn the_oracle_gives_the_average_price() {
    let mut w = world();
    let mut history = History::new(now(&w), 10);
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

/// The volatility falls in two steps, even if nobody swaps.
#[test]
fn the_oracle_knows_the_volatility_since_the_last_swap() {
    let mut w = world();
    grow(&mut w, 10);
    w.advance_time(200);
    w.swap(&addr("bob"), true, 450_000_000).unwrap();
    let (swapped, before) = (now(&w), sample_at(&w, now(&w)).1);
    let high = volatility(&w) as u64;
    assert_eq!(high, (ID_ONE - w.active_id()) as u64 * 10_000);
    assert!(high >= 20_000, "{high}");

    w.advance_time(10_000);
    let (filter, decay) = (DEFAULT_FILTER_PERIOD as u64, DEFAULT_DECAY_PERIOD as u64);
    let reduced = high * DEFAULT_REDUCTION_FACTOR as u64 / 10_000;
    for (seconds, expected) in [
        (0, 0),
        (1, high),
        (filter - 1, high),
        (filter, reduced),
        (decay - 1, reduced),
        (decay, 0),
        (10_000, 0),
    ] {
        let sample = sample_at(&w, swapped + seconds).1;
        assert_eq!(sample - before, expected * seconds, "after {seconds}");
    }
}

/// Random swaps at random times, in an oracle that sometimes grows.
#[test]
fn the_oracle_remembers_what_happened() {
    let (mut overwritten, mut inside, mut crossed) = (0, 0, 0);
    for seed in 0..24 {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut w = world();
        let mut history = History::new(now(&w), rng.gen_range(1..5));
        grow(&mut w, history.length);

        for _ in 0..30 {
            // often in the same second or in the life of one sample
            w.advance_time([0, 1, 7, 50, 119, 120, 121, 400, 5_000][rng.gen_range(0..9)]);
            if rng.gen_ratio(1, 8) {
                history.length += rng.gen_range(1..4);
                grow(&mut w, history.length);
            }
            let amount = rng.gen_range(1_000..400_000_000);
            swap(&mut w, &mut history, rng.gen(), amount);

            let oracle = parameters(&w);
            let last = history.last();
            assert_eq!(oracle.size, history.length);
            assert_eq!(oracle.active_size, history.used, "seed {seed}");
            assert_eq!(oracle.last_updated, last.updated);

            // the contract still has the newest samples
            let kept = oracle.active_size as usize;
            let first = history.samples[history.samples.len() - kept];
            assert_eq!(oracle.first_timestamp, first.updated, "seed {seed}");
            overwritten += (kept < history.samples.len()) as u32;
            let msg = QueryMsg::GetOracleSampleAt {
                lookup_timestamp: first.updated - 1,
            };
            let error = w.query_error(&w.pair, &msg);
            assert!(error.contains("too old"), "{error}");

            // and answers for every moment since then
            let times = [first.updated, last.updated, now(&w)].into_iter();
            let samples = history.samples[history.samples.len() - kept..].iter();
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

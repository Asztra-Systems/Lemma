//! What requests cost, for keys that pay by the token. This is only as good as the date it was looked up.
//!
//! Amounts are whole trillionths of a dollar, so that a price for a million tokens is a whole number for each of them.

use crate::engine::{Served, Usage};
use crate::web::Counts;

/// One dollar.
pub const DOLLAR: i64 = 1_000_000_000_000;
/// The day on which every price here was compared with the official pages: 2026-12-26, in days since 1970.
pub const CHECKED: i64 = 20_813;
/// The same for people and for the record of each request.
pub const REVISION: &str = "2026-12-26";
/// Prices change. After this many days nobody can promise any more that a limit holds.
const TRUSTED: i64 = 180;
/// The least that a request may write. With less than this most of them would end in the middle of a thought.
pub const LEAST_OUTPUT: u64 = 4_096;

/// Prices for one token each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rates {
    /// Read and neither found in a cache nor put into one.
    pub input: i64,
    pub cached: i64,
    /// Put into a cache. This replaces the price for input.
    pub written: i64,
    /// Everything that the model writes, whether or not anybody gets to see it.
    pub output: i64,
}

impl Rates {
    /// From prices for a million tokens, in thousandths of a dollar as the official pages show them.
    pub const fn new(input: i64, cached: i64, written: i64, output: i64) -> Self {
        const PER_TOKEN: i64 = DOLLAR / 1_000 / 1_000_000;
        let (input, cached) = (input * PER_TOKEN, cached * PER_TOKEN);
        Self { input, cached, written: written * PER_TOKEN, output: output * PER_TOKEN }
    }

    /// The most that reading a token can cost.
    fn dearest(&self) -> i64 {
        self.input.max(self.written).max(self.cached)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tariff {
    pub usual: Rates,
    /// Requests that read more than this many tokens pay these prices for all of their tokens.
    pub long: Option<(u64, Rates)>,
    /// What a request costs that has to stay in one region, in percent of these prices. Whether it has to can depend on
    /// settings that nobody here sees.
    pub regional: i64,
    /// What it costs each time that the provider searches the web. What that brings is paid for like everything else that
    /// the model reads.
    pub search: i64,
}

/// What both providers ask for a search: ten dollars for a thousand of them.
pub const SEARCH: i64 = DOLLAR / 100;

impl Tariff {
    fn at(&self, input: u64, is_regional: bool) -> Rates {
        let rates = match self.long {
            Some((above, long)) if input > above => long,
            _ => self.usual,
        };
        let price = |usual: i64| if is_regional { (usual * self.regional + 99) / 100 } else { usual };
        let Rates { input, cached, written, output } = rates;
        Rates { input: price(input), cached: price(cached), written: price(written), output: price(output) }
    }

    /// The most that a request can cost if it reads and writes no more than this. Whatever a cache may save is not
    /// counted on, and what it may cost is. A provider that works on its own can read all of it so many times in a row, each
    /// time with everything that the model has written by then.
    pub fn worst(&self, input: u64, output: u64, reads: u64) -> Option<i64> {
        let input = read(input, output, reads)?;
        let rates = self.at(input, true);
        total(&[(input, rates.dearest()), (output, rates.output)])
    }

    /// What a request has cost. Missing if the numbers contradict each other or if it was served in a way that has
    /// another price, and never less than the numbers allow.
    pub fn cost(&self, usage: &Usage) -> Option<i64> {
        let rates = match usage.served {
            Served::Usual => self.at(usage.input, false),
            Served::Regional => self.at(usage.input, true),
            Served::Otherwise => return None,
        };
        let cached = usage.cached.unwrap_or(0);
        let rest = usage.input.checked_sub(cached)?;
        // Without a number, all of it may have gone into the cache.
        let (written, plain) = match usage.written {
            Some(written) => (written, rest.checked_sub(written)?),
            None if rates.written > rates.input => (rest, 0),
            None => (0, rest),
        };
        total(&[(plain, rates.input), (cached, rates.cached), (written, rates.written), (usage.output, rates.output)])
    }

    /// The same with what the provider has searched for it.
    pub fn with(&self, usage: &Usage, looked: &Counts) -> Option<i64> {
        self.cost(usage)?.checked_add(self.search.checked_mul(looked.priced().into())?)
    }

    /// How much a request like that may write if only so much is left. Missing if that is not worth it.
    pub fn output(&self, left: i64, input: u64, most: u64, reads: u64) -> Option<u64> {
        let (least, more) = (input.checked_mul(reads)?, reads.checked_sub(1)?);
        // If it writes up to so much, it can still not be dearer than at the prices for all that it can read then.
        let affordable = |most: u64| {
            let rates = self.at(read(input, most, reads)?, true);
            let again = rates.dearest().checked_mul(i64::try_from(more).ok()?)?;
            let rest = left.checked_sub(total(&[(least, rates.dearest())])?)?;
            let price = u64::try_from(rates.output.checked_add(again)?).ok()?;
            Some(u64::try_from(rest).ok()?.checked_div(price)?.min(most))
        };
        // Writing less can be what keeps it below the higher prices, and then it can be more in the end.
        let short = self.long.and_then(|(above, _)| above.checked_sub(least)?.checked_div(more));
        let output = affordable(most).max(short.and_then(|short| affordable(short.min(most))))?;
        Some(output).filter(|output| *output >= LEAST_OUTPUT.min(most))
    }
}

/// How much is read if that happens so many times, also of what has been written.
fn read(input: u64, output: u64, reads: u64) -> Option<u64> {
    input.checked_mul(reads)?.checked_add(output.checked_mul(reads.checked_sub(1)?)?)
}

fn total(parts: &[(u64, i64)]) -> Option<i64> {
    parts
        .iter()
        .try_fold(0_i64, |sum, (tokens, price)| sum.checked_add(i64::try_from(*tokens).ok()?.checked_mul(*price)?))
}

/// Whether the prices can still be trusted at this time, in milliseconds since 1970. A clock that is behind them says
/// nothing about that.
pub fn is_current(now: i64) -> bool {
    let day = now.div_euclid(24 * 60 * 60 * 1_000);
    (CHECKED - 1..=CHECKED + TRUSTED).contains(&day)
}

/// Reads an amount of dollars such as `2`, `0.50` or `$1.5`, down to a hundredth of a cent.
pub fn amount(text: &str) -> Option<i64> {
    let text = text.strip_prefix('$').unwrap_or(text);
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let is_number = |digits: &str| !digits.is_empty() && digits.bytes().all(|digit| digit.is_ascii_digit());
    if !is_number(whole) || !is_number(part) || part.len() > 4 {
        return None;
    }
    let part: i64 = format!("{part:0<4}").parse().ok()?;
    let amount = whole.parse::<i64>().ok()?.checked_mul(DOLLAR)?.checked_add(part * (DOLLAR / 10_000))?;
    Some(amount).filter(|amount| *amount > 0)
}

/// An amount for people. What was spent is rounded up, and what is left has to be rounded down.
pub fn dollars(amount: i64, up: bool) -> String {
    const STEP: i64 = DOLLAR / 10_000;
    let steps = if up { amount / STEP + i64::from(amount % STEP > 0) } else { amount / STEP };
    let (whole, part) = (steps / 10_000, steps % 10_000);
    if part % 100 == 0 { format!("${whole}.{:02}", part / 100) } else { format!("${whole}.{part:04}") }
}

/// The same for programs, rounded up.
pub fn bare(amount: i64) -> String {
    dollars(amount, true).split_off(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARIFF: Tariff = Tariff {
        usual: Rates::new(8_000, 400, 10_000, 40_000),
        long: Some((272_000, Rates::new(16_000, 800, 20_000, 60_000))),
        regional: 100,
        search: SEARCH,
    };

    fn used(input: u64, cached: Option<u64>, written: Option<u64>, output: u64) -> Usage {
        Usage { input, cached, written, output, ..Usage::default() }
    }

    #[test]
    fn a_price_for_a_million_tokens_is_exact_for_one() {
        assert_eq!(TARIFF.usual, Rates { input: 8_000_000, cached: 400_000, written: 10_000_000, output: 40_000_000 });
        assert_eq!(TARIFF.cost(&used(1_000, Some(0), Some(0), 0)), Some(DOLLAR / 1_000 * 8));
        assert_eq!(Rates::new(100, 10, 125, 500).cached, 10_000);
    }

    #[test]
    fn no_token_is_paid_for_twice() {
        let cost = |cached, written| TARIFF.cost(&used(100, cached, written, 10)).unwrap();
        let output = 10 * 40_000_000;
        assert_eq!(cost(Some(0), Some(0)), 100 * 8_000_000 + output);
        assert_eq!(cost(Some(60), Some(30)), 10 * 8_000_000 + 60 * 400_000 + 30 * 10_000_000 + output);
        assert_eq!(cost(Some(100), Some(0)), 100 * 400_000 + output);
        // What nobody knows is never taken for the cheaper case.
        assert_eq!(cost(None, Some(0)), cost(Some(0), Some(0)));
        assert_eq!(cost(Some(60), None), 60 * 400_000 + 40 * 10_000_000 + output);
        for (cached, written) in [(Some(101), None), (Some(101), Some(0)), (Some(60), Some(41)), (None, Some(101))] {
            assert_eq!(TARIFF.cost(&used(100, cached, written, 10)), None, "{cached:?} {written:?}");
        }
    }

    #[test]
    fn a_search_has_a_price_of_its_own() {
        let (usage, cost) = (used(1_000, Some(0), Some(0), 0), DOLLAR / 1_000 * 8);
        let with = |looked| TARIFF.with(&usage, &looked);
        assert_eq!(with(Counts::default()), Some(cost));
        assert_eq!(
            with(Counts { searches: 3, queries: 9, pages: 4, ..Counts::default() }),
            Some(cost + 3 * DOLLAR / 100)
        );
        assert_eq!(with(Counts { searches: 3, paid: Some(1), ..Counts::default() }), Some(cost + DOLLAR / 100));
        // Nobody knows what the rest has cost, so nobody knows what all of it has.
        assert_eq!(TARIFF.with(&used(1, Some(2), None, 0), &Counts { searches: 1, ..Counts::default() }), None);
    }

    #[test]
    fn a_long_request_pays_more_for_every_token() {
        let plain = |input, output| TARIFF.cost(&used(input, Some(0), Some(0), output)).unwrap();
        assert_eq!(plain(272_000, 1), 272_000 * 8_000_000 + 40_000_000);
        assert_eq!(plain(272_001, 1), 272_001 * 16_000_000 + 60_000_000);
        // Tokens from a cache count toward the threshold as well.
        let cached = TARIFF.cost(&used(272_001, Some(272_001), Some(0), 0)).unwrap();
        assert_eq!(cached, 272_001 * 800_000);
        assert_eq!(TARIFF.worst(272_000, 0, 1), Some(272_000 * 10_000_000));
        assert_eq!(TARIFF.worst(272_001, 0, 1), Some(272_001 * 20_000_000));
    }

    #[test]
    fn the_worst_case_is_never_less_than_what_a_request_turns_out_to_cost() {
        for input in [0, 1, 1_023, 271_999, 272_000, 272_001, 900_000] {
            for share in 0..=4 {
                for more in 0..=4 - share {
                    let usage = used(input, Some(input * share / 4), Some(input * more / 4), 777);
                    assert!(TARIFF.cost(&usage).unwrap() <= TARIFF.worst(input, 777, 1).unwrap(), "{usage:?}");
                }
            }
        }
    }

    #[test]
    fn what_a_region_costs_more_is_reserved_and_only_paid_where_it_applies() {
        let tariff = Tariff { regional: 110, ..TARIFF };
        let usage = used(1_000, Some(200), Some(300), 50);
        let served = |served| tariff.cost(&Usage { served, ..usage });
        let usual = TARIFF.cost(&usage).unwrap();
        assert_eq!((served(Served::Usual), served(Served::Regional)), (Some(usual), Some(usual / 10 * 11)));
        // At another speed it could cost anything.
        assert_eq!(served(Served::Otherwise), None);
        assert_eq!(tariff.worst(1_000, 50, 1).unwrap(), TARIFF.worst(1_000, 50, 1).unwrap() / 10 * 11);
        let output = tariff.output(DOLLAR, 1_000, 64_000, 1).unwrap();
        assert!(
            tariff.worst(1_000, output, 1).unwrap() <= DOLLAR && tariff.worst(1_000, output + 1, 1).unwrap() > DOLLAR
        );
    }

    #[test]
    fn numbers_that_do_not_fit_are_no_price() {
        assert_eq!(TARIFF.worst(u64::MAX, 0, 1), None);
        assert_eq!(TARIFF.worst(1 << 50, 1 << 50, 1), None);
        assert_eq!(TARIFF.cost(&used(u64::MAX, None, None, 0)), None);
    }

    #[test]
    fn a_request_may_write_as_much_as_the_rest_pays_for() {
        let input = 1_000;
        let left = |output: i64| input as i64 * 10_000_000 + output * 40_000_000;
        assert_eq!(TARIFF.output(left(50_000), input, 64_000, 1), Some(50_000));
        assert_eq!(TARIFF.output(left(90_000), input, 64_000, 1), Some(64_000));
        assert_eq!(TARIFF.output(left(4_096), input, 64_000, 1), Some(4_096));
        assert_eq!(TARIFF.output(left(4_096) - 1, input, 64_000, 1), None);
        assert_eq!(TARIFF.output(-1, 0, 64_000, 1), None);
        // Whatever comes out of this fits.
        for rest in [4_096, 5_001, 63_999] {
            let output = TARIFF.output(left(rest) + 39_999_999, input, 64_000, 1).unwrap();
            assert!(TARIFF.worst(input, output, 1).unwrap() <= left(rest) + 39_999_999);
        }
    }

    #[test]
    fn whatever_is_read_again_has_to_fit_as_well() {
        // The model writes a third of it, reads everything, writes another third and so on.
        for (reads, input, output) in [(1, 1_000, 30_000), (3, 1_000, 30_000), (3, 90_000, 6_000), (3, 0, 128_000)] {
            let part = output / reads;
            let read: u64 = (0..reads).map(|time| input + time * part).sum();
            let cost = TARIFF.cost(&used(read, Some(0), None, output)).unwrap();
            assert!(cost <= TARIFF.worst(input, output, reads).unwrap(), "{reads} {input} {output}");
        }
        for left in [DOLLAR / 2, DOLLAR, 2 * DOLLAR, 20 * DOLLAR] {
            let output = TARIFF.output(left, 1_000, 64_000, 3).unwrap();
            assert!(TARIFF.worst(1_000, output, 3).unwrap() <= left, "{left}");
            assert!(output < TARIFF.output(left, 1_000, 64_000, 1).unwrap() || output == 64_000, "{left}");
        }
        assert_eq!(TARIFF.output(DOLLAR / 10, 1_000, 64_000, 3), None);
        // Up to the most that it could write, this would be a long request. Up to what is affordable, it is not.
        assert_eq!(TARIFF.output(3 * DOLLAR, 48_100, 64_000, 3), Some(25_950));
        assert!(TARIFF.worst(48_100, 25_950, 3).unwrap() <= 3 * DOLLAR);
        assert!(TARIFF.worst(48_100, 25_951, 3).unwrap() > 3 * DOLLAR);
        assert_eq!(TARIFF.worst(u64::MAX, 1, 3), None);
        assert_eq!(TARIFF.output(DOLLAR, u64::MAX, 64_000, 3), None);
    }

    #[test]
    fn old_prices_promise_nothing() {
        let day = 24 * 60 * 60 * 1_000;
        assert!(is_current(CHECKED * day) && is_current((CHECKED + TRUSTED) * day));
        assert!(!is_current((CHECKED + TRUSTED + 1) * day) && !is_current((CHECKED - 2) * day) && !is_current(0));
    }

    #[test]
    fn amounts_are_read_and_written_without_rounding_the_wrong_way() {
        let amounts = [("2", 2 * DOLLAR), ("$0.50", DOLLAR / 2), ("0.0001", DOLLAR / 10_000), ("1.5", DOLLAR / 2 * 3)];
        for (text, expected) in amounts {
            assert_eq!(amount(text), Some(expected), "{text}");
        }
        for text in ["", "$", "0", "0.00", "-1", "+1", "1.", ".5", "1.00001", "1e3", "1,5", "99999999999", "2 "] {
            assert_eq!(amount(text), None, "{text}");
        }
        assert_eq!((dollars(2 * DOLLAR, true), dollars(DOLLAR / 1_000, true)), ("$2.00".into(), "$0.0010".into()));
        assert_eq!((dollars(1, true), dollars(1, false)), ("$0.0001".into(), "$0.00".into()));
    }
}

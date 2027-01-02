//! What everybody who works on one question may use together. Nobody can take what somebody else has taken, however close
//! together they ask.

use std::sync::{Arc, Mutex};

use crate::cancel::lock;

/// What one of them has used so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Share {
    pub requests: u32,
    /// With a request on its way at its worst.
    pub spent: i64,
    /// The part of that which is set aside for a request that has not left yet.
    pub aside: i64,
    /// Nobody knows what one of the requests has cost, and nothing is reserved for it either.
    pub is_uncounted: bool,
    /// A request has cost more than it could have.
    pub is_overrun: bool,
    /// The most that was ever reserved for one request.
    pub worst: i64,
    /// What the last request would have needed to be sent at all.
    pub least: i64,
    /// Works right now beside the one that leads.
    pub is_at_work: bool,
}

impl Share {
    fn add(self, other: &Self) -> Self {
        Self {
            requests: self.requests.saturating_add(other.requests),
            spent: self.spent.saturating_add(other.spent),
            aside: self.aside.saturating_add(other.aside),
            is_uncounted: self.is_uncounted || other.is_uncounted,
            is_overrun: self.is_overrun || other.is_overrun,
            worst: self.worst.max(other.worst),
            least: self.least.max(other.least),
            is_at_work: self.is_at_work || other.is_at_work,
        }
    }
}

/// So many requests stay for whoever has to answer in the end.
fn kept(most: u32) -> u32 {
    if most < 12 { 1 } else { 2 }
}

#[derive(Debug, Default)]
struct Purse(Mutex<Vec<Share>>);

/// The place of one run at a purse. The first one leads, and the others leave it enough for an answer.
#[derive(Debug, Default)]
pub struct Seat {
    purse: Arc<Purse>,
    at: usize,
}

impl Seat {
    /// A place for whoever leads. Nobody else has one yet.
    pub fn new() -> Self {
        let seat = Self::default();
        lock(&seat.purse.0).push(Share::default());
        seat
    }

    /// Another place at the same purse, for somebody who has used this already.
    pub fn beside(&self, share: Share) -> Self {
        let mut shares = lock(&self.purse.0);
        shares.push(Share { is_at_work: true, ..share });
        Self { purse: self.purse.clone(), at: shares.len() - 1 }
    }

    /// Whoever is done needs nothing more, but what they have used stays used.
    pub fn leave(&self) {
        lock(&self.purse.0)[self.at].is_at_work = false;
    }

    /// Whether anybody else has ever had a place here.
    pub fn is_shared(&self) -> bool {
        lock(&self.purse.0).len() > 1
    }

    /// Whether nothing is left for somebody who gets a place now. Without a limit there always is.
    pub fn is_empty(&self, limit: Option<u32>) -> bool {
        let used = self.total().requests;
        limit.is_some_and(|limit| used >= limit.saturating_sub(kept(limit)))
    }

    /// What everybody else has used.
    pub fn others_used(&self) -> Share {
        self.others(&lock(&self.purse.0))
    }

    fn others(&self, shares: &[Share]) -> Share {
        let others = shares.iter().enumerate().filter(|(at, _)| *at != self.at);
        others.fold(Share::default(), |sum, (_, share)| sum.add(share))
    }

    /// With how many requests this run alone would be at its end, if all of them together may have so many.
    fn most(&self, shares: &[Share], limit: Option<u32>) -> Option<u32> {
        let limit = limit?;
        let kept = if self.at == 0 { 0 } else { kept(limit) };
        Some(limit.saturating_sub(kept).saturating_sub(self.others(shares).requests))
    }

    /// Has somebody decide about one more request while nobody else can. They are told how many this run may have in all, if
    /// there is a limit to that, and say how many it has then.
    pub fn admit<T>(&self, limit: Option<u32>, decide: impl FnOnce(Option<u32>) -> (T, u32)) -> T {
        let mut shares = lock(&self.purse.0);
        let (decision, requests) = decide(self.most(&shares, limit));
        shares[self.at].requests = requests;
        decision
    }

    /// How many requests this run may have in all as things are now.
    pub fn limit(&self, limit: Option<u32>) -> Option<u32> {
        self.most(&lock(&self.purse.0), limit)
    }

    /// Reserves what a request can cost at most, out of what is left of this amount. It needs at least so much. Whoever says how
    /// much it can cost hears how much is left.
    ///
    /// One request of a dear model can fill the whole amount. So whoever leads takes no more than half of what is left while
    /// somebody else works. Whoever helps can use half of what the others have left it, in all and not each time, or more if
    /// that leaves enough for a request as dear as any so far. So there is always something for the answer.
    pub fn reserve<T>(&self, cap: i64, least: i64, quote: impl FnOnce(i64) -> Option<(T, i64)>) -> Option<(T, i64)> {
        let mut shares = lock(&self.purse.0);
        let others = self.others(&shares);
        let left = cap.saturating_sub(shares[self.at].spent.saturating_add(others.spent));
        let lead = shares[0];
        let kept = match self.at {
            0 if !others.is_at_work => 0,
            0 => (left / 2).min(left.saturating_sub(least)),
            _ => {
                let half = (cap.saturating_sub(others.spent) / 2).max(lead.least);
                // Whoever leads can have sent everything before there was an amount. Then nobody knows what it needs.
                if lead.requests > 0 && lead.worst == 0 { half } else { lead.worst.min(half) }
            }
        };
        let (what, worst) = quote(left.saturating_sub(kept.max(0)))?;
        let own = &mut shares[self.at];
        (own.spent, own.aside) = (own.spent.saturating_add(worst), worst);
        (own.worst, own.least) = (own.worst.max(worst), least);
        Some((what, worst))
    }

    /// Takes down what this run has used, as it says itself.
    pub fn book(&self, share: Share) {
        let mut shares = lock(&self.purse.0);
        let Share { worst, least, is_at_work, .. } = shares[self.at];
        shares[self.at] = Share { worst: worst.max(share.worst), least, is_at_work, ..share };
    }

    /// What all of them together have used.
    pub fn total(&self) -> Share {
        let shares = lock(&self.purse.0);
        shares.iter().fold(Share::default(), Share::add)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::thread;

    use super::*;

    fn take(seat: &Seat, limit: impl Into<Option<u32>>) -> bool {
        let own = lock(&seat.purse.0)[seat.at].requests;
        let has_more = |most: Option<u32>| most.is_none_or(|most| own < most);
        seat.admit(limit.into(), |most| if has_more(most) { (true, own + 1) } else { (false, own) })
    }

    /// Nothing has to stay for the answer, because there is always more.
    #[test]
    fn without_a_limit_nobody_goes_without() {
        let lead = Seat::new();
        let helper = lead.beside(Share::default());
        assert!((0..100).all(|_| take(&helper, None) && take(&lead, None)));
        assert_eq!((lead.limit(None), helper.limit(None), lead.is_empty(None)), (None, None, false));
        assert_eq!((lead.total().requests, lead.is_empty(Some(203)), lead.is_empty(Some(202))), (200, false, true));
        // Once there is a limit, what was used before counts.
        assert!(!take(&helper, 202) && take(&lead, 202) && take(&lead, 202) && !take(&lead, 202));
    }

    #[test]
    fn whoever_is_alone_has_everything() {
        let seat = Seat::new();
        assert_eq!((0..5).map(|_| take(&seat, 3)).collect::<Vec<_>>(), [true, true, true, false, false]);
        assert_eq!((seat.limit(Some(3)), seat.total().requests), (Some(3), 3));
        assert_eq!(seat.reserve(10, 0, |left| (left >= 7).then_some((left, 7))), Some((10, 7)));
        assert_eq!(seat.reserve(10, 0, |left| (left >= 7).then_some((left, 7))), None);
        seat.book(Share { requests: 3, spent: 2, ..Share::default() });
        assert_eq!(seat.reserve(10, 0, |left| Some((left, 7))), Some((8, 7)));
    }

    #[test]
    fn the_last_ones_are_for_whoever_answers() {
        for (limit, for_helper) in [(6, 5), (11, 10), (12, 10), (24, 22), (1, 0), (0, 0)] {
            let lead = Seat::new();
            let helper = lead.beside(Share::default());
            assert_eq!((0..30).filter(|_| take(&helper, limit)).count(), for_helper, "{limit}");
            assert_eq!((0..30).filter(|_| take(&lead, limit)).count() as u32, limit - for_helper as u32, "{limit}");
        }
        let lead = Seat::new();
        assert!(lead.reserve(100, 10, |_| Some(((), 30))).is_some());
        let helper = lead.beside(Share { spent: 10, ..Share::default() });
        // Of the 60 that are left, one more request of the lead can take 30.
        assert_eq!(helper.reserve(100, 10, |left| Some((left, 0))), Some((30, 0)));
        helper.leave();
        assert_eq!(lead.reserve(100, 10, |left| Some((left, 0))), Some((60, 0)));
        let later = lead.beside(Share { is_uncounted: true, requests: 2, ..Share::default() });
        assert!(lead.total().is_uncounted && later.total() == lead.total());
    }

    /// One request can be as dear as the limit of the question, and then somebody can help all the same.
    #[test]
    fn nobody_takes_everything_while_others_need_some() {
        let all = |seat: &Seat, least| seat.reserve(100, least, |left| (left >= least).then_some((left, left)));
        let lead = Seat::new();
        assert_eq!(all(&lead, 20), Some((100, 100)));
        lead.book(Share { spent: 4, ..Share::default() });
        let helper = lead.beside(Share::default());
        assert_eq!(all(&helper, 5), Some((48, 48)));
        // Both have a request on its way, and whoever leads has one left.
        assert_eq!(all(&lead, 20), Some((24, 24)));
        assert_eq!(all(&helper, 5), None);
        lead.book(Share { spent: 10, ..Share::default() });
        helper.book(Share { spent: 60, ..Share::default() });
        // That was more than its half, so these 30 are for the answer. It needs 20 to say anything at all.
        assert_eq!(all(&helper, 5), None);
        assert_eq!(all(&lead, 20), Some((20, 20)));
        lead.book(Share { spent: 12, ..Share::default() });
        helper.leave();
        assert_eq!(all(&lead, 30), None);
        assert_eq!(all(&lead, 10), Some((28, 28)));
    }

    /// However often somebody asks who uses all that they get, and however often the question is paused meanwhile.
    #[test]
    fn nobody_uses_up_the_answer_bit_by_bit() {
        for (worst, stays) in [(1_000, 490), (300, 300)] {
            for pauses in [false, true] {
                let mut lead = Seat::new();
                assert!(lead.reserve(1_000, 10, |_| Some(((), worst))).is_some());
                lead.book(Share { spent: 20, ..Share::default() });
                let (mut used, mut helper) = (0, lead.beside(Share::default()));
                while let Some((_, all)) = helper.reserve(1_000, 5, |left| (left >= 5).then_some(((), left.min(worst))))
                {
                    used += all;
                    helper.book(Share { spent: used, ..Share::default() });
                    if pauses {
                        // Nothing says any more what the last request of whoever leads has needed at least.
                        lead = Seat::new();
                        lead.book(Share { spent: 20, worst, ..Share::default() });
                        helper = lead.beside(Share { spent: used, ..Share::default() });
                    }
                }
                assert_eq!(980 - used, stays, "{worst} {pauses}");
            }
        }
    }

    /// The question had no amount so far, and after a pause whoever helps goes on with it first.
    #[test]
    fn an_amount_that_comes_later_leaves_something_for_the_answer() {
        let all = |seat: &Seat| seat.reserve(1_000, 5, |left| (left >= 5).then_some((left, left)));
        let lead = Seat::new();
        lead.book(Share { requests: 2, spent: 20, ..Share::default() });
        let helper = lead.beside(Share { requests: 1, spent: 10, ..Share::default() });
        assert_eq!(all(&helper), Some((480, 480)));
        assert_eq!(all(&helper), None);
        assert_eq!(all(&lead), Some((245, 245)));
    }

    /// Many times over, both want the last one at the same moment.
    #[test]
    fn two_never_both_get_the_last_one() {
        for _ in 0..500 {
            let lead = Seat::new();
            let (one, other) = (lead.beside(Share::default()), lead.beside(Share::default()));
            let gate = Barrier::new(2);
            let ask = |seat: &Seat| {
                gate.wait();
                (take(seat, 2), seat.reserve(10, 0, |left| (left >= 6).then_some(((), 6))).is_some())
            };
            let (first, second) = thread::scope(|scope| {
                let first = scope.spawn(|| ask(&one));
                let second = ask(&other);
                (first.join().unwrap(), second)
            });
            assert!((first.0 ^ second.0) && (first.1 ^ second.1), "{first:?} {second:?}");
            assert_eq!((lead.total().requests, lead.total().spent), (1, 6));
        }
    }

    /// Whoever decides about a request does so while nobody else can. The test above only finds that out if it is lucky.
    #[test]
    fn nobody_else_decides_meanwhile() {
        let lead = Seat::new();
        let helper = lead.beside(Share::default());
        let is_alone = || lead.purse.0.try_lock().is_err();
        assert!(helper.admit(Some(3), |most| (is_alone(), most.unwrap())));
        assert_eq!(helper.reserve(10, 0, |left| Some((is_alone(), left))), Some((true, 10)));
        assert_eq!((lead.total().requests, lead.total().spent), (2, 10));
    }
}

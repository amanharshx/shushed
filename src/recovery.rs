//! When to try again after something has gone wrong. Nothing in here looks at the clock: the time is passed in, so that a test
//! can go through a bad day in no time.

use std::time::{Duration, Instant};

/// A start has helped if the filter works for so long.
const TRIAL: Duration = Duration::from_secs(15);

/// The starts that failed one after another, and how long to wait before the next one.
#[derive(Default)]
pub struct Tries {
    failed: Option<Instant>,
    wait: Duration,
}

impl Tries {
    const FIRST: Duration = Duration::from_secs(1);
    const LONGEST: Duration = Duration::from_secs(60);

    /// Notes that a start has failed, or that what it started did not last.
    ///
    /// The next one is due after a second, and then after twice as long each time. While another filter `still_plays` there
    /// is one more before that, at once: macOS has refused a start once, for no reason we could find, and not the next time.
    pub fn failed(&mut self, now: Instant, still_plays: bool) {
        let first = self
            .failed
            .is_none_or(|before| now > before + self.wait + TRIAL);
        self.wait = match first {
            true if still_plays => Duration::ZERO,
            true => Self::FIRST,
            false => (2 * self.wait).clamp(Self::FIRST, Self::LONGEST),
        };
        self.failed = Some(now);
    }

    pub fn is_next_due(&self, now: Instant) -> bool {
        self.failed.is_none_or(|before| now >= before + self.wait)
    }

    pub fn just_failed(&self, now: Instant) -> bool {
        self.failed
            .is_some_and(|before| now < before + Duration::from_secs(2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    /// Lets every start fail as soon as it is due. Returns the seconds between them.
    fn waits(tries: &mut Tries, mut now: Instant, count: usize) -> Vec<u64> {
        let mut waits = Vec::new();
        for _ in 0..count {
            let failed = now;
            while !tries.is_next_due(now) {
                now += seconds(1);
            }
            waits.push((now - failed).as_secs());
            // A start takes a moment, too.
            now += Duration::from_millis(700);
            tries.failed(now, false);
        }
        waits
    }

    #[test]
    fn a_start_that_fails_is_tried_again_after_twice_as_long_each_time_up_to_a_minute() {
        let (mut tries, start) = (Tries::default(), Instant::now());
        assert!(tries.is_next_due(start), "nothing has failed yet");
        tries.failed(start, false);
        assert_eq!(
            waits(&mut tries, start, 9),
            [1, 2, 4, 8, 16, 32, 60, 60, 60]
        );
    }

    #[test]
    fn while_another_filter_plays_the_second_start_comes_at_once_and_only_that_one() {
        let (mut tries, start) = (Tries::default(), Instant::now());
        tries.failed(start, true);
        assert!(tries.is_next_due(start));
        for wait in [1, 2, 4] {
            tries.failed(start, true);
            assert!(!tries.is_next_due(start + seconds(wait) - Duration::from_millis(1)));
            assert!(tries.is_next_due(start + seconds(wait)));
        }
    }

    #[test]
    fn the_waits_start_again_only_after_a_filter_that_has_lasted() {
        let (mut tries, start) = (Tries::default(), Instant::now());
        tries.failed(start, false);
        waits(&mut tries, start, 5);
        // The next start works, but what it has started stops after five seconds.
        let before = tries.failed.unwrap();
        let soon = before + tries.wait + seconds(5);
        tries.failed(soon, false);
        assert_eq!(tries.wait, seconds(60), "it flaps on and off every second");
        let later = soon + tries.wait + seconds(3600);
        tries.failed(later, false);
        assert_eq!(tries.wait, seconds(1), "that was a new beginning");
    }
}

//! When to try again after something has gone wrong. Nothing in here looks at the clock: the time is passed in, so that a test
//! can go through a bad day in no time.

use std::time::{Duration, Instant};

use crate::engine::Mode;

/// A filter that has worked for so long has helped. If one stops sooner, the next one would, too.
const TRIAL: Duration = Duration::from_secs(15);

/// All of it starts afresh with Off and On.
#[derive(Default)]
pub struct Recovery {
    pub tries: Tries,
    pub rescue: Rescue,
    pub ladder: Ladder,
}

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

/// The filters that were started because the one before had stopped working.
#[derive(Default)]
pub struct Rescue {
    last: Option<Instant>,
    /// The speaker model does not last, so every voice plays until the user chooses again.
    every_voice: bool,
}

impl Rescue {
    /// Whether to start another one. Not if the last one did not help.
    pub fn may_help(&mut self, now: Instant) -> bool {
        let may = self.last.is_none_or(|last| now > last + TRIAL);
        if may {
            self.last = Some(now);
        }
        may
    }

    /// The speaker model has stopped. If a new one does not last either, it has to go without.
    pub fn speaker_stopped(&mut self, now: Instant) {
        self.every_voice = !self.may_help(now);
    }

    /// What to play for somebody who has chosen `mode`.
    pub fn mode(&self, mode: Mode) -> Mode {
        if self.every_voice {
            Mode::EveryVoice
        } else {
            mode
        }
    }
}

/// When to find out whether a filter that hears nothing has gone deaf. A paused video looks just the same, so it is asked less and
/// less often, until there is a sound again.
#[derive(Default)]
pub struct Doubt {
    last: Option<Instant>,
    wait: Duration,
    cycles: u64,
}

impl Doubt {
    const FIRST: Duration = Duration::from_secs(1);
    const LONGEST: Duration = Duration::from_secs(60);

    /// `hears` is whether there was a sound within the last second, and `cycles` how many callbacks there have been. Without new ones
    /// no app plays, and there is nothing to doubt.
    pub fn is_due(&mut self, hears: bool, cycles: u64, now: Instant) -> bool {
        if hears || cycles == self.cycles {
            *self = Self {
                cycles,
                ..Self::default()
            };
            return false;
        }
        self.cycles = cycles;
        let last = *self.last.get_or_insert(now);
        let due = now >= last + self.wait.max(Self::FIRST);
        if due {
            self.last = Some(now);
            self.wait = (2 * self.wait).clamp(2 * Self::FIRST, Self::LONGEST);
        }
        due
    }
}

/// How far down `network::PACES` this Mac had to go, because the voice network was too slow.
///
/// It may only have been busy. So the first step gets another try after ten minutes, and then after twice as long each time
/// that it does not last for as long as that.
#[derive(Default)]
pub struct Ladder {
    /// The place in the list. Behind its end there is no voice network, and Apple's filter plays alone.
    pub step: usize,
    /// Where it begins.
    first: usize,
    /// How far down this Mac had to go, until it is time to go back.
    fallen: usize,
    wait: Duration,
    /// When it goes back to the first step, or has gone back the last time.
    back: Option<Instant>,
}

impl Ladder {
    const FIRST: Duration = Duration::from_mins(10);
    const LONGEST: Duration = Duration::from_hours(6);

    /// Begins at another step from now on. If this Mac had to go further down, it stays there until it is time.
    pub fn begin_at(&mut self, first: usize) {
        self.step = first.max(self.fallen);
        self.first = first;
    }

    /// This step is too fast for the Mac.
    pub fn down(&mut self, now: Instant) {
        if self.step == self.first {
            let lasted = self.back.is_none_or(|back| now > back + self.wait);
            let before = if lasted { Duration::ZERO } else { self.wait };
            self.wait = (2 * before).clamp(Self::FIRST, Self::LONGEST);
        }
        self.step += 1;
        self.fallen = self.step;
        self.back = Some(now + self.wait);
    }

    /// Goes back to the first step when it is time.
    pub fn look_up(&mut self, now: Instant) {
        if self.back.is_some_and(|back| now >= back) {
            self.step = self.first;
            self.fallen = 0;
        }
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

    #[test]
    fn a_filter_that_stops_is_replaced_unless_the_last_one_has_just_been() {
        let (mut rescue, start) = (Rescue::default(), Instant::now());
        assert!(rescue.may_help(start));
        assert!(!rescue.may_help(start + seconds(3)));
        assert!(!rescue.may_help(start + seconds(15)));
        assert!(rescue.may_help(start + seconds(16)));
        assert!(!rescue.may_help(start + seconds(20)));
    }

    #[test]
    fn main_speaker_falls_back_to_every_voice_when_a_new_speaker_model_stops_too() {
        let (mut rescue, start) = (Rescue::default(), Instant::now());
        rescue.speaker_stopped(start);
        assert_eq!(rescue.mode(Mode::MainSpeaker), Mode::MainSpeaker);
        rescue.speaker_stopped(start + seconds(16));
        assert_eq!(
            rescue.mode(Mode::MainSpeaker),
            Mode::MainSpeaker,
            "the last one has worked for a while"
        );
        rescue.speaker_stopped(start + seconds(20));
        assert_eq!(rescue.mode(Mode::MainSpeaker), Mode::EveryVoice);
        assert_eq!(rescue.mode(Mode::EveryVoice), Mode::EveryVoice);
    }

    #[test]
    fn a_filter_that_hears_nothing_is_checked_less_and_less_often_until_it_hears_again() {
        let (mut doubt, start) = (Doubt::default(), Instant::now());
        let checks = |doubt: &mut Doubt| -> Vec<u64> {
            let mut due =
                |second: &u64| doubt.is_due(false, 400 * second + 400, start + seconds(*second));
            (0..200).filter(|second| due(second)).collect()
        };
        let expected = [1, 3, 7, 15, 31, 63, 123, 183];
        assert_eq!(checks(&mut doubt), expected);
        assert!(!doubt.is_due(true, 1, start), "there is a sound");
        assert_eq!(checks(&mut doubt), expected);
        // After a minute in which nothing played.
        let last = 400 * 199 + 400;
        assert!((0..60).all(|second| !doubt.is_due(false, last, start + seconds(second))));
        assert_eq!(checks(&mut doubt), expected);
    }

    #[test]
    fn on_battery_it_begins_further_down_and_at_the_top_again_when_plugged_in() {
        let (mut ladder, now) = (Ladder::default(), Instant::now());
        ladder.begin_at(2);
        assert_eq!(ladder.step, 2);
        ladder.begin_at(0);
        assert_eq!(ladder.step, 0);
        // The best one is too fast for this Mac. To unplug it and to plug it in does not change that.
        ladder.down(now);
        ladder.begin_at(2);
        assert_eq!(ladder.step, 2);
        ladder.begin_at(0);
        assert_eq!(ladder.step, 1);
        ladder.begin_at(2);
        // That is too fast, too. Plugged in, it has to wait for the next try, and after two in a row twice as long.
        ladder.down(now);
        ladder.begin_at(0);
        ladder.look_up(now + Duration::from_mins(19));
        assert_eq!(ladder.step, 3);
        ladder.look_up(now + Duration::from_mins(20));
        assert_eq!(ladder.step, 0);
    }

    #[test]
    fn a_mac_that_was_too_slow_gets_the_best_setting_back_later_and_later() {
        let (mut ladder, mut now) = (Ladder::default(), Instant::now());
        for minutes in [10, 20, 40, 80, 160, 320, 360, 360] {
            // It goes all the way down, a step every ten seconds.
            for step in 1..4 {
                now += seconds(10);
                ladder.down(now);
                assert_eq!(ladder.step, step);
            }
            let back = now + Duration::from_mins(minutes);
            ladder.look_up(back - seconds(1));
            assert_eq!(ladder.step, 3, "before {minutes} minutes are over");
            ladder.look_up(back);
            assert_eq!(ladder.step, 0, "after {minutes} minutes");
            now = back;
        }
        // Then it works for a day, until the Mac is busy again.
        now += Duration::from_hours(24);
        ladder.look_up(now);
        assert_eq!(ladder.step, 0, "there is nothing better to go back to");
        ladder.down(now);
        ladder.look_up(now + Duration::from_mins(10));
        assert_eq!(ladder.step, 0, "a bad day is over some time");
    }
}

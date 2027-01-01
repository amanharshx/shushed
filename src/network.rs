//! Plays what DPDFNet makes of the sound, and what Apple's filter makes of it where that is better.
//!
//! DPDFNet leaves far less music behind. But where nothing but voices play, it takes laughter or a second voice for noise.
//! Apple's filter lets such sound through as it is, and that is how this file recognises it. Apple's filter also helps out
//! when an answer of the network is late.

use std::collections::VecDeque;
use std::mem;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::dpdf::{self, Answer, FRAME, HOP, RATE};
use crate::engine::Shared;
use crate::realtime::{Deadline, run_like_audio};

/// Time for each answer, in samples: 5 ms. An M4 usually takes 1.6 ms, and up to 3.7. And 7.5 ms, for a slower Mac.
pub const TIMES: [usize; 2] = [RATE / 200, 3 * RATE / 400];
/// The voice that Apple's filter lets through comes one sample earlier than the filter says.
const EARLY: usize = 1;
/// So many answers later Apple's filter stops playing. That is 0.1 s.
const STAYS: usize = 10;
/// After so many answers of quiet, which is a second, Apple's filter plays the first 0.3 s of sound. It is quicker to notice
/// that somebody talks.
const QUIET: usize = 100;
const LEADS: usize = 30;
/// After so many late answers in a row Apple's filter takes over.
const GIVES_UP: usize = 3;

/// The audio thread's end of DPDFNet. The network has its own thread, because it allocates memory and can take longer than
/// one callback.
pub struct NetworkThread {
    to_network: Producer<f32>,
    from_network: Consumer<f32>,
    /// Samples the network's thread has not been woken for.
    collected: usize,
    /// How many samples the voice trails the original.
    pub delay: usize,
    /// The original and what Apple's filter made of it, lined up with each other. In both, sample `HOP` plays now.
    original: VecDeque<f32>,
    apple: VecDeque<f32>,
    /// How many of these samples are compared with the network's.
    compared: usize,
    /// The newest answer of the network that is over.
    answer: Answer,
    /// What plays until the next one: this, and this share of Apple's voice.
    own: [f32; HOP],
    share: [f32; HOP],
    /// How a frame fades in.
    rise: [f32; HOP],
    /// Samples until the next answer is due.
    due: usize,
    /// Answers that missed their turn and are too late when they come, and how many in a row, up to now.
    missed: usize,
    late: usize,
    /// How loud the network's voice was lately, compared with Apple's.
    level: f32,
    /// Answers for which Apple's filter still plays, and how much of it is heard just now.
    apple_plays: usize,
    mix: f32,
    /// Answers in a row, up to now, for sound below -60 dB.
    quiet: usize,
    /// A file can wait for every answer.
    pub patient: bool,
    worker: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl NetworkThread {
    /// `network` turns 10 ms of sound into an answer that is `dpdf::DELAY` samples older. It may fail once, and is not asked
    /// again. `block` is the callback size, and `apple` how many samples late Apple's filter is.
    pub fn start(
        mut network: impl FnMut(&[f32; HOP], &mut Answer) -> bool + Send + 'static,
        time: usize,
        block: usize,
        apple: usize,
        shared: Arc<Shared>,
    ) -> std::io::Result<Self> {
        // The callback makes all its samples at one moment, so the network's time comes in whole callbacks. And depending on
        // `block`, the last sample of 10 ms comes with up to so many samples of the next.
        let waits = HOP - common_divisor(HOP, block) + time.div_ceil(block) * block;
        let apple = apple - EARLY;
        let delay = (dpdf::DELAY + waits).max(apple);
        let ahead = delay - apple;
        let (to_network, mut sound) = RingBuffer::<f32>::new(4 * RATE);
        let (mut answers, from_network) = RingBuffer::<f32>::new(4 * RATE / HOP * FRAME);
        let state = shared.clone();
        let worker = thread::Builder::new()
            .name("voice network".into())
            .spawn(move || {
                // It should be done a bit before its time is over.
                let (often, limit) = (HOP as f64 / RATE as f64, 0.8 * time as f64 / RATE as f64);
                run_like_audio(often, 0.003, limit);
                let deadline = Deadline::new(limit);
                let (mut heard, mut answer) = ([0.0; HOP], [0.0; FRAME]);
                while !state.stop.load(Relaxed) {
                    if sound.pop_entire_slice(&mut heard).is_err() {
                        thread::park(); // until there are 10 ms
                        continue;
                    }
                    let started = Instant::now();
                    let mut work = || network(&heard, &mut answer);
                    let fine = match &deadline {
                        Some(deadline) => deadline.meet(work),
                        None => work(),
                    };
                    let took = started.elapsed().as_micros() as u64;
                    state.answers.fetch_add(1, Relaxed);
                    state.answering.fetch_add(took, Relaxed);
                    state.longest_answer.fetch_max(took, Relaxed);
                    // Without answers Apple's filter goes on alone.
                    if !fine || answers.push_entire_slice(&answer).is_err() {
                        break;
                    }
                }
            })?;
        let window = dpdf::window();
        let silence = |samples| {
            // With room for one more, so that it never has to grow on the audio thread.
            let mut line = VecDeque::with_capacity(samples + 1);
            line.resize(samples, 0.0);
            line
        };
        Ok(Self {
            to_network,
            from_network,
            collected: 0,
            delay,
            original: silence(HOP + delay),
            apple: silence(HOP + ahead),
            compared: HOP + ahead.min(HOP),
            answer: [0.0; FRAME],
            own: [0.0; HOP],
            share: [0.0; HOP],
            rise: std::array::from_fn(|at| window[at] * window[at]),
            due: delay - dpdf::DELAY,
            missed: 0,
            late: 0,
            level: 0.0,
            apple_plays: 0,
            mix: 0.0,
            quiet: QUIET,
            patient: false,
            worker: Some(worker),
            shared,
        })
    }

    /// Replaces `voice`, which is what Apple's filter has just given out, with the best voice there is for `original`, which
    /// has just come in.
    pub fn process(&mut self, original: &[f32], voice: &mut [f32]) {
        if self.to_network.push_entire_slice(original).is_err() {
            // It has been stuck for seconds, and what it answers from now on belongs somewhere else.
            self.missed = usize::MAX;
        }
        self.collected += original.len();
        if self.collected >= HOP {
            self.collected %= HOP;
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
        for (original, sample) in original.iter().zip(voice) {
            self.original.push_back(*original);
            self.apple.push_back(*sample);
            if self.due == 0 {
                self.next_answer();
                self.due = HOP;
            }
            let at = HOP - self.due.min(HOP);
            let apple = self.apple[HOP];
            let network = self.own[at] + self.share[at] * apple;
            let wanted = f32::from(self.apple_plays > 0);
            // A change takes 10 ms.
            self.mix += (wanted - self.mix).clamp(-1.0 / HOP as f32, 1.0 / HOP as f32);
            *sample = network + self.mix * (apple - network);
            self.due -= 1;
            self.original.pop_front();
            self.apple.pop_front();
        }
    }

    /// Decides what plays for the next 10 ms.
    fn next_answer(&mut self) {
        while self.patient && self.from_network.slots() < FRAME && !self.from_network.is_abandoned()
        {
            thread::sleep(Duration::from_micros(100));
        }
        // These missed their turn. The last of them is what came right before the next one, and that gets compared.
        while self.missed > 0 && self.from_network.pop_entire_slice(&mut self.answer).is_ok() {
            self.missed -= 1;
        }
        let mut answer = [0.0; FRAME];
        if self.missed > 0 || self.from_network.pop_entire_slice(&mut answer).is_err() {
            self.missed = self.missed.saturating_add(1);
            self.late += 1;
            self.shared.late_answers.fetch_add(1, Relaxed);
            // The last answer ends, and Apple's voice fades in as loud as the network's was. So nothing is heard of it where
            // the network had found no voice.
            for at in 0..HOP {
                let first = self.late == 1;
                self.own[at] = if first { self.answer[HOP + at] } else { 0.0 };
                self.share[at] = self.level * if first { self.rise[at] } else { 1.0 };
            }
            if self.late >= GIVES_UP {
                self.apple_plays = STAYS;
            }
            return;
        }
        self.compare(&answer);
        let comes_back = self.late > 0;
        for (at, voice) in answer[..HOP].iter().enumerate() {
            let rise = if comes_back { self.rise[at] } else { 1.0 };
            self.own[at] = voice * rise;
            self.share[at] = self.level * (1.0 - rise);
        }
        self.late = 0;
        self.answer = answer;
    }

    /// Chooses between the two by how loud they are in the 10 ms before and as far ahead as Apple's voice is known.
    fn compare(&mut self, answer: &Answer) {
        let power = |sound: &VecDeque<f32>| -> f32 {
            sound
                .range(..self.compared)
                .map(|sample| sample * sample)
                .sum()
        };
        let (original, apple) = (power(&self.original), power(&self.apple));
        let network = self.answer[..HOP]
            .iter()
            .chain(&answer[..self.compared - HOP]);
        let network: f32 = network.map(|sample| sample * sample).sum();
        self.level = (network / apple.max(1e-9)).sqrt().min(1.0);
        let begins = if original < 1e-6 * self.compared as f32 {
            self.quiet += 1;
            false
        } else {
            mem::take(&mut self.quiet) >= QUIET
        };
        // Apple's filter lets the sound through as it is, and the network takes most of it out. Below -80 dB it does not matter.
        let only_voices = apple > original / 2.0 && apple > 1e-8 * self.compared as f32;
        self.apple_plays = if only_voices && network < apple / 4.0 {
            STAYS
        } else if network > apple {
            // Now it is the other way round.
            0
        } else if begins {
            LEADS
        } else {
            self.apple_plays.saturating_sub(1)
        };
    }
}

impl Drop for NetworkThread {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn common_divisor(a: usize, b: usize) -> usize {
    if b == 0 { a } else { common_divisor(b, a % b) }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    use super::*;
    use crate::testing::{chord, reading};

    /// `Isolator::delay` at 48 kHz.
    const APPLE: usize = 1745;
    const BLOCK: usize = 128;
    const TIME: usize = TIMES[0];

    /// Lets everything through at `level`, as late as DPDFNet.
    fn echo(level: f32) -> impl FnMut(&[f32; HOP], &mut Answer) -> bool + Send {
        let mut line = VecDeque::from(vec![[0.0; HOP]; 4]);
        let window = dpdf::window();
        move |sound, answer| {
            line.push_back(*sound);
            line.pop_front();
            for at in 0..HOP {
                let fall = window[HOP + at] * window[HOP + at];
                answer[at] = line[0][at] * level;
                answer[HOP + at] = line[1][at] * level * fall;
            }
            true
        }
    }

    fn later(sound: &[f32], samples: usize) -> Vec<f32> {
        let silence = std::iter::repeat_n(0.0, samples);
        silence
            .chain(sound.iter().copied())
            .take(sound.len())
            .collect()
    }

    /// What is heard when Apple's filter makes `voice` of `sound`.
    fn play(thread: &mut NetworkThread, sound: &[f32], voice: &[f32], block: usize) -> Vec<f32> {
        let mut heard = later(voice, APPLE - EARLY);
        for (sound, heard) in sound.chunks(block).zip(heard.chunks_mut(block)) {
            thread.process(sound, heard);
        }
        heard
    }

    fn furthest(heard: &[f32], wanted: &[f32]) -> f32 {
        let apart = heard.iter().zip(wanted).map(|(h, w)| (h - w).abs());
        apart.fold(0.0, f32::max)
    }

    #[test]
    fn answers_play_where_they_belong_whatever_the_callback_size() {
        let sound = chord(RATE);
        for block in [15, 96, 120, 128, 256, 480, 512, 1024, 4096] {
            let shared = Arc::new(Shared::default());
            let mut thread =
                NetworkThread::start(echo(1.0), TIME, block, APPLE, shared.clone()).unwrap();
            thread.patient = true;
            let heard = play(&mut thread, &sound, &vec![0.0; RATE], block);
            let apart = furthest(&heard, &later(&sound, thread.delay));
            assert!(apart < 1e-6, "off by {apart} with callbacks of {block}");
            assert_eq!(shared.late_answers.load(Relaxed), 0);
        }
    }

    /// Lets a network answer only when it is told to.
    fn on_command(
        mut network: impl FnMut(&[f32; HOP], &mut Answer) -> bool + Send,
    ) -> (
        impl FnMut(&[f32; HOP], &mut Answer) -> bool + Send,
        Arc<AtomicUsize>,
    ) {
        let (allowed, mut done) = (Arc::new(AtomicUsize::new(0)), 0);
        let told = allowed.clone();
        let network = move |sound: &_, answer: &mut _| {
            while told.load(SeqCst) <= done {
                thread::yield_now();
            }
            done += 1;
            network(sound, answer)
        };
        (network, allowed)
    }

    /// Plays `sound` with Apple's filter letting all of it through. Before callback number n starts, as many answers have
    /// come as `come(n)` says.
    fn play_with(
        network: impl FnMut(&[f32; HOP], &mut Answer) -> bool + Send + 'static,
        sound: &[f32],
        block: usize,
        come: impl Fn(usize) -> usize,
    ) -> (Vec<f32>, usize, u64) {
        let shared = Arc::new(Shared::default());
        let (network, allowed) = on_command(network);
        let mut thread = NetworkThread::start(network, TIME, block, APPLE, shared.clone()).unwrap();
        thread.quiet = 0; // in the middle of a sound
        let mut heard = later(sound, APPLE - EARLY);
        let mut taken = 0;
        for (n, (sound, heard)) in sound.chunks(block).zip(heard.chunks_mut(block)).enumerate() {
            let wanted = come(n);
            allowed.fetch_max(wanted, SeqCst);
            while taken + thread.from_network.slots() / FRAME < wanted {
                thread::yield_now();
            }
            let before = thread.from_network.slots();
            thread.process(sound, heard);
            taken += (before - thread.from_network.slots()) / FRAME;
        }
        allowed.store(usize::MAX, SeqCst);
        (heard, thread.delay, shared.late_answers.load(Relaxed))
    }

    #[test]
    fn an_answer_that_takes_all_its_time_is_not_late() {
        let sound = chord(RATE);
        for block in [96, 120, 128, 256, 512, 1024] {
            let time = TIME.div_ceil(block);
            // The answers to everything that had come in by the end of an earlier callback.
            let after = |callbacks| move |n: usize| (n + 1).saturating_sub(callbacks) * block / HOP;
            let (_, _, late) = play_with(echo(1.0), &sound, block, after(time));
            assert_eq!(late, 0, "with callbacks of {block}");
            let (_, _, late) = play_with(echo(1.0), &sound, block, after(time + 1));
            assert!(late > 0, "with callbacks of {block} there is time to spare");
        }
    }

    #[test]
    fn late_answers_are_covered_by_apples_voice_at_the_same_level_and_then_thrown_away() {
        let sound = reading("Daniel", 2, 0.1);
        for missing in [1, 2, 5, 40] {
            for level in [1.0, 0.6] {
                let on_time = |n: usize| (n + 1).saturating_sub(2) * BLOCK / HOP;
                // After 100 answers none comes for a while, and then all at once.
                let come = |n| {
                    if (101..=100 + missing).contains(&on_time(n)) {
                        100
                    } else {
                        on_time(n)
                    }
                };
                let (heard, delay, late) = play_with(echo(level), &sound, BLOCK, come);
                assert!(
                    (missing..missing + 2).contains(&(late as usize)),
                    "{late} of {missing} late"
                );
                let wanted: Vec<f32> = later(&sound, delay).iter().map(|s| s * level).collect();
                // When many are missing, Apple's filter plays as loud as it is, and a bit longer.
                let longest = if missing < GIVES_UP {
                    0
                } else {
                    (missing + STAYS + 2) * HOP
                };
                let from = delay - dpdf::DELAY + 100 * HOP;
                let apart = furthest(&heard[..from], &wanted[..from]).max(furthest(
                    &heard[from + longest..],
                    &wanted[from + longest..],
                ));
                assert!(
                    apart < 1e-6,
                    "off by {apart} with {missing} missing at {level}"
                );
                if level == 1.0 {
                    let apart = furthest(&heard, &wanted);
                    assert!(apart < 1e-6, "off by {apart} while {missing} were missing");
                }
            }
        }
    }

    #[test]
    fn every_second_answer_can_be_late_without_a_wrong_sample() {
        let sound = reading("Daniel", 2, 0.1);
        let come = |n: usize| (n + 1).saturating_sub(2) * BLOCK / HOP / 2 * 2;
        let (heard, delay, late) = play_with(echo(1.0), &sound, BLOCK, come);
        assert!(late > 90, "only {late} were late");
        let apart = furthest(&heard, &later(&sound, delay));
        assert!(apart < 1e-6, "off by {apart}");
    }

    #[test]
    fn a_network_that_cannot_keep_up_is_ended_at_once() {
        let slow = |_: &[f32; HOP], _: &mut Answer| {
            thread::sleep(Duration::from_millis(20));
            true
        };
        let shared = Arc::new(Shared::default());
        let mut thread = NetworkThread::start(slow, TIME, BLOCK, APPLE, shared).unwrap();
        // Three seconds of sound are waiting for it.
        play(&mut thread, &chord(3 * RATE), &chord(3 * RATE), BLOCK);
        let started = Instant::now();
        drop(thread);
        assert!(
            started.elapsed().as_millis() < 200,
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn where_the_network_mutes_voices_apples_filter_plays() {
        let voice = reading("Daniel", 2, 0.1);
        let mute = |_: &[f32; HOP], answer: &mut Answer| {
            *answer = [0.0; FRAME];
            true
        };
        let start = || {
            let shared = Arc::new(Shared::default());
            let mut thread = NetworkThread::start(mute, TIME, BLOCK, APPLE, shared).unwrap();
            thread.patient = true;
            thread.quiet = 0; // in the middle of a sound
            thread
        };
        let mut thread = start();
        let heard = play(&mut thread, &voice, &voice, BLOCK);
        let wanted = later(&voice, thread.delay);
        let common: f32 = heard.iter().zip(&wanted).map(|(h, w)| h * w).sum();
        let all: f32 = wanted.iter().map(|sample| sample * sample).sum();
        assert!(common / all > 0.999, "only {} is heard", common / all);

        // Apple's filter leaves a bit of the music, and that is no voice.
        let music = chord(2 * RATE);
        let left: Vec<f32> = music.iter().map(|sample| sample * 0.3).collect();
        let heard = play(&mut start(), &music, &left, BLOCK);
        assert!(heard.iter().all(|sample| *sample == 0.0), "music is heard");
    }

    #[test]
    fn after_a_silence_apples_filter_plays_until_the_network_has_woken_up() {
        // A voice and music begin at the same moment. Apple's filter takes the music out, and the network needs 0.2 s.
        let (voice, music) = (reading("Daniel", 2, 0.1), chord(2 * RATE));
        let silence = vec![0.0; 2 * RATE];
        let after = |sound: &[f32]| [&silence[..], sound].concat();
        let both: Vec<f32> = voice.iter().zip(&music).map(|(v, m)| v + 3.0 * m).collect();
        let (mut asleep, mut voices) = (20, VecDeque::from(vec![[0.0; HOP]; 4]));
        let (clean, mut at) = (after(&voice), 0);
        let wakes_up = move |sound: &[f32; HOP], answer: &mut Answer| {
            let mut block = [0.0; HOP];
            if sound.iter().any(|sample| *sample != 0.0) {
                if asleep > 0 {
                    asleep -= 1;
                } else {
                    block.copy_from_slice(&clean[at..at + HOP]);
                }
            }
            at += HOP;
            voices.push_back(block);
            voices.pop_front();
            answer[..HOP].copy_from_slice(&voices[0]);
            true
        };
        let shared = Arc::new(Shared::default());
        let mut thread = NetworkThread::start(wakes_up, TIME, BLOCK, APPLE, shared).unwrap();
        thread.patient = true;
        let heard = play(&mut thread, &after(&both), &after(&voice), BLOCK);
        let begins = 2 * RATE + thread.delay;
        // Apart from the 10 ms in which it fades in.
        let (from, to) = (begins + HOP, begins + RATE);
        let apart = furthest(
            &heard[from..to],
            &later(&after(&voice), thread.delay)[from..to],
        );
        assert!(apart < 1e-6, "off by {apart}");
    }

    #[test]
    fn apples_filter_lets_go_as_soon_as_the_network_hears_more() {
        // A sob that only Apple's filter lets through, and right after it a cry that only the network does.
        let (sob, cry) = (chord(RATE / 2), chord(RATE / 2));
        let sob: Vec<f32> = sob.iter().map(|sample| sample * 0.1).collect();
        let silence = vec![0.0; RATE / 2];
        let (both, apples) = ([&sob[..], &cry].concat(), [&sob[..], &silence].concat());
        let mut works = echo(1.0);
        let only_loud = move |sound: &_, answer: &mut Answer| {
            works(sound, answer);
            for half in answer.chunks_mut(HOP) {
                if half.iter().all(|sample| sample.abs() < 0.016) {
                    half.fill(0.0);
                }
            }
            true
        };
        let shared = Arc::new(Shared::default());
        let mut thread = NetworkThread::start(only_loud, TIME, BLOCK, APPLE, shared).unwrap();
        thread.patient = true;
        let heard = play(&mut thread, &both, &apples, BLOCK);
        let wanted = later(&both, thread.delay);
        let missing = |from: usize, to: usize| {
            let parts = heard[from..to].iter().zip(&wanted[from..to]);
            let (wrong, all) = parts.fold((0.0, 0.0), |sum, (heard, wanted)| {
                (sum.0 + (heard - wanted).powi(2), sum.1 + wanted * wanted)
            });
            wrong / all
        };
        let turn = thread.delay + RATE / 2;
        let (sob, cry) = (
            missing(turn - RATE / 4, turn),
            missing(turn, turn + RATE / 20),
        );
        assert!(
            sob < 0.01 && cry < 0.2,
            "{sob} of the sob and {cry} of the cry is wrong"
        );
    }

    #[test]
    fn when_the_network_fails_apples_filter_goes_on_alone() {
        let voice = reading("Daniel", 2, 0.1);
        let (mut works, mut answers) = (echo(1.0), 0);
        let fails = move |sound: &_, answer: &mut _| {
            answers += 1;
            answers < 100 && works(sound, answer)
        };
        let shared = Arc::new(Shared::default());
        let mut thread = NetworkThread::start(fails, TIME, BLOCK, APPLE, shared).unwrap();
        thread.patient = true;
        let heard = play(&mut thread, &voice, &voice, BLOCK);
        let apart = furthest(&heard, &later(&voice, thread.delay));
        assert!(apart < 1e-6, "off by {apart}");
    }
}

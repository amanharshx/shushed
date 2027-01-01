//! Brings the sound from the audio thread to the voice network and the answers back, each in time.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::dpdf::{self, Answer, HOP, RATE};
use crate::engine::Shared;
use crate::realtime::{Deadline, run_like_audio};

/// How much a Mac is asked to do, and how long the sound waits for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pace {
    /// How many later frames the network waits for before it finishes one: one or two. With one it has twice the work.
    pub later: usize,
    /// How long an answer may take, in samples.
    pub time: usize,
}

/// From the best to the one for a slow Mac. An M4 usually needs 2.2 ms for an answer of the first and 1.1 for the others.
pub const PACES: [Pace; 3] = [
    Pace {
        later: 1,
        time: RATE / 200,
    },
    Pace {
        later: 2,
        time: RATE / 200,
    },
    Pace {
        later: 2,
        time: 3 * RATE / 400,
    },
];

impl Pace {
    /// How many samples the voice in an answer trails the sound that was given for it.
    pub fn delay(self) -> usize {
        (self.later + 1) * HOP
    }
}

/// An answer holds three times 10 ms: what is due, and what plays when the next answer is late, or the next two.
const PARTS: usize = size_of::<Answer>() / size_of::<[f32; HOP]>();

/// The audio thread's end of the network. The network has its own thread, because it can take longer than one callback.
pub struct NetworkThread {
    to_network: Producer<f32>,
    from_network: Consumer<f32>,
    /// Samples the network's thread has not been woken for.
    collected: usize,
    /// How many samples the voice trails the original.
    pub delay: usize,
    /// The newest answer.
    answer: Answer,
    /// How many answers are missing after it, up to what plays now.
    missing: usize,
    /// What plays until the next one is due, and how many samples of it are left.
    plays: [f32; HOP],
    left: usize,
    /// How a frame fades in.
    rise: [f32; HOP],
    /// A file can wait for every answer.
    pub patient: bool,
    worker: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl NetworkThread {
    /// `network` turns 10 ms of sound into an answer that is `pace.delay()` samples older. `block` is the callback size.
    pub fn start(
        mut network: impl FnMut(&[f32; HOP], &mut Answer) + Send + 'static,
        pace: Pace,
        block: usize,
        shared: Arc<Shared>,
    ) -> std::io::Result<Self> {
        // The callback makes all its samples at one moment, so the network's time comes in whole callbacks. And depending on
        // `block`, the last sample of 10 ms comes with up to so many samples of the next.
        let waits = HOP - common_divisor(HOP, block) + pace.time.div_ceil(block) * block;
        let (to_network, mut sound) = RingBuffer::<f32>::new(4 * RATE);
        let (mut answers, from_network) = RingBuffer::<f32>::new(4 * PARTS * RATE);
        let state = shared.clone();
        let worker = thread::Builder::new()
            .name("voice network".into())
            .spawn(move || {
                // It should be done a bit before its time is over.
                let (often, limit) = (
                    HOP as f64 / RATE as f64,
                    0.8 * pace.time as f64 / RATE as f64,
                );
                run_like_audio(often, 0.003, limit);
                let deadline = Deadline::new(limit);
                let (mut heard, mut answer) = ([0.0; HOP], [0.0; PARTS * HOP]);
                while !state.stop.load(Relaxed) {
                    if sound.pop_entire_slice(&mut heard).is_err() {
                        thread::park(); // until there are 10 ms
                        continue;
                    }
                    let started = Instant::now();
                    let mut work = || network(&heard, &mut answer);
                    match &deadline {
                        Some(deadline) => deadline.meet(work),
                        None => work(),
                    }
                    let took = started.elapsed().as_micros() as u64;
                    state.answers.fetch_add(1, Relaxed);
                    state.answering.fetch_add(took, Relaxed);
                    state.longest_answer.fetch_max(took, Relaxed);
                    if answers.push_entire_slice(&answer).is_err() {
                        break; // nobody has listened for seconds
                    }
                }
            })?;
        let window = dpdf::window();
        Ok(Self {
            to_network,
            from_network,
            collected: 0,
            delay: pace.delay() + waits,
            answer: [0.0; PARTS * HOP],
            missing: 0,
            plays: [0.0; HOP],
            left: waits,
            rise: std::array::from_fn(|at| window[at] * window[at]),
            patient: false,
            worker: Some(worker),
            shared,
        })
    }

    /// Replaces `sound` with the voice in it, `delay` samples late.
    pub fn process(&mut self, sound: &mut [f32]) {
        if self.to_network.push_entire_slice(sound).is_err() {
            // It has been stuck for seconds, and what it answers from now on belongs somewhere else.
            self.missing = usize::MAX / 2;
        }
        self.collected += sound.len();
        if self.collected >= HOP {
            self.collected %= HOP;
            if let Some(worker) = &self.worker {
                worker.thread().unpark();
            }
        }
        for sample in sound {
            if self.left == 0 {
                self.next_answer();
                self.left = HOP;
            }
            *sample = self.plays[HOP - self.left.min(HOP)];
            self.left -= 1;
        }
        // With nothing left to play, this is a filter that does not work.
        if self.missing < PARTS {
            self.shared.failures.store(0, Relaxed);
        } else {
            self.shared.failures.fetch_add(1, Relaxed);
        }
    }

    /// Decides what plays for the next 10 ms.
    fn next_answer(&mut self) {
        while self.patient
            && self.from_network.slots() < self.answer.len()
            && !self.from_network.is_abandoned()
        {
            thread::sleep(Duration::from_micros(100));
        }
        let was_late = self.missing > 0;
        self.missing += 1;
        // How the sound that plays now would end.
        let mut ends = [0.0; HOP];
        self.copy_part(&mut ends);
        // Those that missed their turn still help: the newest one guesses best.
        let before = self.missing;
        while self.missing > 0 && self.from_network.pop_entire_slice(&mut self.answer).is_ok() {
            self.missing -= 1;
        }
        if self.missing > 0 {
            self.shared.late_answers.fetch_add(1, Relaxed);
        }
        let mut plays = [0.0; HOP];
        self.copy_part(&mut plays);
        if was_late && self.missing < before {
            // Another answer takes over from a guess.
            for ((sample, end), rise) in plays.iter_mut().zip(ends).zip(self.rise) {
                *sample = *sample * rise + end;
            }
        }
        self.plays = plays;
    }

    /// The part of the newest answer for the present moment. After the last part there is silence.
    fn copy_part(&self, into: &mut [f32; HOP]) {
        if self.missing < PARTS {
            into.copy_from_slice(&self.answer[self.missing * HOP..][..HOP]);
        }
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
    use crate::testing::chord;

    const BLOCK: usize = 120;
    const PACE: Pace = PACES[0];

    /// Lets everything through, as late as the network, and knows what comes next.
    fn echo() -> impl FnMut(&[f32; HOP], &mut Answer) + Send {
        let mut line = vec![0.0; PACE.delay() + HOP];
        let window = dpdf::window();
        move |sound, answer| {
            line.copy_within(HOP.., 0);
            line[PACE.delay()..].copy_from_slice(sound);
            answer.copy_from_slice(&line[..PARTS * HOP]);
            for (sample, fall) in answer[2 * HOP..].iter_mut().zip(&window[HOP..]) {
                *sample *= fall * fall;
            }
        }
    }

    fn later(sound: &[f32], samples: usize) -> Vec<f32> {
        let silence = std::iter::repeat_n(0.0, samples);
        silence
            .chain(sound.iter().copied())
            .take(sound.len())
            .collect()
    }

    fn furthest(heard: &[f32], wanted: &[f32]) -> f32 {
        let apart = heard.iter().zip(wanted).map(|(h, w)| (h - w).abs());
        apart.fold(0.0, f32::max)
    }

    #[test]
    fn answers_play_where_they_belong_whatever_the_callback_size() {
        let sound = chord(RATE);
        for block in [15, 60, 96, 120, 128, 256, 480, 512, 1024, 4096] {
            let shared = Arc::new(Shared::default());
            let mut thread = NetworkThread::start(echo(), PACE, block, shared.clone()).unwrap();
            thread.patient = true;
            let mut heard = sound.clone();
            heard.chunks_mut(block).for_each(|b| thread.process(b));
            let apart = furthest(&heard, &later(&sound, thread.delay));
            assert!(apart < 1e-6, "off by {apart} with callbacks of {block}");
            assert_eq!(shared.late_answers.load(Relaxed), 0);
        }
    }

    /// Lets a network answer only when it is told to.
    fn on_command(
        mut network: impl FnMut(&[f32; HOP], &mut Answer) + Send,
    ) -> (
        impl FnMut(&[f32; HOP], &mut Answer) + Send,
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

    /// Plays `sound`. Before callback number n starts, as many answers have come as `come(n)` says. Returns what is heard, how
    /// late it is, and how many answers were.
    fn play(sound: &[f32], block: usize, come: impl Fn(usize) -> usize) -> (Vec<f32>, usize, u64) {
        let shared = Arc::new(Shared::default());
        let (network, allowed) = on_command(echo());
        let mut thread = NetworkThread::start(network, PACE, block, shared.clone()).unwrap();
        let (mut heard, mut taken) = (sound.to_vec(), 0);
        let waiting = |thread: &NetworkThread| thread.from_network.slots() / (PARTS * HOP);
        for (n, block) in heard.chunks_mut(block).enumerate() {
            let wanted = come(n);
            allowed.fetch_max(wanted, SeqCst);
            while taken + waiting(&thread) < wanted {
                thread::yield_now();
            }
            let before = waiting(&thread);
            thread.process(block);
            taken += before - waiting(&thread);
        }
        allowed.store(usize::MAX, SeqCst);
        (heard, thread.delay, shared.late_answers.load(Relaxed))
    }

    /// The answers to everything that had come in by the end of an earlier callback.
    fn after(callbacks: usize, block: usize) -> impl Fn(usize) -> usize {
        move |n| (n + 1).saturating_sub(callbacks) * block / HOP
    }

    #[test]
    fn an_answer_that_takes_all_its_time_is_not_late() {
        let sound = chord(RATE);
        for block in [60, 96, 120, 128, 256, 512, 1024] {
            let time = PACE.time.div_ceil(block);
            let (_, _, late) = play(&sound, block, after(time, block));
            assert_eq!(late, 0, "with callbacks of {block}");
            let (_, _, late) = play(&sound, block, after(time + 1, block));
            assert!(late > 0, "with callbacks of {block} there is time to spare");
        }
    }

    #[test]
    fn a_late_answer_is_not_heard_if_the_one_before_it_guessed_right() {
        let sound = chord(RATE);
        let on_time = after(2, BLOCK);
        let twice = |n| on_time(n) / 2 * 2;
        let once = |n| if on_time(n) == 51 { 50 } else { on_time(n) };
        for (come, expected) in [(&once as &dyn Fn(_) -> _, 1), (&twice, 40)] {
            let (heard, delay, late) = play(&sound, BLOCK, come);
            assert!(late >= expected, "only {late} were late");
            let apart = furthest(&heard, &later(&sound, delay));
            assert!(apart < 1e-6, "off by {apart} with {late} late");
        }
    }

    #[test]
    fn when_many_are_missing_the_sound_fades_out_and_comes_back_where_it_belongs() {
        let sound = chord(RATE);
        for missing in [2, 3, 5, 40] {
            let on_time = after(2, BLOCK);
            // After 50 answers none comes for a while, and then all at once.
            let come = |n| match on_time(n) {
                answers if (51..=50 + missing).contains(&answers) => 50,
                answers => answers,
            };
            let (heard, delay, late) = play(&sound, BLOCK, come);
            assert_eq!(late as usize, missing);
            let wanted = later(&sound, delay);
            // The first one that is missing was guessed.
            let from = delay - PACE.delay() + 51 * HOP;
            let to = from + missing * HOP;
            let apart = furthest(&heard[..from], &wanted[..from]);
            let after = furthest(&heard[to..], &wanted[to..]);
            assert!(apart.max(after) < 1e-6, "off by {apart} and {after}");
            let jump = |sound: &[f32]| {
                let steps = sound.windows(2).map(|two| (two[1] - two[0]).abs());
                steps.fold(0.0, f32::max)
            };
            assert!(jump(&heard) < 1.2 * jump(&sound), "it clicks");
            let silent = heard[from..to].iter().filter(|s| **s == 0.0).count();
            assert!(silent >= missing.saturating_sub(2) * HOP);
        }
    }

    #[test]
    fn a_network_that_says_nothing_any_more_counts_as_broken() {
        let shared = Arc::new(Shared::default());
        let (mut works, mut answers) = (echo(), 0);
        let hangs = move |sound: &_, answer: &mut _| {
            answers += 1;
            if answers > 50 {
                thread::sleep(Duration::from_millis(20));
            }
            works(sound, answer)
        };
        let mut thread = NetworkThread::start(hangs, PACE, BLOCK, shared.clone()).unwrap();
        thread.patient = true;
        let mut sound = chord(50 * HOP);
        sound.chunks_mut(BLOCK).for_each(|b| thread.process(b));
        assert_eq!(shared.failures.load(Relaxed), 0);
        thread.patient = false;
        let mut sound = chord(3 * RATE);
        sound.chunks_mut(BLOCK).for_each(|b| thread.process(b));
        assert!(shared.failures.load(Relaxed) > 100);
        // Three seconds of sound are waiting for it, and nobody else does.
        let started = Instant::now();
        drop(thread);
        let took = started.elapsed().as_millis();
        assert!(took < 200, "ending it took {took} ms");
    }
}

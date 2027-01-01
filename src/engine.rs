//! The live path: what apps are playing, the voice in it, the speakers. All in one audio callback.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed, Release},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::dpdf::{self, Network};
use crate::hal::{self, Aggregate, Playback, Source, Tap};
use crate::isolate::Isolator;
use crate::network::NetworkThread;
use crate::realtime::run_like_audio;
use crate::speaker::{self, Model, SpeakerLock};

pub type AnyError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    EveryVoice,
    MainSpeaker,
}

/// The networks a filter works with. Without any it plays what Apple's filter makes of the sound.
#[derive(Default)]
pub struct Networks {
    /// Takes more music out than Apple's filter, and sooner. It only works at `dpdf::RATE`.
    pub voice: Option<Network>,
    /// Takes everybody out but the main speaker.
    pub speaker: Option<Model>,
}

impl Networks {
    /// Those for `mode`, with the voice network if it is wanted. If that one cannot be loaded, Apple's filter does its work.
    pub fn load(mode: Mode, voice: bool, folder: &Path) -> Result<Self, AnyError> {
        let voice = voice.then(|| Network::load(folder).ok()).flatten();
        let speaker = match mode {
            Mode::EveryVoice => None,
            Mode::MainSpeaker => Some(Model::load(folder)?),
        };
        Ok(Self { voice, speaker })
    }

    pub fn are_none(&self) -> bool {
        self.voice.is_none() && self.speaker.is_none()
    }
}

/// Loudness of 10 ms of sound, as the mean square of its samples.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Level {
    pub everything: f32,
    /// What is left of it for the listener.
    pub heard: f32,
}

/// The latest loudness readings. The audio thread writes and never waits; anyone may read.
pub struct Levels {
    cells: Box<[AtomicU64]>,
    written: AtomicUsize,
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            cells: (0..Self::KEPT).map(|_| AtomicU64::new(0)).collect(),
            written: AtomicUsize::new(0),
        }
    }
}

impl Levels {
    /// Just over ten seconds.
    const KEPT: usize = 1024;

    fn push(&self, level: Level) {
        let at = self.written.load(Relaxed);
        let both = u64::from(level.everything.to_bits()) << 32 | u64::from(level.heard.to_bits());
        self.cells[at % Self::KEPT].store(both, Relaxed);
        self.written.store(at + 1, Release);
    }

    /// Adds the readings after the first `seen` to `into`, and returns how many there have been in all.
    pub fn since(&self, seen: usize, into: &mut Vec<Level>) -> usize {
        let written = self.written.load(Acquire);
        // Stay clear of the cell that may be overwritten while we read.
        for at in seen.max(written.saturating_sub(Self::KEPT - 1))..written {
            let both = self.cells[at % Self::KEPT].load(Relaxed);
            into.push(Level {
                everything: f32::from_bits((both >> 32) as u32),
                heard: f32::from_bits(both as u32),
            });
        }
        written
    }
}

/// What the audio thread, the threads of the networks and the window tell each other.
#[derive(Default)]
pub struct Shared {
    pub levels: Levels,
    /// How much of everything else to leave in, from 0 (only the voice) to 1 (untouched), as the bits of an f32.
    background: AtomicU32,
    /// The speaker lock has chosen a voice.
    pub locked: AtomicBool,
    /// Asks the speaker lock to choose again.
    pub forget: AtomicBool,
    /// Nothing has played for a second. What comes next may be another video.
    pub paused: AtomicBool,
    /// The speaker model has stopped, so every voice plays from now on.
    pub broken: AtomicBool,
    /// Ends the threads of the networks.
    pub stop: AtomicBool,
    /// Whether the listener hears this filter. It starts without.
    pub audible: AtomicBool,
    /// Samples of digital silence in a row, up to now. Starts again when the callback has been paused.
    silence: AtomicU64,
    /// Recent loudness of everything that is playing, as the bits of an f32: mean square of the samples.
    loudness: AtomicU32,
    /// How long after an app plays a sound the listener hears it, in microseconds.
    pub delay: AtomicU64,
    /// Callbacks so far, those that took longer than the sound they carried, and the longest, in microseconds.
    pub cycles: AtomicU64,
    pub overruns: AtomicU64,
    pub longest: AtomicU64,
    /// Samples for which the speaker model was late, so every voice was played.
    pub late: AtomicU64,
    /// Answers of the voice network so far, the time they took in all, and the longest, in microseconds.
    pub answers: AtomicU64,
    pub answering: AtomicU64,
    pub longest_answer: AtomicU64,
    /// Those that were late. The one before covered for them with a guess.
    pub late_answers: AtomicU64,
    /// How often that has happened lately, as the bits of an f32. From 1 on, the network is too slow for this Mac.
    slowness: AtomicU32,
    /// Those in a row, up to now, that were so late that nothing was left to cover for them. They are silent.
    pub unanswered: AtomicU64,
    /// Blocks in a row, up to now, that Apple's filter refused. They are silent, too.
    pub failures: AtomicU64,
    /// Holes in the sound so far, see `Holes`.
    pub holes: AtomicU64,
}

/// Turns blocks of sound into the voice in them, `delay` samples late. Runs on the audio thread.
pub struct Pipeline {
    voice: VoiceFilter,
    speaker: Option<SpeakerThread>,
    rate: usize,
    /// Samples of silence in a row after which the filters rest.
    rest: usize,
    /// Mean square of the sound over the last 0.1 s.
    power: f32,
    holes: Holes,
    /// Everything that played, held back until its voice is ready, so that the two can be mixed and compared.
    original: VecDeque<f32>,
    /// The block being processed, as it came in.
    incoming: Vec<f32>,
    /// Share of the original in the output just now. Moves to `Shared::background` without a jump.
    background: f32,
    /// Sums of squares for the next `Level`, and how many samples are in them.
    level: Level,
    counted: usize,
    pub delay: usize,
    shared: Arc<Shared>,
}

/// Finds places where loud sound breaks off and goes on a moment later, with nothing but zeros in between. No app plays many of
/// those, but macOS 26 puts them in when it has lost track of a tap.
#[derive(Default)]
pub struct Holes {
    zeros: usize,
    before: f32,
}

impl Holes {
    /// So many in two seconds are no longer real sound.
    pub const TOO_MANY: u64 = 40;

    /// How many end in `sound`, which goes on where the last one ended.
    fn count(&mut self, sound: &[f32]) -> u64 {
        // More than one step of 8 bits, as in old games. There, every quiet moment is a row of zeros.
        const LOUD: f32 = 0.01;
        let mut found = 0;
        for sample in sound.iter().map(|sample| sample.abs()) {
            if sample == 0.0 {
                self.zeros += 1;
                continue;
            }
            found += u64::from(self.zeros >= 4 && self.before > LOUD && sample > LOUD);
            (self.zeros, self.before) = (0, sample);
        }
        found
    }
}

/// What takes everything but the voices out.
enum VoiceFilter {
    Apple(Isolator, Vec<f32>),
    Network(Box<NetworkThread>),
}

impl Shared {
    pub fn loudness(&self) -> f32 {
        f32::from_bits(self.loudness.load(Relaxed))
    }

    pub fn slowness(&self) -> f32 {
        f32::from_bits(self.slowness.load(Relaxed))
    }

    pub fn set_slowness(&self, slowness: f32) {
        self.slowness.store(slowness.to_bits(), Relaxed);
    }

    /// Whether nothing has played for a quarter of a second where there should be a voice. Waiting does not change that.
    pub fn is_silent(&self) -> bool {
        self.unanswered.load(Relaxed) > 25 || self.failures.load(Relaxed) > 100
    }

    pub fn set_background(&self, share: f32) {
        self.background
            .store(share.clamp(0.0, 1.0).to_bits(), Relaxed);
    }
}

impl Pipeline {
    /// `block` is the callback size the networks have to keep up with.
    pub fn new(
        rate: f64,
        block: usize,
        networks: Networks,
        shared: Arc<Shared>,
    ) -> Result<Self, AnyError> {
        let voice = match networks.voice.filter(|_| rate == dpdf::RATE as f64) {
            Some(mut network) => {
                let pace = network.pace;
                let answer = move |sound: &_, answer: &mut _| network.push(sound, answer);
                let thread = NetworkThread::start(answer, pace, block, shared.clone())?;
                VoiceFilter::Network(Box::new(thread))
            }
            None => VoiceFilter::Apple(Isolator::new(rate)?, vec![0.0; Isolator::MAX_FRAMES]),
        };
        let rate = rate as usize;
        // Everything still in the filters comes out within a second. The voice network has to go on listening for ten, or it
        // takes the next voice for noise.
        let (late, rest) = match &voice {
            VoiceFilter::Apple(isolator, _) => (isolator.delay, rate),
            VoiceFilter::Network(network) => (network.delay, 10 * rate),
        };
        let speaker = networks
            .speaker
            .map(|model| {
                SpeakerThread::start(SpeakerLock::new(model, rate), rate, block, shared.clone())
            })
            .transpose()?;
        let delay = late + speaker.as_ref().map_or(0, |s| s.every.len());
        Ok(Self {
            voice,
            rest,
            speaker,
            rate,
            power: 0.0,
            holes: Holes::default(),
            original: {
                let mut line = VecDeque::with_capacity(delay + 1);
                line.resize(delay, 0.0);
                line
            },
            incoming: vec![0.0; Isolator::MAX_FRAMES],
            background: 0.0,
            level: Level::default(),
            counted: 0,
            delay,
            shared,
        })
    }

    /// For a file, which can wait for every answer of the voice network.
    pub fn patient(mut self) -> Self {
        if let VoiceFilter::Network(network) = &mut self.voice {
            network.patient = true;
        }
        self
    }

    pub fn process(&mut self, sound: &mut [f32]) {
        for block in sound.chunks_mut(Isolator::MAX_FRAMES) {
            // One broken sample from an app would stay in the averages and in the speaker model.
            for sample in block.iter_mut() {
                *sample = if sample.abs() < 100.0 { *sample } else { 0.0 };
            }
            let holes = self.holes.count(block);
            self.shared.holes.fetch_add(holes, Relaxed);
            let was_silent = self.shared.silence.load(Relaxed) as usize;
            let silent = if block.iter().all(|s| *s == 0.0) {
                was_silent + block.len()
            } else {
                0
            };
            self.shared.silence.store(silent as u64, Relaxed);
            if silent >= self.rate && was_silent < self.rate {
                // Nothing is playing. The next video may have another speaker, and another volume.
                self.shared.paused.store(true, Relaxed);
                self.shared.loudness.store(0, Relaxed);
                self.power = 0.0;
            }
            if silent >= self.rest {
                block.iter().for_each(|_| self.note(0.0, 0.0));
                continue;
            }
            let seconds = block.len() as f32 / self.rate as f32;
            let now = block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32;
            self.power += (now - self.power) * (1.0 - (-seconds / 0.1).exp());
            let fading = self.shared.loudness() * (-seconds / 3.0).exp();
            self.shared
                .loudness
                .store(self.power.max(fading).to_bits(), Relaxed);
            self.incoming[..block.len()].copy_from_slice(block);
            match &mut self.voice {
                VoiceFilter::Network(network) => network.process(block),
                VoiceFilter::Apple(isolator, scratch) => {
                    if isolator.process(block, scratch).is_ok() {
                        self.shared.failures.store(0, Relaxed);
                    } else {
                        // It still holds the original sound, and nobody asked for that.
                        block.fill(0.0);
                        self.shared.failures.fetch_add(1, Relaxed);
                    }
                }
            }
            if let Some(speaker) = &mut self.speaker
                && silent < self.rate
            {
                speaker.process(block);
            }
            self.mix(block);
        }
    }

    /// Puts the chosen share of the original back in, and notes how loud both are.
    fn mix(&mut self, voice: &mut [f32]) {
        let wanted = f32::from_bits(self.shared.background.load(Relaxed));
        let step = 1.0 / (self.rate as f32 * 0.05);
        for (index, sample) in voice.iter_mut().enumerate() {
            self.original.push_back(self.incoming[index]);
            let original = self.original.pop_front().unwrap_or_default();
            self.background += (wanted - self.background).clamp(-step, step);
            *sample += (original - *sample) * self.background;
            self.note(original, *sample);
        }
    }

    fn note(&mut self, original: f32, heard: f32) {
        self.level.everything += original * original;
        self.level.heard += heard * heard;
        self.counted += 1;
        if self.counted == self.rate / 100 {
            let samples = self.counted as f32;
            self.shared.levels.push(Level {
                everything: self.level.everything / samples,
                heard: self.level.heard / samples,
            });
            (self.level, self.counted) = (Level::default(), 0);
        }
    }
}

/// The audio thread's end of the speaker lock. The model has its own thread, because it allocates memory and can take
/// longer than one callback.
struct SpeakerThread {
    to_model: Producer<f32>,
    from_model: Consumer<f32>,
    /// Every voice, held back by the time the model may take. Played whenever the model has no answer yet.
    every: Vec<f32>,
    at: usize,
    /// Silence left to play before the first answer is due.
    lead: usize,
    /// Answers that missed their turn and must be thrown away when they come.
    missed: usize,
    /// The model stopped taking sound, so its answers no longer line up.
    lost: bool,
    worker: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl SpeakerThread {
    fn start(
        mut lock: SpeakerLock,
        rate: usize,
        block: usize,
        shared: Arc<Shared>,
    ) -> std::io::Result<Self> {
        let delay = speaker::delay(rate) + block + (MODEL_TIME * rate as f64) as usize;
        let (to_model, mut sound) = RingBuffer::<f32>::new(4 * rate);
        let (mut answers, from_model) = RingBuffer::<f32>::new(4 * rate + delay);
        let state = shared.clone();
        let worker = thread::Builder::new()
            .name("speaker".into())
            .spawn(move || {
                // One answer every 16 ms.
                run_like_audio(0.016, MODEL_TIME);
                let (mut heard, mut answer) =
                    (Vec::with_capacity(4 * rate), Vec::with_capacity(4 * rate));
                while !state.stop.load(Relaxed) {
                    thread::park(); // until the next callback
                    if state.forget.swap(false, Relaxed) {
                        lock.forget();
                    }
                    if state.paused.swap(false, Relaxed) {
                        lock.expect_anyone();
                    }
                    let Ok(chunk) = sound.read_chunk(sound.slots()) else {
                        continue;
                    };
                    heard.clear();
                    heard.extend_from_slice(chunk.as_slices().0);
                    heard.extend_from_slice(chunk.as_slices().1);
                    chunk.commit_all();
                    answer.clear();
                    // Without the model the audio thread goes on playing every voice.
                    if lock.push(&heard, state.loudness(), &mut answer).is_err()
                        || answers.push_entire_slice(&answer).is_err()
                    {
                        state.broken.store(true, Relaxed);
                        break;
                    }
                    state.locked.store(lock.is_locked(), Relaxed);
                }
                state.locked.store(false, Relaxed);
            })?;
        Ok(Self {
            to_model,
            from_model,
            every: vec![0.0; delay],
            at: 0,
            lead: delay,
            missed: 0,
            lost: false,
            worker: Some(worker),
            shared,
        })
    }

    fn process(&mut self, block: &mut [f32]) {
        if self.to_model.push_entire_slice(block).is_err() {
            self.lost = true;
            self.shared.broken.store(true, Relaxed);
        }
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
        for sample in block.iter_mut() {
            std::mem::swap(sample, &mut self.every[self.at]);
            self.at = (self.at + 1) % self.every.len();
        }
        if self.lost {
            return;
        }
        let lead = self.lead.min(block.len());
        self.lead -= lead;
        let due = &mut block[lead..];
        let expired = self.missed.min(self.from_model.slots());
        if let Ok(chunk) = self.from_model.read_chunk(expired) {
            chunk.commit_all();
            self.missed -= expired;
        }
        if self.missed > 0 || self.from_model.pop_entire_slice(due).is_err() {
            self.missed += due.len();
            self.shared.late.fetch_add(due.len() as u64, Relaxed);
        }
    }
}

impl Drop for SpeakerThread {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

/// Length of one callback, in seconds. macOS adds about two of these to the delay. Apple's filter works in the callback and needs
/// 1.2 ms of it at worst.
const BLOCK: f64 = 128.0 / 48_000.0;
/// The same with the voice network. It works on a thread of its own, so the callback only hands sound over. Eight callbacks make
/// exactly one of its answers, so no sample waits for the next one.
const NETWORK_BLOCK: f64 = 60.0 / 48_000.0;

/// Time the speaker model gets for each answer, in seconds. With two people it usually needs 4 ms and now and then 7,
/// because the processor does not run at full speed for so little work.
const MODEL_TIME: f64 = 0.010;

/// Sound a new filter has to hear before it is as good as one that has been running.
pub const WARM_UP: Duration = Duration::from_millis(500);
/// How long a filter takes to fade in or out.
const FADE: Duration = Duration::from_millis(20);

/// The voice filter, running on the default output. Dropping it gives the apps their own sound back.
pub struct Engine {
    playback: Playback,
    pub output: hal::AudioObject,
    pub rate: f64,
    pub block: usize,
    pub shared: Arc<Shared>,
}

impl Engine {
    /// Nothing is heard until `Shared::audible` is set. `block` is the length of a callback in seconds, for tests.
    pub fn start(networks: Networks, source: Source, block: Option<f64>) -> Result<Self, AnyError> {
        let output = hal::default_output()?;
        if output == 0 {
            return Err("there is no sound output".into());
        }
        let rate = hal::sample_rate(output)?;
        let tap = Tap::new(source)?;
        let device = Aggregate::new(output, &[&tap])?;
        let network = networks.voice.is_some() && rate == dpdf::RATE as f64;
        let block = block.unwrap_or(if network { NETWORK_BLOCK } else { BLOCK });
        // An output that insists on its own size only adds to the delay.
        let _ = device.set_buffer_frames((rate * block).round() as u32);
        let block = device.buffer_frames()? as usize;
        let shared = Arc::new(Shared::default());
        let mut pipeline = Pipeline::new(rate, block, networks, shared.clone())?;
        let delay = pipeline.delay;
        let mut voice = vec![0.0f32; block.max(Isolator::MAX_FRAMES)];
        let stats = shared.clone();
        let (mut volume, step) = (0.0f32, 1.0 / (rate * FADE.as_secs_f64()) as f32);
        let callback = Box::new(move |mut cycle: hal::Cycle| {
            let started = Instant::now();
            let heard = cycle.tap(0);
            let frames = heard.len().min(voice.len());
            let voice = &mut voice[..frames];
            voice.copy_from_slice(&heard[..frames]);
            pipeline.process(voice);
            let wanted = f32::from(stats.audible.load(Relaxed));
            for sample in voice.iter_mut() {
                volume += (wanted - volume).clamp(-step, step);
                *sample *= volume;
            }
            cycle.play(voice);
            let took = started.elapsed().as_secs_f64();
            stats.cycles.fetch_add(1, Relaxed);
            stats
                .delay
                .store(((cycle.delay + delay as f64) / rate * 1e6) as u64, Relaxed);
            stats.longest.fetch_max((took * 1e6) as u64, Relaxed);
            stats.overruns.fetch_add(
                u64::from(took * rate > voice.len() as f64 && !voice.is_empty()),
                Relaxed,
            );
        });
        let playback = Playback::start(vec![tap], device, callback)?;
        Ok(Self {
            playback,
            output,
            rate,
            block,
            shared,
        })
    }

    /// Ends without a click.
    pub fn fade_out(self) {
        self.shared.audible.store(false, Relaxed);
        thread::sleep(FADE + Duration::from_millis(10));
    }

    /// Lets the Mac sleep if nothing has played for `seconds`. The filter resumes with the next sound.
    pub fn rest_after(&self, seconds: f64) -> hal::Result<()> {
        if (self.shared.silence.load(Relaxed) as f64) < seconds * self.rate {
            return Ok(());
        }
        self.shared.silence.store(0, Relaxed);
        self.playback.wait_for_sound()
    }

    /// Changes which processes keep their own sound, without a break in the others.
    pub fn leave_out(&mut self, processes: &[hal::AudioObject]) -> hal::Result<()> {
        self.playback.taps[0].set_processes(processes)
    }

    /// Whether this is still the output that apps play to, at the rate it was started with.
    pub fn is_on_current_output(&self) -> bool {
        hal::default_output() == Ok(self.output) && hal::sample_rate(self.output) == Ok(self.rate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selftest::shift;
    use crate::testing::{allocations, chord, reading};

    fn play(background: f32, seconds: usize) -> (Vec<f32>, Vec<f32>, usize, Arc<Shared>) {
        let shared = Arc::new(Shared::default());
        shared.set_background(background);
        let mut pipeline =
            Pipeline::new(48_000.0, 128, Networks::default(), shared.clone()).unwrap();
        let original = chord(seconds * 48_000);
        let mut heard = original.clone();
        heard
            .chunks_mut(128)
            .for_each(|block| pipeline.process(block));
        (original, heard, pipeline.delay, shared)
    }

    #[test]
    fn with_all_the_background_left_in_the_sound_is_untouched_but_late() {
        let (original, heard, delay, _) = play(1.0, 2);
        let settled = 24_000;
        let worst = (settled..heard.len())
            .map(|at| (heard[at] - original[at - delay]).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1e-6, "off by {worst}");
    }

    #[test]
    fn what_the_voice_network_gives_out_is_lined_up_with_the_original() {
        let original = reading("Daniel", 6, 0.1);
        for background in [0.0, 1.0] {
            let shared = Arc::new(Shared::default());
            shared.set_background(background);
            let networks = Networks::load(Mode::EveryVoice, true, Path::new("models")).unwrap();
            let pipeline = Pipeline::new(48_000.0, 120, networks, shared).unwrap();
            let (mut pipeline, mut heard) = (pipeline.patient(), original.clone());
            heard
                .chunks_mut(120)
                .for_each(|block| pipeline.process(block));
            // 20 ms for the network, 7.5 until an answer is needed, and 5 for its thread.
            assert_eq!(pipeline.delay, 1560);
            let found = shift(&original, &heard, 48_000);
            assert_eq!(found, Some(1560), "with {background} of the background");
        }
    }

    #[test]
    fn leaving_more_of_the_background_in_does_not_click() {
        let shared = Arc::new(Shared::default());
        let mut pipeline =
            Pipeline::new(48_000.0, 128, Networks::default(), shared.clone()).unwrap();
        let original = chord(48_000);
        let mut heard = original.clone();
        for (at, block) in heard.chunks_mut(128).enumerate() {
            if at == 200 {
                shared.set_background(1.0);
            }
            pipeline.process(block);
        }
        let jump = |sound: &[f32]| {
            let steps = sound.windows(2).map(|two| (two[1] - two[0]).abs());
            steps.fold(0.0, f32::max)
        };
        let (jumped, natural) = (jump(&heard), jump(&original));
        assert!(
            jumped < 1.1 * natural,
            "jumped by {jumped}, not by {natural}"
        );
    }

    #[test]
    fn a_broken_sample_does_not_stay_in_the_filter() {
        for broken in [f32::NAN, f32::INFINITY, 1e30] {
            let shared = Arc::new(Shared::default());
            let mut pipeline =
                Pipeline::new(48_000.0, 512, Networks::default(), shared.clone()).unwrap();
            shared.set_background(1.0);
            let mut sound = chord(48_000);
            sound[20_000] = broken;
            for block in sound.chunks_mut(512) {
                pipeline.process(block);
            }
            assert!(sound.iter().all(|s| s.abs() < 2.0), "{broken} came out");
            let real = chord(4800).iter().map(|s| s * s).sum::<f32>() / 4800.0;
            assert!((shared.loudness() / real - 1.0).abs() < 0.5, "{broken}");
        }
    }

    #[test]
    fn the_audio_thread_never_takes_memory() {
        let load = |mode| Networks::load(mode, true, Path::new("models")).unwrap();
        for networks in [
            Networks::default(),
            load(Mode::EveryVoice),
            load(Mode::MainSpeaker),
        ] {
            let shared = Arc::new(Shared::default());
            let mut pipeline = Pipeline::new(48_000.0, 128, networks, shared).unwrap();
            // Sound, a pause after which the next video may start, and sound again.
            let mut sound = [chord(24_000), vec![0.0; 72_000], chord(24_000)].concat();
            let calls = allocations(|| {
                sound
                    .chunks_mut(128)
                    .for_each(|block| pipeline.process(block))
            });
            assert_eq!(calls, 0);
        }
    }

    /// Not a test but a measurement, without any sound device: the filter at live pace, with a thread like Core Audio's. Prints
    /// how many answers were late.
    ///
    ///     SECONDS=60 BLOCK=120 PACE=0 cargo test --release live_pace -- --ignored --nocapture
    #[test]
    #[ignore = "takes as long as it says"]
    fn live_pace() {
        let number = |name: &str, usual: usize| {
            let given = std::env::var(name).ok();
            given.map_or(usual, |given| given.parse().unwrap())
        };
        let (seconds, block) = (number("SECONDS", 20), number("BLOCK", 120));
        let pace = crate::network::PACES[number("PACE", 0)];
        let mode = match number("SPEAKER", 0) {
            0 => Mode::EveryVoice,
            _ => Mode::MainSpeaker,
        };
        let mut networks = Networks::load(mode, true, Path::new("models")).unwrap();
        networks.voice.as_mut().unwrap().pace = pace;
        let shared = Arc::new(Shared::default());
        let mut pipeline = Pipeline::new(48_000.0, block, networks, shared.clone()).unwrap();
        let (voice, music) = (reading("Daniel", 20, 0.05), chord(20 * 48_000));
        let sound: Vec<f32> = voice.iter().zip(&music).map(|(v, m)| v + m).collect();
        let length = block as f64 / 48_000.0;
        let mut longest = Duration::ZERO;
        thread::scope(|scope| {
            scope.spawn(|| {
                run_like_audio(length, length);
                let (started, mut heard) = (Instant::now(), vec![0.0; block]);
                for (count, sound) in sound.chunks_exact(block).cycle().enumerate() {
                    let due = Duration::from_secs_f64(count as f64 * length);
                    if due.as_secs() as usize >= seconds {
                        break;
                    }
                    thread::sleep(due.saturating_sub(started.elapsed()));
                    heard.copy_from_slice(sound);
                    let began = Instant::now();
                    pipeline.process(&mut heard);
                    longest = longest.max(began.elapsed());
                }
            });
        });
        let read = |number: &AtomicU64| number.load(Relaxed) as f64;
        println!(
            "{pace:?} in callbacks of {block}: {} answers, {} late, {:.2} ms each, longest {:.2} ms, {} samples of the speaker model late, \
             longest callback {:.2} ms, {:.1} ms behind without capture and playback",
            read(&shared.answers),
            read(&shared.late_answers),
            read(&shared.answering) / read(&shared.answers) / 1e3,
            read(&shared.longest_answer) / 1e3,
            read(&shared.late),
            longest.as_secs_f64() * 1e3,
            pipeline.delay as f64 / 48.0,
        );
    }

    #[test]
    fn a_filter_that_stops_working_plays_nothing_and_says_so() {
        let shared = Arc::new(Shared::default());
        let mut pipeline =
            Pipeline::new(48_000.0, 128, Networks::default(), shared.clone()).unwrap();
        let VoiceFilter::Apple(isolator, _) = &mut pipeline.voice else {
            panic!("there is no voice network here");
        };
        isolator.stop_working();
        let mut sound = chord(12_800);
        for block in sound.chunks_mut(128) {
            pipeline.process(block);
        }
        assert!(sound.iter().all(|s| *s == 0.0), "the music came through");
        assert_eq!(shared.failures.load(Relaxed), 100);
    }

    #[test]
    fn a_second_of_silence_makes_room_for_the_next_video() {
        let shared = Arc::new(Shared::default());
        let mut pipeline =
            Pipeline::new(48_000.0, 128, Networks::default(), shared.clone()).unwrap();
        let mut play = |mut sound: Vec<f32>| {
            sound
                .chunks_mut(128)
                .for_each(|block| pipeline.process(block))
        };
        play(chord(48_000));
        assert!(shared.loudness() > 0.001);
        play(vec![0.0; 47_872]);
        assert!(!shared.paused.load(Relaxed), "a breath is not a pause");
        play(vec![0.0; 128]);
        assert!(shared.paused.load(Relaxed), "a new speaker would be muted");
        assert_eq!(shared.loudness(), 0.0);
    }

    #[test]
    fn holes_in_the_sound_are_counted_but_not_the_pauses_between_words() {
        let talk = reading("Daniel", 6, 0.1);
        // As in a film or a game: nothing at all between the words, and steps of 16 or 8 bits.
        for steps in [32_768.0, 128.0] {
            let talk: Vec<f32> = talk.iter().map(|s| (s * steps).round() / steps).collect();
            let found = Holes::default().count(&talk);
            // In all six seconds, not even as many as would be too many in two.
            assert!(found < Holes::TOO_MANY, "{found} with {steps} steps");
        }
        // What a tap gave on macOS 26: in every block of 240 samples, 34 are missing. In smaller blocks it may be as large a part.
        for (block, missing) in [(240, 34), (60, 8)] {
            let mut talk = talk.clone();
            for block in talk.chunks_mut(block) {
                let from = block.len().saturating_sub(missing);
                block[from..].fill(0.0);
            }
            let mut holes = Holes::default();
            let found: u64 = talk.chunks(60).map(|block| holes.count(block)).sum();
            let all = talk.len() / block;
            assert!(found as usize > all / 4, "only {found} of {all}");
        }
    }

    #[test]
    fn levels_show_what_plays_and_what_is_left_of_it() {
        let (_, _, _, shared) = play(0.0, 3);
        let mut levels = Vec::new();
        let seen = shared.levels.since(0, &mut levels);
        assert_eq!((seen, levels.len()), (300, 300), "one reading every 10 ms");
        let last = &levels[200..];
        let (everything, heard) = last
            .iter()
            .fold((0.0, 0.0), |sum, l| (sum.0 + l.everything, sum.1 + l.heard));
        assert!(everything / 100.0 > 0.003, "the chord should show");
        assert!(
            heard < everything * 0.05,
            "most of the chord should be gone"
        );
        assert_eq!(shared.levels.since(seen, &mut levels), 300, "nothing new");
        assert_eq!(levels.len(), 300);
    }

    #[test]
    fn a_reader_that_was_away_gets_the_latest_readings() {
        let levels = Levels::default();
        (0..3000).for_each(|n| {
            levels.push(Level {
                everything: n as f32,
                heard: 0.0,
            })
        });
        let mut read = Vec::new();
        assert_eq!(levels.since(10, &mut read), 3000);
        assert_eq!(read.len(), Levels::KEPT - 1);
        assert_eq!(read.last().unwrap().everything, 2999.0);
    }
}

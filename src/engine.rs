//! The live path: what apps are playing, the voice in it, the speakers. All in one audio callback.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::hal::{self, Aggregate, Playback, Source, Tap};
use crate::isolate::Isolator;
use crate::speaker::{self, Model, SpeakerLock};

pub type AnyError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    EveryVoice,
    MainSpeaker,
}

/// What the audio thread, the speaker model's thread and the menu tell each other.
#[derive(Default)]
pub struct Shared {
    /// The speaker lock has chosen a voice.
    pub locked: AtomicBool,
    /// Asks the speaker lock to choose again.
    pub forget: AtomicBool,
    stop: AtomicBool,
    /// Samples of digital silence in a row, up to now.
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
}

/// Turns blocks of sound into the voice in them, `delay` samples late. Runs on the audio thread.
pub struct Pipeline {
    isolator: Isolator,
    scratch: Vec<f32>,
    speaker: Option<SpeakerThread>,
    rate: usize,
    /// Samples of digital silence in a row.
    silent: usize,
    /// Mean square of the sound over the last 0.1 s.
    power: f32,
    pub delay: usize,
    shared: Arc<Shared>,
}

impl Shared {
    pub fn loudness(&self) -> f32 {
        f32::from_bits(self.loudness.load(Relaxed))
    }
}

impl Pipeline {
    /// `block` is the callback size the speaker model has to keep up with.
    pub fn new(
        rate: f64,
        block: usize,
        model: Option<Model>,
        shared: Arc<Shared>,
    ) -> Result<Self, AnyError> {
        let isolator = Isolator::new(rate)?;
        let rate = rate as usize;
        let speaker = model
            .map(|model| {
                SpeakerThread::start(SpeakerLock::new(model, rate), rate, block, shared.clone())
            })
            .transpose()?;
        let delay = isolator.delay + speaker.as_ref().map_or(0, |s| s.every.len());
        Ok(Self {
            isolator,
            scratch: vec![0.0; Isolator::MAX_FRAMES],
            speaker,
            rate,
            silent: 0,
            power: 0.0,
            delay,
            shared,
        })
    }

    pub fn process(&mut self, sound: &mut [f32]) {
        for block in sound.chunks_mut(Isolator::MAX_FRAMES) {
            let was_silent = self.silent;
            self.silent = if block.iter().all(|s| *s == 0.0) {
                was_silent + block.len()
            } else {
                0
            };
            self.shared.silence.store(self.silent as u64, Relaxed);
            if self.silent >= self.rate {
                // Nothing is playing. Everything still in the models has come out by now, so they can rest.
                if was_silent < self.rate {
                    // The next video may have another speaker, and another volume.
                    self.shared.forget.store(true, Relaxed);
                    self.shared.loudness.store(0, Relaxed);
                    self.power = 0.0;
                }
                continue;
            }
            let seconds = block.len() as f32 / self.rate as f32;
            let now = block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32;
            self.power += (now - self.power) * (1.0 - (-seconds / 0.1).exp());
            let fading = self.shared.loudness() * (-seconds / 3.0).exp();
            self.shared
                .loudness
                .store(self.power.max(fading).to_bits(), Relaxed);
            // On failure `block` keeps the original sound, which beats silence.
            let _ = self.isolator.process(block, &mut self.scratch);
            if let Some(speaker) = &mut self.speaker {
                speaker.process(block);
            }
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
                run_like_audio();
                let (mut heard, mut answer) =
                    (Vec::with_capacity(4 * rate), Vec::with_capacity(4 * rate));
                while !state.stop.load(Relaxed) {
                    thread::park(); // until the next callback
                    if state.forget.swap(false, Relaxed) {
                        lock.forget();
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
        self.lost |= self.to_model.push_entire_slice(block).is_err();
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

/// Gives this thread the scheduling macOS gives audio threads, for one answer of the speaker model every 16 ms.
fn run_like_audio() {
    unsafe extern "C" {
        fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
        fn mach_thread_self() -> u32;
        fn thread_policy_set(thread: u32, flavor: u32, policy: *const u32, count: u32) -> i32;
    }
    const TIME_CONSTRAINT: u32 = 2;
    let mut ticks = [1u32; 2];
    // SAFETY: plain calls on this thread, with the layouts <mach/thread_policy.h> documents.
    unsafe {
        mach_timebase_info(&mut ticks);
        let of = |seconds: f64| (seconds * 1e9 * f64::from(ticks[1]) / f64::from(ticks[0])) as u32;
        // How often, how much work, how soon it must be done, and whether it may be interrupted.
        let policy = [of(0.016), of(0.008), of(MODEL_TIME), 1];
        thread_policy_set(mach_thread_self(), TIME_CONSTRAINT, policy.as_ptr(), 4);
    }
}

/// Length of one callback, in seconds. macOS adds about two of these to the delay. The voice filter needs 1.2 ms of it
/// at worst.
pub const BLOCK: f64 = 128.0 / 48_000.0;

/// Time the speaker model gets for each answer, in seconds. It usually needs 4 ms.
const MODEL_TIME: f64 = 0.010;

/// The voice filter, running on the default output. Dropping it gives the apps their own sound back.
pub struct Engine {
    playback: Playback,
    pub output: hal::AudioObject,
    pub rate: f64,
    pub block: usize,
    pub shared: Arc<Shared>,
}

impl Engine {
    /// With a speaker model it plays only the main speaker, without one every voice.
    pub fn start(model: Option<Model>, source: Source, block: f64) -> Result<Self, AnyError> {
        let output = hal::default_output()?;
        let rate = hal::sample_rate(output)?;
        let tap = Tap::new(source)?;
        let device = Aggregate::new(output, &[&tap])?;
        device.set_buffer_frames((rate * block).round() as u32)?;
        let block = device.buffer_frames()? as usize;
        let shared = Arc::new(Shared::default());
        let mut pipeline = Pipeline::new(rate, block, model, shared.clone())?;
        let delay = pipeline.delay;
        let mut voice = vec![0.0f32; Isolator::MAX_FRAMES];
        let stats = shared.clone();
        let callback = Box::new(move |mut cycle: hal::Cycle| {
            let started = Instant::now();
            let heard = cycle.tap(0);
            let voice = &mut voice[..heard.len().min(Isolator::MAX_FRAMES)];
            voice.copy_from_slice(&heard[..voice.len()]);
            pipeline.process(voice);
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

    /// Lets the Mac sleep if nothing has played for `seconds`. The filter resumes with the next sound.
    pub fn rest_after(&self, seconds: f64) -> hal::Result<()> {
        if (self.shared.silence.load(Relaxed) as f64) < seconds * self.rate {
            return Ok(());
        }
        self.shared.silence.store(0, Relaxed);
        self.playback.wait_for_sound()
    }

    /// Whether this is still the output that apps play to, at the rate it was started with.
    pub fn is_on_current_output(&self) -> bool {
        hal::default_output() == Ok(self.output) && hal::sample_rate(self.output) == Ok(self.rate)
    }
}

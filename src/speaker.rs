//! Keeps one person's voice and drops everyone else's, with the VoxLock Attunz model.
//!
//! It listens to sound that `isolate` has already cleaned. Given the raw mix instead, it would be ready 40 ms sooner,
//! but a second talker over music then gets through.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionOutputs};
use ort::value::{DynValue, TensorRef};

/// The model hears one channel at 16 kHz, in 32 ms windows that start every 16 ms.
const MODEL_RATE: usize = 16_000;
const WINDOW: usize = 512;
const HOP: usize = 256;
/// The voice sample it is told to keep: exactly 3 s.
const SAMPLE: usize = 3 * MODEL_RATE;
/// Its memory between windows: layers, frequency bands, features.
const STATE: [usize; 3] = [4, 32, 128];
/// It returns the voice at about -2 times its level, because it was trained to ignore level.
const GAIN: f32 = -0.5;
/// Most windows to run at once when catching up.
const BATCH: usize = 100;

/// Loudness is judged on 10 ms frames.
const FRAME: usize = MODEL_RATE / 100;
/// After voice isolation, sound with less than this share of the energy of everything playing (-27 dB) is left-over
/// music, not a voice.
const AUDIBLE: f32 = 0.002;
/// How much sound to remember, in frames. A new lock replays it to the model, which takes about 20 ms per second.
const HISTORY: usize = 1000;
/// Choose again after others have talked for this many seconds without the chosen voice.
const ABSENT: usize = 5;
/// The chosen voice counts as absent below this share of the energy of all voices.
const PRESENT: f32 = 0.2;
/// Seconds that share looks back over.
const MEMORY: f32 = 0.3;
/// Choose again when 3 s of voice turn up with this many times the energy of the sample in use.
const LOUDER: f32 = 1.5;
/// Frames that must have passed since those 3 s. Until then a louder speaker may still be fading in over another.
const SETTLED: usize = 50;

pub type Result<T> = std::result::Result<T, ort::Error>;

/// How far the chosen voice trails the sound given to `SpeakerLock::push`, at most, in samples at `rate`.
pub fn delay(rate: usize) -> usize {
    let filters = 2 * Resampler::ZEROS;
    ((WINDOW + filters) * rate).div_ceil(MODEL_RATE)
}

pub struct Model {
    enroll: Enroll,
    step: Session,
}

/// The model that turns a voice sample into what `step` needs to know. It takes two seconds to load, but is only needed
/// once someone has talked for three.
enum Enroll {
    Loading(Option<JoinHandle<Result<Session>>>),
    Ready(Session),
}

impl Enroll {
    fn get(&mut self) -> Result<&mut Session> {
        if let Self::Loading(thread) = self {
            let loaded = thread.take().and_then(|thread| thread.join().ok());
            *self = Self::Ready(
                loaded.unwrap_or_else(|| Err(ort::Error::new("the speaker model did not load")))?,
            );
        }
        match self {
            Self::Ready(session) => Ok(session),
            Self::Loading(_) => Err(ort::Error::new("the speaker model did not load")),
        }
    }
}

/// ONNX Runtime allows one environment per process, so every model shares it.
fn runtime() -> Result<Environment> {
    static RUNTIME: Mutex<Option<Environment>> = Mutex::new(None);
    let mut shared = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(runtime) = &*shared {
        return Ok(runtime.clone());
    }
    let runtime = ort::init().with_telemetry(false).build()?;
    Ok(shared.insert(runtime).clone())
}

impl Model {
    pub fn load(folder: &Path) -> Result<Self> {
        let runtime = runtime()?;
        let step = Session::builder(&runtime)?
            .with_intra_threads(1)?
            .with_inter_threads(1)?
            .commit_from_file(folder.join("chunk_int8.onnx"))?;
        let enroll = folder.join("enroll.onnx");
        if !enroll.is_file() {
            return Err(ort::Error::new("the speaker model is missing"));
        }
        // The ONNX Runtime that `ort` 2.0.0-rc.15 downloads gets this model wrong when it optimises it: the voice sample
        // then describes a slightly different voice, and a new speaker can stay muted.
        let runtime = runtime.clone();
        let loading = std::thread::spawn(move || {
            Session::builder(&runtime)?
                .with_intra_threads(1)?
                .with_inter_threads(1)?
                .with_optimization_level(GraphOptimizationLevel::Disable)?
                .commit_from_file(enroll)
        });
        Ok(Self {
            enroll: Enroll::Loading(Some(loading)),
            step,
        })
    }
}

/// Passes every voice through until someone has talked for 3 s, then only the main speaker.
///
/// The first to talk may not be the main speaker, and two people may share those 3 s. So it chooses again when a
/// clearly louder voice turns up, and when the chosen one has gone and others do the talking.
pub struct SpeakerLock {
    model: Model,
    rate: usize,
    to_model: Resampler,
    history: History,
    chosen: Option<Chosen>,
    /// Energy of every voice just now, and of the chosen one. Both fade over `MEMORY`.
    heard: f32,
    kept: f32,
    /// Samples given to `to_model` since it started, and the latest samples that have no answer yet.
    received: usize,
    unanswered: VecDeque<f32>,
    // Reused between calls.
    low: Vec<f32>,
    voice: Vec<f32>,
    wide: Vec<f32>,
}

struct Chosen {
    stream: Stream,
    from_model: Resampler,
    /// Samples of the model's answer that cover sound already played.
    skip: usize,
    /// Share of the chosen voice in the output. Rises from 0 to 1 when the lock starts, so there is no click.
    blend: f32,
    /// Energy of the voice sample it was chosen by.
    energy: f32,
    /// Samples of other voices since it was last heard.
    absent: usize,
}

impl SpeakerLock {
    pub fn new(model: Model, rate: usize) -> Self {
        Self {
            model,
            rate,
            to_model: Resampler::new(rate, MODEL_RATE),
            history: History::default(),
            chosen: None,
            heard: 0.0,
            kept: 0.0,
            received: 0,
            unanswered: VecDeque::new(),
            low: Vec::new(),
            voice: Vec::new(),
            wide: Vec::new(),
        }
    }

    pub fn is_locked(&self) -> bool {
        self.chosen.is_some()
    }

    /// Lets every voice through again and looks for a new main speaker.
    pub fn forget(&mut self) {
        // Frames must stay lined up with the start of the stream, so the resampler starts again too.
        self.to_model = Resampler::new(self.rate, MODEL_RATE);
        self.history = History::default();
        self.chosen = None;
        (self.heard, self.kept) = (0.0, 0.0);
        self.received = 0;
    }

    /// Adds to `out` one sample for each sample of `input`, in order. They may come up to `delay` samples late.
    /// `loudness` is the mean square of everything playing, before the voices were isolated.
    pub fn push(&mut self, input: &[f32], loudness: f32, out: &mut Vec<f32>) -> Result<()> {
        self.unanswered.extend(input);
        self.received += input.len();
        self.low.clear();
        self.to_model.push(input, &mut self.low);
        self.history.add(&self.low);
        let fade = (-(self.low.len() as f32) / (MEMORY * MODEL_RATE as f32)).exp();
        self.heard = self.heard * fade + energy(&self.low);

        let audible = AUDIBLE * loudness;
        let Some(chosen) = &mut self.chosen else {
            out.extend(self.unanswered.drain(..));
            if self.history.has_voice(audible) {
                self.kept = self.heard;
                self.choose(self.history.loudest(HISTORY))?;
            }
            return Ok(());
        };
        self.voice.clear();
        chosen
            .stream
            .push(&mut self.model, &self.low, &mut self.voice)?;
        self.kept = self.kept * fade + energy(&self.voice);
        let best = self.history.loudest(HISTORY);
        if best.energy > LOUDER * chosen.energy && best.age >= SETTLED {
            return self.choose(best);
        }
        if self.kept > PRESENT * self.heard {
            chosen.absent = 0;
        } else if energy(&self.low) > audible * self.low.len() as f32 {
            chosen.absent += self.low.len();
        }
        if chosen.absent > ABSENT * MODEL_RATE {
            // Whoever is talking now is the loudest voice of the last few seconds.
            return self.choose(self.history.loudest(ABSENT * MODEL_RATE / FRAME));
        }
        self.answer(out);
        Ok(())
    }

    fn choose(&mut self, best: Loudest) -> Result<()> {
        let mut stream = Stream::new(
            &mut self.model,
            &self.history.sound[best.start..best.start + SAMPLE],
        )?;
        // Play the model what was heard so far. Started mid-sentence, it can take the speaker for background.
        self.voice.clear();
        stream.push(&mut self.model, &self.history.sound, &mut self.voice)?;
        let answered = self.received - self.unanswered.len();
        let mut chosen = Chosen {
            stream,
            from_model: Resampler::new(MODEL_RATE, self.rate),
            skip: answered - self.history.dropped * self.rate / 100,
            blend: 0.0,
            energy: best.energy,
            absent: 0,
        };
        // Nothing here is due yet: `answer` runs again with the next sound.
        self.wide.clear();
        chosen.from_model.push(&self.voice, &mut self.wide);
        self.chosen = Some(chosen);
        self.voice.clear();
        Ok(())
    }

    /// Moves what the model has said into `out`, blended in over 10 ms.
    fn answer(&mut self, out: &mut Vec<f32>) {
        let Some(chosen) = &mut self.chosen else {
            return;
        };
        chosen.from_model.push(&self.voice, &mut self.wide);
        let played = chosen.skip.min(self.wide.len());
        chosen.skip -= played;
        let step = 1.0 / (self.rate as f32 * 0.01);
        let due = self.wide.len() - played;
        for (one, every) in self.wide[played..].iter().zip(self.unanswered.drain(..due)) {
            out.push(every + (one - every) * chosen.blend);
            chosen.blend = (chosen.blend + step).min(1.0);
        }
        self.wide.clear();
    }
}

fn energy(sound: &[f32]) -> f32 {
    sound.iter().map(|s| s * s).sum()
}

/// The last `HISTORY` frames at the model's rate, plus a part of the next one.
#[derive(Default)]
struct History {
    sound: Vec<f32>,
    /// Energy of each whole frame in `sound`.
    power: Vec<f32>,
    /// Frames that were here and are gone.
    dropped: usize,
}

/// The loudest 3 s of some stretch of sound.
struct Loudest {
    /// Where it starts in `History::sound`.
    start: usize,
    energy: f32,
    /// Frames since it ended.
    age: usize,
}

impl History {
    fn add(&mut self, sound: &[f32]) {
        self.sound.extend(sound);
        self.power.extend(
            self.sound[self.power.len() * FRAME..]
                .chunks_exact(FRAME)
                .map(energy),
        );
        let excess = self.power.len().saturating_sub(HISTORY);
        self.sound.drain(..excess * FRAME);
        self.power.drain(..excess);
        self.dropped += excess;
    }

    /// Whether someone has talked for 3 s. `audible` is the least mean square of a voice.
    fn has_voice(&self, audible: f32) -> bool {
        self.power
            .iter()
            .filter(|p| **p > audible * FRAME as f32)
            .count()
            >= SAMPLE / FRAME
    }

    /// The loudest 3 s of the last `frames`. There must be at least 3 s of sound.
    fn loudest(&self, frames: usize) -> Loudest {
        const LENGTH: usize = SAMPLE / FRAME;
        let first = self.power.len().saturating_sub(frames);
        let mut energy: f32 = self.power[first..first + LENGTH].iter().sum();
        let mut best = (energy, first);
        for start in first + 1..=self.power.len() - LENGTH {
            energy += self.power[start + LENGTH - 1] - self.power[start - 1];
            if energy > best.0 {
                best = (energy, start);
            }
        }
        Loudest {
            start: best.1 * FRAME,
            energy: best.0,
            age: self.power.len() - LENGTH - best.1,
        }
    }
}

/// The model running on a live stream, locked to one voice.
struct Stream {
    voice: [DynValue; 3],
    hidden: Vec<f32>,
    cell: Vec<f32>,
    pending: Vec<f32>,
    /// The second half of the last window, waiting for the next one to overlap it.
    tail: [f32; HOP],
    /// One over the summed squared window at each position of a hop.
    level: [f32; HOP],
    skip: usize,
}

impl Stream {
    fn new(model: &mut Model, sample: &[f32]) -> Result<Self> {
        let mut outputs = model
            .enroll
            .get()?
            .run(ort::inputs!["enroll" => TensorRef::from_array_view(([1, SAMPLE], sample))?])?;
        let mut take = |name: &str| {
            outputs
                .remove(name)
                .expect("the voice model has this output")
        };
        let voice = [take("enroll_n"), take("k"), take("v")];
        let window = |i: usize| {
            (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / WINDOW as f64).cos()).powi(2)
        };
        Ok(Self {
            voice,
            hidden: vec![0.0; STATE.iter().product()],
            cell: vec![0.0; STATE.iter().product()],
            // Half a window of silence first, so that the first real sample sits in the middle of a window.
            pending: vec![0.0; HOP],
            tail: [0.0; HOP],
            level: std::array::from_fn(|i| (1.0 / (window(i) + window(i + HOP))) as f32),
            skip: HOP,
        })
    }

    /// Adds the chosen voice to `out`, one sample for each sample in, up to a window late.
    fn push(&mut self, model: &mut Model, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        self.pending.extend(input);
        let mut done = 0;
        while self.pending.len() - done >= WINDOW {
            let windows = (1 + (self.pending.len() - done - WINDOW) / HOP).min(BATCH);
            let sound = &self.pending[done..done + (windows - 1) * HOP + WINDOW];
            let [enroll, key, value] = &self.voice;
            let outputs: SessionOutputs = model.step.run(ort::inputs![
                "wav" => TensorRef::from_array_view(([1, sound.len()], sound))?,
                "enroll_n" => enroll,
                "k" => key,
                "v" => value,
                "h" => TensorRef::from_array_view((STATE, self.hidden.as_slice()))?,
                "c" => TensorRef::from_array_view((STATE, self.cell.as_slice()))?,
            ])?;
            let (_, frames) = outputs["frames"].try_extract_tensor::<f32>()?;
            for frame in frames.chunks_exact(WINDOW) {
                let (now, next) = frame.split_at(HOP);
                let skip = std::mem::take(&mut self.skip);
                out.extend((skip..HOP).map(|i| (self.tail[i] + now[i]) * self.level[i] * GAIN));
                self.tail.copy_from_slice(next);
            }
            let (hidden, cell) = (
                outputs["h_out"].try_extract_tensor::<f32>()?.1,
                outputs["c_out"].try_extract_tensor::<f32>()?.1,
            );
            self.hidden.copy_from_slice(hidden);
            self.cell.copy_from_slice(cell);
            done += windows * HOP;
        }
        self.pending.drain(..done);
        Ok(())
    }
}

/// Changes the sample rate of a live stream. Output sample `i` sits at input time `i * from / to`, so nothing shifts;
/// it only waits for the `half` input samples that follow each one.
struct Resampler {
    up: usize,
    down: usize,
    half: usize,
    /// `2 * half` filter weights for each of the `up` positions between two input samples.
    bank: Vec<f32>,
    held: Vec<f32>,
    /// Input position of `held[0]`.
    start: i64,
    /// Output samples so far.
    sent: i64,
}

impl Resampler {
    /// Zero crossings of the filter on each side. Fewer let treble fold back as noise, more add delay.
    const ZEROS: usize = 24;

    fn new(from: usize, to: usize) -> Self {
        let (mut a, mut b) = (from, to);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let (up, down) = (to / a, from / a);
        let band = (to as f64 / from as f64).min(1.0);
        let half = (Self::ZEROS as f64 / band).ceil() as usize;
        let mut bank = Vec::with_capacity(up * 2 * half);
        for phase in 0..up {
            let row: Vec<f64> = (0..2 * half)
                .map(|i| {
                    let t = i as f64 + 1.0 - half as f64 - phase as f64 / up as f64;
                    let x = std::f64::consts::PI * 0.95 * band * t;
                    let sinc = if x == 0.0 { 1.0 } else { x.sin() / x };
                    sinc * bessel_i0(8.0 * (1.0 - (t / half as f64).powi(2)).max(0.0).sqrt())
                })
                .collect();
            let sum: f64 = row.iter().sum();
            bank.extend(row.iter().map(|w| (w / sum) as f32));
        }
        Self {
            up,
            down,
            half,
            bank,
            held: vec![0.0; half - 1],
            start: 1 - half as i64,
            sent: 0,
        }
    }

    fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.held.extend(input);
        let (up, down, half) = (self.up as i64, self.down as i64, self.half as i64);
        let ready = self.start + self.held.len() as i64 - half;
        while self.sent * down < ready * up {
            let position = self.sent * down;
            let first = (position.div_euclid(up) + 1 - half - self.start) as usize;
            let row = position.rem_euclid(up) as usize * 2 * self.half;
            let sound = &self.held[first..first + 2 * self.half];
            out.push(
                sound
                    .iter()
                    .zip(&self.bank[row..])
                    .map(|(s, w)| s * w)
                    .sum(),
            );
            self.sent += 1;
        }
        let unused = ((self.sent * down).div_euclid(up) + 1 - half - self.start).max(0) as usize;
        self.held.drain(..unused);
        self.start += unused as i64;
    }
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..40 {
        term *= (x / 2.0 / k as f64).powi(2);
        sum += term;
    }
    sum
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    use super::*;

    fn tone(rate: usize, seconds: f64) -> Vec<f32> {
        (0..(rate as f64 * seconds) as usize)
            .map(|i| (i as f64 * 440.0 * std::f64::consts::TAU / rate as f64).sin() as f32)
            .collect()
    }

    /// Down to the model's rate and back must return the same sound at the same place, at every rate a Mac output uses.
    #[test]
    fn resampling_there_and_back_neither_shifts_nor_changes_sound() {
        for rate in [44_100, 48_000, 88_200, 96_000] {
            let (mut down, mut up) = (
                Resampler::new(rate, MODEL_RATE),
                Resampler::new(MODEL_RATE, rate),
            );
            let sound = tone(rate, 0.5);
            let mut back = Vec::new();
            for block in sound.chunks(512) {
                let mut low = Vec::new();
                down.push(block, &mut low);
                up.push(&low, &mut back);
            }
            let held_back = sound.len() - back.len();
            assert!(
                held_back <= 2 * Resampler::ZEROS * rate / MODEL_RATE + 2,
                "{rate}: held back {held_back}"
            );
            let settled = rate / 100;
            let worst = back
                .iter()
                .zip(&sound)
                .skip(settled)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(worst < 0.002, "{rate}: off by {worst}");
        }
    }

    #[test]
    fn a_voice_sample_is_the_loudest_three_seconds_once_someone_has_talked_that_long() {
        let mut history = History::default();
        history.add(&vec![0.0; 4 * MODEL_RATE]);
        assert!(!history.has_voice(1e-5), "silence is not a voice");
        history.add(
            &tone(MODEL_RATE, 2.0)
                .iter()
                .map(|s| s * 0.05)
                .collect::<Vec<_>>(),
        );
        assert!(!history.has_voice(1e-5), "two seconds are not enough");
        history.add(
            &tone(MODEL_RATE, 3.0)
                .iter()
                .map(|s| s * 0.3)
                .collect::<Vec<_>>(),
        );
        history.add(&vec![0.0; MODEL_RATE]);
        assert!(history.has_voice(1e-5));
        let best = history.loudest(HISTORY);
        assert_eq!(
            (best.start, best.age),
            (6 * MODEL_RATE, 100),
            "should be exactly the loud part"
        );
    }

    /// The audio thread counts on this: an answer for every sample, in order, never later than `delay`.
    #[test]
    fn every_sample_is_answered_in_time_even_after_choosing_again() {
        let rate = 48_000;
        let model = Model::load(Path::new("models")).expect("run scripts/fetch-models.sh first");
        let mut lock = SpeakerLock::new(model, rate);
        let (mut sent, mut answers) = (0, Vec::new());
        for round in 0..2 {
            for block in tone(rate, 4.5).chunks(128) {
                let voice: Vec<f32> = block.iter().map(|s| s * 0.1).collect();
                lock.push(&voice, 0.005, &mut answers).unwrap();
                sent += block.len();
                let late = sent - answers.len();
                assert!(late <= delay(rate), "round {round}: {late} samples late");
            }
            assert!(
                lock.is_locked(),
                "round {round}: four seconds of sound should be enough to choose"
            );
            lock.forget();
        }
    }

    /// Someone reading aloud, from macOS's own voices, at a steady loudness.
    fn reading(voice: &str, seconds: usize, level: f32) -> Vec<f32> {
        static FILES: AtomicUsize = AtomicUsize::new(0); // tests run at the same time
        let name = format!(
            "vaccuum-bg-test-{}-{}.wav",
            std::process::id(),
            FILES.fetch_add(1, Relaxed)
        );
        let file = std::env::temp_dir().join(name);
        let text = "The harbour was quiet that morning, and nobody expected the letter to arrive before noon. "
            .repeat(6);
        let said = std::process::Command::new("say")
            .args([
                "-v",
                voice,
                "--file-format=WAVE",
                "--data-format=LEF32@48000",
                "-o",
            ])
            .arg(&file)
            .arg(text)
            .status();
        assert!(
            said.is_ok_and(|s| s.success()),
            "could not read with {voice}"
        );
        let sound: Vec<f32> = hound::WavReader::open(&file)
            .unwrap()
            .samples::<f32>()
            .map(|s| s.unwrap())
            .collect();
        std::fs::remove_file(&file).unwrap();
        let sound = &sound[..seconds * 48_000];
        let loudness = (energy(sound) / sound.len() as f32).sqrt();
        sound.iter().map(|s| s / loudness * level).collect()
    }

    /// Energy of what comes out for `span` (in seconds), as a share of what went in.
    fn kept(sound: &[f32], span: std::ops::Range<usize>) -> f32 {
        let mut lock = SpeakerLock::new(Model::load(Path::new("models")).unwrap(), 48_000);
        let mut out = Vec::new();
        for block in sound.chunks(512) {
            lock.push(block, 0.01, &mut out).unwrap();
        }
        let span = span.start * 48_000..span.end * 48_000;
        energy(&out[span.clone()]) / energy(&sound[span])
    }

    #[test]
    fn a_new_speaker_is_let_through_once_the_first_has_gone() {
        let mut sound = reading("Daniel", 8, 0.1);
        sound.extend(reading("Karen", 16, 0.06));
        assert!(kept(&sound, 5..8) > 0.5, "the first speaker was lost");
        assert!(
            kept(&sound, 19..23) > 0.5,
            "the second speaker is still muted after 11 seconds"
        );
    }

    #[test]
    fn a_short_interruption_is_muted_and_the_main_speaker_stays() {
        let mut sound = reading("Daniel", 10, 0.1);
        sound.extend(reading("Karen", 3, 0.06));
        sound.extend(reading("Daniel", 6, 0.1));
        assert!(kept(&sound, 11..13) < 0.05, "the interruption came through");
        assert!(kept(&sound, 14..18) > 0.5, "the main speaker was lost");
    }
}

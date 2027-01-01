//! The VoxLock Attunz model. Given three seconds of a voice, it keeps that voice and drops everyone else's.

use std::mem;
use std::path::Path;

use ort::session::{Session, SessionOutputs};
use ort::value::{DynValue, TensorRef};

use crate::onnx;

/// It hears one channel at 16 kHz, in 32 ms windows that start every 16 ms.
pub const RATE: usize = 16_000;
pub const WINDOW: usize = 512;
const HOP: usize = 256;
/// The first 6 ms of every step come from the window before alone. The next one has hardly begun there: it changes the sound by
/// less than a hundredth. So they need not wait for it.
pub const SOONER: usize = RATE * 6 / 1000;
/// The voice sample it is told to keep: exactly 3 s.
pub const SAMPLE: usize = 3 * RATE;
/// Its memory between windows: layers, frequency bands, features.
const STATE: [usize; 3] = [4, 32, 128];
/// It returns the voice at about -2 times its level, because it was trained to ignore level.
const GAIN: f32 = -0.5;
/// Most windows to run at once when catching up. More are hardly faster, but take 200 MB of memory.
const BATCH: usize = 16;

pub type Result<T> = std::result::Result<T, ort::Error>;

/// The part that turns a voice sample into a description of the voice.
pub struct Enroll(Session);

impl Enroll {
    pub fn load(folder: &Path) -> Result<Self> {
        session(folder, "enroll.onnx").map(Self)
    }
}

/// The part that takes a described voice out of live sound.
pub struct Step(Session);

impl Step {
    pub fn load(folder: &Path) -> Result<Self> {
        session(folder, "chunk_int8.onnx").map(Self)
    }
}

fn session(folder: &Path, name: &str) -> Result<Session> {
    onnx::session()?.commit_from_file(folder.join(name))
}

/// One voice being taken out of live sound.
pub struct Stream {
    voice: [DynValue; 3],
    hidden: Vec<f32>,
    cell: Vec<f32>,
    pending: Vec<f32>,
    /// The second half of the last window, waiting for the next one to overlap it.
    tail: [f32; HOP],
    /// One over the summed squared window at each position of a hop, and over that of the earlier window alone.
    level: [f32; HOP],
    alone: [f32; SOONER],
    skip: usize,
}

impl Stream {
    pub fn new(enroll: &mut Enroll, sample: &[f32]) -> Result<Self> {
        let mut outputs = enroll
            .0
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
            alone: std::array::from_fn(|i| (1.0 / window(i + HOP)) as f32),
            skip: HOP - SOONER,
        })
    }

    /// Adds the chosen voice to `out`, one sample for each sample in, up to a window late.
    pub fn push(&mut self, step: &mut Step, input: &[f32], out: &mut Vec<f32>) -> Result<()> {
        self.pending.extend(input);
        let mut done = 0;
        while self.pending.len() - done >= WINDOW {
            let windows = (1 + (self.pending.len() - done - WINDOW) / HOP).min(BATCH);
            let sound = &self.pending[done..done + (windows - 1) * HOP + WINDOW];
            let [enroll, key, value] = &self.voice;
            let outputs: SessionOutputs = step.0.run(ort::inputs![
                "wav" => TensorRef::from_array_view(([1, sound.len()], sound))?,
                "enroll_n" => enroll,
                "k" => key,
                "v" => value,
                "h" => TensorRef::from_array_view((STATE, self.hidden.as_slice()))?,
                "c" => TensorRef::from_array_view((STATE, self.cell.as_slice()))?,
            ])?;
            let (_, frames) = outputs["frames"].try_extract_tensor::<f32>()?;
            for frame in frames.as_chunks::<WINDOW>().0 {
                let (now, next) = frame.split_at(HOP);
                let both = (SOONER..HOP).map(|i| (self.tail[i] + now[i]) * self.level[i]);
                let alone = next.iter().zip(&self.alone).map(|(s, level)| s * level);
                let ready = both.chain(alone).skip(mem::take(&mut self.skip));
                out.extend(ready.map(|sample| sample * GAIN));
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

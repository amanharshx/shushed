//! DPDFNet2 by Ceva, a neural network that takes everything but voices out of sound.
//!
//! The network only decides. For every 10 ms it says how much of each frequency to keep, and how to put the low
//! frequencies together from five frames in a row. Carrying that out is the job of this file. Ceva's own program waits for
//! four more frames first. This one waits for two, which takes 20 ms off the delay and less than 0.1 dB off the quality.

use std::path::Path;
use std::sync::Arc;

use ort::session::Session;
use ort::value::TensorRef;
use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::engine::AnyError;
use crate::{network, onnx};

/// The sample rate it was trained for. It knows no other.
pub const RATE: usize = 48_000;
/// It gets and gives 10 ms at a time, and looks at frames of 20 ms.
pub const HOP: usize = 480;
pub const FRAME: usize = 2 * HOP;
/// How many samples the voice in an answer trails the sound that was given for it.
pub const DELAY: usize = 3 * HOP;
/// The frequencies of a frame. The lowest, up to 4.8 kHz, are put together from several frames.
const BINS: usize = HOP + 1;
const LOW: usize = 96;
const TAPS: usize = 5;
/// Of the last five frames, the one that is finished next. Two later ones are known then.
const MIDDLE: usize = TAPS / 2;

/// A frame without a sample above this is silent: -80 dB.
const SILENCE: f32 = 1e-4;
/// What the network hears instead of silence: -90 dB. After a while of real silence it takes the next voice for noise.
const HISS: f32 = 3.2e-5;
/// So many silent frames later it rests until there is sound again. That is 10 s.
const PATIENCE: usize = 1000;

/// Two results inside the network that its file does not hand out by itself.
const GAINS: &str = "/model/mask/Unsqueeze_output_0";
const FILTER: &str = "/model/df_op/coefs_buffer/Transpose_output_0";

/// 10 ms of voice, and then how it ends if nothing follows: another 10 ms in which it fades out.
pub type Answer = [f32; FRAME];
type Spectrum = Vec<Complex32>;

pub struct Network {
    /// How long an answer may take live, in samples. The sound waits for that long.
    pub time: usize,
    session: Session,
    /// What the network remembers from one frame to the next.
    memory: Vec<f32>,
    input: Vec<f32>,
    hiss: Vec<Spectrum>,
    /// Silent frames in a row, up to now.
    silent: usize,
    fourier: Fourier,
    /// The 10 ms of sound that came last.
    before: [f32; HOP],
    /// The last frames and the last gains, the newest at the end.
    frames: [Spectrum; TAPS],
    gains: [Vec<f32>; MIDDLE + 1],
    filter: Vec<Complex32>,
    /// How the last answer ends. The next one is added to it.
    end: [f32; HOP],
}

impl Network {
    pub fn load(folder: &Path) -> Result<Self, AnyError> {
        let mut file = std::fs::read(folder.join("dpdfnet2_48khz_hr.onnx"))?;
        hand_out(&mut file, GAINS);
        hand_out(&mut file, FILTER);
        let session = onnx::session()?.commit_from_memory(&file)?;
        let memory = {
            let notes = session.metadata()?;
            let note = |key: &str| {
                let missing = || format!("the voice network does not say its {key}");
                notes.custom(key).ok_or_else(missing)
            };
            let mut memory = Vec::new();
            for key in ["erb_norm_init", "spec_norm_init"] {
                for number in note(key)?.split(',') {
                    memory.push(number.trim().parse::<f32>()?);
                }
            }
            memory.resize(note("state_size")?.trim().parse()?, 0.0);
            memory
        };
        let mut fourier = Fourier::new();
        Ok(Self {
            time: network::TIMES[0],
            session,
            memory,
            input: vec![0.0; 2 * BINS],
            hiss: hiss(&mut fourier),
            silent: 0,
            fourier,
            before: [0.0; HOP],
            frames: std::array::from_fn(|_| vec![Complex32::ZERO; BINS]),
            gains: std::array::from_fn(|_| vec![0.0; BINS]),
            filter: vec![Complex32::ZERO; TAPS * LOW],
            end: [0.0; HOP],
        })
    }

    /// Takes the next 10 ms of sound. The voice in the answer is `DELAY` samples older.
    pub fn push(&mut self, sound: &[f32; HOP], answer: &mut Answer) -> ort::Result<()> {
        let frame = &mut self.fourier.frame;
        frame[..HOP].copy_from_slice(&self.before);
        frame[HOP..].copy_from_slice(sound);
        self.before = *sound;
        let silent = frame.iter().all(|sample| sample.abs() < SILENCE);
        self.silent = if silent { self.silent + 1 } else { 0 };
        self.frames.rotate_left(1);
        self.fourier.forward(&mut self.frames[TAPS - 1]);
        // While it rests, its last decision stays, and so does its memory.
        if self.silent <= PATIENCE {
            self.decide()?;
        }
        self.carry_out(answer);
        Ok(())
    }

    /// Asks the network about the newest frame.
    fn decide(&mut self) -> ort::Result<()> {
        let heard = match self.silent {
            0 => &self.frames[TAPS - 1],
            silent => &self.hiss[silent % self.hiss.len()],
        };
        for (pair, bin) in self.input.as_chunks_mut().0.iter_mut().zip(heard) {
            *pair = [bin.re, bin.im];
        }
        let outputs = self.session.run(ort::inputs![
            "spec" => TensorRef::from_array_view(([1, 1, BINS, 2], self.input.as_slice()))?,
            "state_in" => TensorRef::from_array_view(([self.memory.len()], self.memory.as_slice()))?,
        ])?;
        self.gains.rotate_left(1);
        self.gains[MIDDLE].copy_from_slice(outputs[GAINS].try_extract_tensor()?.1);
        let filter = outputs[FILTER].try_extract_tensor::<f32>()?.1;
        for (bin, pair) in self.filter.iter_mut().zip(filter.as_chunks().0) {
            let [re, im] = *pair;
            *bin = Complex32::new(re, im);
        }
        self.memory
            .copy_from_slice(outputs["state_out"].try_extract_tensor()?.1);
        Ok(())
    }

    /// Finishes the frame in the middle. Its gains are the newest there are. The two frames after it have none of their own
    /// yet, so the filter uses them with the same ones.
    fn carry_out(&mut self, answer: &mut Answer) {
        let Self { frames, gains, .. } = self;
        let cleaned = &mut self.fourier.spectrum;
        for (bin, clean) in cleaned.iter_mut().enumerate() {
            *clean = if bin < LOW {
                let taps = self.filter[bin..].iter().step_by(LOW).enumerate();
                taps.map(|(tap, turn)| frames[tap][bin] * gains[tap.min(MIDDLE)][bin] * turn)
                    .sum()
            } else {
                frames[MIDDLE][bin] * gains[MIDDLE][bin]
            };
        }
        self.fourier.back();
        let (now, end) = self.fourier.frame.split_at(HOP);
        for (at, sample) in answer[..HOP].iter_mut().enumerate() {
            // Given garbage, it can answer with a bang.
            *sample = (self.end[at] + now[at]).clamp(-1.0, 1.0);
        }
        answer[HOP..].copy_from_slice(end);
        self.end.copy_from_slice(end);
    }
}

/// Makes a network file name one more of its inner results as an output. The file is a list of fields, and its format
/// allows more of them at the end: here a graph (7) with an output (12), which has a name (1) and a type (2).
fn hand_out(file: &mut Vec<u8>, name: &str) {
    const FLOATS: [u8; 6] = [0x12, 4, 0x0A, 2, 0x08, 1];
    let (name, kind) = (name.as_bytes(), &FLOATS);
    let output = 2 + name.len() + kind.len();
    file.extend([0x3A, output as u8 + 2, 0x62, output as u8]);
    file.extend([0x0A, name.len() as u8]);
    file.extend(name);
    file.extend(kind);
}

/// A second of hiss, as the network hears it.
fn hiss(fourier: &mut Fourier) -> Vec<Spectrum> {
    let mut state = 1u32;
    let mut sample = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        // Evenly spread numbers up to 1 have a loudness of one over the root of 3.
        ((state >> 16) as f32 / 32_768.0 - 1.0) * HISS * 3f32.sqrt()
    };
    let sound: Vec<f32> = (0..RATE + HOP).map(|_| sample()).collect();
    let frames = sound.windows(FRAME).step_by(HOP);
    frames
        .map(|frame| {
            let mut spectrum = vec![Complex32::ZERO; BINS];
            fourier.frame.copy_from_slice(frame);
            fourier.forward(&mut spectrum);
            spectrum
        })
        .collect()
}

/// From a frame of sound to its frequencies and back.
struct Fourier {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    window: [f32; FRAME],
    /// What goes in and what comes out.
    frame: Vec<f32>,
    spectrum: Spectrum,
    scratch: Spectrum,
}

impl Fourier {
    fn new() -> Self {
        let mut planner = RealFftPlanner::new();
        let forward = planner.plan_fft_forward(FRAME);
        let inverse = planner.plan_fft_inverse(FRAME);
        let most = forward.get_scratch_len().max(inverse.get_scratch_len());
        Self {
            forward,
            inverse,
            window: window(),
            frame: vec![0.0; FRAME],
            spectrum: vec![Complex32::ZERO; BINS],
            scratch: vec![Complex32::ZERO; most],
        }
    }

    /// The frequencies of `frame`, which is used up.
    fn forward(&mut self, spectrum: &mut Spectrum) {
        for (sample, window) in self.frame.iter_mut().zip(&self.window) {
            *sample *= window;
        }
        self.forward
            .process_with_scratch(&mut self.frame, spectrum, &mut self.scratch)
            .expect("the sizes are fixed");
    }

    /// Turns `spectrum`, which is used up, into the sound in `frame`, ready to be added to its neighbours.
    fn back(&mut self) {
        // These two have no phase.
        self.spectrum[0].im = 0.0;
        self.spectrum[BINS - 1].im = 0.0;
        self.inverse
            .process_with_scratch(&mut self.spectrum, &mut self.frame, &mut self.scratch)
            .expect("the sizes are fixed");
        for (sample, window) in self.frame.iter_mut().zip(&self.window) {
            *sample *= window / FRAME as f32;
        }
    }
}

/// How a frame fades in and out. Squared, a frame that fades out and the next one that fades in add up to 1.
pub fn window() -> [f32; FRAME] {
    use std::f64::consts::FRAC_PI_2;
    std::array::from_fn(|at| {
        let rise = (FRAC_PI_2 * (at as f64 + 0.5) / HOP as f64).sin();
        (FRAC_PI_2 * rise * rise).sin() as f32
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selftest::shift;
    use crate::testing::{chord, reading};

    fn clean(network: &mut Network, sound: &[f32]) -> Vec<f32> {
        let mut answer = [0.0; FRAME];
        let blocks = sound.as_chunks().0;
        let answers = blocks.iter().flat_map(|block| {
            network.push(block, &mut answer).unwrap();
            answer[..HOP].to_vec()
        });
        answers.collect()
    }

    fn network() -> Network {
        Network::load(Path::new("models")).expect("run scripts/fetch-models.sh first")
    }

    fn power(sound: &[f32]) -> f32 {
        sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32
    }

    #[test]
    fn a_voice_stays_as_it_is_and_music_goes() {
        let (voice, music) = (reading("Daniel", 10, 0.05), chord(10 * RATE));
        let both: Vec<f32> = voice.iter().zip(&music).map(|(v, m)| v + m).collect();
        let heard = clean(&mut network(), &both);
        assert_eq!(shift(&voice, &heard, RATE), Some(DELAY));
        let wrong: Vec<f32> = heard[DELAY..]
            .iter()
            .zip(&voice)
            .map(|(h, v)| h - v)
            .collect();
        let settled = 2 * RATE..wrong.len();
        let (left, asked) = (power(&wrong[settled.clone()]), power(&voice[settled]));
        assert!(left < asked / 8.0, "{left} of {asked} is wrong");
    }

    #[test]
    fn a_voice_is_heard_from_its_first_word_after_a_long_silence() {
        let voice = reading("Karen", 4, 0.05);
        let mut network = network();
        clean(&mut network, &reading("Daniel", 4, 0.05));
        for seconds in [1, 15] {
            clean(&mut network, &vec![0.0; seconds * RATE]);
            let heard = clean(&mut network, &voice);
            let first = voice.iter().position(|s| s.abs() > 0.02).unwrap();
            let (said, heard) = (
                &voice[first..][..RATE / 2],
                &heard[first + DELAY..][..RATE / 2],
            );
            let kept = power(heard) / power(said);
            assert!(kept > 0.5, "{kept} is left after {seconds} s of silence");
        }
    }

    #[test]
    fn silence_stays_silent() {
        let mut network = network();
        clean(&mut network, &reading("Daniel", 2, 0.05));
        let heard = clean(&mut network, &vec![0.0; 12 * RATE]);
        // The filter puts the low frequencies of a frame together from the two before it, too.
        let over = DELAY + 2 * FRAME;
        assert!(heard[over..].iter().all(|sample| *sample == 0.0));
    }
}

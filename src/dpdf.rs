//! DPDFNet8 by Ceva, a neural network that takes everything but voices out of sound.
//!
//! The network only decides. For every frame of 20 ms it says how much of each frequency to keep, and how to put the low
//! frequencies together from five frames in a row. Carrying that out is the job of this file.
//!
//! It decides about a frame when it has heard the two after it. Frames overlap by half, so half of the next one is always
//! known. On a fast Mac this file waits for one later frame only, guesses the other half of the second, and asks the
//! network again. Then the network forgets the guess. That takes 10 ms off the delay and 0.2 dB off the quality.

use std::ffi::{c_int, c_uint, c_void};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::sync::Arc;

use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::cover::Cover;
use crate::engine::AnyError;
use crate::network::{PACES, Pace};

/// The sample rate it was trained for. It knows no other.
pub const RATE: usize = 48_000;
/// It gets and gives 10 ms at a time, and looks at frames of 20 ms.
pub const HOP: usize = 480;
pub const FRAME: usize = 2 * HOP;
/// The frequencies of a frame, 50 Hz apart. The lowest, up to 4.8 kHz, are put together from several frames.
const BINS: usize = HOP + 1;
const LOW: usize = 96;
const TAPS: usize = 5;
/// Of those frames, the one that is finished.
const MIDDLE: usize = TAPS / 2;
/// The frames that are kept: six older ones, the newest, and a guess of the next.
const KEPT: usize = NEWEST + 2;
const NEWEST: usize = 6;

/// A frame without a sample above this is silent: -80 dB.
const SILENCE: f32 = 1e-4;
/// What the network hears instead of silence: -90 dB. After a while of real silence it takes the next voice for noise.
const HISS: f32 = 3.2e-5;
/// So many silent frames later it rests until there is sound again. That is 10 s.
const PATIENCE: usize = 1000;
/// 10 kHz. A telephone and a poor recording have nothing above it. The network has never heard such voices, and takes them
/// for noise. So it hears a hiss with them, 35 dB below the loudest sound. Nobody else hears it.
const HIGHS: usize = 200;
const WITH_HISS: f32 = 3e-4;
/// Nothing means 70 dB less than the whole sound, or only the rounding of 16-bit sound.
const NOTHING: (f32, f32) = (1e-7, 2e-5);
/// After so many quiet frames, which is a second, the network needs a moment to notice a voice. Quiet is below -60 dB.
const QUIET: (usize, f32) = (100, 1e-6 * FULL);
/// So many frames long it then gets the benefit of the doubt: what it takes out counts a third, in dB. A voice is heard from
/// its first sound, and music stays 30 dB down even in that moment.
const DOUBTS: usize = 12;
/// The power of a frame with a mean square of one.
pub const FULL: f32 = (HOP * HOP) as f32;

/// 10 ms of voice, then a guess of the next 10 ms, and then how that ends if nothing follows.
pub type Answer = [f32; 3 * HOP];
pub type Spectrum = Vec<Complex32>;

pub struct Network {
    pub pace: Pace,
    decider: Decider,
    /// What the network remembers, and a copy of it that it may spoil with a guess.
    memory: Vec<f32>,
    trial: Vec<f32>,
    /// What it hears of a frame.
    heard: Spectrum,
    hiss: Vec<Spectrum>,
    /// Frames so far, and the silent ones in a row, up to now.
    count: usize,
    silent: usize,
    /// How strong the strongest frame was lately, and the highs in it.
    loudest: f32,
    highs: f32,
    forwards: Forwards,
    back: Back,
    /// The last 20 ms of sound.
    sound: [f32; FRAME],
    frames: [Spectrum; KEPT],
    /// The gains for the last three frames the network has decided about, and the one after them if it had to guess.
    gains: [Vec<f32>; MIDDLE + 2],
    filter: Vec<Complex32>,
    /// Plays where the network takes a voice for noise.
    cover: Option<Cover>,
    /// Quiet frames in a row, up to now, and frames for which the network still gets the benefit of the doubt.
    quiet: usize,
    doubts: usize,
    /// How strong the network's voice was in the last frames, the newest at the end.
    powers: [f32; NEWEST],
    /// How the last answer ends. The next one is added to it.
    end: [f32; HOP],
}

impl Network {
    pub fn load(folder: &Path) -> Result<Self, AnyError> {
        let decider = Decider::load(&folder.join("dpdfnet8_48khz_hr.f32"))?;
        let memory = Decider::memory();
        let mut plans = RealFftPlanner::new();
        let mut forwards = Forwards::new(&mut plans);
        let silence = || vec![Complex32::ZERO; BINS];
        Ok(Self {
            pace: PACES[0],
            decider,
            trial: memory.clone(),
            memory,
            heard: silence(),
            hiss: hiss(&mut forwards),
            count: 0,
            silent: 0,
            loudest: 0.0,
            highs: 0.0,
            forwards,
            back: Back::new(&mut plans),
            sound: [0.0; FRAME],
            frames: std::array::from_fn(|_| silence()),
            gains: std::array::from_fn(|_| vec![0.0; BINS]),
            filter: vec![Complex32::ZERO; TAPS * LOW],
            // Without it, the network only makes more mistakes.
            cover: Cover::new().ok(),
            quiet: QUIET.0,
            doubts: 0,
            powers: [0.0; NEWEST],
            end: [0.0; HOP],
        })
    }

    /// Takes the next 10 ms of sound. The voice in the answer is `pace.delay()` samples older.
    pub fn push(&mut self, sound: &[f32; HOP], answer: &mut Answer) {
        if let Some(cover) = &mut self.cover {
            cover.listen(sound);
        }
        self.sound.copy_within(HOP.., 0);
        self.sound[HOP..].copy_from_slice(sound);
        self.frames[..=NEWEST].rotate_left(1);
        self.forwards.turn(&self.sound, &mut self.frames[NEWEST]);
        self.count += 1;
        let silent = self.sound.iter().all(|sample| sample.abs() < SILENCE);
        self.silent = if silent { self.silent + 1 } else { 0 };
        let newest = &self.frames[NEWEST];
        // A loud sound is forgotten after three seconds, and highs after half a second: a poor recording has a few, too.
        self.loudest = power(newest).max(self.loudest * 0.9967);
        self.highs = power(&newest[HIGHS..]).max(self.highs * 0.98);
        // While the network rests, its last decision stays, and so does its memory.
        if self.silent <= PATIENCE {
            self.decide();
        }
        self.carry_out(answer);
    }

    /// Asks the network about the newest frame, and if it has to hurry, about a guess of the next one, too.
    fn decide(&mut self) {
        self.gains[..=MIDDLE].rotate_left(1);
        self.listen(NEWEST);
        let gains = &mut self.gains[MIDDLE];
        self.decider
            .decide(&self.heard, &mut self.memory, gains, &mut self.filter);
        if self.pace.later == 1 {
            let mut next = [0.0; FRAME];
            next[..HOP].copy_from_slice(&self.sound[HOP..]);
            next[HOP..].copy_from_slice(&go_on(&self.sound));
            self.forwards.turn(&next, &mut self.frames[NEWEST + 1]);
            self.listen(NEWEST + 1);
            self.trial.copy_from_slice(&self.memory);
            let gains = &mut self.gains[MIDDLE + 1];
            self.decider
                .decide(&self.heard, &mut self.trial, gains, &mut self.filter);
        }
    }

    /// Puts together what the network hears of a frame.
    fn listen(&mut self, frame: usize) {
        let nothing = (self.loudest * NOTHING.0).max(NOTHING.1);
        let share = if self.silent > 0 {
            1.0
        } else if self.highs < nothing {
            (WITH_HISS * self.loudest / FULL).sqrt() / HISS
        } else {
            0.0
        };
        let hiss = &self.hiss[(self.count + frame) % self.hiss.len()];
        let both = self.frames[frame].iter().zip(hiss);
        for (heard, (frame, hiss)) in self.heard.iter_mut().zip(both) {
            *heard = frame + hiss * share;
        }
    }

    /// Finishes the next frame.
    fn carry_out(&mut self, answer: &mut Answer) {
        let Self {
            pace, back, filter, ..
        } = self;
        let guessed = MIDDLE - pace.later;
        let frames = &self.frames[NEWEST + guessed + 1 - TAPS..][..TAPS];
        let gains = &self.gains[guessed..];
        // What the decision makes of one frequency in the finished frame, or in the one after it. The gains for later frames are
        // not decided yet, so they get the same, and a frame that is not known yet adds nothing.
        let decided = |bin: usize, after: usize| -> Complex32 {
            let gain = |tap: usize| gains[(tap + after).min(MIDDLE)][bin];
            if bin < LOW {
                let taps = filter[bin..].iter().step_by(LOW).enumerate();
                taps.zip(&frames[after..])
                    .map(|((tap, turn), frame)| frame[bin] * gain(tap) * turn)
                    .sum()
            } else {
                frames[MIDDLE + after][bin] * gain(MIDDLE)
            }
        };
        for (bin, clean) in back.spectrum.iter_mut().enumerate() {
            *clean = decided(bin, 0);
        }
        self.powers.rotate_left(1);
        self.powers[NEWEST - 1] = power(&back.spectrum);
        // The newest frame that Apple's filter has finished shows whether the network can be trusted.
        let covers = self.cover.as_mut().and_then(|cover| {
            let original = &self.frames[NEWEST - cover.behind];
            let network = self.powers[NEWEST - 1 + pace.later - cover.behind];
            cover.judge(original, network, &mut self.forwards)
        });
        if power(&frames[MIDDLE]) < QUIET.1 {
            self.quiet += 1;
        } else if std::mem::take(&mut self.quiet) >= QUIET.0 {
            self.doubts = DOUBTS;
        }
        if let Some(gains) = covers {
            let original = frames[MIDDLE].iter().zip(gains);
            for (clean, (frame, gain)) in back.spectrum.iter_mut().zip(original) {
                *clean = frame * gain;
            }
        } else if self.doubts > 0 {
            for (clean, frame) in back.spectrum.iter_mut().zip(&frames[MIDDLE]) {
                let share = (clean.norm_sqr() / frame.norm_sqr().max(1e-12)).sqrt();
                if share > 0.0 && share < 1.0 {
                    *clean *= share.cbrt() / share;
                }
            }
        }
        self.doubts = self.doubts.saturating_sub(1);
        let (now, end) = back.turn().split_at(HOP);
        for (at, sample) in answer[..HOP].iter_mut().enumerate() {
            *sample = self.end[at] + now[at];
        }
        self.end.copy_from_slice(end);
        // The frame after it, as if the decision stayed the same.
        for (bin, clean) in back.spectrum.iter_mut().enumerate() {
            *clean = match covers {
                Some(gains) => frames[MIDDLE + 1][bin] * gains[bin],
                None => decided(bin, 1),
            };
        }
        answer[HOP..].copy_from_slice(back.turn());
        for (sample, end) in answer[HOP..].iter_mut().zip(&self.end) {
            *sample += end;
        }
        // Given garbage, the network can answer with a bang.
        answer
            .iter_mut()
            .for_each(|sample| *sample = sample.clamp(-1.0, 1.0));
    }
}

/// The strength of a frame.
pub fn power(spectrum: &[Complex32]) -> f32 {
    spectrum.iter().map(|bin| bin.norm_sqr()).sum()
}

/// The next 10 ms of a sound, if it goes on as in the last 20: every sample follows from the 32 before it. The method is
/// Burg's.
fn go_on(sound: &[f32; FRAME]) -> [f32; HOP] {
    const ORDER: usize = 32;
    let mut follows = [0.0f64; ORDER + 1];
    follows[0] = 1.0;
    // What is left of the sound after it has been predicted forwards and backwards.
    let mut forwards = sound.map(f64::from);
    let mut backwards = forwards;
    for order in 1..=ORDER {
        let (ahead, back) = (&mut forwards[order..], &mut backwards[..FRAME - order]);
        let (mut common, mut all) = (0.0, 1e-20);
        for (a, b) in ahead.iter().zip(&*back) {
            common += a * b;
            all += a * a + b * b;
        }
        let share = -2.0 * common / all;
        for (a, b) in ahead.iter_mut().zip(back) {
            (*a, *b) = (*a + share * *b, *b + share * *a);
        }
        let before = follows;
        for at in 0..=order {
            follows[at] = before[at] + share * before[order - at];
        }
    }
    let mut line = [0.0f64; ORDER + HOP];
    for (known, sample) in line.iter_mut().zip(&sound[FRAME - ORDER..]) {
        *known = f64::from(*sample);
    }
    for at in ORDER..line.len() {
        let before = line[at - ORDER..at].iter().rev();
        line[at] = -before.zip(&follows[1..]).map(|(s, f)| s * f).sum::<f64>();
    }
    std::array::from_fn(|at| line[ORDER + at] as f32)
}

/// A second of hiss, as the network hears it.
fn hiss(forwards: &mut Forwards) -> Vec<Spectrum> {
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
            forwards.turn(frame, &mut spectrum);
            spectrum
        })
        .collect()
}

/// From a frame of sound to its frequencies.
pub struct Forwards {
    plan: Arc<dyn RealToComplex<f32>>,
    window: [f32; FRAME],
    frame: [f32; FRAME],
    scratch: Spectrum,
}

impl Forwards {
    pub fn new(plans: &mut RealFftPlanner<f32>) -> Self {
        let plan = plans.plan_fft_forward(FRAME);
        Self {
            scratch: plan.make_scratch_vec(),
            plan,
            window: window(),
            frame: [0.0; FRAME],
        }
    }

    pub fn turn(&mut self, sound: &[f32], spectrum: &mut [Complex32]) {
        let both = sound.iter().zip(&self.window);
        for (sample, (sound, window)) in self.frame.iter_mut().zip(both) {
            *sample = sound * window;
        }
        self.plan
            .process_with_scratch(&mut self.frame, spectrum, &mut self.scratch)
            .expect("the sizes are fixed");
    }
}

/// From the frequencies of a frame back to its sound.
struct Back {
    plan: Arc<dyn ComplexToReal<f32>>,
    window: [f32; FRAME],
    spectrum: Spectrum,
    frame: [f32; FRAME],
    scratch: Spectrum,
}

impl Back {
    fn new(plans: &mut RealFftPlanner<f32>) -> Self {
        let plan = plans.plan_fft_inverse(FRAME);
        Self {
            spectrum: plan.make_input_vec(),
            scratch: plan.make_scratch_vec(),
            plan,
            window: window(),
            frame: [0.0; FRAME],
        }
    }

    /// The sound of `spectrum`, which is used up. It is ready to be added to its neighbours.
    fn turn(&mut self) -> &[f32; FRAME] {
        // These two have no phase.
        self.spectrum[0].im = 0.0;
        self.spectrum[BINS - 1].im = 0.0;
        self.plan
            .process_with_scratch(&mut self.spectrum, &mut self.frame, &mut self.scratch)
            .expect("the sizes are fixed");
        for (sample, window) in self.frame.iter_mut().zip(&self.window) {
            *sample *= window / FRAME as f32;
        }
        &self.frame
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

/// The network, in the engine that Ceva wrote for it. See vendor/dpdfnet.
struct Decider {
    model: NonNull<Model>,
    /// The finished frame, which would come too late.
    unused: Spectrum,
}

#[repr(C)]
struct Model {
    _inside: [u8; 0],
}

unsafe extern "C" {
    fn mmap(
        at: *mut c_void,
        size: usize,
        access: c_int,
        flags: c_int,
        file: c_int,
        from: i64,
    ) -> *mut c_void;
    fn munmap(at: *mut c_void, size: usize) -> c_int;
    fn dpdf_model_create_config(
        weights: *const f32,
        count: usize,
        tier: c_int,
        bits: c_int,
        parts: c_uint,
    ) -> *mut Model;
    fn dpdf_model_destroy(model: *mut Model);
    fn dpdf_model_state_size() -> usize;
    fn dpdf_model_init_state(memory: *mut f32) -> c_int;
    fn dpdf_model_process(
        model: *mut Model,
        spectrum: *const f32,
        memory: *const f32,
        finished: *mut f32,
        memory_after: *mut f32,
        gains: *mut f32,
        filter: *mut f32,
    ) -> c_int;
}

// SAFETY: the engine keeps everything in the model and uses no threads.
unsafe impl Send for Decider {}

impl Decider {
    fn load(file: &Path) -> Result<Self, AnyError> {
        let file = File::open(file)?;
        let size = file.metadata()?.len() as usize;
        // With the large tables in whole numbers of 8 bits, which is what makes it fast.
        let (tier, bits, parts) = (4, 8, 7);
        // Memory of our own for the file would stay with the app: macOS keeps it ready after it was freed.
        // SAFETY: `weights` is a new place of `size` bytes, and the engine has copied what it needs when it is given back. The
        // engine also checks that there are as many numbers as it expects.
        let model = unsafe {
            let (nowhere, read_only, private) = (ptr::null_mut(), 1, 2);
            let weights = mmap(nowhere, size, read_only, private, file.as_raw_fd(), 0);
            if weights.addr() == usize::MAX {
                return Err(std::io::Error::last_os_error().into());
            }
            let model = dpdf_model_create_config(weights.cast(), size / 4, tier, bits, parts);
            munmap(weights, size);
            model
        };
        Ok(Self {
            model: NonNull::new(model).ok_or("this is not the voice network")?,
            unused: vec![Complex32::ZERO; BINS],
        })
    }

    /// What the network remembers before it has heard anything.
    fn memory() -> Vec<f32> {
        // SAFETY: it fills as many numbers as it asks for.
        unsafe {
            let mut memory = vec![0.0; dpdf_model_state_size()];
            dpdf_model_init_state(memory.as_mut_ptr());
            memory
        }
    }

    /// Hears a frame, and decides about the one two before it.
    fn decide(
        &mut self,
        heard: &[Complex32],
        memory: &mut [f32],
        gains: &mut [f32],
        filter: &mut [Complex32],
    ) {
        assert!(heard.len() == BINS && gains.len() == BINS && filter.len() == TAPS * LOW);
        let memory = memory.as_mut_ptr();
        // SAFETY: the sizes are right, `memory` comes from `Self::memory` and may be changed in place, and a complex number
        // is two floats. It only fails without a pointer.
        unsafe {
            dpdf_model_process(
                self.model.as_ptr(),
                heard.as_ptr().cast(),
                memory,
                self.unused.as_mut_ptr().cast(),
                memory,
                gains.as_mut_ptr(),
                filter.as_mut_ptr().cast(),
            );
        }
    }
}

impl Drop for Decider {
    fn drop(&mut self) {
        // SAFETY: made by the engine, and not used again.
        unsafe { dpdf_model_destroy(self.model.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selftest::shift;
    use crate::testing::{chord, reading};

    fn network(pace: Pace) -> Network {
        let network = Network::load(Path::new("models"));
        let mut network = network.expect("run scripts/fetch-models.sh first");
        network.pace = pace;
        network
    }

    fn clean(network: &mut Network, sound: &[f32]) -> Vec<f32> {
        let mut answer = [0.0; 3 * HOP];
        let blocks = sound.as_chunks().0;
        let answers = blocks.iter().flat_map(|block| {
            network.push(block, &mut answer);
            answer[..HOP].to_vec()
        });
        answers.collect()
    }

    fn strength(sound: &[f32]) -> f32 {
        sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32
    }

    /// How much of `wanted` is wrong in `heard`, which is `late` samples late. Without the first two seconds.
    fn wrong(heard: &[f32], wanted: &[f32], late: usize) -> f32 {
        let pairs = heard[late..].iter().zip(wanted).skip(2 * RATE);
        let (apart, all) = pairs.fold((0.0, 0.0), |sum, (heard, wanted)| {
            (sum.0 + (heard - wanted).powi(2), sum.1 + wanted * wanted)
        });
        apart / all
    }

    #[test]
    fn a_voice_stays_as_it_is_and_music_goes_at_every_pace() {
        let (voice, music) = (reading("Daniel", 10, 0.05), chord(10 * RATE));
        let both: Vec<f32> = voice.iter().zip(&music).map(|(v, m)| v + m).collect();
        for pace in PACES {
            let heard = clean(&mut network(pace), &both);
            assert_eq!(shift(&voice, &heard, RATE), Some(pace.delay()));
            let wrong = wrong(&heard, &voice, pace.delay());
            assert!(wrong < 0.125, "{wrong} of it is wrong with {pace:?}");
        }
    }

    #[test]
    fn a_voice_on_the_telephone_is_a_voice() {
        // From 300 to 3400 Hz. Without the hiss the network hears nothing but noise in it.
        let voice = reading("Karen", 7, 0.05);
        let mut plans = RealFftPlanner::new();
        let (there, back) = (
            plans.plan_fft_forward(voice.len()),
            plans.plan_fft_inverse(voice.len()),
        );
        let (mut spectrum, mut phone) = (there.make_output_vec(), back.make_output_vec());
        there.process(&mut voice.clone(), &mut spectrum).unwrap();
        spectrum[..7 * 300].fill(Complex32::ZERO);
        spectrum[7 * 3400..].fill(Complex32::ZERO);
        back.process(&mut spectrum, &mut phone).unwrap();
        phone.iter_mut().for_each(|s| *s /= voice.len() as f32);
        for level in [1.0, 0.03] {
            let phone: Vec<f32> = phone.iter().map(|sample| sample * level).collect();
            let mut network = network(PACES[0]);
            // It would help out.
            network.cover = None;
            let wrong = wrong(&clean(&mut network, &phone), &phone, PACES[0].delay());
            assert!(wrong < 0.4, "{wrong} of it is wrong at {level}");
        }
    }

    #[test]
    fn a_voice_is_heard_from_its_first_word_after_a_long_silence() {
        let late = PACES[0].delay();
        // Alone, and with music that begins with it.
        for (name, music, least) in [("Karen", 0.0, 0.8), ("Ralph", 1.0, 0.55)] {
            let voice = reading(name, 4, 0.05);
            let chord = chord(voice.len());
            let both: Vec<f32> = voice
                .iter()
                .zip(chord)
                .map(|(v, c)| v + music * c)
                .collect();
            let mut network = network(PACES[0]);
            clean(&mut network, &reading("Daniel", 4, 0.05));
            for seconds in [2, 15] {
                clean(&mut network, &vec![0.0; seconds * RATE]);
                let heard = clean(&mut network, &both);
                let first = voice.iter().position(|s| s.abs() > 0.02).unwrap();
                let said = &voice[first..][..RATE / 10];
                // How much of what is heard goes with the voice.
                let pairs = heard[first + late..].iter().zip(said);
                let kept = pairs.map(|(h, s)| h * s).sum::<f32>()
                    / said.iter().map(|s| s * s).sum::<f32>();
                assert!(
                    kept > least,
                    "{kept} of {name} is left after {seconds} s of silence"
                );
            }
        }
    }

    #[test]
    fn music_that_begins_after_a_silence_is_not_heard_at_all() {
        let mut network = network(PACES[0]);
        clean(&mut network, &reading("Daniel", 4, 0.05));
        clean(&mut network, &vec![0.0; 2 * RATE]);
        let music = chord(RATE);
        let heard = clean(&mut network, &music);
        let left = strength(&heard[..RATE / 5]) / strength(&music[..RATE / 5]);
        assert!(left < 1e-3, "{left} of it is heard");
    }

    #[test]
    fn silence_stays_silent() {
        let mut network = network(PACES[0]);
        clean(&mut network, &reading("Daniel", 2, 0.05));
        let heard = clean(&mut network, &vec![0.0; 12 * RATE]);
        // The filter puts the low frequencies of a frame together from the two before it, too.
        let over = PACES[0].delay() + 2 * FRAME;
        assert!(heard[over..].iter().all(|sample| *sample == 0.0));
    }

    #[test]
    fn an_answer_guesses_the_next_one_and_lets_no_music_through_either() {
        let (voice, chord) = (reading("Daniel", 6, 0.05), chord(6 * RATE));
        for (pace, music) in [(PACES[0], 0.0), (PACES[0], 1.0), (PACES[2], 1.0)] {
            let (mut network, mut answer) = (network(pace), [0.0; 3 * HOP]);
            let (mut guess, mut apart, mut all) = ([0.0; HOP], 0.0, 0.0);
            let both: Vec<f32> = voice
                .iter()
                .zip(&chord)
                .map(|(v, c)| v + music * c)
                .collect();
            for block in both.as_chunks().0 {
                network.push(block, &mut answer);
                let pairs = answer[..HOP].iter().zip(guess);
                apart += pairs.map(|(a, g)| (a - g).powi(2)).sum::<f32>();
                all += answer[..HOP].iter().map(|a| a * a).sum::<f32>();
                guess.copy_from_slice(&answer[HOP..2 * HOP]);
            }
            let wrong = apart / all;
            assert!(
                wrong < 0.03,
                "{wrong} of it is wrong with {music} of the music"
            );
        }
    }

    #[test]
    fn a_steady_sound_goes_on_as_it_was() {
        let sound = chord(FRAME + HOP);
        let (known, next) = sound.split_first_chunk().unwrap();
        let guess = go_on(known);
        let apart = guess.iter().zip(next).map(|(g, n)| (g - n).powi(2));
        let wrong = apart.sum::<f32>() / next.iter().map(|n| n * n).sum::<f32>();
        assert!(wrong < 0.05, "{wrong} of it is wrong");
        assert_eq!(go_on(&[0.0; FRAME]), [0.0; HOP]);
    }
}

//! Helps out where the voice network takes a voice for noise.
//!
//! That happens with laughter, crying and several people at once, when nothing else plays. Apple's filter lets such sound
//! through as it is, and that is how this file recognises it. Apple's filter is 36 ms late, and the network's answer cannot
//! wait for that. But what Apple's filter has made of the sound shortly before shows how much of each band is voice. So the
//! original plays, and every band of it is turned down as much as Apple's filter turned it down.

use std::ops::RangeInclusive;

use realfft::num_complex::Complex32;

use crate::dpdf::{FRAME, FULL, Forwards, HOP, RATE, Spectrum, power};
use crate::hal::{Error, Result};
use crate::isolate::Isolator;

/// The voice that Apple's filter lets through comes one sample earlier than the filter says.
const EARLY: usize = 1;
/// The frame that is judged comes so many frames before the newest. The network has to have finished it, and still know it.
const KNOWN: RangeInclusive<usize> = 2..=6;
/// So many frames after the last reason for it the cover ends. That is 0.1 s.
const STAYS: usize = 10;
/// After so many blocks of silence Apple's filter rests. Everything in it has come out by then, and the more silence goes
/// in, the later it notices a voice.
const RESTS: usize = 100;

pub struct Cover {
    isolator: Isolator,
    scratch: [f32; HOP],
    /// The newest sound from Apple's filter. The first 20 ms of it are the frame that is judged.
    voice: Vec<f32>,
    spectrum: Spectrum,
    /// How many frames before the newest one that is.
    pub behind: usize,
    /// Where the bands begin, and where the last one ends.
    bands: Vec<usize>,
    /// How much Apple's filter has left of every frequency.
    gains: Vec<f32>,
    /// Frames for which it still plays.
    plays: usize,
    silent: usize,
}

impl Cover {
    pub fn new() -> Result<Self> {
        let isolator = Isolator::new(RATE as f64)?;
        let late = isolator.delay - EARLY;
        let behind = late.div_ceil(HOP);
        if !KNOWN.contains(&behind) {
            return Err(Error {
                call: "comparing with voice isolation, which is too early or too late",
                status: 0,
            });
        }
        let bands = bands();
        let bins = bands[bands.len() - 1];
        Ok(Self {
            isolator,
            scratch: [0.0; HOP],
            voice: vec![0.0; FRAME + behind * HOP - late],
            spectrum: vec![Complex32::ZERO; bins],
            behind,
            bands,
            gains: vec![0.0; bins],
            plays: 0,
            silent: 0,
        })
    }

    /// Gives Apple's filter the next 10 ms of sound.
    pub fn listen(&mut self, sound: &[f32; HOP]) {
        let silent = sound.iter().all(|sample| *sample == 0.0);
        self.silent = if silent { self.silent + 1 } else { 0 };
        if self.silent > RESTS {
            return;
        }
        let mut voice = *sound;
        if self
            .isolator
            .process(&mut voice, &mut self.scratch)
            .is_err()
        {
            // It still holds the original, and that proves nothing.
            voice.fill(0.0);
        }
        let kept = self.voice.len() - HOP;
        self.voice.copy_within(HOP.., 0);
        self.voice[kept..].copy_from_slice(&voice);
    }

    /// Compares what both have made of the same frame: `original` is that frame, and `network` how strong the network's voice
    /// in it is. If the network needs help, this gives the share of every frequency of the original that is to play.
    pub fn judge(
        &mut self,
        original: &[Complex32],
        network: f32,
        forwards: &mut Forwards,
    ) -> Option<&[f32]> {
        forwards.turn(&self.voice[..FRAME], &mut self.spectrum);
        let (mut apple, mut all) = (0.0, 0.0);
        for ends in self.bands.windows(2) {
            let band = ends[0]..ends[1];
            let left = power(&self.spectrum[band.clone()]);
            let before = power(&original[band.clone()]);
            self.gains[band].fill((left / before.max(1e-12)).min(1.0).sqrt());
            apple += left;
            all += before;
        }
        // Apple's filter lets most of it through, and the network takes most of it out. Below -80 dB it does not matter.
        let only_voices = apple > all / 2.0 && apple > 1e-8 * FULL;
        self.plays = if only_voices && network < apple / 4.0 {
            STAYS
        } else if network > apple {
            // Now it is the other way round.
            0
        } else {
            self.plays.saturating_sub(1)
        };
        (self.plays > 0).then_some(&self.gains)
    }
}

/// Bands as wide as the ear's, and at least 100 Hz.
fn bands() -> Vec<usize> {
    let (width, last) = (RATE as f32 / FRAME as f32, FRAME / 2 + 1);
    let mut ends = vec![0];
    let mut end = 0;
    while end < last {
        let ear = 24.7 * (4.37e-3 * end as f32 * width + 1.0);
        end = (end + ((ear / width).round() as usize).max(2)).min(last);
        ends.push(end);
    }
    ends
}

#[cfg(test)]
mod tests {
    use realfft::RealFftPlanner;

    use super::*;
    use crate::testing::{chord, reading};

    /// Plays `sound` to a cover, next to a network that lets `share` of it through. Returns for every frame how much of the
    /// original would play, or nothing where the network is left alone.
    fn listen(sound: &[f32], share: impl Fn(usize) -> f32) -> Vec<Option<f32>> {
        let mut cover = Cover::new().unwrap();
        let mut forwards = Forwards::new(&mut RealFftPlanner::new());
        let mut spectrum = vec![Complex32::ZERO; FRAME / 2 + 1];
        let blocks: Vec<&[f32; HOP]> = sound.as_chunks().0.iter().collect();
        let mut plays = Vec::new();
        for (at, block) in blocks.iter().enumerate() {
            cover.listen(block);
            let Some(at) = at.checked_sub(cover.behind + 1) else {
                continue;
            };
            forwards.turn(&[*blocks[at], *blocks[at + 1]].concat(), &mut spectrum);
            let all = power(&spectrum);
            let gains = cover.judge(&spectrum, all * share(at), &mut forwards);
            plays.push(gains.map(|gains| {
                let both = spectrum.iter().zip(gains);
                let left: f32 = both.map(|(bin, gain)| (bin * gain).norm_sqr()).sum();
                left / all.max(1e-12)
            }));
        }
        plays
    }

    #[test]
    fn a_voice_that_the_network_mutes_plays_all_the_same() {
        let plays = listen(&reading("Daniel", 4, 0.05), |_| 0.0);
        let settled = &plays[100..];
        let covered = settled.iter().flatten().count();
        assert!(covered * 10 > settled.len() * 9, "only {covered} frames");
        let whole = settled.iter().flatten().filter(|share| **share > 0.8);
        assert!(whole.count() * 10 > covered * 8);
    }

    #[test]
    fn music_that_the_network_mutes_stays_out() {
        let plays = listen(&chord(3 * RATE), |_| 0.0);
        assert!(plays[100..].iter().all(|share| share.is_none()));
    }

    #[test]
    fn a_network_that_hears_the_voice_is_left_alone_at_once() {
        // It mutes the first two seconds.
        let plays = listen(&reading("Daniel", 4, 0.05), |at| f32::from(at > 200));
        assert!(plays[100..200].iter().flatten().count() > 80);
        assert!(plays[201..].iter().all(|share| share.is_none()));
    }

    #[test]
    fn the_bands_hold_every_frequency_once() {
        let bands = bands();
        assert_eq!((bands[0], bands[bands.len() - 1]), (0, FRAME / 2 + 1));
        let widths: Vec<usize> = bands.windows(2).map(|ends| ends[1] - ends[0]).collect();
        assert!(widths[..widths.len() - 1].iter().all(|width| *width >= 2));
        assert!(widths.len() > 30 && widths.len() < 50, "{}", widths.len());
    }
}

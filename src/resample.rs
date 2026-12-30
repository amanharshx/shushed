//! Changes the sample rate of live sound without shifting it.

/// Changes the sample rate of a live stream. Output sample `i` sits at input time `i * from / to`, so nothing shifts;
/// it only waits for the `half` input samples that follow each one.
pub struct Resampler {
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
    pub const ZEROS: usize = 24;

    pub fn new(from: usize, to: usize) -> Self {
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

    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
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
    use super::*;

    const LOW: usize = 16_000;

    fn tone(rate: usize, seconds: f64) -> Vec<f32> {
        (0..(rate as f64 * seconds) as usize)
            .map(|i| (i as f64 * 440.0 * std::f64::consts::TAU / rate as f64).sin() as f32)
            .collect()
    }

    /// Down to the model's rate and back must return the same sound at the same place, at every rate a Mac output uses.
    #[test]
    fn resampling_there_and_back_neither_shifts_nor_changes_sound() {
        for rate in [44_100, 48_000, 88_200, 96_000] {
            let (mut down, mut up) = (Resampler::new(rate, LOW), Resampler::new(LOW, rate));
            let sound = tone(rate, 0.5);
            let mut back = Vec::new();
            for block in sound.chunks(512) {
                let mut low = Vec::new();
                down.push(block, &mut low);
                up.push(&low, &mut back);
            }
            let held_back = sound.len() - back.len();
            assert!(
                held_back <= 2 * Resampler::ZEROS * rate / LOW + 2,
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
    fn the_result_does_not_depend_on_how_the_sound_is_split() {
        let sound = tone(44_100, 0.2);
        let split_by = |size: usize| {
            let (mut resampler, mut out) = (Resampler::new(44_100, LOW), Vec::new());
            for block in sound.chunks(size) {
                resampler.push(block, &mut out);
            }
            out
        };
        let whole = split_by(sound.len());
        for size in [1, 7, 128, 441] {
            assert_eq!(split_by(size), whole, "blocks of {size}");
        }
    }
}

//! Proves the live path on this Mac, without a sound from the speakers.
//!
//! It plays a clip with `afplay`, and records two things side by side: what `afplay` played, and what a filter played instead.
//! The filter is an engine that hears nothing but this clip, and then both are muted, or it is the app that is open. The shift
//! between the two recordings is the delay a listener would get.

use std::fmt::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::engine::{AnyError, Engine, Networks};
use crate::hal::{self, Aggregate, AudioObject, Playback, Source, Tap};
use crate::permission::{self, Permission};

/// Stops `afplay` however the test ends.
struct Player(std::process::Child);

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What filters the clip.
pub enum Filter {
    /// An engine for this test alone, with callbacks of so many seconds.
    Own(Box<Networks>, Option<f64>),
    /// The app that is open, as its user hears it. Every app's sound goes through it, and any program could start this test. So it
    /// saves no recording, only how loud everything was.
    OpenApp,
}

pub fn run(clip: &Path, folder: &Path, filter: Filter) -> Result<(), AnyError> {
    println!("permission: {:?}", permission::check());
    let permission = permission::request();
    println!("permission after asking: {permission:?}");
    if permission == Permission::Denied {
        return Err("macOS does not let this app hear other apps".into());
    }
    let ourselves = hal::process(std::process::id() as i32)?;
    if let Filter::OpenApp = filter {
        // That app has to notice this process and leave it out. Otherwise each of them would listen to the other, and macOS
        // gives both silence.
        sleep(Duration::from_secs(4));
    }
    let wav = hound::WavReader::open(clip)?;
    let seconds = f64::from(wav.duration()) / f64::from(wav.spec().sample_rate);
    let player = Player(Command::new("/usr/bin/afplay").arg(clip).spawn()?);
    let started = Instant::now();
    let playing = loop {
        match hal::process(player.0.id() as i32) {
            Ok(process) => break process,
            Err(error) if started.elapsed() > Duration::from_secs(3) => return Err(error.into()),
            Err(_) => sleep(Duration::from_millis(20)),
        }
    };
    let filters = match filter {
        Filter::Own(..) => ourselves,
        Filter::OpenApp => open_app(ourselves)?,
    };
    let taps = match filter {
        Filter::Own(..) => vec![
            Tap::new(Source::Only(&[playing]))?,
            Tap::new(Source::Only(&[filters]))?,
        ],
        // That app mutes what it filters, and its user should hear the rest.
        Filter::OpenApp => vec![
            Tap::without_muting(Source::Only(&[playing]))?,
            Tap::without_muting(Source::Only(&[filters]))?,
        ],
    };

    let output = hal::default_output()?;
    let rate = hal::sample_rate(output)?;
    let device = Aggregate::new(output, &taps.iter().collect::<Vec<_>>())?;
    let room = ((seconds + 5.0) * rate) as usize;
    let recorded = Arc::new(Mutex::new([
        Vec::with_capacity(room),
        Vec::with_capacity(room),
    ]));
    let recording = recorded.clone();
    let recorder = Playback::start(
        taps,
        device,
        Box::new(move |cycle| {
            // Never contended: the lock is only taken elsewhere once this callback has been removed.
            let Ok(mut tracks) = recording.try_lock() else {
                return;
            };
            let frames = cycle.tap(0).len().max(cycle.tap(1).len());
            for (index, track) in tracks.iter_mut().enumerate() {
                if track.len() + frames <= track.capacity() {
                    let sound = cycle.tap(index);
                    track.extend_from_slice(sound);
                    track.extend(std::iter::repeat_n(0.0, frames - sound.len()));
                }
            }
        }),
    )?;

    let end = started + Duration::from_secs_f64(seconds + 0.5);
    let own = matches!(filter, Filter::Own(..));
    match filter {
        Filter::Own(networks, block) => run_engine(*networks, block, playing, end)?,
        Filter::OpenApp => {
            // On macOS 26 the recorder can go deaf, like every tap. So this asks a new one, at a moment when somebody talks in the
            // clip of scripts/clean-mac.py.
            sleep(end - Instant::now() - Duration::from_millis(5000));
            let heard = hal::is_heard(Source::Only(&[filters]))?;
            println!("a new tap hears the app: {heard}");
            sleep(end - Instant::now());
        }
    }
    drop(recorder);

    let tracks = recorded.lock().map_err(|_| "the recorder failed")?;
    let [original, voice] = &*tracks;
    let behind = shift(original, voice, rate as usize).unwrap_or_default();
    println!(
        "measured: it is {:.1} ms behind",
        behind as f64 / rate * 1e3
    );
    // Ten times a second, with the delay taken out.
    let tenths = |sound: &[f32]| -> Vec<f32> {
        let tenths = sound.chunks((rate / 10.0) as usize);
        tenths
            .map(|tenth| tenth.iter().map(|s| s * s).sum::<f32>() / tenth.len() as f32)
            .map(|power| 10.0 * (power + 1e-12).log10())
            .collect()
    };
    let mut levels = String::new();
    for (before, after) in tenths(original).iter().zip(tenths(&voice[behind..])) {
        writeln!(levels, "{before:.1} {after:.1}")?;
    }
    std::fs::write(folder.join("levels.txt"), levels)?;
    if !own {
        return Ok(());
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate as u32,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    for (name, track) in [("original.wav", original), ("voice.wav", voice)] {
        let mut wav = hound::WavWriter::create(folder.join(name), spec)?;
        track.iter().try_for_each(|s| wav.write_sample(*s))?;
        wav.finalize()?;
    }
    Ok(())
}

/// The other copy of this app, which has the window.
fn open_app(ourselves: AudioObject) -> Result<AudioObject, AnyError> {
    let name = hal::bundle_id(ourselves)?;
    let is_open = |one: &AudioObject| {
        *one != ourselves && hal::bundle_id(*one).is_ok_and(|other| other == name)
    };
    let open = hal::processes()?.into_iter().find(is_open);
    let open = open.ok_or("the app is not open")?;
    println!("listening to process {}", hal::process_id(open)?);
    Ok(open)
}

/// Filters what `playing` plays until `end`, and says how that went.
fn run_engine(
    networks: Networks,
    block: Option<f64>,
    playing: AudioObject,
    end: Instant,
) -> Result<(), AnyError> {
    let engine = Engine::start(networks, Source::Only(&[playing]), block)?;
    let rate = engine.rate;
    println!(
        "rate {rate}, callback of {} samples ({:.1} ms)",
        engine.block,
        engine.block as f64 / rate * 1e3
    );
    let shared = engine.shared.clone();
    shared.audible.store(true, Relaxed);
    let (started, mut late) = (Instant::now(), 0);
    while Instant::now() < end {
        sleep(Duration::from_millis(100));
        let now = shared.late.load(Relaxed);
        if now > late {
            // Every voice is played meanwhile.
            println!(
                "{:5.1} s: the speaker model was late for {:.0} ms",
                started.elapsed().as_secs_f64(),
                (now - late) as f64 / rate * 1e3
            );
            late = now;
        }
    }
    let locked = shared.locked.load(Relaxed);
    drop(engine);
    println!(
        "the app says it is {:.1} ms behind",
        shared.delay.load(Relaxed) as f64 / 1e3
    );
    println!(
        "{} callbacks, {} over time, longest {:.2} ms, {} holes in what it heard, locked onto a speaker: {locked}",
        shared.cycles.load(Relaxed),
        shared.overruns.load(Relaxed),
        shared.longest.load(Relaxed) as f64 / 1e3,
        shared.holes.load(Relaxed),
    );
    let answers = shared.answers.load(Relaxed);
    if answers > 0 {
        println!(
            "{answers} answers of the voice network, {} late, {:.2} ms each, longest {:.2} ms",
            shared.late_answers.load(Relaxed),
            shared.answering.load(Relaxed) as f64 / answers as f64 / 1e3,
            shared.longest_answer.load(Relaxed) as f64 / 1e3,
        );
    }
    Ok(())
}

/// How many samples `voice` comes after `original`, up to 0.4 s: the shift at which four seconds of the two fit best.
pub fn shift(original: &[f32], voice: &[f32], rate: usize) -> Option<usize> {
    let (most, length) = (rate * 2 / 5, 4 * rate);
    let energy = |from: usize| {
        voice[from..from + length]
            .iter()
            .map(|s| s * s)
            .sum::<f32>()
    };
    let last = voice.len().min(original.len()).checked_sub(length)?;
    let loudest = (most..=last)
        .step_by(rate / 10)
        .max_by(|a, b| energy(*a).total_cmp(&energy(*b)))?;
    // Every seventh sample is enough to tell the shifts apart.
    let fit = |shift: &usize| -> f32 {
        let earlier = original[loudest - shift..].iter().step_by(7);
        let later = voice[loudest..loudest + length].iter().step_by(7);
        earlier.zip(later).map(|(a, b)| a * b).sum()
    };
    (0..most).max_by(|a, b| fit(a).total_cmp(&fit(b)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shift_between_two_recordings_is_found_to_the_sample() {
        // Noise, and the same noise later and quieter with something else on top.
        let mut state = 1u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as f32 / 32_768.0 - 1.0
        };
        let original: Vec<f32> = (0..60_000).map(|_| noise()).collect();
        for late in [0, 517, 3000] {
            let voice: Vec<f32> = (0..60_000)
                .map(|at: usize| {
                    at.checked_sub(late).map_or(0.0, |at| original[at]) * 0.3 + noise() * 0.2
                })
                .collect();
            assert_eq!(shift(&original, &voice, 8_000), Some(late));
        }
        assert_eq!(shift(&original[..100], &original[..100], 8_000), None);
    }
}

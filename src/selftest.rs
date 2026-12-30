//! Proves the live path on this Mac, without a sound from the speakers.
//!
//! It plays a clip with `afplay`, runs the real engine on that one process, and records two things side by side: what
//! `afplay` played and what this app played instead. Both are tapped, so both are muted. The shift between the two
//! recordings is the delay a listener would get.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use crate::engine::{AnyError, Engine, Mode};
use crate::hal::{self, Aggregate, Playback, Source, Tap};
use crate::permission::{self, Permission};
use crate::speaker::Model;

/// Stops `afplay` however the test ends.
struct Player(std::process::Child);

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn run(
    clip: &Path,
    folder: &Path,
    mode: Mode,
    everything: bool,
    block: f64,
    models: &Path,
) -> Result<(), AnyError> {
    println!("permission: {:?}", permission::check());
    let permission = permission::request();
    println!("permission after asking: {permission:?}");
    if permission == Permission::Denied {
        return Err("macOS does not let this app hear other apps".into());
    }
    let model = match mode {
        Mode::EveryVoice => None,
        Mode::MainSpeaker => Some(Model::load(models)?),
    };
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
    let ourselves = hal::process(std::process::id() as i32)?;

    let output = hal::default_output()?;
    let rate = hal::sample_rate(output)?;
    let taps = vec![
        Tap::new(Source::Only(&[playing]))?,
        Tap::new(Source::Only(&[ourselves]))?,
    ];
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

    let source = if everything {
        Source::EverythingExcept(&[ourselves])
    } else {
        Source::Only(&[playing])
    };
    let engine = Engine::start(model, source, block)?;
    println!(
        "rate {rate}, callback of {} samples ({:.1} ms)",
        engine.block,
        engine.block as f64 / rate * 1e3
    );
    let shared = engine.shared.clone();
    shared.audible.store(true, Relaxed);
    let mut late = 0;
    while started.elapsed().as_secs_f64() < seconds + 0.5 {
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
    drop(recorder);
    println!(
        "the app says it is {:.1} ms behind",
        shared.delay.load(Relaxed) as f64 / 1e3
    );
    println!(
        "{} callbacks, {} over time, longest {:.2} ms, locked onto a speaker: {locked}",
        shared.cycles.load(Relaxed),
        shared.overruns.load(Relaxed),
        shared.longest.load(Relaxed) as f64 / 1e3,
    );
    let tracks = recorded.lock().map_err(|_| "the recorder failed")?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate as u32,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    for (name, track) in ["original.wav", "voice.wav"].iter().zip(tracks.iter()) {
        let mut wav = hound::WavWriter::create(folder.join(name), spec)?;
        track.iter().try_for_each(|s| wav.write_sample(*s))?;
        wav.finalize()?;
    }
    Ok(())
}

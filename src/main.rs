//! Plays only the voice from whatever is playing on your Mac, live.
//!
//! vaccuum-bg    the menu bar app
//! vaccuum-bg allowed    succeed if macOS lets the app hear others. The app asks itself this way, see `permission`
//! vaccuum-bg clean <in.wav> <out.wav> [--main-speaker]    filter a file with the same code
//! vaccuum-bg preview <clip.wav> <folder>    draw the window in every state to image files
//! vaccuum-bg selftest <clip.wav> <folder> [--main-speaker] [--everything] [--block=512]
//!               prove the live path and measure its delay. Silent if the clip starts with a second of silence.
//!               `--block` is in samples at 48 kHz.

mod app;
mod apps;
mod attunz;
mod controller;
mod engine;
mod hal;
mod isolate;
mod permission;
mod preview;
mod resample;
mod scope;
mod selftest;
mod settings;
mod shortcut;
mod speaker;
mod theme;
mod window;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use engine::{AnyError, Mode, Pipeline, Shared};
use permission::Permission;
use speaker::{Model, SpeakerLock};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["allowed"] => match permission::answer() {
            Permission::Allowed => Ok(()),
            _ => Err("macOS does not let this app hear other apps".into()),
        },
        ["apps"] => {
            for app in apps::list().unwrap_or_default() {
                println!(
                    "{} {} ({}) {:?}",
                    if app.playing { "playing" } else { "quiet  " },
                    app.name,
                    app.id,
                    app.processes
                );
            }
            Ok(())
        }
        [] => controller::Controller::start(models())
            .map(app::run)
            .map_err(Into::into),
        ["clean", input, output] => clean(Path::new(input), Path::new(output), Mode::EveryVoice),
        ["clean", input, output, "--main-speaker"] => {
            clean(Path::new(input), Path::new(output), Mode::MainSpeaker)
        }
        ["preview", clip, folder] => preview::run(Path::new(clip), Path::new(folder)),
        ["selftest", clip, folder, options @ ..] => {
            let mode = if options.contains(&"--main-speaker") {
                Mode::MainSpeaker
            } else {
                Mode::EveryVoice
            };
            let block = options
                .iter()
                .find_map(|o| o.strip_prefix("--block=")?.parse::<f64>().ok())
                .map_or(engine::BLOCK, |frames| frames / 48_000.0);
            selftest::run(
                Path::new(clip),
                Path::new(folder),
                mode,
                options.contains(&"--everything"),
                block,
                &models(),
            )
        }
        _ => Err("usage: vaccuum-bg [clean <in.wav> <out.wav> [--main-speaker]]".into()),
    };
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

/// The speaker model: in the app's Resources, or in `models/` next to where a development build runs.
fn models() -> PathBuf {
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("Resources/models")));
    bundled
        .filter(|folder| folder.is_dir())
        .unwrap_or_else(|| "models".into())
}

/// Filters a file with the live path's code. The delay is taken out, so the result lines up with the input.
fn clean(input: &Path, output: &Path, mode: Mode) -> Result<(), AnyError> {
    let mut wav = hound::WavReader::open(input)?;
    let spec = wav.spec();
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => wav.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let full = (1i64 << (spec.bits_per_sample - 1)) as f32;
            wav.samples::<i32>()
                .map(|s| s.map(|s| s as f32 / full))
                .collect::<Result<_, _>>()?
        }
    };
    let channels = usize::from(spec.channels);
    let mut sound: Vec<f32> = samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    let length = sound.len();
    let rate = spec.sample_rate as usize;

    let shared = Arc::new(Shared::default());
    let mut pipeline = Pipeline::new(rate as f64, 512, None, shared.clone())?;
    // Live, the speaker model runs beside the audio thread. A file can wait for it, so nothing is ever late.
    let mut lock = match mode {
        Mode::EveryVoice => None,
        Mode::MainSpeaker => Some(SpeakerLock::patient(Model::load(&models())?, rate)),
    };
    let mut voice = Vec::with_capacity(sound.len());
    sound.resize(
        length + pipeline.delay + lock.as_ref().map_or(0, |_| speaker::delay(rate)),
        0.0,
    );
    for block in sound.chunks_mut(512) {
        pipeline.process(block);
        match &mut lock {
            Some(lock) => {
                if shared.paused.swap(false, Relaxed) {
                    lock.expect_anyone();
                }
                lock.push(block, shared.loudness(), &mut voice)?;
            }
            None => voice.extend_from_slice(block),
        }
    }
    let sound = &voice[pipeline.delay..pipeline.delay + length];
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: spec.sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(output, spec)?;
    sound.iter().try_for_each(|s| wav.write_sample(*s))?;
    Ok(wav.finalize()?)
}

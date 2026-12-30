//! Plays only the voice from whatever is playing on your Mac, live.
//!
//! vaccuum-bg    the menu bar app
//! vaccuum-bg permission    end with 0 if macOS lets the app hear others. The app asks itself this way, see `permission.rs`
//! vaccuum-bg clean <in.wav> <out.wav> [--main-speaker]    filter a file with the same code
//! vaccuum-bg preview <clip.wav> <folder>    draw the window in every state to image files
//! vaccuum-bg selftest <clip.wav> <folder> [--main-speaker] [--block=512]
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

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use engine::{AnyError, Mode, Pipeline, Shared};
use speaker::{Model, SpeakerLock};

const USAGE: &str = "usage: vaccuum-bg    open the app
       vaccuum-bg apps
       vaccuum-bg clean <in.wav> <out.wav> [--main-speaker]
       vaccuum-bg preview <clip.wav> <folder>
       vaccuum-bg selftest <clip.wav> <folder> [--main-speaker] [--block=512]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["permission"] => leave(permission::answer() as i32),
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
            selftest::run(Path::new(clip), Path::new(folder), mode, block, &models())
        }
        _ => Err(USAGE.into()),
    };
    if let Err(error) = &result {
        eprintln!("{error}");
    }
    leave(i32::from(result.is_err()))
}

/// Ends the process at once. A normal exit takes the speaker model's library apart first, and crashes when another thread
/// is still using it.
pub fn leave(code: i32) -> ! {
    unsafe extern "C" {
        fn _exit(code: i32) -> !;
    }
    let _ = std::io::stdout().flush();
    // SAFETY: ends the process, whatever its threads are doing.
    unsafe { _exit(code) }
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

/// The sound in a WAV file, mixed down to one channel, and its sample rate.
fn read(file: &Path) -> Result<(Vec<f32>, u32), AnyError> {
    let mut wav = hound::WavReader::open(file)?;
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
    let sound = samples
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect();
    Ok((sound, spec.sample_rate))
}

/// Filters a file with the live path's code. The delay is taken out, so the result lines up with the input.
fn clean(input: &Path, output: &Path, mode: Mode) -> Result<(), AnyError> {
    let (mut sound, sample_rate) = read(input)?;
    let length = sound.len();
    let rate = sample_rate as usize;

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
        sample_rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(output, spec)?;
    sound.iter().try_for_each(|s| wav.write_sample(*s))?;
    Ok(wav.finalize()?)
}

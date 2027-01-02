//! Plays only the voice from whatever is playing on your Mac, live.
//!
//! shushed    the menu bar app
//! shushed permission    end with 0 if macOS lets the app hear others. The app asks itself this way, see `permission.rs`
//! shushed clean <in.wav> <out.wav> [--main-speaker] [--apple]    filter a file with the same code
//! shushed preview <clip.wav> <folder>    draw the window in every state to image files
//! shushed selftest <clip.wav> <folder> [--main-speaker] [--apple] [--block=512]
//!               prove the live path and measure its delay. Silent if the clip starts with a second of silence.
//!               `--block` is in samples at 48 kHz.
//! shushed selftest <clip.wav> <folder> --app    the same for the app that is open. Saves only how loud everything was
//! `--apple` leaves out DPDFNet, as the app does where the output does not run at 48 kHz. `--pace=2` runs it as on a slow Mac.

mod app;
mod apps;
mod attunz;
mod battery;
mod controller;
mod cover;
mod dpdf;
mod engine;
mod hal;
mod isolate;
mod network;
mod onnx;
mod permission;
mod preview;
mod realtime;
mod recovery;
mod resample;
mod scope;
mod selftest;
mod settings;
mod shortcut;
mod speaker;
#[cfg(test)]
mod testing;
mod theme;
mod window;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;

use engine::{AnyError, Mode, Networks, Pipeline, Shared};
use network::PACES;
use selftest::Filter;
use speaker::SpeakerLock;

const USAGE: &str = "usage: shushed    open the app
       shushed apps
       shushed clean <in.wav> <out.wav> [--main-speaker] [--apple]
       shushed preview <clip.wav> <folder>
       shushed selftest <clip.wav> <folder> [--main-speaker] [--apple] [--block=512]
       shushed selftest <clip.wav> <folder> --app";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["permission"] => leave(permission::answer() as i32),
        ["apps"] => apps::list().map_err(Into::into).map(|apps| {
            for app in apps {
                let state = if app.playing { "playing" } else { "quiet  " };
                println!("{state} {} ({}) {:?}", app.name, app.id, app.processes);
            }
        }),
        [] => controller::Controller::start(models())
            .map(app::run)
            .map_err(Into::into),
        ["clean", input, output, options @ ..] => {
            networks(options).and_then(|nets| clean(Path::new(input), Path::new(output), nets))
        }
        ["preview", clip, folder] => preview::run(Path::new(clip), Path::new(folder)),
        ["selftest", clip, folder, "--app"] => {
            selftest::run(Path::new(clip), Path::new(folder), Filter::OpenApp)
        }
        ["selftest", clip, folder, options @ ..] => networks(options).and_then(|nets| {
            let block = number(options, "--block=").map(|frames| frames as f64 / 48_000.0);
            let filter = Filter::Own(Box::new(nets), block);
            selftest::run(Path::new(clip), Path::new(folder), filter)
        }),
        _ => Err(USAGE.into()),
    };
    if let Err(error) = &result {
        eprintln!("{error}");
    }
    leave(i32::from(result.is_err()))
}

/// The number that comes after `name` in one of the options.
fn number(options: &[&str], name: &str) -> Option<usize> {
    let mut given = options.iter().filter_map(|o| o.strip_prefix(name));
    given.find_map(|number| number.parse().ok())
}

/// The networks that the command line asks for.
fn networks(options: &[&str]) -> Result<Networks, AnyError> {
    let has = |option| options.contains(&option);
    let (main, voice) = (has("--main-speaker"), !has("--apple"));
    let mode = if main {
        Mode::MainSpeaker
    } else {
        Mode::EveryVoice
    };
    let mut networks = Networks::load(mode, voice, &models())?;
    if voice && networks.voice.is_none() {
        return Err("the voice network is missing, scripts/fetch-models.sh downloads it".into());
    }
    let pace = number(options, "--pace=").and_then(|step| PACES.get(step));
    if let (Some(voice), Some(pace)) = (&mut networks.voice, pace) {
        voice.pace = *pace;
    }
    Ok(networks)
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
fn clean(input: &Path, output: &Path, mut networks: Networks) -> Result<(), AnyError> {
    // As live, because how far ahead Apple's voice is known depends on it.
    const BLOCK: usize = 120;
    let (mut sound, sample_rate) = read(input)?;
    let length = sound.len();
    let rate = sample_rate as usize;

    let shared = Arc::new(Shared::default());
    // Live, the networks run beside the audio thread. A file can wait for them, so nothing is ever late.
    let speaker = networks.speaker.take();
    let mut lock = speaker.map(|model| SpeakerLock::patient(model, rate));
    let mut pipeline = Pipeline::new(rate as f64, BLOCK, networks, shared.clone())?.patient();
    let mut voice = Vec::with_capacity(sound.len());
    sound.resize(
        length + pipeline.delay + lock.as_ref().map_or(0, |_| speaker::delay(rate)),
        0.0,
    );
    for block in sound.chunks_mut(BLOCK) {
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

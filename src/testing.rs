//! Sounds for the tests.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

/// Music-like sound: a chord that is not a voice, so the filter takes most of it out.
pub fn chord(samples: usize) -> Vec<f32> {
    let note = |hertz: f64, at: usize| (at as f64 * hertz * std::f64::consts::TAU / 48_000.0).sin();
    (0..samples)
        .map(|at| (0.05 * (note(110.0, at) + note(277.2, at) + note(1318.5, at))) as f32)
        .collect()
}

fn say(voice: &str) -> Vec<f32> {
    let name = format!("shushed-test-{}-{voice}.wav", std::process::id());
    let file = std::env::temp_dir().join(name);
    let text = "The harbour was quiet that morning, and nobody expected the letter to arrive before noon. "
        .repeat(6);
    let said = std::process::Command::new("say")
        .args(["-v", voice, "--file-format=WAVE"])
        .args(["--data-format=LEF32@48000", "-o"])
        .arg(&file)
        .arg(text)
        .status();
    assert!(
        said.is_ok_and(|s| s.success()),
        "could not read with {voice}"
    );
    let mut wav = hound::WavReader::open(&file).unwrap();
    let sound = wav.samples::<f32>().map(|s| s.unwrap()).collect();
    std::fs::remove_file(&file).unwrap();
    sound
}

/// Someone reading aloud, from macOS's own voices, at a steady loudness.
pub fn reading(voice: &str, seconds: usize, level: f32) -> Vec<f32> {
    // Each voice once, and one after another: macOS hangs now and then when many programs want to talk.
    static VOICES: Mutex<BTreeMap<String, Vec<f32>>> = Mutex::new(BTreeMap::new());
    let mut voices = VOICES.lock().unwrap_or_else(PoisonError::into_inner);
    let sound = voices.entry(voice.into()).or_insert_with(|| say(voice));
    let sound = &sound[..seconds * 48_000];
    let loudness = (sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32).sqrt();
    sound.iter().map(|s| s / loudness * level).collect()
}

//! Draws the window in every state to image files, without playing or filtering anything. For checking the design.

use std::path::Path;
use std::sync::Arc;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::*;
use objc2_foundation::{NSDictionary, NSObject, NSString};

use crate::engine::{AnyError, Mode, Networks, Pipeline, Shared};
use crate::window::{Dashboard, Phase, Row, State};

pub fn run(clip: &Path, folder: &Path) -> Result<(), AnyError> {
    let mtm = MainThreadMarker::new().ok_or("previews are drawn on the main thread")?;
    let _app = NSApplication::sharedApplication(mtm);
    let sound = heard(clip)?;
    let apps = ["com.apple.Safari", "com.apple.Music", "com.apple.podcasts"]
        .iter()
        .zip([
            ("Safari", true, true),
            ("Music", true, false),
            ("Podcasts", false, true),
        ]);
    let apps: Vec<Row> = apps
        .map(|(id, (name, playing, filtered))| {
            let path = NSWorkspace::sharedWorkspace()
                .URLForApplicationWithBundleIdentifier(&NSString::from_str(id))
                .and_then(|url| url.path());
            let icon = path.map(|path| NSWorkspace::sharedWorkspace().iconForFile(&path));
            Row {
                id: (*id).into(),
                name: name.into(),
                icon,
                playing,
                recording: false,
                filtered,
            }
        })
        .collect();
    let voices = State {
        phase: Phase::Voices,
        mode: Some(Mode::EveryVoice),
        delay: 38,
        output: "MacBook Air Speakers".into(),
        simpler: false,
        background: 0.0,
        apps,
        login: false,
        shortcut: true,
        picture: true,
        sound: Some(sound),
    };
    let speaker = |phase| State {
        phase,
        mode: Some(Mode::MainSpeaker),
        delay: 78,
        background: 0.25,
        ..voices.clone()
    };
    let still = |phase, mode| State {
        phase,
        mode,
        sound: None,
        apps: Vec::new(),
        ..voices.clone()
    };
    // A call in Safari, while the Mac is too slow for the voice network.
    let mut in_a_call = voices.apps.clone();
    in_a_call[0].recording = true;
    let simpler = |state: State| State {
        delay: state.delay + 7,
        simpler: true,
        apps: in_a_call.clone(),
        ..state
    };
    let states = [
        ("1-voices", voices.clone()),
        ("2-listening", speaker(Phase::Listening)),
        ("3-following", speaker(Phase::Following)),
        (
            "4-off",
            State {
                apps: voices.apps.clone(),
                ..still(Phase::Off, None)
            },
        ),
        ("5-welcome", still(Phase::Welcome, Some(Mode::EveryVoice))),
        (
            "6-not-allowed",
            still(Phase::NotAllowed, Some(Mode::EveryVoice)),
        ),
        ("7-ready", still(Phase::Ready, Some(Mode::EveryVoice))),
        ("9-asking", still(Phase::Asking, Some(Mode::EveryVoice))),
        (
            "8-failed",
            still(
                Phase::Failed("starting playback failed (-50)".into()),
                Some(Mode::EveryVoice),
            ),
        ),
        ("10-simpler-voices", simpler(voices.clone())),
        ("11-simpler-following", simpler(speaker(Phase::Following))),
        ("12-without-speaker", speaker(Phase::WithoutSpeaker)),
    ];
    let nobody = NSObject::new();
    // SAFETY: constants of AppKit.
    for (tone, name) in [
        ("light", unsafe { NSAppearanceNameAqua }),
        ("dark", unsafe { NSAppearanceNameDarkAqua }),
    ] {
        for (file, state) in &states {
            let dashboard = Dashboard::new(mtm, &nobody);
            dashboard
                .window
                .setAppearance(NSAppearance::appearanceNamed(name).as_deref());
            dashboard.update(state);
            dashboard.scope.advance(1.0);
            dashboard.scope.advance(1.02);
            save(
                &dashboard.window,
                &folder.join(format!("{file}-{tone}.png")),
            )?;
        }
    }
    Ok(())
}

/// Runs a clip through the filter, so that the picture shows real loudness.
fn heard(clip: &Path) -> Result<Arc<Shared>, AnyError> {
    let (mut sound, rate) = crate::read(clip)?;
    let shared = Arc::new(Shared::default());
    let networks = Networks::load(Mode::EveryVoice, true, &crate::models())?;
    let pipeline = Pipeline::new(f64::from(rate), 120, networks, shared.clone())?;
    let mut pipeline = pipeline.patient();
    sound
        .chunks_mut(120)
        .for_each(|block| pipeline.process(block));
    Ok(shared)
}

fn save(window: &NSWindow, file: &Path) -> Result<(), AnyError> {
    let content = window.contentView().ok_or("the window is empty")?;
    content.layoutSubtreeIfNeeded();
    // The view around it draws the title bar and the paper.
    // SAFETY: the window keeps it for as long as it lives.
    let view = unsafe { content.superview() }.unwrap_or(content);
    let all = view.bounds();
    let image = view
        .bitmapImageRepForCachingDisplayInRect(all)
        .ok_or("no room for the image")?;
    view.cacheDisplayInRect_toBitmapImageRep(all, &image);
    // SAFETY: PNG needs no properties.
    let data = unsafe {
        image.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    };
    let data: Retained<_> = data.ok_or("the image could not be written")?;
    Ok(std::fs::write(file, data.to_vec())?)
}

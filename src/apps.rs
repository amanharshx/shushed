//! The apps that play sound, as the user knows them, and the processes that keep their own sound.
//!
//! A browser plays through a helper process, and Safari through a system one. macOS knows which app each of them works
//! for, so all of an app's processes are listed as one.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_void};
use std::mem;

use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};

use crate::hal::{self, AudioObject};

#[derive(Clone)]
pub struct App {
    /// The bundle identifier, such as `com.google.Chrome`. Stays the same between launches.
    pub id: String,
    pub name: String,
    pub playing: bool,
    /// It uses a microphone, so it keeps its own sound.
    pub recording: bool,
    pub processes: Vec<AudioObject>,
    pub running: Retained<NSRunningApplication>,
}

/// The processes that keep their own sound.
pub struct LeftOut {
    pub processes: Vec<AudioObject>,
    /// Whether that may end soon for some of them, because their app uses a microphone.
    pub in_a_call: bool,
}

/// What is behind a process id.
#[derive(Clone)]
struct Process {
    /// Where its program is, and the program's own bundle identifier. Empty if macOS does not say.
    program: String,
    bundle: String,
    /// The app it works for.
    app: Option<App>,
}

thread_local! {
    /// What is behind each process, by its id and its sound object. It never changes, and asking macOS again every second would
    /// hold up the window. Either of the two can come back with something else behind it, but hardly both.
    static KNOWN: RefCell<HashMap<(i32, AudioObject), Process>> = RefCell::default();
}

/// Apps that use sound, by name. This one is left out, and so are background parts of macOS.
pub fn list() -> hal::Result<Vec<App>> {
    let mut apps: Vec<App> = Vec::new();
    for (object, process) in processes()? {
        let Some(owner) = process.app else { continue };
        // Most of them do nothing, and then one question is enough.
        let runs = hal::is_running(object);
        let (playing, recording) = (
            runs && hal::is_playing(object),
            runs && hal::is_recording(object),
        );
        match apps.iter_mut().find(|app| app.id == owner.id) {
            Some(app) => {
                app.playing |= playing;
                app.recording |= recording;
                app.processes.push(object);
            }
            None => apps.push(App {
                playing,
                recording,
                processes: vec![object],
                ..owner
            }),
        }
    }
    apps.sort_by_key(|app| app.name.to_lowercase());
    Ok(apps)
}

/// The processes to leave out: this one and its other copies, or a filter would hear itself, and those that `keep_their_sound`.
pub fn left_out(left_alone: &[String]) -> hal::Result<LeftOut> {
    let ourselves = hal::process(std::process::id() as i32)?;
    let name = hal::bundle_id(ourselves).unwrap_or_default();
    let (ours, others): (Vec<_>, Vec<_>) = processes()?
        .into_iter()
        .partition(|(object, one)| *object == ourselves || !name.is_empty() && one.bundle == name);
    let mut left_out = keep_their_sound(&others, left_alone, hal::is_recording);
    left_out
        .processes
        .extend(ours.iter().map(|(object, _)| *object));
    left_out.processes.sort_unstable();
    Ok(left_out)
}

/// Those whose app the user leaves alone, and those that `keeps_its_sound`.
fn keep_their_sound(
    processes: &[(AudioObject, Process)],
    left_alone: &[String],
    is_recording: impl Fn(AudioObject) -> bool,
) -> LeftOut {
    let of_apps = processes
        .iter()
        .filter_map(|(object, process)| Some((*object, process.app.as_ref()?.id.as_str())));
    let recording: Vec<&str> = of_apps
        .filter(|(object, _)| is_recording(*object))
        .map(|(_, app)| app)
        .collect();
    let keep = processes.iter().filter(|(_, process)| {
        let app = process.app.as_ref().map(|app| &app.id);
        let records = app.map(|app| recording.contains(&app.as_str()));
        app.is_some_and(|app| left_alone.contains(app))
            || keeps_its_sound(&process.program, &process.bundle, records)
    });
    LeftOut {
        processes: keep.map(|(object, _)| *object).collect(),
        in_a_call: !recording.is_empty(),
    }
}

/// Whether a process keeps its own sound, whatever the user has chosen. `app_records` is whether its app uses a microphone,
/// if it works for an app.
///
/// During a call macOS turns down everybody but the app that has the microphone, so the caller must not come out of this
/// one. FaceTime plays through a part of macOS that no list shows. And of most alert sounds the filter leaves nothing.
fn keeps_its_sound(program: &str, bundle: &str, app_records: Option<bool>) -> bool {
    // It plays what an iPhone sends to this Mac with AirPlay.
    const AIRPLAY: &str = "com.apple.controlcenter";
    let of_macos = ["/System/", "/usr/libexec/", "/usr/sbin/"]
        .iter()
        .any(|folder| program.starts_with(folder));
    app_records.unwrap_or(of_macos && bundle != AIRPLAY)
}

/// Every process that uses sound.
fn processes() -> hal::Result<Vec<(AudioObject, Process)>> {
    let ids: Vec<_> = hal::processes()?
        .into_iter()
        .filter_map(|object| Some((hal::process_id(object).ok()?, object)))
        .collect();
    KNOWN.with_borrow_mut(|known| {
        known.retain(|one, _| ids.contains(one));
        // The controller asks once a second, and what macOS leaves behind each time would pile up on its thread.
        autoreleasepool(|_| {
            let all = ids.into_iter().map(|(id, object)| {
                let process = known.entry((id, object)).or_insert_with(|| Process {
                    program: program_of(id),
                    bundle: String::new(),
                    app: None,
                });
                // An app that has just been opened may not be known as one yet, and a new process may have no name yet.
                if process.app.is_none() {
                    process.app = owner_of(id);
                }
                if process.bundle.is_empty() {
                    process.bundle = hal::bundle_id(object).unwrap_or_default();
                }
                (object, process.clone())
            });
            Ok(all.collect())
        })
    })
}

/// The app that a process works for, unless it is this one or a background part of macOS.
fn owner_of(process: i32) -> Option<App> {
    let owner = responsible_for(process);
    let running = NSRunningApplication::runningApplicationWithProcessIdentifier(owner)?;
    let background = running.activationPolicy() == NSApplicationActivationPolicy::Prohibited;
    if background || owner == std::process::id() as i32 {
        return None;
    }
    Some(App {
        id: running.bundleIdentifier()?.to_string(),
        name: running.localizedName()?.to_string(),
        playing: false,
        recording: false,
        processes: Vec::new(),
        running,
    })
}

/// The path of a process's program.
fn program_of(process: i32) -> String {
    /// What <sys/proc_info.h> asks for.
    const LONGEST: usize = 4096;
    unsafe extern "C" {
        fn proc_pidpath(process: i32, path: *mut c_void, room: u32) -> i32;
    }
    let mut path = vec![0u8; LONGEST];
    // SAFETY: macOS writes at most `LONGEST` bytes and returns how many, or 0 if the process has gone.
    let length = unsafe { proc_pidpath(process, path.as_mut_ptr().cast(), LONGEST as u32) };
    path.truncate(length.max(0) as usize);
    String::from_utf8_lossy(&path).into_owned()
}

/// The process that `pid` works for, or `pid` itself. Activity Monitor groups processes the same way.
fn responsible_for(pid: i32) -> i32 {
    type Responsible = unsafe extern "C" fn(i32) -> i32;
    unsafe extern "C" {
        fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const ANYWHERE: *mut c_void = -2isize as *mut c_void;
    const NAME: &CStr = c"responsibility_get_pid_responsible_for_pid";
    // SAFETY: the name ends in NUL, and a function macOS no longer has comes back as null.
    let owner = unsafe {
        let symbol = dlsym(ANYWHERE, NAME.as_ptr());
        if symbol.is_null() {
            pid
        } else {
            mem::transmute::<*mut c_void, Responsible>(symbol)(pid)
        }
    };
    if owner > 0 { owner } else { pid }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_belongs_to_macos_and_works_for_no_app_keeps_its_sound() {
        for (program, bundle, keeps) in [
            (
                "/usr/sbin/systemsoundserverd",
                "com.apple.systemsoundserverd",
                true,
            ),
            (
                "/usr/libexec/avconferenced",
                "com.apple.avconferenced",
                true,
            ),
            (
                "/System/Library/PrivateFrameworks/HearingCore.framework/heard",
                "com.apple.accessibility.heard",
                true,
            ),
            // AirPlay from an iPhone.
            (
                "/System/Library/CoreServices/ControlCenter.app/Contents/MacOS/ControlCenter",
                "com.apple.controlcenter",
                false,
            ),
            // Music can come from these.
            ("/usr/bin/afplay", "", false),
            ("/opt/homebrew/bin/mpd", "", false),
            ("/usr/local/libexec/player", "", false),
            ("/Users/me/System/player", "", false),
            ("", "", false),
        ] {
            assert_eq!(keeps_its_sound(program, bundle, None), keeps, "{program}");
        }
    }

    #[test]
    fn a_process_that_works_for_an_app_keeps_its_sound_only_while_the_app_records() {
        for program in [
            "/System/Applications/Music.app/Contents/MacOS/Music",
            "/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.GPU.xpc",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ] {
            assert!(!keeps_its_sound(program, "", Some(false)), "{program}");
            assert!(keeps_its_sound(program, "", Some(true)), "{program}");
        }
    }

    #[test]
    fn one_process_with_the_microphone_is_enough_for_the_whole_app() {
        let process = |program: &str, app: Option<&str>| Process {
            program: program.into(),
            bundle: String::new(),
            app: app.map(|id| App {
                id: id.into(),
                name: id.into(),
                playing: false,
                recording: false,
                processes: Vec::new(),
                running: NSRunningApplication::currentApplication(),
            }),
        };
        let processes = [
            (1, process("/Applications/Browser", Some("browser"))),
            (2, process("/Applications/Browser Helper", Some("browser"))),
            (3, process("/Applications/Player", Some("player"))),
            (4, process("/usr/sbin/systemsoundserverd", None)),
            (5, process("/Applications/Studio", Some("studio"))),
            (6, process("/usr/bin/afplay", None)),
        ];
        let studio = ["studio".to_string()];
        for (recording, keep, in_a_call) in [
            (vec![], vec![4, 5], false),
            (vec![2], vec![1, 2, 4, 5], true),
            // A background process with the microphone is no call.
            (vec![6], vec![4, 5], false),
        ] {
            let found = keep_their_sound(&processes, &studio, |one| recording.contains(&one));
            assert_eq!(found.processes, keep, "while {recording:?} record");
            assert_eq!(found.in_a_call, in_a_call, "while {recording:?} record");
        }
    }
}

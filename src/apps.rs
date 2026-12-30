//! The apps that play sound, as the user knows them.
//!
//! A browser plays through a helper process, and Safari through a system one. macOS knows which app each of them works
//! for, so all of an app's processes are listed as one.

use std::ffi::{CStr, c_char, c_void};
use std::mem;

use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};

use crate::hal::{self, AudioObject};

pub struct App {
    /// The bundle identifier, such as `com.google.Chrome`. Stays the same between launches.
    pub id: String,
    pub name: String,
    pub playing: bool,
    pub processes: Vec<AudioObject>,
    pub running: Retained<NSRunningApplication>,
}

/// Apps that use sound, by name. This one is left out, and so are background parts of macOS.
pub fn list() -> Vec<App> {
    let mut apps: Vec<App> = Vec::new();
    for process in hal::processes().unwrap_or_default() {
        let Ok(pid) = hal::process_id(process) else {
            continue;
        };
        let owner = responsible_for(pid);
        if owner == std::process::id() as i32 {
            continue;
        }
        let Some(running) = NSRunningApplication::runningApplicationWithProcessIdentifier(owner)
        else {
            continue;
        };
        if running.activationPolicy() == NSApplicationActivationPolicy::Prohibited {
            continue;
        }
        let (Some(id), Some(name)) = (running.bundleIdentifier(), running.localizedName()) else {
            continue;
        };
        let (id, playing) = (id.to_string(), hal::is_playing(process));
        match apps.iter_mut().find(|app| app.id == id) {
            Some(app) => {
                app.playing |= playing;
                app.processes.push(process);
            }
            None => apps.push(App {
                id,
                name: name.to_string(),
                playing,
                processes: vec![process],
                running,
            }),
        }
    }
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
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

//! The apps that play sound, as the user knows them.
//!
//! A browser plays through a helper process, and Safari through a system one. macOS knows which app each of them works
//! for, so all of an app's processes are listed as one.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::ffi::{CStr, c_char, c_void};
use std::mem;

use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication};

use crate::hal::{self, AudioObject};

#[derive(Clone)]
pub struct App {
    /// The bundle identifier, such as `com.google.Chrome`. Stays the same between launches.
    pub id: String,
    pub name: String,
    pub playing: bool,
    pub processes: Vec<AudioObject>,
    pub running: Retained<NSRunningApplication>,
}

thread_local! {
    /// The app behind each process id. It never changes, and asking macOS again every second would hold up the window.
    static OWNERS: RefCell<HashMap<i32, App>> = RefCell::default();
}

/// Apps that use sound, by name. This one is left out, and so are background parts of macOS.
pub fn list() -> hal::Result<Vec<App>> {
    // Not by the number of the sound object: after a restart of the audio service another app may have it.
    let processes: Vec<_> = hal::processes()?
        .into_iter()
        .filter_map(|process| Some((hal::process_id(process).ok()?, process)))
        .collect();
    OWNERS.with_borrow_mut(|owners| {
        owners.retain(|id, _| processes.iter().any(|(known, _)| known == id));
        let mut apps: Vec<App> = Vec::new();
        for (id, process) in processes {
            let owner = match owners.entry(id) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(new) => match owner_of(id) {
                    Some(app) => new.insert(app),
                    None => continue,
                },
            };
            let playing = hal::is_playing(process);
            match apps.iter_mut().find(|app| app.id == owner.id) {
                Some(app) => {
                    app.playing |= playing;
                    app.processes.push(process);
                }
                None => apps.push(App {
                    playing,
                    processes: vec![process],
                    ..owner.clone()
                }),
            }
        }
        apps.sort_by_key(|app| app.name.to_lowercase());
        Ok(apps)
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
        processes: Vec::new(),
        running,
    })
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

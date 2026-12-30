//! Whether macOS lets this app hear what others play.
//!
//! It matters before we start: without permission a tap still mutes the other apps but delivers silence, so the Mac
//! would go quiet with no error. macOS has no public call to ask, so this uses the private ones (the TCC framework).
//! If a future macOS drops them the answer is `Unknown`, and macOS shows its own prompt when capture starts.

use std::env;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::mem;
use std::process::Command;
use std::sync::mpsc;

use block2::{DynBlock, RcBlock};
use objc2::runtime::Bool;
use objc2_foundation::NSString;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Allowed = 0,
    Denied = 1,
    Unknown = 2,
}

const SERVICE: &str = "kTCCServiceAudioCapture";

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

fn tcc(name: &CStr) -> Option<*mut c_void> {
    const NOW: c_int = 2;
    // SAFETY: both strings end in NUL, and a missing library or symbol comes back as null.
    let symbol = unsafe {
        let library = dlopen(
            c"/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC".as_ptr(),
            NOW,
        );
        if library.is_null() {
            library
        } else {
            dlsym(library, name.as_ptr())
        }
    };
    (!symbol.is_null()).then_some(symbol)
}

/// What the user has decided by now. macOS keeps telling a running app what it said first, whatever the user has changed
/// since, and only a new process hears the truth. Takes about 10 ms.
pub fn check() -> Permission {
    in_a_new_process().unwrap_or_else(answer)
}

fn in_a_new_process() -> Option<Permission> {
    let mut question = Command::new(env::current_exe().ok()?);
    match question.arg("permission").status().ok()?.code()? {
        0 => Some(Permission::Allowed),
        1 => Some(Permission::Denied),
        2 => Some(Permission::Unknown),
        _ => None,
    }
}

/// What macOS says to this process.
pub fn answer() -> Permission {
    type Preflight = unsafe extern "C" fn(*const NSString, *const c_void) -> c_int;
    let Some(symbol) = tcc(c"TCCAccessPreflight") else {
        return Permission::Unknown;
    };
    let service = NSString::from_str(SERVICE);
    // SAFETY: the signature AudioCap and other tools use for this call.
    match unsafe { mem::transmute::<*mut c_void, Preflight>(symbol)(&*service, std::ptr::null()) } {
        0 => Permission::Allowed,
        1 => Permission::Denied,
        _ => Permission::Unknown,
    }
}

/// Shows macOS's prompt if the user has not been asked yet, and waits for the answer. Not for the main thread.
pub fn request() -> Permission {
    type Request =
        unsafe extern "C" fn(*const NSString, *const c_void, *const DynBlock<dyn Fn(Bool)>);
    let known = check();
    if known != Permission::Unknown {
        return known;
    }
    let Some(symbol) = tcc(c"TCCAccessRequest") else {
        return Permission::Unknown;
    };
    let (answer, answered) = mpsc::channel();
    let done = RcBlock::new(move |allowed: Bool| {
        let _ = answer.send(allowed.as_bool());
    });
    let service = NSString::from_str(SERVICE);
    // SAFETY: as above. macOS copies the block and calls it once, on a thread of its own.
    unsafe { mem::transmute::<*mut c_void, Request>(symbol)(&*service, std::ptr::null(), &*done) };
    match answered.recv() {
        Ok(true) => Permission::Allowed,
        Ok(false) => Permission::Denied,
        Err(_) => Permission::Unknown,
    }
}

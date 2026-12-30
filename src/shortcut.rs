//! Control-Command-V, in every app. macOS needs no permission for this kind of shortcut.

use std::cell::OnceCell;
use std::ffi::{c_ulong, c_void};
use std::ptr;

use objc2::MainThreadMarker;

#[repr(C)]
#[derive(Clone, Copy)]
struct EventType {
    class: u32,
    kind: u32,
}

/// `EventHotKeyID`, passed by value.
#[repr(C)]
#[derive(Clone, Copy)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

type Handler = unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> *mut c_void;
    fn InstallEventHandler(
        target: *mut c_void,
        handler: Handler,
        count: c_ulong,
        types: *const EventType,
        context: *mut c_void,
        installed: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        key: u32,
        modifiers: u32,
        id: HotKeyId,
        target: *mut c_void,
        options: u32,
        out: *mut *mut c_void,
    ) -> i32;
    fn UnregisterEventHotKey(key: *mut c_void) -> i32;
}

const V: u32 = 9;
const COMMAND: u32 = 1 << 8;
const CONTROL: u32 = 1 << 12;
const SIGNATURE: u32 = u32::from_be_bytes(*b"vcbg");

thread_local! {
    static PRESSED: OnceCell<Box<dyn Fn()>> = const { OnceCell::new() };
}

unsafe extern "C" fn pressed(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> i32 {
    PRESSED.with(|action| {
        if let Some(action) = action.get() {
            action();
        }
    });
    0
}

/// Sets what the shortcut does. Call once, before the first `Shortcut`.
pub fn on_press(_main: MainThreadMarker, action: impl Fn() + 'static) {
    if PRESSED.with(|slot| slot.set(Box::new(action)).is_err()) {
        return;
    }
    let event = EventType {
        class: u32::from_be_bytes(*b"keyb"),
        kind: 5,
    }; // a hot key was pressed
    // SAFETY: on the main thread, with the layouts of <Carbon/CarbonEvents.h>. The handler stays for good.
    unsafe {
        InstallEventHandler(
            GetApplicationEventTarget(),
            pressed,
            1,
            &event,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
}

/// The shortcut works for as long as this exists.
pub struct Shortcut(*mut c_void);

impl Shortcut {
    /// `None` if another app already has it.
    pub fn new(_main: MainThreadMarker) -> Option<Self> {
        let mut key = ptr::null_mut();
        let id = HotKeyId {
            signature: SIGNATURE,
            id: 1,
        };
        // SAFETY: on the main thread; `key` is only kept if macOS set it.
        let status = unsafe {
            RegisterEventHotKey(
                V,
                COMMAND | CONTROL,
                id,
                GetApplicationEventTarget(),
                0,
                &mut key,
            )
        };
        (status == 0 && !key.is_null()).then_some(Self(key))
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        // SAFETY: registered in `new` and removed once.
        unsafe { UnregisterEventHotKey(self.0) };
    }
}

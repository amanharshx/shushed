//! What macOS has to know about a thread whose answers are due at a fixed time. All times are in seconds.

use std::ffi::{c_char, c_void};
use std::ptr;

/// A promise of os/workgroup.h to recognise a thread that has joined.
#[repr(C)]
struct Token {
    signature: u32,
    rest: [u8; 36],
}

unsafe extern "C" {
    fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
    fn mach_absolute_time() -> u64;
    fn pthread_self() -> *mut c_void;
    fn pthread_mach_thread_np(thread: *mut c_void) -> u32;
    fn thread_policy_set(thread: u32, flavor: u32, policy: *const u32, count: u32) -> i32;
    fn os_workgroup_join(group: *mut c_void, token: *mut Token) -> i32;
    fn os_workgroup_leave(group: *mut c_void, token: *mut Token);
    fn os_workgroup_interval_start(
        group: *mut c_void,
        start: u64,
        deadline: u64,
        data: *mut c_void,
    ) -> i32;
    fn os_workgroup_interval_finish(group: *mut c_void, data: *mut c_void) -> i32;
    fn os_release(object: *mut c_void);
}

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioWorkIntervalCreate(
        name: *const c_char,
        clock: u32,
        attributes: *const c_void,
    ) -> *mut c_void;
}

/// Seconds as ticks of macOS's clock.
fn ticks(seconds: f64) -> u64 {
    let mut ratio = [1u32; 2];
    // SAFETY: two u32, as <mach/mach_time.h> documents.
    unsafe { mach_timebase_info(&mut ratio) };
    (seconds * 1e9 * f64::from(ratio[1]) / f64::from(ratio[0])) as u64
}

/// Gives this thread the scheduling macOS gives audio threads: it has work once in every `period`, and is done `limit` after
/// its turn came. Says whether macOS agrees. If not, the thread runs like any other.
pub fn run_like_audio(period: f64, limit: f64) -> bool {
    const TIME_CONSTRAINT: u32 = 2;
    let of = |seconds| ticks(seconds) as u32;
    // How long the work takes may not be more than the limit. The last one: it may be interrupted.
    let policy = [of(period), of(0.75 * limit), of(limit), 1];
    // SAFETY: plain calls on this thread, with the layout <mach/thread_policy.h> documents.
    unsafe {
        let this = pthread_mach_thread_np(pthread_self());
        thread_policy_set(this, TIME_CONSTRAINT, policy.as_ptr(), 4) == 0
    }
}

/// Tells macOS when each answer of this thread is due. It then runs the processor fast enough for that. Without it, macOS
/// slows the processor down for so little work, and the same answer takes nearly twice as long.
pub struct Deadline {
    group: *mut c_void,
    /// Boxed so that its address never changes.
    token: Box<Token>,
    limit: u64,
}

impl Deadline {
    /// For answers that are due `limit` after they were started. `None` if macOS refuses.
    pub fn new(limit: f64) -> Option<Self> {
        const MACH_ABSOLUTE_TIME: u32 = 32;
        let mut token = Box::new(Token {
            signature: 0,
            rest: [0; 36],
        });
        // SAFETY: the name ends with a zero, no attributes are allowed, and `token` has the size os/workgroup.h asks for.
        unsafe {
            let name = c"voice network".as_ptr();
            let group = AudioWorkIntervalCreate(name, MACH_ABSOLUTE_TIME, ptr::null());
            if group.is_null() {
                return None;
            }
            if os_workgroup_join(group, &mut *token) != 0 {
                os_release(group);
                return None;
            }
            Some(Self {
                group,
                token,
                limit: ticks(limit),
            })
        }
    }

    /// Runs `work`, which starts now.
    pub fn meet<T>(&self, work: impl FnOnce() -> T) -> T {
        // SAFETY: this thread has joined the group, because a `Deadline` cannot leave the thread that made it. The calls
        // come in pairs. When one is refused, the work is only slower.
        unsafe {
            let now = mach_absolute_time();
            os_workgroup_interval_start(self.group, now, now + self.limit, ptr::null_mut());
            let done = work();
            os_workgroup_interval_finish(self.group, ptr::null_mut());
            done
        }
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        // SAFETY: on the thread that joined. macOS ends the process if a thread ends without leaving.
        unsafe {
            os_workgroup_leave(self.group, &mut *self.token);
            os_release(self.group);
        }
    }
}

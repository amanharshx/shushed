//! Whether this Mac runs on its battery.

/// Also true while it runs on the battery of an emergency power supply.
pub fn is_in_use() -> bool {
    /// What <IOKit/ps/IOPowerSources.h> has for a Mac that is plugged in. Otherwise it is the time that is left, or -1.
    const UNLIMITED: f64 = -2.0;
    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPSGetTimeRemainingEstimate() -> f64;
    }
    // SAFETY: it takes nothing and returns a number.
    unsafe { IOPSGetTimeRemainingEstimate() != UNLIMITED }
}

//! Paper, ink and one red: the voice.

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSColor};
use objc2_foundation::NSArray;
use std::ptr::NonNull;

fn colour([red, green, blue]: [u8; 3], alpha: f64) -> Retained<NSColor> {
    let part = |value: u8| f64::from(value) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(part(red), part(green), part(blue), alpha)
}

/// A colour that changes with light and dark mode.
fn adaptive(light: ([u8; 3], f64), dark: ([u8; 3], f64)) -> Retained<NSColor> {
    let (light, dark) = (colour(light.0, light.1), colour(dark.0, dark.1));
    let choose = RcBlock::new(move |appearance: NonNull<NSAppearance>| {
        // SAFETY: AppKit passes the appearance it is drawing with, and the names are constants.
        let is_dark = unsafe {
            let names = NSArray::from_slice(&[NSAppearanceNameAqua, NSAppearanceNameDarkAqua]);
            appearance
                .as_ref()
                .bestMatchFromAppearancesWithNames(&names)
                .is_some_and(|name| &*name == NSAppearanceNameDarkAqua)
        };
        NonNull::from(if is_dark { &*dark } else { &*light })
    });
    // SAFETY: the block returns colours it owns, and so outlive every call.
    unsafe { NSColor::colorWithName_dynamicProvider(None, &choose) }
}

/// What the listener hears.
pub fn voice() -> Retained<NSColor> {
    adaptive(([0xE2, 0x3D, 0x28], 1.0), ([0xFF, 0x5B, 0x42], 1.0))
}

/// Everything else that plays.
pub fn quiet() -> Retained<NSColor> {
    adaptive(([0x1C, 0x19, 0x17], 0.16), ([0xF6, 0xF1, 0xE7], 0.2))
}

pub fn paper() -> Retained<NSColor> {
    adaptive(([0xF7, 0xF3, 0xEA], 1.0), ([0x1B, 0x19, 0x17], 1.0))
}

/// Headlines and names.
pub fn ink() -> Retained<NSColor> {
    adaptive(([0x1C, 0x19, 0x17], 1.0), ([0xF6, 0xF1, 0xE7], 1.0))
}

/// Everything that explains. Dark enough to read easily on paper (above 4.5 to 1).
pub fn faded_ink() -> Retained<NSColor> {
    adaptive(([0x6B, 0x63, 0x5B], 1.0), ([0xAA, 0xA1, 0x96], 1.0))
}

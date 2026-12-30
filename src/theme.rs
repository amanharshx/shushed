//! Paper, ink and one red: the voice.

use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceNameAccessibilityHighContrastAqua,
    NSAppearanceNameAccessibilityHighContrastDarkAqua, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSColor,
};
use objc2_foundation::NSArray;

fn colour([red, green, blue]: [u8; 3], alpha: f64) -> Retained<NSColor> {
    let part = |value: u8| f64::from(value) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(part(red), part(green), part(blue), alpha)
}

type Shade = ([u8; 3], f64);

/// A colour for light mode, for dark mode, and for both when the user asks macOS for more contrast.
fn adaptive(shades: [Shade; 4]) -> Retained<NSColor> {
    let shades = shades.map(|(rgb, alpha)| colour(rgb, alpha));
    let choose = RcBlock::new(move |appearance: NonNull<NSAppearance>| {
        // SAFETY: AppKit passes the appearance it is drawing with, and the names are constants.
        let at = unsafe {
            let names = [
                NSAppearanceNameAqua,
                NSAppearanceNameDarkAqua,
                NSAppearanceNameAccessibilityHighContrastAqua,
                NSAppearanceNameAccessibilityHighContrastDarkAqua,
            ];
            let all = NSArray::from_slice(&names);
            let best = appearance.as_ref().bestMatchFromAppearancesWithNames(&all);
            names.iter().position(|name| best.as_deref() == Some(name))
        };
        NonNull::from(&*shades[at.unwrap_or(0)])
    });
    // SAFETY: the block returns colours it owns, and so outlive every call.
    unsafe { NSColor::colorWithName_dynamicProvider(None, &choose) }
}

const PAPER: [Shade; 2] = [([0xF7, 0xF3, 0xEA], 1.0), ([0x1B, 0x19, 0x17], 1.0)];
const INK: [Shade; 2] = [([0x1C, 0x19, 0x17], 1.0), ([0xF6, 0xF1, 0xE7], 1.0)];

pub fn paper() -> Retained<NSColor> {
    adaptive([PAPER[0], PAPER[1], PAPER[0], PAPER[1]])
}

/// Headlines and names.
pub fn ink() -> Retained<NSColor> {
    adaptive([INK[0], INK[1], INK[0], INK[1]])
}

/// Everything that explains. Dark enough to read easily on paper (above 4.5 to 1).
pub fn faded_ink() -> Retained<NSColor> {
    let faded = [([0x6B, 0x63, 0x5B], 1.0), ([0xAA, 0xA1, 0x96], 1.0)];
    adaptive([faded[0], faded[1], INK[0], INK[1]])
}

/// What the listener hears.
pub fn voice() -> Retained<NSColor> {
    let red = [([0xE2, 0x3D, 0x28], 1.0), ([0xFF, 0x5B, 0x42], 1.0)];
    adaptive([red[0], red[1], ([0xB8, 0x22, 0x10], 1.0), red[1]])
}

/// Everything else that plays.
pub fn quiet() -> Retained<NSColor> {
    let ink = |at: usize, alpha| (INK[at].0, alpha);
    adaptive([ink(0, 0.16), ink(1, 0.2), ink(0, 0.5), ink(1, 0.5)])
}

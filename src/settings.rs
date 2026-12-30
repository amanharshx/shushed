//! What the user chose, kept between launches.

use objc2::runtime::AnyObject;
use objc2_foundation::{NSArray, NSNumber, NSString, NSUserDefaults};

use crate::engine::Mode;

/// The choices in the order the window and the menu show them.
pub const MODES: [(&str, Option<Mode>); 3] = [
    ("Off", None),
    ("Voices", Some(Mode::EveryVoice)),
    ("Main Speaker", Some(Mode::MainSpeaker)),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub mode: Option<Mode>,
    /// How much of everything else to leave in, from 0 to 1.
    pub background: f32,
    /// Bundle identifiers of apps that keep their own sound.
    pub left_alone: Vec<String>,
    /// Whether the keyboard shortcut is on.
    pub shortcut: bool,
    /// Whether the picture of the sound moves.
    pub picture: bool,
}

impl Settings {
    pub fn load() -> Self {
        let store = NSUserDefaults::standardUserDefaults();
        let number = |key: &str| {
            let value = store.objectForKey(&NSString::from_str(key))?;
            value.downcast::<NSNumber>().ok()
        };
        let mode = number("mode").map_or(1, |n| n.as_usize());
        Self {
            mode: MODES
                .get(mode)
                .map_or(Some(Mode::EveryVoice), |(_, mode)| *mode),
            background: number("background").map_or(0.0, |n| n.as_f32().clamp(0.0, 1.0)),
            left_alone: store
                .stringArrayForKey(&NSString::from_str("leftAlone"))
                .map_or_else(Vec::new, |ids| {
                    ids.iter().map(|id| id.to_string()).collect()
                }),
            shortcut: number("shortcut").is_none_or(|n| n.as_bool()),
            picture: number("picture").is_none_or(|n| n.as_bool()),
        }
    }

    pub fn save(&self) {
        let store = NSUserDefaults::standardUserDefaults();
        let put = |key: &str, value: &AnyObject| {
            // SAFETY: numbers, and an array of strings, are property list values.
            unsafe { store.setObject_forKey(Some(value), &NSString::from_str(key)) };
        };
        let mode = MODES
            .iter()
            .position(|(_, mode)| *mode == self.mode)
            .unwrap_or(0);
        let ids: Vec<_> = self
            .left_alone
            .iter()
            .map(|id| NSString::from_str(id))
            .collect();
        put("mode", &NSNumber::new_usize(mode));
        put("background", &NSNumber::new_f32(self.background));
        put("leftAlone", &NSArray::from_retained_slice(&ids));
        put("shortcut", &NSNumber::new_bool(self.shortcut));
        put("picture", &NSNumber::new_bool(self.picture));
    }
}

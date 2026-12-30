//! What the user chose, kept between launches.

use objc2::runtime::AnyObject;
use objc2_app_kit::NSWorkspace;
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
    /// What "on" means while it is off.
    pub last_mode: Mode,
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
        Self::load_from(&NSUserDefaults::standardUserDefaults())
    }

    pub fn save(&self) {
        self.save_to(&NSUserDefaults::standardUserDefaults());
    }

    fn load_from(store: &NSUserDefaults) -> Self {
        let number = |key: &str| {
            let value = store.objectForKey(&NSString::from_str(key))?;
            value.downcast::<NSNumber>().ok()
        };
        let chosen = |key| MODES.get(number(key)?.as_usize()).map(|(_, mode)| *mode);
        let mode = chosen("mode").unwrap_or(Some(Mode::EveryVoice));
        Self {
            mode,
            last_mode: mode
                .or(chosen("lastMode").flatten())
                .unwrap_or(Mode::EveryVoice),
            background: number("background").map_or(0.0, |n| n.as_f32().clamp(0.0, 1.0)),
            left_alone: store
                .stringArrayForKey(&NSString::from_str("leftAlone"))
                .map_or_else(Vec::new, |ids| {
                    ids.iter().map(|id| id.to_string()).collect()
                }),
            shortcut: number("shortcut").is_none_or(|n| n.as_bool()),
            // Until the user decides, macOS's own setting does.
            picture: number("picture").map_or_else(
                || !NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion(),
                |n| n.as_bool(),
            ),
        }
    }

    fn save_to(&self, store: &NSUserDefaults) {
        let put = |key: &str, value: &AnyObject| {
            // SAFETY: numbers, and an array of strings, are property list values.
            unsafe { store.setObject_forKey(Some(value), &NSString::from_str(key)) };
        };
        let place = |wanted| MODES.iter().position(|(_, mode)| *mode == wanted);
        let ids: Vec<_> = self
            .left_alone
            .iter()
            .map(|id| NSString::from_str(id))
            .collect();
        for (key, mode) in [("mode", self.mode), ("lastMode", Some(self.last_mode))] {
            put(key, &NSNumber::new_usize(place(mode).unwrap_or(0)));
        }
        put("background", &NSNumber::new_f32(self.background));
        put("leftAlone", &NSArray::from_retained_slice(&ids));
        put("shortcut", &NSNumber::new_bool(self.shortcut));
        put("picture", &NSNumber::new_bool(self.picture));
    }
}

#[cfg(test)]
mod tests {
    use objc2::AnyThread;

    use super::*;

    #[test]
    fn every_choice_survives_a_restart() {
        // Given a path, macOS keeps the settings there and not among the user's own.
        let file = std::env::temp_dir().join(format!("vaccuum-bg-test-{}", std::process::id()));
        let name = NSString::from_str(file.to_str().unwrap());
        let store =
            NSUserDefaults::initWithSuiteName(NSUserDefaults::alloc(), Some(&name)).unwrap();
        let first = Settings::load_from(&store);
        assert_eq!(
            (first.mode, first.background),
            (Some(Mode::EveryVoice), 0.0)
        );
        assert!(first.shortcut && first.left_alone.is_empty());
        let chosen = Settings {
            mode: Some(Mode::MainSpeaker),
            last_mode: Mode::MainSpeaker,
            background: 0.3,
            left_alone: vec!["com.example.music".into()],
            shortcut: false,
            picture: !first.picture,
        };
        chosen.save_to(&store);
        assert_eq!(Settings::load_from(&store), chosen);
        let off = Settings {
            mode: None,
            ..chosen
        };
        off.save_to(&store);
        assert_eq!(Settings::load_from(&store), off);
        store.removePersistentDomainForName(&name);
        let _ = std::fs::remove_file(file.with_extension("plist"));
    }
}

//! The menu bar item: off, every voice, or the main speaker only.

use std::cell::Cell;
use std::sync::atomic::Ordering::Relaxed;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSControlStateValueOff, NSControlStateValueOn,
    NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
    NSWorkspace,
};
use objc2_foundation::{
    NSObject, NSRunLoop, NSRunLoopCommonModes, NSString, NSTimer, NSURL, ns_string,
};

use crate::controller::{Controller, Status};
use crate::engine::Mode;

/// The three choices, in menu order. A menu item's tag is its place in this list.
const CHOICES: [(&str, Option<Mode>); 3] = [
    ("Off", None),
    ("Voices Only", Some(Mode::EveryVoice)),
    ("Main Speaker Only", Some(Mode::MainSpeaker)),
];

struct Items {
    controller: Controller,
    choice: Cell<usize>,
    icon: Retained<NSStatusItem>,
    status: Retained<NSMenuItem>,
    choices: [Retained<NSMenuItem>; 3],
    again: Retained<NSMenuItem>,
    settings: Retained<NSMenuItem>,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Items]
    struct Menu;

    impl Menu {
        #[unsafe(method(choose:))]
        fn choose(&self, item: &NSMenuItem) {
            self.pick(item.tag() as usize);
        }

        #[unsafe(method(chooseSpeakerAgain:))]
        fn choose_speaker_again(&self, _item: &NSMenuItem) {
            self.ivars().controller.choose_speaker_again();
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _item: &NSMenuItem) {
            let page = ns_string!("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture");
            if let Some(url) = NSURL::URLWithString(page) {
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }

        #[unsafe(method(refresh:))]
        fn refresh(&self, _timer: &NSTimer) {
            self.show();
        }
    }
);

impl Menu {
    fn pick(&self, choice: usize) {
        self.ivars().choice.set(choice);
        self.ivars().controller.set(CHOICES[choice].1);
        self.show();
    }

    fn show(&self) {
        let items = self.ivars();
        let mode = CHOICES[items.choice.get()].1;
        let status = items.controller.status();
        let text = match &status {
            Status::Off => "Playing everything".into(),
            Status::Starting => "Starting…".into(),
            Status::On(shared) => match (mode, shared.delay.load(Relaxed) / 1000) {
                (_, 0) => "Ready. Play something".into(),
                (Some(Mode::MainSpeaker), _) if !shared.locked.load(Relaxed) => {
                    "Listening for the main speaker…".into()
                }
                (Some(Mode::MainSpeaker), delay) => {
                    format!("Following the main speaker, {delay} ms behind")
                }
                (_, delay) => format!("Playing voices only, {delay} ms behind"),
            },
            Status::NotAllowed => "Not allowed to hear other apps".into(),
            Status::Failed(error) => format!("Stopped: {error}"),
        };
        items.status.setTitle(&NSString::from_str(&text));
        for (index, item) in items.choices.iter().enumerate() {
            item.setState(if index == items.choice.get() {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
        }
        let on = matches!(status, Status::On(_));
        items
            .again
            .setEnabled(on && mode == Some(Mode::MainSpeaker));
        items
            .settings
            .setHidden(!matches!(status, Status::NotAllowed));
        let symbol = if on {
            ns_string!("waveform")
        } else {
            ns_string!("waveform.slash")
        };
        if let Some(button) = items.icon.button(self.mtm()) {
            button.setImage(
                NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    symbol,
                    Some(ns_string!("Vaccuum BG")),
                )
                .as_deref(),
            );
        }
    }
}

/// Shows the menu bar item and runs until the user quits.
pub fn run(controller: Controller) {
    let mtm = MainThreadMarker::new().expect("main() runs on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let item = |title: &str, action, key: &str| {
        let item = NSMenuItem::new(mtm);
        item.setTitle(&NSString::from_str(title));
        // SAFETY: every action used here takes the sender as its only argument.
        unsafe { item.setAction(action) };
        item.setKeyEquivalent(&NSString::from_str(key));
        menu.addItem(&item);
        item
    };
    let status = item("", None, "");
    status.setEnabled(false);
    let settings = item("Allow in System Settings…", Some(sel!(openSettings:)), "");
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let choices = std::array::from_fn(|index| {
        let choice = item(
            CHOICES[index].0,
            Some(sel!(choose:)),
            &(index + 1).to_string(),
        );
        choice.setTag(index as isize);
        choice
    });
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let again = item(
        "Choose the Speaker Again",
        Some(sel!(chooseSpeakerAgain:)),
        "r",
    );
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    item("Quit Vaccuum BG", Some(sel!(terminate:)), "q"); // no target, so it goes to the application

    let icon = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    icon.setMenu(Some(&menu));
    let items = Items {
        controller,
        choice: Cell::new(0),
        icon,
        status,
        choices,
        again,
        settings,
    };
    let this = Menu::alloc(mtm).set_ivars(items);
    // SAFETY: `init` of NSObject, on a freshly allocated object.
    let this: Retained<Menu> = unsafe { msg_send![super(this), init] };
    let target: &AnyObject = &this;
    let items = this.ivars();
    for item in items.choices.iter().chain([&items.again, &items.settings]) {
        // SAFETY: `this` implements every action these items send, and lives until the app ends.
        unsafe { item.setTarget(Some(target)) };
    }
    this.pick(1);
    // Also while the menu is open, so that it says when a speaker has been found.
    // SAFETY: `refresh:` takes the timer as its only argument.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
            0.5,
            target,
            sel!(refresh:),
            None,
            true,
        );
        NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
    }
    app.run();
}

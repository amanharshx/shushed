//! The app: its window, its menus and its menu bar item, all showing one `State`.
//!
//! With the window open it is an ordinary app with a Dock icon. With the window closed it stays in the menu bar and keeps
//! filtering.

use std::cell::{Cell, OnceCell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::apps;
use crate::controller::{Controller, Status};
use crate::engine::Mode;
use crate::hal;
use crate::permission::{self, Permission};
use crate::settings::{MODES, Settings};
use crate::shortcut::{self, Shortcut};
use crate::window::{Dashboard, HoldButton, Phase, Row, State, checked};

struct Parts {
    controller: Controller,
    settings: RefCell<Settings>,
    dashboard: OnceCell<Dashboard>,
    menu: OnceCell<MenuBar>,
    shortcut: RefCell<Option<Shortcut>>,
    /// macOS has not been asked for permission, and neither has the user agreed to be asked.
    welcome: Cell<bool>,
    /// The apps to list: those that played something since the launch, in that order, and those the user has left alone.
    heard: RefCell<Vec<String>>,
    comparing: Cell<bool>,
    /// Whether macOS opens the app at login. See `ask_about_login`.
    login: Arc<AtomicBool>,
    /// The last headline VoiceOver was given.
    spoken: RefCell<String>,
    /// The main speaker has been found since Main Speaker was switched on.
    followed: Cell<bool>,
    apps: RefCell<Vec<Row>>,
    ticks: Cell<u32>,
}

/// The menu bar item and the parts of its menu that change.
struct MenuBar {
    item: Retained<NSStatusItem>,
    status: Retained<NSMenuItem>,
    /// In this menu and in the main menu, like the modes.
    again: [Retained<NSMenuItem>; 2],
    picture: Retained<NSMenuItem>,
    /// The three modes, in this menu and in the main menu.
    modes: [Retained<NSMenuItem>; 6],
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and this class does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Parts]
    struct App;

    unsafe impl NSObjectProtocol for App {}

    unsafe impl NSApplicationDelegate for App {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _notification: &NSNotification) {
            self.launch();
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopened(&self, _app: &NSApplication, _visible: Bool) -> Bool {
            self.open_window();
            Bool::NO
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn quits(&self, _notification: &NSNotification) {
            // Gives the apps their own sound back without a click, if that can be done quickly.
            let controller = &self.ivars().controller;
            controller.set(None);
            let asked = Instant::now();
            while !matches!(controller.status(), Status::Off) && asked.elapsed() < Duration::from_millis(300) {
                thread::sleep(Duration::from_millis(5));
            }
            NSUserDefaults::standardUserDefaults().synchronize();
            crate::leave(0)
        }
    }

    unsafe impl NSWindowDelegate for App {
        #[unsafe(method(windowWillClose:))]
        fn window_closes(&self, _notification: &NSNotification) {
            NSApplication::sharedApplication(self.mtm()).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            self.dashboard().scope.set_running(false);
            self.set_comparing(false);
        }

        #[unsafe(method(windowDidBecomeKey:))]
        fn window_chosen(&self, _notification: &NSNotification) {
            self.ask_about_login();
        }

        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn window_covered(&self, _notification: &NSNotification) {
            let seen = self.dashboard().window.occlusionState().contains(NSWindowOcclusionState::Visible);
            self.dashboard().scope.set_running(seen);
        }
    }

    impl App {
        /// From the window's three-way control, or a menu item with the mode's place as its tag.
        #[unsafe(method(chooseMode:))]
        fn choose_mode(&self, sender: &AnyObject) {
            let at = match sender.downcast_ref::<NSSegmentedControl>() {
                Some(control) => control.selectedSegment(),
                None => sender.downcast_ref::<NSMenuItem>().map_or(0, |item| item.tag()),
            };
            self.set_mode(MODES[at as usize].1);
        }

        #[unsafe(method(start:))]
        fn start(&self, _sender: &AnyObject) {
            let settings = self.ivars().settings.borrow().clone();
            self.set_mode(Some(settings.mode.unwrap_or(settings.last_mode)));
        }

        #[unsafe(method(chooseSpeakerAgain:))]
        fn choose_speaker_again(&self, _sender: &AnyObject) {
            self.ivars().controller.choose_speaker_again();
            self.ivars().followed.set(false);
            self.refresh();
        }

        /// Held with the mouse it lasts until the button is let go. From the keyboard or VoiceOver it is a switch.
        #[unsafe(method(compare:))]
        fn compare(&self, button: &HoldButton) {
            self.set_comparing(button.held().unwrap_or(!self.ivars().comparing.get()));
        }

        #[unsafe(method(togglePicture:))]
        fn toggle_picture(&self, _item: &NSMenuItem) {
            self.change(|settings| settings.picture = !settings.picture);
            self.refresh();
        }

        #[unsafe(method(setBackground:))]
        fn set_background(&self, slider: &NSSlider) {
            // The ends are easy to hit: within 2 % counts as all the way.
            let share = match slider.floatValue() {
                low if low < 0.02 => 0.0,
                high if high > 0.98 => 1.0,
                share => share,
            };
            self.change(|settings| settings.background = share);
            self.set_comparing(false);
            self.ivars().controller.set_background(share);
            self.refresh();
        }

        #[unsafe(method(toggleApp:))]
        fn toggle_app(&self, switch: &NSSwitch) {
            let Some(id) = switch.identifier().map(|id| id.to_string()) else { return };
            let filter = switch.state() == NSControlStateValueOn;
            self.change(|settings| {
                settings.left_alone.retain(|app| *app != id);
                if !filter {
                    settings.left_alone.push(id);
                }
            });
            self.ivars().controller.leave_alone(&self.ivars().settings.borrow().left_alone);
            self.list_apps();
            self.refresh();
        }

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, checkbox: &NSButton) {
            let wanted = checkbox.state() == NSControlStateValueOn;
            if wanted && is_temporary_copy() {
                self.explain("Move Shushed first", ns_string!("Quit it, drag it to Applications, and open it there. Then it can open at login."));
                return self.refresh();
            }
            // SAFETY: plain calls on the service macOS keeps for this app.
            let (result, status) = unsafe {
                let service = SMAppService::mainAppService();
                let result = if wanted { service.registerAndReturnError() } else { service.unregisterAndReturnError() };
                (result, service.status())
            };
            self.ivars().login.store(status == SMAppServiceStatus::Enabled, Relaxed);
            if wanted && status == SMAppServiceStatus::RequiresApproval {
                // It was switched off there before, and only the user can switch it on again.
                self.explain("macOS needs your approval", ns_string!("Turn on Shushed under Open at Login."));
                // SAFETY: as above.
                unsafe { SMAppService::openSystemSettingsLoginItems() };
            } else if let Err(error) = result {
                self.explain("Open at login could not be changed", &error.localizedDescription());
            }
            self.refresh();
        }

        #[unsafe(method(toggleShortcut:))]
        fn toggle_shortcut(&self, checkbox: &NSButton) {
            let on = checkbox.state() == NSControlStateValueOn;
            let works = self.use_shortcut(on);
            self.change(|settings| settings.shortcut = on && works);
            if !works {
                self.explain("⌃⌘V is taken", ns_string!("Another app already uses this shortcut."));
            }
            self.refresh();
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: &AnyObject) {
            let page = ns_string!("x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture");
            if let Some(url) = NSURL::URLWithString(page) {
                NSWorkspace::sharedWorkspace().openURL(&url);
            }
        }

        #[unsafe(method(openLicenses:))]
        fn open_licenses(&self, _sender: &AnyObject) {
            let (name, kind) = (ns_string!("Licenses"), ns_string!("txt"));
            if let Some(file) = NSBundle::mainBundle().URLForResource_withExtension(Some(name), Some(kind)) {
                NSWorkspace::sharedWorkspace().openURL(&file);
            }
        }

        #[unsafe(method(openWindow:))]
        fn open_window_from_menu(&self, _sender: &AnyObject) {
            self.open_window();
        }

        #[unsafe(method(tick:))]
        fn tick(&self, _timer: &NSTimer) {
            let parts = self.ivars();
            let ticks = parts.ticks.get();
            parts.ticks.set(ticks.wrapping_add(1));
            let visible = self.dashboard().window.isVisible();
            if !visible && parts.settings.borrow().mode.is_none() {
                return; // Nothing changes by itself.
            }
            // Every second. With the window closed only now and then, to know which apps have played.
            if ticks.is_multiple_of(if visible { 4 } else { 20 }) {
                self.list_apps();
            }
            self.refresh();
        }
    }
);

impl App {
    fn dashboard(&self) -> &Dashboard {
        self.ivars()
            .dashboard
            .get_or_init(|| Dashboard::new(self.mtm(), self))
    }

    fn launch(&self) {
        let parts = self.ivars();
        let mtm = self.mtm();
        quit_other_copies();
        let app = NSApplication::sharedApplication(mtm);
        let (main_menu, menu_bar) = menus(mtm, self);
        app.setMainMenu(Some(&main_menu));
        let _ = parts.menu.set(menu_bar);
        self.dashboard()
            .window
            .setDelegate(Some(ProtocolObject::from_ref(self)));

        let settings = parts.settings.borrow().clone();
        parts.controller.set_background(settings.background);
        parts.controller.leave_alone(&settings.left_alone);
        let toggled = Weak::new(self);
        shortcut::on_press(mtm, move || {
            if let Some(app) = toggled.load() {
                app.toggle();
            }
        });
        if settings.shortcut {
            self.use_shortcut(true);
        }
        // The first time, say why before macOS asks.
        let asks = settings.mode.is_some() && permission::answer() == Permission::Unknown;
        parts.welcome.set(asks);
        if !parts.welcome.get() {
            parts.controller.set(settings.mode);
        }
        self.list_apps();
        self.refresh();
        // SAFETY: `tick:` takes the timer as its only argument, and this object lives until the app ends.
        unsafe {
            let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                0.25,
                self,
                sel!(tick:),
                None,
                true,
            );
            // Also while a menu is open or the slider is dragged.
            timer.setTolerance(0.05);
            NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
        }
        if opened_at_login() && !parts.welcome.get() {
            // As after closing the window: only the menu bar item, and nothing in the Dock.
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            return;
        }
        self.open_window();
    }

    fn open_window(&self) {
        let app = NSApplication::sharedApplication(self.mtm());
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        self.list_apps();
        self.dashboard().update(&self.state(true));
        if self.dashboard().window.isMiniaturized() {
            self.dashboard().window.deminiaturize(None);
        }
        self.dashboard().window.makeKeyAndOrderFront(None);
        self.dashboard().scope.set_running(true);
        app.activate();
    }

    fn set_mode(&self, mode: Option<Mode>) {
        let parts = self.ivars();
        self.set_comparing(false);
        parts.welcome.set(false);
        parts.controller.set(mode);
        self.change(|settings| {
            settings.mode = mode;
            settings.last_mode = mode.unwrap_or(settings.last_mode);
        });
        self.refresh();
    }

    fn set_comparing(&self, comparing: bool) {
        let parts = self.ivars();
        if parts.comparing.replace(comparing) != comparing {
            parts.controller.set_background(if comparing {
                1.0
            } else {
                parts.settings.borrow().background
            });
            self.refresh();
        }
    }

    fn toggle(&self) {
        let parts = self.ivars();
        let on = !parts.welcome.get() && parts.settings.borrow().mode.is_some();
        let last_mode = parts.settings.borrow().last_mode;
        self.set_mode((!on).then_some(last_mode));
    }

    /// Asks macOS whether it opens the app at login, which the user can also change in System Settings. The answer takes
    /// 50 ms, so the window does not wait for it.
    fn ask_about_login(&self) {
        let login = self.ivars().login.clone();
        thread::spawn(move || {
            // SAFETY: a plain question to macOS.
            let status = unsafe { SMAppService::mainAppService().status() };
            login.store(status == SMAppServiceStatus::Enabled, Relaxed);
        });
    }

    /// Changes the settings and keeps them for the next launch.
    fn change(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.ivars().settings.borrow_mut();
        change(&mut settings);
        settings.save();
    }

    /// Whether the shortcut now is as wanted.
    fn use_shortcut(&self, on: bool) -> bool {
        let mut shortcut = self.ivars().shortcut.borrow_mut();
        if !on {
            *shortcut = None;
        } else if shortcut.is_none() {
            *shortcut = Shortcut::new(self.mtm());
        }
        shortcut.is_some() == on
    }

    fn explain(&self, title: &str, reason: &NSString) {
        let alert = NSAlert::new(self.mtm());
        alert.setMessageText(&NSString::from_str(title));
        alert.setInformativeText(reason);
        // An open message must not hold up logging out, or a newer copy of the app.
        alert
            .window()
            .setPreventsApplicationTerminationWhenModal(false);
        alert.beginSheetModalForWindow_completionHandler(&self.dashboard().window, None);
    }

    fn list_apps(&self) {
        let parts = self.ivars();
        let mut heard = parts.heard.borrow_mut();
        let settings = parts.settings.borrow();
        let mut rows = Vec::new();
        for app in apps::list().unwrap_or_default() {
            let filtered = !settings.left_alone.contains(&app.id);
            if (app.playing || !filtered) && !heard.contains(&app.id) {
                heard.push(app.id.clone());
            }
            if heard.contains(&app.id) {
                let shown = parts.apps.borrow();
                let shown = shown.iter().find(|row| row.id == app.id);
                rows.push(Row {
                    icon: shown.map_or_else(|| app.running.icon(), |row| row.icon.clone()),
                    playing: app.playing,
                    recording: app.recording,
                    filtered,
                    id: app.id,
                    name: app.name,
                });
            }
        }
        rows.sort_by_key(|row| heard.iter().position(|id| *id == row.id));
        *parts.apps.borrow_mut() = rows;
    }

    /// The window shows a little more than the menus. Finding that out takes time, so it is only done for the window.
    fn state(&self, for_window: bool) -> State {
        let parts = self.ivars();
        let settings = parts.settings.borrow();
        let status = parts.controller.status();
        let (mut delay, mut sound, mut simpler) = (0, None, false);
        let phase = match &status {
            _ if parts.welcome.get() => Phase::Welcome,
            _ if settings.mode.is_none() => Phase::Off,
            Status::Off | Status::Starting => Phase::Starting,
            Status::Asking => Phase::Asking,
            Status::NotAllowed => Phase::NotAllowed,
            Status::Failed(error) => Phase::Failed(error.clone()),
            Status::On(shared, without) => {
                delay = shared.delay.load(Relaxed).div_ceil(1000);
                sound = Some(shared.clone());
                simpler = without.voice_network;
                match settings.mode {
                    _ if delay == 0 => Phase::Ready,
                    _ if parts.comparing.get() => Phase::Comparing,
                    Some(Mode::MainSpeaker) if without.speaker_model => Phase::WithoutSpeaker,
                    Some(Mode::MainSpeaker) if shared.locked.load(Relaxed) => Phase::Following,
                    Some(Mode::MainSpeaker) => Phase::Listening,
                    _ => Phase::Voices,
                }
            }
        };
        State {
            phase,
            mode: settings.mode,
            delay,
            output: for_window
                .then(|| hal::device_name(hal::default_output().ok()?).ok())
                .flatten()
                .unwrap_or_default(),
            simpler,
            background: settings.background,
            apps: parts.apps.borrow().clone(),
            login: parts.login.load(Relaxed),
            // Whether it works, not whether it is wanted: another app may have it.
            shortcut: parts.shortcut.borrow().is_some(),
            picture: settings.picture,
            sound,
        }
    }

    fn refresh(&self) {
        let for_window = self.dashboard().window.isVisible() || self.ivars().ticks.get() == 0;
        let state = self.state(for_window);
        if let Some(menu) = self.ivars().menu.get() {
            menu.update(&state, self.mtm());
        }
        if for_window {
            self.dashboard().update(&state);
        }
        if self.dashboard().window.isVisible() {
            self.speak(&state);
        }
    }
}

impl App {
    /// Tells VoiceOver when the state changes, wherever its cursor is.
    fn speak(&self, state: &State) {
        let (headline, detail) = state.words();
        // In some videos somebody new talks all the time. Announcing each of them would only disturb.
        let somebody_new = state.phase == Phase::Listening && self.ivars().followed.get();
        self.ivars()
            .followed
            .set(somebody_new || state.phase == Phase::Following);
        if somebody_new || self.ivars().spoken.replace(headline.clone()) == headline {
            return;
        }
        let text = NSString::from_str(&format!("{headline}. {}", detail.replace('\n', " ")));
        // SAFETY: the keys and the value types that <AppKit/NSAccessibilityConstants.h> asks for.
        unsafe {
            let priority = NSNumber::new_isize(NSAccessibilityPriorityLevel::Medium.0);
            let info =
                NSDictionary::<NSAccessibilityNotificationUserInfoKey, AnyObject>::from_slices(
                    &[NSAccessibilityAnnouncementKey, NSAccessibilityPriorityKey],
                    &[text.as_ref(), priority.as_ref()],
                );
            NSAccessibilityPostNotificationWithUserInfo(
                &NSApplication::sharedApplication(self.mtm()),
                NSAccessibilityAnnouncementRequestedNotification,
                Some(&info),
            );
        }
    }
}

impl MenuBar {
    fn update(&self, state: &State, mtm: MainThreadMarker) {
        let (headline, detail) = state.words();
        let line = match state.phase {
            Phase::Voices | Phase::Following => format!("{headline}, {} ms behind", state.delay),
            Phase::Failed(_) => detail.lines().last().unwrap_or_default().to_owned(),
            _ => headline,
        };
        self.status.setTitle(&NSString::from_str(&line));
        for (at, item) in self.modes.iter().enumerate() {
            item.setState(checked(MODES[at % MODES.len()].1 == state.mode));
        }
        for item in &self.again {
            item.setEnabled(state.phase == Phase::Following);
        }
        self.picture.setState(checked(state.picture));
        if let Some(button) = self.item.button(mtm) {
            let on = state.phase == Phase::Ready || state.phase.plays();
            button.setAppearsDisabled(!on);
        }
    }
}

/// The main menu, and the menu bar item with its own.
fn menus(mtm: MainThreadMarker, target: &AnyObject) -> (Retained<NSMenu>, MenuBar) {
    let menu = |title: &str| {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
        menu.setAutoenablesItems(false);
        menu
    };
    let add = |menu: &NSMenu, title: &str, action, key: &str, target: Option<&AnyObject>| {
        // SAFETY: every action used here takes the sender as its only argument.
        let item = unsafe {
            menu.addItemWithTitle_action_keyEquivalent(
                &NSString::from_str(title),
                action,
                &NSString::from_str(key),
            )
        };
        // SAFETY: the target lives until the app ends.
        unsafe { item.setTarget(target) };
        item
    };
    let line = |menu: &NSMenu| menu.addItem(&NSMenuItem::separatorItem(mtm));
    let again = |menu: &NSMenu| {
        line(menu);
        let action = Some(sel!(chooseSpeakerAgain:));
        add(menu, "Choose Speaker Again", action, "r", Some(target))
    };
    let modes = |menu: &NSMenu| {
        std::array::from_fn::<_, 3, _>(|at| {
            let item = add(
                menu,
                MODES[at].0,
                Some(sel!(chooseMode:)),
                &(at + 1).to_string(),
                Some(target),
            );
            item.setTag(at as isize);
            item
        })
    };

    let main = menu("");
    let place = |title: &str| {
        let holder = add(&main, title, None, "", None);
        let inside = menu(title);
        holder.setSubmenu(Some(&inside));
        inside
    };
    // Without a target, these go to the app and the window themselves.
    let app = place("Shushed");
    add(
        &app,
        "About Shushed",
        Some(sel!(orderFrontStandardAboutPanel:)),
        "",
        None,
    );
    let licenses = Some(sel!(openLicenses:));
    add(&app, "Licenses", licenses, "", Some(target));
    line(&app);
    add(&app, "Hide Shushed", Some(sel!(hide:)), "h", None);
    let others = add(
        &app,
        "Hide Others",
        Some(sel!(hideOtherApplications:)),
        "h",
        None,
    );
    others
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    add(
        &app,
        "Show All",
        Some(sel!(unhideAllApplications:)),
        "",
        None,
    );
    line(&app);
    add(&app, "Quit Shushed", Some(sel!(terminate:)), "q", None);
    let play = place("Play");
    let (play, again_in_play) = (modes(&play), again(&play));
    let window = place("Window");
    let picture = add(
        &window,
        "Moving Picture",
        Some(sel!(togglePicture:)),
        "",
        Some(target),
    );
    line(&window);
    add(
        &window,
        "Minimize",
        Some(sel!(performMiniaturize:)),
        "m",
        None,
    );
    add(&window, "Close", Some(sel!(performClose:)), "w", None);
    line(&window);
    add(
        &window,
        "Bring All to Front",
        Some(sel!(arrangeInFront:)),
        "",
        None,
    );
    NSApplication::sharedApplication(mtm).setWindowsMenu(Some(&window));

    let bar = menu("");
    let status = add(&bar, "", None, "", None);
    status.setEnabled(false);
    line(&bar);
    let (choices, again) = (modes(&bar), again(&bar));
    line(&bar);
    add(
        &bar,
        "Open Shushed",
        Some(sel!(openWindow:)),
        "",
        Some(target),
    );
    add(&bar, "Quit Shushed", Some(sel!(terminate:)), "q", None);

    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    item.setMenu(Some(&bar));
    if let Some(button) = item.button(mtm) {
        button.setImage(Some(&symbol()));
        button.setToolTip(Some(ns_string!("Shushed")));
    }
    let [a, b, c] = choices;
    let [d, e, f] = play;
    (
        main,
        MenuBar {
            item,
            status,
            again: [again, again_in_play],
            picture,
            modes: [a, b, c, d, e, f],
        },
    )
}

/// Two copies, such as one opened at login and one just built, would filter each other's sound and never stop echoing. The
/// one that was opened last stays, and waits until the others have gone.
fn quit_other_copies() {
    let this = NSRunningApplication::currentApplication();
    let Some(name) = this.bundleIdentifier() else {
        return;
    };
    for copy in NSRunningApplication::runningApplicationsWithBundleIdentifier(&name) {
        let process = copy.processIdentifier();
        if process == this.processIdentifier() {
            continue;
        }
        copy.terminate();
        unsafe extern "C" {
            fn kill(process: i32, signal: i32) -> i32;
        }
        let asked = Instant::now();
        // SAFETY: signal 0 only asks whether the process exists.
        while unsafe { kill(process, 0) } == 0 && asked.elapsed() < Duration::from_secs(1) {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// The app's symbol for the menu bar. As a template, macOS draws it in the right colour for the wallpaper behind it.
fn symbol() -> Retained<NSImage> {
    let data = NSData::with_bytes(include_bytes!("../assets/menubar.pdf"));
    let image =
        NSImage::initWithData(NSImage::alloc(), &data).expect("the symbol is part of the app");
    image.setSize(NSSize::new(18.0, 18.0));
    image.setTemplate(true);
    image.setAccessibilityDescription(Some(ns_string!("Shushed")));
    image
}

/// macOS runs a downloaded app from a hidden copy until someone moves it. At the next login that copy is gone.
fn is_temporary_copy() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.iter().any(|folder| folder == "AppTranslocation"))
}

/// Whether macOS opened the app because the user logged in, rather than because someone wants to see it.
fn opened_at_login() -> bool {
    let code = |name: &[u8; 4]| u32::from_be_bytes(*name);
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else {
        return false;
    };
    // SAFETY: the signatures <Foundation/NSAppleEventDescriptor.h> declares.
    unsafe {
        let kind: u32 = msg_send![&event, eventID];
        let reason: Option<Retained<NSAppleEventDescriptor>> =
            msg_send![&event, paramDescriptorForKeyword: code(b"prdt")];
        let reason: u32 = reason.map_or(0, |reason| msg_send![&reason, enumCodeValue]);
        kind == code(b"oapp") && reason == code(b"lgit")
    }
}

/// Runs the app until the user quits.
pub fn run(controller: Controller) {
    let mtm = MainThreadMarker::new().expect("main() runs on the main thread");
    let settings = Settings::load();
    let parts = Parts {
        controller,
        settings: RefCell::new(settings),
        dashboard: OnceCell::new(),
        menu: OnceCell::new(),
        shortcut: RefCell::new(None),
        welcome: Cell::new(false),
        heard: RefCell::default(),
        comparing: Cell::new(false),
        login: Arc::default(),
        spoken: RefCell::default(),
        followed: Cell::new(false),
        apps: RefCell::default(),
        ticks: Cell::new(0),
    };
    let this = App::alloc(mtm).set_ivars(parts);
    // SAFETY: `init` of NSObject, on a freshly allocated object.
    let this: Retained<App> = unsafe { msg_send![super(this), init] };
    let app = NSApplication::sharedApplication(mtm);
    app.setDelegate(Some(ProtocolObject::from_ref(&*this)));
    app.run();
}

//! The window. It shows a `State` and nothing else: every change goes through `update`, so the window, the menu bar and
//! the engine cannot disagree.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::*;
use objc2_foundation::{NSArray, NSEdgeInsets, NSPoint, NSRect, NSSize, NSString, ns_string};

use crate::engine::{Mode, Shared};
use crate::scope::Scope;
use crate::settings::MODES;
use crate::theme;

const WIDTH: f64 = 520.0;
const MARGIN: f64 = 32.0;
const COLUMN: f64 = WIDTH - 2.0 * MARGIN;
/// Apps shown before the list scrolls.
const ROWS: f64 = 3.0;
const ROW: f64 = 36.0;

#[derive(Clone, PartialEq)]
pub enum Phase {
    /// Before macOS has been asked for permission.
    Welcome,
    /// macOS is asking whether the app may listen.
    Asking,
    NotAllowed,
    Off,
    Starting,
    /// On, but nothing has played yet.
    Ready,
    Voices,
    /// Every voice plays until the main speaker is found.
    Listening,
    Following,
    /// Main Speaker is on, but every voice plays, because the speaker model does not work.
    WithoutSpeaker,
    /// The user is holding the button that brings everything back.
    Comparing,
    Failed(String),
}

impl Phase {
    /// Whether apps are heard through the filter.
    pub fn plays(&self) -> bool {
        matches!(
            self,
            Self::Voices
                | Self::Listening
                | Self::Following
                | Self::WithoutSpeaker
                | Self::Comparing
        )
    }
}

#[derive(Clone)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub icon: Option<Retained<NSImage>>,
    pub playing: bool,
    /// It uses a microphone, and so it is not filtered for now.
    pub recording: bool,
    /// What the user has chosen for it.
    pub filtered: bool,
}

impl Row {
    fn doing(&self) -> &'static str {
        match (self.recording, self.playing) {
            (true, _) => "Microphone on",
            (false, true) => "Playing",
            (false, false) => "",
        }
    }
}

#[derive(Clone)]
pub struct State {
    pub phase: Phase,
    pub mode: Option<Mode>,
    /// How far the voice trails the video, in milliseconds.
    pub delay: u64,
    pub output: String,
    /// Apple's filter plays alone.
    pub simpler: bool,
    pub background: f32,
    pub apps: Vec<Row>,
    pub login: bool,
    pub shortcut: bool,
    /// Whether the picture of the sound moves.
    pub picture: bool,
    pub sound: Option<Arc<Shared>>,
}

impl State {
    /// The words for the state: a headline and one line that explains it.
    pub fn words(&self) -> (String, String) {
        let behind = || {
            let which = if self.simpler {
                "Simpler filter"
            } else {
                &self.output
            };
            format!("{} ms behind the video  ·  {which}", self.delay)
        };
        let (headline, detail) = match &self.phase {
            Phase::Welcome => (
                "Hear the voice, not the music",
                "macOS will ask to let Shushed record system audio.\nThe sound is never saved, and nothing leaves your Mac.".into(),
            ),
            Phase::Asking => (
                "macOS is asking for permission",
                "Choose Allow, and only voices will play.".into(),
            ),
            Phase::NotAllowed => (
                "Shushed can’t hear your apps",
                "Allow it in System Settings, under System Audio Recording Only.\nIt starts by itself after that.".into(),
            ),
            Phase::Off => ("Off", "Everything plays as it is.".into()),
            Phase::Starting => ("Starting", "One moment.".into()),
            Phase::Ready => ("Ready", "Play something, and the voice comes through.".into()),
            Phase::Voices => ("Voices only", behind()),
            Phase::Listening => ("Finding the main speaker", "Every voice plays until someone has talked for a few seconds.".into()),
            Phase::Following => ("Main speaker only", behind()),
            Phase::WithoutSpeaker => ("Voices only", "Main Speaker is not working, so every voice plays.".into()),
            Phase::Comparing => ("The original", "Everything that plays, with the music and the noise.".into()),
            Phase::Failed(error) => {
                let mut error = error.chars();
                let first = error.next().map_or_else(String::new, |first| first.to_uppercase().collect());
                ("Stopped", format!("Your apps play as they are.\n{first}{}.", error.as_str()))
            }
        };
        (headline.into(), detail)
    }

    /// The one button that helps in this state.
    fn action(&self) -> Option<(&'static str, Sel)> {
        match self.phase {
            Phase::Welcome => Some(("Continue", sel!(start:))),
            Phase::NotAllowed => Some(("Open System Settings", sel!(openSettings:))),
            Phase::Off => Some(("Turn On", sel!(start:))),
            Phase::Following => Some(("Choose Speaker Again", sel!(chooseSpeakerAgain:))),
            Phase::WithoutSpeaker | Phase::Failed(_) => Some(("Try Again", sel!(start:))),
            _ => None,
        }
    }
}

define_class!(
    // SAFETY: NSView may be subclassed, and this class does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    /// Holds the list of apps, which starts at the top. AppKit counts from the bottom otherwise.
    struct TopDown;

    impl TopDown {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl TopDown {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` of NSView, on a freshly allocated object.
        unsafe { msg_send![super(Self::alloc(mtm).set_ivars(())), init] }
    }
}

define_class!(
    // SAFETY: NSButton may be subclassed, and this class does not implement Drop.
    #[unsafe(super(NSButton))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Cell<Option<bool>>]
    /// Sends its action when the mouse presses it, and again when the mouse lets go, wherever the pointer is by then.
    pub struct HoldButton;

    impl HoldButton {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().set(Some(true));
            self.send();
            // SAFETY: the method being replaced. It returns when the mouse button is let go.
            let _: () = unsafe { msg_send![super(self), mouseDown: event] };
            self.ivars().set(Some(false));
            self.send();
            self.ivars().set(None);
        }
    }
);

impl HoldButton {
    fn new(mtm: MainThreadMarker, title: &str, target: &AnyObject, action: Sel) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Cell::new(None));
        // SAFETY: `init` of NSButton, on a freshly allocated object. The action takes the sender as its only argument.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTitle(&NSString::from_str(title));
        this.setBezelStyle(NSBezelStyle::Push);
        // SAFETY: as above.
        unsafe {
            this.setTarget(Some(target));
            this.setAction(Some(action));
        }
        this
    }

    /// What the mouse is doing to the button. `None` if the action came from the keyboard or VoiceOver.
    pub fn held(&self) -> Option<bool> {
        self.ivars().get()
    }

    fn send(&self) {
        // SAFETY: the action and the target that the button was made with.
        unsafe { self.sendAction_to(self.action(), self.target().as_deref()) };
    }
}

/// An app in the list.
struct Line {
    id: String,
    view: Retained<NSStackView>,
    doing: Retained<NSTextField>,
    filter: Retained<NSSwitch>,
}

pub struct Dashboard {
    pub window: Retained<NSWindow>,
    pub scope: Retained<Scope>,
    headline: Retained<NSTextField>,
    detail: Retained<NSTextField>,
    action: Retained<NSButton>,
    compare: Retained<HoldButton>,
    modes: Retained<NSSegmentedControl>,
    background: Retained<NSSlider>,
    background_value: Retained<NSTextField>,
    apps: Retained<NSStackView>,
    no_apps: Retained<NSTextField>,
    /// The apps on screen, in order.
    lines: RefCell<Vec<Line>>,
    login: Retained<NSButton>,
    shortcut: Retained<NSButton>,
    target: Retained<AnyObject>,
    mtm: MainThreadMarker,
}

impl Dashboard {
    /// `target` receives the actions of all controls.
    pub fn new(mtm: MainThreadMarker, target: &AnyObject) -> Self {
        let scope = Scope::new(mtm);
        scope.setAccessibilityElement(true);
        // SAFETY: a constant of AppKit.
        scope.setAccessibilityRole(Some(unsafe { NSAccessibilityImageRole }));
        scope.setAccessibilityLabel(Some(ns_string!("Live sound")));
        size(&scope, Some(WIDTH), Some(188.0));

        let headline = label(mtm, "", 24.0, Weight::Bold, &theme::ink());
        let detail = label(mtm, "", 13.0, Weight::Plain, &theme::faded_ink());
        for text in [&headline, &detail] {
            text.setAlignment(NSTextAlignment::Center);
            size(text, Some(COLUMN), None);
        }
        detail.setMaximumNumberOfLines(2);
        size(&detail, None, Some(34.0));

        // SAFETY: every action takes the sender as its only argument.
        let action = unsafe {
            let (title, start) = (ns_string!(""), sel!(start:));
            NSButton::buttonWithTitle_target_action(title, Some(target), Some(start), mtm)
        };
        let compare = HoldButton::new(mtm, "Hold to Hear the Original", target, sel!(compare:));
        compare.setToolTip(Some(ns_string!(
            "Everything that plays, with the music, for as long as you hold"
        )));
        // VoiceOver and the keyboard press it once for the original and once more to go back.
        compare.setAccessibilityLabel(Some(ns_string!("Hear the Original")));
        compare.setAccessibilityHelp(Some(ns_string!(
            "Press to hear everything, and press again to go back"
        )));
        // The space stays when the buttons go, so that nothing jumps.
        let buttons = row(mtm, &[&action, &compare]);
        let action_space = NSView::new(mtm);
        buttons.setTranslatesAutoresizingMaskIntoConstraints(false);
        action_space.addSubview(&buttons);
        buttons
            .centerXAnchor()
            .constraintEqualToAnchor(&action_space.centerXAnchor())
            .setActive(true);
        buttons
            .centerYAnchor()
            .constraintEqualToAnchor(&action_space.centerYAnchor())
            .setActive(true);
        size(&action_space, Some(COLUMN), Some(28.0));

        // SAFETY: `chooseMode:` takes the sender as its only argument.
        let modes = unsafe {
            let names =
                NSArray::from_retained_slice(&MODES.map(|(name, _)| NSString::from_str(name)));
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &names,
                NSSegmentSwitchTracking::SelectOne,
                Some(target),
                Some(sel!(chooseMode:)),
                mtm,
            )
        };
        modes.setControlSize(NSControlSize::Large);
        modes.setSegmentDistribution(NSSegmentDistribution::FillEqually);
        modes.setAccessibilityLabel(Some(ns_string!("What to play")));
        for (at, tip) in [
            "Everything plays as it is",
            "Every voice, without music or noise",
            "The main speaker and whoever they talk with, without singing or voices in the background",
        ]
        .iter()
        .enumerate()
        {
            modes.setToolTip_forSegment(Some(&NSString::from_str(tip)), at as isize);
        }
        size(&modes, Some(COLUMN), None);

        // SAFETY: `setBackground:` takes the sender as its only argument.
        let background = unsafe {
            NSSlider::sliderWithTarget_action(Some(target), Some(sel!(setBackground:)), mtm)
        };
        background.setMinValue(0.0);
        background.setMaxValue(1.0);
        background.setAccessibilityLabel(Some(ns_string!("Background")));
        background.setToolTip(Some(ns_string!(
            "How much of the music and noise to leave in"
        )));
        let background_value = label(mtm, "", 13.0, Weight::Plain, &theme::faded_ink());
        background_value.setAlignment(NSTextAlignment::Right);
        size(&background_value, Some(72.0), None);
        let background_name = label(mtm, "Background", 13.0, Weight::Medium, &theme::ink());
        size(&background_name, Some(88.0), None);
        let background_row = row(mtm, &[&background_name, &background, &background_value]);
        size(&background_row, Some(COLUMN), Some(24.0));

        let apps = NSStackView::new(mtm);
        apps.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        apps.setSpacing(0.0);
        apps.setAlignment(NSLayoutAttribute::Leading);
        apps.setTranslatesAutoresizingMaskIntoConstraints(false);
        let no_apps = label(
            mtm,
            "Apps show up here when they play sound.",
            13.0,
            Weight::Plain,
            &theme::faded_ink(),
        );
        size(&no_apps, None, Some(ROW));
        apps.addArrangedSubview(&no_apps);
        let scroll = NSScrollView::new(mtm);
        scroll.setDrawsBackground(false);
        scroll.setHasVerticalScroller(true);
        scroll.setAutohidesScrollers(true);
        let top_down = TopDown::new(mtm);
        top_down.setTranslatesAutoresizingMaskIntoConstraints(false);
        top_down.addSubview(&apps);
        scroll.setDocumentView(Some(&top_down));
        pin(&apps, &top_down);
        size(&scroll, Some(COLUMN), Some(ROWS * ROW));
        let filter_name = label(mtm, "Filter", 11.0, Weight::Medium, &theme::faded_ink());
        let apps_title = row(
            mtm,
            &[
                &label(mtm, "Apps", 11.0, Weight::Medium, &theme::faded_ink()),
                &spacer(mtm),
                &filter_name,
            ],
        );
        size(&apps_title, Some(COLUMN), None);

        let login = checkbox(mtm, "Open at login", target, sel!(toggleLogin:));
        let shortcut = checkbox(
            mtm,
            "Turn on and off with ⌃⌘V",
            target,
            sel!(toggleShortcut:),
        );
        let footer = row(mtm, &[&login, &spacer(mtm), &shortcut]);
        size(&footer, Some(COLUMN), None);

        let (above, below) = (line(mtm), line(mtm));
        let column = NSStackView::new(mtm);
        column.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        column.setAlignment(NSLayoutAttribute::CenterX);
        column.setEdgeInsets(NSEdgeInsets {
            top: 34.0,
            left: 0.0,
            bottom: 22.0,
            right: 0.0,
        });
        let parts: [(&NSView, f64); 11] = [
            (&scope, 10.0),
            (&headline, 4.0),
            (&detail, 8.0),
            (&action_space, 14.0),
            (&modes, 20.0),
            (&background_row, 18.0),
            (&above, 12.0),
            (&apps_title, 4.0),
            (&scroll, 10.0),
            (&below, 14.0),
            (&footer, 0.0),
        ];
        for (view, space) in parts {
            column.addArrangedSubview(view);
            column.setCustomSpacing_afterView(space, view);
        }

        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::FullSizeContentView;
        let frame = NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH, 640.0));
        // SAFETY: a window of our own that closing must not free, because we keep it.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                style,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setTitle(ns_string!("Shushed"));
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setTitlebarAppearsTransparent(true);
        window.setMovableByWindowBackground(true);
        window.setBackgroundColor(Some(&theme::paper()));
        window.setContentView(Some(&column));
        window.setContentSize(column.fittingSize());
        window.center();
        window.setFrameAutosaveName(ns_string!("Dashboard"));
        window.setInitialFirstResponder(Some(&modes));

        Self {
            window,
            scope,
            headline,
            detail,
            action,
            compare,
            modes,
            background,
            background_value,
            apps,
            no_apps,
            lines: RefCell::default(),
            login,
            shortcut,
            target: target.retain(),
            mtm,
        }
    }

    pub fn update(&self, state: &State) {
        let (headline, detail) = state.words();
        set_text(&self.headline, &headline);
        set_text(&self.detail, &detail);
        self.scope.show(state.sound.as_ref());
        self.scope.catch_up();
        let sound = match self.scope.summary() {
            _ if state.sound.is_none() => "Nothing is filtered",
            (false, false) => "Silence",
            (true, false) => "Voice",
            (true, true) => "Voice, with other sound held back",
            (false, true) => "Other sound held back",
        };
        // SAFETY: a string is a valid value for any role.
        unsafe {
            self.scope
                .setAccessibilityValue(Some(&NSString::from_str(sound)))
        };

        let action = state.action();
        self.action.setHidden(action.is_none());
        self.compare
            .setHidden(!state.phase.plays() || state.background == 1.0);
        self.scope.set_still(!state.picture);
        self.scope.set_welcome(state.phase == Phase::Welcome);
        // Return presses it, unless that would interrupt what is playing.
        let default = action.is_some() && !state.phase.plays();
        let key = if default { "\r" } else { "" };
        if self.action.keyEquivalent().to_string() != key {
            self.action.setKeyEquivalent(&NSString::from_str(key));
        }
        if let Some((title, selector)) = action {
            self.action.setTitle(&NSString::from_str(title));
            // SAFETY: every action takes the sender as its only argument.
            unsafe { self.action.setAction(Some(selector)) };
        }

        if let Some(at) = MODES.iter().position(|(_, mode)| *mode == state.mode) {
            self.modes.setSelectedSegment(at as isize);
        }
        // Red stands for the voice, so "Off" is not red.
        let off = state.mode.is_none().then(NSColor::systemGrayColor);
        self.modes.setSelectedSegmentBezelColor(off.as_deref());
        if (self.background.doubleValue() - f64::from(state.background)).abs() > 0.001 {
            self.background.setDoubleValue(f64::from(state.background));
        }
        self.background.setEnabled(state.mode.is_some());
        let share = (state.background * 100.0).round();
        let share = match share {
            0.0 => "Removed".into(),
            100.0 => "Untouched".into(),
            share => format!("{share}% left"),
        };
        set_text(&self.background_value, &share);
        self.background
            .setAccessibilityValueDescription(Some(&NSString::from_str(&share)));
        self.login.setState(checked(state.login));
        self.shortcut.setState(checked(state.shortcut));
        self.list(&state.apps);
    }

    /// Only what has changed is touched, so that a switch can finish its move and VoiceOver keeps its place.
    fn list(&self, apps: &[Row]) {
        let mut lines = self.lines.borrow_mut();
        lines.retain(|line| {
            let stays = apps.iter().any(|app| app.id == line.id);
            if !stays {
                line.view.removeFromSuperview();
            }
            stays
        });
        // Apps never change places, so a line that is not where its app is has yet to be made.
        for (at, app) in apps.iter().enumerate() {
            if lines.get(at).is_none_or(|line| line.id != app.id) {
                let line = self.line(app);
                self.apps
                    .insertArrangedSubview_atIndex(&line.view, at as isize);
                lines.insert(at, line);
            }
            let line = &lines[at];
            set_text(&line.doing, app.doing());
            if line.filter.state() != checked(app.filtered) {
                line.filter.setState(checked(app.filtered));
            }
        }
        self.no_apps.setHidden(!apps.is_empty());
    }

    fn line(&self, app: &Row) -> Line {
        let icon = NSImageView::new(self.mtm);
        icon.setImage(app.icon.as_deref());
        icon.setAccessibilityElement(false);
        size(&icon, Some(22.0), Some(22.0));
        let name = label(self.mtm, &app.name, 13.0, Weight::Plain, &theme::ink());
        let doing = label(self.mtm, "", 11.0, Weight::Plain, &theme::faded_ink());
        let filter = NSSwitch::new(self.mtm);
        filter.setControlSize(NSControlSize::Mini);
        filter.setState(checked(app.filtered));
        filter.setAccessibilityLabel(Some(&NSString::from_str(&format!("Filter {}", app.name))));
        filter.setIdentifier(Some(&NSString::from_str(&app.id)));
        // SAFETY: `toggleApp:` takes the sender as its only argument.
        unsafe {
            filter.setTarget(Some(&self.target));
            filter.setAction(Some(sel!(toggleApp:)));
        }
        let view = row(
            self.mtm,
            &[&icon, &name, &doing, &spacer(self.mtm), &filter],
        );
        size(&view, Some(COLUMN), Some(ROW));
        Line {
            id: app.id.clone(),
            view,
            doing,
            filter,
        }
    }
}

enum Weight {
    Plain,
    Medium,
    Bold,
}

fn label(
    mtm: MainThreadMarker,
    text: &str,
    points: f64,
    weight: Weight,
    colour: &NSColor,
) -> Retained<NSTextField> {
    let label = NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm);
    label.setSelectable(false);
    // SAFETY: constants of AppKit.
    let weight = unsafe {
        match weight {
            Weight::Plain => NSFontWeightRegular,
            Weight::Medium => NSFontWeightMedium,
            Weight::Bold => NSFontWeightBold,
        }
    };
    label.setFont(Some(&NSFont::systemFontOfSize_weight(points, weight)));
    label.setTextColor(Some(colour));
    label
}

pub fn checked(on: bool) -> NSControlStateValue {
    if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    }
}

fn set_text(label: &NSTextField, text: &str) {
    if label.stringValue().to_string() != text {
        label.setStringValue(&NSString::from_str(text));
    }
}

fn checkbox(
    mtm: MainThreadMarker,
    title: &str,
    target: &AnyObject,
    action: Sel,
) -> Retained<NSButton> {
    // SAFETY: every action takes the sender as its only argument.
    let checkbox = unsafe {
        NSButton::checkboxWithTitle_target_action(
            &NSString::from_str(title),
            Some(target),
            Some(action),
            mtm,
        )
    };
    checkbox.setFont(Some(&NSFont::systemFontOfSize(12.0)));
    checkbox
}

fn row(mtm: MainThreadMarker, views: &[&NSView]) -> Retained<NSStackView> {
    let row = NSStackView::stackViewWithViews(&NSArray::from_slice(views), mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setAlignment(NSLayoutAttribute::CenterY);
    row.setSpacing(10.0);
    row
}

/// Takes all the room that is left in a row.
fn spacer(mtm: MainThreadMarker) -> Retained<NSView> {
    let spacer = NSView::new(mtm);
    spacer.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    spacer
}

fn line(mtm: MainThreadMarker) -> Retained<NSBox> {
    let line = NSBox::new(mtm);
    line.setBoxType(NSBoxType::Separator);
    size(&line, Some(COLUMN), None);
    line
}

fn size(view: &NSView, width: Option<f64>, height: Option<f64>) {
    if let Some(width) = width {
        view.widthAnchor()
            .constraintEqualToConstant(width)
            .setActive(true);
    }
    if let Some(height) = height {
        view.heightAnchor()
            .constraintEqualToConstant(height)
            .setActive(true);
    }
}

fn pin(inner: &NSView, outer: &NSView) {
    inner
        .topAnchor()
        .constraintEqualToAnchor(&outer.topAnchor())
        .setActive(true);
    inner
        .leadingAnchor()
        .constraintEqualToAnchor(&outer.leadingAnchor())
        .setActive(true);
    inner
        .trailingAnchor()
        .constraintEqualToAnchor(&outer.trailingAnchor())
        .setActive(true);
    inner
        .bottomAnchor()
        .constraintEqualToAnchor(&outer.bottomAnchor())
        .setActive(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(phase: Phase, simpler: bool) -> State {
        State {
            phase,
            mode: Some(Mode::EveryVoice),
            delay: 44,
            output: "Speakers".into(),
            simpler,
            background: 0.0,
            apps: Vec::new(),
            login: false,
            shortcut: false,
            picture: true,
            sound: None,
        }
    }

    #[test]
    fn the_window_says_so_when_only_the_simpler_filter_plays() {
        for phase in [Phase::Voices, Phase::Following] {
            let detail = |simpler| state(phase.clone(), simpler).words().1;
            assert_eq!(detail(false), "44 ms behind the video  ·  Speakers");
            assert_eq!(detail(true), "44 ms behind the video  ·  Simpler filter");
        }
    }

    #[test]
    fn an_app_with_the_microphone_says_so_whether_it_plays_or_not() {
        let doing = |recording, playing| {
            let row = Row {
                id: String::new(),
                name: String::new(),
                icon: None,
                playing,
                recording,
                filtered: true,
            };
            row.doing()
        };
        assert_eq!([doing(false, false), doing(false, true)], ["", "Playing"]);
        assert_eq!(
            [doing(true, false), doing(true, true)],
            ["Microphone on"; 2]
        );
    }
}

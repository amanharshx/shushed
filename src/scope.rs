//! The live picture: sound spreading out from the middle. Grey is everything that plays, red is what the listener hears.
//!
//! Each bar is 60 ms of sound. It appears in the middle and moves outwards on both sides, fading into a row of dots.

use std::cell::{Cell, RefCell};
use std::sync::Arc;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSBezierPath, NSColor, NSLineCapStyle, NSView};
use objc2_foundation::{NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSize};
use objc2_quartz_core::{CACurrentMediaTime, CADisplayLink};

use crate::engine::{Level, Shared};
use crate::theme;

/// Readings in one bar. They come every 10 ms.
const SLOT: usize = 6;
/// Points from one bar to the next, and how wide a bar is in the middle.
const STEP: f64 = 11.0;
const WIDTH: f64 = 6.0;
/// Decibels from the top of the picture to a dot, and the loudest sound that is still drawn as silence, in dBFS.
const RANGE: f64 = 38.0;
const QUIETEST: f64 = -75.0;
/// Readings to stay behind the audio, so that there is always a next one to move to.
const MARGIN: f64 = 4.0;

#[derive(Default)]
pub struct Picture {
    source: RefCell<Option<Arc<Shared>>>,
    /// Readings from the engine, oldest first, and how many came before the first of them.
    levels: RefCell<Vec<Level>>,
    dropped: Cell<usize>,
    seen: Cell<usize>,
    /// The reading in the middle of the picture. Moves with the clock, not with the audio, so it never jerks.
    now: Cell<f64>,
    last_frame: Cell<f64>,
    /// The loudest sound of late, in dBFS. It fills the picture, however low an app's volume is set.
    loudest: Cell<f64>,
    /// For people who find a moving picture distracting: only the row of dots.
    still: Cell<bool>,
    /// Shows the app's symbol instead of sound, before the app has been set up.
    welcome: Cell<bool>,
    /// Whether someone can see it.
    seen_by_someone: Cell<bool>,
    link: RefCell<Option<Retained<CADisplayLink>>>,
}

define_class!(
    // SAFETY: NSView may be subclassed, and this class does not implement Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Picture]
    pub struct Scope;

    impl Scope {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            self.draw();
        }

        #[unsafe(method(frame:))]
        fn frame_due(&self, link: &CADisplayLink) {
            let picture = self.ivars();
            let before = picture.now.get();
            self.advance(link.timestamp());
            // It stands still while the filter is off and when nothing has played for a while.
            if !picture.still.get() && (picture.now.get() - before).abs() > 0.01 {
                self.setNeedsDisplay(true);
            }
        }
    }
);

impl Scope {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Picture::default());
        // SAFETY: `init` of NSView, on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }

    /// Shows the sound of an engine, or a still row of dots.
    pub fn show(&self, source: Option<&Arc<Shared>>) {
        let picture = self.ivars();
        let same = match (&*picture.source.borrow(), source) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        *picture.source.borrow_mut() = source.cloned();
        picture.levels.borrow_mut().clear();
        picture.dropped.set(0);
        picture.seen.set(0);
        picture.now.set(0.0);
        self.setNeedsDisplay(true);
        self.start_or_stop();
    }

    pub fn set_still(&self, still: bool) {
        if self.ivars().still.replace(still) != still {
            self.setNeedsDisplay(true);
            self.start_or_stop();
        }
    }

    pub fn set_welcome(&self, welcome: bool) {
        if self.ivars().welcome.replace(welcome) != welcome {
            self.setNeedsDisplay(true);
        }
    }

    /// Draws only while someone can see it.
    pub fn set_running(&self, running: bool) {
        self.ivars().seen_by_someone.set(running);
        self.start_or_stop();
    }

    /// Follows the screen only while there is something that moves.
    fn start_or_stop(&self) {
        let picture = self.ivars();
        let moves = !picture.still.get() && picture.source.borrow().is_some();
        let mut link = picture.link.borrow_mut();
        if !(moves && picture.seen_by_someone.get()) {
            if let Some(link) = link.take() {
                link.invalidate();
            }
            return;
        }
        if link.is_none() {
            let target: &AnyObject = self;
            // SAFETY: `frame:` takes the link as its only argument.
            let new = unsafe { self.displayLinkWithTarget_selector(target, sel!(frame:)) };
            // SAFETY: the run loop of the main thread, which this is.
            unsafe { new.addToRunLoop_forMode(&NSRunLoop::currentRunLoop(), NSRunLoopCommonModes) };
            *link = Some(new);
        }
    }

    /// Reads the latest loudness for `summary` when the picture stands still.
    pub fn catch_up(&self) {
        if self.ivars().link.borrow().is_none() {
            self.advance(CACurrentMediaTime());
        }
    }

    /// Whether anything can be heard, and whether some of what plays is being held back. For VoiceOver.
    pub fn summary(&self) -> (bool, bool) {
        let levels = self.ivars().levels.borrow();
        let recent = &levels[levels.len().saturating_sub(50)..];
        let sum = recent
            .iter()
            .fold((0.0, 0.0), |sum, l| (sum.0 + l.everything, sum.1 + l.heard));
        // Compared with the loudest of late, so that it holds at any volume.
        let audible =
            recent.len() as f32 * 10f32.powf((self.ivars().loudest.get() as f32 - 30.0) / 10.0);
        (sum.1 > audible, sum.0 > audible && sum.1 < 0.5 * sum.0)
    }

    /// Moves the picture on to `time`, in seconds.
    pub fn advance(&self, time: f64) {
        let picture = self.ivars();
        if let Some(source) = &*picture.source.borrow() {
            let mut levels = picture.levels.borrow_mut();
            picture
                .seen
                .set(source.levels.since(picture.seen.get(), &mut levels));
            // More than fits on the widest screen we draw on.
            let excess = levels.len().saturating_sub(600);
            levels.drain(..excess);
            picture.dropped.set(picture.seen.get() - levels.len());
        }
        let passed = (time - picture.last_frame.replace(time)).clamp(0.0, 0.1);
        let peak = picture
            .levels
            .borrow()
            .iter()
            .fold(0.0, |peak: f32, level| peak.max(level.everything));
        let (peak, before) = (decibels(peak).max(QUIETEST), picture.loudest.get());
        // Up at once, so that nothing is cut off, and down slowly.
        picture.loudest.set(if peak > before || before == 0.0 {
            peak
        } else {
            before + (peak - before) * passed
        });
        let goal = picture.seen.get() as f64 - MARGIN;
        let now = picture.now.get() + passed * 100.0;
        // Drift gently towards the audio, and catch up at once after a pause.
        let gap = goal - now;
        picture.now.set(
            if gap.abs() > 30.0 {
                goal
            } else {
                now + gap * 0.08
            }
            .max(0.0),
        );
    }

    /// The loudest readings of a bar, from 0 to 1.
    fn bar(&self, slot: i64) -> (f64, f64) {
        let picture = self.ivars();
        let (levels, dropped) = (picture.levels.borrow(), picture.dropped.get() as i64);
        let last = picture.now.get() as i64;
        let readings = (slot * SLOT as i64..(slot + 1) * SLOT as i64).filter(|at| *at <= last);
        let loudest = readings.fold(Level::default(), |loudest, at| {
            let level = usize::try_from(at - dropped)
                .ok()
                .and_then(|at| levels.get(at))
                .copied()
                .unwrap_or_default();
            Level {
                everything: loudest.everything.max(level.everything),
                heard: loudest.heard.max(level.heard),
            }
        });
        (self.height(loudest.everything), self.height(loudest.heard))
    }

    /// Loudness as a share of the picture's height.
    fn height(&self, mean_square: f32) -> f64 {
        let loudness = decibels(mean_square);
        if loudness < QUIETEST {
            return 0.0;
        }
        let below = self.ivars().loudest.get() - loudness;
        (1.0 - below / RANGE).clamp(0.0, 1.0).powf(1.3)
    }

    fn draw(&self) {
        let NSRect { size, .. } = self.bounds();
        if self.ivars().welcome.get() {
            draw_symbol(NSPoint::new(size.width / 2.0, size.height / 2.0), 120.0);
            return;
        }
        let (middle, reach) = (
            NSPoint::new(size.width / 2.0, size.height / 2.0),
            size.width / 2.0 - WIDTH,
        );
        let (everything, heard) = (NSBezierPath::new(), NSBezierPath::new());
        let position = self.ivars().now.get() / SLOT as f64;
        let (newest, moved) = (
            position.floor() as i64,
            if self.ivars().still.get() {
                0.0
            } else {
                position.fract()
            },
        );
        for back in 0..=(reach / STEP) as i64 {
            let distance = (back as f64 + moved) * STEP;
            if distance > reach {
                break;
            }
            // Full size in the middle, small dots at the edges.
            let nearness = 1.0 - (distance / reach).powi(2);
            let width = WIDTH * (0.35 + 0.65 * nearness);
            let (all, voice) = if self.ivars().still.get() {
                (0.0, 0.0)
            } else {
                self.bar(newest - back)
            };
            let tall = |share: f64| width + share * nearness * (size.height - width);
            for side in [-1.0, 1.0] {
                let x = middle.x + side * distance;
                add_bar(&everything, x, middle.y, width, tall(all));
                if voice > 0.02 {
                    add_bar(&heard, x, middle.y, width, tall(voice.min(all)));
                }
            }
        }
        theme::quiet().setFill();
        everything.fill();
        if self.ivars().source.borrow().is_some() {
            let dot = NSBezierPath::new();
            add_bar(&dot, middle.x, middle.y, WIDTH, WIDTH);
            NSColor::setFill(&theme::voice());
            dot.fill();
            heard.fill();
        }
    }
}

fn decibels(mean_square: f32) -> f64 {
    10.0 * f64::from(mean_square.max(1e-12)).log10()
}

fn add_bar(path: &NSBezierPath, x: f64, y: f64, width: f64, height: f64) {
    let bar = NSRect::new(
        NSPoint::new(x - width / 2.0, y - height / 2.0),
        NSSize::new(width, height),
    );
    path.appendBezierPathWithRoundedRect_xRadius_yRadius(bar, width / 2.0, width / 2.0);
}

/// The app's symbol: someone with raised arms who is also a tuning fork, and whose head is the voice. The numbers are
/// those of `assets/AppIcon.icon`, on its grid of 1024.
fn draw_symbol(middle: NSPoint, height: f64) {
    let scale = height / 744.0;
    let at = |x: f64, y: f64| {
        NSPoint::new(
            middle.x + (x - 512.0) * scale,
            middle.y - (y - 508.0) * scale,
        )
    };
    let fork = NSBezierPath::new();
    fork.setLineWidth(118.0 * scale);
    fork.setLineCapStyle(NSLineCapStyle::Round);
    fork.moveToPoint(at(333.0, 335.0));
    fork.lineToPoint(at(333.0, 482.0));
    fork.appendBezierPathWithArcWithCenter_radius_startAngle_endAngle(
        at(512.0, 482.0),
        179.0 * scale,
        180.0,
        360.0,
    );
    fork.lineToPoint(at(691.0, 335.0));
    fork.moveToPoint(at(512.0, 661.0));
    fork.lineToPoint(at(512.0, 821.0));
    theme::ink().setStroke();
    fork.stroke();
    let head = NSBezierPath::new();
    let (centre, width) = (at(512.0, 226.0), 180.0 * scale);
    add_bar(&head, centre.x, centre.y, width, width);
    theme::voice().setFill();
    head.fill();
}

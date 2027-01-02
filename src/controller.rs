//! Starts, stops and restarts the engine on a thread of its own, so that the window never waits for Core Audio.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use std::{fmt, mem};

use crate::apps::{self, LeftOut};
use crate::engine::{self, AnyError, Engine, Holes, Mode, Networks, Shared};
use crate::hal::{self, Source, Watch};
use crate::permission::{self, Permission};
use crate::recovery::{Doubt, Recovery, Rescue, Tries};
use crate::{battery, dpdf, network};

enum Command {
    /// The mode to run in, or `None` for off.
    Set(Option<Mode>),
    /// Bundle identifiers of the apps that keep their own sound.
    LeaveAlone(Vec<String>),
    /// A process started or stopped using sound.
    AppsChanged,
    OutputChanged,
    /// A start has failed, and the next one may work. As after a change of the output, macOS gets a moment first.
    TryAgain,
}

#[derive(Clone)]
pub enum Status {
    Off,
    Starting,
    /// Waiting for the user to answer macOS's permission prompt.
    Asking,
    On(Arc<Shared>, Without),
    NotAllowed,
    Failed(String),
}

/// What the filter that plays has to do without. As long as it is still loading, nothing counts as missing.
#[derive(Clone, Copy, Default)]
pub struct Without {
    /// Apple's simpler filter plays alone.
    pub voice_network: bool,
    /// Every voice plays, although the user has chosen Main Speaker.
    pub speaker_model: bool,
}

#[derive(Clone)]
pub struct Controller {
    commands: Sender<Command>,
    status: Arc<Mutex<Status>>,
    /// See `Shared::set_background`. Every new filter starts with it.
    background: Arc<AtomicU32>,
    /// How often a mode was chosen. A start gives way as soon as another one is.
    choices: Arc<AtomicUsize>,
}

impl Controller {
    pub fn start(models: PathBuf) -> std::io::Result<Self> {
        let (commands, queue) = mpsc::channel();
        let this = Self {
            commands,
            status: Arc::new(Mutex::new(Status::Off)),
            background: Arc::default(),
            choices: Arc::default(),
        };
        let worker = this.clone();
        thread::Builder::new()
            .name("controller".into())
            .spawn(move || worker.run(&queue, &models))?;
        Ok(this)
    }

    pub fn set(&self, mode: Option<Mode>) {
        self.choices.fetch_add(1, Relaxed);
        let _ = self.commands.send(Command::Set(mode));
    }

    pub fn leave_alone(&self, apps: &[String]) {
        let _ = self.commands.send(Command::LeaveAlone(apps.to_vec()));
    }

    /// How much of everything else to leave in, from 0 to 1.
    pub fn set_background(&self, share: f32) {
        self.background.store(share.to_bits(), Relaxed);
        if let Status::On(shared, _) = self.status() {
            shared.set_background(share);
        }
    }

    fn background(&self) -> f32 {
        f32::from_bits(self.background.load(Relaxed))
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Lets every voice through again until a new main speaker is found.
    pub fn choose_speaker_again(&self) {
        if let Status::On(shared, _) = self.status() {
            shared.forget.store(true, Relaxed);
            shared.locked.store(false, Relaxed);
        }
    }

    fn report(&self, status: Status) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }

    fn run(&self, queue: &Receiver<Command>, models: &Path) {
        let mut wanted = None;
        let mut left_alone = Vec::new();
        let mut running: Option<Running> = None;
        let mut recovery = Recovery::default();
        // Watched for as long as the app runs, so that no change is missed while an engine starts or after one failed.
        let _default = Watch::default_output(self.sends(|| Command::OutputChanged));
        let _apps = Watch::processes(self.sends(|| Command::AppsChanged));
        loop {
            let mut new_output = false;
            let mut apply =
                |command, wanted: &mut Option<Mode>, recovery: &mut Recovery| match command {
                    Command::Set(mode) => {
                        *wanted = mode;
                        // What did not work gets another chance. Only the Mac is still as slow as it was.
                        recovery.tries = Tries::default();
                        recovery.rescue = Rescue::default();
                    }
                    Command::LeaveAlone(apps) => left_alone = apps,
                    Command::AppsChanged => {}
                    Command::OutputChanged => {
                        new_output = true;
                        recovery.tries = Tries::default();
                    }
                    Command::TryAgain => new_output = true,
                };
            // Without permission every look starts a process, so look less often.
            let waits = matches!(self.status(), Status::NotAllowed);
            let pause = Duration::from_secs(if waits { 3 } else { 1 });
            let command = match queue.recv_timeout(pause) {
                Err(RecvTimeoutError::Disconnected) => return,
                command => command.ok(),
            };
            // When a start fails, the filter that played until then ends, and that is a change, too. It must not start the next
            // try.
            let just_failed = recovery.tries.just_failed(Instant::now());
            if just_failed && matches!(command, Some(Command::AppsChanged)) {
                continue;
            }
            let mut nothing_new = command.is_none();
            if let Some(command) = command {
                apply(command, &mut wanted, &mut recovery);
            }
            // The user may just have allowed it in System Settings.
            if nothing_new && waits && permission::check() != Permission::Allowed {
                continue;
            }
            if let Some(now) = &mut running {
                match now.check_up() {
                    Health::Good => {}
                    Health::Slow { silent } => {
                        // Once for each filter: what is further down has not been tried yet.
                        if now.role.is_on(recovery.ladder.step) {
                            recovery.ladder.down(Instant::now());
                        }
                        if silent {
                            now.role = Role::HoldsBack;
                        }
                    }
                    Health::Stuck if recovery.rescue.may_help(Instant::now()) => {
                        running = None;
                        nothing_new = false;
                    }
                    Health::Stuck => {}
                    Health::Deaf { proven }
                        if proven || recovery.rescue.may_help(Instant::now()) =>
                    {
                        now.role = Role::HoldsBack;
                        nothing_new = false;
                    }
                    Health::Deaf { .. } => {}
                    Health::NoSpeakerModel => {
                        now.role = Role::Meanwhile;
                        recovery.rescue.speaker_stopped(Instant::now());
                        nothing_new = false;
                    }
                    Health::Broken(_) if recovery.rescue.may_help(Instant::now()) => {
                        now.role = Role::HoldsBack;
                        nothing_new = false;
                    }
                    Health::Broken(problem) => {
                        recovery.tries.failed(Instant::now(), false);
                        self.stop(&mut running, problem);
                    }
                }
            }
            // Only while something plays. Then the warm-up shows whether the Mac is fast enough by now, and nobody hears it if not.
            if let Some(now) = &running
                && now.engine.shared.loudness() > 0.0
            {
                recovery.ladder.look_up(Instant::now());
            }
            if !nothing_new {
                let starts = wanted.is_some() && running.is_none();
                if starts && permission::answer() == Permission::Unknown {
                    self.report(Status::Asking);
                    permission::request();
                }
                // Of several clicks, or clicks made while macOS was asking, only the last counts.
                queue
                    .try_iter()
                    .for_each(|command| apply(command, &mut wanted, &mut recovery));
            }
            // After the queue: a start only gives way to a choice that is still in there.
            let choice = self.choices.load(Relaxed);
            let current = running
                .as_ref()
                .is_none_or(|now| now.engine.is_on_current_output());
            if new_output || !current {
                // The old output must not go on playing. Its filter still holds the apps back until there is a new one.
                if let Some(now) = &running {
                    now.engine.shared.audible.store(current, Relaxed);
                }
                // Plugging in headphones reports several changes in a row, and the new device needs a moment.
                thread::sleep(Duration::from_millis(200));
            }
            let Some(chosen) = wanted else {
                if let Some(now) = running.take() {
                    now.engine.fade_out();
                }
                self.report(Status::Off);
                // Off and on again gives everything another chance.
                recovery = Recovery::default();
                continue;
            };
            // On battery, ten milliseconds are not worth twice the work. But a new filter would have to get to know the main speaker
            // again, so that waits for a pause.
            let follows = running
                .as_ref()
                .is_some_and(|now| now.role.follows() && now.engine.shared.locked.load(Relaxed));
            if !follows {
                let saves = battery::is_in_use();
                recovery
                    .ladder
                    .begin_at(if saves { network::SAVING } else { 0 });
            }
            let plan = Plan {
                mode: recovery.rescue.mode(chosen),
                step: recovery.ladder.step,
            };
            if let Some(now) = &mut running
                && now.engine.is_on_current_output()
            {
                now.engine.shared.audible.store(true, Relaxed);
                let cycles = now.engine.shared.cycles.load(Relaxed);
                let calm = nothing_new && !now.left_out.in_a_call;
                if now.looks.is_due(cycles, calm)
                    && let Ok(left_out) = apps::left_out(&left_alone)
                    && !now.leave_out(left_out)
                {
                    // Start a new filter with the right apps instead.
                    now.role = Role::HoldsBack;
                }
                if now.role == Role::For(plan) {
                    continue;
                }
            }
            // After a start that has failed, the next one waits for its time, unless there is something new.
            if nothing_new && !recovery.tries.is_next_due(Instant::now()) {
                continue;
            }
            if permission::check() == Permission::Denied {
                running = None;
                self.report(Status::NotAllowed);
                continue;
            }
            // While it tries by itself, the window goes on saying what is wrong.
            let quietly = nothing_new && matches!(self.status(), Status::Failed(_));
            if running.is_none() && !quietly {
                self.report(Status::Starting);
            }
            match self.start_engine(plan, models, &left_alone, &mut running, choice) {
                Ok(false) => {} // The next choice is waiting in the queue.
                Ok(true) => {
                    if let Some(now) = &running {
                        self.report(now.status(chosen));
                        // Last, because it may have been changed until now.
                        now.engine.shared.set_background(self.background());
                    }
                }
                Err(error) if error.is::<TooSlow>() => {
                    // Nobody has heard it. What plays goes on, and the next step is tried at once.
                    recovery.ladder.down(Instant::now());
                    let _ = self.commands.send(Command::TryAgain);
                }
                Err(error) => {
                    let still_plays = takes_over(&running);
                    recovery.tries.failed(Instant::now(), still_plays);
                    if recovery.tries.is_next_due(Instant::now()) {
                        // What plays goes on until then.
                        let _ = self.commands.send(Command::TryAgain);
                        continue;
                    }
                    match &running {
                        // It is not the right one, but it lets nothing but voices through.
                        Some(now) if still_plays && now.role.will_do(plan.mode) => {
                            self.report(now.status(chosen));
                        }
                        _ => self.stop(&mut running, error.to_string()),
                    }
                }
            }
        }
    }

    /// Gives the apps their own sound back, and says why.
    fn stop(&self, running: &mut Option<Running>, problem: String) {
        if let Some(now) = running.take() {
            now.engine.fade_out();
        }
        self.report(Status::Failed(problem));
    }

    /// Starts the filter for `plan` in the place of the one in `running`, if any. Gives up, with `false`, when another mode is
    /// chosen after `choice`.
    fn start_engine(
        &self,
        plan: Plan,
        models: &Path,
        left_alone: &[String],
        running: &mut Option<Running>,
        choice: usize,
    ) -> Result<bool, AnyError> {
        let now = running.as_ref();
        let silent = now.is_some_and(|now| now.engine.shared.is_silent());
        if silent || !takes_over(running) {
            // Loading a network and warming up takes half a second. Until then Apple's filter plays every voice.
            match self.change_engine(Networks::default(), left_alone, running, choice)? {
                Some(shared) => self.report(Status::On(shared, Without::default())),
                None => return Ok(false),
            }
        }
        let still_wanted = || self.choices.load(Relaxed) == choice;
        let rate = hal::sample_rate(hal::default_output()?)?;
        // How much of the voice network this Mac can do. `None` once even the least was too much.
        let pace = network::PACES.get(plan.step).copied();
        let voice = pace.is_some() && rate == dpdf::RATE as f64;
        let models = models.to_owned();
        let loading = thread::spawn(move || Networks::load(plan.mode, voice, &models));
        wait(Duration::MAX, || still_wanted() && !loading.is_finished());
        if !still_wanted() {
            return Ok(false);
        }
        let loaded = loading.join().map_err(|_| "loading the networks crashed")?;
        let mut networks = loaded?;
        if let (Some(voice), Some(pace)) = (&mut networks.voice, pace) {
            voice.pace = pace;
        }
        // Without the voice network there is only one setting. And one that only holds the apps back has to go, even if the next one is
        // of the same kind.
        let plays_already = networks.voice.is_none()
            && running.as_ref().is_some_and(|now| match now.role {
                Role::For(old) => now.simpler && old.mode == plan.mode,
                Role::Meanwhile => now.plain && networks.are_none(),
                Role::HoldsBack => false,
            });
        if !plays_already {
            let changed = self.change_engine(networks, left_alone, running, choice)?;
            if changed.is_none() {
                return Ok(false);
            }
        }
        if let Some(now) = running {
            now.role = Role::For(plan);
        }
        Ok(true)
    }

    /// Replaces the engine in `running`, if any, without letting raw sound through. Gives up, with `None`, when another
    /// mode is chosen after `choice`, and with `TooSlow` if the listener would notice that the voice network is.
    fn change_engine(
        &self,
        networks: Networks,
        left_alone: &[String],
        running: &mut Option<Running>,
        choice: usize,
    ) -> Result<Option<Arc<Shared>>, AnyError> {
        let still_wanted = || self.choices.load(Relaxed) == choice;
        let (plain, simpler) = (networks.are_none(), networks.voice.is_none());
        let left_out = apps::left_out(left_alone)?;
        let source = Source::EverythingExcept(&left_out.processes);
        let engine = Engine::start(networks, source, None)?;
        engine.shared.set_background(self.background());
        let rate = Watch::sample_rate(engine.output, self.sends(|| Command::OutputChanged));
        if !engine.is_on_current_output() {
            // It changed while we were starting, perhaps before anyone was watching.
            let _ = self.commands.send(Command::OutputChanged);
        }
        if takes_over(running) {
            wait(engine::WARM_UP, || {
                still_wanted() && engine.is_on_current_output()
            });
            if still_wanted() && !engine.is_on_current_output() {
                // Too late for this output. The old filter goes silent, and a new one starts on the right one.
                let _ = self.commands.send(Command::OutputChanged);
                return Ok(None);
            }
            // More than one answer in ten was late, or none has come. A setting that is too slow costs the listener more than one
            // that is a few milliseconds later.
            if !simpler && (engine.shared.slowness() > 0.25 || engine.shared.is_silent()) {
                return Err(TooSlow.into());
            }
        }
        if !still_wanted() {
            return Ok(None);
        }
        // The slider may have moved since this filter was made.
        engine.shared.set_background(self.background());
        engine.shared.audible.store(true, Relaxed);
        // The old engine holds the apps back until the new one does. While nothing plays that takes until the next sound.
        let holds = || engine.shared.cycles.load(Relaxed) > 0;
        wait(Duration::from_millis(100), || !holds());
        if let Some(old) = running.take() {
            old.engine.fade_out();
        }
        let shared = engine.shared.clone();
        *running = Some(Running {
            engine,
            role: Role::Meanwhile,
            plain,
            simpler,
            left_out,
            looks: Looks::default(),
            _rate: rate,
            checked: Instant::now(),
            cycles: 0,
            missing: 0,
            doubt: Doubt::default(),
            holes: 0,
        });
        Ok(Some(shared))
    }

    fn sends(&self, command: fn() -> Command) -> impl Fn() + Send + Sync + 'static {
        let commands = self.commands.clone();
        move || {
            let _ = commands.send(command());
        }
    }
}

/// The voice network gives its answers too late, or none at all.
#[derive(Debug)]
struct TooSlow;

impl fmt::Display for TooSlow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the voice network is too slow")
    }
}

impl Error for TooSlow {}

/// Waits while `more` holds, but no longer than `most`.
fn wait(most: Duration, more: impl Fn() -> bool) {
    let started = Instant::now();
    while more() && started.elapsed() < most {
        thread::sleep(Duration::from_millis(5));
    }
}

/// Whether the filter in `running` plays on the right output, so that the next one can take its place without a gap.
fn takes_over(running: &Option<Running>) -> bool {
    let now = running.as_ref();
    now.is_some_and(|now| now.engine.is_on_current_output())
}

/// What a filter is started for: the mode, and the step of the ladder that says how much the voice network has to do.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    mode: Mode,
    step: usize,
}

/// What the filter that runs is good for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    /// It does what it was started for.
    For(Plan),
    /// It plays every voice until the right one takes its place.
    Meanwhile,
    /// It no longer does its work. It only holds the apps back until the next one plays.
    HoldsBack,
}

impl Role {
    /// Whether the filter may go on when the right one for `mode` cannot be started. For somebody who wants the main speaker
    /// every voice will do until then, but not the other way round.
    fn will_do(self, mode: Mode) -> bool {
        match self {
            Self::For(plan) => plan.mode == mode || plan.mode == Mode::EveryVoice,
            Self::Meanwhile => true,
            Self::HoldsBack => false,
        }
    }

    /// Whether the filter was started for this step of the ladder.
    fn is_on(self, step: usize) -> bool {
        matches!(self, Self::For(plan) if plan.step == step)
    }

    /// Whether only the main speaker plays.
    fn follows(self) -> bool {
        matches!(self, Self::For(plan) if plan.mode == Mode::MainSpeaker)
    }
}

/// Says every second whether to look which apps keep their own sound.
///
/// macOS gives no notice when an app takes the microphone or lets go of it. But a look keeps its audio service busy for 6 to
/// 20 ms, so while nothing plays one in ten seconds is enough.
#[derive(Default)]
struct Looks {
    /// How many callbacks there had been the last time.
    cycles: u64,
    /// Seconds in a row, up to now, in which nothing has happened.
    quiet: u32,
}

impl Looks {
    fn is_due(&mut self, cycles: u64, calm: bool) -> bool {
        let plays = mem::replace(&mut self.cycles, cycles) != cycles;
        self.quiet = if plays || !calm { 0 } else { self.quiet + 1 };
        // Once more after the last change, because an app that has just been opened may not have been known as one.
        self.quiet < 2 || self.quiet.is_multiple_of(10)
    }
}

struct Running {
    engine: Engine,
    role: Role,
    /// It is Apple's filter alone.
    plain: bool,
    /// It works without the voice network.
    simpler: bool,
    left_out: LeftOut,
    looks: Looks,
    _rate: Watch,
    /// When it was last looked after, how many callbacks there had been, and how often in a row none had come.
    checked: Instant,
    cycles: u64,
    missing: u32,
    doubt: Doubt,
    /// Holes in the sound until it was last looked after.
    holes: u64,
}

enum Health {
    Good,
    /// Apps play, but the filter no longer gets a callback, for example after the Mac slept.
    Stuck,
    /// It gets callbacks, but with nothing in them, although a new tap hears something, which is the proof. Or there are holes in the
    /// sound. On macOS 26 both happen to a tap now and then, and it stays like that.
    Deaf {
        proven: bool,
    },
    /// The voice network gives too many answers too late, or none, and then nothing plays.
    Slow {
        silent: bool,
    },
    /// The speaker model has stopped, and every voice plays.
    NoSpeakerModel,
    Broken(String),
}

impl Running {
    /// Looks after the engine: after its voice filter every time, and after the rest every two seconds.
    fn check_up(&mut self) -> Health {
        let shared = &self.engine.shared;
        let silent = shared.is_silent();
        if silent && self.simpler {
            return Health::Broken("the voice filter has stopped".into());
        }
        if silent || shared.slowness() >= 1.0 {
            return Health::Slow { silent };
        }
        let hears = || shared.loudness() > 0.0;
        let cycles = shared.cycles.load(Relaxed);
        let source = Source::EverythingExcept(&self.left_out.processes);
        if self.doubt.is_due(hears(), cycles, Instant::now())
            && something_plays(&self.left_out.processes)
            && hal::is_heard(source).unwrap_or(false)
        {
            // Or the sound has just come back, and this filter hears it, too.
            thread::sleep(Duration::from_millis(200));
            if !hears() {
                return Health::Deaf { proven: true };
            }
        }
        if self.checked.elapsed() < Duration::from_millis(1900) {
            return Health::Good;
        }
        self.checked = Instant::now();
        let before = mem::replace(&mut self.holes, shared.holes.load(Relaxed));
        if self.holes >= before + Holes::TOO_MANY {
            return Health::Deaf { proven: false };
        }
        // Known already if it only plays until the next one does.
        if shared.broken.load(Relaxed) && self.role != Role::Meanwhile {
            return Health::NoSpeakerModel;
        }
        let before = mem::replace(&mut self.cycles, shared.cycles.load(Relaxed));
        self.missing = if self.cycles == before && something_plays(&self.left_out.processes) {
            self.missing + 1
        } else {
            0
        };
        if self.missing >= 2 {
            return Health::Stuck;
        }
        match self.engine.rest_after(10.0) {
            Ok(()) => Health::Good,
            Err(error) => Health::Broken(error.to_string()),
        }
    }

    /// Lets exactly these processes keep their own sound. `false` if macOS refuses.
    fn leave_out(&mut self, left_out: LeftOut) -> bool {
        let same = left_out.processes == self.left_out.processes;
        let done = same || self.engine.leave_out(&left_out.processes).is_ok();
        if done {
            self.left_out = left_out;
        }
        done
    }

    /// What to tell somebody who has chosen `mode`.
    fn status(&self, mode: Mode) -> Status {
        let without = Without {
            voice_network: self.simpler,
            speaker_model: mode == Mode::MainSpeaker && !self.role.follows(),
        };
        Status::On(self.engine.shared.clone(), without)
    }
}

/// Whether any app but those left out is playing sound.
fn something_plays(left_out: &[hal::AudioObject]) -> bool {
    let processes = hal::processes().unwrap_or_default();
    let others = processes.iter().filter(|one| !left_out.contains(one));
    others.into_iter().any(|one| hal::is_playing(*one))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_ends_only_if_it_would_play_too_little_or_nothing() {
        use Mode::{EveryVoice, MainSpeaker};
        let plays = |mode| Role::For(Plan { mode, step: 1 });
        for (role, wanted, goes_on) in [
            // A better one of the same kind could not be started.
            (plays(EveryVoice), EveryVoice, true),
            (plays(MainSpeaker), MainSpeaker, true),
            // Main Speaker cannot be started, or has stopped.
            (plays(EveryVoice), MainSpeaker, true),
            (Role::Meanwhile, MainSpeaker, true),
            // Apple's filter is still alone.
            (Role::Meanwhile, EveryVoice, true),
            (plays(MainSpeaker), EveryVoice, false),
            (Role::HoldsBack, EveryVoice, false),
            (Role::HoldsBack, MainSpeaker, false),
        ] {
            assert_eq!(role.will_do(wanted), goes_on, "{role:?} for {wanted:?}");
        }
    }

    #[test]
    fn the_apps_are_looked_at_every_second_as_long_as_something_happens() {
        let mut looks = Looks::default();
        assert!((1..9).all(|cycles| looks.is_due(cycles, true)), "it plays");
        let quiet = (1..=30).filter(|_| looks.is_due(8, true));
        assert_eq!(quiet.collect::<Vec<_>>(), [1, 10, 20, 30]);
        assert!(looks.is_due(8, false), "something is new");
        assert!(looks.is_due(8, true), "the new app was not known as one");
        assert!(!looks.is_due(8, true));
        let call = (0..30).all(|_| looks.is_due(8, false));
        assert!(call, "after the call the app would keep its sound");
    }
}

//! Starts, stops and restarts the engine on a thread of its own, so that the menu never waits for Core Audio.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::engine::{self, AnyError, Engine, Mode, Shared};
use crate::hal::{self, Source, Watch};
use crate::permission::{self, Permission};
use crate::speaker::Model;

enum Command {
    /// The mode to run in, or `None` for off.
    Set(Option<Mode>),
    OutputChanged,
}

#[derive(Clone)]
pub enum Status {
    Off,
    /// Loading, or waiting for the user to answer macOS's permission prompt.
    Starting,
    On(Arc<Shared>),
    NotAllowed,
    Failed(String),
}

#[derive(Clone)]
pub struct Controller {
    commands: Sender<Command>,
    status: Arc<Mutex<Status>>,
}

impl Controller {
    pub fn start(models: PathBuf) -> std::io::Result<Self> {
        let (commands, queue) = mpsc::channel();
        let this = Self {
            commands,
            status: Arc::new(Mutex::new(Status::Off)),
        };
        let worker = this.clone();
        thread::Builder::new()
            .name("controller".into())
            .spawn(move || worker.run(&queue, &models))?;
        Ok(this)
    }

    pub fn set(&self, mode: Option<Mode>) {
        let _ = self.commands.send(Command::Set(mode));
    }

    pub fn status(&self) -> Status {
        self.status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Lets every voice through again until a new main speaker is found.
    pub fn choose_speaker_again(&self) {
        if let Status::On(shared) = self.status() {
            shared.forget.store(true, Relaxed);
        }
    }

    fn report(&self, status: Status) {
        *self.status.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }

    fn run(&self, queue: &Receiver<Command>, models: &Path) {
        let mut wanted = None;
        let mut running: Option<Running> = None;
        // Watched for as long as the app runs, so that no change is missed while an engine starts or after one failed.
        let _default = Watch::default_output(self.on_output_change());
        loop {
            let mut new_output = false;
            let mut apply = |command, wanted: &mut Option<Mode>| match command {
                Command::Set(mode) => *wanted = mode,
                Command::OutputChanged => new_output = true,
            };
            match queue.recv_timeout(Duration::from_secs(1)) {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => match &running {
                    Some(now) => {
                        if let Err(error) = now.engine.rest_after(10.0) {
                            running = None;
                            self.report(Status::Failed(error.to_string()));
                        }
                        continue;
                    }
                    // The user may just have allowed it in System Settings.
                    None if matches!(self.status(), Status::NotAllowed)
                        && permission::check() == Permission::Allowed => {}
                    None => continue,
                },
                Ok(command) => apply(command, &mut wanted),
            }
            if wanted.is_some() && permission::check() == Permission::Unknown {
                self.report(Status::Starting);
                permission::request();
            }
            // Of several clicks, or clicks made while macOS was asking, only the last counts.
            queue
                .try_iter()
                .for_each(|command| apply(command, &mut wanted));
            if new_output {
                // Plugging in headphones reports several changes in a row, and the new device needs a moment.
                thread::sleep(Duration::from_millis(200));
            }
            let Some(mode) = wanted else {
                running = None;
                self.report(Status::Off);
                continue;
            };
            if running
                .as_ref()
                .is_some_and(|now| now.mode == mode && now.engine.is_on_current_output())
            {
                continue;
            }
            if permission::check() == Permission::Denied {
                running = None;
                self.report(Status::NotAllowed);
                continue;
            }
            self.report(Status::Starting);
            match self.start_engine(mode, models, &mut running) {
                Ok(shared) => self.report(Status::On(shared)),
                Err(error) => self.report(Status::Failed(error.to_string())),
            }
        }
    }

    fn start_engine(
        &self,
        mode: Mode,
        models: &Path,
        running: &mut Option<Running>,
    ) -> Result<Arc<Shared>, AnyError> {
        // Loading takes a second. Until the old engine is dropped it goes on filtering, so do this first.
        let model = match mode {
            Mode::EveryVoice => Ok(None),
            Mode::MainSpeaker => Model::load(models).map(Some),
        };
        *running = None;
        let ourselves = hal::process(std::process::id() as i32)?;
        let engine = Engine::start(
            model?,
            Source::EverythingExcept(&[ourselves]),
            engine::BLOCK,
        )?;
        let rate = Watch::sample_rate(engine.output, self.on_output_change());
        if !engine.is_on_current_output() {
            // It changed while we were starting, perhaps before anyone was watching.
            let _ = self.commands.send(Command::OutputChanged);
        }
        let shared = engine.shared.clone();
        *running = Some(Running {
            engine,
            mode,
            _rate: rate,
        });
        Ok(shared)
    }

    fn on_output_change(&self) -> impl Fn() + Send + Sync + 'static {
        let commands = self.commands.clone();
        move || {
            let _ = commands.send(Command::OutputChanged);
        }
    }
}

struct Running {
    engine: Engine,
    mode: Mode,
    _rate: Watch,
}

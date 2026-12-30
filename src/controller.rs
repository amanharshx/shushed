//! Starts, stops and restarts the engine on a thread of its own, so that the menu never waits for Core Audio.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::engine::{self, AnyError, Engine, Mode, Shared};
use crate::hal::{self, OutputWatch, Source};
use crate::permission::{self, Permission};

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
        let mut running: Option<(Engine, OutputWatch)> = None;
        loop {
            match queue.recv_timeout(Duration::from_secs(1)) {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some(Err(error)) =
                        running.as_ref().map(|(engine, _)| engine.rest_after(10.0))
                    {
                        running = None;
                        self.report(Status::Failed(error.to_string()));
                    }
                    continue;
                }
                Ok(Command::Set(mode)) => wanted = mode,
                Ok(Command::OutputChanged) => {
                    // Plugging in headphones reports several changes in a row, and the new device needs a moment.
                    thread::sleep(Duration::from_millis(200));
                    let unchanged = running.as_ref().is_some_and(|(engine, _)| {
                        hal::default_output() == Ok(engine.output)
                            && hal::sample_rate(engine.output) == Ok(engine.rate)
                    });
                    if unchanged {
                        continue;
                    }
                }
            }
            running = None; // gives the apps their own sound back
            let Some(mode) = wanted else {
                self.report(Status::Off);
                continue;
            };
            self.report(Status::Starting);
            if permission::request() == Permission::Denied {
                self.report(Status::NotAllowed);
                continue;
            }
            match self.engine(mode, models) {
                Ok((engine, watch)) => {
                    self.report(Status::On(engine.shared.clone()));
                    running = Some((engine, watch));
                }
                Err(error) => self.report(Status::Failed(error.to_string())),
            }
        }
    }

    fn engine(&self, mode: Mode, models: &Path) -> Result<(Engine, OutputWatch), AnyError> {
        let ourselves = hal::process(std::process::id() as i32)?;
        let engine = Engine::start(
            mode,
            models,
            Source::EverythingExcept(&[ourselves]),
            engine::BLOCK,
        )?;
        let changed = self.commands.clone();
        let watch = OutputWatch::new(engine.output, move || {
            let _ = changed.send(Command::OutputChanged);
        });
        Ok((engine, watch))
    }
}

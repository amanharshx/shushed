//! ONNX Runtime, which runs both networks.

use std::sync::{Mutex, PoisonError};

use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::{AutoDevicePolicy, SessionBuilder};

/// Ready to open a network that gives small answers at a steady pace.
pub fn session() -> ort::Result<SessionBuilder> {
    Ok(Session::builder(&runtime()?)?
        .with_intra_threads(1)?
        .with_inter_threads(1)?
        // By itself, `ort` hands the networks to Core ML. There they take seconds to load instead of 40 ms, answer half as
        // fast, use several times the power, and the voice sample describes a slightly different voice.
        .with_auto_device(AutoDevicePolicy::PreferCPU)?)
}

/// ONNX Runtime allows one environment per process, so every network shares it.
fn runtime() -> ort::Result<Environment> {
    static RUNTIME: Mutex<Option<Environment>> = Mutex::new(None);
    let mut shared = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(runtime) = &*shared {
        return Ok(runtime.clone());
    }
    let runtime = ort::init().with_telemetry(false).build()?;
    Ok(shared.insert(runtime).clone())
}

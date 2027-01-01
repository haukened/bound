//! The engine for the Windows app, with what only Windows can do: keys, sealed secrets, requests, Bluetooth, and the
//! rights of files. What decides anything is in `bound-engine`.
//!
//! On other systems, `bound-stand-ins` is in place of Windows, for trying things out.
#[cfg(windows)]
mod windows;

use std::sync::Arc;

pub use bound_engine::*;
#[cfg(not(windows))]
use bound_stand_ins as windows;

uniffi::setup_scaffolding!();

/// Keeps everything in `folder`, and saves files in `received` until the owner chooses another. Makes both.
#[uniffi::export]
pub fn start(folder: String, received: String, screen: Arc<dyn Screen>) -> Result<Arc<Engine>, EngineError> {
    Engine::start(folder, received, screen, crate::windows::platform())
}

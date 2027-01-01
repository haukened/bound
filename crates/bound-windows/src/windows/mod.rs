//! What Windows does for the engine.
mod radio;
mod system;
mod web;

use std::sync::Arc;

use bound_engine::platform::{Platform, Wording};

/// Everything that the engine needs.
pub fn platform() -> Platform {
    Platform {
        wording: Wording { device: "PC", nothing_to_confirm_with: "no PIN", how_to_confirm: "Set up a PIN in Windows settings, then try again." },
        safe: Arc::new(system::WindowsSafe),
        system: Arc::new(system::WindowsSystem),
        carrier: Arc::new(|| Ok(Box::new(web::Session::new()?))),
        radio: Arc::new(radio::WindowsRadio),
        phone: None,
    }
}

//! Stands in for the system, for tests and for trying out the engine on any computer: the keys are in a plain file,
//! nothing is sealed, requests only go to this same computer, and there's no real Bluetooth. Nobody gets this as an app.
pub mod radio;
mod system;
mod web;

use std::sync::Arc;

use bound_engine::platform::{Platform, Wording};

/// Everything that the engine needs.
pub fn platform() -> Platform {
    Platform {
        wording: Wording { device: "PC", nothing_to_confirm_with: "no PIN", how_to_confirm: "Set up a PIN, then try again." },
        safe: Arc::new(system::PlainSafe),
        system: Arc::new(system::PlainSystem),
        carrier: Arc::new(|| Ok(Box::new(web::ToThisComputer))),
        radio: Arc::new(radio::Air),
        phone: None,
    }
}

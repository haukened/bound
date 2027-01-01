//! What tests have for a system: on Windows the real one, and elsewhere what stands in for it. Bluetooth never is real.
#[cfg(windows)]
#[path = "../../bound-windows/src/windows/mod.rs"]
mod real;
#[path = "../../bound-stand-ins/src/lib.rs"]
pub mod stand_ins;

use crate::platform::Platform;

pub fn platform() -> Platform {
    let platform = stand_ins::platform();
    #[cfg(windows)]
    let platform = Platform { radio: platform.radio, ..real::platform() };
    platform
}

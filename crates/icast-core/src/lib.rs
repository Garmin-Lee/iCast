// SPDX-License-Identifier: GPL-3.0-only
//! Headless iCast protocol, audio, video surface, driver and update service engine.

pub mod airplay;
pub mod driver;
pub mod media_proxy;
pub mod native_abi;
pub mod recovery;
pub mod screenshot;
pub mod service;
pub mod stall;
pub mod surface;

pub use service::{
    build_diagnostics_report, list_usb_devices_once, run_self_test, run_stdio_server, CoreConfig,
    APP_VERSION,
};

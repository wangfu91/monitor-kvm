// SPDX-License-Identifier: GPL-3.0-only

#[cfg(feature = "edge")]
pub mod agent;
pub mod cli;
pub mod config;
pub mod core;
#[cfg(all(feature = "edge", any(target_os = "macos", target_os = "windows")))]
mod edge;
pub mod error;
#[cfg(all(feature = "gui", any(target_os = "macos", target_os = "windows")))]
pub mod gui;
pub mod output;
pub mod profile;
#[cfg(any(
    feature = "gui",
    all(feature = "edge", any(target_os = "macos", target_os = "windows"))
))]
mod secure_channel;
pub mod transport;

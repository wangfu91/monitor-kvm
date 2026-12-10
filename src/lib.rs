// SPDX-License-Identifier: GPL-3.0-only

#[cfg(feature = "edge")]
pub mod agent;
pub mod config;
pub mod core;
pub mod error;
#[cfg(all(feature = "gui", any(target_os = "macos", target_os = "windows")))]
pub mod gui;
pub mod profile;
#[cfg(feature = "gui")]
mod secure_channel;
pub mod transport;

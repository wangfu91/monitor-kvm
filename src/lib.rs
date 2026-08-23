// SPDX-License-Identifier: GPL-3.0-only

#[cfg(feature = "gui")]
pub mod agent;
pub mod cli;
pub mod config;
pub mod core;
pub mod error;
#[cfg(all(feature = "gui", any(target_os = "macos", target_os = "windows")))]
pub mod gui;
pub mod output;
pub mod profile;
pub mod transport;

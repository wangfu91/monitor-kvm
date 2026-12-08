// SPDX-License-Identifier: GPL-3.0-only

use serde::Serialize;

use crate::{
    config::DeviceSelector,
    core::KvmDevice,
    error::{AppError, Result},
    profile::MonitorProfile,
};

#[cfg(any(
    test,
    all(target_os = "macos", feature = "macos-hid"),
    all(target_os = "windows", feature = "edge")
))]
pub mod lg_hid_protocol;

#[cfg(any(
    all(target_os = "macos", feature = "macos-hid"),
    all(target_os = "windows", feature = "edge")
))]
pub(crate) mod lg_usb;
#[cfg(all(target_os = "linux", feature = "linux-ddc"))]
mod linux;
#[cfg(all(target_os = "windows", feature = "windows-ddc"))]
mod windows;

#[derive(Debug, Clone, Serialize)]
pub struct DeviceDescriptor {
    pub backend: String,
    pub backend_id: String,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub profile_match: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticNote {
    pub check: String,
    pub ok: bool,
    pub message: String,
}

pub trait PlatformTransport {
    fn name(&self) -> &'static str;
    fn list_devices(&self, profile: &MonitorProfile) -> Result<Vec<DeviceDescriptor>>;
    fn open(
        &self,
        profile: &MonitorProfile,
        selector: &DeviceSelector,
    ) -> Result<(DeviceDescriptor, Box<dyn KvmDevice>)>;
    fn diagnostic_notes(&self, profile: &MonitorProfile) -> Vec<DiagnosticNote>;
}

pub fn platform_transport() -> Result<Box<dyn PlatformTransport>> {
    #[cfg(all(target_os = "linux", feature = "linux-ddc"))]
    {
        return Ok(Box::new(linux::LinuxTransport));
    }
    #[cfg(all(target_os = "macos", feature = "macos-hid"))]
    {
        return Ok(Box::new(lg_usb::LgUsbTransport));
    }
    #[cfg(all(target_os = "windows", feature = "windows-ddc"))]
    {
        return Ok(Box::new(windows::WindowsTransport));
    }
    #[allow(unreachable_code)]
    Err(AppError::Transport(
        "this build has no transport for the current operating system".into(),
    ))
}

pub fn selector_matches(device: &DeviceDescriptor, selector: &DeviceSelector) -> bool {
    selector
        .serial
        .as_deref()
        .is_none_or(|serial| device.serial.as_deref() == Some(serial))
        && selector
            .backend_id
            .as_deref()
            .is_none_or(|id| device.backend_id == id)
}

pub fn select_one<T>(mut matches: Vec<T>, description: &str) -> Result<T> {
    match matches.len() {
        0 => Err(AppError::DeviceNotFound(description.into())),
        1 => Ok(matches.remove(0)),
        count => Err(AppError::DeviceAmbiguous(format!(
            "{count} devices match {description}; configure device.serial or device.backend_id"
        ))),
    }
}

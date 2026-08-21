// SPDX-License-Identifier: GPL-3.0-only

use std::{fs, fs::OpenOptions, io::ErrorKind};

use ddc_hi::{Ddc, Display};

use crate::{
    config::DeviceSelector,
    core::{KvmDevice, VcpReading, WriteReceipt},
    error::{AppError, Result},
    profile::MonitorProfile,
};

use super::{DeviceDescriptor, DiagnosticNote, PlatformTransport, select_one, selector_matches};

pub struct LinuxTransport;

struct LinuxDevice {
    display: Display,
}

fn descriptor(display: &Display, profile: &MonitorProfile) -> DeviceDescriptor {
    let info = &display.info;
    let profile_match = profile.matches_linux(
        info.manufacturer_id.as_deref(),
        info.model_id,
        info.model_name.as_deref(),
    );
    DeviceDescriptor {
        backend: info.backend.to_string(),
        backend_id: info.id.clone(),
        manufacturer: info.manufacturer_id.clone(),
        model: info.model_name.clone(),
        serial: info
            .serial_number
            .clone()
            .or_else(|| info.serial.map(|serial| serial.to_string())),
        profile_match,
    }
}

fn map_ddc_error(context: &str, error: impl std::fmt::Display) -> AppError {
    let message = format!("{context}: {error}");
    let lowercase = message.to_ascii_lowercase();
    if lowercase.contains("permission denied") || lowercase.contains("operation not permitted") {
        AppError::PermissionDenied(format!(
            "{message}; grant read/write access to /dev/i2c-* (normally through the i2c group or a udev rule)"
        ))
    } else {
        AppError::Transport(message)
    }
}

impl KvmDevice for LinuxDevice {
    fn read_vcp(&mut self, code: u8) -> Result<VcpReading> {
        let value = self
            .display
            .handle
            .get_vcp_feature(code)
            .map_err(|error| map_ddc_error(&format!("read VCP 0x{code:02x}"), error))?;
        Ok(VcpReading {
            code,
            maximum: value.maximum(),
            current: value.value(),
        })
    }

    fn write_vcp_once(&mut self, code: u8, value: u16) -> Result<WriteReceipt> {
        self.display
            .handle
            .set_vcp_feature(code, value)
            .map_err(|error| map_ddc_error(&format!("set VCP 0x{code:02x}={value}"), error))?;
        Ok(WriteReceipt {
            disconnect_expected: false,
        })
    }
}

impl PlatformTransport for LinuxTransport {
    fn name(&self) -> &'static str {
        "linux-ddc-i2c"
    }

    fn list_devices(&self, profile: &MonitorProfile) -> Result<Vec<DeviceDescriptor>> {
        Ok(Display::enumerate()
            .iter()
            .map(|display| descriptor(display, profile))
            .collect())
    }

    fn open(
        &self,
        profile: &MonitorProfile,
        selector: &DeviceSelector,
    ) -> Result<(DeviceDescriptor, Box<dyn KvmDevice>)> {
        let matches = Display::enumerate()
            .into_iter()
            .filter_map(|display| {
                let info = descriptor(&display, profile);
                (info.profile_match && selector_matches(&info, selector)).then_some((info, display))
            })
            .collect();
        let (info, display) = select_one(matches, &format!("profile {}", profile.id))?;
        Ok((info, Box::new(LinuxDevice { display })))
    }

    fn diagnostic_notes(&self, _profile: &MonitorProfile) -> Vec<DiagnosticNote> {
        let entries = match fs::read_dir("/dev") {
            Ok(entries) => entries,
            Err(error) => {
                return vec![DiagnosticNote {
                    check: "i2c-device-nodes".into(),
                    ok: false,
                    message: format!("could not inspect /dev: {error}"),
                }];
            }
        };
        let mut count = 0;
        let mut accessible = 0;
        let mut denied = 0;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().starts_with("i2c-") {
                continue;
            }
            count += 1;
            match OpenOptions::new().read(true).write(true).open(entry.path()) {
                Ok(_) => accessible += 1,
                Err(error) if error.kind() == ErrorKind::PermissionDenied => denied += 1,
                Err(_) => {}
            }
        }
        vec![DiagnosticNote {
            check: "i2c-device-nodes".into(),
            ok: count > 0 && accessible > 0,
            message: format!(
                "found {count} /dev/i2c-* nodes; {accessible} readable/writable; {denied} permission-denied"
            ),
        }]
    }
}

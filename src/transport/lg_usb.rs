// SPDX-License-Identifier: GPL-3.0-only

use std::{thread, time::Duration};

use hidapi::{DeviceInfo, HidApi, HidDevice};

use crate::{
    config::DeviceSelector,
    core::{KvmDevice, VcpReading, WriteReceipt},
    error::{AppError, Result},
    profile::MonitorProfile,
};

use super::{
    DeviceDescriptor, DiagnosticNote, PlatformTransport,
    lg_hid_protocol::{REPORT_LEN, get_vcp_frames, parse_get_vcp, set_vcp_frames},
    select_one, selector_matches,
};

pub(crate) struct LgUsbTransport;

#[cfg(target_os = "macos")]
const BACKEND: &str = "macos-lg-hid";
#[cfg(target_os = "windows")]
const BACKEND: &str = "windows-lg-hid";

struct LgUsbDevice {
    device: HidDevice,
}

fn map_hid_error(context: &str, error: impl std::fmt::Display) -> AppError {
    let message = format!("{context}: {error}");
    let lowercase = message.to_ascii_lowercase();
    if lowercase.contains("not permitted") || lowercase.contains("permission") {
        AppError::PermissionDenied(format!(
            "{message}; run the binary outside a restricted application sandbox"
        ))
    } else {
        AppError::Transport(message)
    }
}

fn descriptor(device: &DeviceInfo, profile: &MonitorProfile) -> DeviceDescriptor {
    DeviceDescriptor {
        backend: BACKEND.into(),
        backend_id: device.path().to_string_lossy().into_owned(),
        manufacturer: device.manufacturer_string().map(str::to_owned),
        model: device.product_string().map(str::to_owned),
        serial: device.serial_number().map(str::to_owned),
        profile_match: matches(device, profile),
    }
}

fn matches(device: &DeviceInfo, profile: &MonitorProfile) -> bool {
    profile.matches_lg_hid(
        device.vendor_id(),
        device.product_id(),
        device.usage_page(),
        device.usage(),
        device.product_string(),
    )
}

fn send(device: &HidDevice, report: &[u8]) -> Result<()> {
    let written = device
        .write(report)
        .map_err(|error| map_hid_error("write LG HID report", error))?;
    if written < report.len() || (cfg!(target_os = "macos") && written != report.len()) {
        return Err(AppError::Transport(format!(
            "short LG HID write: wrote {written} of {} bytes",
            report.len()
        )));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn is_expected_set_disconnect(error: &AppError) -> bool {
    let AppError::Transport(message) = error else {
        return false;
    };

    // A Set can move the USB upstream (and this HID interface) away from the
    // Mac before the following reply request completes. IOKit reports that
    // expected race as kIOReturnNotResponding. Match the stable numeric code
    // rather than accepting generic transport failures as successful writes.
    message.to_ascii_lowercase().contains("(0xe00002ed)")
}

impl KvmDevice for LgUsbDevice {
    fn read_vcp(&mut self, code: u8) -> Result<VcpReading> {
        let frames = get_vcp_frames(code)?;
        send(&self.device, &frames.submit)?;
        // Give the monitor's USB-to-DDC bridge time to prepare a Get reply.
        thread::sleep(Duration::from_millis(45));
        send(&self.device, &frames.request_reply)?;
        let mut report = [0; REPORT_LEN];
        let mut last_error = None;
        for _ in 0..5 {
            let count = self
                .device
                .read_timeout(&mut report, 350)
                .map_err(|error| map_hid_error("read LG HID response", error))?;
            if count == 0 {
                break;
            }
            match parse_get_vcp(&report[..count], code) {
                Ok(reading) => return Ok(reading),
                // A USB bridge can emit a non-DDC report before the requested reply.
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            AppError::Transport("timed out waiting for the LG Get VCP response".into())
        }))
    }

    fn write_vcp_once(&mut self, code: u8, value: u16) -> Result<WriteReceipt> {
        let frames = set_vcp_frames(code, value)?;
        send(&self.device, &frames.submit)
            .map_err(|error| AppError::indeterminate_set("send LG Set submit report", error))?;
        #[cfg(target_os = "macos")]
        if let Err(error) = send(&self.device, &frames.request_reply)
            && !is_expected_set_disconnect(&error)
        {
            return Err(AppError::indeterminate_set(
                "send LG Set reply request",
                error,
            ));
        }
        Ok(WriteReceipt {
            disconnect_expected: true,
        })
    }
}

impl PlatformTransport for LgUsbTransport {
    fn name(&self) -> &'static str {
        BACKEND
    }

    fn list_devices(&self, profile: &MonitorProfile) -> Result<Vec<DeviceDescriptor>> {
        let api = HidApi::new().map_err(|error| map_hid_error("initialize HIDAPI", error))?;
        let matcher = &profile.matchers.macos;
        Ok(api
            .device_list()
            .filter(|device| {
                device.vendor_id() == matcher.vendor_id && device.product_id() == matcher.product_id
            })
            .map(|device| descriptor(device, profile))
            .collect())
    }

    fn open(
        &self,
        profile: &MonitorProfile,
        selector: &DeviceSelector,
    ) -> Result<(DeviceDescriptor, Box<dyn KvmDevice>)> {
        let api = HidApi::new().map_err(|error| map_hid_error("initialize HIDAPI", error))?;
        let matches: Vec<_> = api
            .device_list()
            .filter_map(|device| {
                let info = descriptor(device, profile);
                (info.profile_match && selector_matches(&info, selector)).then_some((info, device))
            })
            .collect();
        let (info, device_info) = select_one(matches, &format!("profile {}", profile.id))?;
        let open_device = || device_info.open_device(&api);
        // IOHIDDevice creation autoreleases HID elements. The polling thread
        // has no AppKit event loop to drain them between probes.
        #[cfg(target_os = "macos")]
        let opened = objc::rc::autoreleasepool(open_device);
        #[cfg(target_os = "windows")]
        let opened = open_device();
        let device =
            opened.map_err(|error| map_hid_error("open LG monitor control interface", error))?;
        Ok((info, Box::new(LgUsbDevice { device })))
    }

    fn diagnostic_notes(&self, profile: &MonitorProfile) -> Vec<DiagnosticNote> {
        match self.list_devices(profile) {
            Ok(devices) => vec![DiagnosticNote {
                check: "lg-hid-enumeration".into(),
                ok: devices.iter().any(|device| device.profile_match),
                message: format!(
                    "found {} LG 043e:9a39 interface(s), {} matching the control usage",
                    devices.len(),
                    devices.iter().filter(|device| device.profile_match).count()
                ),
            }],
            Err(error) => vec![DiagnosticNote {
                check: "lg-hid-enumeration".into(),
                ok: false,
                message: error.to_string(),
            }],
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    // Run alone with --ignored --nocapture on a Mac connected to the LG.
    // Keep the thread alive across both samples: exiting drains its pool.
    #[test]
    #[ignore = "requires LG USB control interface and macOS heap inspection"]
    fn repeated_opens_release_hid_elements() {
        fn element_count() -> usize {
            let output = std::process::Command::new("/usr/bin/heap")
                .arg(std::process::id().to_string())
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && report.contains("CLASS_NAME"),
                "heap inspection failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            report
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    let count = fields.next()?;
                    matches!(fields.nth(2)?, "HIDLibElement" | "HIDElement")
                        .then(|| count.parse::<usize>().unwrap())
                })
                .sum()
        }

        let profiles = crate::profile::built_in_profiles().unwrap();
        let profile = crate::profile::select(&profiles, None).unwrap();
        let selector = DeviceSelector::default();
        let open_once = || drop(LgUsbTransport.open(profile, &selector).unwrap());
        open_once();
        let before = element_count();
        for _ in 0..300 {
            open_once();
        }
        let after = element_count();
        eprintln!("HID elements before and after 300 opens: {before} -> {after}");
        assert!(after <= before, "HID elements accumulated across opens");
    }

    #[test]
    fn recognizes_iokit_not_responding_as_expected_set_disconnect() {
        let error = AppError::Transport(
            "write LG HID report: hidapi error: IOHIDDeviceSetReport failed: \
             (0xE00002ED) (iokit/common) device not responding"
                .into(),
        );

        assert!(is_expected_set_disconnect(&error));
    }

    #[test]
    fn does_not_accept_other_set_reply_failures_as_disconnects() {
        assert!(!is_expected_set_disconnect(&AppError::Transport(
            "write LG HID report: hidapi error: arbitrary failure".into(),
        )));
        assert!(!is_expected_set_disconnect(&AppError::PermissionDenied(
            "write LG HID report: not permitted".into(),
        )));
    }
}

// SPDX-License-Identifier: GPL-3.0-only

use std::{io, mem::size_of, ptr};

use windows_sys::{
    Win32::{
        Devices::Display::{
            DestroyPhysicalMonitor, GetNumberOfPhysicalMonitorsFromHMONITOR,
            GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
            SetVCPFeature,
        },
        Foundation::{HANDLE, LPARAM, RECT},
        Graphics::Gdi::{
            DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_MIRRORING_DRIVER, DISPLAY_DEVICEW,
            EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
            MONITORINFOEXW,
        },
    },
    core::BOOL,
};

use crate::{
    config::DeviceSelector,
    core::{KvmDevice, VcpReading, WriteReceipt},
    error::{AppError, Result},
    profile::MonitorProfile,
};

use super::{DeviceDescriptor, DiagnosticNote, PlatformTransport, select_one, selector_matches};

const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

pub struct WindowsTransport;

struct WindowsDevice {
    monitor: OwnedPhysicalMonitor,
}

struct Candidate {
    descriptor: DeviceDescriptor,
    monitor: OwnedPhysicalMonitor,
}

struct DisplayIdentity {
    backend_id: String,
    hardware_id: Option<String>,
    model: Option<String>,
}

struct OwnedPhysicalMonitor {
    handle: HANDLE,
}

impl Drop for OwnedPhysicalMonitor {
    fn drop(&mut self) {
        // SAFETY: The handle came from GetPhysicalMonitorsFromHMONITOR and is
        // owned by this value. It is destroyed exactly once here.
        unsafe {
            DestroyPhysicalMonitor(self.handle);
        }
    }
}

fn wide_string(buffer: &[u16]) -> String {
    let len = buffer
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..len])
}

fn hardware_id(device_path: &str) -> Option<&str> {
    let id = device_path.split('#').nth(1)?;
    (id.len() == 7
        && id.is_ascii()
        && id[..3].bytes().all(|byte| byte.is_ascii_alphabetic())
        && id[3..].bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then_some(id)
}

fn last_api_error(context: &str) -> AppError {
    map_api_error(context, io::Error::last_os_error())
}

fn map_api_error(context: &str, error: io::Error) -> AppError {
    let message = format!("{context}: {error}");
    if error.kind() == io::ErrorKind::PermissionDenied {
        AppError::PermissionDenied(message)
    } else {
        AppError::Transport(message)
    }
}

fn indeterminate_set_error(error: AppError) -> AppError {
    let message = format!("{error}; Set outcome is indeterminate and will not be retried");
    match error {
        AppError::PermissionDenied(_) => AppError::PermissionDenied(message),
        _ => AppError::Transport(message),
    }
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _device_context: HDC,
    _rectangle: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: EnumDisplayMonitors invokes the callback synchronously while the
    // Vec passed by enumerate_logical_monitors remains alive and exclusively
    // borrowed by the enumeration call.
    let monitors = unsafe { &mut *(data as *mut Vec<HMONITOR>) };
    monitors.push(monitor);
    1
}

fn enumerate_logical_monitors() -> Result<Vec<HMONITOR>> {
    let mut monitors = Vec::new();
    // SAFETY: Both optional clipping handles are null, the callback has the
    // required ABI, and data points to monitors for the duration of the call.
    let succeeded = unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect_monitor),
            (&mut monitors as *mut Vec<HMONITOR>) as LPARAM,
        )
    };
    if succeeded == 0 {
        return Err(last_api_error("enumerate Windows display monitors"));
    }
    Ok(monitors)
}

fn display_identities(monitor: HMONITOR) -> Result<(String, Vec<DisplayIdentity>)> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: info starts with MONITORINFO as required by GetMonitorInfoW and
    // remains writable for the duration of the call.
    let succeeded = unsafe {
        GetMonitorInfoW(
            monitor,
            (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>(),
        )
    };
    if succeeded == 0 {
        return Err(last_api_error("read Windows display monitor information"));
    }

    let display_name = wide_string(&info.szDevice);
    let mut identities = Vec::new();
    let mut index = 0;
    loop {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..DISPLAY_DEVICEW::default()
        };
        // SAFETY: szDevice is a NUL-terminated buffer initialized by
        // GetMonitorInfoW, and device is a correctly sized writable structure.
        let succeeded = unsafe {
            EnumDisplayDevicesW(
                info.szDevice.as_ptr(),
                index,
                &mut device,
                EDD_GET_DEVICE_INTERFACE_NAME,
            )
        };
        if succeeded == 0 {
            break;
        }
        index += 1;

        if device.StateFlags & DISPLAY_DEVICE_ACTIVE == 0
            || device.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER != 0
        {
            continue;
        }

        let backend_id = wide_string(&device.DeviceID);
        let model = wide_string(&device.DeviceString);
        identities.push(DisplayIdentity {
            hardware_id: hardware_id(&backend_id).map(str::to_ascii_uppercase),
            backend_id,
            model: (!model.is_empty()).then_some(model),
        });
    }
    Ok((display_name, identities))
}

fn physical_monitors(monitor: HMONITOR) -> Result<Vec<(OwnedPhysicalMonitor, Option<String>)>> {
    let mut count = 0;
    // SAFETY: count is a valid writable u32 and monitor came from
    // EnumDisplayMonitors.
    let succeeded = unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count) };
    if succeeded == 0 {
        return Err(last_api_error(
            "count physical monitors for a Windows display",
        ));
    }
    if count == 0 {
        return Ok(Vec::new());
    }

    let mut raw = vec![PHYSICAL_MONITOR::default(); count as usize];
    // SAFETY: raw has exactly count initialized slots and monitor came from
    // EnumDisplayMonitors.
    let succeeded = unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, count, raw.as_mut_ptr()) };
    if succeeded == 0 {
        return Err(last_api_error(
            "open physical monitors for a Windows display",
        ));
    }

    Ok(raw
        .into_iter()
        .map(|physical| {
            let description_buffer = physical.szPhysicalMonitorDescription;
            let description = wide_string(&description_buffer);
            (
                OwnedPhysicalMonitor {
                    handle: physical.hPhysicalMonitor,
                },
                (!description.is_empty()).then_some(description),
            )
        })
        .collect())
}

fn enumerate_candidates(profile: &MonitorProfile) -> Result<Vec<Candidate>> {
    let mut candidates = Vec::new();
    for logical in enumerate_logical_monitors()? {
        let (display_name, identities) = display_identities(logical)?;
        let physical = physical_monitors(logical)?;
        let unambiguous = identities.len() == 1 && physical.len() == 1;

        for (index, (monitor, physical_description)) in physical.into_iter().enumerate() {
            let identity = unambiguous.then(|| &identities[0]);
            let hardware_id = identity.and_then(|identity| identity.hardware_id.as_deref());
            let backend_id = identity.map_or_else(
                || format!("{display_name}#physical-{index}"),
                |identity| identity.backend_id.clone(),
            );
            let model = physical_description
                .or_else(|| identity.and_then(|identity| identity.model.clone()));
            let manufacturer = hardware_id.map(|hardware_id| hardware_id[..3].to_owned());

            candidates.push(Candidate {
                descriptor: DeviceDescriptor {
                    backend: "windows-ddc-ci".into(),
                    backend_id,
                    manufacturer,
                    model,
                    serial: None,
                    profile_match: profile.matches_windows(hardware_id),
                },
                monitor,
            });
        }
    }
    Ok(candidates)
}

impl KvmDevice for WindowsDevice {
    fn read_vcp(&mut self, code: u8) -> Result<VcpReading> {
        let mut current = 0;
        let mut maximum = 0;
        // SAFETY: monitor is a live physical-monitor handle and both output
        // pointers are valid for the duration of the call. The VCP type is not
        // needed for the already audited vendor-specific code.
        let succeeded = unsafe {
            GetVCPFeatureAndVCPFeatureReply(
                self.monitor.handle,
                code,
                ptr::null_mut(),
                &mut current,
                &mut maximum,
            )
        };
        if succeeded == 0 {
            let error = io::Error::last_os_error();
            return Err(map_api_error(&format!("read VCP 0x{code:02x}"), error));
        }
        Ok(VcpReading {
            code,
            maximum: maximum.try_into().map_err(|_| {
                AppError::Protocol(format!("VCP 0x{code:02x} maximum exceeds 16 bits"))
            })?,
            current: current.try_into().map_err(|_| {
                AppError::Protocol(format!("VCP 0x{code:02x} value exceeds 16 bits"))
            })?,
        })
    }

    fn write_vcp_once(&mut self, code: u8, value: u16) -> Result<WriteReceipt> {
        // SAFETY: monitor is a live physical-monitor handle. The caller limits
        // code and value to the audited profile before reaching this method.
        let succeeded = unsafe { SetVCPFeature(self.monitor.handle, code, value.into()) };
        if succeeded == 0 {
            let os_error = io::Error::last_os_error();
            let error = map_api_error(&format!("set VCP 0x{code:02x}={value}"), os_error);
            return Err(indeterminate_set_error(error));
        }
        Ok(WriteReceipt {
            disconnect_expected: false,
        })
    }
}

impl PlatformTransport for WindowsTransport {
    fn name(&self) -> &'static str {
        "windows-ddc-ci"
    }

    fn list_devices(&self, profile: &MonitorProfile) -> Result<Vec<DeviceDescriptor>> {
        Ok(enumerate_candidates(profile)?
            .into_iter()
            .map(|candidate| candidate.descriptor)
            .collect())
    }

    fn open(
        &self,
        profile: &MonitorProfile,
        selector: &DeviceSelector,
    ) -> Result<(DeviceDescriptor, Box<dyn KvmDevice>)> {
        let matches = enumerate_candidates(profile)?
            .into_iter()
            .filter(|candidate| {
                candidate.descriptor.profile_match
                    && selector_matches(&candidate.descriptor, selector)
            })
            .collect();
        let candidate = select_one(matches, &format!("profile {}", profile.id))?;
        Ok((
            candidate.descriptor,
            Box::new(WindowsDevice {
                monitor: candidate.monitor,
            }),
        ))
    }

    fn diagnostic_notes(&self, profile: &MonitorProfile) -> Vec<DiagnosticNote> {
        match enumerate_candidates(profile) {
            Ok(candidates) => {
                let matching = candidates
                    .iter()
                    .filter(|candidate| candidate.descriptor.profile_match)
                    .count();
                vec![DiagnosticNote {
                    check: "windows-physical-monitor-enumeration".into(),
                    ok: !candidates.is_empty(),
                    message: format!(
                        "found {} physical monitor(s), {matching} matching the DualUp EDID hardware ID",
                        candidates.len()
                    ),
                }]
            }
            Err(error) => vec![DiagnosticNote {
                check: "windows-physical-monitor-enumeration".into(),
                ok: false,
                message: error.to_string(),
            }],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_edid_hardware_id_from_monitor_interface_path() {
        assert_eq!(
            hardware_id(r"\\?\DISPLAY#GSM5BF5#5&1234&0&UID1#{guid}"),
            Some("GSM5BF5")
        );
    }

    #[test]
    fn rejects_malformed_monitor_interface_path() {
        assert_eq!(hardware_id(r"\\?\DISPLAY#TOO-SHORT#instance"), None);
        assert_eq!(hardware_id(r"\\?\DISPLAY#GSMZZZZ#instance"), None);
    }
}

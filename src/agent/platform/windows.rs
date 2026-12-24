// SPDX-License-Identifier: GPL-3.0-only

use std::{io, mem::size_of, ptr};

use windows_sys::{
    Win32::{
        Foundation::{ERROR_SUCCESS, LPARAM, RECT},
        Graphics::Gdi::{
            DEVMODEW, DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_MIRRORING_DRIVER, DISPLAY_DEVICEW,
            ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplayMonitors,
            EnumDisplaySettingsExW, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
        },
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW},
    },
    core::BOOL,
};

use crate::{
    agent::identity::{DisplayIdentity, LogicalBounds, PixelSize, parse_edid_fields},
    error::{AppError, Result},
};

const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _device_context: HDC,
    _rectangle: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: EnumDisplayMonitors invokes this callback synchronously while
    // the Vec passed by enumerate_monitors remains alive and exclusively
    // borrowed by the call.
    unsafe { &mut *(data as *mut Vec<HMONITOR>) }.push(monitor);
    1
}

fn last_api_error(context: &str) -> AppError {
    AppError::Transport(format!("{context}: {}", io::Error::last_os_error()))
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn wide_string(buffer: &[u16]) -> String {
    let length = buffer
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

fn enumerate_monitors() -> Result<Vec<HMONITOR>> {
    let mut monitors = Vec::new();
    // SAFETY: The clipping handles are null, the callback uses the required
    // ABI, and data points to monitors for the synchronous call.
    let succeeded = unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect_monitor),
            (&mut monitors as *mut Vec<HMONITOR>) as LPARAM,
        )
    };
    if succeeded == 0 {
        return Err(last_api_error("enumerate Windows displays"));
    }
    Ok(monitors)
}

fn monitor_info(monitor: HMONITOR) -> Result<MONITORINFOEXW> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: info starts with MONITORINFO and is writable for the call.
    let succeeded = unsafe {
        GetMonitorInfoW(
            monitor,
            (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>(),
        )
    };
    if succeeded == 0 {
        return Err(last_api_error("read Windows display information"));
    }
    Ok(info)
}

fn active_display_paths(info: &MONITORINFOEXW) -> Result<Vec<(String, Option<String>)>> {
    let mut paths = Vec::new();
    let mut index = 0;
    loop {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..DISPLAY_DEVICEW::default()
        };
        // SAFETY: szDevice is NUL terminated by GetMonitorInfoW and device is
        // correctly sized and writable.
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
        let path = wide_string(&device.DeviceID);
        let name = wide_string(&device.DeviceString);
        paths.push((path, (!name.is_empty()).then_some(name)));
    }
    Ok(paths)
}

pub(crate) fn display_key(info: &MONITORINFOEXW) -> Option<String> {
    use sha2::{Digest, Sha256};
    let paths = active_display_paths(info).ok()?;
    let [(path, _)] = paths.as_slice() else {
        return None;
    };
    let fields = parse_edid_fields(&read_edid(path).ok()?).ok()?;
    if fields.numeric_serial.is_none() && fields.text_serial.is_none() {
        return None;
    }
    Some(hex::encode(Sha256::digest(format!(
        "{}:{}:{:?}:{:?}",
        fields.manufacturer, fields.product_code, fields.numeric_serial, fields.text_serial
    ))))
}

fn registry_path_from_interface_path(interface_path: &str) -> Option<String> {
    let path = interface_path.strip_prefix(r"\\?\")?;
    let mut parts = path.split('#');
    if !parts.next()?.eq_ignore_ascii_case("DISPLAY") {
        return None;
    }
    let hardware = parts.next()?;
    let instance = parts.next()?;
    if hardware.is_empty() || instance.is_empty() {
        return None;
    }
    Some(format!(
        r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{hardware}\{instance}\Device Parameters"
    ))
}

fn read_edid(interface_path: &str) -> Result<Vec<u8>> {
    let registry_path = registry_path_from_interface_path(interface_path).ok_or_else(|| {
        AppError::Protocol(format!(
            "could not map Windows monitor interface path {interface_path:?} to its EDID"
        ))
    })?;
    let subkey = wide(&registry_path);
    let value = wide("EDID");
    let mut size = 0;
    // SAFETY: Both strings are NUL terminated. The first call asks only for
    // the byte count and supplies no output buffer.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_BINARY,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(AppError::Transport(format!(
            "read EDID size for {interface_path:?}: Windows error {status}"
        )));
    }
    let mut edid = vec![0u8; size as usize];
    // SAFETY: edid has size writable bytes and both strings remain NUL
    // terminated for the duration of the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_BINARY,
            ptr::null_mut(),
            edid.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(AppError::Transport(format!(
            "read EDID for {interface_path:?}: Windows error {status}"
        )));
    }
    edid.truncate(size as usize);
    Ok(edid)
}

fn parse_edid(
    display_id: String,
    fallback_model: Option<String>,
    edid: &[u8],
    logical_bounds: LogicalBounds,
    native_size: PixelSize,
) -> Result<DisplayIdentity> {
    let fields = parse_edid_fields(edid).map_err(|error| {
        AppError::Protocol(format!(
            "display {display_id:?} returned invalid EDID: {error}"
        ))
    })?;

    Ok(DisplayIdentity {
        display_id,
        manufacturer: fields.manufacturer,
        product_code: fields.product_code,
        model_name: fields.model_name.or(fallback_model),
        text_serial: fields.text_serial,
        numeric_serial: fields.numeric_serial,
        logical_bounds,
        native_size,
        online: true,
        active: true,
        built_in: false,
    })
}

fn current_mode(info: &MONITORINFOEXW) -> PixelSize {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..DEVMODEW::default()
    };
    // SAFETY: szDevice is NUL terminated, mode is correctly sized, and the
    // flags value is zero as required for a current-settings query.
    let succeeded = unsafe {
        EnumDisplaySettingsExW(info.szDevice.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode, 0)
    };
    if succeeded == 0 {
        let rect = info.monitorInfo.rcMonitor;
        return PixelSize {
            width: (rect.right - rect.left).max(0) as u32,
            height: (rect.bottom - rect.top).max(0) as u32,
        };
    }
    PixelSize {
        width: mode.dmPelsWidth,
        height: mode.dmPelsHeight,
    }
}

pub fn probe_displays() -> Result<Vec<DisplayIdentity>> {
    let mut displays = Vec::new();
    for monitor in enumerate_monitors()? {
        let info = monitor_info(monitor)?;
        let rect = info.monitorInfo.rcMonitor;
        let bounds = LogicalBounds {
            x: rect.left.into(),
            y: rect.top.into(),
            width: (rect.right - rect.left).into(),
            height: (rect.bottom - rect.top).into(),
        };
        let native_size = current_mode(&info);
        for (display_id, fallback_model) in active_display_paths(&info)? {
            match read_edid(&display_id).and_then(|edid| {
                parse_edid(
                    display_id.clone(),
                    fallback_model.clone(),
                    &edid,
                    bounds,
                    native_size,
                )
            }) {
                Ok(display) => displays.push(display),
                Err(error) => {
                    // Active virtual displays and some drivers expose no EDID.
                    // Keep probing other physical displays; if every candidate
                    // fails the caller receives an empty list and reports no
                    // supported DualUp rather than trusting partial identity.
                    let _ = error;
                }
            }
        }
    }
    Ok(displays)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_edid() -> Vec<u8> {
        let mut edid = vec![0u8; 128];
        edid[..16].copy_from_slice(&[
            0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00, 0x1e, 0x6d, 0xf5, 0x5b, 0x82, 0x18,
            0x09, 0x00,
        ]);
        edid[54] = 1;
        edid[56] = 0x00;
        edid[58] = 0xa0;
        edid[59] = 0xa0;
        edid[61] = 0x50;
        edid[90..108].copy_from_slice(b"\0\0\0\xfc\0LG SDQHD\n    ");
        edid[108..126].copy_from_slice(b"\0\0\0\xff\0SERIAL123456\n");
        let checksum = edid[..127]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte))
            .wrapping_neg();
        edid[127] = checksum;
        edid
    }

    #[test]
    fn maps_monitor_interface_to_registry_edid_path() {
        assert_eq!(
            registry_path_from_interface_path(r"\\?\DISPLAY#GSM5BF5#5&377eb0&0&UID45313#{guid}")
                .as_deref(),
            Some(
                r"SYSTEM\CurrentControlSet\Enum\DISPLAY\GSM5BF5\5&377eb0&0&UID45313\Device Parameters"
            )
        );
    }

    #[test]
    fn parses_text_serial_and_identity_from_raw_edid() {
        let identity = parse_edid(
            "test".into(),
            None,
            &test_edid(),
            LogicalBounds {
                x: 0.0,
                y: 0.0,
                width: 2560.0,
                height: 1440.0,
            },
            PixelSize {
                width: 2560,
                height: 1440,
            },
        )
        .unwrap();

        assert_eq!(identity.manufacturer, "GSM");
        assert_eq!(identity.product_code, 0x5bf5);
        assert_eq!(identity.text_serial.as_deref(), Some("SERIAL123456"));
        assert_eq!(identity.model_name.as_deref(), Some("LG SDQHD"));
        assert_eq!(identity.numeric_serial, Some(596098));
    }
}

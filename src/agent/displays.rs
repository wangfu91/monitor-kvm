// SPDX-License-Identifier: GPL-3.0-only

use super::identity::LogicalBounds;
use crate::error::{AppError, Result};

pub(crate) struct Display {
    pub(crate) id: String,
    pub(crate) key: Option<String>,
    pub(crate) bounds: LogicalBounds,
}

#[cfg(target_os = "macos")]
pub(crate) fn displays() -> Result<Vec<Display>> {
    use core_graphics::display::CGDisplay;

    let displays = CGDisplay::active_displays()
        .map_err(|error| AppError::Transport(format!("enumerate Mac desktop displays: {error}")))?;
    Ok(displays
        .into_iter()
        .map(|id| {
            let bounds = CGDisplay::new(id).bounds();
            Display {
                id: id.to_string(),
                key: {
                    use sha2::{Digest, Sha256};
                    let d = CGDisplay::new(id);
                    (d.serial_number() != 0).then(|| {
                        hex::encode(Sha256::digest(format!(
                            "{}:{}:{}",
                            d.vendor_number(),
                            d.model_number(),
                            d.serial_number()
                        )))
                    })
                },
                bounds: LogicalBounds {
                    x: bounds.origin.x,
                    y: bounds.origin.y,
                    width: bounds.size.width,
                    height: bounds.size.height,
                },
            }
        })
        .collect())
}

#[cfg(target_os = "windows")]
pub(crate) fn displays() -> Result<Vec<Display>> {
    use std::{mem::size_of, ptr};
    use windows_sys::{
        Win32::{
            Foundation::{LPARAM, RECT},
            Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
        },
        core::BOOL,
    };

    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } == 0 {
            return 0;
        }
        let displays = unsafe { &mut *(data as *mut Vec<Display>) };
        let end = info
            .szDevice
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(info.szDevice.len());
        let name = String::from_utf16_lossy(&info.szDevice[..end]);
        let rect = info.monitorInfo.rcMonitor;
        displays.push(Display {
            key: super::platform::windows::display_key(&info),
            id: name.trim_start_matches(r"\\.\").into(),
            bounds: LogicalBounds {
                x: rect.left.into(),
                y: rect.top.into(),
                width: (rect.right - rect.left).into(),
                height: (rect.bottom - rect.top).into(),
            },
        });
        1
    }

    let mut displays = Vec::new();
    if unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect),
            &mut displays as *mut _ as LPARAM,
        )
    } == 0
    {
        return Err(AppError::Transport(format!(
            "enumerate Windows desktop displays: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(displays)
}

// A disconnected or locked desktop can still enumerate a display. Check
// cursor access without moving it, including at startup and after missed WTS events.
pub(crate) fn session_state() -> (bool, bool) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::{
            Foundation::POINT,
            UI::WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_REMOTESESSION},
        };
        let mut point = POINT::default();
        unsafe {
            (
                GetSystemMetrics(SM_REMOTESESSION) != 0,
                GetCursorPos(&mut point) == 0 || disconnected(),
            )
        }
    }
    #[cfg(target_os = "macos")]
    {
        (false, false)
    }
}

#[cfg(target_os = "windows")]
fn disconnected() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTS_CONNECTSTATE_CLASS, WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSConnectState,
        WTSDisconnected, WTSFreeMemory, WTSQuerySessionInformationW,
    };
    let mut buffer = std::ptr::null_mut();
    let mut size = 0;
    // The WTSConnectState buffer holds a WTS_CONNECTSTATE_CLASS. Free it
    // only on success, including when the service returns a short buffer.
    unsafe {
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSConnectState,
            &mut buffer,
            &mut size,
        ) == 0
            || buffer.is_null()
        {
            return false;
        }
        let lost = size as usize >= std::mem::size_of::<WTS_CONNECTSTATE_CLASS>()
            && buffer.cast::<WTS_CONNECTSTATE_CLASS>().read_unaligned() == WTSDisconnected;
        WTSFreeMemory(buffer.cast());
        lost
    }
}

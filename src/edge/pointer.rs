// SPDX-License-Identifier: GPL-3.0-only

use std::time::{Duration, Instant};

use crate::{
    agent::{
        identity::LogicalBounds,
        platform_input::{InputEvent, InputService, PointerMotion, control_pressed, warp_cursor},
    },
    error::{AppError, Result},
};

const INPUT_MAX_AGE: Duration = Duration::from_millis(300);
const COOLDOWN: Duration = Duration::from_millis(450);
const LAYOUT_CHECK_INTERVAL: Duration = Duration::from_millis(250);
const EDGE_GAP: f64 = 2.0;
const LANDING_INSET: f64 = 14.0;

#[derive(Debug, Clone, Copy)]
pub(super) enum Side {
    #[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
    Left,
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    Right,
}

#[derive(Clone)]
pub(super) struct Display {
    pub(super) id: String,
    pub(super) bounds: LogicalBounds,
}

pub(super) struct Pointer {
    input: InputService,
    selected_ids: Vec<String>,
    bounds: Option<LogicalBounds>,
    last_layout_check: Instant,
    push: EdgeGesture,
}

impl Pointer {
    pub(super) fn open(side: Side, display_ids: &[String]) -> Result<Self> {
        let displays = displays()?;
        let selected = if display_ids.is_empty() {
            outermost_display(&displays, side)
                .cloned()
                .into_iter()
                .collect()
        } else {
            display_ids
                .iter()
                .map(|id| {
                    displays
                        .iter()
                        .find(|display| &display.id == id)
                        .cloned()
                        .ok_or_else(|| {
                            AppError::ConfigInvalid(format!(
                                "desktop display {id} is unavailable; run edge displays"
                            ))
                        })
                })
                .collect::<Result<Vec<_>>>()?
        };
        let bounds = stacked_bounds(&selected)?;
        let input = InputService::start_pointer_only()?;
        let selected_ids: Vec<_> = selected.into_iter().map(|display| display.id).collect();
        println!(
            "Ctrl + movement toward the {side:?} edge of display(s) {}",
            selected_ids.join(", ")
        );
        Ok(Self {
            input,
            selected_ids: display_ids.to_vec(),
            bounds: Some(bounds),
            last_layout_check: Instant::now(),
            push: EdgeGesture::new(side),
        })
    }

    pub(super) fn gesture(&mut self, usb_ready_since: Option<Instant>) -> Result<Option<f64>> {
        if !self.input.is_running() {
            return Err(AppError::Transport(
                "desktop pointer observer stopped".into(),
            ));
        }
        if self.last_layout_check.elapsed() >= LAYOUT_CHECK_INTERVAL {
            self.refresh_layout();
        }
        let (Some(bounds), Some(usb_ready_since)) = (self.bounds, usb_ready_since) else {
            self.discard_motion();
            self.push.disarm();
            return Ok(None);
        };
        let mut crossing = None;
        while let Ok(event) = self.input.try_recv() {
            if let InputEvent::PointerMotion(motion) = event
                && motion.observed_at >= usb_ready_since
                && motion.observed_at.elapsed() <= INPUT_MAX_AGE
                && crossing.is_none()
            {
                crossing = self.push.observe(bounds, motion);
            }
        }
        if crossing.is_some() && self.refresh_layout() {
            return Ok(None);
        }
        if crossing.is_none() && !self.push.armed && !control_pressed() {
            // Ctrl can be released while the mouse stays still. Sample after the
            // queued motion so an old Ctrl-down event cannot use this release.
            self.push.armed = true;
        }
        Ok(crossing)
    }

    pub(super) fn land(&mut self, height: f64) -> Result<()> {
        if !(0.0..=1.0).contains(&height) {
            return Err(AppError::Protocol(
                "peer supplied an invalid pointer height".into(),
            ));
        }
        self.refresh_layout();
        let bounds = self.bounds.ok_or_else(|| {
            AppError::ConfigInvalid("configured cursor displays are unavailable".into())
        })?;
        let inset = LANDING_INSET.min(bounds.width / 2.0);
        let vertical_inset = LANDING_INSET.min(bounds.height / 2.0);
        let x = match self.push.side {
            Side::Left => bounds.x + inset,
            Side::Right => bounds.x + bounds.width - inset,
        };
        let y = (bounds.y + height * bounds.height).clamp(
            bounds.y + vertical_inset,
            bounds.y + bounds.height - vertical_inset,
        );
        self.reset();
        warp_cursor(x.round() as i32, y.round() as i32)
    }

    fn discard_motion(&self) {
        while self.input.try_recv().is_ok() {}
    }

    fn reset(&mut self) {
        self.discard_motion();
        self.push.cooldown(Instant::now());
    }

    fn refresh_layout(&mut self) -> bool {
        // The interactive desktop can temporarily lose its displays during an
        // RDP disconnect. Pause until the desktop geometry is available again.
        let bounds = displays()
            .ok()
            .and_then(|active| selected_bounds(self.push.side, &self.selected_ids, &active));
        self.last_layout_check = Instant::now();
        if bounds == self.bounds {
            return false;
        }
        self.bounds = bounds;
        self.reset();
        if let Some(bounds) = bounds {
            println!(
                "Cursor layout updated: {}x{} at ({}, {})",
                bounds.width, bounds.height, bounds.x, bounds.y
            );
        } else {
            println!("Edge switching paused until the cursor displays are available");
        }
        true
    }
}

fn outermost_display(active: &[Display], side: Side) -> Option<&Display> {
    active
        .iter()
        .max_by(|a, b| edge_coordinate(a.bounds, side).total_cmp(&edge_coordinate(b.bounds, side)))
}

fn selected_bounds(side: Side, ids: &[String], active: &[Display]) -> Option<LogicalBounds> {
    if ids.is_empty() {
        return outermost_display(active, side).map(|display| display.bounds);
    }
    let selected: Option<Vec<_>> = ids
        .iter()
        .map(|id| active.iter().find(|display| &display.id == id).cloned())
        .collect();
    stacked_bounds(&selected?).ok()
}

fn stacked_bounds(displays: &[Display]) -> Result<LogicalBounds> {
    let mut bounds: Vec<_> = displays.iter().map(|display| display.bounds).collect();
    bounds.sort_by(|a, b| a.y.total_cmp(&b.y));
    let mut combined = *bounds.first().ok_or_else(|| {
        AppError::ConfigInvalid("no active desktop display; run edge displays".into())
    })?;
    for other in &bounds[1..] {
        if (other.x, other.y, other.width)
            != (combined.x, combined.y + combined.height, combined.width)
        {
            return Err(AppError::ConfigInvalid(
                "multiple cursor displays must stack vertically with matching horizontal bounds"
                    .into(),
            ));
        }
        combined.height += other.height;
    }
    Ok(combined)
}

fn edge_coordinate(bounds: LogicalBounds, side: Side) -> f64 {
    match side {
        Side::Left => -bounds.x,
        Side::Right => bounds.x + bounds.width,
    }
}

struct EdgeGesture {
    side: Side,
    armed: bool,
    cooldown_until: Option<Instant>,
    was_inside: bool,
}

impl EdgeGesture {
    fn new(side: Side) -> Self {
        Self {
            side,
            armed: false,
            cooldown_until: None,
            was_inside: false,
        }
    }

    fn cooldown(&mut self, now: Instant) {
        self.disarm();
        self.cooldown_until = Some(now + COOLDOWN);
    }

    fn disarm(&mut self) {
        self.armed = false;
        self.was_inside = false;
    }

    fn observe(&mut self, bounds: LogicalBounds, motion: PointerMotion) -> Option<f64> {
        let now = motion.observed_at;
        let x = f64::from(motion.x);
        let vertical = f64::from(motion.y) - bounds.y;
        let (distance, outward) = match self.side {
            Side::Left => (x - bounds.x, motion.delta_x.saturating_neg()),
            Side::Right => (bounds.x + bounds.width - x, motion.delta_x),
        };
        let on_height = (0.0..bounds.height).contains(&vertical);
        let inside = on_height && (0.0..=bounds.width).contains(&distance);
        let was_inside = std::mem::replace(&mut self.was_inside, inside);
        let at_edge = (0.0..=EDGE_GAP).contains(&distance);
        // A connected display beside this edge can receive the pointer instead of clipping it.
        let past_edge = distance < 0.0 && was_inside;
        if !motion.modifier_pressed {
            self.armed = true;
            return None;
        }
        if !self.armed
            || motion.escape_pressed
            || self.cooldown_until.is_some_and(|until| now < until)
            || !on_height
            || !(at_edge || past_edge)
            || outward <= 0
        {
            return None;
        }
        self.disarm();
        Some(vertical / bounds.height)
    }
}

#[cfg(target_os = "macos")]
pub(super) fn displays() -> Result<Vec<Display>> {
    use core_graphics::display::CGDisplay;

    let displays = CGDisplay::active_displays()
        .map_err(|error| AppError::Transport(format!("enumerate Mac desktop displays: {error}")))?;
    Ok(displays
        .into_iter()
        .map(|id| {
            let bounds = CGDisplay::new(id).bounds();
            Display {
                id: id.to_string(),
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
pub(super) fn set_windows_dpi_awareness() -> Result<()> {
    use windows_sys::Win32::UI::HiDpi::{
        AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        GetThreadDpiAwarenessContext, SetProcessDpiAwarenessContext,
    };

    let context = DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
    if unsafe { SetProcessDpiAwarenessContext(context) } == 0
        && unsafe { AreDpiAwarenessContextsEqual(GetThreadDpiAwarenessContext(), context) } == 0
    {
        return Err(AppError::Transport(format!(
            "set Windows display coordinate scale: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub(super) fn displays() -> Result<Vec<Display>> {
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

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: LogicalBounds = LogicalBounds {
        x: -400.0,
        y: -200.0,
        width: 400.0,
        height: 800.0,
    };

    fn sample(x: i32, delta_x: i32, ctrl: bool, observed_at: Instant) -> PointerMotion {
        PointerMotion {
            x,
            y: 0,
            delta_x,
            delta_y: 0,
            modifier_pressed: ctrl,
            escape_pressed: false,
            observed_at,
        }
    }

    #[test]
    fn selected_lg_regions_follow_desktop_origin_changes() {
        let ids = [String::from("2"), String::from("3")];
        let mut displays = [
            Display {
                id: ids[0].clone(),
                bounds: LogicalBounds {
                    x: -1920.0,
                    y: -105.0,
                    width: 1920.0,
                    height: 1080.0,
                },
            },
            Display {
                id: ids[1].clone(),
                bounds: LogicalBounds {
                    x: -1920.0,
                    y: 975.0,
                    width: 1920.0,
                    height: 1080.0,
                },
            },
        ];
        let before = selected_bounds(Side::Right, &ids, &displays).unwrap();
        assert_eq!(
            (before.x, before.y, before.height),
            (-1920.0, -105.0, 2160.0)
        );

        for display in &mut displays {
            display.bounds.x += 1920.0;
            display.bounds.y += 105.0;
        }
        let after = selected_bounds(Side::Right, &ids, &displays).unwrap();
        assert_eq!((after.x, after.y, after.height), (0.0, 0.0, 2160.0));
        assert!(selected_bounds(Side::Right, &ids, &displays[..1]).is_none());
    }

    #[test]
    fn automatic_edge_follows_a_replaced_display() {
        let remote = Display {
            id: "DISPLAY17".into(),
            bounds: DISPLAY,
        };
        let physical = Display {
            id: "DISPLAY1".into(),
            bounds: LogicalBounds { x: 0.0, ..DISPLAY },
        };
        assert_eq!(
            selected_bounds(Side::Left, &[], std::slice::from_ref(&remote)),
            Some(remote.bounds)
        );
        assert_eq!(selected_bounds(Side::Left, &[], &[]), None);
        assert_eq!(
            selected_bounds(Side::Left, &[], std::slice::from_ref(&physical)),
            Some(physical.bounds)
        );
        assert_eq!(selected_bounds(Side::Left, &[remote.id], &[physical]), None);
    }

    #[test]
    fn right_edge_requires_ctrl_and_preserves_pointer_height() {
        let mut edge = EdgeGesture::new(Side::Right);
        let now = Instant::now();
        assert_eq!(edge.observe(DISPLAY, sample(-1, 40, false, now)), None);
        assert_eq!(edge.observe(DISPLAY, sample(-1, 40, true, now)), Some(0.25));
        assert_eq!(
            edge.observe(DISPLAY, sample(-1, 40, true, now + COOLDOWN)),
            None
        );
        assert_eq!(
            edge.observe(DISPLAY, sample(-1, 40, false, now + COOLDOWN)),
            None
        );
        assert_eq!(
            edge.observe(DISPLAY, sample(-1, 40, true, now + COOLDOWN)),
            Some(0.25)
        );
    }

    #[test]
    fn right_edge_can_cross_into_an_adjacent_desktop() {
        let mut edge = EdgeGesture::new(Side::Right);
        let now = Instant::now();
        assert_eq!(edge.observe(DISPLAY, sample(30, 20, false, now)), None);
        assert_eq!(edge.observe(DISPLAY, sample(-100, -50, true, now)), None);
        assert_eq!(edge.observe(DISPLAY, sample(8, 40, true, now)), Some(0.25));
    }

    #[test]
    fn left_edge_rejects_inward_motion_and_dragging() {
        let mut edge = EdgeGesture::new(Side::Left);
        let now = Instant::now();
        assert_eq!(edge.observe(DISPLAY, sample(-400, -30, false, now)), None);
        assert_eq!(edge.observe(DISPLAY, sample(-400, 10, true, now)), None);
        let mut drag = sample(-400, -30, true, now);
        drag.escape_pressed = true;
        assert_eq!(edge.observe(DISPLAY, drag), None);
        assert_eq!(
            edge.observe(DISPLAY, sample(-400, -30, true, now)),
            Some(0.25)
        );
    }

    #[test]
    fn held_ctrl_cannot_rearm_an_edge_handoff() {
        let mut edge = EdgeGesture::new(Side::Left);
        let now = Instant::now();
        assert_eq!(edge.observe(DISPLAY, sample(-400, -15, true, now)), None);
        edge.observe(DISPLAY, sample(-400, -15, false, now));
        assert_eq!(
            edge.observe(DISPLAY, sample(-400, -15, true, now)),
            Some(0.25)
        );

        let later = now + COOLDOWN;
        edge.observe(DISPLAY, sample(-300, 100, true, later));
        assert_eq!(edge.observe(DISPLAY, sample(-400, -100, true, later)), None);
        edge.observe(DISPLAY, sample(-400, -100, false, later));
        assert_eq!(
            edge.observe(DISPLAY, sample(-400, -15, true, later)),
            Some(0.25)
        );
    }
}

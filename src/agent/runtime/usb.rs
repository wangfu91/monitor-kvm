// SPDX-License-Identifier: GPL-3.0-only

use super::CONNECTION_TIMEOUT;
use crate::{agent::diagnostics::event, core, error::Result, profile};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

// The worker owns the HID handle for its entire lifetime. A reading can
// only be used with the exact open handle that produced it.
struct Verified {
    at: Instant,
    handle: Box<dyn core::KvmDevice>,
    state: core::KvmState,
}
impl Verified {
    fn current(&self, since: Instant) -> bool {
        self.at >= since && self.at.elapsed() <= Duration::from_millis(1050)
    }
}

struct Transfer {
    target: &'static str,
    owner: &'static str,
    since: Instant,
    timing: Option<(Uuid, Instant)>,
    queued: Instant,
}

enum UsbRequest {
    Probe { at: Instant, since: Instant },
    Switch(Transfer, Sender<Result<core::SwitchOutcome>>),
}

pub(super) struct UsbWorker {
    request: Sender<UsbRequest>,
    pub(super) result: Receiver<(Instant, Option<String>)>,
}
impl UsbWorker {
    pub(super) fn start() -> Result<Self> {
        let profiles = profile::built_in_profiles()?;
        let selected = profile::select(&profiles, None)?.clone();
        let (request, requests) = mpsc::channel();
        let (results, result) = mpsc::channel();
        let agent = thread::current();
        thread::spawn(move || {
            let mut cached: Option<Verified> = None;
            for request in requests {
                match request {
                    UsbRequest::Probe { at, since } => {
                        let handle = cached.take().filter(|v| v.current(since)).map(|v| v.handle);
                        let read = refresh_control(&selected, handle, at);
                        if let Err(e) = &read
                            && !matches!(e, crate::error::AppError::DeviceNotFound(_))
                        {
                            event(format_args!("usb probe failed kind={}", e.code()));
                        }
                        cached = read.ok();
                        let target = cached.as_ref().map(|v| v.state.target.clone());
                        if results.send((at, target)).is_err() {
                            break;
                        }
                        agent.unpark();
                    }
                    UsbRequest::Switch(transfer, reply) => {
                        // Consume the handle even on failure. Never repeat a Set.
                        let result = guarded_switch(&selected, cached.take(), transfer);
                        let _ = reply.send(result);
                    }
                }
            }
        });
        Ok(Self { request, result })
    }

    pub(super) fn probe(&self, at: Instant, since: Instant) -> bool {
        self.request.send(UsbRequest::Probe { at, since }).is_ok()
    }
    pub(super) fn switch(
        &self,
        target: &'static str,
        owner: &'static str,
        since: Instant,
        timing: Option<(Uuid, Instant)>,
    ) -> Result<core::SwitchOutcome> {
        use crate::error::AppError;
        let transfer = Transfer {
            target,
            owner,
            since,
            timing,
            queued: Instant::now(),
        };
        let (tx, rx) = mpsc::channel();
        self.request
            .send(UsbRequest::Switch(transfer, tx))
            .map_err(|_| AppError::Transport("USB worker unavailable".into()))?;
        rx.recv().map_err(|_| {
            AppError::indeterminate_set(
                "USB worker stopped",
                AppError::Transport("missing USB result".into()),
            )
        })?
    }
}

fn refresh_control(
    profile: &profile::MonitorProfile,
    handle: Option<Box<dyn core::KvmDevice>>,
    at: Instant,
) -> Result<Verified> {
    let mut handle = match handle {
        Some(h) => h,
        None => open_control(profile)?,
    };
    let state = core::read_state(handle.as_mut(), profile)?;
    Ok(Verified { at, handle, state })
}

fn open_control(profile: &profile::MonitorProfile) -> Result<Box<dyn core::KvmDevice>> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        use crate::transport::{PlatformTransport, lg_usb::LgUsbTransport};
        LgUsbTransport
            .open(profile, &Default::default())
            .map(|(_, device)| device)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = profile;
        Err(crate::error::AppError::Transport(
            "Unsupported GUI platform".into(),
        ))
    }
}

fn guarded_switch(
    selected: &profile::MonitorProfile,
    cached: Option<Verified>,
    transfer: Transfer,
) -> Result<core::SwitchOutcome> {
    let Transfer {
        target,
        owner,
        since,
        timing,
        queued,
    } = transfer;
    let started = Instant::now();
    let available = cached.filter(|v| v.current(since));
    let warm = available.is_some();
    let (mut handle, previous) = match available {
        Some(v) => (v.handle, Some(v.state)),
        None => (open_control(selected)?, None),
    };
    let opened = Instant::now();
    let reusable = previous.filter(|v| timing.is_some() && v.target == owner);
    let hit = reusable.is_some();
    let current = match reusable {
        Some(state) => state,
        None => core::read_state(handle.as_mut(), selected)?,
    };
    let submit = Instant::now();
    if let Some((id, edge)) = timing {
        if edge.elapsed() > CONNECTION_TIMEOUT {
            return Err(crate::error::AppError::Protocol(
                "handoff expired before USB write".into(),
            ));
        }
        event(format_args!(
            "perf id={id} queue_us={} warm={warm} open_us={} read_us={} cached={hit} already_target={} edge_to_set_start_us={}",
            started.duration_since(queued).as_micros(),
            opened.duration_since(started).as_micros(),
            submit.duration_since(opened).as_micros(),
            current.target == target,
            submit.duration_since(edge).as_micros()
        ));
    }
    let result = core::switch_from_state(handle.as_mut(), selected, current, target);
    if let Some((id, edge)) = timing {
        event(format_args!(
            "perf id={id} set_call_us={} edge_to_set_return_us={} ok={}",
            submit.elapsed().as_micros(),
            edge.elapsed().as_micros(),
            result.is_ok()
        ));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    #[ignore = "requires local ownership of the LG USB interface"]
    fn repeated_reads_on_one_control_handle() {
        let profiles = profile::built_in_profiles().unwrap();
        let profile = profile::select(&profiles, None).unwrap();
        let mut verified = refresh_control(profile, None, Instant::now()).unwrap();
        let owner = verified.state.target.clone();
        for _ in 0..8 {
            thread::sleep(Duration::from_millis(200));
            verified = refresh_control(profile, Some(verified.handle), Instant::now()).unwrap();
            assert_eq!(verified.state.target, owner);
        }
    }

    #[test]
    fn warm_handoff_consumes_verified_handle_without_duplicate_reads() {
        use std::cell::Cell;
        use std::rc::Rc;
        struct Device(Rc<Cell<(usize, usize)>>);
        impl core::KvmDevice for Device {
            fn read_vcp(&mut self, code: u8) -> Result<core::VcpReading> {
                let (r, w) = self.0.get();
                self.0.set((r + 1, w));
                Ok(core::VcpReading {
                    code,
                    maximum: 1,
                    current: 0,
                })
            }
            fn write_vcp_once(&mut self, _: u8, value: u16) -> Result<core::WriteReceipt> {
                assert_eq!(value, 1);
                let (r, w) = self.0.get();
                self.0.set((r, w + 1));
                Ok(core::WriteReceipt {
                    disconnect_expected: true,
                })
            }
        }
        let profiles = profile::built_in_profiles().unwrap();
        let selected = profile::select(&profiles, None).unwrap();
        for (edge, expired, expected) in [
            (true, false, (1, 1)),
            (false, false, (2, 1)),
            (true, true, (1, 0)),
        ] {
            let counts = Rc::new(Cell::new((0, 0)));
            let now = Instant::now();
            let mut cached =
                refresh_control(selected, Some(Box::new(Device(counts.clone()))), now).unwrap();
            assert!(!cached.current(now + Duration::from_millis(1)));
            cached.at = now - Duration::from_secs(2);
            assert!(!cached.current(cached.at));
            cached.at = now;
            let start = if expired {
                now - Duration::from_secs(2)
            } else {
                now
            };
            let result = guarded_switch(
                selected,
                Some(cached),
                Transfer {
                    owner: "usb-b",
                    target: "usb-c",
                    since: now,
                    queued: now,
                    timing: edge.then_some((Uuid::nil(), start)),
                },
            );
            assert_eq!(result.is_err(), expired);
            assert_eq!(counts.get(), expected);
        }
    }
}

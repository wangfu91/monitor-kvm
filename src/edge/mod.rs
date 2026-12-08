// SPDX-License-Identifier: GPL-3.0-only

mod cursor_sync;
mod pointer;
mod wire;

use std::{
    ffi::{CStr, CString},
    net::SocketAddr,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use clap::Subcommand;

use crate::{
    config::DeviceSelector,
    core::{self, KvmDevice, KvmState, SwitchOutcome},
    error::{AppError, Result},
    profile::{self, MonitorProfile},
    transport::{
        PlatformTransport,
        lg_usb::{LgUsbPresence, LgUsbTransport},
    },
};
use cursor_sync::{CursorSync, Endpoint};
use pointer::{Pointer, Side};

const USB_CHECK_INTERVAL: Duration = Duration::from_millis(100);
const USB_SETTLE_TIME: Duration = Duration::from_secs(1);

#[derive(Default)]
struct HandoffGate {
    control: Option<LocalControl>,
}

struct LocalControl {
    path: CString,
    ready_at: Instant,
    prepared: Option<PreparedHandoff>,
}

struct PreparedHandoff {
    device: Box<dyn KvmDevice>,
    state: KvmState,
}

impl PreparedHandoff {
    fn new(mut device: Box<dyn KvmDevice>, profile: &MonitorProfile) -> Result<Option<Self>> {
        let state = core::read_state(device.as_mut(), profile)?;
        Ok((state.target != peer_upstream()).then_some(Self { device, state }))
    }

    fn send(mut self, profile: &MonitorProfile) -> Result<SwitchOutcome> {
        core::switch_from_state(self.device.as_mut(), profile, self.state, peer_upstream())
    }
}

impl HandoffGate {
    fn observe(&mut self, now: Instant, path: Option<&CStr>) -> Option<&mut LocalControl> {
        if self.control.as_ref().map(|control| control.path.as_c_str()) == path {
            return None;
        }
        self.control = path.map(|path| LocalControl {
            path: path.to_owned(),
            ready_at: now + USB_SETTLE_TIME,
            prepared: None,
        });
        self.control.as_mut()
    }

    fn ready_since(&self, now: Instant) -> Option<Instant> {
        self.control
            .as_ref()
            .map(|control| control.ready_at)
            .filter(|ready_at| now >= *ready_at)
    }

    fn take_prepared(&mut self) -> Option<PreparedHandoff> {
        self.control.take()?.prepared
    }
}

#[derive(Debug, Subcommand)]
pub(crate) enum EdgeCommand {
    /// List local display IDs and desktop coordinates for edge placement.
    Displays,
    /// Read the upstream through the locally attached LG USB control interface.
    Status,
    /// Send one guarded USB handoff from this computer to the other computer.
    SwitchToPeer,
    /// Hold Ctrl and move to the Mac's right edge to switch to Windows over USB.
    Mac {
        /// Optional listener for cursor position synchronization.
        #[arg(long, requires = "key_file")]
        listen: Option<SocketAddr>,
        #[arg(long, requires = "listen")]
        key_file: Option<PathBuf>,
        /// Cursor display ID. Repeat for stacked regions. Defaults to the rightmost display.
        #[arg(long)]
        display: Vec<String>,
    },
    /// Hold Ctrl and move to the Windows left edge to switch to the Mac over USB.
    Windows {
        /// Optional Mac endpoint for cursor position synchronization.
        #[arg(long, requires = "key_file")]
        mac: Option<SocketAddr>,
        #[arg(long, requires = "mac")]
        key_file: Option<PathBuf>,
        /// Cursor display ID. Repeat for stacked regions. Defaults to the leftmost display.
        #[arg(long)]
        display: Vec<String>,
    },
}

pub(crate) fn run(command: &EdgeCommand) -> Result<()> {
    match command {
        EdgeCommand::Displays => {
            #[cfg(target_os = "windows")]
            pointer::set_windows_dpi_awareness()?;
            for display in pointer::displays()? {
                let bounds = display.bounds;
                println!(
                    "{}\t{}x{} at ({}, {})",
                    display.id, bounds.width, bounds.height, bounds.x, bounds.y
                );
            }
            Ok(())
        }
        EdgeCommand::Status => {
            let profile = dualup_profile()?;
            let state = core::read_state(open_usb(&profile)?.as_mut(), &profile)?;
            println!(
                "LG local USB upstream: {} (VCP 0x55 = {})",
                state.target, state.value
            );
            Ok(())
        }
        EdgeCommand::SwitchToPeer => {
            let profile = dualup_profile()?;
            report_switch(&switch_usb(&profile)?);
            Ok(())
        }
        #[cfg(target_os = "macos")]
        EdgeCommand::Mac {
            listen,
            key_file,
            display,
        } => run_edge(
            Side::Right,
            display,
            listen.map(Endpoint::Listen).zip(key_file.as_deref()),
        ),
        #[cfg(target_os = "windows")]
        EdgeCommand::Windows {
            mac,
            key_file,
            display,
        } => {
            pointer::set_windows_dpi_awareness()?;
            run_edge(
                Side::Left,
                display,
                mac.map(Endpoint::Connect).zip(key_file.as_deref()),
            )
        }
        #[cfg(target_os = "macos")]
        EdgeCommand::Windows { .. } => Err(AppError::ConfigInvalid(
            "run edge windows on Windows".into(),
        )),
        #[cfg(target_os = "windows")]
        EdgeCommand::Mac { .. } => Err(AppError::ConfigInvalid("run edge mac on macOS".into())),
    }
}

fn dualup_profile() -> Result<MonitorProfile> {
    let profiles = profile::built_in_profiles()?;
    Ok(profile::select(&profiles, Some("lg-dualup-28mq780"))?.clone())
}

fn open_usb(profile: &MonitorProfile) -> Result<Box<dyn KvmDevice>> {
    let (_, device) = LgUsbTransport.open(profile, &DeviceSelector::default())?;
    Ok(device)
}

fn peer_upstream() -> &'static str {
    if cfg!(target_os = "macos") {
        "usb-b"
    } else {
        "usb-c"
    }
}

fn switch_usb(profile: &MonitorProfile) -> Result<SwitchOutcome> {
    core::switch(open_usb(profile)?.as_mut(), profile, peer_upstream())
}

fn report_switch(outcome: &SwitchOutcome) {
    if outcome.changed {
        println!(
            "USB HID switch submitted: {} -> {}",
            outcome.previous, outcome.target
        );
    } else {
        println!("USB already uses {}", outcome.target);
    }
}

fn run_edge(
    side: Side,
    displays: &[String],
    sync: Option<(Endpoint, &std::path::Path)>,
) -> Result<()> {
    let profile = dualup_profile()?;
    let mut pointer = Pointer::open(side, displays)?;
    let mut usb = LgUsbPresence::new()?;
    let sync = sync.and_then(
        |(endpoint, key_file)| match CursorSync::start(endpoint, key_file) {
            Ok(sync) => Some(sync),
            Err(error) => {
                eprintln!("Cursor sync unavailable: {error}");
                None
            }
        },
    );
    println!(
        "USB handoff active; LAN cursor sync {}",
        if sync.is_some() {
            "enabled"
        } else {
            "disabled"
        }
    );
    let mut gate = HandoffGate::default();
    let mut next_usb_check = Instant::now();
    let mut last_usb_error = None;
    loop {
        if Instant::now() >= next_usb_check {
            match usb.control_path(&profile) {
                Ok(path) => {
                    last_usb_error = None;
                    if let Some(control) = gate.observe(Instant::now(), path) {
                        // Verify the upstream during the settle interval and keep
                        // the same HID handle for the eventual Set. A new device
                        // path or a disconnect discards both the state and handle.
                        match usb
                            .open_control(&control.path)
                            .and_then(|device| PreparedHandoff::new(device, &profile))
                        {
                            Ok(prepared) => control.prepared = prepared,
                            Err(error) => eprintln!("USB handoff precheck unavailable: {error}"),
                        }
                    }
                }
                Err(error) => {
                    gate.observe(Instant::now(), None);
                    let message = error.to_string();
                    if last_usb_error.as_ref() != Some(&message) {
                        eprintln!("USB handoff paused: {message}");
                        last_usb_error = Some(message);
                    }
                }
            }
            next_usb_check = Instant::now() + USB_CHECK_INTERVAL;
        }
        if let Some(height) = pointer.gesture(gate.ready_since(Instant::now()))? {
            let started = Instant::now();
            // Every attempt consumes the prepared state, including an
            // indeterminate Set. A failed precheck falls back to the guarded
            // read-and-write path, but a Set failure is never retried here.
            let prepared = gate.take_prepared();
            let used_precheck = prepared.is_some();
            let outcome = match prepared {
                Some(prepared) => prepared.send(&profile),
                None => switch_usb(&profile),
            };
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            match outcome {
                Ok(outcome) => {
                    report_switch(&outcome);
                    if outcome.changed {
                        let path = if used_precheck {
                            "prechecked"
                        } else {
                            "on demand"
                        };
                        println!("USB handoff command completed in {elapsed_ms:.1} ms ({path})");
                        if let Some(sync) = &sync {
                            sync.send(height);
                        }
                    }
                }
                Err(error) => eprintln!("USB HID switch failed: {error}"),
            }
            next_usb_check = Instant::now();
        }
        if let Some(height) = sync.as_ref().and_then(CursorSync::receive)
            && let Err(error) = pointer.land(height)
        {
            eprintln!("Cursor sync could not place the pointer: {error}");
        }
        thread::sleep(Duration::from_millis(8));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{VcpReading, WriteReceipt};
    use std::{cell::RefCell, rc::Rc};

    struct RecordedDevice {
        value: u16,
        operations: Rc<RefCell<Vec<&'static str>>>,
    }

    impl KvmDevice for RecordedDevice {
        fn read_vcp(&mut self, code: u8) -> Result<VcpReading> {
            self.operations.borrow_mut().push("get");
            Ok(VcpReading {
                code,
                maximum: 1,
                current: self.value,
            })
        }

        fn write_vcp_once(&mut self, code: u8, value: u16) -> Result<WriteReceipt> {
            assert_eq!(code, 0x55);
            assert_ne!(value, self.value);
            self.operations.borrow_mut().push("set");
            Ok(WriteReceipt {
                disconnect_expected: true,
            })
        }
    }

    fn prepare_recorded(
        profile: &MonitorProfile,
        operations: Rc<RefCell<Vec<&'static str>>>,
    ) -> PreparedHandoff {
        let local = profile.other_target(peer_upstream()).unwrap();
        let device = RecordedDevice {
            value: profile.value_for_target(local).unwrap(),
            operations,
        };
        PreparedHandoff::new(Box::new(device), profile)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_prechecked_handoff_writes_once_without_reading_again() {
        let profile = dualup_profile().unwrap();
        let operations = Rc::new(RefCell::new(Vec::new()));
        let mut gate = HandoffGate::default();
        let now = Instant::now();
        let control = gate.observe(now, Some(c"lg")).unwrap();
        control.prepared = Some(prepare_recorded(&profile, operations.clone()));
        assert_eq!(operations.borrow().as_slice(), ["get"]);
        assert!(gate.observe(now + USB_SETTLE_TIME, Some(c"lg")).is_none());
        assert!(gate.ready_since(now + USB_SETTLE_TIME).is_some());

        let outcome = gate.take_prepared().unwrap().send(&profile).unwrap();
        assert!(outcome.changed);
        assert_eq!(operations.borrow().as_slice(), ["get", "set"]);
        assert!(gate.take_prepared().is_none());
        assert!(gate.ready_since(now + USB_SETTLE_TIME).is_none());
    }

    #[test]
    fn a_replaced_interface_drops_the_prechecked_handle() {
        let profile = dualup_profile().unwrap();
        let operations = Rc::new(RefCell::new(Vec::new()));
        let mut gate = HandoffGate::default();
        let now = Instant::now();
        let control = gate.observe(now, Some(c"lg-before")).unwrap();
        control.prepared = Some(prepare_recorded(&profile, operations.clone()));
        let replacement = gate.observe(now + USB_SETTLE_TIME, Some(c"lg-after"));
        assert!(replacement.unwrap().prepared.is_none());
        assert!(gate.ready_since(now + USB_SETTLE_TIME).is_none());
        assert_eq!(Rc::strong_count(&operations), 1);
        assert_eq!(operations.borrow().as_slice(), ["get"]);
    }

    #[test]
    fn a_peer_owned_interface_needs_a_fresh_read_at_the_edge() {
        let profile = dualup_profile().unwrap();
        let operations = Rc::new(RefCell::new(Vec::new()));
        let device = RecordedDevice {
            value: profile.value_for_target(peer_upstream()).unwrap(),
            operations: operations.clone(),
        };
        assert!(
            PreparedHandoff::new(Box::new(device), &profile)
                .unwrap()
                .is_none()
        );
        assert_eq!(operations.borrow().as_slice(), ["get"]);
    }

    #[test]
    fn usb_flaps_restart_the_settle_window() {
        let mut gate = HandoffGate::default();
        let start = Instant::now();
        let restored = start + USB_CHECK_INTERVAL * 2;
        gate.observe(start, Some(c"lg"));
        gate.observe(start + USB_CHECK_INTERVAL, None);
        gate.observe(restored, Some(c"lg"));
        gate.observe(start + USB_SETTLE_TIME, Some(c"lg"));
        assert_eq!(gate.ready_since(start + USB_SETTLE_TIME), None);
        assert_eq!(
            gate.ready_since(restored + USB_SETTLE_TIME),
            Some(restored + USB_SETTLE_TIME)
        );
    }

    #[test]
    fn both_sides_enforce_the_same_holdoff_without_a_peer() {
        let mut sender = HandoffGate::default();
        let mut receiver = HandoffGate::default();
        let start = Instant::now();
        let handed_off = start + USB_SETTLE_TIME;
        sender.observe(start, Some(c"lg-on-mac"));
        receiver.observe(start, None);
        assert!(sender.ready_since(handed_off).is_some());
        sender.take_prepared();
        // Even if the attempt failed and the sender's HID is still present, it
        // must wait. A successful transfer gives the receiver the same window.
        sender.observe(handed_off, Some(c"lg-on-mac"));
        receiver.observe(handed_off, Some(c"lg-on-windows"));
        for gate in [sender, receiver] {
            assert_eq!(gate.ready_since(handed_off + USB_CHECK_INTERVAL), None);
            assert!(gate.ready_since(handed_off + USB_SETTLE_TIME).is_some());
        }
    }
}

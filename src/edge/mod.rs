// SPDX-License-Identifier: GPL-3.0-only

mod cursor_sync;
mod pointer;
mod wire;

use std::{
    net::SocketAddr,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use clap::Subcommand;

use crate::{
    config::DeviceSelector,
    core::{self, KvmDevice, SwitchOutcome},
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
    ready_at: Option<Instant>,
}

impl HandoffGate {
    fn observe(&mut self, now: Instant, present: bool) {
        if present {
            self.ready_at.get_or_insert(now + USB_SETTLE_TIME);
        } else {
            self.reset();
        }
    }

    fn ready_since(&self, now: Instant) -> Option<Instant> {
        self.ready_at.filter(|ready_at| now >= *ready_at)
    }

    fn reset(&mut self) {
        self.ready_at = None;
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

fn switch_usb(profile: &MonitorProfile) -> Result<SwitchOutcome> {
    let target = if cfg!(target_os = "macos") {
        "usb-b"
    } else {
        "usb-c"
    };
    core::switch(open_usb(profile)?.as_mut(), profile, target)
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
            match usb.is_present(&profile) {
                Ok(present) => {
                    last_usb_error = None;
                    gate.observe(Instant::now(), present);
                }
                Err(error) => {
                    gate.reset();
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
            match switch_usb(&profile) {
                Ok(outcome) => {
                    report_switch(&outcome);
                    if outcome.changed
                        && let Some(sync) = &sync
                    {
                        sync.send(height);
                    }
                }
                Err(error) => eprintln!("USB HID switch failed: {error}"),
            }
            // The new owner must see the local USB control settle too. Reset on any
            // attempt because the result of a failed USB write can be indeterminate.
            gate.reset();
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

    #[test]
    fn usb_flaps_restart_the_settle_window() {
        let mut gate = HandoffGate::default();
        let start = Instant::now();
        let restored = start + USB_CHECK_INTERVAL * 2;
        gate.observe(start, true);
        gate.observe(start + USB_CHECK_INTERVAL, false);
        gate.observe(restored, true);
        gate.observe(start + USB_SETTLE_TIME, true);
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
        sender.observe(start, true);
        receiver.observe(start, false);
        assert!(sender.ready_since(handed_off).is_some());
        sender.reset();
        // Even if the attempt failed and the sender's HID is still present, it
        // must wait. A successful transfer gives the receiver the same window.
        sender.observe(handed_off, true);
        receiver.observe(handed_off, true);
        for gate in [sender, receiver] {
            assert_eq!(gate.ready_since(handed_off + USB_CHECK_INTERVAL), None);
            assert!(gate.ready_since(handed_off + USB_SETTLE_TIME).is_some());
        }
    }
}

# LG DualUp 28MQ780 hardware validation

See the [single-picture investigation](dualup-single-picture.md) for a separate USB-C-only video test. The PBP results below do not establish single-picture switching.

This record separates GUI acceptance from the earlier, untagged CLI tests. It deliberately omits the monitor serial number and other
personal identifiers.

## GUI acceptance

The owner tested a physical Mac and Windows PC with the GUI from commit `e7a8177`. Crossing the Samsung screen’s right edge transferred USB to Windows. Crossing back restored USB to the Mac. Cursor height matched in both directions and the video inputs stayed in place. Closing the Mac settings window also allowed round trips during GUI acceptance.

The subsequent draggable layout was checked in the running macOS app. A physical round trip on the final public-candidate revision is still pending.

## Earlier CLI result

The production `monitor-kvm` CLI successfully enumerated, read, and switched
the independent USB upstream from Linux, macOS, and Windows. Switching the USB
KVM did not change Picture-by-Picture mode or either video input.

Linux and macOS validation completed on 2026-08-22 against code through merge
commit `3cad6f3`. Windows validation completed the same day against the
Windows-support worktree.

## Physical topology

- Monitor: LG DualUp 28MQ780, manufactured in 2022.
- Display mode: Picture-by-Picture with the two sources arranged vertically.
- Upper source: Mac mini over USB-C.
- Lower source: PC over DisplayPort plus USB-B upstream, booted into Linux or
  Windows for the respective acceptance run.
- Keyboard and mouse: ordinary USB 2.4 GHz receivers connected to the
  monitor's USB-A ports.
- KVM mapping: VCP `0x55=0` selects USB-B/PC; `0x55=1` selects USB-C/macOS.

## Linux acceptance

- OS: Pop!_OS 24.04 LTS x86_64 using Wayland.
- Toolchain: Rust 1.98.0.
- Reference reader: ddcutil 2.2.7.
- Native transport: `ddc-hi 0.4.1` through `i2c-dev`.
- Exact EDID match: manufacturer `GSM`, product `0x5bf5`, model `LG SDQHD`.

The following behavior was verified:

- Zero-configuration `list` found exactly one matching DualUp.
- `status` and `doctor` read a recognized `0` or `1` state.
- The `status` result matched an independent `ddcutil getvcp 55` read.
- A guarded `switch usb-c` moved the monitor-connected keyboard and mouse to
  the Mac.
- `toggle` and switching back to `usb-b` moved them to Linux.
- No read failure caused a write, and no command retried a Set request.

## macOS acceptance

- Hardware: Apple Silicon Mac mini.
- OS: macOS 27 developer beta 6, build `26A5416b`.
- Toolchain used during feasibility validation: Rust 1.97.1.
- Transport: `hidapi 2.6.6` with `macos-shared-device`.
- Exact HID match: VID/PID `043e:9a39`, usage `ff00:0001`, product
  `LG Monitor Controls`.

The following behavior was verified outside the restricted Codex sandbox:

- `cargo test --all-features` and the release build completed successfully.
- The production CLI enumerated the exact LG control interface and read VCP
  `0x55` with validated framing and checksum.
- `toggle` physically moved the keyboard and mouse to Linux.
- After the Set payload, IOKit returned `kIOReturnNotResponding`
  (`0xE00002ED`) while the CLI requested the reply. This is the observed race
  caused by the HID interface moving away from the Mac; the production CLI now
  reports it as a successfully sent request with an expected disconnect.
- Fresh enumeration and open worked again after the KVM returned to macOS.
- No Accessibility permission, SIP change, system extension, or exclusive HID
  access was required.

## Windows acceptance

- OS: Windows 11 Pro 26H1, build `28020.2731`, x86_64.
- Toolchain: Rust 1.97.1 MSVC.
- Native transport: Windows Monitor Configuration API through
  `windows-sys 0.61.2` over DisplayPort DDC/CI.
- Exact active-monitor match: EDID hardware ID `GSM5BF5`; physical monitor
  description `LG SDQHD(DisplayPort)`.

The following behavior was verified on the Windows PC:

- Zero-configuration `list` found exactly one matching DualUp without issuing
  a DDC/CI request.
- `status` and `doctor` read the recognized `usb-b` state (`0x55=0`).
- A guarded `switch usb-b` detected the no-op and sent no Set request.
- `switch usb-c` moved the USB upstream to the Mac, and a following
  `switch usb-b` moved it back to Windows while the DisplayPort DDC/CI control
  channel remained available.
- A final `status` confirmed the restored `usb-b` state.
- Each changing command sent one Set request with no retry or verification
  write.

## Scope

The Linux results above describe the earlier CLI. The current GUI targets macOS and Windows on this DualUp model. Sleep/wake, hot-plug churn and long-running reliability require further hardware testing.

## Wake recovery acceptance

With the physical console active, confirm the selected seam on each host. Record
the time and USB owner. Sleep Windows with each host owning USB in turn. After
wake, wait for the peer heartbeat and USB probe, then push through the shared
edge and back without editing the layout. Repeat with a delayed network link,
a display reconnect and a cancelled transfer. Holding pressure after landing
must not bounce the cursor back. A later deliberate push should work.

Both agents write handoff.log and handoff.log.1 next to gui.toml (1 MiB each,
best effort). Timestamps are Unix milliseconds. Compare topology, connected,
peer/local readiness, USB ownership, guard, edge and prepare/result events on
both hosts around the failure. USB false on the non-owner is expected. Raw
cursor coordinates, keystrokes, pairing codes and display serials are omitted.
When the saved hardware identity cannot be matched uniquely, reselect the
screen explicitly. Displays without a usable serial retain OS ID matching.

## Edge latency measurements

Use the same handoff ID in the two local logs. All performance fields ending
in _us use monotonic microseconds within one host. Keep moving the physical
mouse through the crossing. Repeat in both directions, including a quick
return after moving inward, and compare cached and uncached requests.

- Source — edge_to_enqueue, prepare_send, edge_to_prepared, queue, open, read,
  edge_to_set_start, set_call and edge_to_set_return. The edge_to values are
  cumulative. Check warm for handle reuse, cached for read reuse and queue_us
  for time waiting on the HID worker (including a probe already in progress).
  The set call includes command construction and any reply request.
  Exclude errors and already_target cases when measuring actual writes.
- Destination — cursor, ack_send and landing_to_first_motion. The last value
  includes time waiting for the user to move. It measures observed nonzero
  motion within ten seconds, not USB enumeration or proof of physical input.

Do not subtract cross-machine wall clocks or add overlapping durations. No
automatic retry is sent for an uncertain hardware write.

## Windows remote desktop transitions

With a paired Windows host, compare the saved display ID and the current
screen list before and after RDP connection, resize and disconnect. A sole
screen can be used temporarily when hardware identity is missing. Verify
that the saved physical binding survives. An explicit hardware mismatch or
ambiguous multi-screen selection must not be guessed.

When the desktop is inaccessible, check that the USB owner can still use
Switch USB with a fresh authenticated peer and no pending or uncertain
transfer. Unlock at the console and check that edge handoff resumes without
editing layout. Compare session, display, desktop_blocked and manual events
in the logs. Check both directions and repeat after sleep.

## Windows lock-screen USB handoff

With the Mac owning USB and both agents paired, lock Windows or disconnect
RDP. Cross the shared edge from the Mac. The Windows agent should acknowledge
the request without placing the cursor or displaying an overlay. Check for
the matching handoff ID and usb-only event, then verify the physical keyboard
works on the lock screen. Unlock locally, return to the Mac and check normal
cursor alignment on the next crossing. Repeat with edge switching paused
on either host and verify no automatic USB transfer occurs.

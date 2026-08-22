# LG DualUp 28MQ780 hardware validation

This record describes the hardware acceptance performed for the pre-tag v0.1
implementation. It deliberately omits the monitor serial number and other
personal identifiers.

## Result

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

## Automated coverage

GitHub Actions covers Ubuntu, macOS, and Windows for formatting, strict Clippy,
unit tests, and release builds. Tests cover profile matching, Windows monitor
interface-path parsing, state mapping, aliases, no-op switching, failed-read
safety, single write attempts, LG HID packet fixtures, malformed responses,
known checksums, and stable JSON errors.

Hardware writes are intentionally excluded from automated CI.

## Remaining limits

- Only this LG DualUp model and identifier set has been tested.
- Non-PBP video-input switching, GUI automation, hotkeys, and pointer-edge
  switching are not implemented.
- Sleep/wake cycles, hot-plug churn, multiple matching monitors, and long-term
  daily reliability need further observation.
- The Linux dependency chain currently includes legacy `serde_yaml 0.7.5`
  through `ddc-hi` and `mccs-db`; this is tracked in
  [issue #2](https://github.com/wangfu91/monitor-kvm/issues/2) until an
  upstream upgrade or replacement is available.

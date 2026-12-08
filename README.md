# monitor-kvm

`monitor-kvm` is a safety-focused controller for monitor-integrated KVM
switches. Version 0.1 of the CLI supports one deliberately narrow, hardware-verified use
case: switching the independent USB upstream on an LG DualUp 28MQ780 while the
monitor remains in Picture-by-Picture mode.

The implementation is structured around built-in monitor profiles and
platform transports so support for other monitors and combined video/USB
switching can be added later. It does not expose arbitrary VCP writes.

## Hardware and platform status

| Platform | Verified environment                                           | Transport                         | Status                           |
| -------- | -------------------------------------------------------------- | --------------------------------- | -------------------------------- |
| Linux    | Pop!_OS 24.04, Wayland, LG DualUp 28MQ780 manufactured in 2022 | DDC/CI through `i2c-dev`          | Production CLI hardware verified |
| macOS    | Apple Silicon, macOS 27 developer beta 6 (`26A5416b`)          | LG HID control interface          | Production CLI hardware verified |
| Windows  | Windows 11 Pro 26H1 (`28020.2731`), x86_64                     | Native Monitor Configuration API  | Production CLI hardware verified |

The built-in profile matches the following identifiers exactly:

- Linux EDID: manufacturer `GSM`, product `0x5bf5`, model `LG SDQHD`.
- macOS HID: VID/PID `043e:9a39`, usage `ff00:0001`, product
  `LG Monitor Controls`.
- Windows EDID hardware ID: `GSM5BF5` (enumerated as
  `LG SDQHD(DisplayPort)` on the verified system).

Other models, revisions, firmware versions, and operating systems are not yet
claimed to work.

See [`docs/hardware-validation.md`](docs/hardware-validation.md) for the
tested topology, command coverage, safety observations, and remaining limits.

## Safety model

- Only VCP feature `0x55` and the audited values `0` (`usb-b`) and `1`
  (`usb-c`) are available.
- `switch` reads first and sends no write when the monitor is already at the
  requested target. If the read fails, the command exits without writing.
- `toggle` uses a fresh hardware read, never cached state.
- Each changing command sends at most one Set request. It never retries and
  never verifies after the write.
- `doctor` is read-only and omits serial numbers and backend paths from its
  shareable output.

On macOS the HID device is expected to disconnect when USB moves away from the
Mac. After the Set payload has been submitted, IOKit's `kIOReturnNotResponding`
while requesting the reply is treated as that expected disconnect and reported
as “request sent, disconnect expected.” A short write, submit error, or any
other mid-request error is indeterminate and is never retried automatically.

## Build

Rust 1.85 or newer is required because the crate uses Rust 2024 edition.

Debian/Ubuntu build dependencies:

```sh
sudo apt install pkg-config libudev-dev
cargo build --release
```

macOS requires the standard Xcode command-line tools:

```sh
cargo build --release
```

Windows requires the standard Rust MSVC toolchain. No third-party monitor
utility or additional monitor driver is required:

```powershell
cargo build --release
```

The binary uses native Rust libraries. It does not invoke `ddcutil` at runtime.

### GUI development preview

The approved macOS–Windows GUI v1 is under active development. Its first vertical slice includes the GPUI window, persistent tray/menu agent, automatic same-monitor LAN discovery, authenticated peer sessions, top/bottom arrangement, global shortcut, modifier-plus-edge handoff, destination cursor placement, guarded KVM switching, and launch at login.

Run the development build with:

```powershell
cargo run --all-features --bin monitor-kvm-gui
```

This preview is not ready for end-user distribution or unattended hardware use. See the [approved product specification](docs/gui-v1-product-specification.md) and [implementation status](docs/gui-v1-implementation-status.md) for the remaining Mac–Windows hardware and release validation.

### Side-by-side prototype

Run one foreground agent on each computer. Hold Ctrl and move toward the Mac's
right screen edge or the Windows PC's left screen edge to hand off the real USB
keyboard and mouse. The computer currently holding the keyboard and mouse sends
one guarded USB HID command to the LG DualUp. The two agents switch USB upstream
VCP `0x55` and preserve the video inputs. The switching works with the Mac on
USB-C and Windows on USB-B, without a network session or an HDMI control path.
After a handoff, the receiving computer waits for the local LG USB control
interface to be present for one second before it accepts another gesture. Ctrl
must be released and pressed again before the next handoff. A failed attempt
also restarts the wait, and a gesture during the wait is discarded.
The agent normally reads and verifies the upstream during that wait. At the
edge it sends the Set on the same USB connection and logs the command time.

Build with `cargo build --locked --features edge --bin monitor-kvm` on both
computers. Use `monitor-kvm edge displays` to find the cursor display IDs. For
example, if Samsung is display `1` on the Mac, start the agents with:

```sh
./target/debug/monitor-kvm edge mac --display 1
```

```powershell
.\target\debug\monitor-kvm.exe edge windows
```

The default is the Mac's rightmost display and the Windows PC's leftmost display.
Repeat `--display` only for vertically stacked cursor regions with matching
horizontal bounds. Run from an interactive desktop, with macOS Input Monitoring
permission for the Mac agent. To check the local HID path on the computer that
currently owns the keyboard and mouse, use `monitor-kvm edge status`.
`monitor-kvm edge switch-to-peer` sends one guarded USB handoff without a gesture.
Stop either agent with Ctrl+C. The monitor's joystick also works for manual handoff.

For optional cursor placement at the corresponding height, use the same LAN key
file on both computers. Generate it with `umask 077; openssl rand -hex 32 >
"$HOME/monitor-kvm-edge.key"` and copy it privately to Windows. Add
`--listen 192.168.1.20:44555 --key-file PATH` on the Mac and
`--mac 192.168.1.20:44555 --key-file PATH` on Windows, using the Mac's LAN address
and each computer's local key path. Cursor updates are sent after a USB switch.
USB handoffs continue when the optional peer is disconnected.

### Install from a clone

After building and testing a trusted checkout, install the current binary into
Cargo's user binary directory on any supported platform:

```sh
cargo test --all-features
cargo install --path . --locked
monitor-kvm --version
```

By default this places `monitor-kvm` in `$CARGO_HOME/bin` (normally
`~/.cargo/bin`). Pull and run the same `cargo install` command again to update
the installed binary. This project does not currently publish crates or
prebuilt release artifacts.

Alternatively, after each release build, copy the finished executable to
`~/.local/bin` without root privileges:

```bash
./scripts/install-release.sh
```

Set `MONITOR_KVM_INSTALL_DIR` to use a different user-writable directory. The
script also respects `CARGO_TARGET_DIR` when locating the release executable.

## Usage

```text
monitor-kvm [--config PATH] [--profile ID] [--json] list
monitor-kvm [--config PATH] [--profile ID] [--json] status
monitor-kvm [--config PATH] [--profile ID] [--json] switch <TARGET>
monitor-kvm [--config PATH] [--profile ID] [--json] toggle
monitor-kvm [--config PATH] [--profile ID] [--json] doctor
monitor-kvm [--json] profile list
monitor-kvm [--json] profile show [ID]
```

With one matching DualUp attached, no configuration is required:

```sh
monitor-kvm list
monitor-kvm status
monitor-kvm switch usb-c
monitor-kvm toggle
monitor-kvm doctor
```

`list`, `status`, and `doctor` do not write to the monitor. `switch` and
`toggle` can move the monitor-connected keyboard and mouse away from the
computer running the command; keep the monitor joystick or a command on the
other computer available as a recovery path.

### Linux device permissions

The current user needs read/write access to the relevant `/dev/i2c-*` node.
Distributions commonly grant this through the `i2c` group or a udev ACL. The
CLI diagnoses missing access but does not install packages, alter groups, or
write udev rules.

### macOS execution context

The verified HID interface can be opened without Accessibility permission, a
system extension, or SIP changes. Sandboxed applications may still be denied
by IOKit; run the CLI from a normal terminal in that case.

### Windows DDC/CI

Windows uses the low-level Monitor Configuration API over the active video
connection. The built-in profile requires the exact `GSM5BF5` EDID hardware ID
before a DDC/CI handle can be selected. DDC/CI must be enabled in the monitor's
on-screen settings and supported by the display adapter and driver. The
verified topology is DisplayPort plus USB-B for Windows and USB-C for macOS;
switching USB upstreams does not disconnect the Windows DisplayPort control
channel.

## Configuration

The optional file is `monitor-kvm/config.toml` beneath the platform-standard
configuration directory. Override it with `--config PATH`.

```toml
profile = "lg-dualup-28mq780"

[device]
serial = "optional-exact-serial"
backend_id = "optional-backend-specific-id"

[aliases]
mac = "usb-c"
linux = "usb-b"
windows = "usb-b"
```

Then `monitor-kvm switch mac` is equivalent to `monitor-kvm switch usb-c`.
Aliases cannot replace the physical names `usb-b` and `usb-c`. If multiple
monitors match, select one with an exact serial or backend ID instead of
letting the CLI guess.

## JSON contract

`--json` writes exactly one JSON object to stdout. Success and runtime failure
use schema version 1:

```json
{"schema_version":1,"ok":true,"command":"status","data":{}}
{"schema_version":1,"ok":false,"error":{"code":"device_not_found","message":"..."}}
```

Exit code 0 means success, 1 means a runtime failure, and 2 is reserved for
command-line usage errors. Stable runtime error codes are `config_invalid`,
`profile_not_found`, `device_not_found`, `device_ambiguous`,
`permission_denied`, `transport_error`, `protocol_error`, and `unknown_state`.

## Scope and acknowledgements

The Linux transport is built on
[`ddc-hi`](https://github.com/arcnmx/ddc-hi-rs). The hardware investigation and
operational safety model were informed by
[`ddcutil`](https://www.ddcutil.com/) and by a purpose-built macOS feasibility
probe run against the author's DualUp. The production Rust implementation was
written from protocol observations and test vectors; it does not copy source
from unlicensed reverse-engineering snippets. The Windows transport calls the
native Windows Monitor Configuration API through `windows-sys`.

Potential future work includes community-contributed profiles and combined
video input and KVM actions. The GUI, hotkey, and pointer-edge work described
above targets the next release and is not part of the stable CLI v0.1 contract.

## License

Copyright (C) 2026 wangfu91

This project is licensed under the GNU General Public License v3.0 only. See
`LICENSE`. Contributions are accepted under the same license; the project does
not use a contributor license agreement that permits proprietary relicensing.

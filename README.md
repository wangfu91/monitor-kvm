# monitor-kvm

A macOS and Windows GUI for handing a keyboard and mouse between two computers through an LG DualUp 28MQ780. Moving across the configured screen edge switches the USB upstream and places the pointer at the corresponding position on the receiving screen. Video inputs stay as configured.

The supported setup is one LG DualUp 28MQ780 shared by a Mac and a Windows PC. Build the app from source on each computer using the instructions below.

## Setup

1. Connect the Mac to USB-C and the Windows PC to USB-B. Put both computers on the same LAN and launch the app on each.
   On macOS, allow local network discovery when prompted. If global input observation is blocked, grant MonitorKVM access in **System Settings → Privacy & Security → Accessibility / Input Monitoring** and reopen the app.
2. Generate a pairing PIN on the Mac and enter it on Windows. The apps remember the pairing.
3. In **Handoff**, drag the other computer onto the edge of the local screen you want to cross. The highlighted edge shows the saved layout. To require a key while crossing, enable **Require modifier** and choose the key.
4. Move outward across the shared edge. After landing, move into the screen before crossing back.

Closing the settings window keeps switching active. On macOS, click the Dock icon or open MonitorKVM again to return to settings. On Windows, use the tray menu. Choose **Quit MonitorKVM** to stop the agent.

## Build

On macOS, set `MONITOR_KVM_SIGN_IDENTITY` to your Developer ID Application signing identity and run `scripts/build-macos-gui.sh`. Open the resulting `MonitorKVM.app` from the Cargo target directory. Use the same signing identity across updates to preserve Keychain authorization.

On Windows, run `cargo build --locked --release` and launch `target/release/monitor-kvm-gui.exe`.

## License

Copyright (C) 2026 wangfu91

This project is licensed under the GNU General Public License v3.0 only. See
`LICENSE`. Contributions are accepted under the same license; the project does
not use a contributor license agreement that permits proprietary relicensing.

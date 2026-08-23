# monitor-kvm GUI v1 implementation status

- **Status:** Active development; first vertical slice implemented
- **Date:** 2026-08-22
- **Approved specification:** [`gui-v1-product-specification.md`](gui-v1-product-specification.md)
- **Release readiness:** Not yet ready for end-user distribution

## Implemented in the first vertical slice

- The original CLI remains available through the refactored library entry point.
- A GPUI application starts a persistent background agent on macOS and Windows.
- The main window shows readiness, the detected DualUp, the current USB upstream, the two computers, and the user-controlled top/bottom arrangement.
- Closing the main window leaves the app lifecycle, agent, discovery, input observation, and tray/menu shell running. The tray exposes readiness, explicit switch, pause/resume, reopen, and quit actions.
- Per-user launch at login uses the Windows current-user Run key or a macOS user LaunchAgent. It is applied after layout setup rather than before the user has configured the app.
- Windows and macOS display adapters obtain EDID identity and logical display bounds. The supported product variants remain `0x5BF5` and `0x5BF6`; pairing requires the same normalized manufacturer and exact non-empty text serial fingerprint.
- Agents advertise and discover each other through mDNS on the trusted private LAN and select exactly one compatible opposite-platform peer.
- Peer traffic uses an authenticated Noise XX session. The local static key and pinned peer trust are protected with Windows DPAPI or macOS Keychain. A changed peer key fails closed.
- The edge gesture uses the approved modifier, corner guard, outward-motion threshold, intent window, release-to-commit rule, cancellation, and cooldown.
- Preview updates are coalesced. A transparent, non-activating GPUI popup highlights the shared edge and mapped horizontal position. Native window flags make it click-through on Windows and macOS.
- The destination places its cursor at the mapped boundary and acknowledges preparation before the source performs one guarded KVM switch.
- Native input adapters provide global pointer observation, Escape cancellation, and a non-repeating global shortcut that fires only after the full chord is released.
- GUI, tray, shortcut, and edge commits reuse the existing read-before-write KVM core. There is no automatic retry after an uncertain outcome.
- Copy diagnostics produces a privacy-filtered Markdown summary without computer names, raw EDID serials, peer keys, backend paths, or raw error paths.

## Validation completed on Windows

- `cargo check --all-features --bin monitor-kvm-gui`
- `cargo test --all-features`: 46 passed, 0 failed
- Live GUI startup against the connected DualUp
- Native Windows window-state check: visible, unminimized, responding, normal activating styles
- Real hardware probe detected `LG SDQHD`, product `0x5BF5`, the current `usb-b` upstream, the input observer, global shortcut registration, and KVM control

The current screen-capture automation cannot capture GPUI's DirectComposition content reliably. An earlier build of the same main-window layout was visually inspected; the current build's native window state and process health were checked separately.

## Required before v1 release

- Compile, launch, and validate the current code on the target Mac. The Windows host cannot fully cross-check the macOS target because a local Apple-target C compiler is unavailable to build a transitive dependency.
- Run a real two-agent Mac–Windows session and complete both top/bottom arrangements, pointer mapping across different scaling settings, cancellation paths, shortcut behavior, and at least 200 alternating hardware handoffs.
- Validate macOS Input Monitoring/Accessibility and local-network permission denial and recovery, plus Windows firewall denial and recovery.
- Add dedicated permission guidance and direct open-settings actions.
- Add shortcut and modifier editing UI with conflict-safe re-registration.
- Add a confirmed **Reset paired computer** action and a bounded local diagnostic event log.
- Exercise sleep, wake, network changes, peer restart, and application upgrade while preserving settings and peer trust.
- Validate launch-at-login registration and the transparent preview popup on macOS.
- Complete packaging, signing/notarization, installation, and release artifact work.

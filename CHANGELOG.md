# Changelog

All notable changes to this project will be documented in this file. The
format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project intends to use semantic versioning after its first tag.

## [Unreleased]

- Configure the LG DualUp USB handoff in a macOS or Windows settings window.
- Discover the peer on the LAN, pair by PIN, and drag it onto a local display edge.
- Switch USB with an optional modifier and place the pointer on the receiving screen. Video inputs stay as configured.
- Keep switching after the window closes. Reopen settings from the macOS Dock or Windows tray.
- Remove the CLI, macOS menu bar entry, and legacy Linux DDC transport.

## Earlier CLI prototype (untagged)

### Added

- Initial safety-focused CLI for the LG DualUp 28MQ780 independent USB KVM.
- Linux DDC/CI transport using the native `ddc-hi` `i2c-dev` backend.
- macOS LG HID transport using shared-device mode and exact interface matching.
- Windows DDC/CI transport using the native Monitor Configuration API and
  exact EDID hardware-ID matching.
- `list`, `status`, `switch`, `toggle`, `doctor`, and profile inspection
  commands.
- Stable JSON schema version 1 and stable runtime error codes.
- Optional exact device selectors and user-defined target aliases.
- Embedded, audited profile schema with room for ordered future actions.
- Ubuntu, macOS, and Windows CI for formatting, linting, tests, release builds,
  and dependency license checks.

### Safety

- Read-before-write switching, no-op detection, one Set request at most, no
  retries, and no write-after-read-failure behavior.
- Strict validation of LG HID request and response framing.
- Explicit handling of IOKit's `kIOReturnNotResponding` after the Set payload
  as the expected macOS USB-upstream disconnect.

### Validated

- Production CLI hardware switching on Pop!_OS 24.04, Apple Silicon macOS 27
  developer beta 6, and Windows 11 Pro 26H1 with an LG DualUp 28MQ780 in PBP
  mode.

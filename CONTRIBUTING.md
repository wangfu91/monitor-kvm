# Contributing to monitor-kvm

This personal project targets the LG DualUp 28MQ780 on macOS and Windows. Please discuss additional hardware or platform support before submitting an implementation.

## License and sign-off

Contributions are licensed under `GPL-3.0-only`. This project does not require
a copyright-assignment or proprietary-relicensing CLA. Commits should include
a Developer Certificate of Origin sign-off:

```sh
git commit -s
```

By signing off, you certify the contribution under the
[Developer Certificate of Origin 1.1](https://developercertificate.org/).

## Monitor profiles

Profile changes need reproducible hardware evidence. Please include:

- Exact monitor model, firmware if visible, operating system, and connection
  topology.
- Read-only enumeration identifiers such as EDID, USB VID/PID, HID usage, and
  product string. Redact personal serial numbers.
- Captured Get response validation and a narrowly controlled Set test with a
  documented recovery path.
- Tests for target mappings, packet fixtures, malformed replies, and the rule
  that a failed read never causes a write.

Do not add generic raw VCP writes, scan unknown values, or infer mappings from
another monitor model. Any action that can disconnect input must be bounded to
one request and must not retry.

## Local checks

Run these checks on macOS or Windows:

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
cargo build --locked --bin monitor-kvm-gui
cargo deny check licenses
```

Hardware writes are never part of automated tests. Check the detected hardware, USB upstream and peer status in the GUI, and obtain explicit consent before a manual switching test.

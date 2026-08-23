// SPDX-License-Identifier: GPL-3.0-only

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn main() {
    monitor_kvm::gui::run();
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn main() {
    eprintln!("monitor-kvm GUI v1 currently supports only macOS and Windows");
}

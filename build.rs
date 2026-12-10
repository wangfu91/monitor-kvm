// SPDX-License-Identifier: GPL-3.0-only

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var_os("CARGO_FEATURE_GUI").is_some()
    {
        println!("cargo:rerun-if-changed=assets/windows.rc");
        println!("cargo:rerun-if-changed=assets/MonitorKVM.ico");
        embed_resource::compile_for(
            "assets/windows.rc",
            ["monitor-kvm-gui"],
            embed_resource::NONE,
        )
        .manifest_required()
        .expect("embed the MonitorKVM application icon");
    }
}

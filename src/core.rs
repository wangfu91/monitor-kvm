// SPDX-License-Identifier: GPL-3.0-only

use serde::Serialize;

use crate::{
    config::Config,
    error::{AppError, Result},
    profile::MonitorProfile,
};

#[derive(Debug, Clone, Serialize)]
pub struct VcpReading {
    pub code: u8,
    pub maximum: u16,
    pub current: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct KvmState {
    pub target: String,
    pub value: u16,
    pub maximum: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct WriteReceipt {
    pub disconnect_expected: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwitchOutcome {
    pub previous: String,
    pub target: String,
    pub changed: bool,
    pub request_sent: bool,
    pub disconnect_expected: bool,
}

pub trait KvmDevice {
    fn read_vcp(&mut self, code: u8) -> Result<VcpReading>;
    fn write_vcp_once(&mut self, code: u8, value: u16) -> Result<WriteReceipt>;
}

pub fn validate_aliases(config: &Config, profile: &MonitorProfile) -> Result<()> {
    for (alias, physical) in &config.aliases {
        let normalized = alias.to_ascii_lowercase();
        if alias != &normalized
            || alias.is_empty()
            || !alias
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(AppError::ConfigInvalid(format!(
                "alias {alias:?} must be lowercase ASCII letters, digits, '-' or '_'"
            )));
        }
        if profile.targets.contains_key(alias) {
            return Err(AppError::ConfigInvalid(format!(
                "alias {alias:?} conflicts with a physical target"
            )));
        }
        if !profile.targets.contains_key(physical) {
            return Err(AppError::ConfigInvalid(format!(
                "alias {alias:?} points to unknown target {physical:?}"
            )));
        }
    }
    Ok(())
}

pub fn resolve_target<'a>(
    requested: &str,
    config: &'a Config,
    profile: &'a MonitorProfile,
) -> Result<&'a str> {
    validate_aliases(config, profile)?;
    let requested = requested.to_ascii_lowercase();
    if let Some((name, _)) = profile.targets.get_key_value(&requested) {
        return Ok(name);
    }
    config
        .aliases
        .get(&requested)
        .map(String::as_str)
        .ok_or_else(|| {
            AppError::ConfigInvalid(format!(
                "unknown target {requested:?}; use usb-b, usb-c, or a configured alias"
            ))
        })
}

pub fn read_state(device: &mut dyn KvmDevice, profile: &MonitorProfile) -> Result<KvmState> {
    let operation = profile.usb_operation();
    let reading = device.read_vcp(operation.code)?;
    if reading.code != operation.code {
        return Err(AppError::Protocol(format!(
            "response feature is 0x{:02x}, expected 0x{:02x}",
            reading.code, operation.code
        )));
    }
    if reading.maximum != 1 {
        return Err(AppError::Protocol(format!(
            "VCP 0x{:02x} maximum is {}, expected 1",
            reading.code, reading.maximum
        )));
    }
    let target = profile.target_for_value(reading.current)?;
    Ok(KvmState {
        target: target.into(),
        value: reading.current,
        maximum: reading.maximum,
    })
}

pub fn switch(
    device: &mut dyn KvmDevice,
    profile: &MonitorProfile,
    target: &str,
) -> Result<SwitchOutcome> {
    let current = read_state(device, profile)?;
    switch_from_state(device, profile, current, target)
}

pub(crate) fn switch_from_state(
    device: &mut dyn KvmDevice,
    profile: &MonitorProfile,
    current: KvmState,
    target: &str,
) -> Result<SwitchOutcome> {
    if current.target == target {
        return Ok(SwitchOutcome {
            previous: current.target.clone(),
            target: current.target,
            changed: false,
            request_sent: false,
            disconnect_expected: false,
        });
    }

    let operation = profile.usb_operation();
    let value = profile.value_for_target(target)?;
    let receipt = device.write_vcp_once(operation.code, value)?;
    Ok(SwitchOutcome {
        previous: current.target,
        target: target.into(),
        changed: true,
        request_sent: true,
        disconnect_expected: receipt.disconnect_expected,
    })
}

pub fn toggle(device: &mut dyn KvmDevice, profile: &MonitorProfile) -> Result<SwitchOutcome> {
    let current = read_state(device, profile)?;
    let target = profile.other_target(&current.target)?;
    let operation = profile.usb_operation();
    let value = profile.value_for_target(target)?;
    let receipt = device.write_vcp_once(operation.code, value)?;
    Ok(SwitchOutcome {
        previous: current.target,
        target: target.into(),
        changed: true,
        request_sent: true,
        disconnect_expected: receipt.disconnect_expected,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::profile::built_in_profiles;

    struct MockDevice {
        read: Result<VcpReading>,
        writes: Vec<(u8, u16)>,
        fail_write: bool,
    }

    impl MockDevice {
        fn at(value: u16) -> Self {
            Self {
                read: Ok(VcpReading {
                    code: 0x55,
                    maximum: 1,
                    current: value,
                }),
                writes: Vec::new(),
                fail_write: false,
            }
        }
    }

    impl KvmDevice for MockDevice {
        fn read_vcp(&mut self, _code: u8) -> Result<VcpReading> {
            self.read
                .as_ref()
                .map(Clone::clone)
                .map_err(|error| AppError::Transport(error.to_string()))
        }

        fn write_vcp_once(&mut self, code: u8, value: u16) -> Result<WriteReceipt> {
            self.writes.push((code, value));
            if self.fail_write {
                return Err(AppError::Transport("write failed".into()));
            }
            Ok(WriteReceipt {
                disconnect_expected: true,
            })
        }
    }

    fn profile() -> MonitorProfile {
        built_in_profiles().unwrap().remove(0)
    }

    #[test]
    fn switch_is_noop_at_target() {
        let mut device = MockDevice::at(1);
        let outcome = switch(&mut device, &profile(), "usb-c").unwrap();
        assert!(!outcome.changed);
        assert!(device.writes.is_empty());
    }

    #[test]
    fn switch_writes_exactly_once() {
        let mut device = MockDevice::at(0);
        let outcome = switch(&mut device, &profile(), "usb-c").unwrap();
        assert!(outcome.changed);
        assert_eq!(device.writes, [(0x55, 1)]);
    }

    #[test]
    fn toggle_reads_then_writes_other_target_once() {
        let mut device = MockDevice::at(1);
        let outcome = toggle(&mut device, &profile()).unwrap();
        assert_eq!(outcome.target, "usb-b");
        assert_eq!(device.writes, [(0x55, 0)]);
    }

    #[test]
    fn failed_read_never_writes() {
        let mut device = MockDevice {
            read: Err(AppError::Transport("read failed".into())),
            writes: Vec::new(),
            fail_write: false,
        };
        assert!(switch(&mut device, &profile(), "usb-c").is_err());
        assert!(device.writes.is_empty());
    }

    #[test]
    fn failed_write_is_attempted_exactly_once() {
        let mut device = MockDevice {
            fail_write: true,
            ..MockDevice::at(0)
        };
        assert!(switch(&mut device, &profile(), "usb-c").is_err());
        assert_eq!(device.writes, [(0x55, 1)]);
    }

    #[test]
    fn resolves_physical_targets_and_aliases() {
        let config = Config {
            aliases: BTreeMap::from([
                ("mac".into(), "usb-c".into()),
                ("linux".into(), "usb-b".into()),
                ("windows".into(), "usb-b".into()),
            ]),
            ..Config::default()
        };
        let profile = profile();
        assert_eq!(resolve_target("USB-C", &config, &profile).unwrap(), "usb-c");
        assert_eq!(resolve_target("mac", &config, &profile).unwrap(), "usb-c");
        assert_eq!(
            resolve_target("windows", &config, &profile).unwrap(),
            "usb-b"
        );
    }

    #[test]
    fn rejects_alias_that_shadows_physical_target() {
        let mut config = Config::default();
        config.aliases.insert("usb-c".into(), "usb-b".into());
        assert!(validate_aliases(&config, &profile()).is_err());
    }
}

// SPDX-License-Identifier: GPL-3.0-only

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

const DUALUP_PROFILE: &str = include_str!("../profiles/lg-dualup-28mq780.toml");
const PROFILE_ID: &str = "lg-dualup-28mq780";
const USB_OPERATION: &str = "usb-upstream";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MonitorProfile {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    #[serde(rename = "match")]
    pub matchers: Matchers,
    pub operations: BTreeMap<String, Operation>,
    pub targets: BTreeMap<String, Target>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Matchers {
    pub linux: LinuxMatcher,
    pub macos: MacMatcher,
    pub windows: WindowsMatcher,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxMatcher {
    pub manufacturer_id: String,
    pub product_code: u16,
    pub model_name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MacMatcher {
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub product: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WindowsMatcher {
    pub hardware_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    pub kind: String,
    pub code: u8,
    pub allowed_values: Vec<u16>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub operation: String,
    pub value: u16,
}

impl MonitorProfile {
    pub fn usb_operation(&self) -> &Operation {
        &self.operations[USB_OPERATION]
    }

    pub fn value_for_target(&self, target: &str) -> Result<u16> {
        let target = self.targets.get(target).ok_or_else(|| {
            AppError::ConfigInvalid(format!("profile {} has no target {target:?}", self.id))
        })?;
        Ok(target.actions[0].value)
    }

    pub fn target_for_value(&self, value: u16) -> Result<&str> {
        self.targets
            .iter()
            .find(|(_, target)| target.actions[0].value == value)
            .map(|(name, _)| name.as_str())
            .ok_or_else(|| {
                AppError::UnknownState(format!(
                    "profile {} does not define VCP value {value}",
                    self.id
                ))
            })
    }

    pub fn other_target(&self, current: &str) -> Result<&str> {
        match current {
            "usb-b" => Ok("usb-c"),
            "usb-c" => Ok("usb-b"),
            _ => Err(AppError::UnknownState(format!(
                "cannot toggle unknown target {current:?}"
            ))),
        }
    }

    #[cfg(any(test, target_os = "linux"))]
    pub fn matches_linux(
        &self,
        manufacturer_id: Option<&str>,
        product_code: Option<u16>,
        model_name: Option<&str>,
    ) -> bool {
        manufacturer_id == Some(self.matchers.linux.manufacturer_id.as_str())
            && product_code == Some(self.matchers.linux.product_code)
            && model_name == Some(self.matchers.linux.model_name.as_str())
    }

    #[cfg(any(
        test,
        target_os = "macos",
        all(target_os = "windows", feature = "edge")
    ))]
    pub fn matches_lg_hid(
        &self,
        vendor_id: u16,
        product_id: u16,
        usage_page: u16,
        usage: u16,
        product: Option<&str>,
    ) -> bool {
        let matcher = &self.matchers.macos;
        vendor_id == matcher.vendor_id
            && product_id == matcher.product_id
            && usage_page == matcher.usage_page
            && usage == matcher.usage
            && product == Some(matcher.product.as_str())
    }

    #[cfg(any(test, target_os = "windows"))]
    pub fn matches_windows(&self, hardware_id: Option<&str>) -> bool {
        hardware_id.is_some_and(|hardware_id| {
            hardware_id.eq_ignore_ascii_case(&self.matchers.windows.hardware_id)
        })
    }
}

pub fn built_in_profiles() -> Result<Vec<MonitorProfile>> {
    let profile: MonitorProfile = toml::from_str(DUALUP_PROFILE).map_err(|error| {
        AppError::ConfigInvalid(format!("built-in profile could not be parsed: {error}"))
    })?;
    validate(&profile)?;
    Ok(vec![profile])
}

pub fn select<'a>(profiles: &'a [MonitorProfile], id: Option<&str>) -> Result<&'a MonitorProfile> {
    let id = id.unwrap_or(PROFILE_ID);
    profiles
        .iter()
        .find(|profile| profile.id == id)
        .ok_or_else(|| AppError::ProfileNotFound(id.into()))
}

pub fn validate(profile: &MonitorProfile) -> Result<()> {
    if profile.schema_version != 1 {
        return Err(AppError::ConfigInvalid(format!(
            "profile {} uses unsupported schema version {}",
            profile.id, profile.schema_version
        )));
    }
    if profile.id != PROFILE_ID {
        return Err(AppError::ConfigInvalid(format!(
            "v0.1 only accepts the audited profile {PROFILE_ID}"
        )));
    }
    let operation = profile.operations.get(USB_OPERATION).ok_or_else(|| {
        AppError::ConfigInvalid(format!("profile {} lacks {USB_OPERATION}", profile.id))
    })?;
    if profile.operations.len() != 1
        || operation.kind != "vcp"
        || operation.code != 0x55
        || operation.allowed_values != [0, 1]
    {
        return Err(AppError::ConfigInvalid(
            "v0.1 profile must expose only VCP 0x55 with values 0 and 1".into(),
        ));
    }
    let expected = BTreeSet::from(["usb-b", "usb-c"]);
    let actual: BTreeSet<_> = profile.targets.keys().map(String::as_str).collect();
    if actual != expected {
        return Err(AppError::ConfigInvalid(
            "v0.1 profile must define exactly usb-b and usb-c".into(),
        ));
    }
    for (name, target) in &profile.targets {
        if target.actions.len() != 1
            || target.actions[0].operation != USB_OPERATION
            || !operation.allowed_values.contains(&target.actions[0].value)
        {
            return Err(AppError::ConfigInvalid(format!(
                "target {name} must contain one audited usb-upstream action"
            )));
        }
    }
    if profile.value_for_target("usb-b")? != 0 || profile.value_for_target("usb-c")? != 1 {
        return Err(AppError::ConfigInvalid(
            "v0.1 requires usb-b=0 and usb-c=1".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_profile_is_audited() {
        let profile = built_in_profiles().unwrap().remove(0);
        assert_eq!(profile.usb_operation().code, 0x55);
        assert_eq!(profile.value_for_target("usb-b").unwrap(), 0);
        assert_eq!(profile.value_for_target("usb-c").unwrap(), 1);
    }

    #[test]
    fn matches_known_dualup_identifiers() {
        let profile = built_in_profiles().unwrap().remove(0);
        assert!(profile.matches_linux(Some("GSM"), Some(0x5bf5), Some("LG SDQHD")));
        assert!(profile.matches_lg_hid(
            0x043e,
            0x9a39,
            0xff00,
            0x0001,
            Some("LG Monitor Controls")
        ));
        assert!(profile.matches_windows(Some("GSM5BF5")));
    }

    #[test]
    fn rejects_unknown_target() {
        let profile = built_in_profiles().unwrap().remove(0);
        assert!(profile.value_for_target("random").is_err());
    }
}

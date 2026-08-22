// SPDX-License-Identifier: GPL-3.0-only

use std::{collections::BTreeMap, fs, path::PathBuf};

use directories::ProjectDirs;
use serde::Deserialize;

use crate::error::{AppError, Result};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub profile: Option<String>,
    #[serde(default)]
    pub device: DeviceSelector,
    #[serde(default)]
    pub aliases: BTreeMap<String, String>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceSelector {
    pub serial: Option<String>,
    pub backend_id: Option<String>,
}

pub fn default_path() -> Result<PathBuf> {
    let dirs = ProjectDirs::from("", "", "monitor-kvm").ok_or_else(|| {
        AppError::ConfigInvalid("could not determine the platform configuration directory".into())
    })?;
    Ok(dirs.config_dir().join("config.toml"))
}

pub fn load(override_path: Option<PathBuf>) -> Result<(Config, PathBuf)> {
    let explicit = override_path.is_some();
    let path = override_path.map_or_else(default_path, Ok)?;
    if !path.exists() {
        if explicit {
            return Err(AppError::ConfigInvalid(format!(
                "{} does not exist",
                path.display()
            )));
        }
        return Ok((Config::default(), path));
    }

    let raw = fs::read_to_string(&path).map_err(|error| {
        AppError::ConfigInvalid(format!("could not read {}: {error}", path.display()))
    })?;
    let config: Config = toml::from_str(&raw).map_err(|error| {
        AppError::ConfigInvalid(format!("could not parse {}: {error}", path.display()))
    })?;
    Ok((config, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_configuration() {
        let parsed: Config = toml::from_str(
            r#"
                profile = "lg-dualup-28mq780"
                [device]
                serial = "abc"
                [aliases]
                mac = "usb-c"
                linux = "usb-b"
                windows = "usb-b"
               "#,
        )
        .unwrap();
        assert_eq!(parsed.profile.as_deref(), Some("lg-dualup-28mq780"));
        assert_eq!(parsed.device.serial.as_deref(), Some("abc"));
        assert_eq!(parsed.aliases["mac"], "usb-c");
        assert_eq!(parsed.aliases["windows"], "usb-b");
    }

    #[test]
    fn rejects_unknown_configuration_keys() {
        let error = toml::from_str::<Config>("surprise = true").unwrap_err();
        assert!(error.to_string().contains("unknown field"));
    }
}

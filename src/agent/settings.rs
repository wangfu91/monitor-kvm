// SPDX-License-Identifier: GPL-3.0-only

use std::{fs, path::PathBuf};

use crate::error::{AppError, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

pub const GUI_SETTINGS_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PicturePosition {
    Top,
    Bottom,
    Left,
    Right,
}

impl PicturePosition {
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffModifier {
    None,
    Control,
    AltOption,
    Shift,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    pub control: bool,
    pub alt_option: bool,
    pub shift: bool,
    pub key: String,
}

impl Default for Shortcut {
    fn default() -> Self {
        Self {
            control: true,
            alt_option: true,
            shift: false,
            key: "k".into(),
        }
    }
}

impl Shortcut {
    pub fn validate_key(&self) -> Result<()> {
        if self.key.len() != 1 || !self.key.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
            return Err(AppError::ConfigInvalid(
                "GUI shortcut key must be one ASCII letter or digit".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuiSettings {
    pub schema_version: u32,
    #[serde(default)]
    pub layout_revision: (u64, u8),
    #[serde(default)]
    pub display_id: Option<String>,
    pub local_position: Option<PicturePosition>,
    pub edge_enabled: bool,
    pub edge_paused: bool,
    pub handoff_modifier: HandoffModifier,
    pub shortcut: Shortcut,
    pub launch_at_login: bool,
}

impl Default for GuiSettings {
    fn default() -> Self {
        Self {
            schema_version: GUI_SETTINGS_SCHEMA_VERSION,
            display_id: None,
            layout_revision: (0, 0),
            local_position: None,
            edge_enabled: true,
            edge_paused: false,
            handoff_modifier: HandoffModifier::Control,
            shortcut: Shortcut::default(),
            launch_at_login: true,
        }
    }
}

impl GuiSettings {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != GUI_SETTINGS_SCHEMA_VERSION {
            return Err(AppError::ConfigInvalid(format!(
                "unsupported GUI settings schema version {}",
                self.schema_version
            )));
        }
        self.shortcut.validate_key()?;
        if !(self.shortcut.control || self.shortcut.alt_option || self.shortcut.shift) {
            return Err(AppError::ConfigInvalid(
                "GUI shortcut must include at least one modifier".into(),
            ));
        }
        Ok(())
    }

    pub fn swap_position(&mut self) {
        self.local_position = self.local_position.map(PicturePosition::opposite);
    }
}

pub fn default_path() -> Result<PathBuf> {
    let dirs = ProjectDirs::from("", "", "monitor-kvm").ok_or_else(|| {
        AppError::ConfigInvalid("could not determine the platform configuration directory".into())
    })?;
    Ok(dirs.config_dir().join("gui.toml"))
}

pub fn load() -> Result<(GuiSettings, PathBuf)> {
    let path = default_path()?;
    if !path.exists() {
        return Ok((GuiSettings::default(), path));
    }
    let raw = fs::read_to_string(&path).map_err(|error| {
        AppError::ConfigInvalid(format!("could not read {}: {error}", path.display()))
    })?;
    let settings: GuiSettings = toml::from_str(&raw).map_err(|error| {
        AppError::ConfigInvalid(format!("could not parse {}: {error}", path.display()))
    })?;
    settings.validate()?;
    Ok((settings, path))
}

pub fn save(settings: &GuiSettings, path: &std::path::Path) -> Result<()> {
    settings.validate()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            AppError::ConfigInvalid(format!(
                "could not create settings directory {}: {error}",
                parent.display()
            ))
        })?;
    }
    let raw = toml::to_string_pretty(settings).map_err(|error| {
        AppError::ConfigInvalid(format!("could not serialize GUI settings: {error}"))
    })?;
    fs::write(path, raw).map_err(|error| {
        AppError::ConfigInvalid(format!("could not write {}: {error}", path.display()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_approved_v1_controls() {
        let settings = GuiSettings::default();
        assert!(settings.edge_enabled);
        assert!(settings.launch_at_login);
        assert_eq!(settings.handoff_modifier, HandoffModifier::Control);
        assert_eq!(settings.shortcut, Shortcut::default());
    }

    #[test]
    fn swapping_position_never_changes_other_settings() {
        let mut settings = GuiSettings {
            local_position: Some(PicturePosition::Top),
            ..GuiSettings::default()
        };
        settings.swap_position();
        assert_eq!(settings.local_position, Some(PicturePosition::Bottom));
        assert!(settings.edge_enabled);
    }

    #[test]
    fn requires_a_modified_single_key_shortcut() {
        let mut settings = GuiSettings::default();
        settings.shortcut.key = "F12".into();
        assert!(settings.validate().is_err());
        settings.shortcut.key = "k".into();
        settings.shortcut.control = false;
        settings.shortcut.alt_option = false;
        assert!(settings.validate().is_err());
    }
}

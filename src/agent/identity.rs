// SPDX-License-Identifier: GPL-3.0-only

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub const DUALUP_MANUFACTURER: &str = "GSM";
pub const DUALUP_PRODUCT_CODES: [u16; 2] = [0x5bf5, 0x5bf6];
const FINGERPRINT_DOMAIN: &[u8] = b"monitor-kvm/display-fingerprint/v1\0";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl LogicalBounds {
    pub fn normalized_x(self, pointer_x: f64) -> f64 {
        if self.width <= 0.0 {
            return 0.5;
        }
        ((pointer_x - self.x) / self.width).clamp(0.0, 1.0)
    }

    pub fn map_x(self, normalized_x: f64, corner_guard: f64) -> f64 {
        let guard = corner_guard.clamp(0.0, self.width / 2.0);
        (self.x + normalized_x.clamp(0.0, 1.0) * self.width)
            .clamp(self.x + guard, self.x + self.width - guard)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdidFields {
    pub manufacturer: String,
    pub manufacturer_raw: u16,
    pub product_code: u16,
    pub numeric_serial: Option<u32>,
    pub model_name: Option<String>,
    pub text_serial: Option<String>,
    pub native_size: PixelSize,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum EdidError {
    #[error("invalid base EDID header")]
    Header,
    #[error("invalid base EDID checksum")]
    Checksum,
    #[error("invalid EDID manufacturer code")]
    Manufacturer,
    #[error("EDID has no usable preferred timing")]
    PreferredTiming,
}

pub fn parse_edid_fields(edid: &[u8]) -> Result<EdidFields, EdidError> {
    if edid.len() < 128 || edid[..8] != [0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00] {
        return Err(EdidError::Header);
    }
    if edid[..128]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte))
        != 0
    {
        return Err(EdidError::Checksum);
    }

    let manufacturer_raw = u16::from_be_bytes([edid[8], edid[9]]);
    let letters = [
        ((manufacturer_raw >> 10) & 0x1f) as u8,
        ((manufacturer_raw >> 5) & 0x1f) as u8,
        (manufacturer_raw & 0x1f) as u8,
    ];
    if letters.iter().any(|value| !(1..=26).contains(value)) {
        return Err(EdidError::Manufacturer);
    }
    let manufacturer = letters
        .into_iter()
        .map(|value| char::from(b'A' + value - 1))
        .collect();

    let timing = &edid[54..72];
    let width = u32::from(timing[2]) | (u32::from(timing[4] & 0xf0) << 4);
    let height = u32::from(timing[5]) | (u32::from(timing[7] & 0xf0) << 4);
    if width == 0 || height == 0 {
        return Err(EdidError::PreferredTiming);
    }

    let numeric_serial = u32::from_le_bytes([edid[12], edid[13], edid[14], edid[15]]);
    Ok(EdidFields {
        manufacturer,
        manufacturer_raw,
        product_code: u16::from_le_bytes([edid[10], edid[11]]),
        numeric_serial: (numeric_serial != 0).then_some(numeric_serial),
        model_name: descriptor_text(edid, 0xfc),
        text_serial: descriptor_text(edid, 0xff),
        native_size: PixelSize { width, height },
    })
}

fn descriptor_text(edid: &[u8], tag: u8) -> Option<String> {
    for descriptor in edid[54..126].as_chunks::<18>().0 {
        if descriptor[..5] == [0, 0, 0, tag, 0] {
            let text = descriptor[5..18]
                .iter()
                .copied()
                .take_while(|byte| *byte != 0)
                .map(char::from)
                .collect::<String>();
            let text = text.trim_matches(|character: char| {
                character == '\0' || character.is_ascii_whitespace()
            });
            return (!text.is_empty()).then(|| text.to_owned());
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DisplayIdentity {
    pub display_id: String,
    pub manufacturer: String,
    pub product_code: u16,
    pub model_name: Option<String>,
    pub text_serial: Option<String>,
    pub numeric_serial: Option<u32>,
    pub logical_bounds: LogicalBounds,
    pub native_size: PixelSize,
    pub online: bool,
    pub active: bool,
    pub built_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MonitorFingerprint(String);

impl MonitorFingerprint {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedMonitorIdentity {
    pub manufacturer: String,
    pub text_serial: String,
    pub product_code: u16,
    pub fingerprint: MonitorFingerprint,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum IdentityError {
    #[error("display is not online and active")]
    Inactive,
    #[error("built-in displays cannot identify the DualUp")]
    BuiltIn,
    #[error("unsupported display manufacturer {0:?}")]
    Manufacturer(String),
    #[error("unsupported DualUp product code 0x{0:04x}")]
    ProductCode(u16),
    #[error("display has no usable text EDID serial")]
    MissingTextSerial,
}

impl DisplayIdentity {
    pub fn normalized_monitor_identity(&self) -> Result<NormalizedMonitorIdentity, IdentityError> {
        if !self.online || !self.active {
            return Err(IdentityError::Inactive);
        }
        if self.built_in {
            return Err(IdentityError::BuiltIn);
        }

        let manufacturer = self.manufacturer.trim().to_ascii_uppercase();
        if manufacturer != DUALUP_MANUFACTURER {
            return Err(IdentityError::Manufacturer(manufacturer));
        }
        if !DUALUP_PRODUCT_CODES.contains(&self.product_code) {
            return Err(IdentityError::ProductCode(self.product_code));
        }

        let text_serial = self
            .text_serial
            .as_deref()
            .map(|serial| {
                serial.trim_matches(|character: char| {
                    character == '\0' || character.is_ascii_whitespace()
                })
            })
            .filter(|serial| !serial.is_empty())
            .ok_or(IdentityError::MissingTextSerial)?
            .to_owned();

        let mut hasher = Sha256::new();
        hasher.update(FINGERPRINT_DOMAIN);
        hasher.update(manufacturer.as_bytes());
        hasher.update([0]);
        hasher.update(text_serial.as_bytes());
        let fingerprint = MonitorFingerprint(hex::encode(hasher.finalize()));

        Ok(NormalizedMonitorIdentity {
            manufacturer,
            text_serial,
            product_code: self.product_code,
            fingerprint,
        })
    }

    pub fn corroborates_vertical_pbp(&self) -> bool {
        self.native_size
            == (PixelSize {
                width: 2560,
                height: 1440,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dualup(product_code: u16, serial: Option<&str>) -> DisplayIdentity {
        DisplayIdentity {
            display_id: format!("GSM{product_code:04X}"),
            manufacturer: "gsm".into(),
            product_code,
            model_name: Some("LG SDQHD".into()),
            text_serial: serial.map(str::to_owned),
            numeric_serial: None,
            logical_bounds: LogicalBounds {
                x: 0.0,
                y: 0.0,
                width: 2560.0,
                height: 1440.0,
            },
            native_size: PixelSize {
                width: 2560,
                height: 1440,
            },
            online: true,
            active: true,
            built_in: false,
        }
    }

    #[test]
    fn validated_product_variants_share_fingerprint() {
        let windows = dualup(0x5bf5, Some("serial-123"));
        let macos = dualup(0x5bf6, Some("serial-123\n"));

        let windows = windows.normalized_monitor_identity().unwrap();
        let macos = macos.normalized_monitor_identity().unwrap();

        assert_eq!(windows.fingerprint, macos.fingerprint);
        assert_ne!(windows.product_code, macos.product_code);
    }

    #[test]
    fn missing_serial_never_produces_fingerprint() {
        assert_eq!(
            dualup(0x5bf5, Some("  \0\n"))
                .normalized_monitor_identity()
                .unwrap_err(),
            IdentityError::MissingTextSerial
        );
    }

    #[test]
    fn maps_pointer_position_across_different_logical_widths() {
        let source = LogicalBounds {
            x: 100.0,
            y: 0.0,
            width: 2000.0,
            height: 1000.0,
        };
        let destination = LogicalBounds {
            x: -1200.0,
            y: 0.0,
            width: 1200.0,
            height: 800.0,
        };

        let normalized = source.normalized_x(1600.0);
        assert_eq!(normalized, 0.75);
        assert_eq!(destination.map_x(normalized, 24.0), -300.0);
    }
}

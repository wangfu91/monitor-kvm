// SPDX-License-Identifier: GPL-3.0-only

use std::{io::Cursor, process::Command};

use core_graphics::display::CGDisplay;
use plist::Value;

use crate::{
    agent::identity::{DisplayIdentity, LogicalBounds, parse_edid_fields},
    error::{AppError, Result},
};

const IOREG: &str = "/usr/sbin/ioreg";

pub fn probe_displays() -> Result<Vec<DisplayIdentity>> {
    let edids = read_display_edids()?;
    let display_ids = CGDisplay::active_displays().map_err(|error| {
        AppError::Transport(format!("query active CoreGraphics displays: {error:?}"))
    })?;
    let mut displays = Vec::new();

    for display_id in display_ids {
        let display = CGDisplay::new(display_id);
        let vendor = display.vendor_number() as u16;
        let product = display.model_number() as u16;
        let serial = display.serial_number();
        let matching: Vec<_> = edids
            .iter()
            .filter_map(|edid| parse_edid_fields(edid).ok())
            .filter(|fields| {
                fields.manufacturer_raw == vendor
                    && fields.product_code == product
                    && fields.numeric_serial == (serial != 0).then_some(serial)
            })
            .collect();
        let fields = match matching.as_slice() {
            [] => continue,
            [fields] => fields,
            _ => {
                return Err(AppError::DeviceAmbiguous(format!(
                    "more than one IOKit EDID maps to CoreGraphics display {display_id}"
                )));
            }
        };
        let bounds = display.bounds();
        displays.push(DisplayIdentity {
            display_id: display_id.to_string(),
            manufacturer: fields.manufacturer.clone(),
            product_code: fields.product_code,
            model_name: fields.model_name.clone(),
            text_serial: fields.text_serial.clone(),
            numeric_serial: fields.numeric_serial,
            logical_bounds: LogicalBounds {
                x: bounds.origin.x,
                y: bounds.origin.y,
                width: bounds.size.width,
                height: bounds.size.height,
            },
            native_size: fields.native_size,
            online: display.is_online(),
            active: display.is_active(),
            built_in: display.is_builtin(),
        });
    }
    Ok(displays)
}

fn read_display_edids() -> Result<Vec<Vec<u8>>> {
    let mut edids = read_ioreg(&[
        "-a",
        "-l",
        "-w",
        "0",
        "-r",
        "-c",
        "IOPortTransportStateDisplayPort",
    ])?;
    if edids.is_empty() {
        edids = read_ioreg(&["-a", "-l", "-w", "0"])?;
    }
    if edids.is_empty() {
        return Err(AppError::DeviceNotFound(
            "IOKit exposed no raw EDID properties for active displays".into(),
        ));
    }
    Ok(edids)
}

fn read_ioreg(arguments: &[&str]) -> Result<Vec<Vec<u8>>> {
    let output = Command::new(IOREG)
        .args(arguments)
        .output()
        .map_err(|error| AppError::Transport(format!("run read-only ioreg probe: {error}")))?;
    if !output.status.success() {
        return Err(AppError::Transport(format!(
            "read-only ioreg probe exited with {}",
            output.status
        )));
    }
    let root = Value::from_reader(Cursor::new(output.stdout)).map_err(|error| {
        AppError::Protocol(format!("parse ioreg property-list output: {error}"))
    })?;
    let mut edids = Vec::new();
    collect_edids(&root, &mut edids);
    edids.sort();
    edids.dedup();
    Ok(edids)
}

fn collect_edids(value: &Value, edids: &mut Vec<Vec<u8>>) {
    match value {
        Value::Array(values) => {
            for value in values {
                collect_edids(value, edids);
            }
        }
        Value::Dictionary(dictionary) => {
            for (key, value) in dictionary {
                if key.eq_ignore_ascii_case("EDID")
                    && let Some(bytes) = value.as_data()
                    && bytes.len() >= 128
                {
                    edids.push(bytes.to_vec());
                }
                collect_edids(value, edids);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use plist::Dictionary;

    use super::*;

    #[test]
    fn recursively_finds_and_deduplicates_edid_data() {
        let bytes = vec![7_u8; 128];
        let mut child = Dictionary::new();
        child.insert("EDID".into(), Value::Data(bytes.clone()));
        let root = Value::Array(vec![
            Value::Dictionary(child.clone()),
            Value::Dictionary(child),
        ]);
        let mut edids = Vec::new();
        collect_edids(&root, &mut edids);
        edids.sort();
        edids.dedup();
        assert_eq!(edids, [bytes]);
    }
}

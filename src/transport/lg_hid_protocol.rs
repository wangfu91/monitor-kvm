// SPDX-License-Identifier: GPL-3.0-only

use crate::{
    core::VcpReading,
    error::{AppError, Result},
};

pub const REPORT_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionFrames {
    pub submit: Vec<u8>,
    pub request_reply: Vec<u8>,
}

fn ddc_checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0x6e, |checksum, byte| checksum ^ byte)
}

fn hid_output(payload: &[u8]) -> Result<Vec<u8>> {
    if payload.len() > REPORT_LEN {
        return Err(AppError::Protocol(
            "LG HID payload exceeds the 64-byte report".into(),
        ));
    }
    let mut report = vec![0; REPORT_LEN + 1];
    report[1..=payload.len()].copy_from_slice(payload);
    Ok(report)
}

fn transaction(body: &[u8], expected_reply_bytes: u8) -> Result<TransactionFrames> {
    let body_len = u8::try_from(body.len())
        .map_err(|_| AppError::Protocol("DDC request body is too large".into()))?;
    let mut ddc = Vec::with_capacity(body.len() + 3);
    ddc.extend_from_slice(&[0x51, 0x80 | body_len]);
    ddc.extend_from_slice(body);
    ddc.push(ddc_checksum(&ddc));

    let mut submit = vec![0x08, 0x01, 0x55, 0x03, ddc.len() as u8, 0x00, 0x03, 0x37];
    submit.extend_from_slice(&ddc);
    let request_reply = [
        0x08,
        0x02,
        0x55,
        0x04,
        expected_reply_bytes,
        0x00,
        0x0b,
        0x37,
    ];
    Ok(TransactionFrames {
        submit: hid_output(&submit)?,
        request_reply: hid_output(&request_reply)?,
    })
}

pub fn get_vcp_frames(code: u8) -> Result<TransactionFrames> {
    transaction(&[0x01, code], 0x0b)
}

pub fn set_vcp_frames(code: u8, value: u16) -> Result<TransactionFrames> {
    let [high, low] = value.to_be_bytes();
    transaction(&[0x03, code, high, low], 0x0b)
}

pub fn parse_get_vcp(report: &[u8], expected_code: u8) -> Result<VcpReading> {
    if report.len() < 15 {
        return Err(AppError::Protocol(format!(
            "short Get VCP response: {} bytes",
            report.len()
        )));
    }
    if report[4] != 0x6e {
        return Err(AppError::Protocol(format!(
            "unexpected DDC source marker 0x{:02x}",
            report[4]
        )));
    }
    let payload_len = usize::from(report[5] & 0x7f);
    if payload_len != 8 {
        return Err(AppError::Protocol(format!(
            "unexpected Get VCP payload length {payload_len}, expected 8"
        )));
    }
    let ddc_end = 6 + payload_len + 1;
    if ddc_end > report.len() {
        return Err(AppError::Protocol(format!(
            "declared DDC payload exceeds the {}-byte HID response",
            report.len()
        )));
    }
    let checksum = report[4..ddc_end]
        .iter()
        .fold(0x50, |value, byte| value ^ byte);
    if checksum != 0 {
        return Err(AppError::Protocol(format!(
            "invalid DDC response checksum (xor=0x{checksum:02x})"
        )));
    }
    if report[6] != 0x02 {
        return Err(AppError::Protocol(format!(
            "unexpected DDC opcode 0x{:02x}",
            report[6]
        )));
    }
    if report[7] != 0 {
        return Err(AppError::Protocol(format!(
            "monitor returned result code 0x{:02x}",
            report[7]
        )));
    }
    if report[8] != expected_code {
        return Err(AppError::Protocol(format!(
            "response feature is 0x{:02x}, expected 0x{expected_code:02x}",
            report[8]
        )));
    }

    let reading = VcpReading {
        code: report[8],
        maximum: u16::from_be_bytes([report[10], report[11]]),
        current: u16::from_be_bytes([report[12], report[13]]),
    };
    if reading.maximum != 1 {
        return Err(AppError::Protocol(format!(
            "VCP 0x{expected_code:02x} maximum is {}, expected 1",
            reading.maximum
        )));
    }
    if reading.current > 1 {
        return Err(AppError::UnknownState(format!(
            "VCP 0x{expected_code:02x} current value is {}, expected 0 or 1",
            reading.current
        )));
    }
    Ok(reading)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_reply() -> [u8; REPORT_LEN] {
        let mut report = [0; REPORT_LEN];
        report[..14].copy_from_slice(&[
            0x08, 0x02, 0x55, 0x04, 0x6e, 0x88, 0x02, 0x00, 0x55, 0x00, 0x00, 0x01, 0x00, 0x01,
        ]);
        report[14] = report[4..14].iter().fold(0x50, |value, byte| value ^ byte);
        report
    }

    #[test]
    fn get_frame_contains_known_checksum_and_zero_report_id() {
        let frames = get_vcp_frames(0x55).unwrap();
        assert_eq!(frames.submit.len(), 65);
        assert_eq!(frames.submit[0], 0);
        assert_eq!(frames.submit[9..14], [0x51, 0x82, 0x01, 0x55, 0xe9]);
        assert_eq!(frames.request_reply.len(), 65);
    }

    #[test]
    fn set_frame_contains_single_set_transaction() {
        let frames = set_vcp_frames(0x55, 1).unwrap();
        assert_eq!(frames.submit[9..16], [0x51, 0x84, 0x03, 0x55, 0, 1, 0xec]);
    }

    #[test]
    fn parses_verified_fixture() {
        let reading = parse_get_vcp(&valid_reply(), 0x55).unwrap();
        assert_eq!(reading.maximum, 1);
        assert_eq!(reading.current, 1);
    }

    #[test]
    fn rejects_short_and_malformed_responses() {
        assert!(parse_get_vcp(&[0; 14], 0x55).is_err());
        let mut checksum = valid_reply();
        checksum[14] ^= 1;
        assert!(parse_get_vcp(&checksum, 0x55).is_err());
        let mut opcode = valid_reply();
        opcode[6] = 3;
        opcode[14] = opcode[4..14].iter().fold(0x50, |value, byte| value ^ byte);
        assert!(parse_get_vcp(&opcode, 0x55).is_err());
        let mut result = valid_reply();
        result[7] = 1;
        result[14] = result[4..14].iter().fold(0x50, |value, byte| value ^ byte);
        assert!(parse_get_vcp(&result, 0x55).is_err());
        let mut feature = valid_reply();
        feature[8] = 0x60;
        feature[14] = feature[4..14].iter().fold(0x50, |value, byte| value ^ byte);
        assert!(parse_get_vcp(&feature, 0x55).is_err());

        let mut length = valid_reply();
        length[5] = 0x87;
        length[13] = length[4..13].iter().fold(0x50, |value, byte| value ^ byte);
        assert!(parse_get_vcp(&length, 0x55).is_err());

        let mut maximum = valid_reply();
        maximum[11] = 2;
        maximum[14] = maximum[4..14].iter().fold(0x50, |value, byte| value ^ byte);
        assert!(parse_get_vcp(&maximum, 0x55).is_err());

        let mut current = valid_reply();
        current[13] = 2;
        current[14] = current[4..14].iter().fold(0x50, |value, byte| value ^ byte);
        assert!(parse_get_vcp(&current, 0x55).is_err());
    }
}

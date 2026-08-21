// SPDX-License-Identifier: GPL-3.0-only

use serde::Serialize;
use serde_json::Value;

use crate::error::AppError;

#[derive(Debug)]
pub struct CommandOutput {
    pub command: &'static str,
    pub human: String,
    pub data: Value,
}

#[derive(Serialize)]
struct SuccessEnvelope<'a> {
    schema_version: u8,
    ok: bool,
    command: &'a str,
    data: &'a Value,
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    code: &'a str,
    message: String,
}

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    schema_version: u8,
    ok: bool,
    error: ErrorBody<'a>,
}

pub fn print_success(output: &CommandOutput, json: bool) {
    if json {
        println!(
            "{}",
            serde_json::to_string(&SuccessEnvelope {
                schema_version: 1,
                ok: true,
                command: output.command,
                data: &output.data,
            })
            .expect("serializing command output cannot fail")
        );
    } else {
        println!("{}", output.human);
    }
}

pub fn print_error(error: &AppError, json: bool) {
    if json {
        println!(
            "{}",
            serde_json::to_string(&ErrorEnvelope {
                schema_version: 1,
                ok: false,
                error: ErrorBody {
                    code: error.code(),
                    message: error.to_string(),
                },
            })
            .expect("serializing error output cannot fail")
        );
    } else {
        eprintln!("error: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AppError;

    #[test]
    fn success_envelope_has_schema_version() {
        let value = serde_json::to_value(SuccessEnvelope {
            schema_version: 1,
            ok: true,
            command: "status",
            data: &serde_json::json!({"target": "usb-c"}),
        })
        .unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["command"], "status");
    }

    #[test]
    fn stable_error_codes_are_complete() {
        let errors = [
            AppError::ConfigInvalid(String::new()),
            AppError::ProfileNotFound(String::new()),
            AppError::DeviceNotFound(String::new()),
            AppError::DeviceAmbiguous(String::new()),
            AppError::PermissionDenied(String::new()),
            AppError::Transport(String::new()),
            AppError::Protocol(String::new()),
            AppError::UnknownState(String::new()),
        ];
        assert_eq!(
            errors.map(|error| error.code()),
            [
                "config_invalid",
                "profile_not_found",
                "device_not_found",
                "device_ambiguous",
                "permission_denied",
                "transport_error",
                "protocol_error",
                "unknown_state",
            ]
        );
    }
}

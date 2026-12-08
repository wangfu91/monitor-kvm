// SPDX-License-Identifier: GPL-3.0-only

use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use serde_json::json;

use crate::{
    config::{self, Config},
    core,
    error::{AppError, Result},
    output,
    output::CommandOutput,
    profile::{self, MonitorProfile},
    transport::{self, DiagnosticNote, PlatformTransport},
};

#[derive(Debug, Parser)]
#[command(
    name = "monitor-kvm",
    version,
    about = "Control a supported monitor-integrated KVM switch"
)]
struct Cli {
    /// Read configuration from PATH instead of the platform default.
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Select a built-in monitor profile by ID.
    #[arg(long, global = true, value_name = "ID")]
    profile: Option<String>,

    /// Emit one stable JSON object on stdout.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the side-by-side USB handoff prototype.
    #[cfg(all(feature = "edge", any(target_os = "macos", target_os = "windows")))]
    #[command(subcommand)]
    Edge(crate::edge::EdgeCommand),
    /// List monitor-control devices visible to this platform backend.
    List,
    /// Read the selected monitor's current USB upstream.
    Status,
    /// Switch to a physical target or configured alias.
    Switch {
        /// Physical target (usb-b or usb-c), or a configured alias.
        target: String,
    },
    /// Switch from the current USB upstream to the other one.
    Toggle,
    /// Run read-only diagnostics suitable for sharing.
    Doctor,
    /// Inspect built-in monitor profiles.
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
}

#[derive(Debug, Subcommand)]
enum ProfileCommand {
    /// List built-in profile IDs.
    List,
    /// Show a built-in profile; defaults to the selected profile.
    Show { id: Option<String> },
}

pub fn run() -> ExitCode {
    let cli = Cli::parse();
    #[cfg(all(feature = "edge", any(target_os = "macos", target_os = "windows")))]
    if let Command::Edge(command) = &cli.command {
        let result = if cli.json || cli.config.is_some() || cli.profile.is_some() {
            Err(AppError::ConfigInvalid(
                "edge commands use their own options".into(),
            ))
        } else {
            crate::edge::run(command)
        };
        return match result {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                output::print_error(&error, cli.json);
                ExitCode::from(1)
            }
        };
    }
    match execute(&cli) {
        Ok(command_output) => {
            output::print_success(&command_output, cli.json);
            ExitCode::SUCCESS
        }
        Err(error) => {
            output::print_error(&error, cli.json);
            ExitCode::from(1)
        }
    }
}

fn execute(cli: &Cli) -> Result<CommandOutput> {
    let profiles = profile::built_in_profiles()?;
    if let Command::Profile { command } = &cli.command {
        return profile_command(command, &profiles, cli.profile.as_deref());
    }

    let (config, config_path) = config::load(cli.config.clone())?;
    let selected_id = cli.profile.as_deref().or(config.profile.as_deref());
    let selected = profile::select(&profiles, selected_id)?;
    core::validate_aliases(&config, selected)?;
    let platform = transport::platform_transport()?;
    device_command(
        &cli.command,
        &config,
        &config_path,
        selected,
        platform.as_ref(),
    )
}

fn profile_command(
    command: &ProfileCommand,
    profiles: &[MonitorProfile],
    selected_id: Option<&str>,
) -> Result<CommandOutput> {
    match command {
        ProfileCommand::List => {
            let rows: Vec<_> = profiles
                .iter()
                .map(|profile| json!({"id": profile.id, "name": profile.name}))
                .collect();
            let human = profiles
                .iter()
                .map(|profile| format!("{}\t{}", profile.id, profile.name))
                .collect::<Vec<_>>()
                .join("\n");
            Ok(CommandOutput {
                command: "profile-list",
                human,
                data: json!({"profiles": rows}),
            })
        }
        ProfileCommand::Show { id } => {
            let selected = profile::select(profiles, id.as_deref().or(selected_id))?;
            let human = toml::to_string_pretty(selected).map_err(|error| {
                AppError::ConfigInvalid(format!("could not render built-in profile: {error}"))
            })?;
            Ok(CommandOutput {
                command: "profile-show",
                human,
                data: serde_json::to_value(selected).map_err(|error| {
                    AppError::Protocol(format!("could not serialize built-in profile: {error}"))
                })?,
            })
        }
    }
}

fn device_command(
    command: &Command,
    config: &Config,
    config_path: &std::path::Path,
    profile: &MonitorProfile,
    platform: &dyn PlatformTransport,
) -> Result<CommandOutput> {
    match command {
        Command::List => {
            let devices = platform.list_devices(profile)?;
            let human = if devices.is_empty() {
                format!(
                    "No monitor-control devices found using {}.",
                    platform.name()
                )
            } else {
                devices
                    .iter()
                    .map(|device| {
                        format!(
                            "{}\t{}\t{}\t{}",
                            if device.profile_match {
                                "match"
                            } else {
                                "other"
                            },
                            device.model.as_deref().unwrap_or("unknown model"),
                            device.backend_id,
                            device.serial.as_deref().unwrap_or("no serial")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Ok(CommandOutput {
                command: "list",
                human,
                data: json!({
                    "backend": platform.name(),
                    "profile": profile.id,
                    "devices": devices,
                }),
            })
        }
        Command::Status => {
            let (device, mut handle) = platform.open(profile, &config.device)?;
            let state = core::read_state(handle.as_mut(), profile)?;
            Ok(CommandOutput {
                command: "status",
                human: format!(
                    "{} is using {} (VCP 0x55 = {}).",
                    profile.name, state.target, state.value
                ),
                data: json!({"profile": profile.id, "device": device, "state": state}),
            })
        }
        Command::Switch { target } => {
            let physical = core::resolve_target(target, config, profile)?;
            let (device, mut handle) = platform.open(profile, &config.device)?;
            let outcome = core::switch(handle.as_mut(), profile, physical)?;
            let human = if outcome.changed {
                if outcome.disconnect_expected {
                    format!(
                        "Switch request sent: {} -> {}. Monitor-control disconnect is expected.",
                        outcome.previous, outcome.target
                    )
                } else {
                    format!(
                        "Switch request sent: {} -> {}.",
                        outcome.previous, outcome.target
                    )
                }
            } else {
                format!("Already using {}; no write was sent.", outcome.target)
            };
            Ok(CommandOutput {
                command: "switch",
                human,
                data: json!({
                    "profile": profile.id,
                    "device": device,
                    "requested_target": target,
                    "outcome": outcome,
                }),
            })
        }
        Command::Toggle => {
            let (device, mut handle) = platform.open(profile, &config.device)?;
            let outcome = core::toggle(handle.as_mut(), profile)?;
            let human = if outcome.disconnect_expected {
                format!(
                    "Toggle request sent: {} -> {}. Monitor-control disconnect is expected.",
                    outcome.previous, outcome.target
                )
            } else {
                format!(
                    "Toggle request sent: {} -> {}.",
                    outcome.previous, outcome.target
                )
            };
            Ok(CommandOutput {
                command: "toggle",
                human,
                data: json!({"profile": profile.id, "device": device, "outcome": outcome}),
            })
        }
        Command::Doctor => doctor(config, config_path, profile, platform),
        Command::Profile { .. } => unreachable!("profile commands are handled before transport"),
        #[cfg(all(feature = "edge", any(target_os = "macos", target_os = "windows")))]
        Command::Edge(_) => unreachable!("edge commands are handled before transport"),
    }
}

fn doctor(
    config: &Config,
    config_path: &std::path::Path,
    profile: &MonitorProfile,
    platform: &dyn PlatformTransport,
) -> Result<CommandOutput> {
    let mut notes = platform.diagnostic_notes(profile);
    let mut matched_count = None;

    match platform.list_devices(profile) {
        Ok(devices) => {
            let count = devices.iter().filter(|device| device.profile_match).count();
            matched_count = Some(count);
            notes.push(DiagnosticNote {
                check: "profile-match".into(),
                ok: count == 1,
                message: match count {
                    0 => format!("no device matched profile {}", profile.id),
                    1 => format!("exactly one device matched profile {}", profile.id),
                    _ => format!("{count} devices matched profile {}", profile.id),
                },
            });

            if count == 1 {
                match platform.open(profile, &config.device) {
                    Ok((_device, mut handle)) => match core::read_state(handle.as_mut(), profile) {
                        Ok(state) => notes.push(DiagnosticNote {
                            check: "read-vcp-55".into(),
                            ok: true,
                            message: format!(
                                "read a recognized USB-upstream state ({})",
                                state.target
                            ),
                        }),
                        Err(error) => notes.push(DiagnosticNote {
                            check: "read-vcp-55".into(),
                            ok: false,
                            message: error.to_string(),
                        }),
                    },
                    Err(error) => notes.push(DiagnosticNote {
                        check: "open-selected-device".into(),
                        ok: false,
                        message: error.to_string(),
                    }),
                }
            }
        }
        Err(error) => notes.push(DiagnosticNote {
            check: "device-enumeration".into(),
            ok: false,
            message: error.to_string(),
        }),
    }

    let healthy = notes.iter().all(|note| note.ok);
    let human = notes
        .iter()
        .map(|note| {
            format!(
                "[{}] {}: {}",
                if note.ok { "ok" } else { "fail" },
                note.check,
                note.message
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    Ok(CommandOutput {
        command: "doctor",
        human,
        data: json!({
            "backend": platform.name(),
            "profile": profile.id,
            "config": {
                "present": config_path.exists(),
                "device_selector_configured": config.device.serial.is_some()
                    || config.device.backend_id.is_some(),
                "alias_count": config.aliases.len(),
            },
            "matched_device_count": matched_count,
            "healthy": healthy,
            "checks": notes,
        }),
    })
}

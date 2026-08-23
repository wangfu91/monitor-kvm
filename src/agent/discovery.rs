// SPDX-License-Identifier: GPL-3.0-only

use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use mdns_sd::{ResolvedService, ServiceDaemon, ServiceEvent, ServiceInfo};
use uuid::Uuid;

use crate::error::{AppError, Result};

use super::{
    PlatformKind,
    identity::MonitorFingerprint,
    pairing::{AGENT_PROTOCOL_VERSION, DUALUP_PROFILE_ID, PeerAdvertisement},
};

pub const SERVICE_TYPE: &str = "_monitor-kvm._tcp.local.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryEvent {
    SearchStarted,
    Resolved {
        advertisement: PeerAdvertisement,
        addresses: Vec<IpAddr>,
        fullname: String,
    },
    Removed {
        fullname: String,
    },
    Error(String),
}

pub struct DiscoveryService {
    daemon: ServiceDaemon,
    fullname: String,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl DiscoveryService {
    pub fn start(advertisement: PeerAdvertisement) -> Result<(Self, Receiver<DiscoveryEvent>)> {
        let daemon = ServiceDaemon::new()
            .map_err(|error| AppError::Transport(format!("start mDNS daemon: {error}")))?;
        let host_label = dns_label(&advertisement.computer_name);
        let host_name = format!("{host_label}.local.");
        let properties = properties_for(&advertisement);
        let service = ServiceInfo::new(
            SERVICE_TYPE,
            &advertisement.instance_id.to_string(),
            &host_name,
            "",
            advertisement.port,
            Some(properties),
        )
        .map_err(|error| AppError::Protocol(format!("build mDNS service record: {error}")))?
        .enable_addr_auto();
        let fullname = service.get_fullname().to_owned();
        daemon
            .register(service)
            .map_err(|error| AppError::Transport(format!("register mDNS service: {error}")))?;
        let browse = daemon
            .browse(SERVICE_TYPE)
            .map_err(|error| AppError::Transport(format!("browse mDNS services: {error}")))?;

        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (events_tx, events_rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("monitor-kvm-mdns".into())
            .spawn(move || {
                while !worker_stop.load(Ordering::Acquire) {
                    let Ok(event) = browse.recv_timeout(Duration::from_millis(250)) else {
                        continue;
                    };
                    let mapped = match event {
                        ServiceEvent::SearchStarted(_) => Some(DiscoveryEvent::SearchStarted),
                        ServiceEvent::ServiceResolved(info) => {
                            match advertisement_from_service_info(info.as_ref()) {
                                Ok(advertisement) => Some(DiscoveryEvent::Resolved {
                                    advertisement,
                                    addresses: info
                                        .get_addresses()
                                        .iter()
                                        .map(|address| address.to_ip_addr())
                                        .collect(),
                                    fullname: info.get_fullname().to_owned(),
                                }),
                                Err(error) => Some(DiscoveryEvent::Error(error.to_string())),
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            Some(DiscoveryEvent::Removed { fullname })
                        }
                        _ => None,
                    };
                    if let Some(mapped) = mapped
                        && events_tx.send(mapped).is_err()
                    {
                        break;
                    }
                }
            })
            .map_err(|error| AppError::Transport(format!("start mDNS event worker: {error}")))?;

        Ok((
            Self {
                daemon,
                fullname,
                stop,
                worker: Some(worker),
            },
            events_rx,
        ))
    }
}

impl Drop for DiscoveryService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.daemon.stop_browse(SERVICE_TYPE);
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn dns_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let label = label.trim_matches('-');
    if label.is_empty() {
        format!("monitor-kvm-{}", Uuid::new_v4().simple())
    } else {
        label.chars().take(63).collect()
    }
}

fn platform_value(platform: PlatformKind) -> &'static str {
    match platform {
        PlatformKind::Macos => "macos",
        PlatformKind::Windows => "windows",
    }
}

fn properties_for(advertisement: &PeerAdvertisement) -> HashMap<String, String> {
    HashMap::from([
        ("v".into(), advertisement.protocol_version.to_string()),
        ("id".into(), advertisement.instance_id.to_string()),
        (
            "platform".into(),
            platform_value(advertisement.platform).into(),
        ),
        ("profile".into(), advertisement.profile_id.clone()),
        (
            "fingerprint".into(),
            advertisement.monitor_fingerprint.as_str().into(),
        ),
        (
            "product".into(),
            format!("{:04x}", advertisement.product_code),
        ),
        ("name".into(), advertisement.computer_name.clone()),
    ])
}

trait ServiceRecord {
    fn property_value(&self, key: &str) -> Option<&str>;
    fn port(&self) -> u16;
}

impl ServiceRecord for ServiceInfo {
    fn property_value(&self, key: &str) -> Option<&str> {
        self.get_property_val_str(key)
    }

    fn port(&self) -> u16 {
        self.get_port()
    }
}

impl ServiceRecord for ResolvedService {
    fn property_value(&self, key: &str) -> Option<&str> {
        self.get_property_val_str(key)
    }

    fn port(&self) -> u16 {
        self.get_port()
    }
}

fn required_property(info: &impl ServiceRecord, key: &str) -> Result<String> {
    info.property_value(key)
        .map(str::to_owned)
        .ok_or_else(|| AppError::Protocol(format!("mDNS service omitted TXT property {key:?}")))
}

fn advertisement_from_service_info(info: &impl ServiceRecord) -> Result<PeerAdvertisement> {
    let protocol_version = required_property(info, "v")?
        .parse::<u32>()
        .map_err(|error| AppError::Protocol(format!("invalid mDNS protocol version: {error}")))?;
    let instance_id = Uuid::parse_str(&required_property(info, "id")?)
        .map_err(|error| AppError::Protocol(format!("invalid mDNS instance id: {error}")))?;
    let platform = match required_property(info, "platform")?.as_str() {
        "macos" => PlatformKind::Macos,
        "windows" => PlatformKind::Windows,
        other => {
            return Err(AppError::Protocol(format!(
                "unsupported mDNS platform {other:?}"
            )));
        }
    };
    let profile_id = required_property(info, "profile")?;
    let monitor_fingerprint = serde_json::from_value(serde_json::Value::String(required_property(
        info,
        "fingerprint",
    )?))
    .map_err(|error| AppError::Protocol(format!("invalid monitor fingerprint: {error}")))?;
    let product_code = u16::from_str_radix(&required_property(info, "product")?, 16)
        .map_err(|error| AppError::Protocol(format!("invalid mDNS product code: {error}")))?;

    Ok(PeerAdvertisement {
        protocol_version,
        instance_id,
        computer_name: required_property(info, "name")?,
        platform,
        profile_id,
        monitor_fingerprint,
        product_code,
        port: info.port(),
    })
}

pub fn local_advertisement(
    instance_id: Uuid,
    computer_name: String,
    platform: PlatformKind,
    monitor_fingerprint: MonitorFingerprint,
    product_code: u16,
    port: u16,
) -> PeerAdvertisement {
    PeerAdvertisement {
        protocol_version: AGENT_PROTOCOL_VERSION,
        instance_id,
        computer_name,
        platform,
        profile_id: DUALUP_PROFILE_ID.into(),
        monitor_fingerprint,
        product_code,
        port,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::identity::{DisplayIdentity, LogicalBounds, PixelSize};

    fn fingerprint() -> MonitorFingerprint {
        DisplayIdentity {
            display_id: "test".into(),
            manufacturer: "GSM".into(),
            product_code: 0x5bf5,
            model_name: None,
            text_serial: Some("serial".into()),
            numeric_serial: None,
            logical_bounds: LogicalBounds {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            native_size: PixelSize {
                width: 2560,
                height: 1440,
            },
            online: true,
            active: true,
            built_in: false,
        }
        .normalized_monitor_identity()
        .unwrap()
        .fingerprint
    }

    #[test]
    fn txt_properties_round_trip_without_raw_serial() {
        let advert = local_advertisement(
            Uuid::new_v4(),
            "Mac mini".into(),
            PlatformKind::Macos,
            fingerprint(),
            0x5bf6,
            38455,
        );
        let properties = properties_for(&advert);
        assert!(!properties.values().any(|value| value == "serial"));
        let service = ServiceInfo::new(
            SERVICE_TYPE,
            &advert.instance_id.to_string(),
            "mac-mini.local.",
            "",
            advert.port,
            Some(properties),
        )
        .unwrap();
        assert_eq!(advertisement_from_service_info(&service).unwrap(), advert);
    }

    #[test]
    fn sanitizes_computer_name_for_dns_host_label() {
        assert_eq!(dns_label("Mac mini (Office)"), "mac-mini--office");
    }
}

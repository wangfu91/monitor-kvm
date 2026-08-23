// SPDX-License-Identifier: GPL-3.0-only

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::{PlatformKind, identity::MonitorFingerprint};

pub const AGENT_PROTOCOL_VERSION: u32 = 1;
pub const DUALUP_PROFILE_ID: &str = "lg-dualup-28mq780";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerAdvertisement {
    pub protocol_version: u32,
    pub instance_id: Uuid,
    pub computer_name: String,
    pub platform: PlatformKind,
    pub profile_id: String,
    pub monitor_fingerprint: MonitorFingerprint,
    pub product_code: u16,
    pub port: u16,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CandidateError {
    #[error("no compatible peer was discovered")]
    NotFound,
    #[error("multiple compatible peers were discovered")]
    Ambiguous,
}

pub fn select_unambiguous_candidate<'a>(
    local_instance: Uuid,
    local_platform: PlatformKind,
    fingerprint: &MonitorFingerprint,
    candidates: &'a [PeerAdvertisement],
) -> Result<&'a PeerAdvertisement, CandidateError> {
    let matches: Vec<_> = candidates
        .iter()
        .filter(|candidate| {
            candidate.instance_id != local_instance
                && candidate.protocol_version == AGENT_PROTOCOL_VERSION
                && local_platform.is_opposite(candidate.platform)
                && candidate.profile_id == DUALUP_PROFILE_ID
                && &candidate.monitor_fingerprint == fingerprint
        })
        .collect();

    match matches.as_slice() {
        [] => Err(CandidateError::NotFound),
        [candidate] => Ok(candidate),
        _ => Err(CandidateError::Ambiguous),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::identity::{DisplayIdentity, LogicalBounds, PixelSize};

    fn fingerprint(serial: &str) -> MonitorFingerprint {
        DisplayIdentity {
            display_id: "test".into(),
            manufacturer: "GSM".into(),
            product_code: 0x5bf5,
            model_name: None,
            text_serial: Some(serial.into()),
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

    fn candidate(platform: PlatformKind, fingerprint: MonitorFingerprint) -> PeerAdvertisement {
        PeerAdvertisement {
            protocol_version: AGENT_PROTOCOL_VERSION,
            instance_id: Uuid::new_v4(),
            computer_name: "peer".into(),
            platform,
            profile_id: DUALUP_PROFILE_ID.into(),
            monitor_fingerprint: fingerprint,
            product_code: 0x5bf6,
            port: 38455,
        }
    }

    #[test]
    fn chooses_exactly_one_opposite_platform_same_monitor() {
        let local = Uuid::new_v4();
        let expected = fingerprint("shared");
        let candidates = vec![
            candidate(PlatformKind::Macos, expected.clone()),
            candidate(PlatformKind::Windows, fingerprint("other")),
        ];

        let selected =
            select_unambiguous_candidate(local, PlatformKind::Windows, &expected, &candidates)
                .unwrap();
        assert_eq!(selected.platform, PlatformKind::Macos);
    }

    #[test]
    fn blocks_ambiguous_matching_peers() {
        let expected = fingerprint("shared");
        let candidates = vec![
            candidate(PlatformKind::Macos, expected.clone()),
            candidate(PlatformKind::Macos, expected.clone()),
        ];
        assert_eq!(
            select_unambiguous_candidate(
                Uuid::new_v4(),
                PlatformKind::Windows,
                &expected,
                &candidates,
            )
            .unwrap_err(),
            CandidateError::Ambiguous
        );
    }
}

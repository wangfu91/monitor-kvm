// SPDX-License-Identifier: GPL-3.0-only

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::PlatformKind;

pub const AGENT_PROTOCOL_VERSION: u32 = 2;
pub const DUALUP_PROFILE_ID: &str = "lg-dualup-28mq780";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerAdvertisement {
    pub protocol_version: u32,
    pub instance_id: Uuid,
    pub computer_name: String,
    pub platform: PlatformKind,
    pub profile_id: String,
    pub port: u16,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CandidateError {
    #[error("no compatible peer was discovered")]
    NotFound,
    #[error("multiple compatible peers were discovered")]
    Ambiguous,
}

pub fn select_unambiguous_candidate(
    local_instance: Uuid,
    local_platform: PlatformKind,
    candidates: &[PeerAdvertisement],
) -> Result<&PeerAdvertisement, CandidateError> {
    let matches: Vec<_> = candidates
        .iter()
        .filter(|candidate| {
            candidate.instance_id != local_instance
                && candidate.protocol_version == AGENT_PROTOCOL_VERSION
                && local_platform.is_opposite(candidate.platform)
                && candidate.profile_id == DUALUP_PROFILE_ID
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
    fn candidate(platform: PlatformKind) -> PeerAdvertisement {
        PeerAdvertisement {
            protocol_version: AGENT_PROTOCOL_VERSION,
            instance_id: Uuid::new_v4(),
            computer_name: "peer".into(),
            platform,
            profile_id: DUALUP_PROFILE_ID.into(),
            port: 38455,
        }
    }

    #[test]
    fn chooses_exactly_one_opposite_platform() {
        let local = Uuid::new_v4();
        let candidates = vec![
            candidate(PlatformKind::Macos),
            candidate(PlatformKind::Windows),
        ];

        let selected =
            select_unambiguous_candidate(local, PlatformKind::Windows, &candidates).unwrap();
        assert_eq!(selected.platform, PlatformKind::Macos);
    }

    #[test]
    fn blocks_ambiguous_matching_peers() {
        let candidates = vec![
            candidate(PlatformKind::Macos),
            candidate(PlatformKind::Macos),
        ];
        assert_eq!(
            select_unambiguous_candidate(Uuid::new_v4(), PlatformKind::Windows, &candidates,)
                .unwrap_err(),
            CandidateError::Ambiguous
        );
    }
}

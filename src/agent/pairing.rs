// SPDX-License-Identifier: GPL-3.0-only

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use super::PlatformKind;

pub const AGENT_PROTOCOL_VERSION: u32 = 3;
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

pub fn eligible_candidates<'a>(
    local_instance: Uuid,
    local_platform: PlatformKind,
    trusted_instance: Option<Uuid>,
    candidates: impl Iterator<Item = &'a PeerAdvertisement>,
) -> impl Iterator<Item = &'a PeerAdvertisement> {
    candidates.filter(move |candidate| {
        candidate.instance_id != local_instance
            && trusted_instance.is_none_or(|id| candidate.instance_id == id)
            && candidate.protocol_version == AGENT_PROTOCOL_VERSION
            && local_platform.is_opposite(candidate.platform)
            && candidate.profile_id == DUALUP_PROFILE_ID
    })
}

pub fn select_unambiguous_candidate<'a>(
    mut matches: impl Iterator<Item = &'a PeerAdvertisement>,
) -> Result<&'a PeerAdvertisement, CandidateError> {
    match (matches.next(), matches.next()) {
        (None, _) => Err(CandidateError::NotFound),
        (Some(candidate), None) => Ok(candidate),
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
        let candidates = [
            candidate(PlatformKind::Macos),
            candidate(PlatformKind::Windows),
        ];

        let selected = select_unambiguous_candidate(eligible_candidates(
            local,
            PlatformKind::Windows,
            None,
            candidates.iter(),
        ))
        .unwrap();
        assert_eq!(selected.platform, PlatformKind::Macos);
    }

    #[test]
    fn blocks_ambiguous_matching_peers() {
        let candidates = [
            candidate(PlatformKind::Macos),
            candidate(PlatformKind::Macos),
        ];
        assert_eq!(
            select_unambiguous_candidate(eligible_candidates(
                Uuid::new_v4(),
                PlatformKind::Windows,
                None,
                candidates.iter()
            ))
            .unwrap_err(),
            CandidateError::Ambiguous
        );
    }
    #[test]
    fn trusted_peer_is_selected_without_falling_back_to_a_stranger() {
        let peers = [
            candidate(PlatformKind::Windows),
            candidate(PlatformKind::Windows),
        ];
        let select = |trusted| {
            select_unambiguous_candidate(eligible_candidates(
                Uuid::nil(),
                PlatformKind::Macos,
                Some(trusted),
                peers.iter(),
            ))
        };
        assert_eq!(select(peers[1].instance_id), Ok(&peers[1]));
        assert_eq!(select(Uuid::new_v4()), Err(CandidateError::NotFound));
    }
}

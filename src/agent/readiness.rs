// SPDX-License-Identifier: GPL-3.0-only

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AttentionReason {
    PermissionNeeded,
    Searching,
    PeerOffline,
    AmbiguousPeer,
    NoLocalScreen,
    LayoutNeeded,
    PeerKeyChanged,
    KvmUnavailable,
    SwitchOutcomeUncertain,
}

impl AttentionReason {
    pub const fn message(self) -> &'static str {
        match self {
            Self::PermissionNeeded => "Permission needed",
            Self::Searching => "Searching for the other computer",
            Self::PeerOffline => "The other computer is offline",
            Self::AmbiguousPeer => "More than one matching computer was found",
            Self::NoLocalScreen => "No local screen is available",
            Self::LayoutNeeded => "Drag the other computer onto a local screen edge",
            Self::PeerKeyChanged => "The saved computer changed identity",
            Self::KvmUnavailable => "Monitor KVM control is unavailable",
            Self::SwitchOutcomeUncertain => "Switch outcome is uncertain; no retry was sent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadinessInputs {
    pub permission_granted: bool,
    pub has_local_screen: bool,
    pub peer_count: usize,
    pub peer_connected: bool,
    pub layout_configured: bool,
    pub peer_key_matches: bool,
    pub can_control_usb: bool,
    pub switch_outcome_uncertain: bool,
}

pub fn attention_reason(inputs: ReadinessInputs) -> Option<AttentionReason> {
    if inputs.switch_outcome_uncertain {
        return Some(AttentionReason::SwitchOutcomeUncertain);
    }
    if !inputs.permission_granted {
        return Some(AttentionReason::PermissionNeeded);
    }
    if !inputs.has_local_screen {
        return Some(AttentionReason::NoLocalScreen);
    }
    if inputs.peer_count == 0 {
        return Some(AttentionReason::Searching);
    }
    if inputs.peer_count > 1 {
        return Some(AttentionReason::AmbiguousPeer);
    }
    if !inputs.peer_connected {
        return Some(AttentionReason::PeerOffline);
    }
    if !inputs.peer_key_matches {
        return Some(AttentionReason::PeerKeyChanged);
    }
    if !inputs.layout_configured {
        return Some(AttentionReason::LayoutNeeded);
    }
    if !inputs.can_control_usb {
        return Some(AttentionReason::KvmUnavailable);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready() -> ReadinessInputs {
        ReadinessInputs {
            permission_granted: true,
            has_local_screen: true,
            peer_count: 1,
            peer_connected: true,
            layout_configured: true,
            peer_key_matches: true,
            can_control_usb: true,
            switch_outcome_uncertain: false,
        }
    }

    #[test]
    fn connected_peer_can_lack_local_usb_control() {
        let inputs = ReadinessInputs {
            can_control_usb: false,
            ..ready()
        };
        assert_eq!(
            attention_reason(inputs),
            Some(AttentionReason::KvmUnavailable)
        );
    }

    #[test]
    fn ready_inputs_have_no_attention_reason() {
        assert_eq!(attention_reason(ready()), None);
    }

    #[test]
    fn uncertain_switch_has_priority_over_other_failures() {
        let mut inputs = ready();
        inputs.switch_outcome_uncertain = true;
        inputs.peer_connected = false;
        assert_eq!(
            attention_reason(inputs),
            Some(AttentionReason::SwitchOutcomeUncertain)
        );
    }
}

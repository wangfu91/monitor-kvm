// SPDX-License-Identifier: GPL-3.0-only

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AttentionReason {
    PermissionNeeded,
    Searching,
    PeerOffline,
    AmbiguousPeer,
    MonitorMismatch,
    MissingSerial,
    UnsupportedDisplayMode,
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
            Self::MonitorMismatch => "The computers do not report the same DualUp",
            Self::MissingSerial => "The display has no usable EDID serial",
            Self::UnsupportedDisplayMode => "Enable vertical PBP on the DualUp",
            Self::LayoutNeeded => "Choose which computer is on top",
            Self::PeerKeyChanged => "The saved computer changed identity",
            Self::KvmUnavailable => "Monitor KVM control is unavailable",
            Self::SwitchOutcomeUncertain => "Switch outcome is uncertain; no retry was sent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadinessInputs {
    pub permission_granted: bool,
    pub monitor_identified: bool,
    pub serial_available: bool,
    pub pbp_corroborated: bool,
    pub peer_count: usize,
    pub peer_connected: bool,
    pub monitor_matches: bool,
    pub layout_configured: bool,
    pub peer_key_matches: bool,
    pub kvm_available: bool,
    pub switch_outcome_uncertain: bool,
}

pub fn attention_reason(inputs: ReadinessInputs) -> Option<AttentionReason> {
    if inputs.switch_outcome_uncertain {
        return Some(AttentionReason::SwitchOutcomeUncertain);
    }
    if !inputs.permission_granted {
        return Some(AttentionReason::PermissionNeeded);
    }
    if !inputs.monitor_identified {
        return Some(AttentionReason::MonitorMismatch);
    }
    if !inputs.serial_available {
        return Some(AttentionReason::MissingSerial);
    }
    if !inputs.pbp_corroborated {
        return Some(AttentionReason::UnsupportedDisplayMode);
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
    if !inputs.monitor_matches {
        return Some(AttentionReason::MonitorMismatch);
    }
    if !inputs.peer_key_matches {
        return Some(AttentionReason::PeerKeyChanged);
    }
    if !inputs.layout_configured {
        return Some(AttentionReason::LayoutNeeded);
    }
    if !inputs.kvm_available {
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
            monitor_identified: true,
            serial_available: true,
            pbp_corroborated: true,
            peer_count: 1,
            peer_connected: true,
            monitor_matches: true,
            layout_configured: true,
            peer_key_matches: true,
            kvm_available: true,
            switch_outcome_uncertain: false,
        }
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

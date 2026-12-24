// SPDX-License-Identifier: GPL-3.0-only

use serde::{Deserialize, Serialize};

use super::settings::PicturePosition;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GestureConfig {
    pub outward_threshold: f64,
    pub corner_guard: f64,
    pub cancel_distance: f64,
    pub intent_window_millis: u64,
    pub cooldown_millis: u64,
}

impl Default for GestureConfig {
    fn default() -> Self {
        Self {
            outward_threshold: 8.0,
            corner_guard: 24.0,
            cancel_distance: 24.0,
            intent_window_millis: 300,
            cooldown_millis: 120,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffPhase {
    Idle,
    Previewing { edge_fraction: f64 },
    Preparing { edge_fraction: f64 },
    Switching,
    Cooldown { until_millis: u64 },
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HandoffAction {
    None,
    ShowPreview { edge_fraction: f64 },
    UpdatePreview { edge_fraction: f64 },
    HidePreview,
    CommitRequested { edge_fraction: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerSample {
    pub edge_fraction: f64,
    pub distance_from_shared_edge: f64,
    pub outward_delta: f64,
    pub modifier_down: bool,
    pub escape_down: bool,
    pub ready: bool,
    pub now_millis: u64,
}

#[derive(Debug)]
pub struct HandoffMachine {
    phase: HandoffPhase,
    outward_accumulated: f64,
    tracking_started_millis: Option<u64>,
    config: GestureConfig,
    local_position: PicturePosition,
}

impl HandoffMachine {
    pub fn new(local_position: PicturePosition, config: GestureConfig) -> Self {
        Self {
            phase: HandoffPhase::Idle,
            outward_accumulated: 0.0,
            tracking_started_millis: None,
            config,
            local_position,
        }
    }

    pub const fn phase(&self) -> HandoffPhase {
        self.phase
    }

    pub const fn local_position(&self) -> PicturePosition {
        self.local_position
    }

    pub fn sample(&mut self, sample: PointerSample) -> HandoffAction {
        if let HandoffPhase::Cooldown { until_millis } = self.phase {
            if sample.now_millis < until_millis {
                return HandoffAction::None;
            }
            self.phase = HandoffPhase::Idle;
        }

        if sample.escape_down || !sample.ready {
            return self.cancel();
        }

        match self.phase {
            HandoffPhase::Idle => {
                if sample.modifier_down
                    && sample.outward_delta > 0.0
                    && (0.0..=2.0).contains(&sample.distance_from_shared_edge)
                {
                    let edge_fraction = sample.edge_fraction.clamp(0.0, 1.0);
                    self.phase = HandoffPhase::Preparing { edge_fraction };
                    HandoffAction::CommitRequested { edge_fraction }
                } else {
                    HandoffAction::None
                }
            }
            HandoffPhase::Previewing { edge_fraction } => {
                if !sample.modifier_down {
                    self.phase = HandoffPhase::Preparing { edge_fraction };
                    return HandoffAction::CommitRequested { edge_fraction };
                }
                if sample.distance_from_shared_edge > self.config.cancel_distance {
                    return self.cancel();
                }
                let next = sample.edge_fraction.clamp(0.0, 1.0);
                self.phase = HandoffPhase::Previewing {
                    edge_fraction: next,
                };
                HandoffAction::UpdatePreview {
                    edge_fraction: next,
                }
            }
            HandoffPhase::Preparing { .. } | HandoffPhase::Switching | HandoffPhase::Failed => {
                HandoffAction::None
            }
            HandoffPhase::Cooldown { .. } => unreachable!(),
        }
    }

    pub fn mark_switching(&mut self) {
        if matches!(self.phase, HandoffPhase::Preparing { .. }) {
            self.phase = HandoffPhase::Switching;
        }
    }

    pub fn complete(&mut self, now_millis: u64) {
        self.phase = HandoffPhase::Cooldown {
            until_millis: now_millis + self.config.cooldown_millis,
        };
        self.outward_accumulated = 0.0;
        self.tracking_started_millis = None;
    }

    pub fn fail(&mut self) {
        self.phase = HandoffPhase::Failed;
        self.outward_accumulated = 0.0;
        self.tracking_started_millis = None;
    }

    pub fn reset(&mut self) {
        self.phase = HandoffPhase::Idle;
        self.outward_accumulated = 0.0;
        self.tracking_started_millis = None;
    }

    fn cancel(&mut self) -> HandoffAction {
        let had_preview = matches!(
            self.phase,
            HandoffPhase::Previewing { .. } | HandoffPhase::Preparing { .. }
        );
        self.reset();
        if had_preview {
            HandoffAction::HidePreview
        } else {
            HandoffAction::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(modifier_down: bool, outward_delta: f64) -> PointerSample {
        PointerSample {
            edge_fraction: 0.4,
            distance_from_shared_edge: 0.0,
            outward_delta,
            modifier_down,
            escape_down: false,
            ready: true,
            now_millis: 100,
        }
    }

    #[test]
    fn reverse_crossing_rearms_after_short_cooldown() {
        let mut machine = HandoffMachine::new(PicturePosition::Right, GestureConfig::default());
        machine.complete(0);
        let mut push = sample(true, 1.);
        assert_eq!(machine.sample(push), HandoffAction::None);
        push.now_millis = 120;
        assert!(matches!(
            machine.sample(push),
            HandoffAction::CommitRequested { .. }
        ));
    }

    #[test]
    fn crossing_commits_while_modifier_is_held_once() {
        let mut machine = HandoffMachine::new(PicturePosition::Left, GestureConfig::default());
        assert_eq!(machine.sample(sample(false, 20.0)), HandoffAction::None);
        assert_eq!(machine.sample(sample(true, 0.0)), HandoffAction::None);
        assert_eq!(
            machine.sample(sample(true, 1.0)),
            HandoffAction::CommitRequested { edge_fraction: 0.4 }
        );
        assert_eq!(machine.sample(sample(true, 8.0)), HandoffAction::None);
    }
}

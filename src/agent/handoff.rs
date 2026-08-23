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
            cooldown_millis: 750,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum HandoffPhase {
    Idle,
    Tracking,
    Previewing { normalized_x: f64 },
    Preparing { normalized_x: f64 },
    Switching,
    Cooldown { until_millis: u64 },
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HandoffAction {
    None,
    ShowPreview { normalized_x: f64 },
    UpdatePreview { normalized_x: f64 },
    HidePreview,
    CommitRequested { normalized_x: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerSample {
    pub normalized_x: f64,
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
                if sample.modifier_down && sample.distance_from_shared_edge <= 1.0 {
                    self.phase = HandoffPhase::Tracking;
                    self.outward_accumulated = sample.outward_delta.max(0.0);
                    self.tracking_started_millis = Some(sample.now_millis);
                }
                HandoffAction::None
            }
            HandoffPhase::Tracking => {
                if !sample.modifier_down
                    || sample.distance_from_shared_edge > self.config.cancel_distance
                    || self.tracking_started_millis.is_some_and(|started| {
                        sample.now_millis.saturating_sub(started) > self.config.intent_window_millis
                    })
                {
                    return self.cancel();
                }
                self.outward_accumulated += sample.outward_delta.max(0.0);
                if self.outward_accumulated >= self.config.outward_threshold {
                    let normalized_x = sample.normalized_x.clamp(0.0, 1.0);
                    self.phase = HandoffPhase::Previewing { normalized_x };
                    HandoffAction::ShowPreview { normalized_x }
                } else {
                    HandoffAction::None
                }
            }
            HandoffPhase::Previewing { normalized_x } => {
                if !sample.modifier_down {
                    self.phase = HandoffPhase::Preparing { normalized_x };
                    return HandoffAction::CommitRequested { normalized_x };
                }
                if sample.distance_from_shared_edge > self.config.cancel_distance {
                    return self.cancel();
                }
                let next = sample.normalized_x.clamp(0.0, 1.0);
                self.phase = HandoffPhase::Previewing { normalized_x: next };
                HandoffAction::UpdatePreview { normalized_x: next }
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
            normalized_x: 0.4,
            distance_from_shared_edge: 0.0,
            outward_delta,
            modifier_down,
            escape_down: false,
            ready: true,
            now_millis: 100,
        }
    }

    #[test]
    fn requires_modifier_and_outward_motion_before_preview() {
        let mut machine = HandoffMachine::new(PicturePosition::Top, GestureConfig::default());
        assert_eq!(machine.sample(sample(false, 20.0)), HandoffAction::None);
        assert_eq!(machine.sample(sample(true, 2.0)), HandoffAction::None);
        assert_eq!(machine.sample(sample(true, 5.0)), HandoffAction::None);
        assert_eq!(
            machine.sample(sample(true, 2.0)),
            HandoffAction::ShowPreview { normalized_x: 0.4 }
        );
    }

    #[test]
    fn releasing_modifier_after_preview_requests_commit() {
        let mut machine = HandoffMachine::new(PicturePosition::Bottom, GestureConfig::default());
        machine.sample(sample(true, 0.0));
        machine.sample(sample(true, 8.0));
        assert_eq!(
            machine.sample(sample(false, 0.0)),
            HandoffAction::CommitRequested { normalized_x: 0.4 }
        );
    }

    #[test]
    fn escape_cancels_preview_without_commit() {
        let mut machine = HandoffMachine::new(PicturePosition::Top, GestureConfig::default());
        machine.sample(sample(true, 0.0));
        machine.sample(sample(true, 8.0));
        let mut escape = sample(true, 0.0);
        escape.escape_down = true;
        assert_eq!(machine.sample(escape), HandoffAction::HidePreview);
        assert_eq!(machine.phase(), HandoffPhase::Idle);
    }
}

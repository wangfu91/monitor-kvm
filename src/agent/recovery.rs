// SPDX-License-Identifier: GPL-3.0-only
use super::settings::{GuiSettings, HandoffModifier, PicturePosition};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct ReceiveGuard {
    landed: Option<Instant>,
    last_push: Option<Instant>,
}

impl ReceiveGuard {
    pub fn arm(&mut self, now: Instant) {
        self.landed = Some(now);
        self.last_push = None;
    }
    pub fn active(&self) -> bool {
        self.landed.is_some()
    }

    // Never let queued pre-warp motion release a new guard. After 650 ms
    // allow a deliberate new push, but not continuous pressure or a parked cursor.
    pub fn blocks(
        &mut self,
        at: Instant,
        inside: bool,
        distance: f64,
        pushing: bool,
        fresh: bool,
    ) -> bool {
        let Some(start) = self.landed else {
            return false;
        };
        if at < start {
            return true;
        }
        if inside && distance > 16. {
            *self = Self::default();
            return true;
        }
        if inside && pushing && distance.abs() <= 2. {
            let previous = self.last_push.replace(at);
            if fresh
                && at.duration_since(start) >= Duration::from_millis(650)
                && previous.is_none_or(|prev| {
                    at.saturating_duration_since(prev) >= Duration::from_millis(400)
                })
            {
                *self = Self::default();
                return false;
            }
        }
        true
    }
}

pub(super) fn adopt_layout(
    local: ((u64, u8), Option<PicturePosition>, HandoffModifier),
    remote: ((u64, u8), Option<PicturePosition>, HandoffModifier),
    windows: bool,
) -> bool {
    let (rev, position, modifier) = local;
    let (other, peer, other_modifier) = remote;
    if other != rev {
        return other > rev;
    }
    // Equal revisions normally agree. Prefer a configured layout, then the
    // original writer (the second revision component) to prevent oscillation.
    if peer.is_some() != position.is_some() {
        return peer.is_some();
    }
    (position != peer.map(PicturePosition::opposite) || modifier != other_modifier)
        && (rev.1 == 1) != windows
}

pub(super) fn resolve_display<'a>(
    id: &'a str,
    key: Option<&str>,
    keys: &'a [(String, Option<String>)],
) -> Option<&'a str> {
    let Some(key) = key else { return Some(id) };
    let mut matches = keys.iter().filter(|(_, k)| k.as_deref() == Some(key));
    let (found, _) = matches.next()?;
    matches.next().is_none().then_some(found)
}

// Explicit virtual display IDs belong to this RDP connection only. Shared
// orientation still uses the normal persisted layout revision.
#[derive(Default)]
pub(super) struct RemoteSession {
    pub active: bool,
    selected: Option<String>,
}

impl RemoteSession {
    pub fn refresh(&mut self, remote: bool, keys: &[(String, Option<String>)]) {
        self.active = remote;
        if !remote
            || self
                .selected
                .as_ref()
                .is_some_and(|id| !keys.iter().any(|(name, _)| name == id))
        {
            self.selected = None;
        }
    }

    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn arrange(
        &mut self,
        settings: &mut GuiSettings,
        id: String,
        keys: &[(String, Option<String>)],
    ) {
        if self.active {
            self.selected = Some(id);
        } else {
            settings.display_key = unique_key(keys, &id);
            settings.display_id = Some(id);
        }
    }

    pub fn resolve<'a>(
        &'a self,
        settings: &GuiSettings,
        keys: &'a [(String, Option<String>)],
    ) -> Option<&'a str> {
        self.selected().or_else(|| {
            runtime_display(
                settings.display_id.as_deref()?,
                settings.display_key.as_deref(),
                keys,
            )
        })
    }
}

pub(super) fn unique_key(keys: &[(String, Option<String>)], id: &str) -> Option<String> {
    let key = keys.iter().find(|(name, _)| name == id)?.1.as_deref()?;
    resolve_display(id, Some(key), keys).map(|_| key.to_owned())
}

// OS numbering is session-local. Never persist a guessed match and never
// override positive evidence that the sole monitor is a different device.
fn runtime_display<'a>(
    id: &str,
    key: Option<&str>,
    keys: &'a [(String, Option<String>)],
) -> Option<&'a str> {
    if let Some(key) = key {
        let mut matches = keys.iter().filter(|(_, k)| k.as_deref() == Some(key));
        if let Some((found, _)) = matches.next() {
            return matches.next().is_none().then_some(found);
        }
    } else if let Some((found, _)) = keys.iter().find(|(name, _)| name == id) {
        return Some(found);
    }
    match keys {
        [(only, hardware)] if key.is_none() || hardware.is_none() => Some(only),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_interior_motion_releases_only_current_guard() {
        let mut g = ReceiveGuard::default();
        let now = Instant::now();
        g.arm(now);
        assert!(g.blocks(now - Duration::from_secs(1), true, 100., false, false));
        assert!(g.active());
        assert!(g.blocks(now, true, 100., false, false));
        assert!(!g.active());
    }
    #[test]
    fn continuous_pressure_does_not_bounce() {
        let mut g = ReceiveGuard::default();
        let now = Instant::now();
        g.arm(now);
        for i in 0..40 {
            assert!(g.blocks(now + Duration::from_millis(i * 100), true, 0., true, true))
        }
        assert!(g.blocks(now + Duration::from_secs(5), true, 0., false, true));
        assert!(!g.blocks(now + Duration::from_secs(6), true, 0., true, true));
    }
    #[test]
    fn layout_conflict_converges_to_writer() {
        let left = ((7, 1), Some(PicturePosition::Left), HandoffModifier::None);
        let right = ((7, 1), Some(PicturePosition::Right), HandoffModifier::None);
        assert!(adopt_layout(left, left, false));
        assert!(!adopt_layout(left, left, true));
        assert!(!adopt_layout(right, left, false));
        assert!(!adopt_layout(left, ((6, 0), right.1, right.2), false));
    }
    #[test]
    fn rdp_renumbering_is_temporary_and_conflicts_are_not_guessed() {
        let mut displays = vec![("DISPLAY17".into(), None)];
        assert_eq!(
            runtime_display("DISPLAY1", None, &displays),
            Some("DISPLAY17")
        );
        assert_eq!(
            runtime_display("DISPLAY1", Some("physical"), &displays),
            Some("DISPLAY17")
        );
        displays[0].1 = Some("other".into());
        assert_eq!(
            runtime_display("DISPLAY1", Some("physical"), &displays),
            None
        );
        assert_eq!(
            runtime_display("DISPLAY1", None, &displays),
            Some("DISPLAY17")
        );
        displays.push(("DISPLAY2".into(), Some("physical".into())));
        assert_eq!(runtime_display("DISPLAY1", None, &displays), None);
        assert_eq!(
            runtime_display("DISPLAY1", Some("physical"), &displays),
            Some("DISPLAY2")
        );
        assert_eq!(runtime_display("DISPLAY1", None, &[]), None);
    }
    #[test]
    fn explicit_rdp_selection_overrides_then_restores_physical_binding() {
        let mut settings = GuiSettings {
            display_id: Some("DISPLAY1".into()),
            display_key: Some("physical".into()),
            ..Default::default()
        };
        let original = settings.clone();
        let mut session = RemoteSession::default();
        let mut virtuals = vec![("DISPLAY17".into(), None), ("DISPLAY18".into(), None)];
        session.refresh(true, &virtuals);
        assert_eq!(session.resolve(&settings, &virtuals), None);
        session.arrange(&mut settings, "DISPLAY18".into(), &virtuals);
        virtuals.reverse();
        session.refresh(true, &virtuals);
        assert_eq!(session.resolve(&settings, &virtuals), Some("DISPLAY18"));
        assert_eq!(settings, original);
        let console = vec![
            ("DISPLAY18".into(), Some("other".into())),
            ("DISPLAY1".into(), Some("physical".into())),
        ];
        session.refresh(false, &console);
        assert_eq!(session.resolve(&settings, &console), Some("DISPLAY1"));
        session.refresh(true, &virtuals);
        assert_eq!(session.resolve(&settings, &virtuals), None);
    }

    #[test]
    fn removed_virtual_screen_does_not_reappear_as_a_saved_preference() {
        let mut settings = GuiSettings::default();
        let mut session = RemoteSession::default();
        let screens = vec![("A".into(), None), ("B".into(), None)];
        session.refresh(true, &screens);
        session.arrange(&mut settings, "B".into(), &screens);
        assert_eq!(session.resolve(&settings, &screens), Some("B"));
        session.refresh(true, &screens[..1]);
        session.refresh(true, &screens);
        assert_eq!(session.selected(), None);
        assert_eq!(settings.display_id, None);
        session.refresh(false, &screens);
        session.arrange(&mut settings, "A".into(), &screens);
        assert_eq!(settings.display_id.as_deref(), Some("A"));
    }

    #[test]
    fn rebind_only_unique_match() {
        let mut keys = vec![("1".into(), Some("other".into()))];
        assert_eq!(resolve_display("1", Some("target"), &keys), None);
        keys.push(("2".into(), Some("target".into())));
        assert_eq!(resolve_display("1", Some("target"), &keys), Some("2"));
        keys.push(("3".into(), Some("target".into())));
        assert_eq!(resolve_display("1", Some("target"), &keys), None);
    }
}

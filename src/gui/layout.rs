// SPDX-License-Identifier: GPL-3.0-only
use crate::agent::{identity::LogicalBounds, settings::PicturePosition};

pub(super) struct Layout<'a> {
    pub screens: Vec<(&'a String, LogicalBounds)>,
    pub peer: LogicalBounds,
}

pub(super) fn arrange<'a>(
    screens: &'a [(String, LogicalBounds)],
    selected: Option<&str>,
    position: PicturePosition,
    width: f32,
    height: f32,
) -> Option<Layout<'a>> {
    use PicturePosition::{Bottom, Left, Right, Top};
    let (_, active) = screens
        .iter()
        .find(|(id, _)| Some(id.as_str()) == selected)
        .or_else(|| screens.first())?;
    let mut peer = *active;
    let left = screens.iter().map(|(_, b)| b.x).fold(active.x, f64::min);
    let top = screens.iter().map(|(_, b)| b.y).fold(active.y, f64::min);
    let right = screens
        .iter()
        .map(|(_, b)| b.x + b.width)
        .fold(active.x + active.width, f64::max);
    let bottom = screens
        .iter()
        .map(|(_, b)| b.y + b.height)
        .fold(active.y + active.height, f64::max);
    // Snap to the selected screen; move outward only past displays in the same lane.
    match position {
        Left => peer.x += active.width,
        Right => peer.x -= peer.width,
        Top => peer.y += active.height,
        Bottom => peer.y -= peer.height,
    }
    for _ in screens {
        let Some((_, b)) = screens.iter().find(|(_, b)| {
            peer.x < b.x + b.width
                && b.x < peer.x + peer.width
                && peer.y < b.y + b.height
                && b.y < peer.y + peer.height
        }) else {
            break;
        };
        match position {
            Left => peer.x = b.x + b.width,
            Right => peer.x = b.x - peer.width,
            Top => peer.y = b.y + b.height,
            Bottom => peer.y = b.y - peer.height,
        }
    }
    let x0 = left.min(peer.x);
    let y0 = top.min(peer.y);
    let span_x = (right.max(peer.x + peer.width) - x0).max(1.);
    let span_y = (bottom.max(peer.y + peer.height) - y0).max(1.);
    let width = f64::from(width.max(200.));
    let scale = ((width - 48.) / span_x).min((f64::from(height) - 40.) / span_y);
    let rect = |b: &LogicalBounds| {
        let x = (width - span_x * scale) / 2. + (b.x - x0) * scale;
        let y = (f64::from(height) - span_y * scale) / 2. + (b.y - y0) * scale;
        LogicalBounds {
            x,
            y,
            width: b.width * scale,
            height: b.height * scale,
        }
    };
    Some(Layout {
        screens: screens.iter().map(|(id, b)| (id, rect(b))).collect(),
        peer: rect(&peer),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stacked_lg_screens_only_displace_peer_in_the_same_lane() {
        let screen = |x, y, width, height| LogicalBounds {
            x,
            y,
            width,
            height,
        };
        let screens = vec![
            ("lg1".into(), screen(-100., -20., 100., 60.)),
            ("lg2".into(), screen(-100., 40., 100., 60.)),
            ("samsung".into(), screen(0., 0., 160., 80.)),
        ];
        for side in [
            PicturePosition::Top,
            PicturePosition::Bottom,
            PicturePosition::Left,
            PicturePosition::Right,
        ] {
            let layout = arrange(&screens, Some("samsung"), side, 640., 330.).unwrap();
            let s = layout.screens[2].1;
            let lg = layout.screens[0].1;
            let p = layout.peer;
            let (actual, expected) = match side {
                PicturePosition::Top => (p.y, s.y + s.height),
                PicturePosition::Bottom => (p.y + p.height, s.y),
                PicturePosition::Left => (p.x, s.x + s.width),
                PicturePosition::Right => (p.x + p.width, lg.x),
            };
            assert!((actual - expected).abs() < 1e-8);
            assert!(p.x >= 0. && p.y >= 0. && p.x + p.width <= 640. && p.y + p.height <= 330.);
        }
    }
}

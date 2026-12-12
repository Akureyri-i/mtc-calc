//! The minimap's and the full map's containers, found on screen once per display configuration to
//! check the rules (`UiLayout::map_container`) on this machine. A view not yet found is looked for
//! (`mtc_vision::locate`, a few thousand pixels read back in thin strips) at most every
//! `TRY_INTERVAL_MS` until `AGREE_COUNT` results agree, and its difference from the rule is logged.
//! The rules are the game's own and land on its pixels: a box found within `RULE_PX` of them
//! confirms them and they stay in use; one further off replaces them. The reference configuration
//! keeps its own.
//!
//! A minimap found its rule's size but well off its place says the whole picture sits that far off
//! where the window geometry puts the client (a capture that includes part of a maximised window's
//! off-screen border, for one): `place` moves the client origin by it, so every region read by the
//! rules moves too.


use mtc_vision::FrameView;
use mtc_vision::layout::{Located, Placement, UiLayout};
use mtc_vision::locate;
use mtc_vision::map::geometry::MapView;

/// Milliseconds between tries, by the frames' clock (so a replay tries as live did).
const TRY_INTERVAL_MS: u64 = 250;
/// Results within `AGREE_PX` of their median on left, top and side needed to take one: in testing
/// a lone wrong box (14 px off) came up once among 661 found.
const AGREE_COUNT: usize = 3;
const AGREE_PX: f64 = 1.0;
/// Results kept per view while waiting for agreement.
const KEEP: usize = 9;
/// A box found this near the rule's on left, top and side is the rule's: what the search itself
/// is off by.
const RULE_PX: f64 = 1.5;
/// A minimap found this far (px) from its rule, at its rule's size within `PICTURE_SIDE_PX`, moves
/// the whole picture: on 32 measured configurations it was within 1.2 px of the rule, and players'
/// runs within 0.6 px but for one machine's 8 px.
const PICTURE_OFFSET_MIN: f64 = 2.5;
const PICTURE_SIDE_PX: f64 = 2.0;

const VIEWS: [(MapView, &str); 2] = [(MapView::Mini, "minimap"), (MapView::Full, "full map")];

type Container = (f64, f64, f64);

pub struct Locator {
    layout: UiLayout,
    located: Located,
    seen: [Vec<Container>; 2],
    last_try: Option<u64>,
    /// What was found at configurations seen before (a window going back to a size).
    found: Vec<(UiLayout, Located)>,
    /// The picture offset last logged (to log a change once).
    told_offset: (i32, i32),
}

impl Locator {
    pub fn new() -> Self {
        Self { layout: UiLayout::REFERENCE, located: Located::NONE, seen: [Vec::new(), Vec::new()], last_try: None, found: Vec::new(), told_offset: (0, 0) }
    }

    fn switch_to(&mut self, layout: UiLayout) {
        if layout == self.layout {
            return;
        }
        if !self.layout.is_reference() {
            let (layout, located) = (self.layout, self.located);
            self.found.retain(|(l, _)| *l != layout);
            self.found.push((layout, located));
        }
        self.layout = layout;
        self.located = self.found.iter().find(|(l, _)| *l == layout).map_or(Located::NONE, |e| e.1);
        self.seen = [Vec::new(), Vec::new()];
        self.last_try = None;
    }

    /// The containers found at `layout` so far.
    pub fn located(&mut self, layout: UiLayout) -> Located {
        self.switch_to(layout);
        self.located
    }

    /// How far the whole picture sits from where the window geometry puts the client: the minimap's
    /// offset from its rule when it is found at the rule's size and well off its place, else none.
    pub fn picture_offset(&self) -> (i32, i32) {
        let Some((x, y, side)) = self.located.mini else { return (0, 0) };
        let (rx, ry, rside) = self.layout.map_container(MapView::Mini);
        let (dx, dy) = (x - rx, y - ry);
        if (side - rside).abs() > PICTURE_SIDE_PX || dx.abs().max(dy.abs()) < PICTURE_OFFSET_MIN {
            return (0, 0);
        }
        (dx.round() as i32, dy.round() as i32)
    }

    /// `placement` (built from the window geometry: its origin is where the rules and `take` work
    /// from) with the containers found at its configuration and the picture's offset applied: the
    /// origin moved by it and the containers given from the moved origin.
    pub fn place(&mut self, placement: &mut Placement) {
        let located = self.located(placement.layout);
        let (dx, dy) = self.picture_offset();
        if (dx, dy) != self.told_offset {
            log::info!("The picture sits ({dx:+}, {dy:+}) px from where the window geometry puts the client (the minimap found there at its rule's size): every region moves with it");
            crate::diag::note(crate::diag::Event::PictureOffset((dx, dy)));
            self.told_offset = (dx, dy);
        }
        let layout = placement.layout;
        let moved = |view: MapView| {
            let (rx, ry, rside) = layout.map_container(view);
            let (x, y, side) = located.get(view)?;
            let (x, y) = (x - f64::from(dx), y - f64::from(dy));
            let confirmed = (x - rx).abs() <= RULE_PX && (y - ry).abs() <= RULE_PX && (side - rside).abs() <= RULE_PX;
            (!confirmed).then_some((x, y, side))
        };
        placement.origin = (placement.origin.0 + dx, placement.origin.1 + dy);
        placement.located = Located { mini: moved(MapView::Mini), full: moved(MapView::Full) };
    }

    /// The client rectangles to read back this frame for the views not found yet (none at the
    /// reference, once all are found, or within `TRY_INTERVAL_MS` of the last try), at `now_ms`.
    pub fn wanted(&mut self, layout: UiLayout, now_ms: u64) -> Vec<(i32, i32, i32, i32)> {
        self.switch_to(layout);
        if layout.is_reference() || self.last_try.is_some_and(|t| now_ms.saturating_sub(t) < TRY_INTERVAL_MS) {
            return Vec::new();
        }
        let missing: Vec<MapView> = VIEWS.iter().filter(|(v, _)| self.located.get(*v).is_none()).map(|(v, _)| *v).collect();
        if missing.is_empty() {
            return Vec::new();
        }
        self.last_try = Some(now_ms);
        missing.into_iter().flat_map(|v| locate::probes(&layout, v)).collect()
    }

    /// Looks for the views not found yet on `views` (the read-back strips, or a whole frame) at
    /// `origin`; true when a container was taken.
    pub fn take(&mut self, views: &[FrameView], origin: (i32, i32)) -> bool {
        let mut changed = false;
        for (i, (view, name)) in VIEWS.iter().enumerate() {
            if self.located.get(*view).is_some() {
                continue;
            }
            let Some(found) = locate::container(views, origin, &self.layout, *view) else { continue };
            let seen = &mut self.seen[i];
            seen.push(found);
            if seen.len() > KEEP {
                seen.remove(0);
            }
            let Some(agreed) = agreed(seen) else { continue };
            let rule = self.layout.map_container(*view);
            log::info!(
                "Located: {name} on screen at ({:.1}, {:.1}), side {:.1}; the rule gives ({:.1}, {:.1}), {:.1}; off by ({:+.1}, {:+.1}), {:+.1} px",
                agreed.0, agreed.1, agreed.2, rule.0, rule.1, rule.2, agreed.0 - rule.0, agreed.1 - rule.1, agreed.2 - rule.2
            );
            let round = |x: f64| (x * 10.0).round() / 10.0;
            crate::diag::note(crate::diag::Event::Container(*view == MapView::Full, [round(agreed.0 - rule.0), round(agreed.1 - rule.1), round(agreed.2 - rule.2)]));
            match view {
                MapView::Mini => self.located.mini = Some(agreed),
                _ => self.located.full = Some(agreed),
            }
            changed = true;
        }
        changed
    }
}

/// The mean of the results within `AGREE_PX` of the median on every coordinate, when there are
/// `AGREE_COUNT` of them.
fn agreed(seen: &[Container]) -> Option<Container> {
    if seen.len() < AGREE_COUNT {
        return None;
    }
    let median = |f: fn(&Container) -> f64| {
        let mut v: Vec<f64> = seen.iter().map(f).collect();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let m = (median(|c| c.0), median(|c| c.1), median(|c| c.2));
    let near: Vec<&Container> = seen.iter().filter(|c| (c.0 - m.0).abs() <= AGREE_PX && (c.1 - m.1).abs() <= AGREE_PX && (c.2 - m.2).abs() <= AGREE_PX).collect();
    if near.len() < AGREE_COUNT {
        return None;
    }
    let n = near.len() as f64;
    Some((near.iter().map(|c| c.0).sum::<f64>() / n, near.iter().map(|c| c.1).sum::<f64>() / n, near.iter().map(|c| c.2).sum::<f64>() / n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimap found at its rule's size but 8 px down moves the whole picture: the origin moves
    /// by it and the rules hold from there. Within the search's own error the rules stay; at
    /// another size the box found is used and nothing moves.
    #[test]
    fn a_minimap_well_off_its_place_moves_the_picture() {
        let layout = UiLayout { width: 2560, height: 1369, dpi: 96 };
        let (rx, ry, side) = layout.map_container(MapView::Mini);
        let mut locator = Locator::new();
        locator.switch_to(layout);
        let placed = |locator: &mut Locator| {
            let mut p = Placement::new((0, 23), layout);
            locator.place(&mut p);
            p
        };
        locator.located.mini = Some((rx + 1.0, ry + 8.0, side));
        let p = placed(&mut locator);
        assert_eq!((p.origin, p.located), ((1, 31), Located::NONE));
        locator.located.mini = Some((rx + 1.2, ry - 0.8, side));
        let p = placed(&mut locator);
        assert_eq!((p.origin, p.located), ((0, 23), Located::NONE), "the search's own error");
        locator.located.mini = Some((rx, ry + 8.0, side + 6.0));
        let p = placed(&mut locator);
        assert_eq!((p.origin, p.located.mini), ((0, 23), Some((rx, ry + 8.0, side + 6.0))), "another size: not the same picture moved");
    }

    #[test]
    fn a_lone_wrong_box_is_not_taken() {
        assert_eq!(agreed(&[(10.0, 20.0, 300.0), (10.2, 20.1, 300.0)]), None);
        assert_eq!(agreed(&[(10.0, 20.0, 300.0), (24.0, 20.0, 300.0), (10.4, 20.0, 299.6)]), None);
        let a = agreed(&[(10.0, 20.0, 300.0), (24.0, 20.0, 300.0), (10.4, 20.0, 299.6), (10.2, 20.2, 300.2)]).expect("three agree");
        assert!((a.0 - 10.2).abs() < 1e-9 && (a.2 - 299.933).abs() < 1e-3);
    }
}

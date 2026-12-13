//! Checking the minimap's and the full map's containers on screen once per display configuration
//! against the game's layout rules (`UiLayout::map_container`). A view not yet found is looked for
//! (`mtc_vision::locate`, a few thousand pixels read back in thin strips) at most every
//! `TRY_INTERVAL_MS` until `AGREE_COUNT` results agree, and its difference from the rule is logged.
//! The rules themselves stay in use for every container; the reference configuration skips the
//! search.
//!
//! A minimap found at its rule's size (within `PICTURE_SIDE_PX`) but well off its place says the
//! whole picture sits that far off where the window geometry puts the client (a capture that
//! includes part of a maximised window's off-screen border, for one): `place` moves the client
//! origin by it, so every region read by the rules moves too. Minimap candidates of another size
//! are rejected as background false matches so they neither corrupt coordinates nor block finding a
//! real offset later; full-map checks run only while an unzoomed full map is on screen.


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
    last_try: [Option<u64>; 2],
    pending: [bool; 2],
    /// What was found at configurations seen before (a window going back to a size).
    found: Vec<(UiLayout, Located)>,
    /// The picture offset last logged (to log a change once).
    told_offset: (i32, i32),
}

impl Locator {
    pub fn new() -> Self {
        Self { layout: UiLayout::REFERENCE, located: Located::NONE, seen: [Vec::new(), Vec::new()], last_try: [None, None], pending: [false; 2], found: Vec::new(), told_offset: (0, 0) }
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
        self.last_try = [None, None];
        self.pending = [false; 2];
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
    /// from) with the picture's offset applied: the origin moves by it and the rules keep placing
    /// every container (`Located::NONE`).
    pub fn place(&mut self, placement: &mut Placement) {
        self.switch_to(placement.layout);
        let (dx, dy) = self.picture_offset();
        if (dx, dy) != self.told_offset {
            log::info!("The picture sits ({dx:+}, {dy:+}) px from where the window geometry puts the client (the minimap found there at its rule's size): every region moves with it");
            crate::diag::note(crate::diag::Event::PictureOffset((dx, dy)));
            self.told_offset = (dx, dy);
        }
        placement.origin = (placement.origin.0 + dx, placement.origin.1 + dy);
        placement.located = Located::NONE;
    }

    /// The client rectangles to read back this frame for the views not found yet (none at the
    /// reference, once found, or within `TRY_INTERVAL_MS` of that view's last try), at `now_ms`.
    /// Full-map probes are requested only while `full_open` (an unzoomed V1 is on screen).
    pub fn wanted(&mut self, layout: UiLayout, full_open: bool, now_ms: u64) -> Vec<(i32, i32, i32, i32)> {
        self.switch_to(layout);
        self.pending = [false; 2];
        if layout.is_reference() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (i, (view, _)) in VIEWS.iter().enumerate() {
            if self.located.get(*view).is_some() {
                continue;
            }
            if *view == MapView::Full && !full_open {
                continue;
            }
            if self.last_try[i].is_some_and(|t| now_ms.saturating_sub(t) < TRY_INTERVAL_MS) {
                continue;
            }
            self.last_try[i] = Some(now_ms);
            self.pending[i] = true;
            out.extend(locate::probes(&layout, *view));
        }
        out
    }

    /// Looks for the views requested by the last `wanted` call on `views` (the read-back strips,
    /// or a whole frame) at `origin`; true when the whole-picture offset changed (`picture_offset`).
    /// Full-map checks run only while `full_open` and are recorded for diagnostics without altering
    /// `placement`.
    pub fn take(&mut self, views: &[FrameView], origin: (i32, i32), full_open: bool) -> bool {
        let before = self.picture_offset();
        let pending = std::mem::replace(&mut self.pending, [false; 2]);
        for (i, (view, name)) in VIEWS.iter().enumerate() {
            if !pending[i] || self.located.get(*view).is_some() {
                continue;
            }
            if *view == MapView::Full && !full_open {
                continue;
            }
            let Some(found) = locate::container(views, origin, &self.layout, *view) else { continue };
            let rule = self.layout.map_container(*view);
            if *view == MapView::Mini && (found.2 - rule.2).abs() > PICTURE_SIDE_PX {
                continue;
            }
            let seen = &mut self.seen[i];
            seen.push(found);
            if seen.len() > KEEP {
                seen.remove(0);
            }
            let Some(agreed) = agreed(seen) else { continue };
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
        }
        self.picture_offset() != before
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

    /// Renders a uniform bright client frame with a translucent dark square (0.53 brightness) at
    /// `(left, top, side)`.
    fn frame_with_box(layout: UiLayout, (left, top, side): (f64, f64, f64)) -> Vec<u8> {
        let (w, h) = (layout.width as usize, layout.height as usize);
        let mut rgb = vec![200u8; w * h * 3];
        let (x0, y0) = (left.round() as i32, top.round() as i32);
        let (x1, y1) = ((left + side).round() as i32, (top + side).round() as i32);
        for y in y0.max(0)..y1.min(h as i32) {
            for x in x0.max(0)..x1.min(w as i32) {
                let p = (y as usize * w + x as usize) * 3;
                rgb[p] = 106;
                rgb[p + 1] = 106;
                rgb[p + 2] = 106;
            }
        }
        rgb
    }

    /// A minimap found at its rule's size but 8 px down moves the whole picture: the origin moves
    /// by it and the rules keep placing every container (`Located::NONE`). A box of another size,
    /// or a full map off its rule, never overrides the rules.
    #[test]
    fn a_minimap_well_off_its_place_moves_the_picture() {
        let layout = UiLayout { width: 2560, height: 1369, dpi: 96 };
        let (rx, ry, side) = layout.map_container(MapView::Mini);
        let (fx, fy, fside) = layout.map_container(MapView::Full);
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
        locator.located.full = Some((fx + 9.6, fy + 2.6, fside - 7.7));
        let p = placed(&mut locator);
        assert_eq!((p.origin, p.located), ((0, 23), Located::NONE), "false-sized or full-map hits never replace the rules");
    }

    /// Background edges that form a wrong-sized square near the minimap are ignored, so a later
    /// real minimap shifted by a picture offset is still found and applied.
    #[test]
    fn wrong_sized_minimap_is_rejected_and_does_not_block_real_offset() {
        let layout = UiLayout { width: 1920, height: 1080, dpi: 96 };
        let (rx, ry, rside) = layout.map_container(MapView::Mini);
        let mut locator = Locator::new();
        let bogus = frame_with_box(layout, (rx + 7.0, ry + 2.0, rside - 8.5));
        let bogus_view = FrameView::rgb(&bogus, layout.width, layout.height);
        for k in 0..4u64 {
            assert!(!locator.wanted(layout, false, k * 300).is_empty());
            assert!(!locator.take(&[bogus_view], (0, 0), false));
        }
        assert_eq!(locator.located.mini, None);
        assert_eq!(locator.picture_offset(), (0, 0));

        let real = frame_with_box(layout, (rx - 1.0, ry - 9.0, rside));
        let real_view = FrameView::rgb(&real, layout.width, layout.height);
        let mut changed = false;
        for k in 4..8u64 {
            if !locator.wanted(layout, false, k * 300).is_empty() && locator.take(&[real_view], (0, 0), false) {
                changed = true;
                break;
            }
        }
        assert!(changed);
        assert_eq!(locator.picture_offset(), (-1, -9));
    }

    /// Full-map probes are skipped while V1 is closed or zoomed; even when an off-rule full-map
    /// box is logged while V1 is open, `place` keeps `Located::NONE`.
    #[test]
    fn full_map_is_ignored_while_closed_and_never_overrides_rules() {
        let layout = UiLayout { width: 1920, height: 1080, dpi: 96 };
        let (fx, fy, fside) = layout.map_container(MapView::Full);
        let mut locator = Locator::new();
        // Mark minimap already settled so only full-map probes are under test.
        locator.switch_to(layout);
        locator.located.mini = Some(layout.map_container(MapView::Mini));
        let shifted_full = frame_with_box(layout, (fx + 9.6, fy + 2.6, fside - 7.7));
        let view = FrameView::rgb(&shifted_full, layout.width, layout.height);
        for k in 0..4u64 {
            assert!(locator.wanted(layout, false, k * 300).is_empty());
            assert!(!locator.take(&[view], (0, 0), false));
        }
        assert_eq!(locator.located.full, None);

        for k in 4..8u64 {
            if !locator.wanted(layout, true, k * 300).is_empty() {
                assert!(!locator.take(&[view], (0, 0), true), "full-map check never changes picture_offset");
            }
        }
        assert!(locator.located.full.is_some());
        let mut p = Placement::new((0, 0), layout);
        locator.place(&mut p);
        assert_eq!((p.origin, p.located), ((0, 0), Located::NONE));
    }

    #[test]
    fn a_lone_wrong_box_is_not_taken() {
        assert_eq!(agreed(&[(10.0, 20.0, 300.0), (10.2, 20.1, 300.0)]), None);
        assert_eq!(agreed(&[(10.0, 20.0, 300.0), (24.0, 20.0, 300.0), (10.4, 20.0, 299.6)]), None);
        let a = agreed(&[(10.0, 20.0, 300.0), (24.0, 20.0, 300.0), (10.4, 20.0, 299.6), (10.2, 20.2, 300.2)]).expect("three agree");
        assert!((a.0 - 10.2).abs() < 1e-9 && (a.2 - 299.933).abs() < 1e-3);
    }
}

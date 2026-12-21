//! The weapon box's place on this client, and with it the ammo bar's and the loading UI's: the
//! group drawn under the box's rule (`UiLayout::bottom`). On a configuration the rule was not
//! measured on the group can sit higher or lower as a whole. Where it sits is a constant of the
//! configuration, so it is measured only where the box shows as it does at the gunner seat (the
//! angle readout read on the same frame, no map or sight over the screen: the full map folds the
//! ammo bar and moves the box down), from `SETTLE_MS` after the configuration changed: found at the
//! same rows a few times in a row (where it is looked for, or `WEAPON_BOX_FIND_REACH` rows around),
//! the group is placed there and settled, and not measured again at this configuration. The
//! readout is found apart (`readout_rows`): neither part's place is taken from the other's.

use mtc_vision::layout::Placement;
use mtc_vision::loading::{FULL_MAP_WEAPON_SHIFT, find_weapon_box_row, weapon_box, weapon_column_box_beside_any};
use mtc_vision::view::FrameView;

use crate::readout_rows::SETTLE_MS;

/// A measurement at most this often, and only once the gunner's view has held this long (the ammo
/// bar unfolds over a moment after the full map closes).
const TRY_INTERVAL_MS: u64 = 1000;
const VIEW_HELD_MS: u64 = 1000;
/// Finds in a row, within `AGREE_ROWS` of each other, that settle the group's place.
const AGREEING: u32 = 3;
const AGREE_ROWS: i32 = 1;

#[derive(Default)]
pub struct BottomLocator {
    /// Rows (reference geometry) the group sits off its rule.
    shift: i32,
    settled: bool,
    /// From when the configuration's UI is taken as laid out.
    settled_from: u64,
    /// The latest find and how many agreed in a row.
    candidate: Option<(i32, u32)>,
    last_try: Option<u64>,
    /// Since when the gunner's view has shown without a break.
    view_since: Option<u64>,
    /// When the loading UI's region was last looked at, and when the weapon box was last found
    /// anywhere the game's settings put it: above the bar, above a folded bar, right of it.
    last_observed: Option<u64>,
    box_seen: Option<u64>,
}

impl BottomLocator {
    /// Another configuration: the place remembered for it, else the rule's. `changed_at`: when the
    /// configuration changed (`ReadoutRows::reset`).
    pub fn reset(&mut self, changed_at: Option<u64>, remembered: Option<i32>) {
        *self = Self { shift: remembered.unwrap_or(0), settled_from: changed_at.map_or(0, |t| t + SETTLE_MS), ..Self::default() };
    }

    /// The group's shift (columns, rows) at the reference geometry.
    pub fn shift(&self) -> (i32, i32) {
        (0, self.shift)
    }

    pub fn settled(&self) -> bool {
        self.settled
    }

    /// Whether the loading UI's region was looked at within `within_ms`, and whether the weapon box
    /// was found in it then.
    pub fn box_watch(&self, now_ms: u64, within_ms: u64) -> (bool, bool) {
        let recent = |t: Option<u64>| t.is_some_and(|t| now_ms.saturating_sub(t) <= within_ms);
        (recent(self.last_observed), recent(self.box_seen))
    }

    /// `placement` with the group read where it sits.
    pub fn place(&self, placement: &Placement) -> Placement {
        placement.bottom_moved(self.shift())
    }

    /// One read of the loading UI's region (`view`, read where the group is placed, its client at
    /// `origin`). `gunner_view`: the box shows as at the gunner seat on this frame (`BottomLocator`).
    /// The new shift when the group moved.
    pub fn observe(&mut self, view: &FrameView, origin: (i32, i32), gunner_view: bool, now_ms: u64) -> Option<i32> {
        self.last_observed = Some(now_ms);
        let in_place = weapon_box(view, origin).is_some();
        if in_place || weapon_box(view, (origin.0, origin.1 + FULL_MAP_WEAPON_SHIFT)).is_some() || weapon_column_box_beside_any(view, origin) {
            self.box_seen = Some(now_ms);
        }
        self.view_since = if gunner_view { self.view_since.or(Some(now_ms)) } else { None };
        let held = self.view_since.is_some_and(|t| now_ms.saturating_sub(t) >= VIEW_HELD_MS);
        if self.settled || !held || now_ms < self.settled_from || self.last_try.is_some_and(|t| now_ms.saturating_sub(t) < TRY_INTERVAL_MS) {
            return None;
        }
        self.last_try = Some(now_ms);
        let Some(off) = (if in_place { Some(0) } else { find_weapon_box_row(view, origin) }) else {
            self.candidate = None;
            return None;
        };
        let at = self.shift + off;
        let count = match self.candidate {
            Some((seen, n)) if (seen - at).abs() <= AGREE_ROWS => n + 1,
            _ => 1,
        };
        if count < AGREEING {
            self.candidate = Some((at, count));
            return None;
        }
        self.candidate = None;
        self.settled = true;
        if at == self.shift {
            return None;
        }
        self.shift = at;
        crate::diag::note(crate::diag::Event::BottomShift(at));
        log::info!("The weapon box with the ammo bar and the loading UI sits {at:+} rows from its rule (found {off:+} rows off where it was looked for at the gunner seat): settled for this configuration");
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame with the weapon box drawn `dy` rows below its rule (client at (0, 34)).
    fn frame_with_box(dy: i32) -> Vec<u8> {
        let (w, h) = (2560usize, 1400usize);
        let mut data = vec![30u8; w * h * 3];
        let mut line = |y: i32| {
            for x in 1100..1460 {
                let i = (y as usize * w + x) * 3;
                data[i..i + 3].copy_from_slice(&[226, 174, 70]);
            }
        };
        line(34 + 1149 + dy);
        line(34 + 1149 + 36 + dy);
        data
    }

    fn view(data: &[u8]) -> FrameView<'_> {
        FrameView { data, format: mtc_vision::PixelFormat::Rgb, origin: (0, 0), width: 2560, height: 1400, stride: 2560 * 3 }
    }

    /// Found 12 rows low three times a second apart at the gunner seat once the configuration
    /// settled, the group moves by 12 and stays: not measured again.
    #[test]
    fn a_box_found_off_its_rule_moves_the_group_once() {
        let low = frame_with_box(12);
        let mut b = BottomLocator::default();
        b.reset(Some(0), None);
        assert_eq!(b.observe(&view(&low), (0, 34), true, 1000), None, "still settling");
        assert_eq!(b.observe(&view(&low), (0, 34), true, 3000), None);
        assert!(!b.settled());
        assert_eq!(b.observe(&view(&low), (0, 34), true, 3500), None, "a second try waits");
        assert_eq!(b.observe(&view(&low), (0, 34), true, 4000), None);
        assert_eq!(b.observe(&view(&low), (0, 34), true, 5000), Some(12));
        assert_eq!(b.shift(), (0, 12));
        assert!(b.settled());
        let lower = frame_with_box(30);
        for t in [6000, 7000, 8000, 9000] {
            assert_eq!(b.observe(&view(&lower), (0, 34), true, t), None, "settled");
        }
        assert_eq!(b.shift(), (0, 12));
    }

    /// With the full map open (not the gunner seat's view) the box found lower is not measured; at
    /// its place at the gunner seat three times, the rule is settled.
    #[test]
    fn the_group_is_measured_only_in_the_gunner_view() {
        let folded = frame_with_box(35);
        let mut b = BottomLocator::default();
        b.reset(Some(0), None);
        for t in [3000, 4000, 5000, 6000] {
            assert_eq!(b.observe(&view(&folded), (0, 34), false, t), None);
        }
        assert!(!b.settled());
        let placed = frame_with_box(0);
        for t in [7000, 8000, 9000, 10000] {
            assert_eq!(b.observe(&view(&placed), (0, 34), true, t), None);
        }
        assert!(b.settled(), "the view held from 7 s, measured at 8, 9 and 10 s");
        assert_eq!(b.observe(&view(&folded), (0, 34), true, 11000), None);
        assert_eq!(b.shift(), (0, 0));
    }

    /// Right after the full map closes the bar is still unfolding: the view has to hold a second
    /// before a find counts.
    #[test]
    fn the_view_has_to_hold_before_a_find_counts() {
        let mut b = BottomLocator::default();
        b.reset(None, None);
        let unfolding = frame_with_box(-3);
        let placed = frame_with_box(-9);
        assert_eq!(b.observe(&view(&unfolding), (0, 34), true, 0), None);
        assert_eq!(b.observe(&view(&unfolding), (0, 34), true, 500), None);
        for t in [1000, 2000] {
            assert_eq!(b.observe(&view(&placed), (0, 34), true, t), None);
        }
        assert_eq!(b.observe(&view(&placed), (0, 34), true, 3000), Some(-9));
    }

    /// A remembered place is where the group is read from the start.
    #[test]
    fn a_remembered_place_is_used_at_once() {
        let mut b = BottomLocator::default();
        b.reset(None, Some(-7));
        assert_eq!(b.shift(), (0, -7));
        assert!(!b.settled());
    }

    /// One line alone (no bottom frame line under it) is not the box.
    #[test]
    fn a_lone_line_is_not_the_box() {
        let (w, h) = (2560usize, 1400usize);
        let mut data = vec![30u8; w * h * 3];
        for x in 1100..1460 {
            let i = ((34 + 1149 + 10) * w + x) * 3;
            data[i..i + 3].copy_from_slice(&[226, 174, 70]);
        }
        assert_eq!(find_weapon_box_row(&view(&data), (0, 34)), None);
        assert_eq!(find_weapon_box_row(&view(&frame_with_box(-20)), (0, 34)), Some(-20));
    }
}

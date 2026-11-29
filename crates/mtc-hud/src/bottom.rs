//! The bottom group's place on this client: where the gunner's weapon box is found when it is not
//! near its rule. The angle readout, the ammo bar, the weapon box and the loading UI are drawn
//! together under one rule (`UiLayout::bottom`); on a configuration the rule was not measured on
//! the group can sit higher or lower as a whole, and every one of them is then looked for in the
//! wrong rows. The weapon box is the group's easiest part to find (an amber frame of known
//! height), so it is looked for over a wider band and, found off its rule the same way a few times
//! in a row, the whole group is moved by that much (`place`).

use mtc_vision::layout::Placement;
use mtc_vision::loading::{find_weapon_box_row, weapon_box};
use mtc_vision::view::FrameView;

/// The wider search runs at most this often while the box is not near its place.
const TRY_INTERVAL_MS: u64 = 1000;
/// Finds in a row, within `AGREE_ROWS` of each other, before the group is moved.
const AGREEING: u32 = 3;
const AGREE_ROWS: i32 = 1;

#[derive(Default)]
pub struct BottomLocator {
    /// Rows (reference geometry) the group is moved from its rule.
    shift: i32,
    /// The latest find off the current place and how many agreed in a row.
    candidate: Option<(i32, u32)>,
    last_try: Option<u64>,
    /// When the loading UI's region was last looked at, and when the weapon box was last found in
    /// it (near its place, or off it by the wider search).
    last_observed: Option<u64>,
    box_seen: Option<u64>,
}

impl BottomLocator {
    /// Another configuration: back to the rule.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The group's shift (columns, rows) at the reference geometry.
    pub fn shift(&self) -> (i32, i32) {
        (0, self.shift)
    }

    /// Whether the loading UI's region was looked at within `within_ms`, and whether the weapon box
    /// was found in it then.
    pub fn box_watch(&self, now_ms: u64, within_ms: u64) -> (bool, bool) {
        let recent = |t: Option<u64>| t.is_some_and(|t| now_ms.saturating_sub(t) <= within_ms);
        (recent(self.last_observed), recent(self.box_seen))
    }

    /// Moves the placement's bottom group to where it was found.
    pub fn place(&self, placement: &mut Placement) {
        placement.bottom_shift = self.shift();
    }

    /// One read of the loading UI's region (`view`, read where the current placement puts the
    /// group, its client at `origin`): when the weapon box is not where it should be, the band
    /// around it is searched (at most every `TRY_INTERVAL_MS`). True when the group moved.
    pub fn observe(&mut self, view: &FrameView, origin: (i32, i32), now_ms: u64) -> bool {
        self.last_observed = Some(now_ms);
        if weapon_box(view, origin).is_some() {
            self.box_seen = Some(now_ms);
            self.candidate = None;
            return false;
        }
        if self.last_try.is_some_and(|t| now_ms.saturating_sub(t) < TRY_INTERVAL_MS) {
            return false;
        }
        self.last_try = Some(now_ms);
        let Some(off) = find_weapon_box_row(view, origin) else {
            self.candidate = None;
            return false;
        };
        self.box_seen = Some(now_ms);
        let count = match self.candidate {
            Some((seen, n)) if (seen - off).abs() <= AGREE_ROWS => n + 1,
            _ => 1,
        };
        if count < AGREEING {
            self.candidate = Some((off, count));
            return false;
        }
        self.candidate = None;
        self.shift += off;
        crate::diag::note(crate::diag::Event::BottomShift(self.shift));
        log::info!(
            "The bottom group (readout, ammo bar, loading UI) sits {:+} px from its rule (the weapon box found {off:+} px off where it was looked for): every region of it moves with it",
            self.shift
        );
        true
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

    /// Found 12 rows low three times a second apart, the group moves by 12; at its place nothing
    /// is looked for.
    #[test]
    fn a_box_found_off_its_rule_moves_the_group() {
        let low = frame_with_box(12);
        let mut b = BottomLocator::default();
        assert!(!b.observe(&view(&low), (0, 34), 0));
        assert!(!b.observe(&view(&low), (0, 34), 500), "a second try waits");
        assert!(!b.observe(&view(&low), (0, 34), 1000));
        assert!(b.observe(&view(&low), (0, 34), 2000));
        assert_eq!(b.shift(), (0, 12));
        let placed = frame_with_box(0);
        assert!(!b.observe(&view(&placed), (0, 34), 3000));
        assert_eq!(b.shift(), (0, 12));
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

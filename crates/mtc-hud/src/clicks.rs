//! The right clicks a recording logged, fed to the map pipeline in a replay as they come live: a
//! marker's deletion needs a recent one, and one on V1 away from any marker places a marker (the
//! player's letter is learned from it).
//!
//! Whether the cursor was on a marker is taken from the frame saved before the click: saved
//! frames are sparse, and the one after a placement may already show the new marker under the
//! cursor.

use std::collections::VecDeque;

use mtc_dataset::{MouseKind, Session};

use crate::maps::MapInput;

/// One right click as the replay took it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Click {
    /// Session time (ms).
    pub t_ms: u64,
    /// Cursor in frame coordinates.
    pub pos: (i32, i32),
    /// V1 was up in the frame before.
    pub v1: bool,
    /// That frame showed "Remove marker".
    pub on_marker: bool,
}

impl Click {
    /// What the click does by the game's rules, for the log.
    pub fn note(&self) -> &'static str {
        match (self.v1, self.on_marker) {
            (false, _) => "the full map is not up",
            (true, true) => "on a marker (removes it)",
            (true, false) => "off any marker (places one)",
        }
    }
}

pub struct RightClicks {
    /// The session has a mouse log: no click logged means none was made.
    logged: bool,
    /// Session time (ms) and cursor (frame px), oldest first.
    pending: VecDeque<(u64, (i32, i32))>,
    last: Option<u64>,
    /// The latest placement: when, and where on the reference map container.
    placed: Option<(u64, (f64, f64))>,
    /// The latest right click on V1, whatever it did: when, and where.
    on_v1: Option<(u64, (f64, f64))>,
}

impl RightClicks {
    pub fn of(session: &Session) -> Self {
        let downs = session.mouse().into_iter().filter(|(_, e)| e.kind == MouseKind::Right && e.down).map(|(t, e)| (t, e.pos));
        Self::new(session.has_mouse_log(), downs.collect())
    }

    pub fn new(logged: bool, clicks: Vec<(u64, (i32, i32))>) -> Self {
        Self { logged, pending: clicks.into(), last: None, placed: None, on_v1: None }
    }

    /// The clicks up to `t_ms`, oldest first. `v1`, `on_marker`: what the frame before showed;
    /// `to_map`: frame px to the reference map container.
    pub fn take(&mut self, t_ms: u64, v1: bool, on_marker: bool, to_map: impl Fn((i32, i32)) -> (f64, f64)) -> Vec<Click> {
        let mut taken = Vec::new();
        while let Some(&(t, pos)) = self.pending.front().filter(|(t, _)| *t <= t_ms) {
            self.pending.pop_front();
            self.last = Some(t);
            if v1 {
                self.on_v1 = Some((t, to_map(pos)));
            }
            if v1 && !on_marker {
                self.placed = Some((t, to_map(pos)));
            }
            taken.push(Click { t_ms: t, pos, v1, on_marker });
        }
        taken
    }

    /// What input says for a frame at `t_ms`: a right click counts as recent for `window_ms`.
    pub fn input(&self, t_ms: u64, window_ms: u64) -> MapInput {
        MapInput {
            right_click: self.logged.then(|| self.last.is_some_and(|t| t_ms.saturating_sub(t) <= window_ms)),
            placed: self.placed,
            right_clicked: self.on_v1,
            ..MapInput::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn half_pixel((x, y): (i32, i32)) -> (f64, f64) {
        (f64::from(x) + 0.5, f64::from(y) + 0.5)
    }

    #[test]
    fn a_recording_without_a_mouse_log_says_nothing_about_clicks() {
        let mut clicks = RightClicks::new(false, Vec::new());
        assert!(clicks.take(10_000, true, false, half_pixel).is_empty());
        let input = clicks.input(10_000, 1500);
        assert_eq!((input.right_click, input.placed), (None, None));
    }

    #[test]
    fn each_click_is_taken_once_with_the_frame_at_or_after_it() {
        let mut clicks = RightClicks::new(true, vec![(1000, (10, 20)), (1400, (30, 40)), (5000, (50, 60))]);
        assert!(clicks.take(999, true, false, half_pixel).is_empty());
        let taken = clicks.take(1500, true, false, half_pixel);
        assert_eq!(taken.iter().map(|c| (c.t_ms, c.pos)).collect::<Vec<_>>(), [(1000, (10, 20)), (1400, (30, 40))]);
        assert!(clicks.take(1500, true, false, half_pixel).is_empty());
        assert_eq!(clicks.take(5000, true, false, half_pixel).len(), 1);
    }

    #[test]
    fn a_click_counts_as_recent_for_the_window_only() {
        let mut clicks = RightClicks::new(true, vec![(1000, (10, 20))]);
        assert_eq!(clicks.input(900, 1500).right_click, Some(false));
        clicks.take(1100, true, true, half_pixel);
        assert_eq!(clicks.input(1100, 1500).right_click, Some(true));
        assert_eq!(clicks.input(2500, 1500).right_click, Some(true));
        assert_eq!(clicks.input(2501, 1500).right_click, Some(false));
    }

    #[test]
    fn only_a_click_on_the_full_map_off_any_marker_places_one() {
        let mut clicks = RightClicks::new(true, vec![(1000, (10, 20)), (2000, (30, 40)), (3000, (50, 60))]);
        // V1 not up.
        let taken = clicks.take(1000, false, false, half_pixel);
        assert_eq!(taken[0].note(), "the full map is not up");
        assert_eq!(clicks.input(1000, 1500).placed, None);
        // On a marker: a deletion.
        let taken = clicks.take(2000, true, true, half_pixel);
        assert_eq!(taken[0].note(), "on a marker (removes it)");
        assert_eq!(clicks.input(2000, 1500).placed, None);
        // Off any marker: a placement, kept until the next one.
        let taken = clicks.take(3000, true, false, half_pixel);
        assert_eq!(taken[0].note(), "off any marker (places one)");
        assert_eq!(clicks.input(9000, 1500).placed, Some((3000, (50.5, 60.5))));
    }
}

/// What a recording's mouse log does to the full map's canvas, fed in a replay as it comes live:
/// the wheel zooms it, the left button pans it (or, pressed where the game showed "Remove marker",
/// drags a marker, which leaves the map where it is).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CanvasInput {
    Wheel { t_ms: u64, notches: f32, pos: (i32, i32) },
    Press { t_ms: u64, pos: (i32, i32), on_marker: bool },
    Release { t_ms: u64, pos: (i32, i32) },
}

pub struct MouseFeed {
    /// The session has a mouse log: the canvas follows every notch and drag.
    pub logged: bool,
    pending: VecDeque<(u64, MouseKind, bool, f32, (i32, i32))>,
    /// The left button is down (and whether on a marker).
    held: Option<bool>,
}

impl MouseFeed {
    pub fn of(session: &Session) -> Self {
        let events = session.mouse().into_iter().filter(|(_, e)| matches!(e.kind, MouseKind::Left | MouseKind::Wheel)).map(|(t, e)| (t, e.kind, e.down, e.notches, e.pos));
        Self::new(session.has_mouse_log(), events.collect())
    }

    pub fn new(logged: bool, events: Vec<(u64, MouseKind, bool, f32, (i32, i32))>) -> Self {
        Self { logged, pending: events.into(), held: None }
    }

    /// The left button is held.
    pub fn held(&self) -> bool {
        self.held.is_some()
    }

    /// The wheel notches and the left button's presses and releases up to `t_ms`, oldest first.
    /// `on_marker`: the frame before showed "Remove marker". With the button held the game does
    /// not zoom, so the wheel then does nothing.
    pub fn take(&mut self, t_ms: u64, on_marker: bool) -> Vec<CanvasInput> {
        let mut out = Vec::new();
        while let Some(&(t, kind, down, notches, pos)) = self.pending.front().filter(|e| e.0 <= t_ms) {
            self.pending.pop_front();
            match kind {
                MouseKind::Wheel if self.held.is_none() => out.push(CanvasInput::Wheel { t_ms: t, notches, pos }),
                MouseKind::Left if down => {
                    self.held = Some(on_marker);
                    out.push(CanvasInput::Press { t_ms: t, pos, on_marker });
                }
                MouseKind::Left if self.held.take().is_some() => out.push(CanvasInput::Release { t_ms: t, pos }),
                _ => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod feed_tests {
    use super::*;

    #[test]
    fn the_wheel_and_the_left_button_come_in_order_and_the_wheel_waits_while_held() {
        let mut feed = MouseFeed::new(
            true,
            vec![
                (100, MouseKind::Wheel, false, 1.0, (10, 10)),
                (200, MouseKind::Left, true, 0.0, (20, 20)),
                (250, MouseKind::Wheel, false, 1.0, (21, 20)),
                (300, MouseKind::Left, false, 0.0, (60, 20)),
                (400, MouseKind::Left, false, 0.0, (60, 20)),
                (500, MouseKind::Left, true, 0.0, (70, 70)),
            ],
        );
        assert_eq!(feed.take(220, false), vec![CanvasInput::Wheel { t_ms: 100, notches: 1.0, pos: (10, 10) }, CanvasInput::Press { t_ms: 200, pos: (20, 20), on_marker: false }]);
        assert!(feed.held());
        // Held: the notch is not the game's; one release only.
        assert_eq!(feed.take(450, false), vec![CanvasInput::Release { t_ms: 300, pos: (60, 20) }]);
        assert!(!feed.held());
        assert_eq!(feed.take(600, true), vec![CanvasInput::Press { t_ms: 500, pos: (70, 70), on_marker: true }]);
        // A recording without a mouse log says nothing.
        assert!(!MouseFeed::new(false, Vec::new()).logged);
    }
}

//! The seat menu in the HUD. Seats change by holding the mouse on the menu for `HOLD_MS`, there is
//! no key: from then on the menu is read every `HELD_READ_EVERY_MS` until it shows the new seat (a
//! switch passes through every seat empty first), for at most `HELD_WINDOW_MS`; otherwise every
//! `READ_EVERY_MS` (other players take and leave seats with no input of ours) and when the seat
//! the frame shows changes. Only the column the menu was last found in is read back; when it is not
//! there the other columns are looked at on the same frame. The player's own row is found by the
//! name learnt in the seat the frame shows (gunner: the angle readout is read; loader: the loader's
//! ammo bar is there), as the panel goes by. The name stays in memory only.

use mtc_vision::FrameView;
use mtc_vision::game_ui::SeatColumn;
use mtc_vision::layout::{Placement, UiLayout};
use mtc_vision::seats::{SeatKind, SeatMenu, SeatReader};

use crate::PanelSeat;

/// How often the menu is read when nothing changes.
const READ_EVERY_MS: u64 = 1000;
/// How long the game wants the mouse held on a seat to change to it.
const HOLD_MS: u64 = 1000;
/// After such a hold: reads this often, until the menu changes or the window ends.
const HELD_READ_EVERY_MS: u64 = 100;
const HELD_WINDOW_MS: u64 = 3000;

#[derive(Default)]
pub struct SeatWatch {
    reader: SeatReader,
    last_read: Option<u64>,
    /// The panel's seat at the last read (a name is learnt only when it held over two reads).
    last_panel: Option<PanelSeat>,
    /// The menu as last read.
    menu: Option<SeatMenu>,
    /// The column it was last found in, at which display configuration.
    column: Option<SeatColumn>,
    layout: Option<UiLayout>,
    /// The menu was not in that column on the frame just read: the others are to be looked at.
    elsewhere: bool,
    /// When the mouse went down on the menu and what it showed then, until it is let go too soon,
    /// the new seat shows or the window ends.
    pressed_at: Option<u64>,
    pressed_line: Option<String>,
    last_line: Option<String>,
    /// The player's own seat as last read, how many times it changed and how many times it
    /// became the driver's (for the shot records).
    own: Option<SeatKind>,
    changes: u32,
    driver_entries: u32,
}

impl SeatWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// The menu read last (within a read interval, while it shows) puts the player in the gunner
    /// seat.
    pub fn gunner_now(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| m.own_known && m.mine() == Some(SeatKind::Gunner))
    }

    /// The menu was read within `within_ms` and does not put the player anywhere but the gunner
    /// seat (the gunner's, or the player's own row not known yet).
    pub fn may_be_gunner(&self, now_ms: u64, within_ms: u64) -> bool {
        self.last_read.is_some_and(|t| now_ms.saturating_sub(t) <= within_ms) && self.menu.as_ref().is_some_and(|m| !m.own_known || m.mine() == Some(SeatKind::Gunner))
    }

    /// The player's own seat as last read, when the menu knows it.
    pub fn own_seat(&self) -> Option<SeatKind> {
        self.own
    }

    /// How many times the player's own seat changed, and became the driver's, so far.
    pub fn seat_changes(&self) -> (u32, u32) {
        (self.changes, self.driver_entries)
    }

    /// The left button went down at `pos` (frame px): held on the menu as last read, it changes the
    /// seat.
    pub fn pressed(&mut self, pos: (f64, f64), now_ms: u64) {
        if self.menu.as_ref().is_some_and(|m| m.contains(pos)) {
            self.pressed_at = Some(now_ms);
            self.pressed_line = self.last_line.clone();
        }
    }

    /// The left button was let go: before `HOLD_MS` nothing changes.
    pub fn released(&mut self, now_ms: u64) {
        if self.pressed_at.is_some_and(|t| now_ms.saturating_sub(t) < HOLD_MS) {
            self.pressed_at = None;
        }
    }

    fn columns(&self, layout: UiLayout) -> Vec<SeatColumn> {
        match self.column {
            Some(c) if !self.elsewhere && self.layout == Some(layout) => vec![c],
            _ => SeatColumn::ALL.to_vec(),
        }
    }

    /// The frame region to read now, if a read is due. To be asked again after `process`: a menu
    /// that left its column is looked for in the others on the same frame.
    pub fn wanted(&self, placement: &Placement, frame_size: (u32, u32), panel: Option<PanelSeat>, now_ms: u64) -> Option<(i32, i32, i32, i32)> {
        let since = |t: Option<u64>| t.map(|t| now_ms.saturating_sub(t));
        let after_hold = since(self.pressed_at).is_some_and(|c| (HOLD_MS..=HOLD_MS + HELD_WINDOW_MS).contains(&c)) && since(self.last_read).is_none_or(|r| r >= HELD_READ_EVERY_MS);
        let due = self.elsewhere || since(self.last_read).is_none_or(|r| r >= READ_EVERY_MS) || panel != self.last_panel || after_hold;
        due.then(|| SeatReader::region(placement, &self.columns(placement.layout), frame_size)).filter(|r| r.2 > 0 && r.3 > 0)
    }

    /// Reads the menu from a view covering `wanted`'s region.
    pub fn process(&mut self, view: &FrameView, placement: &Placement, panel: Option<PanelSeat>, now_ms: u64) {
        let columns = self.columns(placement.layout);
        if self.layout != Some(placement.layout) {
            self.reader.configuration_changed();
            self.layout = Some(placement.layout);
        }
        let mut menu = self.reader.read(view, placement, &columns);
        self.elsewhere = menu.is_none() && columns.len() < SeatColumn::ALL.len();
        if self.elsewhere {
            return;
        }
        self.column = menu.as_ref().map(|m| m.column);
        self.last_read = Some(now_ms);
        if let Some(m) = menu.as_mut()
            && let Some(seat) = panel.filter(|&p| Some(p) == self.last_panel)
        {
            let kind = match seat {
                PanelSeat::Gunner => SeatKind::Gunner,
                PanelSeat::Loader => SeatKind::Loader,
            };
            if m.mine() != Some(kind) && self.reader.learn(view, m, kind) {
                self.reader.mark_own(view, m);
            }
        }
        self.last_panel = panel;
        if let Some(m) = &menu {
            crate::diag::note(crate::diag::Event::SeatRead(m.own_known && m.mine().is_some()));
            if let Some(kind) = m.mine().filter(|_| m.own_known)
                && self.own != Some(kind)
            {
                self.changes += u32::from(self.own.is_some());
                self.driver_entries += u32::from(kind == SeatKind::Driver);
                self.own = Some(kind);
            }
            let line = describe(m);
            if self.last_line.as_ref() != Some(&line) {
                log::info!("{line}");
                self.last_line = Some(line);
            }
        }
        if let Some(at) = self.pressed_at {
            let ms = now_ms.saturating_sub(at);
            // The new seat shows: another menu than at the press, with the player in it (someone,
            // while the name is not known yet), not the all-empty moment of the switch.
            let settled = menu.as_ref().is_some_and(|m| {
                self.pressed_line.as_deref() != Some(describe(m).as_str()) && if m.own_known { m.mine().is_some() } else { m.rows.iter().any(|r| r.taken) }
            });
            if settled && ms >= HOLD_MS {
                log::info!("Seats: new seat read {ms} ms after the mouse went down on the menu");
                self.pressed_at = None;
            } else if ms > HOLD_MS + HELD_WINDOW_MS {
                log::info!("Seats: mouse held on the menu, no new seat read within {HELD_WINDOW_MS} ms");
                self.pressed_at = None;
            }
        }
        self.menu = menu;
    }
}

fn kind_name(kind: SeatKind) -> &'static str {
    match kind {
        SeatKind::Driver => "driver",
        SeatKind::Gunner => "gunner",
        SeatKind::Commander => "commander",
        SeatKind::Loader => "loader",
        SeatKind::Passenger => "passenger",
        SeatKind::BowGunner => "bow gunner",
        SeatKind::AaGunner => "AA gunner",
    }
}

/// "Seats: you are the gunner · driver empty · gunner you · commander empty · loader taken" (no
/// names).
fn describe(menu: &SeatMenu) -> String {
    let own = match (menu.own_known, menu.mine()) {
        (false, _) => "own row not known yet (learnt after sitting as gunner or loader)".to_owned(),
        (true, Some(k)) => format!("you are the {}", kind_name(k)),
        (true, None) => "you are not in this vehicle".to_owned(),
    };
    let rows: Vec<String> = menu.rows.iter().map(|r| format!("{} {}", kind_name(r.kind), if r.mine { "you" } else if r.taken { "taken" } else { "empty" })).collect();
    format!("Seats: {own} · {}", rows.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtc_vision::seats::SeatRow;

    const SIZE: (u32, u32) = (2560, 1368);

    fn placement() -> Placement {
        Placement::new((0, 34), UiLayout::REFERENCE)
    }

    fn row(kind: SeatKind, y: f64) -> SeatRow {
        SeatRow { kind, center: (141.0, y), taken: false, mine: false, score: 0.9 }
    }

    fn menu() -> SeatMenu {
        let rows = vec![row(SeatKind::Driver, 1136.0), row(SeatKind::Gunner, 1197.0), row(SeatKind::Commander, 1257.0), row(SeatKind::Loader, 1317.0)];
        SeatMenu { column: SeatColumn::BesideStatus, unit: 1.4384, rows, own_known: true }
    }

    #[test]
    fn presses_on_the_menu_count() {
        let m = menu();
        // A row's icon, a name, the gaps between rows.
        assert!(m.contains((141.0, 1317.0)));
        assert!(m.contains((300.0, 1198.0)));
        assert!(m.contains((141.0, 1166.0)));
        // Beside it (the TRT/BRC/GUN column), above it, far right.
        assert!(!m.contains((58.0, 1250.0)));
        assert!(!m.contains((141.0, 1090.0)));
        assert!(!m.contains((900.0, 1250.0)));
    }

    #[test]
    fn a_hold_on_the_menu_reads_it_often_for_a_while() {
        let p = placement();
        let mut w = SeatWatch { menu: Some(menu()), last_read: Some(10_900), ..SeatWatch::default() };
        let due = |w: &SeatWatch, at: u64| w.wanted(&p, SIZE, None, at).is_some();
        w.pressed((900.0, 1250.0), 10_000);
        assert!(!due(&w, 11_050), "a press elsewhere");
        w.pressed((141.0, 1317.0), 10_000);
        assert!(!due(&w, 10_990), "not held long enough yet");
        assert!(due(&w, 11_050), "held: 100 ms after the last read");
        w.last_read = Some(11_050);
        assert!(!due(&w, 11_100));
        assert!(due(&w, 11_150));
        w.last_read = Some(13_950);
        assert!(!due(&w, 14_100), "the window ended");
        // A click does not change the seat.
        let mut w = SeatWatch { menu: Some(menu()), last_read: Some(10_900), ..SeatWatch::default() };
        w.pressed((141.0, 1317.0), 10_000);
        w.released(10_200);
        assert!(!due(&w, 11_050), "let go after 200 ms");
    }

    /// Only the column the menu is in is read back; once it is not there, all of them, on the same
    /// frame, and then no more until the next read is due.
    #[test]
    fn a_menu_that_left_its_column_is_looked_for_everywhere() {
        let p = placement();
        let data = vec![40u8; (SIZE.0 * SIZE.1 * 3) as usize];
        let view = FrameView::rgb(&data, SIZE.0, SIZE.1);
        let mut w = SeatWatch { column: Some(SeatColumn::Plain), layout: Some(p.layout), ..SeatWatch::default() };
        let one = w.wanted(&p, SIZE, None, 1_000).expect("first read");
        w.process(&view, &p, None, 1_000);
        let all = w.wanted(&p, SIZE, None, 1_000).expect("the other columns");
        assert!(all.2 > 2 * one.2, "{one:?}, {all:?}");
        w.process(&view, &p, None, 1_000);
        assert!(w.wanted(&p, SIZE, None, 1_000).is_none());
        assert!(w.wanted(&p, SIZE, None, 2_000).is_some());
    }
}

//! Readings that change faster than the gun can turn are held back until the next readings say
//! whether the change is real. The bound is the turret's traverse speed from the wiki
//! (`mtc_ammo::traverse_speed`) with room to spare, plus the hull's own sway while driving and a
//! floor for one frame; the gun's elevation range is no bound, as a hull on a slope reads past it.
//!
//! A real change (the hull rammed round, a recoil kick) holds on its new value or moves on from it
//! at a speed the gun can: taken once the next reading agrees with it. A misread is mostly one or
//! two frames that go back to the old value, dropped. A held reading that looks like a misread
//! (the sign turned with the digits the same, one character more, less or changed, or a costly
//! decode) needs more readings in a row before it is taken. The sign turned is held however long
//! the readout went unread before it (on snow it comes back that way after seconds unread).

use std::time::Instant;

use mtc_vision::aim::AimResult;

/// The turret's speed times this, with room for the wiki's figure being low.
const SPEED_MARGIN: f64 = 2.0;
/// How fast driving over the ground tilts and turns the hull (degrees a second).
const HULL_PITCH: f64 = 20.0;
const HULL_YAW: f64 = 60.0;
/// Change allowed however short the time (degrees): the readout's own last digits.
const FLOOR_ELEVATION: f64 = 1.0;
const FLOOR_AZIMUTH: f64 = 2.0;
/// Speed taken for a weapon the wiki gives none for (degrees a second).
const UNKNOWN_SPEED: f64 = 100.0;
/// Readings in a row, each within the gun's reach of the one before, that make a held change
/// taken: a plain one, and one that looks like a misread.
const CONFIRM: usize = 2;
const CONFIRM_SUSPECT: usize = 5;
/// A decode at least this costly is suspect (both lines; about 1 % of the readings in play, the
/// misreads seen on snow 75–91).
const SUSPECT_COST: u32 = 75;
/// The sign turned with the digits the same: elevations this close to each other's negatives,
/// at least this far from zero (degrees; nearer, the gun crossing zero does the same).
const MIRROR: f64 = 0.1;
const MIRROR_MIN: f64 = 1.0;

#[derive(Clone, Debug)]
struct Seen {
    at: Instant,
    elevation: f64,
    azimuth: f64,
    elevation_text: String,
    azimuth_text: String,
    suspect: bool,
}

#[derive(Default)]
pub struct ReadoutGuard {
    last: Option<Seen>,
    pending: Vec<Seen>,
    weapon: Option<String>,
}

/// Degrees between two azimuths, the short way round.
fn azimuth_gap(a: f64, b: f64) -> f64 {
    ((a - b + 180.0).rem_euclid(360.0) - 180.0).abs()
}

/// Whether one character inserted, removed or changed turns `a` into `b`.
fn one_edit(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (short, long) = if a.len() <= b.len() { (&a, &b) } else { (&b, &a) };
    match long.len() - short.len() {
        0 => a.iter().zip(&b).filter(|(x, y)| x != y).count() == 1,
        1 => (0..long.len()).any(|skip| long.iter().enumerate().filter(|&(i, _)| i != skip).map(|(_, c)| c).eq(short.iter())),
        _ => false,
    }
}

impl ReadoutGuard {
    /// `result` as the frame's reading, or as not read while a change faster than the gun can turn
    /// is held back.
    pub fn check(&mut self, result: AimResult, weapon: Option<&str>, now: Instant) -> AimResult {
        let speed = weapon.and_then(mtc_ammo::traverse_speed).unwrap_or((UNKNOWN_SPEED, UNKNOWN_SPEED));
        self.check_at_speed(result, weapon, speed, now)
    }

    /// `check` with the weapon's traverse speed given (across, up and down; degrees a second).
    fn check_at_speed(&mut self, result: AimResult, weapon: Option<&str>, speed: (f64, f64), now: Instant) -> AimResult {
        if weapon != self.weapon.as_deref() {
            self.weapon = weapon.map(str::to_owned);
            self.last = None;
            self.pending.clear();
        }
        let AimResult::Read(reading) = &result else { return result };
        let within = |from: &Seen, to: &Seen| {
            let dt = to.at.saturating_duration_since(from.at).as_secs_f64();
            (to.elevation - from.elevation).abs() <= (SPEED_MARGIN * speed.1 + HULL_PITCH) * dt + FLOOR_ELEVATION
                && azimuth_gap(to.azimuth, from.azimuth) <= (SPEED_MARGIN * speed.0 + HULL_YAW) * dt + FLOOR_AZIMUTH
        };
        let mut this = Seen {
            at: now,
            elevation: reading.elevation,
            azimuth: reading.azimuth,
            elevation_text: reading.elevation_text.clone(),
            azimuth_text: reading.azimuth_text.clone(),
            suspect: false,
        };
        let Some(last) = self.last.clone() else {
            self.last = Some(this);
            return result;
        };
        let mirrored = (this.elevation + last.elevation).abs() <= MIRROR && last.elevation.abs() >= MIRROR_MIN;
        if within(&last, &this) && !mirrored {
            self.pending.clear();
            self.last = Some(this);
            return result;
        }
        let edited = one_edit(&this.elevation_text, &last.elevation_text) || one_edit(&this.azimuth_text, &last.azimuth_text);
        this.suspect = mirrored || edited || reading.cost >= SUSPECT_COST;
        // The held readings that run on, each within reach of the one before, into this one.
        if self.pending.last().is_some_and(|p| !within(p, &this)) {
            self.pending.clear();
        }
        self.pending.push(this);
        if self.pending.len() > CONFIRM_SUSPECT {
            self.pending.remove(0);
        }
        let needed = if self.pending.iter().any(|p| p.suspect) { CONFIRM_SUSPECT } else { CONFIRM };
        let this = self.pending.last().expect("just pushed").clone();
        if self.pending.len() >= needed {
            log::info!(
                "Readout: {:+.2}° {:06.2}° held over {} readings, taken in place of {:+.2}° {:06.2}°",
                this.elevation,
                this.azimuth,
                self.pending.len(),
                last.elevation,
                last.azimuth
            );
            self.pending.clear();
            self.last = Some(this);
            return result;
        }
        log::info!(
            "Readout: {:+.2}° {:06.2}° {:.2} s after {:+.2}° {:06.2}° is faster than the gun turns{}; held back",
            this.elevation,
            this.azimuth,
            now.saturating_duration_since(last.at).as_secs_f64(),
            last.elevation,
            last.azimuth,
            if this.suspect { " and looks misread" } else { "" }
        );
        AimResult::Unreadable { anchor_x: reading.anchor_x, label_x: reading.label_x }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use mtc_vision::aim::AimReading;

    use super::*;

    const GUN: Option<&str> = Some("155mm M284");
    /// 155mm M284: 14°/s across, 16°/s up and down.
    const M284: (f64, f64) = (14.0, 16.0);

    impl ReadoutGuard {
        /// The tests' check, at M284's speed whatever weapon table is loaded.
        fn test(&mut self, result: AimResult, weapon: Option<&str>, now: Instant) -> AimResult {
            self.check_at_speed(result, weapon, M284, now)
        }
    }

    fn read_text(elevation: &str, azimuth: &str, cost: u32) -> AimResult {
        AimResult::Read(AimReading {
            elevation_text: elevation.to_owned(),
            azimuth_text: azimuth.to_owned(),
            elevation: elevation.parse().unwrap(),
            azimuth: azimuth.parse().unwrap(),
            anchor_x: 900,
            label_x: 800,
            cost,
            label: 0.9,
        })
    }

    fn read(elevation: f64, azimuth: f64) -> AimResult {
        read_text(&format!("{elevation:+.2}"), &format!("{azimuth:06.2}"), 30)
    }

    fn taken(r: &AimResult) -> bool {
        matches!(r, AimResult::Read(_))
    }

    #[test]
    fn one_frame_off_and_back_is_dropped() {
        let mut guard = ReadoutGuard::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert!(taken(&guard.test(read(10.0, 229.7), GUN, at(0))));
        assert!(!taken(&guard.test(read(40.0, 229.7), GUN, at(33))));
        assert!(taken(&guard.test(read(10.2, 229.7), GUN, at(66))));
        // Turning at the turret's speed is taken.
        assert!(taken(&guard.test(read(10.2, 231.0), GUN, at(166))));
    }

    #[test]
    fn a_held_change_is_taken_on_the_next_reading_that_agrees() {
        let mut guard = ReadoutGuard::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert!(taken(&guard.test(read(10.0, 100.0), GUN, at(0))));
        assert!(!taken(&guard.test(read(40.37, 100.0), GUN, at(33))));
        assert!(taken(&guard.test(read(40.41, 100.0), GUN, at(66))));
    }

    #[test]
    fn a_real_sudden_turn_is_taken_once_it_settles() {
        // Rammed: the hull swings 45° across in 150 ms, then holds. Readings 33 ms apart.
        let mut guard = ReadoutGuard::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert!(taken(&guard.test(read(5.0, 100.0), GUN, at(0))));
        let mut first_taken = None;
        for i in 1..=30u64 {
            let ms = i * 33;
            let azimuth = 100.0 + 45.0 * (ms as f64 / 150.0).min(1.0);
            if taken(&guard.test(read(5.0, azimuth), GUN, at(ms))) && first_taken.is_none() {
                first_taken = Some(ms);
            }
        }
        // The second reading after it stops, and every reading after that.
        assert_eq!(first_taken, Some(198));
        assert!(taken(&guard.test(read(5.0, 145.2), GUN, at(1023))));
    }

    #[test]
    fn a_recoil_kick_is_dropped_only_while_it_lasts() {
        // Fired: the readout kicks 8° up and comes back.
        let mut guard = ReadoutGuard::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert!(taken(&guard.test(read(30.12, 200.0), GUN, at(0))));
        assert!(!taken(&guard.test(read(38.47, 200.0), GUN, at(33))));
        assert!(taken(&guard.test(read(38.45, 200.0), GUN, at(66))));
        // Back down: held one reading, taken on the next.
        assert!(!taken(&guard.test(read(30.15, 200.0), GUN, at(100))));
        assert!(taken(&guard.test(read(30.14, 200.0), GUN, at(133))));
    }

    #[test]
    fn a_sign_turned_round_needs_more_readings() {
        // On snow "+33.26" reads "-33.25" once the readout comes back after seconds unread.
        let mut guard = ReadoutGuard::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert!(taken(&guard.test(read_text("+33.26", "206.47", 37), GUN, at(0))));
        assert!(!taken(&guard.test(read_text("-33.25", "208.88", 78), GUN, at(5200))));
        assert!(!taken(&guard.test(read_text("-33.25", "208.88", 70), GUN, at(5233))));
        assert!(taken(&guard.test(read_text("+33.25", "208.88", 40), GUN, at(5266))));
    }

    #[test]
    fn a_digit_more_needs_more_readings() {
        let mut guard = ReadoutGuard::default();
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        assert!(taken(&guard.test(read_text("+1.18", "290.20", 35), GUN, at(0))));
        for i in 1..CONFIRM_SUSPECT as u64 {
            assert!(!taken(&guard.test(read_text("+11.18", "290.20", 40), GUN, at(i * 33))));
        }
        // Still there after five readings: taken (a real change that happens to look like one).
        assert!(taken(&guard.test(read_text("+11.18", "290.20", 40), GUN, at(CONFIRM_SUSPECT as u64 * 33))));
    }

    #[test]
    fn one_edit_counts_single_changes() {
        assert!(one_edit("+1.18", "+11.18"));
        assert!(one_edit("-3.67", "-13.67"));
        assert!(one_edit("+33.26", "+38.26"));
        assert!(!one_edit("-0.98", "-09.01"));
        assert!(!one_edit("+10.00", "+10.00"));
        assert!(!one_edit("120.00", "300.50"));
    }

    #[test]
    fn another_weapon_starts_afresh() {
        let mut guard = ReadoutGuard::default();
        let now = Instant::now();
        assert!(taken(&guard.test(read(10.0, 100.0), GUN, now)));
        assert!(taken(&guard.test(read(40.0, 300.0), Some("152mm 2A64"), now + Duration::from_millis(33))));
    }
}

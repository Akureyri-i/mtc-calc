//! Where the calculator is stuck, for the player to see: the problems seen this frame, the one the
//! status card shows while the panel does not (the readout not found), the one the panel shows
//! above its header while it does, the ones the player closed for the run, and how often each was
//! shown and went away again (the run record's health).
//!
//! A cause is named only on evidence of it: the readout's labels found in another language,
//! Roblox's process running elevated, the heightmap download failing, map views shown for a while
//! with no map recognised. What cannot be told apart
//! (the readout not found at the gunner seat) says what is missing and offers the checklist and a
//! problem report.

use mtc_overlay::lang::t;
use mtc_overlay::{PanelAlert, StatusCard};

/// Translated labels must be seen this many consecutive checks in a row, at most this far apart
/// between consecutive sightings, before the card says the game's text is not English; any check
/// that does not find them resets the streak, and one English reading clears the alert.
const FOREIGN_SIGHTINGS: u32 = 3;
const FOREIGN_WITHIN_MS: u64 = 10_000;
/// Once this many fresh English angle readout frames (spaced at least `ENGLISH_CONFIRM_GAP_MS`
/// apart) have been decoded in this run, the session is confirmed to be in English and
/// translated-label checks stop for the rest of the run.
const ENGLISH_CONFIRM_READS: u32 = 5;
const ENGLISH_CONFIRM_GAP_MS: u64 = 250;
/// A reading counts as made under English labels when its "Elevation" label matched this well
/// (`AimReading::label`): the digits are not translated and read under translated labels too, whose
/// match stays near 0.5, while English ones matched 0.55 or better in 98.7 % of the recordings'
/// readings.
pub const ENGLISH_LABEL_MIN: f32 = 0.55;
/// The translated labels are looked for at most this often, while the readout is not read.
pub const FOREIGN_CHECK_MS: u64 = 1_000;


#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Problem {
    /// Roblox runs elevated and the calculator does not: keys and clicks do not reach it.
    Admin,
    /// The readout's labels were found in another language.
    NotEnglish,
    /// At the gunner seat the readout has not been found for 5 s.
    ReadoutMissing,
    /// The current map's heightmap could not be downloaded.
    MapData,
    /// Map views have shown for a while and no map was recognised (a debug map, or one not known).
    MapUnknown,
}

impl Problem {
    pub const ALL: [Self; 5] = [Self::Admin, Self::NotEnglish, Self::ReadoutMissing, Self::MapData, Self::MapUnknown];

    pub fn key(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::NotEnglish => "not_english",
            Self::ReadoutMissing => "readout_missing",
            Self::MapData => "map_data",
            Self::MapUnknown => "map_unknown",
        }
    }

    fn of_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Admin => t("notice.admin"),
            Self::NotEnglish => t("problem.not_english"),
            Self::ReadoutMissing => t("problem.readout_missing"),
            Self::MapData => t("problem.map_data"),
            Self::MapUnknown => t("problem.map_unknown"),
        }
    }

    pub fn fix(self) -> &'static str {
        match self {
            Self::Admin => t("notice.admin_fix"),
            Self::NotEnglish => t("problem.not_english_fix"),
            Self::ReadoutMissing => t("problem.readout_missing_fix"),
            Self::MapData => t("problem.map_data_fix"),
            Self::MapUnknown => t("problem.map_unknown_fix"),
        }
    }

    /// The fix in the panel's alert, two lines at most: the short form where the card's is longer.
    pub fn alert_fix(self) -> &'static str {
        match self {
            Self::NotEnglish => t("fix.language"),
            Self::MapUnknown => t("fix.map_unknown"),
            _ => self.fix(),
        }
    }

    /// What the problem report's summary says (English, like the rest of it).
    pub fn report_line(self) -> &'static str {
        match self {
            Self::Admin => "Roblox runs as administrator and the calculator does not (keys and clicks do not reach it)",
            Self::NotEnglish => "The game's text is not English (the readout's labels were found translated)",
            Self::ReadoutMissing => "At the gunner seat the angle readout was not found for 5 s or more",
            Self::MapData => "The current map's heightmap could not be downloaded",
            Self::MapUnknown => "Map views showed for 20 s or more and no map was recognised (a debug map, or a map the calculator does not know)",
        }
    }
}

/// What the frame says about each problem.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen {
    pub admin: bool,
    pub readout_missing: bool,
    pub map_data_failed: bool,
    pub map_unknown: bool,
    /// The readout was read this frame under its English labels (`ENGLISH_LABEL_MIN`), including
    /// reused cached reads.
    pub readout_read: bool,
    /// The readout was freshly decoded this frame (not reused from the skip cache).
    pub readout_fresh: bool,
    /// Frame timestamp in milliseconds.
    pub now_ms: u64,
}

#[derive(Default)]
pub struct StatusWatch {
    active: Vec<Problem>,
    dismissed: Vec<Problem>,
    /// Translated labels: consecutive sightings in a row and the last one's time.
    foreign: (u32, u64),
    /// Distinct fresh English angle readout frames decoded in this run, and the last one's time.
    english_reads: u32,
    last_english_ms: Option<u64>,
    /// The last reading under the English label, a standing one's repeats included.
    english_seen_ms: Option<u64>,
    not_english: bool,
    /// Per problem (`Problem::ALL` order): times it came up, times it went away again.
    shown: [u32; 5],
    cleared: [u32; 5],
}

impl StatusWatch {
    /// The translated labels were found (`true`) or looked for and not found at `now_ms`.
    pub fn foreign_labels(&mut self, found: bool, now_ms: u64) {
        if self.english_confirmed() {
            return;
        }
        if !found {
            self.foreign = (0, 0);
            return;
        }
        let (n, last) = self.foreign;
        let n = if n > 0 && now_ms.saturating_sub(last) <= FOREIGN_WITHIN_MS { n + 1 } else { 1 };
        self.foreign = (n, now_ms);
        if n >= FOREIGN_SIGHTINGS && !self.not_english {
            self.not_english = true;
            log::info!("Status: the readout's labels found in another language {n} times in a row");
        }
    }

    /// The problems this frame; returns them, logging and counting the ones that came up or went.
    pub fn update(&mut self, seen: Seen) {
        if seen.readout_read {
            self.english_seen_ms = Some(seen.now_ms);
            if seen.readout_fresh
                && self.last_english_ms.is_none_or(|t| seen.now_ms.saturating_sub(t) >= ENGLISH_CONFIRM_GAP_MS)
            {
                self.english_reads = self.english_reads.saturating_add(1);
                self.last_english_ms = Some(seen.now_ms);
            }
            if self.not_english {
                log::info!("Status: the readout read with its English labels");
            }
            self.not_english = false;
            self.foreign = (0, 0);
        }
        let now: Vec<Problem> = Problem::ALL
            .into_iter()
            .filter(|p| match p {
                Problem::Admin => seen.admin,
                Problem::NotEnglish => self.not_english,
                Problem::ReadoutMissing => seen.readout_missing && !self.not_english,
                Problem::MapData => seen.map_data_failed,
                Problem::MapUnknown => seen.map_unknown,
            })
            .collect();
        for (i, p) in Problem::ALL.into_iter().enumerate() {
            match (self.active.contains(&p), now.contains(&p)) {
                (false, true) => {
                    self.shown[i] += 1;
                    log::info!("Status: {} ({})", p.key(), p.report_line());
                    crate::diag::note(crate::diag::Event::Health(crate::diag::Health::Status(i, true)));
                }
                (true, false) => {
                    self.cleared[i] += 1;
                    log::info!("Status: {} gone", p.key());
                    crate::diag::note(crate::diag::Event::Health(crate::diag::Health::Status(i, false)));
                }
                _ => {}
            }
        }
        self.active = now;
    }

    /// The player closed the card of `key` (`StatusCard::kind`): not shown again this run.
    pub fn dismiss(&mut self, key: &str) {
        if let Some(p) = Problem::of_key(key)
            && !self.dismissed.contains(&p)
        {
            log::info!("Status: {key} closed by the player for this run");
            self.dismissed.push(p);
        }
    }

    pub fn active(&self) -> &[Problem] {
        &self.active
    }

    pub fn not_english(&self) -> bool {
        self.not_english
    }

    /// The readout read under its English label in the last `within_ms`.
    pub fn english_lately(&self, now_ms: u64, within_ms: u64) -> bool {
        self.english_seen_ms.is_some_and(|t| now_ms.saturating_sub(t) <= within_ms)
    }

    /// True once enough English readout frames have been read in this run to rule out a
    /// non-English interface.
    pub fn english_confirmed(&self) -> bool {
        self.english_reads >= ENGLISH_CONFIRM_READS
    }

    /// The status card while the panel does not show: the first problem the player has not
    /// closed, at the panel's anchor.
    pub fn card(&self, anchor: (i32, i32), scale: f32) -> Option<StatusCard> {
        let p = *self.active.iter().find(|p| !self.dismissed.contains(p))?;
        Some(StatusCard {
            anchor,
            scale,
            kind: p.key().to_owned(),
            title: p.title().to_owned(),
            body: p.fix().to_owned(),
            report: matches!(p, Problem::ReadoutMissing | Problem::MapData | Problem::MapUnknown),
            checklist: !matches!(p, Problem::Admin),
        })
    }

    /// The panel's alert while it shows: elevated Roblox first, then the map data, text not
    /// English (the readout reads now and then), the map not recognised.
    pub fn panel_alert(&self) -> Option<PanelAlert> {
        [Problem::Admin, Problem::MapData, Problem::NotEnglish, Problem::MapUnknown]
            .into_iter()
            .find(|p| self.active.contains(p))
            .map(|p| PanelAlert { title: p.title().to_owned(), fix: p.alert_fix().to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three consecutive sightings of translated labels make the problem; a non-finding resets the
    /// streak, an English reading clears it, and once confirmed English the alert never comes back.
    #[test]
    fn translated_labels_need_consecutive_sightings_and_lock_out_after_english() {
        let mut w = StatusWatch::default();
        w.foreign_labels(true, 0);
        w.foreign_labels(true, 1_000);
        w.update(Seen { readout_missing: true, ..Seen::default() });
        assert_eq!(w.active(), &[Problem::ReadoutMissing], "two sightings are not enough");
        // An intervening miss resets the streak.
        w.foreign_labels(false, 2_000);
        w.foreign_labels(true, 3_000);
        w.foreign_labels(true, 4_000);
        w.update(Seen { readout_missing: true, ..Seen::default() });
        assert_eq!(w.active(), &[Problem::ReadoutMissing], "streak was reset by miss");
        // A gap beyond FOREIGN_WITHIN_MS also resets the streak.
        w.foreign_labels(true, 20_000);
        w.update(Seen { readout_missing: true, ..Seen::default() });
        assert_eq!(w.active(), &[Problem::ReadoutMissing], "too far apart");
        // Three consecutive sightings within the window trigger the alert.
        w.foreign_labels(true, 21_000);
        w.foreign_labels(true, 22_000);
        w.update(Seen { readout_missing: true, ..Seen::default() });
        assert_eq!(w.active(), &[Problem::NotEnglish]);
        // One English reading clears the alert immediately, even if reused.
        w.update(Seen { readout_read: true, readout_fresh: true, now_ms: 23_000, ..Seen::default() });
        assert!(w.active().is_empty());
        assert!(!w.english_confirmed());
        // Cached/reused frames and rapid reads under ENGLISH_CONFIRM_GAP_MS do not advance confirmation.
        for t in [23_033, 23_066, 23_099, 23_132, 23_200, 23_500] {
            w.update(Seen { readout_read: true, readout_fresh: false, now_ms: t, ..Seen::default() });
        }
        w.update(Seen { readout_read: true, readout_fresh: true, now_ms: 23_100, ..Seen::default() });
        assert!(!w.english_confirmed(), "reused or closely spaced reads must not lock out foreign checks");
        // After ENGLISH_CONFIRM_READS distinct fresh English frames spaced >= ENGLISH_CONFIRM_GAP_MS apart,
        // subsequent foreign sightings are ignored.
        for i in 1..ENGLISH_CONFIRM_READS {
            let t = 23_000 + u64::from(i) * ENGLISH_CONFIRM_GAP_MS;
            w.update(Seen { readout_read: true, readout_fresh: true, now_ms: t, ..Seen::default() });
        }
        assert!(w.english_confirmed());
        for t in [30_000, 31_000, 32_000, 33_000] {
            w.foreign_labels(true, t);
        }
        w.update(Seen { readout_missing: true, ..Seen::default() });
        assert_eq!(w.active(), &[Problem::ReadoutMissing]);
        assert_eq!((w.shown, w.cleared), ([0, 1, 2, 0, 0], [0, 1, 1, 0, 0]));
    }

    /// A closed card does not come back this run; the next problem shows instead.
    #[test]
    fn closed_card_stays_closed() {
        let mut w = StatusWatch::default();
        w.update(Seen { admin: true, readout_missing: true, ..Seen::default() });
        assert_eq!(w.card((0, 0), 1.0).map(|c| c.kind), Some("admin".to_owned()));
        w.dismiss("admin");
        assert_eq!(w.card((0, 0), 1.0).map(|c| c.kind), Some("readout_missing".to_owned()));
        assert_eq!(w.panel_alert().map(|a| a.title), Some(t("notice.admin").to_owned()));
    }
}

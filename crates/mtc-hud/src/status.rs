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

/// Translated labels must be seen this many times, these far apart at most, before the card says
/// the game's text is not English; one English reading clears it.
const FOREIGN_SIGHTINGS: u32 = 2;
const FOREIGN_WITHIN_MS: u64 = 10_000;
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
    /// The readout was read this frame (English labels).
    pub readout_read: bool,
}

#[derive(Default)]
pub struct StatusWatch {
    active: Vec<Problem>,
    dismissed: Vec<Problem>,
    /// Translated labels: sightings in a row and the last one's time.
    foreign: (u32, u64),
    not_english: bool,
    /// Per problem (`Problem::ALL` order): times it came up, times it went away again.
    shown: [u32; 5],
    cleared: [u32; 5],
}

impl StatusWatch {
    /// The translated labels were found (`true`) or looked for and not found at `now_ms`.
    pub fn foreign_labels(&mut self, found: bool, now_ms: u64) {
        if !found {
            return;
        }
        let (n, last) = self.foreign;
        let n = if n > 0 && now_ms.saturating_sub(last) <= FOREIGN_WITHIN_MS { n + 1 } else { 1 };
        self.foreign = (n, now_ms);
        if n >= FOREIGN_SIGHTINGS && !self.not_english {
            self.not_english = true;
            log::info!("Status: the readout's labels found in another language {n} times within {} s", FOREIGN_WITHIN_MS / 1000);
        }
    }

    /// The problems this frame; returns them, logging and counting the ones that came up or went.
    pub fn update(&mut self, seen: Seen) {
        if seen.readout_read {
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

    /// Two sightings of translated labels within ten seconds make the problem; an English reading
    /// clears it and the readout-not-found problem it stood in for comes back.
    #[test]
    fn translated_labels_need_two_sightings() {
        let mut w = StatusWatch::default();
        w.foreign_labels(true, 0);
        w.update(Seen { readout_missing: true, ..Seen::default() });
        assert_eq!(w.active(), &[Problem::ReadoutMissing]);
        w.foreign_labels(true, 20_000);
        w.update(Seen { readout_missing: true, ..Seen::default() });
        assert_eq!(w.active(), &[Problem::ReadoutMissing], "too far apart");
        w.foreign_labels(true, 25_000);
        w.update(Seen { readout_missing: true, ..Seen::default() });
        assert_eq!(w.active(), &[Problem::NotEnglish]);
        w.update(Seen { readout_read: true, ..Seen::default() });
        assert!(w.active().is_empty());
        assert_eq!((w.shown, w.cleared), ([0, 1, 1, 0, 0], [0, 1, 1, 0, 0]));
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

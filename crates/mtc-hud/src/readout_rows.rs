//! The angle readout's rows on this client. On a configuration its rule was not measured on the
//! readout can sit higher or lower than the rule puts it, and is then looked for in the wrong rows.
//! While it is not found where it is looked for at the gunner seat, it is looked for over the rows
//! above and below (`AimReader::find_rows`: both lines decoded under the label), at most every
//! `TRY_INTERVAL_MS`; found at the same rows a few times in a row, it is read there. Read where it
//! is looked for a few times, its rows are settled for the configuration and not looked for
//! again. The weapon box and its group are found apart (`bottom`): neither part's place is taken
//! from the other's.

/// Not found this long at the rows in use before a search, and searches at most this often.
const ABSENT_FOR_MS: u64 = 1000;
const TRY_INTERVAL_MS: u64 = 1000;
/// After a configuration change, while the game lays its UI out again: no search.
pub const SETTLE_MS: u64 = 3000;
/// Finds in a row, within `AGREE_ROWS` of each other, before the readout is read there (each find
/// already decodes both lines under the label).
const AGREEING: u32 = 2;
const AGREE_ROWS: i32 = 1;
/// Reads at the rows in use that settle them.
const CONFIRMING: u32 = 3;
/// Searches in a row that find nothing before the next waits for another seat or weapon.
const FRUITLESS: u32 = 10;

#[derive(Default)]
pub struct ReadoutRows {
    /// Rows (reference geometry) the readout is read off its rule.
    shift: i32,
    settled: bool,
    /// From when the configuration's UI is taken as laid out.
    settled_from: u64,
    absent_since: Option<u64>,
    reads: u32,
    /// The latest find and how many agreed in a row.
    candidate: Option<(i32, u32)>,
    last_try: Option<u64>,
    fruitless: u32,
    /// The seat and weapon the fruitless searches were made at.
    context: u64,
}

impl ReadoutRows {
    /// Another configuration: the rows remembered for it, else the rule's. `changed_at`: when the
    /// configuration changed (its UI is laid out `SETTLE_MS` later); `None` for the first one seen,
    /// already on screen.
    pub fn reset(&mut self, changed_at: Option<u64>, remembered: Option<i32>) {
        *self = Self { shift: remembered.unwrap_or(0), settled_from: changed_at.map_or(0, |t| t + SETTLE_MS), ..Self::default() };
    }

    pub fn settled(&self) -> bool {
        self.settled
    }

    /// The readout's shift (columns, rows) at the reference geometry.
    pub fn shift(&self) -> (i32, i32) {
        (0, self.shift)
    }

    /// One frame's readout at the rows in use: read, or not found at all (`absent`; a label found
    /// with digits that do not decode is at its rows).
    pub fn note(&mut self, read: bool, absent: bool, now_ms: u64) {
        if read {
            self.reads += 1;
            self.settled |= self.reads >= CONFIRMING;
        }
        self.absent_since = if absent { self.absent_since.or(Some(now_ms)) } else { None };
    }

    /// Whether to look for the readout over the rows around its place on this frame. `may_show`:
    /// nothing says it is not on screen (the seat menu puts the player at the gunner seat or does
    /// not know the player's row yet, the weapon is not one without a readout, no map or sight
    /// over the screen); `context`: the seat and weapon, a change of which starts fruitless
    /// searches over.
    pub fn due(&mut self, may_show: bool, context: u64, now_ms: u64) -> bool {
        if context != self.context {
            self.context = context;
            self.fruitless = 0;
        }
        let absent_long = self.absent_since.is_some_and(|t| now_ms.saturating_sub(t) >= ABSENT_FOR_MS);
        let due = !self.settled
            && may_show
            && absent_long
            && self.fruitless < FRUITLESS
            && now_ms >= self.settled_from
            && self.last_try.is_none_or(|t| now_ms.saturating_sub(t) >= TRY_INTERVAL_MS);
        if due {
            self.last_try = Some(now_ms);
        }
        due
    }

    /// A search's result: the rows the readout was found off the ones in use. The new shift when
    /// the readout is to be read elsewhere from now on.
    pub fn found(&mut self, off: Option<i32>) -> Option<i32> {
        let Some(off) = off else {
            self.fruitless += 1;
            self.candidate = None;
            return None;
        };
        self.fruitless = 0;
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
        if at == self.shift {
            return None;
        }
        self.shift = at;
        self.reads = 0;
        self.absent_since = None;
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not found for a second after the configuration changed and settled: a search each second;
    /// finds that agree move the readout; reads there settle it, and nothing is looked for again.
    #[test]
    fn found_off_its_rule_the_readout_is_read_there() {
        let mut r = ReadoutRows::default();
        r.reset(Some(0), None);
        r.note(false, true, 0);
        assert!(!r.due(true, 1, 2000), "the configuration is still settling");
        r.note(false, true, 3000);
        assert!(r.due(true, 1, 3000));
        assert!(!r.due(true, 1, 3500), "a second search waits");
        assert_eq!(r.found(Some(10)), None);
        assert!(r.due(true, 1, 4000));
        assert_eq!(r.found(Some(5)), None, "far from the first find: starts over");
        assert!(r.due(true, 1, 5000));
        assert_eq!(r.found(Some(6)), Some(6));
        assert_eq!(r.shift(), (0, 6));
        for t in [5100, 5200, 5300] {
            r.note(true, false, t);
        }
        r.note(false, true, 6000);
        assert!(!r.due(true, 1, 8000), "settled: not looked for again");
    }

    /// Read at the rule: settled there; a label without digits is not a reason to search.
    #[test]
    fn read_where_it_is_looked_for_it_is_not_searched_for() {
        let mut r = ReadoutRows::default();
        r.reset(Some(0), Some(-6));
        r.note(false, false, 4000);
        assert!(!r.due(true, 1, 6000), "the label is there");
        for t in [6100, 6200, 6300] {
            r.note(true, false, t);
        }
        r.note(false, true, 7000);
        assert!(!r.due(true, 1, 9000));
        assert_eq!(r.shift(), (0, -6));
    }

    /// Nothing found ten times: no more searches until the seat or the weapon changes; nor while
    /// the readout should not show.
    #[test]
    fn fruitless_searches_wait_for_another_seat() {
        let mut r = ReadoutRows::default();
        r.reset(None, None);
        r.note(false, true, 0);
        let mut t = 1000;
        for _ in 0..FRUITLESS {
            assert!(r.due(true, 1, t));
            assert_eq!(r.found(None), None);
            t += 1000;
        }
        assert!(!r.due(true, 1, t));
        assert!(!r.due(false, 2, t + 1000), "the readout should not show");
        assert!(r.due(true, 2, t + 2000), "another seat");
    }
}

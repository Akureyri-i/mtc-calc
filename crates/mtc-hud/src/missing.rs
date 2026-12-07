//! Elements that should show and are not found: logged with where they were looked for, and
//! counted for the run record, so a configuration the rules miss shows in the log and in the
//! statistics instead of the HUD staying silent. Only the log and the record: what the HUD does
//! does not change.

/// What should show is missed after this long without it.
const MISSING_AFTER_MS: u64 = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    /// The bottom group at the gunner seat (any: tanks have the weapon box too) off the full map:
    /// neither the weapon box nor the angle readout found. A game window over the box alone (the
    /// squad list) leaves the readout showing.
    BottomGroup,
    /// The angle readout of an artillery weapon while the weapon box is found in place.
    Readout,
}

impl Element {
    const ALL: [Self; 2] = [Self::BottomGroup, Self::Readout];

    pub fn name(self) -> &'static str {
        match self {
            Self::BottomGroup => "bottom group",
            Self::Readout => "angle readout",
        }
    }
}

#[derive(Default)]
pub struct MissingWatch {
    /// Since when each element (`Element::ALL` order) should have shown and has not.
    since: [Option<u64>; 2],
    /// Already told for this spell of missing.
    told: [bool; 2],
}

impl MissingWatch {
    /// Another configuration: nothing is missed yet.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Whether anything has been missing for `MISSING_AFTER_MS` or more at `now_ms`, and how long
    /// the longest has (ms).
    pub fn missing_for(&self, now_ms: u64) -> Option<u64> {
        self.since.iter().flatten().map(|&t| now_ms.saturating_sub(t)).filter(|&d| d >= MISSING_AFTER_MS).max()
    }

    pub fn missing_long(&self, now_ms: u64) -> bool {
        self.missing_for(now_ms).is_some()
    }

    /// One frame: whether `element` should show and whether it was found. After
    /// `MISSING_AFTER_MS` of it missing, once per spell, the log names it with `detail` (where it
    /// was looked for, the best score) and the run record counts it.
    pub fn check(&mut self, element: Element, expected: bool, found: bool, now_ms: u64, detail: impl FnOnce() -> String) {
        let i = Element::ALL.iter().position(|&e| e == element).expect("element");
        if !expected || found {
            self.since[i] = None;
            self.told[i] = false;
            return;
        }
        let since = *self.since[i].get_or_insert(now_ms);
        if self.told[i] || now_ms.saturating_sub(since) < MISSING_AFTER_MS {
            return;
        }
        self.told[i] = true;
        let detail = detail();
        log::warn!("The {} should show and has not been found for {:.0} s: {detail}", element.name(), MISSING_AFTER_MS as f64 / 1000.0);
        crate::diag::note(crate::diag::Event::Missing(element.name()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Told once after five seconds missing, again only after it was found in between; not while
    /// it is not expected.
    #[test]
    fn told_once_per_spell() {
        let mut w = MissingWatch::default();
        let mut told = 0;
        let mut detail = || {
            told += 1;
            String::new()
        };
        w.check(Element::Readout, true, false, 0, &mut detail);
        w.check(Element::Readout, true, false, 4000, &mut detail);
        w.check(Element::Readout, true, false, 5000, &mut detail);
        w.check(Element::Readout, true, false, 9000, &mut detail);
        w.check(Element::Readout, false, false, 10_000, &mut detail);
        w.check(Element::Readout, true, false, 11_000, &mut detail);
        w.check(Element::Readout, true, true, 12_000, &mut detail);
        w.check(Element::Readout, true, false, 13_000, &mut detail);
        w.check(Element::Readout, true, false, 18_000, &mut detail);
        assert_eq!(told, 2);
    }
}

//! The full map's hint row (the Ping icon that tells V1 is open) looked for along its whole band
//! when the minimap goes away and no view takes its place: the rules put the row a fixed way left
//! of the full map's right edge, which some clients do not draw it at. Found there, the row's shift
//! is kept for the cues (`CueReader::set_hint_shift`) until the display configuration changes.

use mtc_vision::FrameView;
use mtc_vision::map::{CueReader, MapView, ViewCues};

/// After the minimap goes away the band is looked at for this long (ms), every `SCAN_EVERY_MS`:
/// the full map takes about a frame to come up after M.
const SCAN_FOR_MS: u64 = 2_000;
const SCAN_EVERY_MS: u64 = 250;
/// Until the full map has been seen on this configuration, also this often (ms) whenever no view
/// shows: where the minimap is not recognised well either, its going away is not seen.
const UNSEEN_SCAN_EVERY_MS: u64 = 2_000;
/// The band score from which the best match is taken for the Ping icon. On players' full-map
/// screenshots the icon scored 0.84-0.89 where the rules missed it; along the band on 2629
/// recorded frames without the full map no window scored above 0.41.
const LEARN_SCORE: f32 = 0.7;

#[derive(Default)]
pub struct HintRowSearch {
    /// The minimap was shown on the last frame that showed a view.
    after_minimap: bool,
    /// When the minimap went away with no view after it (none, not in the sight).
    gone_at: Option<u64>,
    /// The last frame showed no view (none, not in the sight).
    no_view: bool,
    /// The full map has been seen on this configuration (where the cues look for it).
    full_seen: bool,
    last_scan: Option<u64>,
    shift: (i32, i32),
}

impl HintRowSearch {
    /// Where the full map's hint row was found off its rule (px).
    pub fn shift(&self) -> (i32, i32) {
        self.shift
    }

    /// Whether the band is to be read back and looked along on this frame.
    pub fn due(&self, now_ms: u64) -> bool {
        let since_scan = |ms: u64| self.last_scan.is_none_or(|t| now_ms.saturating_sub(t) >= ms);
        let after_minimap = self.gone_at.is_some_and(|t| now_ms.saturating_sub(t) <= SCAN_FOR_MS) && since_scan(SCAN_EVERY_MS);
        after_minimap || (self.no_view && !self.full_seen && since_scan(UNSEEN_SCAN_EVERY_MS))
    }

    /// The cues a frame read (`cues_read`), and the band read back when `due`: with no view shown
    /// the Ping icon is looked for along it, and when found off where the cues look the row moves
    /// there and the cues are read again (the band covers the icon's new place).
    pub fn after_read(&mut self, cues: &mut CueReader, cues_read: ViewCues, band: Option<&FrameView>, views: &[FrameView], client_origin: (i32, i32), now_ms: u64) -> ViewCues {
        let mut read = cues_read;
        if let Some(band) = band.filter(|_| read.primary().is_none() && !read.scoped()) {
            self.last_scan = Some(now_ms);
            if let Some((score, shift)) = cues.find_ping(std::slice::from_ref(band), client_origin)
                && score >= LEARN_SCORE
                && shift != self.shift
            {
                log::info!("Full map's hint row found {} px right and {} px down of its rule (score {score:.2}, before {:?}): the cues read it there", shift.0, shift.1, self.shift);
                self.shift = shift;
                cues.set_hint_shift(shift);
                crate::diag::note(crate::diag::Event::HintShift(shift));
                let mut all: Vec<FrameView> = views.to_vec();
                all.push(*band);
                read = cues.read_views(&all, client_origin);
            }
        }
        self.no_view = read.primary().is_none() && !read.scoped();
        self.full_seen |= read.shows(MapView::Full);
        if read.shows(MapView::Mini) {
            self.after_minimap = true;
            self.gone_at = None;
        } else if read.primary().is_some() || read.scoped() {
            self.after_minimap = false;
            self.gone_at = None;
        } else if std::mem::take(&mut self.after_minimap) {
            self.gone_at = Some(now_ms);
        }
        read
    }

    /// The row's shift for cues built again for the same configuration (a container located).
    pub fn apply(&self, cues: &mut CueReader) {
        cues.set_hint_shift(self.shift);
    }

    /// Another display configuration: the shift found on this one no longer holds.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The band is looked along for a while after the minimap goes away, at its own pace, and
    /// until the full map has been seen also now and then while no view shows.
    #[test]
    fn looks_after_the_minimap_goes() {
        let mini = ViewCues { m_key_score: 0.9, ..ViewCues::NONE };
        let none = ViewCues { m_key_score: 0.1, ping_score: 0.1, ..ViewCues::NONE };
        let full = ViewCues { ping_score: 0.9, ..none };
        let data = vec![0u8; 16 * 16 * 3];
        let band = FrameView::rgb(&data, 16, 16);
        let mut cues = CueReader::new();
        let mut s = HintRowSearch::default();
        s.after_read(&mut cues, mini, None, &[], (0, 0), 0);
        assert!(!s.due(100), "minimap on screen");
        s.after_read(&mut cues, none, None, &[], (0, 0), 1_000);
        assert!(s.due(1_000), "minimap just gone");
        s.after_read(&mut cues, none, Some(&band), &[], (0, 0), 1_000);
        assert!(!s.due(1_100) && s.due(1_250), "every 250 ms");
        s.after_read(&mut cues, none, Some(&band), &[], (0, 0), 2_900);
        assert!(!s.due(3_200) && s.due(4_900), "past the window: every 2 s while the full map is unseen");
        s.after_read(&mut cues, full, None, &[], (0, 0), 5_000);
        s.after_read(&mut cues, none, None, &[], (0, 0), 5_100);
        assert!(!s.due(9_000), "full map seen, not after the minimap: nothing to look for");
    }
}

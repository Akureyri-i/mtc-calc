//! Skipping the angle readout's decode on a frame whose bright text is the same as on the frame
//! last decoded: the same text decodes to the same result, which stands. The digits and labels
//! are the region's brightest pixels, so a changed digit changes the bright pixels; a moving
//! scene behind them changes nothing that is compared unless it is as bright.
use std::time::{Duration, Instant};

use mtc_vision::{FrameView, PixelFormat};
use mtc_vision::aim::{AimResult, TextScale};

/// What the reader decodes with: its text scale and value-line offset. The same pixels decode
/// differently once these change (a scale fitted on screen reads what the rule's did not).
pub type ReaderSettings = (TextScale, i32);

/// The result is decoded again at least this often whatever the comparison says.
const REFRESH: Duration = Duration::from_millis(500);

/// A frame region's bright pixels: those whose darkest channel reaches three quarters of the
/// region's brightest. Taken against the region's own brightest pixel, the test is the same on a
/// display that renders the white text dimmer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextMask {
    rect: (i32, i32, u32, u32),
    level: u8,
    bits: Vec<u64>,
}

impl TextMask {
    /// The mask of `rect` (frame x, y, width, height) in `view`; `None` when the view does not
    /// cover it.
    pub fn of(view: &FrameView, rect: (i32, i32, u32, u32)) -> Option<Self> {
        let (x0, y0, w, h) = rect;
        if w == 0 || h == 0 || !view.covers(x0, y0, w as i32, h as i32) {
            return None;
        }
        // Each pixel's darkest channel (the channels' order does not matter for it), row by row
        // from the buffer.
        let bpp = match view.format {
            PixelFormat::Rgb => 3,
            PixelFormat::Bgra | PixelFormat::BgraPeak => 4,
        };
        let (w, h) = (w as usize, h as usize);
        let mut darkest = Vec::with_capacity(w * h);
        for y in 0..h {
            let start = ((y0 - view.origin.1) as usize + y) * view.stride + (x0 - view.origin.0) as usize * bpp;
            let row = &view.data[start..start + w * bpp];
            darkest.extend(row.chunks_exact(bpp).map(|p| p[0].min(p[1]).min(p[2])));
        }
        let top = darkest.iter().copied().max().unwrap_or(0);
        let level = (u16::from(top) * 3 / 4) as u8;
        let mut bits = vec![0u64; (w * h).div_ceil(64)];
        for (k, &d) in darkest.iter().enumerate() {
            if d > level {
                bits[k / 64] |= 1 << (k % 64);
            }
        }
        Some(Self { rect, level, bits })
    }
}

/// Two results that show the same: the same lines read at the same place (the decoding cost
/// may differ with the scene's pixels under the anti-aliased edges).
pub fn same_reading(a: &AimResult, b: &AimResult) -> bool {
    match (a, b) {
        (AimResult::Read(x), AimResult::Read(y)) => x.elevation_text == y.elevation_text && x.azimuth_text == y.azimuth_text && x.label_x == y.label_x && x.anchor_x == y.anchor_x,
        _ => a == b,
    }
}

/// The last decode that may be reused: its region's mask, the reader's settings, its result and
/// when it was made.
#[derive(Default)]
pub struct ReadoutSkip {
    last: Option<(TextMask, ReaderSettings, AimResult, Instant)>,
    /// Frames whose decode was skipped, and decoded, since the last `take_counts`.
    skipped: u32,
    decoded: u32,
}

impl ReadoutSkip {
    /// The last result, when `mask` and the reader's `settings` are the last decode's and that
    /// decode is recent; `None`: decode.
    pub fn reuse(&mut self, mask: Option<&TextMask>, settings: ReaderSettings, now: Instant) -> Option<AimResult> {
        let (last, last_settings, result, at) = self.last.as_ref()?;
        if mask != Some(last) || settings != *last_settings || now.saturating_duration_since(*at) >= REFRESH {
            return None;
        }
        self.skipped += 1;
        Some(result.clone())
    }

    /// A decode on this frame: of the region whose mask is `mask`, or of another region (the
    /// whole strip read after the nearby one failed: `None`, not to be reused).
    pub fn decoded(&mut self, mask: Option<TextMask>, settings: ReaderSettings, result: &AimResult, now: Instant) {
        self.decoded += 1;
        self.last = mask.map(|m| (m, settings, result.clone(), now));
    }

    /// The frames skipped and decoded since the last call.
    pub fn take_counts(&mut self) -> (u32, u32) {
        (std::mem::take(&mut self.skipped), std::mem::take(&mut self.decoded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(digit_at: Option<(usize, usize)>, background: u8) -> Vec<u8> {
        let (w, h) = (40usize, 20usize);
        let mut data = vec![background; w * h * 3];
        // A "label" always there and a "digit" that moves.
        for x in 2..12 {
            data[(5 * w + x) * 3..(5 * w + x) * 3 + 3].copy_from_slice(&[250, 250, 250]);
        }
        if let Some((x, y)) = digit_at {
            data[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&[245, 248, 250]);
        }
        data
    }

    /// The same text over another scene is the same mask; a changed digit or a dimmer display's
    /// text is told apart only as far as it changes the bright pixels.
    #[test]
    fn the_mask_follows_the_text_not_the_scene() {
        let rect = (0, 0, 40, 20);
        let mask = |data: &[u8]| TextMask::of(&FrameView::rgb(data, 40, 20), rect).expect("covered");
        let a = frame(Some((20, 12)), 30);
        assert_eq!(mask(&a), mask(&frame(Some((20, 12)), 90)), "the scene behind changed");
        assert_ne!(mask(&a), mask(&frame(Some((21, 12)), 30)), "a digit changed");
        // White rendered at 200 instead of 250: the same shapes still compare.
        let dim: Vec<u8> = a.iter().map(|&v| if v > 200 { 200 } else { v }).collect();
        let dim_moved: Vec<u8> = frame(Some((21, 12)), 30).iter().map(|&v| if v > 200 { 200 } else { v }).collect();
        assert_ne!(mask(&dim), mask(&dim_moved), "a digit changed on a dim display");
    }

    #[test]
    fn a_result_is_reused_only_for_the_same_mask_and_while_recent() {
        let data = frame(Some((20, 12)), 30);
        let view = FrameView::rgb(&data, 40, 20);
        let m = TextMask::of(&view, (0, 0, 40, 20));
        let mut skip = ReadoutSkip::default();
        let t0 = Instant::now();
        let s = (TextScale::REFERENCE, 0);
        assert!(skip.reuse(m.as_ref(), s, t0).is_none(), "nothing decoded yet");
        skip.decoded(m.clone(), s, &AimResult::Absent, t0);
        assert_eq!(skip.reuse(m.as_ref(), s, t0 + Duration::from_millis(100)), Some(AimResult::Absent));
        assert!(skip.reuse(m.as_ref(), s, t0 + REFRESH).is_none(), "decoded again now and then");
        assert!(skip.reuse(m.as_ref(), (TextScale::REFERENCE, 2), t0 + Duration::from_millis(100)).is_none(), "the reader's settings changed");
        let other = TextMask::of(&FrameView::rgb(&frame(None, 30), 40, 20), (0, 0, 40, 20));
        assert!(skip.reuse(other.as_ref(), s, t0 + Duration::from_millis(100)).is_none(), "the text changed");
        skip.decoded(None, s, &AimResult::Absent, t0);
        assert!(skip.reuse(m.as_ref(), s, t0 + Duration::from_millis(100)).is_none(), "another region was decoded");
        assert_eq!(skip.take_counts(), (1, 2));
    }
}

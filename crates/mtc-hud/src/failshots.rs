//! Pictures of recent recognition failures, for problem reports: the regions the program had just
//! read when a recognizer failed (the angle readout lost right after it was read, or read but not
//! made out; no view after M or X; a loading whose charge or shell was not read), kept in memory.
//! A shot's pictures (the readout as it was fired, the map as it was due to land) are held until
//! the shot is settled and kept only when it came to no usable X. A report with screenshots ticked
//! carries them with the moment each was taken (seconds since start, as the log counts), so a
//! failure that comes and goes is in the report even when the picture at the moment of the report
//! reads fine.

use std::collections::VecDeque;

use mtc_capture::readback::Region;
use mtc_dataset::image::RgbImage;

/// At most one picture of a kind this often (s).
const EVERY_S: f64 = 1.0;

/// The kinds and how many pictures of each are kept: a dozen of the readout's narrow strip, fewer
/// of the loading area and the map (a few MB a picture on a large screen).
const KINDS: [(&str, usize); 6] = [("readout-lost", 12), ("readout-unread", 8), ("view-none", 8), ("loading-unread", 2), ("shot-readout", 6), ("landing-map", 3)];

/// Pictures held for shots not settled yet, at most (the oldest dropped first).
const HELD_MAX: usize = 8;

/// The frame being read: its size, the client in it (x, y, width, height), the display scaling and
/// the rows the readout sits off its rule. A picture kept from before the window changed is placed
/// by its own.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Screen {
    pub frame: (u32, u32),
    pub client: [i32; 4],
    pub dpi: u32,
    pub readout_rows: i32,
}

/// A region as it was read, and where: x, y, width, height in the captured frame.
pub struct Picture {
    pub image: RgbImage,
    pub place: [i32; 4],
    pub screen: Screen,
}

impl Picture {
    fn of(region: &Region, screen: Screen) -> Self {
        Self { image: image_of(region, None), place: [region.x, region.y, region.width as i32, region.height as i32], screen }
    }
}

#[derive(Default)]
pub struct FailShots {
    /// Per kind (as `KINDS`): when the last picture was taken and the pictures kept, oldest first.
    kept: [(Option<f64>, VecDeque<(f64, Vec<Picture>)>); 6],
    /// Pictures waiting on their shot (its key), oldest first: kind, when, the picture.
    held: VecDeque<(u64, usize, f64, Picture)>,
    /// What the pictures added from now on are taken from.
    pub screen: Screen,
}

impl FailShots {
    fn slot(kind: &str) -> Option<usize> {
        KINDS.iter().position(|(k, _)| *k == kind)
    }

    /// Whether a picture of `kind` is taken at `now_s` (not one taken in the last `EVERY_S`).
    pub fn wants(&self, kind: &str, now_s: f64) -> bool {
        Self::slot(kind).is_some_and(|i| self.kept[i].0.is_none_or(|t| now_s - t >= EVERY_S))
    }

    /// Keeps the regions read at `now_s` as one picture of `kind` (several regions: the parts of
    /// it), dropping the oldest beyond the kind's count.
    pub fn add(&mut self, kind: &str, now_s: f64, regions: &[&Region]) {
        let Some(i) = Self::slot(kind) else { return };
        let images: Vec<Picture> = regions.iter().filter(|r| r.width > 0 && r.height > 0).map(|r| Picture::of(r, self.screen)).collect();
        if images.is_empty() {
            return;
        }
        let (last, shots) = &mut self.kept[i];
        *last = Some(now_s);
        shots.push_back((now_s, images));
        while shots.len() > KINDS[i].1 {
            shots.pop_front();
        }
    }

    /// Holds the region read at `now_s` as a picture of `kind` for the shot `key` (`release` keeps
    /// it, `forget` drops it).
    pub fn hold(&mut self, kind: &str, key: u64, now_s: f64, region: &Region) {
        let Some(i) = Self::slot(kind) else { return };
        if region.width == 0 || region.height == 0 {
            return;
        }
        self.held.push_back((key, i, now_s, Picture::of(region, self.screen)));
        while self.held.len() > HELD_MAX {
            self.held.pop_front();
        }
    }

    /// Whether a picture of `kind` is held for the shot `key`.
    pub fn holds(&self, kind: &str, key: u64) -> bool {
        Self::slot(kind).is_some_and(|i| self.held.iter().any(|(k, j, ..)| *k == key && *j == i))
    }

    /// The shot `key` came to no usable X: its pictures are kept for a report.
    pub fn release(&mut self, key: u64) {
        let (mine, rest): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.held).into_iter().partition(|(k, ..)| *k == key);
        self.held = rest;
        for (_, i, at, image) in mine {
            let shots = &mut self.kept[i].1;
            shots.push_back((at, vec![image]));
            while shots.len() > KINDS[i].1 {
                shots.pop_front();
            }
        }
    }

    /// The shot `key` landed as predicted: its pictures are dropped.
    pub fn forget(&mut self, key: u64) {
        self.held.retain(|(k, ..)| *k != key);
    }

    /// Every picture kept: its kind, when, its parts.
    pub fn all(&self) -> impl Iterator<Item = (&'static str, f64, &[Picture])> {
        KINDS.iter().zip(&self.kept).flat_map(|((kind, _), (_, shots))| shots.iter().map(move |(t, parts)| (*kind, *t, parts.as_slice())))
    }
}

/// A read-back region (B, G, R, A) as an RGB image, its columns from `mask_from` on blacked out.
pub fn image_of(region: &Region, mask_from: Option<u32>) -> RgbImage {
    let mut image = RgbImage::new(region.width, region.height);
    for py in 0..region.height as usize {
        for px in 0..region.width as usize {
            if mask_from.is_some_and(|m| px as u32 >= m) {
                continue;
            }
            let i = (py * region.width as usize + px) * 4;
            let o = (py * region.width as usize + px) * 3;
            image.data[o] = region.data[i + 2];
            image.data[o + 1] = region.data[i + 1];
            image.data[o + 2] = region.data[i];
        }
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(w: u32, h: u32, bgra: [u8; 4]) -> Region {
        Region { x: 0, y: 0, width: w, height: h, data: bgra.repeat((w * h) as usize) }
    }

    /// One picture a second per kind, the newest few kept, kinds apart; the colours come out RGB.
    #[test]
    fn failures_are_kept_a_few_a_kind() {
        let mut f = FailShots::default();
        let r = region(2, 1, [10, 20, 30, 255]);
        for k in 0..20 {
            let t = f64::from(k) * 0.5;
            if f.wants("readout-lost", t) {
                f.add("readout-lost", t, &[&r]);
            }
        }
        let lost: Vec<f64> = f.all().filter(|(k, ..)| *k == "readout-lost").map(|(_, t, _)| t).collect();
        // Taken at 0, 1, 2 … 9 s (every other try), all 10 kept (12 at most).
        assert_eq!(lost, (0..10).map(f64::from).collect::<Vec<_>>());
        for k in 0..6 {
            f.add("loading-unread", f64::from(k), &[&r]);
        }
        assert_eq!(f.all().filter(|(k, ..)| *k == "loading-unread").count(), 2);
        assert!(!f.wants("no such kind", 0.0));
        let (_, _, parts) = f.all().next().expect("a picture");
        assert_eq!(&parts[0].image.data[..3], &[30, 20, 10]);
        assert_eq!(parts[0].place, [0, 0, 2, 1]);
    }

    /// A shot's pictures wait on it: kept when it is released, dropped when forgotten.
    #[test]
    fn shot_pictures_wait_on_the_shot() {
        let mut f = FailShots::default();
        let r = region(2, 1, [10, 20, 30, 255]);
        f.hold("shot-readout", 1, 10.0, &r);
        f.hold("shot-readout", 2, 12.0, &r);
        f.hold("landing-map", 1, 15.0, &r);
        assert!(f.holds("landing-map", 1) && !f.holds("landing-map", 2));
        assert_eq!(f.all().count(), 0, "nothing in a report before the shot is settled");
        f.forget(2);
        f.release(1);
        let kept: Vec<(&str, f64)> = f.all().map(|(k, t, _)| (k, t)).collect();
        assert_eq!(kept, vec![("shot-readout", 10.0), ("landing-map", 15.0)]);
        assert!(f.held.is_empty());
    }
}

//! Target memory for the current round.
//!
//! Markers are recorded by their label ("A3") from V1/V2 sightings; each target keeps the
//! position from its highest-resolution sighting (container size × zoom), averaging sightings of
//! equal resolution. The game puts every marker, placed or dragged, on a lattice of
//! `LATTICE_M` counted from the map's centre: seen large enough to tell the lattice points apart
//! (`LATTICE_MIN_PX`), a marker is on one exactly and stays there (`Target::pinned`). V3 and
//! unlabelled sightings only refresh a matching target.
//!
//! Game rules this follows:
//! - Each squad member's markers carry a letter by joining order: the squad's creator (or a
//!   player alone) A, then B, C… Same green diamond, told apart only by the label, so only in
//!   V1/V2. The player's own letter is learned when they place a marker
//!   (`MapFrame::placed`, a right click on V1 away from any marker): the label that appears at the
//!   clicked spot, on a spot that showed no marker before. A until then; kept across rounds (the
//!   squad stays). Learning a new letter drops the targets taken so far (another member's).
//! - The book follows one letter at a time: the player's by default, another member's when chosen
//!   (`follow`: a teammate marking for the player to fire at). Switching drops the targets of the
//!   letter followed before; the chosen letter's markers come in from the next V1/V2 frames like
//!   any new markers. Placing a marker of their own brings the book back to the player's letter,
//!   and so does a new round.
//! - At most `MAX_OWN` markers; placing one more removes the one with the smallest number.
//! - A new marker gets the largest number on the map + 1 (A1 on an empty map). So a known label
//!   placed again (seen at a new position) means every own marker numbered n or higher that was
//!   there before it is gone (higher numbers first seen since were placed after it).
//!
//! Removal: deleting in V1 shows "Remove marker" while hovering; the hovered target is removed
//! once it is missing where it should show while the other targets in view are there. A target
//! that should show and stays missing for `MISSING_MS` while other own markers are seen is
//! removed too (the hover can fall between frames). Emptying the map (Clear all, or deleting every
//! marker) is taken from the cursor on Clear all followed by a frame with no own marker where
//! targets should show, or from such frames lasting `EMPTIED_MS`. Targets next to an objective
//! icon are expected to show like any other: one icon never hides both the diamond and the label,
//! and either places the marker.
//!
//! The map is often closed right after a deletion or Clear all, so the minimap (on screen all the
//! time) finishes the job: a target whose minimap spot shows plain map (`MapFrame::spot_clear`:
//! no marker, nothing covering it) and no marker is absent there; a covered spot says nothing.
//! A target absent on `MINIMAP_CONFIRM` minimap frames in a row after it was hovered with "Remove
//! marker", or on `MINIMAP_UNSEEN` without, is gone. After the cursor was on Clear all, as many
//! frames showing no target and an absent one empty the map, covered targets included. Spots near
//! objective icons (`MINIMAP_OBJECTIVE_PX`, the icon is as large as on the big map) are not judged;
//! such a target deleted alone waits for the big map.
//!
//! New labels must hold for `CONFIRM_FRAMES` frames before they count; a candidate is dropped when
//! its spot is in view (V1/V2) and shows no marker. Markers are numbered in placement order, so
//! when a label is confirmed, waiting candidates with smaller numbers are confirmed first (a
//! marker is often seen once while it is placed in a zoomed view, then only after the view has
//! moved on). Labelled sightings are handled before unlabelled ones, in number order. A label
//! whose letter is cut by an icon (`?`) refreshes an own target with that number nearby, or, while
//! no squad marker has been seen, adds the next number when the label sits where its letter can be
//! cut (under an objective icon or past the container's top or right edge, as for hidden labels
//! below); anything else is ignored. A squad's vehicle icons are marker green, and glyph-like
//! pieces of them (a drone's rotor) read as such labels anywhere. A marker that
//! has just appeared (its spot was in view and empty in the previous V1/V2 frame) with its label
//! hidden under an objective icon gets the next number, likewise only without squad markers; a
//! marker that was already there may be older, so it waits for its label. When its real label
//! shows later, the target takes it. A label running past the container's top or right edge is hidden the same
//! way (a marker near the map's edge: the game writes the label up and right of the diamond).
//! Just after a drag, a diamond with its label hidden where no target is, while exactly one own
//! target's spot in view has emptied, is that target moved there (dragged to the map's edge).
//!
//! A known label far from its target: when every known label in view is shifted alike the view
//! is mis-registered and the frame is dropped; a single label that keeps its new position for
//! `RESTART_MS` replaces its target (deleted and placed again unseen).
//!
//! With input (`MapFrame::dragging`, the left button held in V1): the player may be dragging a
//! marker, which the game shows like a deletion — "Remove marker" under the cursor, the marker
//! gone from its spot — followed by its label elsewhere. While dragging, a single known label away
//! from its target moves the target there at once (`TargetEvent::Moved`), and nothing is removed.
//! A hovered marker that goes missing is removed only with a right click seen
//! (`MapFrame::right_click`); the hint itself shows before the click, while hovering.
//!
//! With the clicks themselves (`MapFrame::right_clicked`, `left_clicked`) the game's own rule
//! decides at the click: a right click on V1 deletes the player's marker nearest to it among those
//! whose hit area it is in (`HIT_RADIUS` of the point, or the label's box); another member's marker
//! there takes the click and nothing happens. A left click on "Clear all" empties the map. Either
//! is applied at the first V1 frame that shows it (the marker gone; no own marker), since a frame
//! captured just after the click can still show the marker, or by the minimap when the map closes
//! first. A click that is unclear (another marker about as near) or whose result never shows within
//! `CLICK_SHOWS_MS` is left to the rules above.

use crate::map::geometry::{MapTransform, MapView};
use crate::map::markers::{CUT_LETTER, MarkerSighting};

/// The lattice markers sit on (m on the ground, from the map's centre).
pub const LATTICE_M: f64 = 5.0;
/// A whole diamond pins its target when a lattice step is at least this large on screen (frame px)
/// and it is read within `LATTICE_MAX_OFF` steps of a point on both axes: diamonds are read 0.1–0.2
/// steps off (median), up to 1.9 px, which where a step is only 4 px can be near the middle between
/// two points.
const LATTICE_MIN_PX: f64 = 4.0;
const LATTICE_MAX_OFF: f64 = 0.3;

/// Most markers a player can have on the map.
pub const MAX_OWN: usize = 6;
/// The squad's letters: one per member, by joining order (the creator and up to ten more).
pub const LETTERS: [char; 11] = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K'];
/// Each letter's markers are counted over the V1/V2 frames of this long (ms): a label hidden in
/// one frame (another label over it) still counts.
const LETTERS_MS: u64 = 2000;
/// The player's letter until a placement shows it (alone, or the squad's creator).
const DEFAULT_SERIES: char = 'A';
/// A marker that appears within this long (ms) after the player placed one, at the clicked spot,
/// is theirs.
const PLACE_MS: u64 = 2000;
/// … within this (view px) of the clicked spot (the marker goes to the nearest lattice point, up to
/// half a step from the click on each axis).
const PLACE_PX: f64 = 8.0;
/// A labelled sighting this far (view px) from its target disagrees with it.
const REUSE_PX: f64 = 8.0;
/// Disagreeing labels shifted alike within this (view px) are one transform error.
const COMMON_SHIFT_PX: f64 = 3.0;
/// A disagreeing label replaces its target after holding its new position this long.
const RESTART_MS: u64 = 1000;
/// Frames without an own marker where targets should show, for this long, mean the map was
/// emptied even when the cursor was not seen on Clear all.
const EMPTIED_MS: u64 = 1000;
/// A target that should show and is missing this long, while other own markers are seen, is gone.
const MISSING_MS: u64 = 1500;
/// Label box of a marker relative to its point (frame px): x from, x to, y from, y to.
const LABEL_BOX: (f64, f64, f64, f64) = (9.0, 36.0, -27.0, -16.0);
/// Half-diagonal of an objective icon (frame px at the reference; `TargetBook::set_objective_scales`).
const OBJECTIVE_HALF: f64 = 20.5;
/// Frames a new label (or an unlabelled marker with a hidden label) must be seen in.
const CONFIRM_FRAMES: u32 = 2;
/// A diamond with a hidden label is taken for a dragged target this long (ms) after a drag.
const DRAG_HIDDEN_MS: u64 = 3000;
/// Unlabelled sightings match a target within this distance (view px).
const MATCH_PX: f64 = 6.0;
/// Cursor-to-marker distance (frame px) that counts as hovering it.
const HOVER_PX: f64 = 20.0;
/// Targets this close to the container edge (frame px) are not expected to be visible.
const EDGE_PX: f64 = 16.0;
/// A hover or Clear-all click is acted on within this long.
const ACTION_WINDOW_MS: u64 = 5000;
/// Consecutive V1 frames a hovered target must be missing to confirm its deletion.
const MISSING_FRAMES: u32 = 2;
/// Minimap frames in a row a target must be absent from a plain spot: after a hover with "Remove
/// marker" (or Clear all for every target), and without (the HUD reads the minimap every 500 ms).
const MINIMAP_CONFIRM: u32 = 2;
const MINIMAP_UNSEEN: u32 = 5;
/// Minimap spots this close (frame px at the reference) to an objective icon's centre are not judged.
const MINIMAP_OBJECTIVE_PX: f64 = 24.0;
/// Half-diagonal (L1, frame px at the reference) of an objective icon's diamond on the minimap:
/// an explicitly clicked deletion is still confirmed outside this overlap.
const MINIMAP_OBJECTIVE_COVER_PX: f64 = 20.5;
/// Sightings within this relative resolution count as equally good.
const SAME_SCALE: f64 = 0.01;
/// A same-resolution sighting this far (view px) from its target, held for `CONFIRM_FRAMES`
/// frames, is the marker placed again close by: it replaces the position instead of averaging.
const MOVED_PX: f64 = 1.5;
/// The game's hit area of a marker, in the units it draws markers in (`TargetBook::set_marker_unit`):
/// within `HIT_RADIUS` of its point, or in its label's box, which runs right from `HIT_LABEL.0` to
/// the label's width plus `HIT_LABEL.1` (`HIT_CHAR` per character, at least `HIT_LABEL_MIN`) and
/// down from `HIT_LABEL.2` to `HIT_LABEL.3`. A click takes the nearest marker whose area it is in.
const HIT_RADIUS: f64 = 16.0;
const HIT_LABEL: (f64, f64, f64, f64) = (4.5, 7.5, -30.5, -4.5);
const HIT_CHAR: f64 = 10.0;
const HIT_LABEL_MIN: f64 = 36.0;
/// A click is put on one of the player's markers only when no other marker it is on is within
/// this (frame px) of being as near: positions are read a pixel or two off.
const HIT_CLEAR_PX: f64 = 3.0;
/// What a click did (a marker deleted, the map emptied) must show within this long (ms).
const CLICK_SHOWS_MS: u64 = 1000;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// "A3".
    pub label: String,
    /// Normalised map coordinates.
    pub map: (f64, f64),
    /// Frame px per map unit of the sighting(s) behind `map`.
    pub scale: f64,
    /// Sightings averaged at that resolution.
    pub sightings: u32,
    /// `map` is the lattice point the marker is on, not a reading.
    pub pinned: bool,
    /// Consecutive V1 frames in which it should have been visible but was not.
    pub missing_frames: u32,
    /// Since when it should have been visible (V1/V2) but was not.
    pub missing_since: Option<u64>,
    /// Numbered by placement order because its label was hidden; replaced by the label once read.
    pub inferred: bool,
    /// A nearby position the marker keeps showing at (placed again close by), and how many frames.
    moved: Option<((f64, f64), u32)>,
    /// When it was first seen.
    first_seen: u64,
    /// Minimap frames in a row its plain spot showed no marker.
    minimap_absent: u32,
}

impl Target {
    fn new(label: String, map: (f64, f64), scale: f64, inferred: bool, first_seen: u64) -> Self {
        Self { label, map, scale, sightings: 1, pinned: false, missing_frames: 0, missing_since: None, inferred, moved: None, first_seen, minimap_absent: 0 }
    }

    fn number(&self) -> u32 {
        number_of(&self.label).unwrap_or(0)
    }

    /// The marker is seen somewhere else: at `at` by a reading at `scale`, or on lattice point `pin`.
    fn place(&mut self, at: (f64, f64), scale: f64, pin: Option<(f64, f64)>) {
        self.map = pin.unwrap_or(at);
        self.pinned = pin.is_some();
        self.scale = scale;
        self.sightings = 1;
        self.moved = None;
    }
}

fn number_of(label: &str) -> Option<u32> {
    label.get(1..)?.parse().ok()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetEvent {
    Added(String),
    Removed(String),
    /// Dragged to a new position: same target, same label.
    Moved(String),
    Cleared,
    /// The player's own letter, learned from a marker they placed; the targets of the
    /// letter assumed before are reported removed first.
    Series(char),
    /// Another member's letter followed by choice (`TargetBook::follow`); the targets of the
    /// letter followed before are reported removed first.
    Follow(char),
}

/// What one frame shows of the map.
pub struct MapFrame<'a> {
    pub t_ms: u64,
    pub transform: MapTransform,
    pub markers: &'a [MarkerSighting],
    /// V1 shows "Remove marker" (the cursor is on a marker).
    pub remove_hint: bool,
    /// The left button is held in V1 (input): markers may be dragged, none is being removed.
    pub dragging: bool,
    /// Whether a right click came recently (input); `None` without input. A hovered marker that
    /// goes missing is a deletion only with one: dragging shows the same hint and gap.
    pub right_click: Option<bool>,
    /// Frame-space cursor position.
    pub cursor: Option<(f64, f64)>,
    pub client_origin: (i32, i32),
    /// Minimap: whether the spot at a map position shows plain map (`markers::minimap_spot_clear`).
    pub spot_clear: Option<&'a dyn Fn((f64, f64)) -> bool>,
    /// Minimap: whether the spot at a map position shows no marker green (`markers::minimap_spot_no_green`),
    /// used to confirm an explicit deletion over bright or saturated terrain; falls back to
    /// `spot_clear` when `None`.
    pub spot_no_green: Option<&'a dyn Fn((f64, f64)) -> bool>,
    /// The latest right click on V1 away from any marker (the player placing one): when (ms, on
    /// the `t_ms` clock) and where (frame px). `None` without input.
    pub placed: Option<(u64, (f64, f64))>,
    /// The latest right click on V1, whatever it did: when (ms) and where (frame px). `None`
    /// without input.
    pub right_clicked: Option<(u64, (f64, f64))>,
    /// The latest left click on V1: when the button came up (ms), where it went down and where up
    /// (frame px). `None` without input.
    pub left_clicked: Option<LeftClick>,
}

/// A left click: when the button came up (ms), where it went down and where up (frame px).
pub type LeftClick = (u64, (f64, f64), (f64, f64));

/// Whose marker a sighting is.
#[derive(Clone, Debug, PartialEq)]
enum Owner {
    /// The player's, with its label.
    Own(String),
    /// Letter cut by an icon; number known.
    Cut(u32),
    /// A squad member's.
    Squad,
    /// No label read.
    Unlabelled,
}

fn owner(m: &MarkerSighting, series: char) -> Owner {
    match m.label.as_deref() {
        None => Owner::Unlabelled,
        Some(l) if l.starts_with(series) => Owner::Own(l.to_owned()),
        Some(l) if l.starts_with(CUT_LETTER) => number_of(l).map_or(Owner::Unlabelled, Owner::Cut),
        Some(_) => Owner::Squad,
    }
}

/// A placement being watched for its marker.
struct Placing {
    /// When the player clicked (ms).
    at: u64,
    /// The clicked spot (normalised map coordinates).
    map: (f64, f64),
    /// Where markers were before the click.
    before: Vec<(f64, f64)>,
}

/// A new label waiting for confirmation.
struct Pending {
    label: String,
    map: (f64, f64),
    /// Resolution of the sighting (0 when its outline was incomplete).
    scale: f64,
    /// Frames it was seen in.
    seen: u32,
    /// When it was first seen.
    first_seen: u64,
}

/// The "Clear all" button (x, y, width, height) from `MapFrame::client_origin`, in the geometry the
/// frames' transforms and cursor are in; the reference's until told.
#[derive(Clone, Copy)]
struct ClearAll((f64, f64, f64, f64));

impl Default for ClearAll {
    fn default() -> Self {
        Self(crate::layout::Placement::new((0, 0), crate::layout::UiLayout::REFERENCE).clear_all())
    }
}

/// The objective icons' size per view against the reference's (`MapView::ALL` order); 1 until told.
#[derive(Clone, Copy)]
struct ObjectiveScales([f64; 3]);

impl Default for ObjectiveScales {
    fn default() -> Self {
        Self([1.0; 3])
    }
}

impl ObjectiveScales {
    fn of(&self, view: MapView) -> f64 {
        self.0[MapView::ALL.iter().position(|&v| v == view).unwrap_or(0)]
    }
}

/// Frame px per unit the game draws markers in; the reference's until told.
#[derive(Clone, Copy)]
struct MarkerUnit(f64);

impl Default for MarkerUnit {
    fn default() -> Self {
        let layout = crate::layout::UiLayout::REFERENCE;
        Self(layout.game().map_scale() * f64::from(layout.dpi) / 96.0)
    }
}

#[derive(Default)]
pub struct TargetBook {
    clear_all: ClearAll,
    marker_unit: MarkerUnit,
    objective_scales: ObjectiveScales,
    targets: Vec<Target>,
    /// Right clicks on own targets awaiting a V1 frame that shows them gone: (label, when).
    deleting: Vec<(String, u64)>,
    /// A left click on "Clear all", when (short V1 window).
    clearing: Option<u64>,
    /// The right and left click last taken up (their times).
    clicks_seen: (Option<u64>, Option<u64>),
    /// Targets recently hovered with "Remove marker" or explicitly right-clicked: (label, when,
    /// explicit_click).
    hovered: Vec<(String, u64, bool)>,
    /// Last time the cursor was on "Clear all".
    clear_pressed: Option<u64>,
    /// Last time "Clear all" was explicitly left-clicked.
    clear_clicked: Option<u64>,
    /// Labels seen away from their targets: label, since when, where.
    disagreeing: Vec<(String, u64, (f64, f64))>,
    /// Since when no own marker has shown where targets should be.
    empty_since: Option<u64>,
    /// Minimap frames in a row, after Clear all, showing no target and at least one absent.
    minimap_empty: u32,
    /// Objective icon centres of the current map (normalised map coordinates).
    objectives: Vec<(f64, f64)>,
    /// New labels waiting for confirmation.
    pending: Vec<Pending>,
    /// Unlabelled new markers with a hidden label: where, frames seen, first seen.
    unnamed: Vec<((f64, f64), u32, u64)>,
    /// A squad member's marker has been seen this round.
    squad_seen: bool,
    /// The previous V1/V2 frame: its transform and where it showed markers.
    previous: Option<(MapTransform, Vec<(f64, f64)>)>,
    /// Lattice steps to the map's side.
    lattice: Option<f64>,
    /// When a drag was last seen (ms).
    last_drag: Option<u64>,
    /// The letter followed: the player's (once a placement showed it) unless another was chosen.
    series: Option<char>,
    /// The player's letter, once a placement showed it.
    own: Option<char>,
    /// Labels per letter in each recent V1/V2 frame (`LETTERS_MS`), by time.
    letter_frames: std::collections::VecDeque<(u64, [u32; LETTERS.len()])>,
    /// The labelled markers of the latest V1/V2 frame, every letter's: label, map position.
    labelled: Vec<(String, (f64, f64))>,
    /// A placement waiting for its marker.
    placing: Option<Placing>,
    /// The click time of the last placement taken up.
    placed_seen: Option<u64>,
}

impl TargetBook {
    pub fn targets(&self) -> &[Target] {
        &self.targets
    }

    pub fn target(&self, label: &str) -> Option<&Target> {
        self.targets.iter().find(|t| t.label == label)
    }

    /// The letter followed: the player's (learned from a placement, A until then) unless another
    /// member's was chosen.
    pub fn series(&self) -> char {
        self.series.unwrap_or(DEFAULT_SERIES)
    }

    /// The player's letter, once a placement showed it.
    pub fn own(&self) -> Option<char> {
        self.own
    }

    /// Forget everything (new round or map) but the player's letter: the squad outlasts a round.
    /// The book follows the player's letter again.
    pub fn reset(&mut self) {
        let (own, clear_all, marker_unit, objective_scales) = (self.own, self.clear_all, self.marker_unit, self.objective_scales);
        *self = Self::default();
        self.clear_all = clear_all;
        self.marker_unit = marker_unit;
        self.objective_scales = objective_scales;
        self.own = own;
        self.series = own;
    }

    /// Where the "Clear all" button is drawn (`Placement::clear_all`).
    pub fn set_clear_all(&mut self, button: (f64, f64, f64, f64)) {
        self.clear_all = ClearAll(button);
    }

    /// Frame px per unit the game draws V1's markers in, in the geometry the frames are in.
    pub fn set_marker_unit(&mut self, px: f64) {
        self.marker_unit = MarkerUnit(px);
    }

    /// The objective icons' size per view against the reference's (`MapView::ALL` order,
    /// `objectives::objective_icon_scale`).
    pub fn set_objective_scales(&mut self, scales: [f64; 3]) {
        self.objective_scales = ObjectiveScales(scales);
    }

    /// Follows another letter: the targets of the one followed now are reported removed and that
    /// letter's markers come in from the next V1/V2 frames. Nothing when it is followed already.
    pub fn follow(&mut self, letter: char) -> Vec<TargetEvent> {
        if letter == self.series() {
            return Vec::new();
        }
        let mut events = Vec::new();
        self.drop_targets(&mut events);
        self.series = Some(letter);
        events.push(TargetEvent::Follow(letter));
        events
    }

    /// Each letter on the map with its number of markers, over the recent V1/V2 frames (the
    /// followed letter at least as many as its targets).
    pub fn letters_seen(&self) -> Vec<(char, u32)> {
        let series = self.series();
        LETTERS
            .iter()
            .enumerate()
            .filter_map(|(i, &letter)| {
                let seen = self.letter_frames.iter().map(|f| f.1[i]).max().unwrap_or(0);
                let n = if letter == series { seen.max(self.targets.len() as u32) } else { seen };
                (n > 0).then_some((letter, n))
            })
            .collect()
    }

    /// The labelled markers of the latest V1/V2 frame, every letter's (label, map position).
    pub fn labelled(&self) -> &[(String, (f64, f64))] {
        &self.labelled
    }

    /// Reports every target removed and forgets what was waiting.
    fn drop_targets(&mut self, events: &mut Vec<TargetEvent>) {
        let mut gone: Vec<String> = self.targets.drain(..).map(|x| x.label).collect();
        gone.sort_by_key(|l| number_of(l));
        events.extend(gone.into_iter().map(TargetEvent::Removed));
        self.pending.clear();
        self.unnamed.clear();
        self.disagreeing.clear();
        self.hovered.clear();
        self.clear_pressed = None;
        self.clear_clicked = None;
        self.deleting.clear();
        self.clearing = None;
        self.empty_since = None;
        self.minimap_empty = 0;
    }

    /// Counts each letter's labels in a V1/V2 frame and keeps the labelled markers.
    fn note_letters(&mut self, frame: &MapFrame) {
        let mut counts = [0u32; LETTERS.len()];
        self.labelled.clear();
        for m in frame.markers {
            let Some(label) = m.label.as_deref() else { continue };
            let Some(i) = label.chars().next().and_then(|c| LETTERS.iter().position(|&l| l == c)) else { continue };
            if number_of(label).is_some() {
                counts[i] += 1;
                self.labelled.push((label.to_owned(), m.map));
            }
        }
        self.letter_frames.push_back((frame.t_ms, counts));
        while self.letter_frames.front().is_some_and(|f| frame.t_ms.saturating_sub(f.0) > LETTERS_MS) {
            self.letter_frames.pop_front();
        }
    }

    /// Learns the player's letter from the marker that appears where they just placed one; on a
    /// new letter the targets so far (another member's markers) are dropped.
    fn learn_series(&mut self, frame: &MapFrame, events: &mut Vec<TargetEvent>) {
        let t = &frame.transform;
        if t.view == MapView::Mini {
            return;
        }
        if let Some((at, point)) = frame.placed
            && self.placed_seen != Some(at)
        {
            self.placed_seen = Some(at);
            let before = self.previous.as_ref().map(|(_, seen)| seen.clone()).unwrap_or_default();
            self.placing = Some(Placing { at, map: t.to_map(point.0, point.1), before });
        }
        let Some(p) = &self.placing else { return };
        if frame.t_ms.saturating_sub(p.at) > PLACE_MS {
            self.placing = None;
            return;
        }
        let scale = t.scale();
        let px = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * scale;
        let letter = frame.markers.iter().find_map(|m| {
            let letter = m.label.as_deref()?.chars().next().filter(char::is_ascii_uppercase)?;
            (px(m.map, p.map) <= PLACE_PX && p.before.iter().all(|&b| px(b, m.map) > MATCH_PX)).then_some(letter)
        });
        let Some(letter) = letter else { return };
        self.placing = None;
        // The player's letter, and the one followed from now on (placing a marker of their own,
        // the player wants their own targets again).
        self.own = Some(letter);
        if letter != self.series() {
            self.drop_targets(events);
            events.push(TargetEvent::Series(letter));
        }
        self.series = Some(letter);
    }

    /// Objective icon centres of the current map (`data/objectives.json`), to tell when a new
    /// marker's label is hidden under one.
    pub fn set_objectives(&mut self, objectives: Vec<(f64, f64)>) {
        self.objectives = objectives;
    }

    /// The current map's side (m), for the lattice; `None` when it is not known exactly.
    pub fn set_map_size(&mut self, size_m: Option<f64>) {
        self.lattice = size_m.map(|m| m / LATTICE_M);
    }

    /// The lattice point of a marker read at `map` at `scale` (frame px per map unit), where that tells
    /// which one it is.
    fn lattice_point(&self, map: (f64, f64), scale: f64) -> Option<(f64, f64)> {
        let steps = self.lattice.filter(|n| scale / n >= LATTICE_MIN_PX)?;
        let axis = |v: f64| {
            let at = (v - 0.5) * steps;
            ((at - at.round()).abs() <= LATTICE_MAX_OFF).then(|| 0.5 + at.round() / steps)
        };
        Some((axis(map.0)?, axis(map.1)?))
    }

    /// Whether a marker at `map` was not there in the previous V1/V2 frame although its spot was in
    /// view (placed just now).
    fn just_appeared(&self, map: (f64, f64)) -> bool {
        self.previous.as_ref().is_some_and(|(pt, seen)| {
            let (fx, fy) = pt.to_frame(map.0, map.1);
            let inside = fx >= pt.left + EDGE_PX && fy >= pt.top + EDGE_PX && fx < pt.left + pt.size - EDGE_PX && fy < pt.top + pt.size - EDGE_PX;
            inside && seen.iter().all(|&m| ((m.0 - map.0).powi(2) + (m.1 - map.1).powi(2)).sqrt() * pt.scale() > MATCH_PX)
        })
    }

    fn largest_number(&self) -> u32 {
        self.targets.iter().map(Target::number).max().unwrap_or(0)
    }

    /// Whether the label box of a marker at `point` (frame px) is hidden: under an objective icon,
    /// or running past the container's top or right edge.
    fn label_hidden(&self, t: &MapTransform, point: (f64, f64)) -> bool {
        let (bx0, bx1, by0, by1) = LABEL_BOX;
        if point.1 + by0 < t.top || point.0 + bx1 > t.left + t.size {
            return true;
        }
        self.objectives.iter().any(|&(u, v)| {
            let (ox, oy) = t.to_frame(u, v);
            // L1 distance from the icon centre to the nearest point of the label box.
            let dx = (point.0 + bx0 - ox).max(ox - (point.0 + bx1)).max(0.0);
            let dy = (point.1 + by0 - oy).max(oy - (point.1 + by1)).max(0.0);
            dx + dy <= OBJECTIVE_HALF * self.objective_scales.of(t.view)
        })
    }

    /// Adds an own target; the smallest number goes when there are more than `MAX_OWN`.
    /// `placed_at`: the number was given to a marker placed again (a known label seen at a new
    /// position since then), so every target numbered at or above it that was there before is gone
    /// (a new An means the largest number on the map was n − 1). A label seen for the first time may
    /// be an older marker not seen before, so it implies nothing.
    fn add(&mut self, target: Target, placed_at: Option<u64>, events: &mut Vec<TargetEvent>) {
        if let Some(at) = placed_at {
            let n = target.number();
            let older = |x: &Target| x.number() == n || (x.number() > n && x.first_seen < at);
            let mut gone: Vec<&Target> = self.targets.iter().filter(|x| older(x)).collect();
            gone.sort_by_key(|x| x.number());
            events.extend(gone.iter().map(|x| TargetEvent::Removed(x.label.clone())));
            self.targets.retain(|x| !older(x));
        }
        events.push(TargetEvent::Added(target.label.clone()));
        self.targets.push(target);
        while self.targets.len() > MAX_OWN {
            let i = (0..self.targets.len()).min_by_key(|&i| self.targets[i].number()).expect("targets");
            events.push(TargetEvent::Removed(self.targets.remove(i).label));
        }
    }

    pub fn observe(&mut self, frame: &MapFrame) -> Vec<TargetEvent> {
        let mut events = Vec::new();
        let t = &frame.transform;
        let scale = t.scale();
        let px = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * scale;
        if frame.dragging {
            self.last_drag = Some(frame.t_ms);
        }
        self.learn_series(frame, &mut events);
        if t.view != MapView::Mini {
            self.note_letters(frame);
        }
        let series = self.series();
        // Own targets whose spot is in view with no diamond on it in this frame.
        let vacated: Vec<String> = if t.view == MapView::Mini {
            Vec::new()
        } else {
            self.targets
                .iter()
                .filter(|x| {
                    let (fx, fy) = t.to_frame(x.map.0, x.map.1);
                    x.label.starts_with(series) && t.contains_frame(fx, fy) && frame.markers.iter().all(|m| px(m.map, x.map) > MATCH_PX)
                })
                .map(|x| x.label.clone())
                .collect()
        };

        // Whose each sighting is; a cut letter is the player's while no squad marker was seen, or
        // when an own target with that number is right there.
        let owners: Vec<Owner> = frame.markers.iter().map(|m| owner(m, series)).collect();
        if t.view != MapView::Mini && owners.contains(&Owner::Squad) {
            self.squad_seen = true;
        }
        let owners: Vec<Owner> = owners
            .into_iter()
            .zip(frame.markers)
            .map(|(o, m)| match o {
                Owner::Cut(n) => {
                    // A cut letter's leftover can read as a digit, so only an own target with that
                    // number right there, or (no squad) exactly the next number where a letter can
                    // be cut, is trusted: pieces of a squad's green icons read as such labels
                    // anywhere on the map.
                    let label = format!("{series}{n}");
                    let nearby = self.targets.iter().any(|x| x.label == label && px(x.map, m.map) <= REUSE_PX);
                    let next = !self.squad_seen && n == self.largest_number() + 1 && self.label_hidden(t, m.frame);
                    if nearby || next { Owner::Own(label) } else { Owner::Squad }
                }
                o => o,
            })
            .collect();

        // Known labels seen far from their targets.
        let mut away: Vec<(String, (f64, f64), (f64, f64))> = Vec::new();
        for (o, m) in owners.iter().zip(frame.markers) {
            if let Owner::Own(label) = o
                && let Some(x) = self.targets.iter().find(|x| &x.label == label)
                && px(x.map, m.map) > REUSE_PX
            {
                away.push((label.clone(), m.map, ((m.map.0 - x.map.0) * scale, (m.map.1 - x.map.1) * scale)));
            }
        }
        let shifted_alike = away.len() >= 2
            && away.iter().all(|a| ((a.2.0 - away[0].2.0).powi(2) + (a.2.1 - away[0].2.1).powi(2)).sqrt() <= COMMON_SHIFT_PX);
        if shifted_alike {
            return events;
        }
        // Dragging: a single label away from its target is that marker being moved.
        if frame.dragging
            && let [(label, pos, _)] = away.as_slice()
            && let pin = self.lattice_point(*pos, scale)
            && let Some(target) = self.targets.iter_mut().find(|x| &x.label == label)
        {
            target.place(*pos, scale, pin);
            self.disagreeing.retain(|d| &d.0 != label);
            events.push(TargetEvent::Moved(label.clone()));
            away.clear();
        }
        self.disagreeing.retain(|d| away.iter().any(|a| a.0 == d.0));
        for (label, pos, _) in &away {
            match self.disagreeing.iter_mut().find(|d| &d.0 == label) {
                Some(d) if px(d.2, *pos) <= REUSE_PX => {
                    if frame.t_ms.saturating_sub(d.1) >= RESTART_MS {
                        // Deleted and placed again: it is new, with what that implies.
                        let (label, since) = (label.clone(), d.1);
                        self.disagreeing.retain(|d| d.0 != label);
                        self.add(Target::new(label, *pos, scale, false, since), Some(since), &mut events);
                    }
                }
                Some(d) => {
                    d.1 = frame.t_ms;
                    d.2 = *pos;
                }
                None => self.disagreeing.push((label.clone(), frame.t_ms, *pos)),
            }
        }
        let held_back: Vec<String> = self.disagreeing.iter().map(|d| d.0.clone()).collect();

        let mut own_seen = false;
        let mut pending_seen = Vec::new();
        let mut unnamed_seen = Vec::new();
        // Labelled sightings first, smallest number first: a confirmation adds the waiting smaller
        // numbers before it, and targets that unlabelled sightings then match.
        let mut order: Vec<usize> = (0..frame.markers.len()).collect();
        order.sort_by_key(|&i| match &owners[i] {
            Owner::Own(label) => (0, number_of(label).unwrap_or(0)),
            Owner::Unlabelled => (2, 0),
            _ => (1, 0),
        });
        for (o, sighting) in order.into_iter().map(|i| (&owners[i], &frame.markers[i])) {
            let index = match o {
                Owner::Own(label) if held_back.contains(label) => continue,
                Owner::Own(label) => self.targets.iter().position(|x| &x.label == label).or_else(|| {
                    // A labelled sighting on an inferred target: the target takes the real label.
                    let i = self.targets.iter().position(|x| x.inferred && px(x.map, sighting.map) <= MATCH_PX)?;
                    self.targets[i].label = label.clone();
                    Some(i)
                }),
                Owner::Unlabelled => self
                    .targets
                    .iter()
                    .enumerate()
                    .filter(|(_, x)| px(x.map, sighting.map) <= MATCH_PX)
                    .min_by(|a, b| px(a.1.map, sighting.map).total_cmp(&px(b.1.map, sighting.map)))
                    .map(|(i, _)| i),
                Owner::Squad | Owner::Cut(_) => continue,
            };
            let pin = if sighting.complete && !sighting.from_label { self.lattice_point(sighting.map, scale) } else { None };
            if let Some(i) = index {
                own_seen = true;
                let target = &mut self.targets[i];
                if matches!(o, Owner::Own(_)) {
                    target.inferred = false;
                }
                if let Some(at) = pin.filter(|_| !target.pinned) {
                    target.place(at, scale.max(target.scale), pin);
                } else if target.pinned {
                    // It stays on its point until it shows on another one and holds (placed again
                    // close by); readings too coarse to tell say nothing.
                    target.scale = if pin.is_some() { scale.max(target.scale) } else { target.scale };
                    target.moved = match (pin, target.moved) {
                        (Some(at), _) if px(at, target.map) < 0.5 * LATTICE_MIN_PX => None,
                        (Some(at), Some((m, k))) if px(at, m) < 0.5 * LATTICE_MIN_PX => Some((m, k + 1)),
                        (Some(at), _) => Some((at, 1)),
                        (None, moved) => moved,
                    };
                    if let Some((at, _)) = target.moved.filter(|m| m.1 >= CONFIRM_FRAMES) {
                        target.place(at, scale, Some(at));
                    }
                } else if sighting.complete {
                    if scale > target.scale * (1.0 + SAME_SCALE) {
                        target.map = sighting.map;
                        target.scale = scale;
                        target.sightings = 1;
                    } else if scale >= target.scale * (1.0 - SAME_SCALE) {
                        if px(target.map, sighting.map) <= MOVED_PX {
                            let n = f64::from(target.sightings);
                            target.map = ((target.map.0 * n + sighting.map.0) / (n + 1.0), (target.map.1 * n + sighting.map.1) / (n + 1.0));
                            target.sightings += 1;
                            target.moved = None;
                        } else {
                            let seen = match target.moved {
                                Some((at, k)) if px(at, sighting.map) <= MOVED_PX => k + 1,
                                _ => 1,
                            };
                            if seen >= CONFIRM_FRAMES {
                                target.map = sighting.map;
                                target.sightings = 1;
                                target.moved = None;
                            } else {
                                target.moved = Some((sighting.map, seen));
                            }
                        }
                    }
                }
                continue;
            }
            if t.view == MapView::Mini {
                continue;
            }
            match o {
                Owner::Own(label) => {
                    own_seen = true;
                    // A new label: count it once it holds.
                    let resolution = if sighting.complete { scale } else { 0.0 };
                    let (seen, first_seen) = match self.pending.iter_mut().find(|p| &p.label == label && px(p.map, sighting.map) <= REUSE_PX) {
                        Some(p) => {
                            p.seen += 1;
                            (p.seen, p.first_seen)
                        }
                        None => {
                            self.pending.push(Pending { label: label.clone(), map: sighting.map, scale: resolution, seen: 1, first_seen: frame.t_ms });
                            (1, frame.t_ms)
                        }
                    };
                    pending_seen.push(label.clone());
                    if seen >= CONFIRM_FRAMES {
                        // Smaller numbers seen earlier were placed earlier.
                        let n = number_of(label).unwrap_or(0);
                        let mut earlier: Vec<Pending> = Vec::new();
                        let mut i = 0;
                        while i < self.pending.len() {
                            if &self.pending[i].label == label || number_of(&self.pending[i].label).is_some_and(|m| m < n) {
                                let p = self.pending.remove(i);
                                if &p.label != label {
                                    earlier.push(p);
                                }
                            } else {
                                i += 1;
                            }
                        }
                        earlier.sort_by_key(|p| number_of(&p.label));
                        for p in earlier {
                            if self.target(&p.label).is_none() {
                                self.add(Target::new(p.label, p.map, p.scale, false, p.first_seen), None, &mut events);
                            }
                        }
                        let mut target = Target::new(label.clone(), sighting.map, resolution, false, first_seen);
                        target.place(sighting.map, resolution, pin);
                        self.add(target, None, &mut events);
                    }
                }
                Owner::Unlabelled
                    if sighting.complete
                        && vacated.len() == 1
                        && self.last_drag.is_some_and(|d| frame.t_ms.saturating_sub(d) <= DRAG_HIDDEN_MS)
                        && self.label_hidden(t, sighting.frame) =>
                {
                    // Dragged where its label is hidden (to the map's edge): the target moves.
                    if let Some(target) = self.targets.iter_mut().find(|x| x.label == vacated[0]) {
                        target.place(sighting.map, scale, pin);
                        own_seen = true;
                        events.push(TargetEvent::Moved(target.label.clone()));
                    }
                }
                Owner::Unlabelled
                    if !self.squad_seen
                        && sighting.complete
                        && self.label_hidden(t, sighting.frame)
                        && (self.unnamed.iter().any(|u| px(u.0, sighting.map) <= MATCH_PX) || self.just_appeared(sighting.map)) =>
                {
                    // Diamond seen, label under an objective icon: the next number once it holds.
                    let (seen, first_seen) = match self.unnamed.iter_mut().find(|u| px(u.0, sighting.map) <= MATCH_PX) {
                        Some(u) => {
                            u.1 += 1;
                            (u.1, u.2)
                        }
                        None => {
                            self.unnamed.push((sighting.map, 1, frame.t_ms));
                            (1, frame.t_ms)
                        }
                    };
                    unnamed_seen.push(sighting.map);
                    if seen >= CONFIRM_FRAMES {
                        self.unnamed.retain(|u| px(u.0, sighting.map) > MATCH_PX);
                        let label = format!("{series}{}", self.largest_number() + 1);
                        self.add(Target::new(label, sighting.map, scale, true, first_seen), None, &mut events);
                    }
                }
                _ => {}
            }
        }
        // Candidates whose spot is in view (V1/V2) but shows no marker start over (a diamond whose
        // label is hidden still counts as there); V3 shows no labels.
        if t.view != MapView::Mini {
            let in_view = |m: (f64, f64)| {
                let (fx, fy) = t.to_frame(m.0, m.1);
                t.contains_frame(fx, fy)
            };
            let diamond_at = |m: (f64, f64)| frame.markers.iter().zip(&owners).any(|(s, o)| *o == Owner::Unlabelled && px(s.map, m) <= MATCH_PX);
            self.pending.retain(|p| pending_seen.contains(&p.label) || diamond_at(p.map) || !in_view(p.map));
            self.unnamed.retain(|u| unnamed_seen.iter().any(|&m| px(u.0, m) <= MATCH_PX) || !in_view(u.0));
            self.previous = Some((*t, frame.markers.iter().map(|m| m.map).collect()));
        }
        self.take_clicks(frame, &owners);
        // `matched` follows `targets` after additions and removals inside `add`.
        let matched: Vec<bool> = self
            .targets
            .iter()
            .map(|x| frame.markers.iter().zip(&owners).any(|(m, o)| match o {
                Owner::Own(l) => l == &x.label && px(x.map, m.map) <= REUSE_PX,
                Owner::Unlabelled => px(x.map, m.map) <= MATCH_PX,
                _ => false,
            }))
            .collect();
        for (target, &seen) in self.targets.iter_mut().zip(&matched) {
            if seen {
                target.minimap_absent = 0;
            }
        }
        if t.view == MapView::Mini {
            self.track_minimap(frame, &matched, &mut events);
        } else {
            self.track_removals(frame, &matched, own_seen, &mut events);
        }
        events
    }

    /// Records a V1 right click immediately at click time against `t` so rapid clicks, quick
    /// zooms/pans, or closing V1 before the next frame read do not lose the intended deletion.
    /// Returns the matched own target label, if any.
    pub fn note_right_click(&mut self, at_ms: u64, click: (f64, f64), t: &MapTransform) -> Option<String> {
        if t.view != MapView::Full {
            return None;
        }
        self.clicks_seen.0 = Some(at_ms);
        let series = self.series();
        let own = self.own.is_none_or(|o| o == series);
        if !own || !t.contains_frame(click.0, click.1) {
            return None;
        }
        let extra = self.labelled.iter().filter_map(|(label, map)| {
            let taken = label.starts_with(series) && self.target(label).is_some();
            (!taken).then(|| (t.to_frame(map.0, map.1), label.len()))
        });
        let label = self.hit_at(t, click, extra)?;
        self.record_deleting(label.clone(), at_ms);
        Some(label)
    }

    /// Records a V1 left click immediately at click time so clicking "Clear all" and closing V1
    /// right away still reaches the minimap. Returns whether the click landed on "Clear all".
    pub fn note_left_click(&mut self, at_ms: u64, down: (f64, f64), up: (f64, f64), client_origin: (i32, i32)) -> bool {
        self.clicks_seen.1 = Some(at_ms);
        let series = self.series();
        let own = self.own.is_none_or(|o| o == series);
        let ClearAll((bx, by, bw, bh)) = self.clear_all;
        let (bx, by) = (bx + f64::from(client_origin.0), by + f64::from(client_origin.1));
        let on = |(x, y): (f64, f64)| x >= bx && y >= by && x < bx + bw && y < by + bh;
        if own && on(down) && on(up) && !self.targets.is_empty() {
            self.clear_pressed = Some(at_ms);
            self.clear_clicked = Some(at_ms);
            self.clearing = Some(at_ms);
            return true;
        }
        false
    }

    /// Whether an explicit marker deletion or "Clear all" click is awaiting confirmation on screen.
    pub fn has_pending_removal(&self, now_ms: u64) -> bool {
        if self.targets.is_empty() {
            return false;
        }
        self.hovered.iter().any(|(_, at, explicit)| *explicit && now_ms.saturating_sub(*at) <= ACTION_WINDOW_MS)
            || self.clear_clicked.is_some_and(|at| now_ms.saturating_sub(at) <= ACTION_WINDOW_MS)
    }

    fn record_deleting(&mut self, label: String, at_ms: u64) {
        if let Some(entry) = self.deleting.iter_mut().find(|(l, _)| l == &label) {
            entry.1 = at_ms;
        } else {
            self.deleting.push((label.clone(), at_ms));
        }
        self.record_hover(label, at_ms, true);
    }

    fn record_hover(&mut self, label: String, at_ms: u64, explicit: bool) {
        if let Some(entry) = self.hovered.iter_mut().find(|(l, _, _)| l == &label) {
            entry.1 = entry.1.max(at_ms);
            entry.2 |= explicit;
        } else {
            self.hovered.push((label, at_ms, explicit));
        }
    }

    /// The clicks a V1 frame brings (input): a right click on one of the player's markers deletes
    /// it, a left click on "Clear all" (pressed and released on it) empties the map. Each is
    /// applied once a frame shows it (`track_removals`), or the minimap does.
    fn take_clicks(&mut self, frame: &MapFrame, owners: &[Owner]) {
        let t = &frame.transform;
        if t.view != MapView::Full {
            return;
        }
        let series = self.series();
        // Following another member: their markers are not the player's to delete or clear.
        let own = self.own.is_none_or(|o| o == series);
        let fresh = |at: u64, seen: Option<u64>| seen != Some(at) && frame.t_ms.saturating_sub(at) <= CLICK_SHOWS_MS;
        if let Some((at, click)) = frame.right_clicked
            && fresh(at, self.clicks_seen.0)
        {
            self.clicks_seen.0 = Some(at);
            // Holding the left button the player may be dragging a marker, and then the game
            // deletes nothing.
            if own
                && !frame.dragging
                && t.contains_frame(click.0, click.1)
                && let Some(label) = self.hit(frame, owners, click)
            {
                self.record_deleting(label, at);
            }
        }
        if let Some((at, down, up)) = frame.left_clicked
            && fresh(at, self.clicks_seen.1)
        {
            self.clicks_seen.1 = Some(at);
            let ClearAll((bx, by, bw, bh)) = self.clear_all;
            let (bx, by) = (bx + f64::from(frame.client_origin.0), by + f64::from(frame.client_origin.1));
            let on = |(x, y): (f64, f64)| x >= bx && y >= by && x < bx + bw && y < by + bh;
            if own && on(down) && on(up) && !self.targets.is_empty() {
                self.clear_pressed = Some(at);
                self.clear_clicked = Some(at);
                self.clearing = Some(at);
            }
        }
    }

    /// Distance from `click` to `point` when `click` lies inside a marker's hit area (within
    /// `HIT_RADIUS` of the diamond or inside its label box).
    fn marker_hit_distance(&self, t: &MapTransform, point: (f64, f64), chars: usize, click: (f64, f64)) -> Option<f64> {
        let unit = self.marker_unit.0;
        let (dx, dy) = (click.0 - point.0, click.1 - point.1);
        let width = (HIT_CHAR * chars as f64).max(HIT_LABEL_MIN);
        let (lx, ly) = (dx / unit, dy / unit);
        let on_label = (HIT_LABEL.0..=width + HIT_LABEL.1).contains(&lx) && (HIT_LABEL.2..=HIT_LABEL.3).contains(&ly);
        let d = dx.hypot(dy);
        (t.contains_frame(point.0, point.1) && (d <= HIT_RADIUS * unit || on_label)).then_some(d)
    }

    /// The target a click at `click` (frame px) deletes by the game's rule: the player's marker
    /// nearest to it among those whose hit area it is in, when no other marker it is on (another
    /// member's, an own one not yet taken, a diamond no target accounts for) is about as near.
    fn hit(&self, frame: &MapFrame, owners: &[Owner], click: (f64, f64)) -> Option<String> {
        let t = &frame.transform;
        let at = |x: &Target| t.to_frame(x.map.0, x.map.1);
        let others = frame.markers.iter().zip(owners).filter_map(|(m, o)| {
            let taken = match o {
                Owner::Own(l) => self.target(l).is_some(),
                Owner::Unlabelled => self.targets.iter().any(|x| (at(x).0 - m.frame.0).hypot(at(x).1 - m.frame.1) <= MATCH_PX),
                _ => false,
            };
            (!taken).then(|| (m.frame, m.label.as_ref().map_or(2, String::len)))
        });
        self.hit_at(t, click, others)
    }

    fn hit_at(&self, t: &MapTransform, click: (f64, f64), others: impl Iterator<Item = ((f64, f64), usize)>) -> Option<String> {
        let at = |x: &Target| t.to_frame(x.map.0, x.map.1);
        let mut own: Vec<(f64, &str)> = self
            .targets
            .iter()
            .filter_map(|x| self.marker_hit_distance(t, at(x), x.label.len(), click).map(|d| (d, x.label.as_str())))
            .collect();
        own.sort_by(|a, b| a.0.total_cmp(&b.0));
        let &(nearest, label) = own.first()?;
        let rival = own
            .iter()
            .skip(1)
            .map(|o| o.0)
            .chain(others.filter_map(|(pt, chars)| self.marker_hit_distance(t, pt, chars, click)))
            .fold(f64::INFINITY, f64::min);
        (rival > nearest + HIT_CLEAR_PX).then(|| label.to_owned())
    }

    /// Deletions and emptying confirmed on the minimap (the map closed right after them).
    fn track_minimap(&mut self, frame: &MapFrame, matched: &[bool], events: &mut Vec<TargetEvent>) {
        let Some(spot_clear) = frame.spot_clear else { return };
        let spot_no_green = frame.spot_no_green.unwrap_or(spot_clear);
        let t = &frame.transform;
        let recent = |at: u64| frame.t_ms.saturating_sub(at) <= ACTION_WINDOW_MS;
        self.hovered.retain(|(_, at, _)| recent(*at));
        let clear_clicked = self.clear_clicked.is_some_and(recent);
        let expected = self.expected(t);
        let obj_scale = self.objective_scales.of(t.view);
        let explicit_del: Vec<bool> = self
            .targets
            .iter()
            .map(|x| clear_clicked || self.hovered.iter().any(|(l, at, explicit)| *explicit && l == &x.label && recent(*at)))
            .collect();
        let is_hovered: Vec<bool> = self
            .targets
            .iter()
            .map(|x| self.hovered.iter().any(|(l, at, _)| l == &x.label && recent(*at)))
            .collect();
        let judged: Vec<bool> = self
            .targets
            .iter()
            .enumerate()
            .map(|(i, x)| {
                let (fx, fy) = t.to_frame(x.map.0, x.map.1);
                expected[i]
                    && !self.objectives.iter().any(|&(u, v)| {
                        let (ox, oy) = t.to_frame(u, v);
                        if explicit_del[i] {
                            (ox - fx).abs() + (oy - fy).abs() <= MINIMAP_OBJECTIVE_COVER_PX * obj_scale
                        } else {
                            (ox - fx).hypot(oy - fy) <= MINIMAP_OBJECTIVE_PX * obj_scale
                        }
                    })
            })
            .collect();
        let absent: Vec<bool> = self
            .targets
            .iter()
            .enumerate()
            .map(|(i, x)| judged[i] && !matched[i] && if explicit_del[i] { spot_no_green(x.map) } else { spot_clear(x.map) })
            .collect();
        for (target, &a) in self.targets.iter_mut().zip(&absent) {
            if a {
                target.minimap_absent += 1;
            }
        }
        // Clear all: no target seen anywhere, and a judged spot shows one gone. Without the click a
        // covered target may still be there, so each absent target goes on its own below.
        let emptied = !matched.iter().any(|&m| m) && absent.iter().any(|&a| a);
        self.minimap_empty = if (self.clear_pressed.is_some_and(recent) || clear_clicked) && emptied { self.minimap_empty + 1 } else { 0 };
        if self.minimap_empty >= MINIMAP_CONFIRM {
            self.clear(events);
            return;
        }
        let mut gone: Vec<String> = self
            .targets
            .iter()
            .enumerate()
            .filter(|&(i, x)| x.minimap_absent >= if is_hovered[i] || explicit_del[i] { MINIMAP_CONFIRM } else { MINIMAP_UNSEEN })
            .map(|(_, x)| x.label.clone())
            .collect();
        gone.sort_by_key(|l| number_of(l));
        for label in gone {
            self.targets.retain(|x| x.label != label);
            self.hovered.retain(|(l, _, _)| l != &label);
            self.deleting.retain(|(l, _)| l != &label);
            events.push(TargetEvent::Removed(label));
        }
    }

    /// Targets that should show in the view: inside the container, clear of its edge.
    fn expected(&self, t: &MapTransform) -> Vec<bool> {
        self.targets
            .iter()
            .map(|x| {
                let (fx, fy) = t.to_frame(x.map.0, x.map.1);
                fx >= t.left + EDGE_PX && fy >= t.top + EDGE_PX && fx < t.left + t.size - EDGE_PX && fy < t.top + t.size - EDGE_PX
            })
            .collect()
    }

    fn clear(&mut self, events: &mut Vec<TargetEvent>) {
        self.targets.clear();
        self.hovered.clear();
        self.clear_pressed = None;
        self.clear_clicked = None;
        self.deleting.clear();
        self.clearing = None;
        self.disagreeing.clear();
        self.empty_since = None;
        self.minimap_empty = 0;
        self.pending.clear();
        self.unnamed.clear();
        events.push(TargetEvent::Cleared);
    }

    fn track_removals(&mut self, frame: &MapFrame, matched: &[bool], own_seen: bool, events: &mut Vec<TargetEvent>) {
        let t = &frame.transform;
        if frame.dragging {
            // A dragged marker is under the cursor or between spots: nothing goes missing.
            for target in &mut self.targets {
                target.missing_frames = 0;
                target.missing_since = None;
            }
            self.hovered.clear();
            return;
        }
        let expected = self.expected(t);
        for (i, target) in self.targets.iter_mut().enumerate() {
            let missing = expected[i] && !matched[i];
            if t.view == MapView::Full {
                target.missing_frames = if missing { target.missing_frames + 1 } else { 0 };
            }
            target.missing_since = if missing { target.missing_since.or(Some(frame.t_ms)) } else { None };
        }
        // What a click did, once a V1 frame shows it: a frame captured just after the click can
        // still show the marker. One that never shows within `CLICK_SHOWS_MS` was not the click's.
        if !self.deleting.is_empty() {
            let mut removed: Vec<String> = Vec::new();
            let mut expired: Vec<String> = Vec::new();
            self.deleting.retain(|(label, at)| {
                match self.targets.iter().position(|x| x.label == *label) {
                    Some(i) if t.view == MapView::Full && !matched[i] && {
                        let (fx, fy) = t.to_frame(self.targets[i].map.0, self.targets[i].map.1);
                        t.contains_frame(fx, fy)
                    } => {
                        removed.push(label.clone());
                        false
                    }
                    Some(_) if frame.t_ms.saturating_sub(*at) <= CLICK_SHOWS_MS => true,
                    Some(_) => {
                        expired.push(label.clone());
                        false
                    }
                    None => false,
                }
            });
            for label in expired {
                // V1 kept showing the marker past the click window: do not carry an explicit
                // deletion flag for it onto the minimap later.
                for entry in self.hovered.iter_mut().filter(|(l, _, _)| l == &label) {
                    entry.2 = false;
                }
            }
            if !removed.is_empty() {
                removed.sort_by_key(|l| number_of(l));
                for label in removed {
                    self.targets.retain(|x| x.label != label);
                    self.hovered.retain(|(l, _, _)| l != &label);
                    events.push(TargetEvent::Removed(label));
                }
                return;
            }
        }
        if let Some(at) = self.clearing {
            if t.view == MapView::Full && !own_seen && !self.targets.is_empty() {
                self.clear(events);
                return;
            }
            if frame.t_ms.saturating_sub(at) > CLICK_SHOWS_MS {
                self.clearing = None;
                self.clear_clicked = None;
            }
        }
        // Operation side (V1).
        let recent = |at: u64| frame.t_ms.saturating_sub(at) <= ACTION_WINDOW_MS;
        self.hovered.retain(|(_, at, _)| recent(*at));
        if t.view == MapView::Full
            && let Some(cursor) = frame.cursor
        {
            if frame.remove_hint
                && let Some(hover) = frame
                    .markers
                    .iter()
                    .filter_map(|m| {
                        let chars = m.label.as_ref().map_or(2, String::len);
                        let d = self.marker_hit_distance(t, m.frame, chars, cursor).or_else(|| {
                            let d = (m.frame.0 - cursor.0).hypot(m.frame.1 - cursor.1);
                            (d <= HOVER_PX).then_some(d)
                        })?;
                        Some((d, m))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, m)| m)
            {
                let series = self.series();
                let label = hover.label.clone().filter(|l| l.starts_with(series)).or_else(|| {
                    self.targets
                        .iter()
                        .find(|x| {
                            let (fx, fy) = t.to_frame(x.map.0, x.map.1);
                            (fx - hover.frame.0).hypot(fy - hover.frame.1) <= MATCH_PX
                        })
                        .map(|x| x.label.clone())
                });
                if let Some(label) = label {
                    self.record_hover(label, frame.t_ms, false);
                }
            }
            let ClearAll((bx, by, bw, bh)) = self.clear_all;
            let (bx, by) = (bx + f64::from(frame.client_origin.0), by + f64::from(frame.client_origin.1));
            if cursor.0 >= bx && cursor.1 >= by && cursor.0 < bx + bw && cursor.1 < by + bh && !self.targets.is_empty() {
                self.clear_pressed = Some(frame.t_ms);
            }
        }
        // Emptied map: no own marker shown where targets should be. Only clear off-screen targets
        // too when "Clear all" was hovered/clicked or every target is in view.
        let should_show = self.targets.iter().zip(&expected).any(|(x, &e)| e && (t.view != MapView::Full || x.missing_frames >= MISSING_FRAMES));
        let all_expected = !expected.is_empty() && expected.iter().all(|&e| e);
        if !own_seen && should_show {
            if self.clear_pressed.is_some_and(recent) {
                self.clear(events);
                return;
            }
            if all_expected {
                let since = *self.empty_since.get_or_insert(frame.t_ms);
                if frame.t_ms.saturating_sub(since) >= EMPTIED_MS {
                    self.clear(events);
                    return;
                }
            } else {
                self.empty_since = None;
            }
        } else {
            self.empty_since = None;
        }
        // Single deletion seen: a hovered target is gone while every other expected target is
        // still there (or also recently hovered).
        if frame.right_click != Some(false) {
            let hovered_labels: Vec<String> = self.hovered.iter().filter(|(_, at, _)| recent(*at)).map(|(l, _, _)| l.clone()).collect();
            let mut removed_hovered: Vec<String> = Vec::new();
            for label in &hovered_labels {
                if let Some(i) = self.targets.iter().position(|x| &x.label == label)
                    && self.targets[i].missing_frames >= MISSING_FRAMES
                    && self.targets.iter().enumerate().all(|(j, x)| j == i || !expected[j] || x.missing_frames == 0 || hovered_labels.contains(&x.label))
                {
                    removed_hovered.push(label.clone());
                }
            }
            if !removed_hovered.is_empty() {
                removed_hovered.sort_by_key(|l| number_of(l));
                for label in removed_hovered {
                    self.targets.retain(|x| x.label != label);
                    self.hovered.retain(|(l, _, _)| l != &label);
                    self.deleting.retain(|(l, _)| l != &label);
                    events.push(TargetEvent::Removed(label));
                }
                return;
            }
        }
        // Deletion not seen: missing for MISSING_MS while other own markers show, or while zoomed
        // in with other targets off-screen.
        if own_seen || (!all_expected && should_show) {
            let mut gone: Vec<String> = self
                .targets
                .iter()
                .filter(|x| x.missing_since.is_some_and(|s| frame.t_ms.saturating_sub(s) >= MISSING_MS))
                .map(|x| x.label.clone())
                .collect();
            gone.sort_by_key(|l| number_of(l));
            for label in gone {
                self.targets.retain(|x| x.label != label);
                self.hovered.retain(|(l, _, _)| l != &label);
                self.deleting.retain(|(l, _)| l != &label);
                events.push(TargetEvent::Removed(label));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sighting(t: &MapTransform, frame: (f64, f64), label: Option<&str>) -> MarkerSighting {
        MarkerSighting { frame, map: t.to_map(frame.0, frame.1), label: label.map(str::to_owned), complete: true, from_label: false }
    }

    fn observe(book: &mut TargetBook, t: MapTransform, t_ms: u64, markers: &[MarkerSighting]) -> Vec<TargetEvent> {
        book.observe(&MapFrame { t_ms, transform: t, markers, remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None })
    }

    fn view() -> MapTransform {
        MapTransform::fixed(MapView::Full, (0, 34))
    }

    /// Markers at distinct points of the V1 container.
    fn spot(i: usize) -> (f64, f64) {
        (900.0 + 100.0 * i as f64, 400.0 + 60.0 * (i % 3) as f64)
    }

    fn labels(book: &TargetBook) -> Vec<String> {
        let mut l: Vec<String> = book.targets().iter().map(|x| x.label.clone()).collect();
        l.sort_by_key(|l| number_of(l));
        l
    }

    /// Feeds the same markers for two frames (new labels confirm on the second).
    fn show(book: &mut TargetBook, t_ms: &mut u64, markers: &[MarkerSighting]) -> Vec<TargetEvent> {
        let mut events = observe(book, view(), *t_ms, markers);
        *t_ms += 100;
        events.extend(observe(book, view(), *t_ms, markers));
        *t_ms += 100;
        events
    }

    #[test]
    fn a_seventh_marker_pushes_out_the_smallest_number() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let mut shown: Vec<MarkerSighting> = (1..=6).map(|n| sighting(&t, spot(n), Some(&format!("A{n}")))).collect();
        show(&mut book, &mut now, &shown);
        assert_eq!(labels(&book), ["A1", "A2", "A3", "A4", "A5", "A6"]);
        shown.remove(0);
        shown.push(sighting(&t, spot(7), Some("A7")));
        let events = show(&mut book, &mut now, &shown);
        assert!(events.contains(&TargetEvent::Removed("A1".into())) && events.contains(&TargetEvent::Added("A7".into())));
        assert_eq!(labels(&book), ["A2", "A3", "A4", "A5", "A6", "A7"]);
    }

    /// A1–A6, A3, A5 and A6 deleted unseen, new marker A5 elsewhere: once A5 holds there, the old
    /// A5 and A6 are implied gone; A3 goes when it stays missing.
    #[test]
    fn a_new_number_implies_the_higher_ones_are_gone() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let all: Vec<MarkerSighting> = (1..=6).map(|n| sighting(&t, spot(n), Some(&format!("A{n}")))).collect();
        show(&mut book, &mut now, &all);
        let after = vec![all[0].clone(), all[1].clone(), all[3].clone(), sighting(&t, spot(8), Some("A5"))];
        // A5 elsewhere holds for a second before it counts as placed again.
        let mut events = Vec::new();
        for _ in 0..10 {
            events.extend(show(&mut book, &mut now, &after));
        }
        assert!(events.contains(&TargetEvent::Removed("A6".into())));
        assert!(events.contains(&TargetEvent::Added("A5".into())));
        assert!(events.contains(&TargetEvent::Removed("A3".into())));
        assert_eq!(labels(&book), ["A1", "A2", "A4", "A5"]);
        assert!(book.target("A5").is_some_and(|x| (x.map.0 - t.to_map(spot(8).0, spot(8).1).0).abs() < 1e-9));
    }

    /// A1–A4, A4 deleted and placed again elsewhere, then A5 placed right after: the new A4
    /// replaces the old one and A5, placed after it, stays.
    #[test]
    fn a_marker_placed_after_a_re_placed_number_stays() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let first: Vec<MarkerSighting> = (1..=4).map(|n| sighting(&t, spot(n), Some(&format!("A{n}")))).collect();
        show(&mut book, &mut now, &first);
        let after = vec![first[0].clone(), first[1].clone(), first[2].clone(), sighting(&t, spot(8), Some("A4")), sighting(&t, spot(0), Some("A5"))];
        let mut events = Vec::new();
        for _ in 0..10 {
            events.extend(show(&mut book, &mut now, &after));
        }
        assert_eq!(events, [TargetEvent::Added("A5".into()), TargetEvent::Removed("A4".into()), TargetEvent::Added("A4".into())]);
        assert_eq!(labels(&book), ["A1", "A2", "A3", "A4", "A5"]);
    }

    #[test]
    fn squad_markers_are_ignored() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let shown = vec![sighting(&t, spot(1), Some("A1")), sighting(&t, spot(2), Some("B7")), sighting(&t, spot(3), Some("B8"))];
        show(&mut book, &mut now, &shown);
        assert_eq!(labels(&book), ["A1"]);
        // With a squad on the map, a cut letter far from own targets is not taken as the player's.
        let cut = vec![shown[0].clone(), shown[1].clone(), sighting(&t, spot(4), Some("?9"))];
        show(&mut book, &mut now, &cut);
        assert_eq!(labels(&book), ["A1"]);
    }

    /// The player joined third (as in a recorded squad game): A's and B's markers are on the map,
    /// taken for the player's while the letter is unknown; the player places a marker and C1
    /// appears at the clicked spot: C is the player's letter, A's markers are dropped, C1 counts.
    #[test]
    fn the_players_letter_is_learned_from_a_placement() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let others = vec![sighting(&t, spot(1), Some("A11")), sighting(&t, spot(2), Some("A12")), sighting(&t, spot(3), Some("B21"))];
        show(&mut book, &mut now, &others);
        assert_eq!(labels(&book), ["A11", "A12"]);
        // The click, then the marker a few frames later.
        let click = (now, spot(5));
        let frame = |book: &mut TargetBook, t_ms: u64, markers: &[MarkerSighting]| {
            book.observe(&MapFrame { t_ms, transform: t, markers, remove_hint: false, dragging: false, right_click: Some(true), cursor: Some(spot(5)), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: Some(click), right_clicked: None, left_clicked: None })
        };
        let mut events = frame(&mut book, now, &others);
        let mut with_c1 = others.clone();
        with_c1.push(sighting(&t, (spot(5).0 + 1.0, spot(5).1 - 1.0), Some("C1")));
        for k in 1..=3 {
            events.extend(frame(&mut book, now + 100 * k, &with_c1));
        }
        assert_eq!(events, [TargetEvent::Removed("A11".into()), TargetEvent::Removed("A12".into()), TargetEvent::Series('C'), TargetEvent::Added("C1".into())]);
        assert_eq!(book.series(), 'C');
        assert_eq!(labels(&book), ["C1"]);
        // The letter outlasts the round.
        book.reset();
        assert_eq!(book.series(), 'C');
    }

    /// Following a teammate's letter: the targets become that member's markers (the player's go),
    /// every letter is counted with its markers; placing a marker of their own brings the player's
    /// letter back, and so does a new round.
    #[test]
    fn another_members_markers_can_be_followed() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let squad = vec![
            sighting(&t, spot(1), Some("C1")),
            sighting(&t, spot(2), Some("C2")),
            sighting(&t, spot(3), Some("B21")),
            sighting(&t, spot(4), Some("B22")),
            sighting(&t, spot(5), Some("B23")),
        ];
        // The player is C (learned from a placement).
        let click = (now, spot(1));
        for k in 0..3 {
            let markers = if k == 0 { &squad[2..] } else { &squad[..] };
            book.observe(&MapFrame { t_ms: now + 100 * k, transform: t, markers, remove_hint: false, dragging: false, right_click: Some(true), cursor: Some(spot(1)), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: Some(click), right_clicked: None, left_clicked: None });
        }
        now += 300;
        show(&mut book, &mut now, &squad);
        assert_eq!((book.own(), book.series()), (Some('C'), 'C'));
        assert_eq!(labels(&book), ["C1", "C2"]);
        assert_eq!(book.letters_seen(), [('B', 3), ('C', 2)]);
        assert_eq!(book.labelled().len(), 5);

        assert_eq!(book.follow('B'), [TargetEvent::Removed("C1".into()), TargetEvent::Removed("C2".into()), TargetEvent::Follow('B')]);
        assert!(book.follow('B').is_empty(), "followed already");
        let events = show(&mut book, &mut now, &squad);
        assert_eq!(labels(&book), ["B21", "B22", "B23"]);
        assert_eq!(events.iter().filter(|e| matches!(e, TargetEvent::Added(_))).count(), 3);
        assert_eq!((book.own(), book.series()), (Some('C'), 'B'));

        // A new round: the player's letter again.
        book.reset();
        assert_eq!((book.own(), book.series()), (Some('C'), 'C'));

        // Following B again, then the player places C3: back to C.
        show(&mut book, &mut now, &squad);
        book.follow('B');
        show(&mut book, &mut now, &squad);
        let click = (now, spot(6));
        let mut with_c3 = squad.clone();
        with_c3.push(sighting(&t, (spot(6).0 + 1.0, spot(6).1 - 1.0), Some("C3")));
        let mut events = Vec::new();
        for k in 0..4 {
            let markers = if k == 0 { &squad[..] } else { &with_c3[..] };
            events.extend(book.observe(&MapFrame { t_ms: now + 100 * k, transform: t, markers, remove_hint: false, dragging: false, right_click: Some(true), cursor: Some(spot(6)), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: Some(click), right_clicked: None, left_clicked: None }));
        }
        assert!(events.contains(&TargetEvent::Series('C')), "{events:?}");
        assert_eq!(book.series(), 'C');
        assert_eq!(labels(&book), ["C1", "C2", "C3"]);
    }

    /// Before the player's letter is known the book follows A, as before; following another
    /// letter does not make it the player's.
    #[test]
    fn following_is_not_learning_the_players_letter() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let squad = vec![sighting(&t, spot(1), Some("A1")), sighting(&t, spot(2), Some("B1"))];
        show(&mut book, &mut now, &squad);
        assert_eq!((book.own(), book.series()), (None, 'A'));
        book.follow('B');
        show(&mut book, &mut now, &squad);
        assert_eq!((book.own(), labels(&book)), (None, vec!["B1".to_owned()]));
        book.reset();
        assert_eq!(book.series(), 'A');
    }

    /// A placement whose marker shows on a spot that already had one (another member's marker
    /// under the click) teaches nothing.
    #[test]
    fn a_marker_already_there_teaches_no_letter() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let others = vec![sighting(&t, spot(1), Some("A1")), sighting(&t, spot(5), Some("B3"))];
        show(&mut book, &mut now, &others);
        let click = (now, spot(5));
        for k in 0..3 {
            book.observe(&MapFrame { t_ms: now + 100 * k, transform: t, markers: &others, remove_hint: false, dragging: false, right_click: Some(true), cursor: Some(spot(5)), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: Some(click), right_clicked: None, left_clicked: None });
        }
        assert_eq!(book.series(), 'A');
        assert_eq!(labels(&book), ["A1"]);
    }

    #[test]
    fn a_dragged_marker_moves_without_being_removed() {
        let mut book = TargetBook::default();
        let t = MapTransform::fixed(MapView::Full, (0, 34));
        let at = |u: f64, v: f64, label: &str| sighting(&t, t.to_frame(u, v), Some(label));
        for k in 0..3 {
            book.observe(&MapFrame { t_ms: 100 * k, transform: t, markers: &[at(0.3, 0.3, "A1"), at(0.6, 0.6, "A2")], remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        }
        // The drag: "Remove marker" over A2, A2 gone from its spot, then its label further on.
        let cursor = Some(t.to_frame(0.6, 0.6));
        let e1 = book.observe(&MapFrame { t_ms: 400, transform: t, markers: &[at(0.3, 0.3, "A1")], remove_hint: true, dragging: true, right_click: None, cursor, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        let e2 = book.observe(&MapFrame { t_ms: 500, transform: t, markers: &[at(0.3, 0.3, "A1"), at(0.7, 0.62, "A2")], remove_hint: true, dragging: true, right_click: None, cursor, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        let e3 = book.observe(&MapFrame { t_ms: 3000, transform: t, markers: &[at(0.3, 0.3, "A1"), at(0.7, 0.62, "A2")], remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        assert!(e1.is_empty(), "{e1:?}");
        assert_eq!(e2, vec![TargetEvent::Moved("A2".into())]);
        assert!(e3.is_empty(), "{e3:?}");
        let a2 = book.target("A2").expect("A2 kept");
        assert!((a2.map.0 - 0.7).abs() < 1e-6 && (a2.map.1 - 0.62).abs() < 1e-6);
    }

    #[test]
    fn a_hovered_marker_is_deleted_with_a_right_click() {
        let mut book = TargetBook::default();
        let t = MapTransform::fixed(MapView::Full, (0, 34));
        let at = |u: f64, v: f64, label: &str| sighting(&t, t.to_frame(u, v), Some(label));
        let cursor = Some(t.to_frame(0.6, 0.6));
        let mut observe = |t_ms: u64, markers: &[MarkerSighting], remove_hint: bool, right_click: bool| {
            book.observe(&MapFrame { t_ms, transform: t, markers, remove_hint, dragging: false, right_click: Some(right_click), cursor, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None })
        };
        let both = [at(0.3, 0.3, "A1"), at(0.6, 0.6, "A2")];
        let one = [at(0.3, 0.3, "A1")];
        for k in 0..3 {
            observe(100 * k, &both, false, false);
        }
        // Hovering shows the hint before the click; after the click the marker is gone and the
        // hint is back to "Add marker".
        observe(400, &both, true, false);
        let mut events = Vec::new();
        for k in 0..3 {
            events.extend(observe(500 + 100 * k, &one, false, true));
        }
        assert_eq!(events, vec![TargetEvent::Removed("A2".into())]);
    }

    /// A1, A2 and A3 each seen once while placed (the zoomed view moving on in between), then A3
    /// again: the earlier labels are confirmed first, in placement order.
    #[test]
    fn labels_seen_once_are_confirmed_in_number_order() {
        let t = view();
        let mut book = TargetBook::default();
        let points: Vec<(f64, f64)> = (1..=3).map(|n| t.to_map(spot(n).0, spot(n).1)).collect();
        // A 5× V1 view centred on a point; the other spots are outside it.
        let close_up = |m: (f64, f64)| MapTransform::zoomed(MapView::Full, (0, 34), 5.0, (m.0 - 0.1, m.1 - 0.1));
        let mut events = Vec::new();
        for (k, &m) in points.iter().chain(&points[2..]).enumerate() {
            let z = close_up(m);
            let s = MarkerSighting { frame: z.to_frame(m.0, m.1), map: m, label: Some(format!("A{}", k.min(2) + 1)), complete: true, from_label: false };
            events.extend(observe(&mut book, z, k as u64 * 1000, &[s]));
        }
        assert_eq!(events, ["A1", "A2", "A3"].map(|l| TargetEvent::Added(l.into())));
    }

    /// A new diamond whose label box lies under an objective icon gets the next number, and takes
    /// its real label when that shows.
    #[test]
    fn hidden_label_gets_the_next_number() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        book.set_objectives(vec![t.to_map(1300.0, 700.0)]);
        let a2 = sighting(&t, (1000.0, 500.0), Some("A2"));
        assert_eq!(show(&mut book, &mut now, std::slice::from_ref(&a2)), vec![TargetEvent::Added("A2".into())]);
        // Label box (+9..+36, −27..−16) of a marker at (1280, 722) reaches the icon centre.
        let hidden = sighting(&t, (1280.0, 722.0), None);
        assert_eq!(show(&mut book, &mut now, &[a2.clone(), hidden]), vec![TargetEvent::Added("A3".into())]);
        assert!(book.target("A3").is_some_and(|x| x.inferred));
        let named = sighting(&t, (1280.0, 722.0), Some("A3"));
        assert!(show(&mut book, &mut now, &[a2, named]).is_empty());
        assert!(book.target("A3").is_some_and(|x| !x.inferred));
    }

    /// A marker placed near the map's top edge, its label cut off by the container, gets the next
    /// number like one under an objective icon.
    #[test]
    fn label_cut_by_the_edge_gets_the_next_number() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let a1 = sighting(&t, (1000.0, 600.0), Some("A1"));
        assert_eq!(show(&mut book, &mut now, std::slice::from_ref(&a1)), vec![TargetEvent::Added("A1".into())]);
        // 20 px below the container's top (260): its label box starts 7 px above it.
        let edge = sighting(&t, (1200.0, t.top + 20.0), None);
        assert_eq!(show(&mut book, &mut now, &[a1, edge]), vec![TargetEvent::Added("A2".into())]);
    }

    /// A marker dragged to the map's edge, where its label is cut off, keeps its number.
    #[test]
    fn marker_dragged_to_the_edge_keeps_its_label() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let (a1, a2) = (sighting(&t, (1000.0, 600.0), Some("A1")), sighting(&t, (1300.0, 700.0), Some("A2")));
        show(&mut book, &mut now, &[a1.clone(), a2]);
        let edge = sighting(&t, (1250.0, t.top + 18.0), None);
        let dragged = book.observe(&MapFrame { t_ms: now, transform: t, markers: &[a1.clone(), edge.clone()], remove_hint: false, dragging: true, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        assert_eq!(dragged, vec![TargetEvent::Moved("A2".into())]);
        // Released: it stays, nothing is removed or added.
        for k in 1..30 {
            assert!(observe(&mut book, t, now + 100 * k, &[a1.clone(), edge.clone()]).is_empty());
        }
        assert!(book.target("A2").is_some_and(|x| (x.map.0 - edge.map.0).abs() < 1e-9));
    }

    /// An unlabelled diamond away from objective icons is not numbered.
    #[test]
    fn unlabelled_marker_in_the_open_is_not_numbered() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        book.set_objectives(vec![t.to_map(1300.0, 700.0)]);
        let open = sighting(&t, (1000.0, 900.0), None);
        for _ in 0..5 {
            assert!(show(&mut book, &mut now, std::slice::from_ref(&open)).is_empty());
        }
        assert!(book.targets().is_empty());
    }

    /// A label with its letter cut ("?1", as a drone's rotor in squad green reads) adds the next
    /// number only where a letter can be cut: in the open it is ignored, under an objective icon it
    /// is the player's next marker.
    #[test]
    fn cut_letter_adds_a_target_only_under_a_cover() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        book.set_objectives(vec![t.to_map(1300.0, 700.0)]);
        let open = MarkerSighting { from_label: true, ..sighting(&t, (1000.0, 900.0), Some("?1")) };
        for _ in 0..5 {
            assert!(show(&mut book, &mut now, std::slice::from_ref(&open)).is_empty());
        }
        assert!(book.targets().is_empty());
        let covered = MarkerSighting { from_label: true, ..sighting(&t, (1280.0, 722.0), Some("?1")) };
        assert_eq!(show(&mut book, &mut now, &[covered]), vec![TargetEvent::Added("A1".into())]);
    }

    /// One minimap frame: the given labelled targets' spots show diamonds; `clear` says whether a
    /// spot without one shows plain map.
    fn minimap(book: &mut TargetBook, t_ms: u64, shown: &[&str], clear: bool) -> Vec<TargetEvent> {
        let mini = MapTransform::fixed(MapView::Mini, (0, 34));
        let markers: Vec<MarkerSighting> = book
            .targets()
            .iter()
            .filter(|x| shown.contains(&x.label.as_str()))
            .map(|x| MarkerSighting { frame: mini.to_frame(x.map.0, x.map.1), map: x.map, label: None, complete: true, from_label: false })
            .collect();
        let spot = |_: (f64, f64)| clear;
        book.observe(&MapFrame { t_ms, transform: mini, markers: &markers, remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: Some(&spot), spot_no_green: None, placed: None, right_clicked: None, left_clicked: None })
    }

    fn two_targets() -> (TargetBook, u64) {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        show(&mut book, &mut now, &[sighting(&t, spot(1), Some("A1")), sighting(&t, spot(2), Some("A2"))]);
        (book, now)
    }

    /// A2 hovered with "Remove marker", then the map closed: the minimap confirms the deletion
    /// after two frames.
    /// Zoomed in far enough, a marker is on the lattice point nearest to where it is read and stays
    /// there; a reading between two points, or too coarse, pins nothing.
    #[test]
    fn a_marker_seen_large_is_on_its_lattice_point() {
        let size_m = 2151.36;
        let point = |i: f64, j: f64| (0.5 + i * LATTICE_M / size_m, 0.5 + j * LATTICE_M / size_m);
        // 5×: a step is 10.25 px.
        let zoomed = MapTransform::zoomed(MapView::Full, (0, 34), 5.0, (0.4, 0.4));
        let at = |t: &MapTransform, p: (f64, f64), off: (f64, f64)| {
            let (x, y) = t.to_frame(p.0, p.1);
            sighting(t, (x + off.0, y + off.1), Some("A1"))
        };
        let same = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-12 && (a.1 - b.1).abs() < 1e-12;
        let mut book = TargetBook::default();
        book.set_map_size(Some(size_m));
        let p = point(7.0, -3.0);
        // First at 1× (a step is 2 px): the reading itself.
        let whole = view();
        for k in 0..3 {
            observe(&mut book, whole, 100 * k, &[at(&whole, p, (0.6, -0.5))]);
        }
        assert!(!book.target("A1").expect("A1").pinned);
        // At 5×, read half way between two points: not pinned; then 1.2 px off: on the point.
        observe(&mut book, zoomed, 400, &[at(&zoomed, p, (5.0, 0.0))]);
        assert!(!book.target("A1").expect("A1").pinned);
        observe(&mut book, zoomed, 500, &[at(&zoomed, p, (1.2, -0.9))]);
        let a1 = book.target("A1").expect("A1");
        assert!(a1.pinned && same(a1.map, p), "{a1:?}");
        // Readings off by a pixel or two, or at 1×, change nothing.
        for (k, (t, off)) in [(&zoomed, (-2.0, 1.5)), (&whole, (0.9, 0.9)), (&zoomed, (2.4, 0.0)), (&whole, (-1.0, 0.0))].into_iter().enumerate() {
            observe(&mut book, *t, 600 + 100 * k as u64, &[at(t, p, off)]);
            assert!(same(book.target("A1").expect("A1").map, p));
        }
        // Placed again on the next point: there once it holds.
        let q = point(7.0, -2.0);
        let t = MapTransform::zoomed(MapView::Full, (0, 34), 2.4, (0.3, 0.3));
        observe(&mut book, t, 1200, &[at(&t, q, (0.3, 0.2))]);
        assert!(same(book.target("A1").expect("A1").map, p));
        observe(&mut book, t, 1300, &[at(&t, q, (-0.4, 0.5))]);
        assert!(same(book.target("A1").expect("A1").map, q));
        // A map whose size is not known exactly has no lattice.
        book.reset();
        book.set_map_size(None);
        for k in 0..3 {
            observe(&mut book, zoomed, 2000 + 100 * k, &[at(&zoomed, p, (0.2, 0.2))]);
        }
        assert!(!book.target("A1").expect("A1").pinned);
    }

    #[test]
    fn minimap_confirms_a_hovered_deletion() {
        let (mut book, now) = two_targets();
        let t = view();
        let a = sighting(&t, spot(1), Some("A1"));
        let b = sighting(&t, spot(2), Some("A2"));
        book.observe(&MapFrame { t_ms: now, transform: t, markers: &[a, b], remove_hint: true, dragging: false, right_click: None, cursor: Some(spot(2)), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        assert!(minimap(&mut book, now + 500, &["A1"], true).is_empty());
        assert_eq!(minimap(&mut book, now + 1000, &["A1"], true), vec![TargetEvent::Removed("A2".into())]);
    }

    /// Without a hover the deletion needs five minimap frames.
    #[test]
    fn minimap_removes_an_unseen_deletion_later() {
        let (mut book, now) = two_targets();
        let mut events = Vec::new();
        for k in 1..=4 {
            events.extend(minimap(&mut book, now + 500 * k, &["A1"], true));
        }
        assert!(events.is_empty());
        assert_eq!(minimap(&mut book, now + 2500, &["A1"], true), vec![TargetEvent::Removed("A2".into())]);
    }

    /// Cursor on Clear all, then the map closed: two empty minimap frames clear the targets, the
    /// covered one included.
    #[test]
    fn minimap_confirms_clear_all() {
        let (mut book, now) = two_targets();
        let ClearAll((bx, by, bw, bh)) = ClearAll::default();
        let cursor = (bx + bw / 2.0, by + 34.0 + bh / 2.0);
        let t = view();
        let shown = [sighting(&t, spot(1), Some("A1")), sighting(&t, spot(2), Some("A2"))];
        book.observe(&MapFrame { t_ms: now, transform: t, markers: &shown, remove_hint: false, dragging: false, right_click: None, cursor: Some(cursor), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        // A2's spot covered: A1's plain spot shows it gone, nothing is seen.
        let mini = MapTransform::fixed(MapView::Mini, (0, 34));
        let a2 = book.target("A2").expect("A2").map;
        let spot = move |m: (f64, f64)| m != a2;
        for k in 1..=2 {
            let events = book.observe(&MapFrame { t_ms: now + 500 * k, transform: mini, markers: &[], remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: Some(&spot), spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
            assert_eq!(events, if k == 2 { vec![TargetEvent::Cleared] } else { vec![] });
        }
    }

    /// A covered spot (a vehicle icon over the marker) says nothing: no removal however long; and
    /// without Clear all an empty-looking minimap only removes targets one by one.
    #[test]
    fn covered_minimap_spot_removes_nothing() {
        let (mut book, now) = two_targets();
        for k in 1..=20 {
            assert!(minimap(&mut book, now + 500 * k, &["A1"], false).is_empty());
        }
        assert_eq!(book.targets().len(), 2);
    }

    /// A frame with the clicks given (no hint, no cursor: the click alone decides).
    fn clicked(book: &mut TargetBook, t_ms: u64, markers: &[MarkerSighting], right: Option<(u64, (f64, f64))>, left: Option<LeftClick>) -> Vec<TargetEvent> {
        book.observe(&MapFrame { t_ms, transform: view(), markers, remove_hint: false, dragging: false, right_click: Some(right.is_some()), cursor: None, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: right, left_clicked: left })
    }

    #[test]
    fn the_hit_area_is_the_games_at_the_reference() {
        // 16 units of the marker drawing: 23.6 px at the reference.
        assert!((HIT_RADIUS * MarkerUnit::default().0 - 23.64).abs() < 0.05, "{}", MarkerUnit::default().0);
    }

    /// A right click on A2 deletes it at the first frame that no longer shows it; the frame
    /// captured just after the click still does.
    #[test]
    fn a_right_click_on_a_marker_deletes_it_once_a_frame_shows_it_gone() {
        let (mut book, now) = two_targets();
        let t = view();
        let (a1, a2) = (sighting(&t, spot(1), Some("A1")), sighting(&t, spot(2), Some("A2")));
        let click = Some((now + 10, (spot(2).0 + 5.0, spot(2).1 - 3.0)));
        assert!(clicked(&mut book, now + 20, &[a1.clone(), a2], click, None).is_empty());
        assert_eq!(clicked(&mut book, now + 60, &[a1], click, None), vec![TargetEvent::Removed("A2".into())]);
        assert_eq!(labels(&book), ["A1"]);
    }

    /// The label's box is part of the hit area: a click on "A2" away from the diamond deletes it.
    #[test]
    fn a_right_click_on_the_label_deletes_the_marker() {
        let (mut book, now) = two_targets();
        let t = view();
        let u = MarkerUnit::default().0;
        let click = Some((now + 10, (spot(2).0 + 30.0 * u, spot(2).1 - 15.0 * u)));
        assert_eq!(clicked(&mut book, now + 60, &[sighting(&t, spot(1), Some("A1"))], click, None), vec![TargetEvent::Removed("A2".into())]);
    }

    /// Another member's marker nearer to the click takes it: nothing is deleted at the click.
    #[test]
    fn a_squad_marker_nearer_to_the_click_takes_it() {
        let (mut book, now) = two_targets();
        let t = view();
        let b1 = sighting(&t, (spot(2).0 + 12.0, spot(2).1), Some("B1"));
        let click = Some((now + 10, (spot(2).0 + 10.0, spot(2).1)));
        assert!(clicked(&mut book, now + 60, &[sighting(&t, spot(1), Some("A1")), b1], click, None).is_empty());
        assert_eq!(labels(&book), ["A1", "A2"]);
    }

    /// A click whose deletion never shows within `CLICK_SHOWS_MS` is dropped: the marker going
    /// missing later is not the click's.
    #[test]
    fn a_click_that_deletes_nothing_is_dropped() {
        let (mut book, now) = two_targets();
        let t = view();
        let (a1, a2) = (sighting(&t, spot(1), Some("A1")), sighting(&t, spot(2), Some("A2")));
        let click = Some((now + 10, spot(2)));
        for k in 0..12 {
            assert!(clicked(&mut book, now + 20 + 100 * k, &[a1.clone(), a2.clone()], click, None).is_empty());
        }
        assert!(clicked(&mut book, now + 1300, &[a1], click, None).is_empty());
        assert_eq!(labels(&book), ["A1", "A2"]);
    }

    /// A left click on "Clear all" empties the map at the first frame showing no own marker.
    #[test]
    fn clear_all_clicked_empties_the_map_once_no_marker_shows() {
        let (mut book, now) = two_targets();
        let t = view();
        let ClearAll((bx, by, bw, bh)) = ClearAll::default();
        let on = (bx + bw / 2.0, by + 34.0 + bh / 2.0);
        let click = Some((now + 10, on, (on.0 + 2.0, on.1)));
        let shown = [sighting(&t, spot(1), Some("A1")), sighting(&t, spot(2), Some("A2"))];
        assert!(clicked(&mut book, now + 20, &shown, None, click).is_empty());
        assert_eq!(clicked(&mut book, now + 60, &[], None, click), vec![TargetEvent::Cleared]);
    }

    /// Following another member, "Clear all" clears the player's markers, not the ones followed;
    /// a press elsewhere released on the button is no click on it either.
    #[test]
    fn clear_all_leaves_a_followed_members_markers() {
        let ClearAll((bx, by, bw, bh)) = ClearAll::default();
        let on = (bx + bw / 2.0, by + 34.0 + bh / 2.0);
        let (mut book, now) = two_targets();
        assert!(clicked(&mut book, now + 60, &[], None, Some((now + 10, (on.0 - 200.0, on.1), on))).is_empty());
        book.own = Some('B');
        assert!(clicked(&mut book, now + 160, &[], None, Some((now + 110, on, on))).is_empty());
        assert_eq!(labels(&book), ["A1", "A2"]);
    }

    /// Two rapid right clicks recorded at click time delete both markers on the next V1 frame
    /// without the second click overwriting the first.
    #[test]
    fn rapid_right_clicks_delete_multiple_markers_without_overwriting() {
        let (mut book, now) = two_targets();
        let t = view();
        assert_eq!(book.note_right_click(now + 10, spot(1), &t).as_deref(), Some("A1"));
        assert_eq!(book.note_right_click(now + 50, spot(2), &t).as_deref(), Some("A2"));
        assert_eq!(observe(&mut book, t, now + 100, &[]), vec![TargetEvent::Removed("A1".into()), TargetEvent::Removed("A2".into())]);
        assert!(book.targets().is_empty());
    }

    /// Closing V1 immediately after a right click still confirms deletion on the minimap over
    /// bright snow terrain (where `spot_clear` is false) and beside an objective icon outside its
    /// diamond overlap, as long as `spot_no_green` sees no green left.
    #[test]
    fn right_click_before_closing_v1_confirms_on_minimap_over_bright_terrain() {
        let (mut book, now) = two_targets();
        let t = view();
        let mini = MapTransform::fixed(MapView::Mini, (0, 34));
        // Place an objective 22 px away horizontally on the minimap (inside the 24 px unseen radius,
        // outside the 20.5 px L1 diamond cover).
        let a2_mini = mini.to_frame(book.target("A2").expect("A2").map.0, book.target("A2").expect("A2").map.1);
        book.set_objectives(vec![mini.to_map(a2_mini.0 + 22.0, a2_mini.1)]);
        assert_eq!(book.note_right_click(now + 10, spot(2), &t).as_deref(), Some("A2"));
        assert!(book.has_pending_removal(now + 100));

        let a1 = book.target("A1").expect("A1").map;
        let a1_marker = [MarkerSighting { frame: mini.to_frame(a1.0, a1.1), map: a1, label: None, complete: true, from_label: false }];
        let never_clear = |_: (f64, f64)| false;
        let still_green = |_: (f64, f64)| false;
        let no_green = |_: (f64, f64)| true;

        // While green is still present at the spot, nothing is removed.
        for k in 1..=3 {
            let e = book.observe(&MapFrame { t_ms: now + 100 * k, transform: mini, markers: &a1_marker, remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: Some(&never_clear), spot_no_green: Some(&still_green), placed: None, right_clicked: None, left_clicked: None });
            assert!(e.is_empty());
        }
        // Once the spot has no marker green, two minimap frames confirm the deletion.
        let e1 = book.observe(&MapFrame { t_ms: now + 400, transform: mini, markers: &a1_marker, remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: Some(&never_clear), spot_no_green: Some(&no_green), placed: None, right_clicked: None, left_clicked: None });
        assert!(e1.is_empty());
        let e2 = book.observe(&MapFrame { t_ms: now + 500, transform: mini, markers: &a1_marker, remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: Some(&never_clear), spot_no_green: Some(&no_green), placed: None, right_clicked: None, left_clicked: None });
        assert_eq!(e2, vec![TargetEvent::Removed("A2".into())]);
        assert!(!book.has_pending_removal(now + 500));
        assert_eq!(labels(&book), ["A1"]);
    }

    /// Clicking "Clear all" and closing V1 immediately confirms on the minimap even over bright
    /// snow terrain once no green marker remains.
    #[test]
    fn clear_all_before_closing_v1_confirms_on_minimap_over_bright_terrain() {
        let (mut book, now) = two_targets();
        let ClearAll((bx, by, bw, bh)) = ClearAll::default();
        let on = (bx + bw / 2.0, by + 34.0 + bh / 2.0);
        assert!(book.note_left_click(now + 10, on, on, (0, 34)));
        assert!(book.has_pending_removal(now + 100));

        let mini = MapTransform::fixed(MapView::Mini, (0, 34));
        let never_clear = |_: (f64, f64)| false;
        let no_green = |_: (f64, f64)| true;
        let e1 = book.observe(&MapFrame { t_ms: now + 100, transform: mini, markers: &[], remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: Some(&never_clear), spot_no_green: Some(&no_green), placed: None, right_clicked: None, left_clicked: None });
        assert!(e1.is_empty());
        let e2 = book.observe(&MapFrame { t_ms: now + 200, transform: mini, markers: &[], remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: Some(&never_clear), spot_no_green: Some(&no_green), placed: None, right_clicked: None, left_clicked: None });
        assert_eq!(e2, vec![TargetEvent::Cleared]);
    }

    /// Hovering a marker's label (beyond 20 px from the diamond centre) with "Remove marker"
    /// attributes its deletion without waiting for the unseen fallback.
    #[test]
    fn hovering_marker_label_with_remove_hint_attributes_deletion() {
        let (mut book, now) = two_targets();
        let t = view();
        let u = MarkerUnit::default().0;
        let a1 = sighting(&t, spot(1), Some("A1"));
        let a2 = sighting(&t, spot(2), Some("A2"));
        let on_label = (spot(2).0 + 30.0 * u, spot(2).1 - 15.0 * u);
        assert!((on_label.0 - spot(2).0).hypot(on_label.1 - spot(2).1) > HOVER_PX);
        book.observe(&MapFrame { t_ms: now, transform: t, markers: &[a1.clone(), a2], remove_hint: true, dragging: false, right_click: Some(false), cursor: Some(on_label), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        let e1 = book.observe(&MapFrame { t_ms: now + 100, transform: t, markers: std::slice::from_ref(&a1), remove_hint: false, dragging: false, right_click: Some(true), cursor: Some(on_label), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        assert!(e1.is_empty());
        let e2 = book.observe(&MapFrame { t_ms: now + 200, transform: t, markers: std::slice::from_ref(&a1), remove_hint: false, dragging: false, right_click: Some(true), cursor: Some(on_label), client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        assert_eq!(e2, vec![TargetEvent::Removed("A2".into())]);
    }

    /// While zoomed in so only one target is in view, losing that target without click attribution
    /// removes only that target and never clears off-screen targets.
    #[test]
    fn zoomed_in_missing_marker_does_not_clear_offscreen_targets() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let p1 = t.to_frame(0.15, 0.15);
        let p2 = t.to_frame(0.75, 0.75);
        show(&mut book, &mut now, &[sighting(&t, p1, Some("A1")), sighting(&t, p2, Some("A2"))]);
        // Zoomed to 3× around A2: A1 is off-screen.
        let zoomed = MapTransform::zoomed(MapView::Full, (0, 34), 3.0, (0.6, 0.6));
        let mut events = Vec::new();
        for k in 0..20 {
            events.extend(observe(&mut book, zoomed, now + 100 * k, &[]));
        }
        assert_eq!(events, vec![TargetEvent::Removed("A2".into())]);
        assert_eq!(labels(&book), ["A1"]);
    }

    /// A right click on a target followed by zooming it off-screen does not delete it without a
    /// frame that actually shows its spot empty.
    #[test]
    fn right_click_does_not_delete_target_scrolled_offscreen() {
        let t = view();
        let (mut book, mut now) = (TargetBook::default(), 0);
        let p1 = t.to_frame(0.15, 0.15);
        let p2 = t.to_frame(0.75, 0.75);
        show(&mut book, &mut now, &[sighting(&t, p1, Some("A1")), sighting(&t, p2, Some("A2"))]);
        assert_eq!(book.note_right_click(now + 10, p2, &t).as_deref(), Some("A2"));
        // Immediately zoomed onto A1: A2 is outside the container.
        let zoomed_a1 = MapTransform::zoomed(MapView::Full, (0, 34), 3.0, (0.0, 0.0));
        let a1_z = sighting(&zoomed_a1, zoomed_a1.to_frame(0.15, 0.15), Some("A1"));
        assert!(observe(&mut book, zoomed_a1, now + 100, &[a1_z]).is_empty());
        assert_eq!(labels(&book), ["A1", "A2"]);
    }
}

//! Map pipeline: which map, where the player is, which targets are marked.
//!
//! Per processed frame the view cues decide which container (if any) to read back; each view
//! has its own rate. The map is identified on V3/V2 (V1 never overrides a decided map), V1 is
//! registered only when its content changed, and markers feed the target book. The player's arrow
//! is reported as the gun position candidate; the firing solutions come from `fire`.
//!
//! Where the marks are drawn: V2/V3 by their fixed containers and V1 by the canvas
//! (`mtc_vision::map::canvas`), each nudged so the remembered markers sit on the game's diamonds
//! in the latest read. The canvas follows the wheel and drags by the game's
//! measured rules and is drawn as the newest input left it; while V1 is dragged the overlay moves
//! the marks with the cursor between frames (`PanFollow`). Recognition stays the authority: at rest every
//! registration corrects the canvas when it is off by more than `CANVAS_TOLERANCE_PX`; while V1
//! moves it is read every `MOVING_CHECK_INTERVAL_MS`, and the canvas is rebased on the diamonds
//! when no delay lines it up with them within `CANVAS_REBASE_PX` twice in a row (a fast flick the game
//! moved short, a notch it did not take). Each motion's comparison is summarised in the log.
//!
//! A marker dragged on V1 (the left button went down on it) sits at the cursor plus where the
//! cursor grabbed it; the overlay draws it there itself between frames (a captured frame shows
//! the game tens of milliseconds late). V1 is read every frame (diamonds only) so the target book
//! follows; after the button comes up the captured frames still show the diamond moving for that
//! delay, so the drag lasts until its diamond stands still (`DRAG_SETTLE_FRAMES`). The move is
//! reported once at the end, with how far the captured diamond trailed the cursor. A press the
//! game did not pick a marker up with (it lands on the player's own vehicle icon over the marker:
//! the marker stays and the map does not pan) leaves the marker hint opaque, and the drag is
//! dropped (`DragCheck`).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mtc_maps::MapInfo;
use mtc_vision::FrameView;
use mtc_vision::map::arrow::{ArrowSighting, ClippedBlob, fit_clipped_blob_near, player_arrow_candidates_at};
use mtc_vision::map::canvas::{DRAG_START_UI_PX, V1Canvas, difference_px};
use mtc_vision::map::impacts::{Impact, ImpactSighting, ImpactTracker, read_impact_under_at, read_impacts_among_at};
use mtc_vision::map::swarm::{Swarm, SwarmSpec, SwarmWatch};
use mtc_vision::map::markers::{DrawnLabel, MarkerReader, MarkerSighting, minimap_spot_clear, minimap_spot_no_green};
use mtc_vision::map::targets::{MapFrame, Target, TargetBook, TargetEvent};
use mtc_vision::map::zoom::{Method, Registration, UNZOOMED_HINT, V1Registrar};

use crate::game_ref::GameReference;

use crate::worker::{OwnedFrame, Worker};
use mtc_vision::map::{MapIdentifier, MapMatch, MapReference, MapTransform, MapView, MapVote, Objective, Thumbnail, ViewCues};

/// A reference-only V1 registration scoring below this (the registrar's own bar for an unzoomed
/// or grid-checked match) at another zoom than the canvas is a false match and is not used: on a
/// reopened 1× Zone 11, whose reference correlates only 0.19–0.30 with the game, the whole-canvas
/// search found 5× at 0.16–0.18 and two such reads moved the canvas 711 px; correct
/// reference-only reads at zoom scored 0.77 (Fulvia Gap).
const WEAK_ZOOM_MIN_SCORE: f32 = 0.30;
/// Read-back intervals per view (ms).
const FULL_INTERVAL_MS: u64 = 100;
/// V1 standing still with no click, wheel or drag for `FULL_INPUT_RECENT_MS`, no landing awaited
/// and not just opened: read this often. What changes on it then (the arrow while driving, an X)
/// keeps for seconds, and a V1 read costs 32–39 ms in play, which made the CPU peaks of
/// 0.57–0.60 core.
const FULL_IDLE_INTERVAL_MS: u64 = 300;
const FULL_INPUT_RECENT_MS: u64 = 1500;
/// V1 gone from the screen this long (ms) was closed, not a cue missed for a frame: the game opens
/// it again at 1×.
const REOPEN_GAP_MS: u64 = 80;
/// After the game set V1 back to 1× with it still on screen, a registration that finds the view
/// from before comes from a frame captured before that; for this long it is not used.
const RESET_STALE: Duration = Duration::from_millis(500);
const SCOPE_INTERVAL_MS: u64 = 200;
const MINI_INTERVAL_MS: u64 = 500;
/// While a shot's landing is expected (`expect_impacts`), the minimap and the scope map are read
/// this often: the X shows for ~2 s, and beside an objective only the tips of its arms show.
const WATCH_INTERVAL_MS: u64 = 100;
/// An X whose centre is this near an objective icon's (as |dx| + |dy|, frame px) is under it: the
/// icon's 41 px diamond hides most of the 30 px X (`read_impact_under` reads it from its tips).
const UNDER_ICON_PX: f64 = 24.5;

/// Where and when the shot log expects a shell to land: its X is looked for more often
/// then, and under the objective icons near that point.
#[derive(Clone, Copy, Debug)]
pub struct ExpectedImpact {
    /// The landing window (ms, the frames' clock), the X's ~2 s on screen included.
    pub from_ms: u64,
    pub until_ms: u64,
    /// The predicted landing (normalised map coordinates) and how far from it the X may be (m).
    pub map: (f64, f64),
    pub radius_m: f64,
}
/// A decided map is re-checked this often on V3/V2 (ms).
const RECHECK_INTERVAL_MS: u64 = 15_000;
/// The current map is held against the thumbnails only while its own thumbnail scores within this
/// of the best (`identify_job`): lookalikes score within a few hundredths of each other (the two
/// Dustbowl II within 0.02 on the recordings), while on a recording switching maps the new map
/// led by 0.16 and more.
const HOLD_LEAD: f32 = 0.15;
/// With no map view on screen this long (a loading screen, the lobby between matches), a map the
/// objective layout decided is no longer held against the thumbnails (`MapPipeline::held`).
const HOLD_WITHOUT_VIEW_MS: u64 = 20_000;
/// The map counts as not recognised after this long of map views (no gap of
/// `HOLD_WITHOUT_VIEW_MS`) and this many tries that decided nothing with the data in.
const UNRECOGNISED_AFTER_MS: u64 = 20_000;
const UNRECOGNISED_TRIES: u32 = 10;
/// While no map is decided, identification runs at most this often (ms): a thumbnail pass over
/// all references costs ~70 ms.
const UNDECIDED_INTERVAL_MS: u64 = 1_000;
/// V1 signature: luma sampled every this many px; re-register when the mean change exceeds this.
const SIGNATURE_STEP: usize = 24;
const SIGNATURE_CHANGE: f32 = 3.0;
/// Resolution of the per-map opaque mask used to skip transparent 3D margins in the V1 signature.
const OPAQUE_MASK_GRID: usize = 64;
/// Minimum opaque alpha for a reference pixel to belong to the map rather than the 3D background.
const OPAQUE_MASK_ALPHA: u8 = 200;
/// Minimum interval between non-blocking background V1 verification jobs when input tracking says
/// the view has not moved.
const VERIFY_INTERVAL: Duration = Duration::from_millis(1_000);
/// V1 counts as moving this long after the last input motion (wheel notch, cursor during a pan):
/// it is followed by its diamonds every frame, then registered again.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(400);
/// A diamond is matched to a remembered marker this close to where the transform puts it (frame
/// px): V3, V1/V2 at rest, V1 under a fit from labelled diamonds, V1 where the canvas puts it.
const MATCH_MINI_PX: f64 = 4.0;
const MATCH_PX: f64 = 6.0;
const MATCH_FITTED_PX: f64 = 12.0;
const MATCH_CANVAS_PX: f64 = 40.0;
/// A frame read while V1 moves shows the canvas as it was this long before (ms) until moving
/// frames have measured it: the delay whose canvas fits a frame's diamonds best was 50 ms in the
/// two longest drags measured (70 and 113 frames; an assumed 33 ms caused 13–23 wrong rebases in
/// each).
const FRAME_DELAY_MS: f64 = 50.0;
/// The last this many moving frames that told delays apart vote for the frame delay (median).
const FRAME_DELAY_VOTES: usize = 41;
/// A moving frame tells delays apart when the best and worst delay miss by this much more (px).
const FRAME_DELAY_SPREAD_PX: f64 = 3.0;
/// While V1 moves it is checked this often (ms); a marker drag is followed every frame.
const MOVING_CHECK_INTERVAL_MS: u64 = 50;
/// A moving check whose diamonds the canvas misses by more than this (px, median) this many times
/// in a row rebases the canvas on them.
const CANVAS_REBASE_PX: f64 = 6.0;
const CANVAS_REBASE_CHECKS: u32 = 2;
/// Once the wheel stopped this long ago and no drag is on, V1 stands still while still `SETTLE`ing:
/// its diamonds then rebase the canvas when it misses them by more than `CANVAS_STILL_REBASE_PX`.
/// Long enough not to fire between consecutive notches during normal scrolling, while still
/// correcting any real drift after a fast zoom before the full registration at rest.
const STILL_AFTER: std::time::Duration = std::time::Duration::from_millis(150);
const CANVAS_STILL_REBASE_PX: f64 = 1.5;
/// A diamond this far (px) from where the fit of the others puts it is left out of the fit.
const FIT_OUTLIER_PX: f64 = 3.0;
/// Two diamonds fit a scale only this far apart (frame px); closer ones fit the offset alone.
const MIN_FIT_SPREAD_PX: f64 = 40.0;
/// A released marker has settled once its diamond moved less than `DRAG_STILL_PX` over this many
/// reads in a row, or after `DRAG_SETTLE_MAX`.
const DRAG_SETTLE_FRAMES: u32 = 3;
const DRAG_STILL_PX: f64 = 0.5;
const DRAG_SETTLE_MAX: std::time::Duration = std::time::Duration::from_millis(1500);
/// A marker drag is dropped after this many reads in a row showing the marker hint opaque with the
/// cursor on the map, in frames captured after the cursor passed the drag threshold: the game did
/// not pick the marker up (while it drags one the hint is translucent).
const DRAG_NOT_TAKEN_READS: u32 = 2;
/// The canvas is compared with each moving measurement as it was this long before it (ms), for
/// the summary: the delay that fits best is the game's.
const CANVAS_DELAYS_MS: [u64; 22] = [0, 4, 8, 12, 16, 20, 24, 28, 32, 36, 40, 44, 48, 52, 56, 60, 64, 68, 72, 76, 80, 84];
/// The game puts a dragged marker on the markers' lattice, at the point nearest the cursor. Lattice
/// fits: 431.7–432.0 steps to the side on Snowy Fields (6461 recorded frames) and 430.0–430.6 on
/// Normandy Bocage (`--v1-log`), against 431.9 and 430.3 for 5 m; the phase as from the centre
/// (Normandy 0.12–0.20 of a step, 0.14 predicted).
const MARKER_STEP_M: f64 = mtc_vision::map::targets::LATTICE_M;
/// At rest, a registration this far (px) from the canvas corrects it.
const CANVAS_TOLERANCE_PX: f64 = 2.0;
/// Weight of the newest read in the per-view nudge.
const OFFSET_SMOOTHING: f64 = 0.3;

/// The gun position line is reprinted when the arrow moved this far (m).
const GUN_REPORT_M: f64 = 3.0;

/// Where the player's arrow was seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GunSighting {
    /// Normalised map coordinates.
    pub map: (f64, f64),
    /// In a vehicle (the arrow on a vehicle icon).
    pub mounted: bool,
    /// Frame px per map unit of the view it was seen in.
    pub scale: f64,
    /// Fitted from an arrow cut by the map's edge (less sure).
    pub clipped: bool,
    /// The view it was seen in.
    pub view: MapView,
}

/// What input says about the map; `Default` is "no input" (replay).
#[derive(Clone, Copy, Debug, Default)]
pub struct MapInput {
    /// The left button is held: a marker may be dragged.
    pub dragging: bool,
    /// Whether a right click came recently (a deletion needs one); `None` without input.
    pub right_click: Option<bool>,
    /// The latest right click on V1 away from any marker (placing one): when (ms since start)
    /// and where (frame px); the player's letter is learned from it.
    pub placed: Option<(u64, (f64, f64))>,
    /// The latest right click on V1, whatever it did: when (ms since start) and where (frame px).
    pub right_clicked: Option<(u64, (f64, f64))>,
    /// The latest left click on V1: when the button came up, where it went down and where up.
    pub left_clicked: Option<mtc_vision::map::targets::LeftClick>,
    /// When the frame read was captured.
    pub captured: Option<Instant>,
    /// The wheel and drags on V1 reach the canvas (the HUD reads the mouse and the game lets it):
    /// V1 is then where the canvas is, and its registration checks there first.
    pub tracked: bool,
}

struct Library {
    /// Monotonic generation bumped on every rebuild so stale votes and background thumbnail builds
    /// cannot index into a newer library's shifted map list.
    generation: u64,
    maps: Vec<&'static MapInfo>,
    identifier: MapIdentifier,
    /// The maps whose picture is not in the cache, by objective layout alone: one found on screen
    /// is downloaded first (`want_picture`), never taken as the map until its picture is in.
    absent_maps: Vec<&'static MapInfo>,
    absent: MapIdentifier,
    /// Each map's reference file hash, the key its saved thumbnail is read back with.
    keys: Vec<u64>,
    /// The thumbnails (7.7 MB for 25 maps) are dropped while a map is decided and read back from
    /// the cache when the objective layout cannot tell the map.
    thumbnails_dropped: bool,
    /// Times they were read back.
    thumbnail_reloads: u32,
}

impl Library {
    fn ensure_thumbnails(&mut self) {
        if !self.thumbnails_dropped {
            return;
        }
        for (index, (info, key)) in self.maps.iter().zip(&self.keys).enumerate() {
            if let Some(t) = std::fs::read(mtc_maps::thumbnail_path(info)).ok().and_then(|bytes| Thumbnail::from_bytes(&bytes, *key)) {
                self.identifier.set_thumbnail(index, t);
            }
        }
        self.thumbnails_dropped = false;
        self.thumbnail_reloads += 1;
    }

    fn drop_thumbnails(&mut self) {
        if !self.thumbnails_dropped {
            self.identifier.drop_thumbnails();
            self.thumbnails_dropped = true;
        }
    }
}

struct CurrentMap {
    info: &'static MapInfo,
}

pub struct MapPipeline {
    /// V1's marker reader, and V2's: at another display configuration each view mapped to the
    /// reference container shows the markers at its own scale (`set_placement`), with label
    /// templates rendered at that configuration's text size.
    markers: MarkerReader,
    markers_scope: MarkerReader,
    /// The display configuration and (V1, V2) icon scales the marker readers' templates were
    /// learned for (`None` at the reference configuration, which uses the built-in templates).
    marker_templates: Option<(mtc_vision::layout::UiLayout, [f64; 2])>,
    /// The configuration's map icon scale per view, `MapView::ALL` order, and
    /// whether the views come from another configuration than the reference.
    icon_scales: [f64; 3],
    elsewhere: bool,
    /// The objective icons' scale per view (`objectives::objective_icon_scale`): their own rule.
    objective_scales: [f64; 3],
    /// The grid labels' size on V1 against the reference's: they follow the map scale.
    grid_label_k: f64,
    library: Arc<Mutex<Option<Library>>>,
    vote: MapVote,
    vote_generation: u64,
    current: Option<CurrentMap>,
    /// The current map was decided by its objective layout (or confirmed by it since) and nothing
    /// seen has contradicted it; released after `HOLD_WITHOUT_VIEW_MS` with no map view.
    held: bool,
    /// When a map view last showed, and when the held map was last told kept.
    view_seen: Option<u64>,
    held_told: Option<u64>,
    /// No map recognised: since when, the tries that decided nothing, and whether that was told.
    unknown: Option<(u64, u32, bool)>,
    book: TargetBook,
    last_read: [Option<u64>; 3],
    /// While a marker is dragged (every frame), arrow and impact reads stay at `FULL_INTERVAL_MS`.
    last_drag_full_ms: Option<u64>,
    last_check: Option<u64>,
    last_attempt: Option<u64>,
    signature: Vec<f32>,
    /// Per-map opaque mask (`OPAQUE_MASK_GRID` × `OPAQUE_MASK_GRID`): transparent margins show the
    /// live 3D scene behind V1 and are left out of the picture-change signature.
    opaque_mask: Option<Arc<Vec<bool>>>,
    full_transform: Option<MapTransform>,
    /// When `full_transform` was last confirmed by a read.
    full_at: Option<Instant>,
    /// Monotonic counter bumped whenever input or window state changes V1's view (wheel, pan,
    /// reopen from a zoomed view, focus/size reset, map switch).
    view_epoch: u64,
    /// The V1 view moved since the last accepted registration: wait for a fresh registration
    /// matching `view_epoch` before reading markers.
    view_dirty: bool,
    /// The `view_epoch` of the latest collected registration.
    last_reg_epoch: u64,
    /// When a background V1 registration job was last dispatched.
    last_reg_sent: Option<Instant>,
    /// A replay's clock (`replay_clock`): the frames' times on the recording from this instant.
    /// Live, `None`: the wall clock.
    replay_base: Option<Instant>,
    /// The time of the frame being processed (ms).
    now_ms: u64,
    /// Per view: the nudge (frame px) that puts the remembered markers on the game's diamonds,
    /// for the transform it was measured on.
    offsets: [Option<Offset>; 3],
    track_stats: TrackStats,
    /// The arrow as last seen, the view and its scale (frame px per map unit).
    gun: Option<(ArrowSighting, MapView, f64)>,
    reported_gun: Option<(f64, f64)>,
    /// The map view on screen in the latest frame.
    on_screen: Option<MapView>,
    /// When input last moved V1 (a wheel notch, the cursor during a pan).
    last_motion: Option<Instant>,
    /// When the wheel last zoomed V1 (distinct from pan motion so single-diamond rebases do not
    /// absorb a zoom-step mismatch while zooming).
    last_wheel: Option<Instant>,
    /// Moving checks in a row the canvas missed the diamonds by more than `CANVAS_REBASE_PX`.
    rebase_streak: u32,
    /// Rebases since start.
    rebases_total: u64,
    /// The frame delay (ms) and the moving frames' votes for it.
    frame_delay_ms: f64,
    delay_votes: std::collections::VecDeque<f64>,
    marker_drag: Option<MarkerDrag>,
    last_measure: Option<V1Measure>,
    /// While a marker is dragged: the cursor and the game's diamond in the newest frame (frame px)
    /// and the transform it was read with, for the `--v1-log`.
    marker_sample: Option<((f64, f64), (f64, f64), MapTransform)>,
    /// The latest arrow sighting with its view, that view's zoom and when it was made (for the
    /// arrow log, `--arrow-log`).
    last_arrow: Option<(ArrowSighting, MapView, f64, Instant)>,
    canvas: V1Canvas,
    canvas_stats: CanvasStats,
    /// A registration by reference correlation alone (no grid read) that puts V1 at another zoom
    /// than the canvas, held until the next fresh registration agrees: once at 5× such reads went
    /// 5.0 → 4.6 → 4.4 → 5.0 with no wheel turned, and each would have moved the canvas and the
    /// marker reading.
    pending_zoom: Option<MapTransform>,
    /// When another view (or none) replaced V1 on screen (ms), while it stays away.
    full_gone_since: Option<u64>,
    /// The game is in front, and the window's size and scaling: the game sets V1 back to 1× when
    /// either changes with it open.
    foreground: bool,
    layout: mtc_vision::layout::UiLayout,
    /// When V1 was last set back while on screen, and the view it had (`RESET_STALE`).
    reset_from: Option<(Instant, MapTransform)>,
    /// Last click, drag or wheel over V1, or its opening (monotonic ms): `FULL_INPUT_RECENT_MS`.
    last_full_input: Option<u64>,
    /// Map work by view and step since the last report: (view, step, ms, calls).
    lap_totals: Vec<(&'static str, &'static str, f64, u32)>,
    /// V1 openings so far (the game opens it at 1×).
    opening: u32,
    /// The game-made reference of the current map: collected, or in use (`game_ref.rs`).
    game_ref: Option<GameReference>,
    /// Bumped when the current map's reference changed; the registrar is made again.
    reference_generation: u32,
    /// The last registration's unzoomed-hypothesis score.
    last_unzoomed: Option<f32>,
    /// Arrows cut by the container's edge, fitted off the frame loop (`worker.rs`) from the
    /// clipped blobs and the last sighting to search from (map position, heading). A fit takes
    /// 150–200 ms while the arrow turns, which in the loop stalled the readout and the strip at
    /// every minimap read.
    arrow_fit: Worker<(Vec<ClippedBlob>, Option<((f64, f64), f64)>), Option<ArrowSighting>>,
    /// The map id, view, scale and zoom the fit job was read on.
    arrow_fit_on: Option<(&'static str, MapView, f64, f64)>,
    /// Map identification off the frame loop (about 33 ms a check).
    ident: Worker<IdentJob, IdentResult>,
    /// V1 registration off the frame loop (25–50 ms; the registrar lives on the worker).
    register: Worker<RegisterJob, RegisterResult>,
    /// The last registration came back for the picture now held in `signature` and is not used yet.
    fresh_registration: bool,
    /// How the last successful registration was made.
    last_method: Option<Method>,
    /// The last registration's score.
    last_score: f32,
    /// The map was given on the command line (`--map`): not identified, never changed.
    forced: bool,
    /// The current map has no reference picture (the debug map): V1 is placed by the input alone.
    no_reference: bool,
    /// The debug map was chosen in the settings: it is the map until a real one is identified.
    debug_chosen: bool,
    /// A real map was identified over the chosen debug map (taken by `take_debug_dropped`).
    debug_dropped: bool,
    /// The player's shells' landings, from the yellow X.
    impacts: ImpactTracker,
    /// Landings first seen since `take_new_impacts`.
    new_impacts: Vec<Impact>,
    /// The shot log's expected landings.
    expected: Vec<ExpectedImpact>,
    /// Cluster shells due: their bomblets' Xs, read as the yellow that turns up.
    swarms: SwarmWatch,
    /// Development (`--replay … --under-all`): the X under every objective icon is looked for on
    /// every read, expected or not, to count what the reader makes of frames with no X there.
    under_all: bool,
    /// The minimap's transform when last read.
    last_mini: Option<MapTransform>,
}

struct IdentJob {
    frame: OwnedFrame,
    view: MapView,
    origin: (i32, i32),
    /// The objective icons' scale per view (`MapPipeline::set_placement`), and whether it is
    /// another configuration than the reference.
    icon_scales: [f64; 3],
    elsewhere: bool,
    now_ms: u64,
    /// A map is decided: the thumbnails are dropped after the job.
    decided: bool,
    /// The current map, and whether the objective layout decided it (`MapPipeline::held`): the
    /// thumbnails do not replace it while the objectives seen keep it (`keeps_current`).
    current: Option<(&'static str, bool)>,
}

enum IdentOutcome {
    Decided(MapMatch, &'static MapInfo),
    Scores(Vec<f32>),
    /// The layout did not decide and the held map stays (objectives at its places, elsewhere).
    Held((usize, usize)),
    Nothing,
}

struct IdentResult {
    view: MapView,
    now_ms: u64,
    outcome: IdentOutcome,
    /// Library generation the outcome was computed against.
    generation: u64,
    /// Objective letters read on the view (for the statistics).
    letters: usize,
    /// Nothing could be decided yet for want of data: the map library not made yet, or the map
    /// found by its objective layout whose picture is still to come.
    waiting: bool,
}

struct RegisterJob {
    frame: OwnedFrame,
    origin: (i32, i32),
    cursor: Option<(f64, f64)>,
    map: &'static MapInfo,
    signature: Vec<f32>,
    /// Bumped when the map's reference changed (a game-made one saved or dropped).
    generation: u32,
    /// The canvas the wheel and drags led to: the registration checks around it first.
    prior: Option<MapTransform>,
    /// The canvas has followed every wheel notch and drag (`MapInput::tracked`).
    tracked: bool,
    /// A replay's frame time, for the registrar's own pacing (live: the wall clock).
    at: Option<Instant>,
    /// The grid labels' size against the reference's (`MapPipeline::set_placement`).
    grid_label_k: f64,
    /// The pipeline's `view_epoch` when this job was dispatched.
    view_epoch: u64,
}

struct RegisterResult {
    map: &'static MapInfo,
    signature: Vec<f32>,
    registration: Option<Registration>,
    /// The frame's unzoomed-hypothesis score.
    unzoomed: Option<f32>,
    /// What the registration took (ms).
    ms: f64,
    /// Opaque mask of the map's reference picture, when it has transparent margins.
    opaque_mask: Option<Arc<Vec<bool>>>,
    /// `view_epoch` and `tracked` copied from the job.
    view_epoch: u64,
    tracked: bool,
}

/// Identifies the map on a copied container: by the objective layout, else thumbnail scores for
/// the vote (V2, V3); a confident match only on V1 (`identify_full`).
fn identify_job(library: &Mutex<Option<Library>>, job: &IdentJob) -> (IdentOutcome, usize, bool, u64) {
    let mut guard = library.lock().expect("library lock");
    let Some(library) = guard.as_mut() else { return (IdentOutcome::Nothing, 0, true, 0) };
    let generation = library.generation;
    let view = job.frame.view();
    let t = MapTransform::fixed(job.view, job.origin);
    library.identifier.set_icon_scales(job.icon_scales, job.elsewhere);
    // The objective layout first; the thumbnails (read back if dropped) only when it cannot tell.
    let (by_layout, letters) = library.identifier.identify_by_layout_seen(&view, &t);
    let mut waiting = false;
    if by_layout.is_none() && !library.absent_maps.is_empty() {
        library.absent.set_icon_scales(job.icon_scales, job.elsewhere);
        if let Some(m) = library.absent.identify_by_layout(&view, &t) {
            want_picture(library.absent_maps[m.index]);
            waiting = true;
        }
    }
    let current = job.current.and_then(|(id, by_layout)| Some((library.maps.iter().position(|m| m.id == id)?, by_layout)));
    let outcome = match by_layout {
        Some(m) if job.view != MapView::Full || m.confident_on(MapView::Full) => IdentOutcome::Decided(m, library.maps[m.index]),
        Some(_) => IdentOutcome::Nothing,
        None => {
            library.ensure_thumbnails();
            let scores = library.identifier.scores(&view, &t);
            // The layout does not decide (too few objectives read, or one misread), what is seen
            // keeps the current map (`keeps_current`), and its thumbnail is close to the best: a
            // lookalike (the old Dustbowl II for the reworked one) does not replace it. Another
            // map far ahead is a real change.
            let held = current.and_then(|(i, by_layout)| {
                let counts = library.identifier.layout_counts(&view, &t, i);
                let close = scores.as_ref().is_some_and(|s| s.iter().copied().fold(f32::MIN, f32::max) - s[i] < HOLD_LEAD);
                (keeps_current(counts, by_layout) && close).then_some(counts)
            });
            match (held, scores) {
                (Some(counts), _) => IdentOutcome::Held(counts),
                (None, Some(s)) if job.view == MapView::Full => {
                    let m = MapMatch::best(&s);
                    if m.confident_on(MapView::Full) { IdentOutcome::Decided(m, library.maps[m.index]) } else { IdentOutcome::Nothing }
                }
                (None, Some(s)) => IdentOutcome::Scores(s),
                (None, None) => IdentOutcome::Nothing,
            }
        }
    };
    if job.decided {
        library.drop_thumbnails();
    }
    (outcome, letters, waiting, generation)
}

/// The statistics' view index: 0 minimap, 1 full map, 2 scope map.
fn view_index_of(view: MapView) -> usize {
    match view {
        MapView::Mini => 0,
        MapView::Full => 1,
        MapView::Scope => 2,
    }
}

/// Whether the current map stays against the thumbnails, given how many objectives seen are where
/// its table has their letter and how many are not. Decided by its objective layout, it goes only
/// when objectives are seen, none of them at its places and at least two elsewhere (another map).
/// Decided by its thumbnail (the layout could not tell, as at 100 % scaling where letters on
/// coloured objective icons do not read), it stays while what is seen confirms it: some objective
/// at its places and none elsewhere; a map without an objective table is never confirmed, so a
/// wrong first decision can still be put right.
fn keeps_current((matched, contradicted): (usize, usize), by_layout: bool) -> bool {
    if by_layout {
        matched > 0 || contradicted < mtc_vision::map::objectives::LAYOUT_MIN_MATCHES
    } else {
        matched > 0 && contradicted == 0
    }
}

/// Coarse opaque-area mask of a map's reference picture (`OPAQUE_MASK_GRID`²); `None` when the
/// whole square is opaque (or empty).
fn build_opaque_mask(width: u32, height: u32, rgba: &[u8]) -> Option<Arc<Vec<bool>>> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let mut mask = vec![false; OPAQUE_MASK_GRID * OPAQUE_MASK_GRID];
    let mut opaque = 0usize;
    for j in 0..OPAQUE_MASK_GRID {
        let y = ((j * 2 + 1) * h / (2 * OPAQUE_MASK_GRID)).min(h - 1);
        for i in 0..OPAQUE_MASK_GRID {
            let x = ((i * 2 + 1) * w / (2 * OPAQUE_MASK_GRID)).min(w - 1);
            let is_opaque = rgba[(y * w + x) * 4 + 3] >= OPAQUE_MASK_ALPHA;
            mask[j * OPAQUE_MASK_GRID + i] = is_opaque;
            opaque += usize::from(is_opaque);
        }
    }
    (opaque > 0 && opaque < mask.len()).then(|| Arc::new(mask))
}

/// The V1 registrar for the job's map (made on the worker when the map changes) and its
/// registration of the job's frame.
fn register_job(current: &mut Option<(&'static MapInfo, u32, V1Registrar, Option<Arc<Vec<bool>>>)>, job: RegisterJob) -> RegisterResult {
    if current.as_ref().is_none_or(|(m, g, _, _)| m.id != job.map.id || *g != job.generation) {
        let started = Instant::now();
        let (size, cell) = (job.map.size_m(), job.map.grid_cell_m);
        // The game-made reference when there is one (`game_ref.rs`), its screen-size icons masked
        // for the zoomed searches; else the downloaded one. The opaque mask always comes from the
        // reference picture's alpha channel because game-composed references are RGB.
        let (r, which, opaque_mask) = match mtc_maps::load_game_reference(job.map) {
            Some(g) => {
                let masked = crate::game_ref::zoom_masked(job.map, g.width, g.height, &g.data);
                let full = MapReference::from_rgba(&job.map.id, size, g.width, g.height, &g.data);
                let zoomed = MapReference::from_rgba(&job.map.id, size, g.width, g.height, &masked);
                let mask = mtc_maps::load_reference(job.map).ok().and_then(|img| build_opaque_mask(img.width, img.height, &img.data));
                (V1Registrar::with_zoom_reference(&full, &zoomed, cell), "in-game reference", mask)
            }
            None => {
                let img = match mtc_maps::load_reference(job.map) {
                    Ok(img) => img,
                    Err(e) => {
                        log::warn!("V1 registration skipped for {} (reference unreadable: {e})", job.map.id);
                        return RegisterResult { map: job.map, signature: job.signature, registration: None, unzoomed: None, ms: started.elapsed().as_secs_f64() * 1000.0, opaque_mask: None, view_epoch: job.view_epoch, tracked: job.tracked };
                    }
                };
                let mask = build_opaque_mask(img.width, img.height, &img.data);
                (V1Registrar::new(&MapReference::from_rgba(&job.map.id, size, img.width, img.height, &img.data), cell), "downloaded reference", mask)
            }
        };
        log::info!("V1 registration ready ({which}, {} ms)", started.elapsed().as_millis());
        *current = Some((job.map, job.generation, r, opaque_mask));
    }
    let (_, _, registrar, opaque_mask) = current.as_mut().expect("registrar");
    registrar.set_grid_label_scale(job.grid_label_k);
    if let Some(at) = job.at {
        registrar.set_clock(at);
    }
    let started = Instant::now();
    let registration = match job.prior.filter(|_| job.tracked) {
        Some(prior) => registrar.register_tracked(&job.frame.view(), job.origin, job.cursor, prior),
        None => registrar.register_with_prior(&job.frame.view(), job.origin, job.cursor, job.prior),
    };
    RegisterResult {
        map: job.map,
        signature: job.signature,
        registration,
        unzoomed: registrar.unzoomed_score(),
        ms: started.elapsed().as_secs_f64() * 1000.0,
        opaque_mask: opaque_mask.clone(),
        view_epoch: job.view_epoch,
        tracked: job.tracked,
    }
}

/// Canvas against recognition since the last summary.
#[derive(Default)]
struct CanvasStats {
    /// While moving, per frame with 2+ diamonds: how far (px) the canvas puts the markers from
    /// their diamonds (median over them), at each delay.
    moving: Vec<[f64; CANVAS_DELAYS_MS.len()]>,
    /// At rest, per registration: the difference (px) before any correction.
    rest: Vec<f64>,
    corrections: u32,
    largest_correction: f64,
    /// Reference-only registrations held back for disagreeing with the canvas zoom.
    held: u32,
    /// Reference-only registrations too weak to change the canvas zoom (`WEAK_ZOOM_MIN_SCORE`).
    ignored: u32,
}

/// A measured V1 transform (for the model log, `--v1-log`): when, how, from how many diamonds.
#[derive(Clone, Debug)]
pub struct V1Measure {
    pub at: Instant,
    pub transform: MapTransform,
    /// "diamonds" (followed while moving) or the registration method.
    pub source: String,
    pub pairs: usize,
}

/// A marker being dragged on V1.
struct MarkerDrag {
    label: String,
    /// Its marker point relative to the cursor when the button went down (frame px).
    grab: (f64, f64),
    /// Where and when the button went down (frame px).
    pressed: (f64, f64),
    pressed_at: Instant,
    /// Where its diamond was read in the latest frame (frame px).
    seen: Option<(f64, f64)>,
    /// The book saw it move.
    moved: bool,
    /// When and where (screen px) the button came up, and reads in a row its diamond has stood
    /// still since.
    released: Option<Instant>,
    released_at: Option<(i32, i32)>,
    still: u32,
    /// Per read: how far the diamond was from the cursor plus the grab offset (px).
    trail_px: Vec<f64>,
    /// Whether the game picked the marker up.
    check: DragCheck,
}

/// Whether the game took a press for a marker drag, from V1's marker hint: translucent while it
/// drags a marker, opaque when nothing was picked up. Reads count once the cursor has passed the
/// drag threshold, from frames captured after that, with the cursor on the map (off it the hint is
/// translucent anyway).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct DragCheck {
    /// When the cursor was first seen past the drag threshold.
    passed_at: Option<Instant>,
    /// The hint read translucent once: the game has the marker.
    taken: bool,
    /// Opaque reads in a row.
    opaque: u32,
}

impl DragCheck {
    /// One read: the cursor's distance from the press (interface px), whether it is on the map, when
    /// the frame was captured and the hint's reading. True once the game has not picked the marker up.
    fn read(&mut self, moved_ui_px: f64, on_map: bool, captured: Option<Instant>, dimmed: Option<bool>, now: Instant) -> bool {
        if self.taken {
            return false;
        }
        if self.passed_at.is_none() && moved_ui_px > DRAG_START_UI_PX {
            self.passed_at = Some(now);
        }
        let after = self.passed_at.zip(captured).is_some_and(|(passed, captured)| captured >= passed);
        match dimmed {
            Some(true) => self.taken = true,
            Some(false) if after && on_map => self.opaque += 1,
            _ => self.opaque = 0,
        }
        self.opaque >= DRAG_NOT_TAKEN_READS
    }
}

#[derive(Clone, Copy, Debug)]
struct Offset {
    dx: f64,
    dy: f64,
    /// The transform it was measured on (left, top, zoom, origin).
    on: (f64, f64, f64, f64, f64),
}

fn transform_key(t: &MapTransform) -> (f64, f64, f64, f64, f64) {
    (t.left, t.top, t.zoom, t.origin.0, t.origin.1)
}

/// One motion's checks, printed when V1 settles.
#[derive(Default)]
struct TrackStats {
    frames: u32,
    fitted: u32,
    micros: u128,
    rebases: u32,
}

/// Loads the library into `slot` from the references in the cache (the ones it lacks are returned,
/// to be downloaded); each map keeps only its identification thumbnail and objective table. A
/// thumbnail is read from its saved copy when that was made from the same reference file; the
/// library is published with those, and the missing ones (first run, a reference that changed)
/// are made afterwards and filled in. Making all 25 takes 2.6 s of one core (the HUD's start-up
/// CPU peak): with `pace` each is followed by a rest of
/// `PACE_REST` times its time, so the thread stays under `1 / (1 + PACE_REST)` of a core. Maps
/// whose thumbnail is not made yet are found by their objective layout alone.
/// Serializes the scan-and-publish phase of `load_library` so concurrent download threads never
/// publish out of order, and tags each published library with a monotonic generation.
static LIBRARY_BUILD: Mutex<()> = Mutex::new(());
static LIBRARY_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn load_library(slot: &Mutex<Option<Library>>, pace: bool) -> Vec<&'static MapInfo> {
    let started = Instant::now();
    let (absent, to_make, generation) = {
        let _build = LIBRARY_BUILD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut absent = Vec::new();
        let mut maps = Vec::new();
        let mut identifier = MapIdentifier::new(&[]);
        let mut absent_identifier = MapIdentifier::new(&[]);
        let layout_of = |info: &MapInfo| -> Vec<Objective> {
            mtc_maps::objectives(&info.id).iter().map(|o| Objective { letter: o.letter.chars().next().expect("letter"), u: o.u, v: o.v }).collect()
        };
        let mut to_make: Vec<(usize, &'static MapInfo, u64)> = Vec::new();
        let mut keys = Vec::new();
        for info in mtc_maps::all() {
            let key = match std::fs::read(mtc_maps::reference_path(info)) {
                Ok(bytes) => mtc_maps::content_hash(&bytes),
                Err(_) => {
                    absent_identifier.push_thumbnail(None, &layout_of(info));
                    absent.push(info);
                    continue;
                }
            };
            let saved = std::fs::read(mtc_maps::thumbnail_path(info)).ok().and_then(|bytes| Thumbnail::from_bytes(&bytes, key));
            if saved.is_none() {
                to_make.push((maps.len(), info, key));
            }
            identifier.push_thumbnail(saved, &layout_of(info));
            maps.push(info);
            keys.push(key);
        }
        let count = maps.len();
        let generation = LIBRARY_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        *slot.lock().expect("library lock") = Some(Library { generation, maps, identifier, absent_maps: absent.clone(), absent: absent_identifier, keys, thumbnails_dropped: false, thumbnail_reloads: 0 });
        log::info!("Map library ready: {count} maps ({} thumbnails from the cache, {:.2} s)", count - to_make.len(), started.elapsed().as_secs_f64());
        (absent, to_make, generation)
    };
    if to_make.is_empty() {
        return absent;
    }
    let making = Instant::now();
    for (index, info, key) in &to_make {
        let t = Instant::now();
        let thumbnail = match mtc_maps::load_reference(info) {
            Ok(img) => Thumbnail::of(&MapReference::from_rgba(&info.id, info.size_m(), img.width, img.height, &img.data)),
            Err(e) => {
                log::warn!("Map picture unreadable {}: {e}", info.id);
                continue;
            }
        };
        if let Err(e) = std::fs::write(mtc_maps::thumbnail_path(info), thumbnail.to_bytes(*key)) {
            log::warn!("Thumbnail could not be saved {}: {e}", info.id);
        }
        if let Some(library) = slot.lock().expect("library lock").as_mut()
            && library.generation == generation
        {
            library.identifier.set_thumbnail(*index, thumbnail);
        }
        if pace {
            std::thread::sleep(t.elapsed().mul_f64(PACE_REST));
        }
    }
    log::info!("Made {} missing thumbnails ({:.1} s), saved to the cache", to_make.len(), making.elapsed().as_secs_f64());
    absent
}

/// Map pictures downloaded at once in the background (`mtc_maps::download_as`): one by one a slow
/// connection held the rest back for minutes; eight connections at once left a 12 KB/s connection
/// finishing none in seven minutes.
const PARALLEL_DOWNLOADS: usize = 2;

/// Downloads the pictures the cache lacks or has an older one of (`absent`,
/// `mtc_maps::pictures_wanted`) in the background, `PARALLEL_DOWNLOADS` at a time in their order,
/// and makes the library again each time one arrives, so a map is recognised as soon as its picture
/// is in. What could not be downloaded is returned.
fn download_into(slot: &Mutex<Option<Library>>, absent: Vec<&'static MapInfo>) -> Vec<&'static MapInfo> {
    if absent.is_empty() {
        return absent;
    }
    let total = absent.len();
    log::info!("Map pictures: {total} to download ({} in rotation)", absent.iter().filter(|m| m.in_rotation).count());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut failed = Vec::new();
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL_DOWNLOADS.min(total) {
            let (tx, absent, next) = (tx.clone(), &absent, &next);
            scope.spawn(move || {
                while let Some(&info) = absent.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let _ = tx.send((info, mtc_maps::ensure_reference(info, false)));
                }
            });
        }
        drop(tx);
        let mut arrived = 0;
        for (info, result) in rx {
            match result {
                Ok(_) if mtc_maps::reference_path(info).is_file() => {
                    arrived += 1;
                    log::info!("  downloaded {} ({arrived}/{total}), rebuilding the map library", info.id);
                    load_library(slot, true);
                }
                Ok(_) => failed.push(info),
                Err(e) => {
                    log::warn!("  {} could not be downloaded: {e}", info.id);
                    failed.push(info);
                }
            }
        }
    });
    failed
}

/// The live reference library, loaded on a thread once per run: a capture started again (after
/// the game window came back, or a start that failed) shares it instead of downloading over.
static LIVE_LIBRARY: std::sync::OnceLock<Arc<Mutex<Option<Library>>>> = std::sync::OnceLock::new();

fn live_library() -> Arc<Mutex<Option<Library>>> {
    LIVE_LIBRARY.get_or_init(|| {
        let library = Arc::new(Mutex::new(None));
        let slot = library.clone();
        let load = move || {
            // The maps in the cache are usable at once; the rest join as they download.
            load_library(&slot, true);
            let (primary, retired) = mtc_maps::pictures_wanted_split();
            mtc_maps::note_missing(mtc_maps::Kind::Picture, primary.len() as u32);
            let failed = download_into(&slot, primary);
            // Primary maps (active rotation and self-hosted maps) are retried in the background
            // until all are in.
            retry_references(&slot, failed);
            // Retired maps served only by the upstream map service are probed at most once per run
            // after primary maps succeed, stopping immediately on the first failure or heavy stall.
            download_retired_once(&slot, retired);
        };
        std::thread::Builder::new().name("map-library".into()).spawn(load).expect("map library thread");
        library
    })
    .clone()
}

/// Primary map pictures that could not be downloaded, tried again (`retry::delay`) until all are
/// in; the library is made again whenever one arrives.
fn retry_references(slot: &Mutex<Option<Library>>, absent: Vec<&'static MapInfo>) {
    retry_until_in(
        absent,
        crate::retry::delay,
        |info| mtc_maps::ensure_reference(info, false).is_ok() && mtc_maps::reference_path(info).is_file(),
        || {
            load_library(slot, true);
            mtc_maps::pictures_wanted_split().0
        },
    );
}

/// Maximum read stalls accepted on a single retired-map download before stopping the rest of the
/// retired queue for this run.
const RETIRED_MAX_STALLS: u32 = 3;

/// Tries to download retired (off-rotation) map pictures once in sequence, stopping immediately if
/// a fetch fails or stalls heavily so unreachable upstream servers never loop in the background.
fn download_retired_once(slot: &Mutex<Option<Library>>, retired: Vec<&'static MapInfo>) {
    if retired.is_empty() {
        return;
    }
    let total = retired.len();
    log::info!("Map pictures: probing {total} retired maps (once, stopping on first failure)");
    let arrived = try_retired_until_stop(
        &retired,
        |&info| {
            if mtc_maps::reference_path(info).is_file() {
                return RetiredStep::AlreadyPresent;
            }
            mtc_maps::note_missing(mtc_maps::Kind::Picture, 1);
            let stalls_before = mtc_maps::thread_stalls();
            match mtc_maps::ensure_reference(info, false) {
                Ok(true) if mtc_maps::reference_path(info).is_file() => {
                    let stalls = mtc_maps::thread_stalls().saturating_sub(stalls_before);
                    if stalls >= RETIRED_MAX_STALLS {
                        log::info!("  downloaded retired {} after {stalls} stalls; skipping remaining retired maps this run", info.id);
                        RetiredStep::ArrivedThenStop
                    } else {
                        RetiredStep::Arrived
                    }
                }
                Ok(false) if mtc_maps::reference_path(info).is_file() => RetiredStep::AlreadyPresent,
                Ok(_) => {
                    log::info!("  retired {} missing after download; skipping remaining retired maps this run", info.id);
                    RetiredStep::FailedStop
                }
                Err(e) => {
                    log::info!("  retired {} could not be downloaded ({e}); skipping remaining retired maps this run", info.id);
                    RetiredStep::FailedStop
                }
            }
        },
        || {
            load_library(slot, true);
        },
    );
    if arrived > 0 {
        log::info!("Map pictures: downloaded {arrived}/{total} retired maps");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetiredStep {
    AlreadyPresent,
    Arrived,
    ArrivedThenStop,
    FailedStop,
}

fn try_retired_until_stop<T>(items: &[T], mut fetch: impl FnMut(&T) -> RetiredStep, mut rebuild: impl FnMut()) -> usize {
    let mut arrived = 0;
    for item in items {
        match fetch(item) {
            RetiredStep::AlreadyPresent => {}
            RetiredStep::Arrived => {
                arrived += 1;
                rebuild();
            }
            RetiredStep::ArrivedThenStop => {
                arrived += 1;
                rebuild();
                break;
            }
            RetiredStep::FailedStop => break,
        }
    }
    arrived
}

/// The map found on screen by its objective layout whose picture is not in yet: downloaded at once
/// and urgently (the other pictures wait), tried again soon while it stays on screen.
struct Wanted {
    map: &'static MapInfo,
    running: bool,
    attempts: usize,
    next: Instant,
}

static WANTED: Mutex<Option<Wanted>> = Mutex::new(None);

/// Downloads the picture of `map`, found on screen before its picture is in, ahead of the rest
/// (live only), and makes the library again once it is in.
fn want_picture(map: &'static MapInfo) {
    let Some(slot) = LIVE_LIBRARY.get().cloned() else { return };
    let mut wanted = WANTED.lock().expect("wanted lock");
    let attempts = match wanted.as_ref() {
        Some(w) if w.map.id == map.id && (w.running || Instant::now() < w.next) => return,
        Some(w) if w.map.id == map.id => w.attempts,
        _ => 0,
    };
    *wanted = Some(Wanted { map, running: true, attempts, next: Instant::now() });
    drop(wanted);
    log::info!("Map pictures: {} is on screen (by its objective layout) without its picture: downloading it first", map.name);
    let fetch = move || {
        let result = mtc_maps::ensure_reference(map, true);
        if let Some(w) = WANTED.lock().expect("wanted lock").as_mut().filter(|w| w.map.id == map.id) {
            w.running = false;
            if result.is_err() {
                w.next = Instant::now() + crate::retry::delay(w.attempts);
                w.attempts += 1;
            }
        }
        match result {
            Ok(_) if mtc_maps::reference_path(map).is_file() => {
                log::info!("Map pictures: downloaded {}, rebuilding the map library", map.name);
                load_library(&slot, true);
            }
            Ok(_) => {}
            Err(e) => log::warn!("Map pictures: {} could not be downloaded ({e}), trying again while it is on screen", map.name),
        }
    };
    if std::thread::Builder::new().name("map-picture-now".into()).spawn(fetch).is_err() {
        WANTED.lock().expect("wanted lock").take();
    }
}

/// Tries to `fetch` what is `absent` after each `delay` until nothing is; when anything arrived,
/// `rebuild` makes the library again and says what is still absent.
fn retry_until_in<T: Copy>(mut absent: Vec<T>, delay: impl Fn(usize) -> Duration, fetch: impl Fn(T) -> bool, mut rebuild: impl FnMut() -> Vec<T>) {
    let mut attempt = 0;
    while !absent.is_empty() {
        std::thread::sleep(delay(attempt));
        attempt += 1;
        let arrived = absent.iter().filter(|&&item| fetch(item)).count();
        if arrived > 0 {
            log::info!("Map pictures: retry {attempt} downloaded {arrived}, rebuilding the map library");
            absent = rebuild();
        } else {
            log::info!("Map pictures: retry {attempt}, {} still not downloaded, next try in {} s", absent.len(), delay(attempt).as_secs());
        }
    }
}

/// The last arrow sighting a clipped arrow's fit searches from, at most this old.
const ARROW_SEED_MAX_AGE: Duration = Duration::from_secs(3);

/// After making a thumbnail, rest this many times as long (flattens the start-up CPU peak).
const PACE_REST: f64 = 1.5;

fn view_index(view: MapView) -> usize {
    match view {
        MapView::Full => 0,
        MapView::Scope => 1,
        MapView::Mini => 2,
    }
}

pub(crate) fn view_name(view: MapView) -> &'static str {
    match view {
        MapView::Full => "V1",
        MapView::Scope => "V2",
        MapView::Mini => "V3",
    }
}

/// The marker labels' physical font size on screen (px): text size 16 scaled by the map's UIScale
/// (truncated to whole logical px), then by the display scaling (truncated to whole physical px).
fn marker_label_px(layout: mtc_vision::layout::UiLayout) -> f32 {
    ((16.0 * layout.game().map_scale()).floor() * layout.d()).floor() as f32
}

/// Renders exact-size Titillium Web SemiBold marker labels for `placement` on the CPU and teaches
/// both the full-map and scope-map marker readers their configuration-specific templates. Returns
/// `(full_count, scope_count)`.
fn learn_marker_templates(placement: &mtc_vision::layout::Placement, full: &mut MarkerReader, scope: &mut MarkerReader) -> (usize, usize) {
    let started = Instant::now();
    let text_px = marker_label_px(placement.layout);
    let unit_px = placement.layout.game().map_scale() * placement.layout.d();
    match mtc_overlay::render_marker_labels(text_px, unit_px) {
        Ok(rendered) => {
            let labels: Vec<DrawnLabel> = rendered
                .into_iter()
                .map(|d| DrawnLabel { text: d.text, width: d.width, height: d.height, rgba: d.rgba, point: d.point })
                .collect();
            let n_full = full.learn_labels_for(placement, MapView::Full, &labels);
            let n_scope = scope.learn_labels_for(placement, MapView::Scope, &labels);
            log::debug!(
                "Marker label templates ({}x{}, {}%, {:.0} px): {} full, {} scope ({:.1} ms)",
                placement.layout.width,
                placement.layout.height,
                placement.layout.dpi * 100 / 96,
                text_px,
                n_full,
                n_scope,
                started.elapsed().as_secs_f64() * 1000.0
            );
            (n_full, n_scope)
        }
        Err(e) => {
            log::warn!("Marker label templates could not be rendered for {}x{}: {e}", placement.layout.width, placement.layout.height);
            (0, 0)
        }
    }
}

impl MapPipeline {
    /// The display configuration the views come mapped from: each view's map
    /// icons at `Placement::map_icon_scale` (1 at the reference; from the containers found on
    /// screen once they are).
    pub fn set_placement(&mut self, placement: &mtc_vision::layout::Placement) {
        self.elsewhere = !placement.is_reference();
        self.book.set_clear_all(placement.clear_all());
        let ui_px = f64::from(placement.layout.dpi) / 96.0 / placement.map_similarity(MapView::Full).s;
        self.canvas.set_ui_px(ui_px);
        self.book.set_marker_unit(ui_px * placement.layout.game().map_scale());
        if std::mem::replace(&mut self.layout, placement.layout) != placement.layout {
            self.reset_view("the window changed size");
        }
        let scales = MapView::ALL.map(|v| placement.map_icon_scale(v));
        let objective_scales = MapView::ALL.map(|v| mtc_vision::map::objectives::objective_icon_scale(placement, v));
        self.grid_label_k = if placement.is_reference() {
            1.0
        } else {
            placement.layout.grid_label_px() / mtc_vision::layout::UiLayout::REFERENCE.grid_label_px() / placement.map_similarity(MapView::Full).s
        };
        let want_templates = (!placement.is_reference()).then_some((placement.layout, [scales[0], scales[1]]));
        if scales != self.icon_scales || objective_scales != self.objective_scales || want_templates != self.marker_templates {
            self.icon_scales = scales;
            self.objective_scales = objective_scales;
            self.markers = MarkerReader::with_icon_scale(scales[0]).with_objective_scale(objective_scales[0]);
            self.markers_scope = MarkerReader::with_icon_scale(scales[1]).with_objective_scale(objective_scales[1]);
            if !placement.is_reference() {
                learn_marker_templates(placement, &mut self.markers, &mut self.markers_scope);
            }
            self.marker_templates = want_templates;
            self.book.set_objective_scales(objective_scales);
        }
    }

    fn icon_scale(&self, view: MapView) -> f64 {
        self.icon_scales[MapView::ALL.iter().position(|&v| v == view).unwrap_or(0)]
    }

    fn objective_scale(&self, view: MapView) -> f64 {
        self.objective_scales[MapView::ALL.iter().position(|&v| v == view).unwrap_or(0)]
    }

    /// `background`: the run's reference library, loaded once on a thread (live), or one loaded
    /// right away (replay).
    pub fn new(background: bool) -> Self {
        let library = if background {
            live_library()
        } else {
            let library = Arc::new(Mutex::new(None));
            let absent = load_library(&library, false);
            download_into(&library, absent);
            library
        };
        let library_for_ident = library.clone();
        Self {
            markers: MarkerReader::new(),
            markers_scope: MarkerReader::new(),
            marker_templates: None,
            icon_scales: [1.0; 3],
            elsewhere: false,
            objective_scales: [1.0; 3],
            grid_label_k: 1.0,
            library,
            vote: MapVote::default(),
            vote_generation: 0,
            current: None,
            held: false,
            view_seen: None,
            held_told: None,
            unknown: None,
            book: TargetBook::default(),
            last_read: [None; 3],
            last_drag_full_ms: None,
            last_check: None,
            last_attempt: None,
            signature: Vec::new(),
            opaque_mask: None,
            full_transform: None,
            full_at: None,
            view_epoch: 0,
            view_dirty: true,
            last_reg_epoch: 0,
            last_reg_sent: None,
            offsets: [None; 3],
            track_stats: TrackStats::default(),
            gun: None,
            reported_gun: None,
            on_screen: None,
            last_motion: None,
            last_wheel: None,
            rebase_streak: 0,
            rebases_total: 0,
            frame_delay_ms: FRAME_DELAY_MS,
            delay_votes: std::collections::VecDeque::new(),
            marker_drag: None,
            last_measure: None,
            marker_sample: None,
            last_arrow: None,
            canvas: V1Canvas::default(),
            canvas_stats: CanvasStats::default(),
            pending_zoom: None,
            full_gone_since: None,
            foreground: true,
            layout: mtc_vision::layout::UiLayout::REFERENCE,
            reset_from: None,
            last_full_input: None,
            lap_totals: Vec::new(),
            opening: 0,
            game_ref: None,
            replay_base: None,
            now_ms: 0,
            reference_generation: 0,
            last_unzoomed: None,
            arrow_fit: Worker::new(background, "arrow-fit", |(blobs, seed): (Vec<ClippedBlob>, Option<((f64, f64), f64)>)| {
                blobs.iter().filter_map(|b| fit_clipped_blob_near(b, seed)).max_by(|a, b| a.shape.total_cmp(&b.shape))
            }),
            arrow_fit_on: None,
            ident: {
                let library = library_for_ident;
                Worker::new(background, "map-ident", move |job: IdentJob| {
                    let (outcome, letters, waiting, generation) = identify_job(&library, &job);
                    IdentResult { view: job.view, now_ms: job.now_ms, outcome, generation, letters, waiting }
                })
            },
            register: {
                let mut current = None;
                Worker::new(background, "v1-register", move |job: RegisterJob| register_job(&mut current, job))
            },
            fresh_registration: false,
            last_method: None,
            last_score: 0.0,
            forced: false,
            no_reference: false,
            debug_chosen: false,
            debug_dropped: false,
            impacts: ImpactTracker::default(),
            new_impacts: Vec::new(),
            expected: Vec::new(),
            swarms: SwarmWatch::default(),
            under_all: false,
            last_mini: None,
        }
    }

    /// The shot log's landings to come: until the next call, the views showing the
    /// landing are read every `WATCH_INTERVAL_MS`, and an X is looked for under the objective
    /// icons near each landing.
    pub fn expect_impacts(&mut self, expected: Vec<ExpectedImpact>) {
        self.expected = expected;
    }

    /// The shot log's cluster shells on their way: while their bomblets are due, the views
    /// showing them are read every `WATCH_INTERVAL_MS` and the yellow turning up is tallied.
    pub fn expect_swarms(&mut self, specs: &[SwarmSpec]) {
        self.swarms.expect(specs);
    }

    /// What the views showed of the cluster shells whose time is up, since the last call.
    pub fn take_swarms(&mut self) -> Vec<Swarm> {
        self.swarms.take_done()
    }

    /// Development: look for the X under every objective icon on every read.
    pub fn look_under_every_icon(&mut self) {
        self.under_all = true;
    }

    /// The objective whose icon on the minimap, as last read, hides an X landing at `map`
    /// (normalised map coordinates).
    pub fn objective_over(&self, map: (f64, f64)) -> Option<char> {
        let (t, info) = (self.last_mini?, self.current.as_ref()?.info);
        let (x, y) = t.to_frame(map.0, map.1);
        mtc_maps::objectives(&info.id).iter().find_map(|o| {
            let (ox, oy) = t.to_frame(o.u, o.v);
            ((x - ox).abs() + (y - oy).abs() <= UNDER_ICON_PX * self.objective_scale(MapView::Mini)).then(|| o.letter.chars().next()).flatten()
        })
    }

    /// A landing expected at `now_ms`.
    fn watching(&self, now_ms: u64) -> bool {
        self.expected.iter().any(|e| (e.from_ms..=e.until_ms).contains(&now_ms)) || self.swarms.due(now_ms)
    }

    /// The landings whose X may still show.
    pub fn impacts(&self) -> &[Impact] {
        self.impacts.active()
    }

    /// Landings first seen since the last call (for the shot log).
    pub fn take_new_impacts(&mut self) -> Vec<Impact> {
        std::mem::take(&mut self.new_impacts)
    }

    /// Development (`--map <id>`): `info` is the map, without identifying it (the debug map, which
    /// is in no library, or a library map to skip the wait). A map outside the configuration has no
    /// reference picture: V1 is then placed by the input alone, from 1× when first seen.
    pub fn force_map(&mut self, info: &'static MapInfo) {
        self.set_current(info);
        self.forced = true;
        self.no_reference = mtc_maps::by_id(&info.id).is_none() || (!mtc_maps::reference_path(info).is_file() && mtc_maps::load_game_reference(info).is_none());
        log::info!("Map: {} (given on the command line{})", info.name, if self.no_reference { "; no reference picture: the full map is tracked from the input and must be at 1x when the HUD opens" } else { "" });
    }

    /// The debug map chosen in the settings (`on`) or not: the map while nothing else is identified
    /// (it is in no library: flat ground, the full map tracked from the input from 1x); the minimap
    /// is still identified, and a real map found takes over.
    pub fn choose_debug_map(&mut self, on: bool) {
        if on == self.debug_chosen {
            return;
        }
        self.debug_chosen = on;
        let debug = mtc_maps::debug_map();
        if on {
            self.set_current(debug);
            self.no_reference = true;
            log::info!("Map: {} (chosen in the settings; the full map is tracked from the input and must be at 1x when the HUD opens; a real map recognised takes over)", debug.name);
        } else if self.current.as_ref().is_some_and(|c| c.info.id == debug.id) {
            self.current = None;
            self.game_ref = None;
            self.no_reference = false;
            self.clear_map_state();
            log::info!("Map: identified from the screen again (the debug map no longer chosen)");
        }
    }

    /// A real map was identified over the debug map chosen in the settings, since the last call.
    pub fn take_debug_dropped(&mut self) -> bool {
        std::mem::take(&mut self.debug_dropped)
    }

    /// The V1 canvas (for the model log).
    pub fn canvas(&self) -> Option<MapTransform> {
        self.canvas.transform()
    }

    /// The canvas against the diamonds of a moving frame: where it puts each paired marker
    /// against where its diamond is (what the marks would be drawn off by).
    /// Returns the delay that fits best (index into `CANVAS_DELAYS_MS`) and its miss (px).
    fn compare_canvas_moving(&mut self, pairs: &[((f64, f64), (f64, f64))], at: Instant) -> Option<(usize, f64)> {
        if self.canvas.transform().is_none() || pairs.is_empty() {
            return None;
        }
        let diffs = CANVAS_DELAYS_MS.map(|ms| {
            let then = at.checked_sub(std::time::Duration::from_millis(ms)).unwrap_or(at);
            self.canvas.at(then).map_or(f64::NAN, |c| {
                let mut misses: Vec<f64> = pairs
                    .iter()
                    .map(|(m, f)| {
                        let (x, y) = c.to_frame(m.0, m.1);
                        (x - f.0).hypot(y - f.1)
                    })
                    .collect();
                median(&mut misses)
            })
        });
        self.canvas_stats.moving.push(diffs);
        // A frame of a drag fast enough to tell the delays apart votes for its best one.
        let finite: Vec<(usize, f64)> = diffs.iter().copied().enumerate().filter(|(_, d)| d.is_finite()).collect();
        let best = finite.iter().min_by(|a, b| a.1.total_cmp(&b.1));
        let worst = finite.iter().map(|&(_, d)| d).fold(f64::NAN, f64::max);
        let fit = best.copied();
        if let Some(&(k, d)) = best
            && worst - d >= FRAME_DELAY_SPREAD_PX
        {
            // Between the grid's steps: the vertex of the parabola through the best and its
            // neighbours.
            let step = (CANVAS_DELAYS_MS[1] - CANVAS_DELAYS_MS[0]) as f64;
            let mut vote = CANVAS_DELAYS_MS[k] as f64;
            if k > 0 && k + 1 < diffs.len() && diffs[k - 1].is_finite() && diffs[k + 1].is_finite() {
                let (a, b, c) = (diffs[k - 1], d, diffs[k + 1]);
                let curve = a - 2.0 * b + c;
                if curve > 1e-9 {
                    vote += step * ((a - c) / (2.0 * curve)).clamp(-0.5, 0.5);
                }
            }
            self.delay_votes.push_back(vote);
            while self.delay_votes.len() > FRAME_DELAY_VOTES {
                self.delay_votes.pop_front();
            }
            let mut votes: Vec<f64> = self.delay_votes.iter().copied().collect();
            votes.sort_by(f64::total_cmp);
            self.frame_delay_ms = votes[votes.len() / 2];
        }
        fit
    }

    /// How long before a moving frame's arrival the canvas was as the frame shows it.
    fn frame_delay(&self) -> std::time::Duration {
        std::time::Duration::from_secs_f64(self.frame_delay_ms / 1000.0)
    }

    /// A registration against the canvas at rest: a clear disagreement (or no canvas yet) puts
    /// the canvas where recognition says, except that a reference-only read (`weak`) at another
    /// zoom waits for the next fresh registration to agree (`pending_zoom`, the frame left
    /// unread meanwhile). False: the frame shows V1 as it was before the game set it back.
    fn compare_canvas(&mut self, measured: &MapTransform, weak: bool, at: Instant) -> bool {
        let Some(now) = self.canvas.transform() else {
            self.canvas.correct(*measured, at);
            self.pending_zoom = None;
            return true;
        };
        if let Some((_, from)) = self.reset_from.filter(|(t, _)| at.saturating_duration_since(*t) < RESET_STALE)
            && (from.zoom - measured.zoom).abs() < 1e-6
            && difference_px(measured, &from) <= CANVAS_TOLERANCE_PX
        {
            return false;
        }
        self.reset_from = None;
        let d = difference_px(measured, &now);
        self.canvas_stats.rest.push(d);
        if d <= CANVAS_TOLERANCE_PX || self.canvas.panning() {
            self.pending_zoom = None;
            return true;
        }
        if weak && (measured.zoom - now.zoom).abs() > 1e-6 {
            let confirmed = self.pending_zoom.is_some_and(|p| (p.zoom - measured.zoom).abs() < 1e-6 && difference_px(&p, measured) <= CANVAS_TOLERANCE_PX);
            if !confirmed {
                log::info!("V1 registration {:.1}x disagrees with the canvas {:.1}x: this frame is skipped until the next registration confirms", measured.zoom, now.zoom);
                self.pending_zoom = Some(*measured);
                self.canvas_stats.held += 1;
                return true;
            }
        }
        self.pending_zoom = None;
        self.canvas.correct(*measured, at);
        self.canvas_stats.corrections += 1;
        self.canvas_stats.largest_correction = self.canvas_stats.largest_correction.max(d);
        true
    }

    fn report_canvas(&mut self) {
        let s = std::mem::take(&mut self.canvas_stats);
        if s.moving.is_empty() && s.rest.is_empty() {
            return;
        }
        let mut line = String::from("Canvas check: ");
        if !s.moving.is_empty() {
            let column = |k: usize| {
                let mut v: Vec<f64> = s.moving.iter().map(|d| d[k]).filter(|d| d.is_finite()).collect();
                let max = v.iter().fold(0.0f64, |a, &b| a.max(b));
                (if v.is_empty() { f64::NAN } else { median(&mut v) }, max)
            };
            let (best, (med, max)) = (0..CANVAS_DELAYS_MS.len()).map(|k| (k, column(k))).min_by(|a, b| a.1.0.total_cmp(&b.1.0)).expect("delays");
            let at_zero = column(0).0;
            line += &format!(
                "moving {} frames, at {} ms latency off by median {med:.1} px, max {max:.0} px (without latency median {at_zero:.1} px); ",
                s.moving.len(),
                CANVAS_DELAYS_MS[best]
            );
        }
        if !s.rest.is_empty() {
            let mut rest = s.rest.clone();
            let max = rest.iter().fold(0.0f64, |a, &b| a.max(b));
            line += &format!("still {} times off by median {:.1} px, max {max:.0} px; ", rest.len(), median(&mut rest));
        }
        line += &format!("the picture follows the input of {:.0} ms before; {} corrections", self.frame_delay_ms, s.corrections);
        if s.ignored > 0 {
            line += &format!(", {} untrusted reference registrations (read by the canvas)", s.ignored);
        }
        if s.held > 0 {
            line += &format!(", {} unconfirmed zooms held back", s.held);
        }
        if s.corrections > 0 {
            line += &format!(" (max {:.0} px)", s.largest_correction);
        }
        log::info!("{line}");
    }

    /// The latest arrow sighting: the arrow, its view, the view's zoom and when.
    pub fn last_arrow(&self) -> Option<&(ArrowSighting, MapView, f64, Instant)> {
        self.last_arrow.as_ref()
    }

    /// The latest V1 measurement (registration or diamonds).
    pub fn last_measure(&self) -> Option<&V1Measure> {
        self.last_measure.as_ref()
    }

    /// The newest dragged-marker sample not taken yet (cursor, diamond, transform).
    pub fn take_marker_sample(&mut self) -> Option<((f64, f64), (f64, f64), MapTransform)> {
        self.marker_sample.take()
    }

    /// How many times the canvas was rebased on diamonds so far (a change since a drawing means
    /// the marks moved).
    pub fn canvas_rebases(&self) -> u64 {
        self.rebases_total
    }

    /// The moment the canvas drawn now shows: when its newest input was read. The overlay moves a
    /// dragged map's marks by the cursor's travel since this moment (`mtc_overlay::PanFollow`);
    /// stamped later (when the marks were made, a few ms on) the marks fell behind by the cursor's
    /// travel in between.
    pub fn drawn_at(&self) -> Instant {
        self.canvas.latest_at().unwrap_or_else(|| self.now())
    }

    /// The V1 canvas as drawn now (at `drawn_at`).
    pub fn drawn(&self) -> Option<MapTransform> {
        self.canvas.at(self.drawn_at()).or(self.canvas.transform())
    }

    /// The V1 canvas state for overlay wheel-zoom follow: newest input timestamp, un-nudged
    /// transform, and the current frame-px nudge applied to it.
    pub fn v1_zoom_state(&self) -> Option<(Instant, MapTransform, (f64, f64))> {
        if self.on_screen != Some(MapView::Full) || !self.scale_known() {
            return None;
        }
        let at = self.drawn_at();
        let raw = self.canvas.at(at).or(self.canvas.transform())?;
        let nudge = match self.offsets[view_index(MapView::Full)] {
            Some(o) if o.on == transform_key(&raw) => (o.dx, o.dy),
            _ => (0.0, 0.0),
        };
        Some((at, raw, nudge))
    }

    /// While V1 is dragged: the moment the marks drawn now are placed for, how far (px: left, up,
    /// right, down) the map can still follow the cursor from there before it stops at its edge
    /// (the canvas origin stays within 0..1 − 1/zoom; a cursor move of d px moves it −d/scale),
    /// and where and when the button went down (frame px; the map waits for the cursor to pass a
    /// threshold from there, `mtc_vision::map::canvas::drag_start`).
    #[allow(clippy::type_complexity)]
    pub fn pan_follow(&self) -> Option<(Instant, (f32, f32, f32, f32), ((f64, f64), Instant))> {
        if self.on_screen != Some(MapView::Full) || !self.canvas.panning() {
            return None;
        }
        let at = self.drawn_at();
        let t = self.canvas.at(at)?;
        let max = (1.0 - 1.0 / t.zoom).max(0.0);
        let s = t.scale();
        let limits = (((t.origin.0 - max) * s) as f32, ((t.origin.1 - max) * s) as f32, (t.origin.0 * s) as f32, (t.origin.1 * s) as f32);
        Some((at, limits, self.canvas.pressed()?))
    }

    /// The left button went down on marker `label` with the cursor at `cursor` (frame px).
    pub fn begin_marker_drag(&mut self, label: &str, cursor: (f64, f64), at: Instant) {
        let Some(t) = self.v1_transform().filter(|_| self.on_screen == Some(MapView::Full)) else { return };
        let Some(target) = self.book.targets().iter().find(|t| t.label == label) else { return };
        let (x, y) = t.to_frame(target.map.0, target.map.1);
        self.marker_drag = Some(MarkerDrag {
            label: label.to_owned(),
            grab: (x - cursor.0, y - cursor.1),
            pressed: cursor,
            pressed_at: at,
            seen: None,
            moved: false,
            released: None,
            released_at: None,
            still: 0,
            trail_px: Vec::new(),
            check: DragCheck::default(),
        });
    }

    /// While a marker is dragged: the lattice the game puts it on (`MARKER_STEP_M`), as a lattice
    /// point (the map's centre, frame px) and the step (px).
    pub fn drag_snap(&self) -> Option<((f64, f64), f64)> {
        self.marker_drag.as_ref()?;
        let (t, map) = (self.v1_transform()?, self.map()?);
        let cells = map.size_studs * mtc_maps::METRES_PER_STUD / MARKER_STEP_M;
        Some((t.to_frame(0.5, 0.5), t.size * t.zoom / cells))
    }

    /// The button came up at `at` (screen px): the drag goes on until the marker settles.
    pub fn release_marker_drag(&mut self, at: (i32, i32)) {
        let now = self.now();
        if let Some(drag) = self.marker_drag.as_mut().filter(|d| d.released.is_none()) {
            drag.released = Some(now);
            drag.released_at = Some(at);
        }
    }

    /// The left button came up without crossing the drag threshold: drop an unmoved drag at once
    /// so a subsequent right click on the same marker is not blocked while waiting to settle.
    pub fn end_still_marker_drag(&mut self) {
        if self.marker_drag.as_ref().is_some_and(|d| !d.moved) {
            self.marker_drag = None;
        }
    }

    /// A V1 right click while the left button is not held: ends any post-release drag settle wait
    /// and matches the click against the current V1 transform right away so rapid clicks, quick
    /// zooms, or closing V1 immediately still carry the deletion forward.
    pub fn note_v1_right_click(&mut self, pos: (f64, f64), at_ms: u64) {
        if self.marker_drag.as_ref().is_some_and(|d| d.released.is_some()) {
            self.end_marker_drag();
        }
        if let Some(t) = self.v1_transform().filter(|_| self.on_screen == Some(MapView::Full)) {
            self.book.note_right_click(at_ms, pos, &t);
        }
    }

    /// A V1 left click released: if it landed on "Clear all", ends any post-release drag settle
    /// wait and records the clear click at once so closing V1 right away still confirms on V3.
    pub fn note_v1_left_click(&mut self, down: (f64, f64), up: (f64, f64), origin: (i32, i32), at_ms: u64) {
        if self.book.note_left_click(at_ms, down, up, origin)
            && self.marker_drag.as_ref().is_some_and(|d| d.released.is_some())
        {
            self.end_marker_drag();
        }
    }

    /// Ends a drag now (settled, or the game lost focus).
    pub fn end_marker_drag(&mut self) {
        let Some(mut drag) = self.marker_drag.take() else { return };
        if !drag.moved {
            return;
        }
        let trail = if drag.trail_px.is_empty() {
            String::new()
        } else {
            let max = drag.trail_px.iter().fold(0.0f64, |a, &b| a.max(b));
            format!(" ({} frames, the diamond on screen behind the cursor by median {:.0} px, max {max:.0} px)", drag.trail_px.len(), median(&mut drag.trail_px))
        };
        log::info!("Target {} moved{trail}", drag.label);
    }

    pub fn marker_dragging(&self) -> bool {
        self.marker_drag.is_some()
    }

    /// V1 is moving or a marker on it is being dragged: read every frame.
    pub fn v1_active(&self) -> bool {
        self.v1_moving() || self.marker_drag.is_some()
    }

    /// The marker being dragged: its label, the grab offset (px from the cursor to its marker
    /// point) and where the button came up (screen px).
    #[allow(clippy::type_complexity)]
    pub fn drag(&self) -> Option<(&str, (f64, f64), Option<(i32, i32)>, ((f64, f64), Instant))> {
        let d = self.marker_drag.as_ref()?;
        Some((d.label.as_str(), d.grab, d.released_at, (d.pressed, d.pressed_at)))
    }

    /// The V1 transform to draw with: the canvas as drawn now, nudged onto the diamonds (before
    /// the first registration placed the canvas: none).
    fn v1_transform(&self) -> Option<MapTransform> {
        self.drawn().or(self.full_transform).map(|t| self.nudged(MapView::Full, t))
    }

    /// `t` moved by the view's nudge measured on it.
    fn nudged(&self, view: MapView, t: MapTransform) -> MapTransform {
        match self.offsets[view_index(view)] {
            Some(o) if o.on == transform_key(&t) => MapTransform { left: t.left + o.dx, top: t.top + o.dy, ..t },
            _ => t,
        }
    }

    /// Whether the map scale on screen is known (the blast circles wait for it): V1's comes from
    /// the canvas, whose zoom follows the notches exactly.
    pub fn scale_known(&self) -> bool {
        self.on_screen != Some(MapView::Full) || self.canvas.transform().is_some()
    }

    /// V1 is moving by input (a pan, or a notch less than `SETTLE` ago).
    pub fn v1_moving(&self) -> bool {
        self.canvas.panning() || self.last_motion.is_some_and(|at| self.now().saturating_duration_since(at) < SETTLE)
    }

    /// Adds `ms` to step `step` of view `view` in the per-report totals (`take_laps`).
    fn add_lap(&mut self, view: &'static str, step: &'static str, ms: f64) {
        match self.lap_totals.iter_mut().find(|l| l.0 == view && l.1 == step) {
            Some(l) => {
                l.2 += ms;
                l.3 += 1;
            }
            None => self.lap_totals.push((view, step, ms, 1)),
        }
    }

    /// Whether the identification thumbnails are dropped and how often they were read back
    /// (`None` while the library is loading or busy).
    pub fn thumbnail_state(&self) -> Option<(bool, u32)> {
        self.library.try_lock().ok()?.as_ref().map(|l| (l.thumbnails_dropped, l.thumbnail_reloads))
    }

    /// The map work since the last call by view and step: (view, step, ms in all, calls), for the
    /// stats report (every map step's share, not only those of slow frames).
    pub fn take_laps(&mut self) -> Vec<(&'static str, &'static str, f64, u32)> {
        std::mem::take(&mut self.lap_totals)
    }

    /// A click, a drag or the wheel over V1 at `now_ms` (monotonic): V1 is read at the full rate
    /// for a while (a marker placed or deleted shows at once).
    pub fn note_input(&mut self, now_ms: u64) {
        self.last_full_input = Some(now_ms);
    }

    /// Marks the V1 view changed by input or a window reset so the next registration confirms it
    /// and any in-flight registration from before is ignored.
    fn bump_view_epoch(&mut self) {
        self.view_epoch = self.view_epoch.wrapping_add(1);
        self.view_dirty = true;
    }

    /// Wheel notches with the cursor at `cursor` (frame px) over V1: the game zooms 0.2 per notch
    /// between 1 and 5 at once (no animation) and keeps the map point under the cursor in place.
    pub fn wheel(&mut self, notches: f32, cursor: (f64, f64), at: Instant) {
        if self.on_screen == Some(MapView::Full) {
            let before = self.canvas.transform();
            self.canvas.wheel(notches, cursor, at);
            let now = self.now();
            self.last_motion = Some(now);
            self.last_wheel = Some(now);
            if before.is_none() || self.canvas.transform() != before {
                self.bump_view_epoch();
            }
        }
    }

    /// The left button went down at `cursor` over V1, not on a marker: the map follows the cursor.
    pub fn begin_pan(&mut self, cursor: (f64, f64), at: Instant) {
        if self.on_screen == Some(MapView::Full) {
            self.canvas.press(cursor, false, at);
            if self.canvas.panning() {
                self.last_motion = Some(self.now());
            }
        }
    }

    /// The cursor during a pan (frame px).
    pub fn pan_to(&mut self, cursor: (f64, f64)) {
        let before = self.canvas.transform();
        let now = self.now();
        self.canvas.moved(cursor, now);
        if self.canvas.panning() {
            self.last_motion = Some(now);
            if self.canvas.transform() != before {
                self.bump_view_epoch();
            }
        }
    }

    pub fn end_pan(&mut self) {
        self.canvas.release();
    }

    /// The view on screen and where its map sits: fixed for V2/V3, the latest registration or
    /// following for V1 (none until it registered); nudged onto the game's diamonds.
    pub fn shown_transform(&self, origin: (i32, i32)) -> Option<MapTransform> {
        match self.on_screen? {
            MapView::Full => self.v1_transform(),
            view => Some(self.nudged(view, MapTransform::fixed(view, origin))),
        }
    }

    /// The identified map.
    /// Map views have shown for a while and none was recognised as a map (`UNRECOGNISED_AFTER_MS`),
    /// with the library and the pictures in: a debug map, or a map not in the library.
    pub fn unrecognised(&self) -> bool {
        self.current.is_none() && self.unknown.is_some_and(|(.., told)| told)
    }

    pub fn map(&self) -> Option<&'static MapInfo> {
        self.current.as_ref().map(|c| c.info)
    }

    /// The player's arrow as last seen.
    pub fn arrow(&self) -> Option<GunSighting> {
        self.gun.map(|(g, view, scale)| GunSighting { map: g.map, mounted: g.mounted, scale, clipped: g.clipped, view })
    }

    /// The remembered markers.
    pub fn targets(&self) -> &[Target] {
        self.book.targets()
    }

    /// The letter whose markers are the targets (the player's unless another member's was chosen).
    pub fn following(&self) -> char {
        self.book.series()
    }

    /// The player's letter, once a marker they placed showed it.
    pub fn own_letter(&self) -> Option<char> {
        self.book.own()
    }

    /// Each letter on the map with its number of markers (recent V1/V2 frames).
    pub fn letters_seen(&self) -> Vec<(char, u32)> {
        self.book.letters_seen()
    }

    /// The labelled markers of the latest V1/V2 frame, every letter's (label, map position).
    pub fn labelled(&self) -> &[(String, (f64, f64))] {
        self.book.labelled()
    }

    /// Follows another member's markers (or the player's own again): the targets followed now go,
    /// that letter's markers come in from the next V1/V2 frames.
    pub fn follow(&mut self, letter: char) {
        for e in self.book.follow(letter) {
            match e {
                TargetEvent::Removed(l) => log::info!("Target -{l}"),
                TargetEvent::Follow(c) => log::info!("Following {c}'s markers (chosen); the targets followed before are dropped"),
                _ => {}
            }
        }
    }

    /// Takes the map view on screen from the cues (at `now_ms`). V1 opened again shows the whole
    /// map: the game resets its zoom to 1× on closing, so the canvas does too, rather than drawing
    /// the marks at the old zoom until two registrations agree (a 1× read against a zoomed canvas
    /// is held for confirmation, `compare_canvas`).
    pub fn see(&mut self, cues: &ViewCues, now_ms: u64) {
        // A replay's input between frames is timed by the frame it comes with.
        self.now_ms = now_ms;
        let view = cues.primary();
        if view.is_some() || cues.scoped() {
            self.view_seen = Some(now_ms);
        } else if self.view_seen.is_none_or(|t| now_ms.saturating_sub(t) >= HOLD_WITHOUT_VIEW_MS) {
            self.unknown = None;
        }
        if view.is_none() && !cues.scoped() && self.held && self.view_seen.is_none_or(|t| now_ms.saturating_sub(t) >= HOLD_WITHOUT_VIEW_MS) {
            self.held = false;
            log::info!("Map: no map view for {} s, the map is checked afresh at the next view", HOLD_WITHOUT_VIEW_MS / 1000);
        }
        if view == Some(MapView::Full) {
            let reopened = self.full_gone_since.take().is_some_and(|t| now_ms.saturating_sub(t) >= REOPEN_GAP_MS);
            if reopened || self.on_screen != Some(MapView::Full) {
                // Just opened: read at the full rate for a while.
                self.last_full_input = Some(now_ms);
            }
            if reopened {
                self.opening += 1;
                self.canvas.release();
                self.end_marker_drag();
                self.last_wheel = None;
                self.last_motion = None;
                self.rebase_streak = 0;
            }
            if reopened && let Some(t) = self.canvas.transform().filter(|t| t.zoom > 1.0 + 1e-6 || t.origin != (0.0, 0.0)) {
                log::info!("V1 reopened: canvas reset from {:.1}x to 1.0x", t.zoom);
                let now = self.now();
                self.canvas.correct(MapTransform { zoom: 1.0, origin: (0.0, 0.0), ..t }, now);
                self.pending_zoom = None;
                self.bump_view_epoch();
            } else if reopened && self.full_transform.is_none_or(|t| t.zoom > 1.0 + 1e-6 || t.origin != (0.0, 0.0)) {
                self.bump_view_epoch();
            }
        } else {
            if self.on_screen == Some(MapView::Full) {
                self.canvas.release();
                self.end_marker_drag();
                self.last_wheel = None;
                self.last_motion = None;
                self.rebase_streak = 0;
            }
            if self.full_gone_since.is_none() {
                self.full_gone_since = Some(now_ms);
            }
        }
        self.on_screen = view;
    }

    /// Whether the game is in front. When it stops being, the game sets V1 back to the whole map at
    /// once (V1 stays open), so the canvas does too.
    pub fn focus(&mut self, foreground: bool) {
        if std::mem::replace(&mut self.foreground, foreground) && !foreground {
            self.reset_view("the game lost focus");
        }
    }

    /// The game has set V1 back to the whole map while it stays on screen.
    fn reset_view(&mut self, why: &str) {
        self.canvas.release();
        self.last_wheel = None;
        let Some(t) = self.canvas.transform().filter(|t| t.zoom > 1.0 + 1e-6 || t.origin != (0.0, 0.0)) else { return };
        log::info!("V1 canvas reset from {:.1}x to 1.0x: {why}", t.zoom);
        let now = self.now();
        self.canvas.correct(MapTransform { zoom: 1.0, origin: (0.0, 0.0), ..t }, now);
        self.pending_zoom = None;
        self.reset_from = Some((now, t));
        self.bump_view_epoch();
    }

    /// Development: the canvas put where V1 is known to be, as the wheel and drags keep it live (a
    /// recording has neither).
    pub fn place_canvas(&mut self, t: MapTransform) {
        if self.canvas.transform().is_none_or(|c| difference_px(&c, &t) > 1e-6) {
            let now = self.now();
            self.canvas.correct(t, now);
        }
    }

    /// The container to read back at `now_ms` (monotonic), if a map view is shown and due.
    pub fn wanted(&mut self, cues: &ViewCues, origin: (i32, i32), now_ms: u64) -> Option<(MapView, (i32, i32, i32, i32))> {
        self.swarms.tick(now_ms);
        self.see(cues, now_ms);
        let view = self.on_screen?;
        if !self.v1_moving() && self.track_stats.frames > 0 {
            self.report_tracking();
        }
        let interval = match view {
            MapView::Full if self.marker_drag.is_some() => 0,
            MapView::Full if self.v1_moving() => MOVING_CHECK_INTERVAL_MS,
            MapView::Full if self.watching(now_ms) || self.last_full_input.is_some_and(|t| now_ms.saturating_sub(t) < FULL_INPUT_RECENT_MS) => FULL_INTERVAL_MS,
            MapView::Full => FULL_IDLE_INTERVAL_MS,
            MapView::Scope | MapView::Mini if self.watching(now_ms) || (view == MapView::Mini && self.book.has_pending_removal(now_ms)) => WATCH_INTERVAL_MS,
            MapView::Scope => SCOPE_INTERVAL_MS,
            MapView::Mini => MINI_INTERVAL_MS,
        };
        let slot = &mut self.last_read[view_index(view)];
        if slot.is_some_and(|t| now_ms.saturating_sub(t) < interval) {
            return None;
        }
        *slot = Some(now_ms);
        Some((view, view.frame_rect(origin)))
    }

    /// Frame times from here on are a replay's, on the recording's timeline from `base` (live the
    /// wall clock is used, as the frames come).
    pub fn replay_clock(&mut self, base: Instant) {
        self.replay_base = Some(base);
    }

    /// Now: the frame's time on a replay's timeline, else the wall clock.
    fn now(&self) -> Instant {
        self.replay_base.map_or_else(Instant::now, |b| b + Duration::from_millis(self.now_ms))
    }

    /// Processes the read-back container of `view`.
    pub fn process(&mut self, frame: &FrameView, view: MapView, cues: &ViewCues, origin: (i32, i32), cursor: Option<(f64, f64)>, input: MapInput, now_ms: u64) {
        self.now_ms = now_ms;
        let clock = self.now();
        let started = Instant::now();
        let mut laps: Vec<(&str, f64)> = Vec::new();
        let mut lap = |name: &'static str, from: &mut Instant| {
            laps.push((name, from.elapsed().as_secs_f64() * 1000.0));
            *from = Instant::now();
        };
        let mut t = Instant::now();
        self.collect_arrow_fit();
        if !self.forced {
            self.collect_ident();
            if view != MapView::Full {
                self.identify(frame, view, origin, now_ms);
            } else if self.current.is_none() {
                self.identify_full(frame, origin, now_ms);
            }
        }
        let Some(info) = self.current.as_ref().map(|c| c.info) else { return };
        if view == MapView::Full && self.v1_moving() && self.marker_drag.is_none() {
            let t0 = Instant::now();
            self.track_v1(frame, origin);
            self.add_lap("V1", "following motion", t0.elapsed().as_secs_f64() * 1000.0);
            return;
        }
        let transform = match view {
            MapView::Full => match self.register_full(frame, origin, cursor, input.tracked) {
                Some((t, fresh)) => {
                    self.full_at = Some(clock);
                    let method = self.last_method;
                    self.last_measure = Some(V1Measure { at: clock, transform: t, source: method.map(|m| format!("{m:?}")).unwrap_or_default(), pairs: 0 });
                    // Too weak to move the canvas to another zoom: the frame is read on the canvas.
                    if method == Some(Method::Reference)
                        && self.last_score < WEAK_ZOOM_MIN_SCORE
                        && let Some(c) = self.canvas.transform().filter(|c| (c.zoom - t.zoom).abs() > 1e-6)
                    {
                        if fresh {
                            self.canvas_stats.ignored += 1;
                        }
                        self.pending_zoom = None;
                        c
                    } else {
                        if fresh && !self.compare_canvas(&t, method == Some(Method::Reference), clock) {
                            return;
                        }
                        // A registration held for confirmation leaves the frame unread: the canvas
                        // still has the old zoom, and reading the arrow and markers with it put the
                        // gun hundreds of metres off (in one recording four held frames each gave
                        // a wrong gun position, three of them V1 reopened at 1× after closing zoomed).
                        if self.pending_zoom.is_some() {
                            return;
                        }
                        t
                    }
                }
                None => return,
            },
            v => MapTransform::fixed(v, origin),
        };
        if view == MapView::Full {
            self.offer_game_reference(frame, origin);
        }
        // Following a dragged marker: every frame reads its diamonds, while arrow and impact reads
        // stay at `FULL_INTERVAL_MS` so dragging does not run the full V1 pass at frame rate.
        let drag_only = view == MapView::Full && self.marker_drag.is_some();
        let full_pass = !drag_only || self.last_drag_full_ms.is_none_or(|prev| now_ms.saturating_sub(prev) >= FULL_INTERVAL_MS);
        if full_pass && drag_only {
            self.last_drag_full_ms = Some(now_ms);
        }
        lap("identify and register", &mut t);
        let arrow_frame = if full_pass {
            let candidates = player_arrow_candidates_at(frame, &transform, self.icon_scale(view));
            match candidates.complete {
                Some(arrow) => self.take_arrow(arrow, view, transform.scale(), transform.zoom),
                // An arrow cut by the edge is fitted on the worker; one fit at a time.
                None if !candidates.clipped.is_empty() && !self.arrow_fit.busy() => {
                    // From the last sighting when it is recent (the global search costs 167 ms a fit
                    // and runs back to back while the arrow stays cut by the edge).
                    let now = self.now();
                    let seed = self.last_arrow.filter(|(.., at)| now.saturating_duration_since(*at) <= ARROW_SEED_MAX_AGE).map(|(a, ..)| (a.map, a.heading_deg));
                    if self.arrow_fit.send((candidates.clipped, seed)) {
                        self.arrow_fit_on = Some((info.id.as_str(), view, transform.scale(), transform.zoom));
                    }
                    // Inline (replay): back at once.
                    self.collect_arrow_fit();
                }
                None => {}
            }
            crate::diag::note(crate::diag::Event::Health(crate::diag::Health::Arrow(view_index_of(view), candidates.complete.is_some())));
            candidates.complete.map(|a| a.frame)
        } else {
            None
        };
        lap("arrow", &mut t);
        let markers = if view == MapView::Scope { &self.markers_scope } else { &self.markers };
        let objectives = mtc_maps::objectives(&info.id);
        let icons: Vec<(f64, f64)> = objectives.iter().map(|o| transform.to_frame(o.u, o.v)).collect();
        let mut found = if self.marker_drag.is_some() { markers.read_diamonds(frame, &transform) } else { markers.read_among(frame, &transform, &icons) };
        // A label on the player's own vehicle icon is a piece of it (a squad's icons are green).
        if let Some(icon) = arrow_frame {
            found.retain(|s| !markers.label_on_icon(s, icon));
        }
        if view != MapView::Mini && self.marker_drag.is_none() {
            let whole = found.iter().filter(|m| m.label.as_deref().is_some_and(|l| !l.starts_with(mtc_vision::map::markers::CUT_LETTER))).count();
            crate::diag::note(crate::diag::Event::Health(crate::diag::Health::Markers(found.len() as u32, whole as u32)));
        }
        lap("markers", &mut t);
        let mut settled = false;
        let mut not_taken = false;
        match &mut self.marker_drag {
            Some(drag) => {
                if view == MapView::Full && drag.released.is_none() {
                    let c = MapView::Full.container();
                    let (left, top) = (c.x + f64::from(origin.0), c.y + f64::from(origin.1));
                    let on_map = cursor.is_some_and(|(x, y)| x >= left && x < left + c.size && y >= top && y < top + c.size);
                    let moved = cursor.map_or(0.0, |(x, y)| (x - drag.pressed.0).hypot(y - drag.pressed.1)) / self.canvas.ui_px();
                    not_taken = drag.check.read(moved, on_map, input.captured, cues.hint_dimmed, clock);
                }
                let seen = found.iter().find(|s| s.complete && s.label.as_deref() == Some(drag.label.as_str())).map(|s| s.frame);
                if let (Some(s), Some(c)) = (seen, cursor) {
                    self.marker_sample = Some((c, s, transform));
                }
                if let Some(released) = drag.released {
                    let still = matches!((seen, drag.seen), (Some(a), Some(b)) if (a.0 - b.0).hypot(a.1 - b.1) < DRAG_STILL_PX);
                    drag.still = if still { drag.still + 1 } else { 0 };
                    settled = drag.still >= DRAG_SETTLE_FRAMES || clock.saturating_duration_since(released) >= DRAG_SETTLE_MAX;
                } else if let (Some(seen), Some(c)) = (seen, cursor) {
                    drag.trail_px.push((seen.0 - c.0 - drag.grab.0).hypot(seen.1 - c.1 - drag.grab.1));
                }
                drag.seen = seen;
            }
            // On V1 against the canvas as drawn (the nudge applies to the transform it was
            // measured on: measured on the registration, it never reached a canvas within the
            // correction tolerance of it).
            None => {
                let on = if view == MapView::Full { self.drawn().unwrap_or(transform) } else { transform };
                self.update_offset(view, &on, &found);
            }
        }
        if not_taken && let Some(drag) = self.marker_drag.take() {
            log::info!("Marker {} not picked up by the game (its marker hint stayed opaque): the drag is dropped", drag.label);
        }
        let spot = |m: (f64, f64)| minimap_spot_clear(frame, &transform, m);
        let no_green = |m: (f64, f64)| minimap_spot_no_green(frame, &transform, m);
        let events = self.book.observe(&MapFrame {
            t_ms: now_ms,
            transform,
            markers: &found,
            remove_hint: cues.remove_hint(),
            dragging: (input.dragging || self.marker_drag.is_some()) && view == MapView::Full,
            // "Remove marker" also shows while a marker is dragged: a deletion needs a right click.
            right_click: input.right_click,
            cursor,
            client_origin: origin,
            spot_clear: (view == MapView::Mini).then_some(&spot as &dyn Fn((f64, f64)) -> bool),
            spot_no_green: (view == MapView::Mini).then_some(&no_green as &dyn Fn((f64, f64)) -> bool),
            placed: if view == MapView::Full { input.placed } else { None },
            right_clicked: if view == MapView::Full { input.right_clicked } else { None },
            left_clicked: if view == MapView::Full { input.left_clicked } else { None },
        });
        lap("target book", &mut t);
        if full_pass {
            // The objective icons are drawn over the X: an X beside one (often on the minimap) is
            // read from the part in view.
            let (x_scale, icon_k) = (self.icon_scale(view), self.objective_scale(view));
            let under_icon_px = UNDER_ICON_PX * icon_k;
            let mut sightings = read_impacts_among_at(frame, &transform, &icons, x_scale, icon_k);
            // An X mostly under an icon, read from its tips: only near a landing expected now (a
            // landing's X shows ~2 s), and where no X beside the icon was read.
            let px_per_m = transform.scale() / info.size_m();
            let mut under: Vec<(char, ImpactSighting)> = Vec::new();
            for (o, &icon) in objectives.iter().zip(&icons) {
                let expected = self.under_all
                    || self.expected.iter().any(|e| {
                        let (x, y) = transform.to_frame(e.map.0, e.map.1);
                        (e.from_ms..=e.until_ms).contains(&now_ms) && (x - icon.0).hypot(y - icon.1) <= e.radius_m * px_per_m + under_icon_px
                    });
                if !expected || sightings.iter().any(|s| (s.frame.0 - icon.0).abs() + (s.frame.1 - icon.1).abs() <= under_icon_px + 15.0) {
                    continue;
                }
                if let Some(s) = read_impact_under_at(frame, &transform, icon, &icons, x_scale, icon_k) {
                    under.push((o.letter.chars().next().unwrap_or('?'), s));
                }
            }
            sightings.extend(under.iter().map(|&(_, s)| s));
            if view == MapView::Mini {
                self.last_mini = Some(transform);
            }
            for impact in self.impacts.observe(now_ms, &transform, &sightings) {
                let (x, y) = transform.to_frame(impact.map.0, impact.map.1);
                let note = under.iter().find(|(_, s)| (s.frame.0 - x).hypot(s.frame.1 - y) < 1.0).map(|(letter, s)| format!(" (under objective {letter}'s icon, {:.0}% of the arms seen)", s.arms * 100.0));
                self.report_impact(&impact, view, info, note.as_deref().unwrap_or(""));
                self.new_impacts.push(impact);
            }
            lap("impacts", &mut t);
            self.swarms.observe(now_ms, frame, &transform, info.size_m(), 30.0 * x_scale);
            lap("bomblets", &mut t);
        }
        let view_key = view_name(view);
        for &(name, ms) in &laps {
            self.add_lap(view_key, name, ms);
        }
        if started.elapsed() > std::time::Duration::from_millis(30) {
            let parts: Vec<String> = laps.iter().map(|(n, ms)| format!("{n} {ms:.1}")).collect();
            log::info!("Slow map step ({}, {:.0} ms): {}", view_name(view), started.elapsed().as_secs_f64() * 1000.0, parts.join(" · "));
        }
        let gun_moved = match (self.gun, self.reported_gun) {
            (Some((g, _, _)), Some(r)) => dist_m(g.map, r, info) > GUN_REPORT_M,
            (Some(_), None) => true,
            _ => false,
        };
        for e in &events {
            match e {
                TargetEvent::Added(l) => log::info!("Target +{l}"),
                TargetEvent::Removed(l) => log::info!("Target -{l}"),
                TargetEvent::Moved(l) => match &mut self.marker_drag {
                    Some(drag) if &drag.label == l => drag.moved = true,
                    _ => log::info!("Target {l} moved"),
                },
                TargetEvent::Cleared => log::info!("Targets all cleared"),
                TargetEvent::Series(letter) => log::info!("Own markers are the {letter} series (seen when placing one); the targets followed before are dropped"),
                TargetEvent::Follow(letter) => log::info!("Following {letter}'s markers (chosen); the targets followed before are dropped"),
            }
        }
        // A dragged marker moves every read: the position line waits for other news.
        if gun_moved || events.iter().any(|e| !matches!(e, TargetEvent::Moved(_))) {
            self.report(info);
        }
        if settled {
            self.end_marker_drag();
        }
    }

    fn take_arrow(&mut self, arrow: ArrowSighting, view: MapView, scale: f64, zoom: f64) {
        self.gun = Some((arrow, view, scale));
        self.last_arrow = Some((arrow, view, zoom, self.now()));
    }

    /// A clipped arrow's fit that has come back from the worker, taken as a sighting of the view
    /// and scale it was read on.
    fn collect_arrow_fit(&mut self) {
        let Some(arrow) = self.arrow_fit.take() else { return };
        if let (Some(arrow), Some((map_id, view, scale, zoom))) = (arrow, self.arrow_fit_on.take())
            && self.current.as_ref().is_some_and(|c| c.info.id == map_id)
        {
            self.take_arrow(arrow, view, scale, zoom);
        }
    }

    /// An identification that has come back: adopted when decided (a thumbnail score set goes to
    /// the vote first).
    fn collect_ident(&mut self) {
        let Some(result) = self.ident.take() else { return };
        crate::diag::note(crate::diag::Event::Health(crate::diag::Health::ObjectiveLetters(result.letters)));
        let held = matches!(result.outcome, IdentOutcome::Held(_));
        let decided = match result.outcome {
            IdentOutcome::Decided(m, info) => Some((m, info)),
            IdentOutcome::Scores(scores) => {
                if result.generation != self.vote_generation {
                    self.vote.clear();
                    self.vote_generation = result.generation;
                }
                self.vote.push(scores).and_then(|m| {
                    let guard = self.library.lock().expect("library lock");
                    let l = guard.as_ref().filter(|l| l.generation == result.generation)?;
                    l.maps.get(m.index).map(|&info| (m, info))
                })
            }
            IdentOutcome::Held((matched, elsewhere)) => {
                // Tried again at the undecided rate (the layout may decide a moment later); told at
                // most once a recheck interval.
                if let Some(c) = &self.current
                    && self.held_told.is_none_or(|t| result.now_ms.saturating_sub(t) >= RECHECK_INTERVAL_MS)
                {
                    self.held_told = Some(result.now_ms);
                    log::info!("Map: {} kept ({}: the objective layout did not decide, {matched} objectives at its places, {elsewhere} elsewhere)", c.info.name, view_name(result.view));
                }
                None
            }
            IdentOutcome::Nothing => None,
        };
        if decided.is_some() || self.current.is_some() || result.waiting {
            self.unknown = None;
        } else {
            let (since, tries, told) = self.unknown.unwrap_or((result.now_ms, 0, false));
            let tries = tries + 1;
            let long = result.now_ms.saturating_sub(since) >= UNRECOGNISED_AFTER_MS && tries >= UNRECOGNISED_TRIES;
            if long && !told {
                log::info!("Map: not recognised after {:.0} s of map views ({tries} tries)", result.now_ms.saturating_sub(since) as f64 / 1000.0);
            }
            self.unknown = Some((since, tries, told || long));
        }
        let kind = match &decided {
            Some((m, _)) if m.by_layout => 0,
            Some(_) => 1,
            None if held => 2,
            None => 3,
        };
        crate::diag::note(crate::diag::Event::Health(crate::diag::Health::Identification(kind)));
        if let Some((m, info)) = decided {
            self.last_check = Some(result.now_ms);
            self.adopt(m, info, result.view);
            self.held = m.by_layout;
        }
    }

    /// A registration that has come back, for the current map: the picture it was made on and its
    /// transform become the ones to compare and draw with.
    fn collect_registration(&mut self) {
        let Some(result) = self.register.take() else { return };
        self.add_lap("V1", "registration on its thread", result.ms);
        if self.current.as_ref().is_none_or(|c| c.info.id != result.map.id) {
            return;
        }
        if result.opaque_mask.is_some() {
            self.opaque_mask = result.opaque_mask;
        }
        // A tracked registration captured before a later wheel, pan, or view reset belongs to an
        // outdated view and is dropped.
        if result.tracked && result.view_epoch != self.view_epoch {
            return;
        }
        if let Some(r) = result.registration {
            if self.full_transform.is_none_or(|t| (t.zoom - r.transform.zoom).abs() > 1e-6) {
                log::info!("V1 zoom {:.1}x ({:?})", r.transform.zoom, r.method);
            }
            self.last_method = Some(r.method);
            self.last_score = r.score;
            self.last_unzoomed = result.unzoomed;
            self.signature = result.signature;
            self.full_transform = Some(r.transform);
            self.last_reg_epoch = result.view_epoch;
            self.fresh_registration = true;
        } else if self.view_dirty || !result.tracked {
            self.last_unzoomed = result.unzoomed;
            self.signature = result.signature;
            self.full_transform = None;
            self.last_reg_epoch = result.view_epoch;
            self.fresh_registration = true;
        }
    }

    /// A new landing: where, and how far and in which direction from the gun's last sighting.
    fn report_impact(&self, impact: &Impact, view: MapView, info: &MapInfo, note: &str) {
        let w = info.size_m();
        let from_gun = self.gun.map(|(g, _, _)| {
            let (dx, dy) = ((impact.map.0 - g.map.0) * w, (impact.map.1 - g.map.1) * w);
            format!(", {:.1} m from the gun at azimuth {:.2}°", dx.hypot(dy), (dx.atan2(-dy).to_degrees() + 360.0) % 360.0)
        });
        log::info!(
            "Impact #{} ({}){note}: x {:.1} m  y {:.1} m{}; strength {:.2}, landed about {:.1} s ago",
            impact.id,
            view_name(view),
            impact.map.0 * w,
            impact.map.1 * w,
            from_gun.unwrap_or_default(),
            impact.first_alpha,
            (impact.first_ms - impact.landed_ms) as f64 / 1000.0
        );
    }

    fn report(&mut self, info: &MapInfo) {
        let Some((gun, view, _)) = self.gun else {
            log::info!(" (player arrow not found)");
            return;
        };
        self.reported_gun = Some(gun.map);
        let w = info.size_m();
        log::info!(
            "Gun ({} arrow{}): x {:.1} m  y {:.1} m",
            view_name(view),
            if gun.mounted { "" } else { ", not in a vehicle" },
            gun.map.0 * w,
            gun.map.1 * w
        );
    }

    /// While no map is decided, V1 decides it too (the HUD started with the full map open): by the
    /// objective layout, or one frame above the V1 thresholds only — a zoomed V1 can look like
    /// another map unzoomed. Labelled V1 frames: unzoomed 244/244 decided right, zoomed 140 none.
    fn identify_full(&mut self, frame: &FrameView, origin: (i32, i32), now_ms: u64) {
        if self.last_attempt.is_some_and(|t| now_ms.saturating_sub(t) < UNDECIDED_INTERVAL_MS) {
            return;
        }
        if self.ident.busy() {
            return;
        }
        self.last_attempt = Some(now_ms);
        self.ident.send(IdentJob { frame: OwnedFrame::copy(frame), view: MapView::Full, origin, icon_scales: self.objective_scales, elsewhere: self.elsewhere, now_ms, decided: self.current.is_some(), current: self.current_id() });
        self.collect_ident();
    }

    fn identify(&mut self, frame: &FrameView, view: MapView, origin: (i32, i32), now_ms: u64) {
        if self.current.is_some() && self.last_check.is_some_and(|t| now_ms.saturating_sub(t) < RECHECK_INTERVAL_MS) {
            return;
        }
        if self.last_attempt.is_some_and(|t| now_ms.saturating_sub(t) < UNDECIDED_INTERVAL_MS) {
            return;
        }
        if self.ident.busy() {
            return;
        }
        self.last_attempt = Some(now_ms);
        // The objective layout decides at once; the thumbnail vote is the fallback.
        self.ident.send(IdentJob { frame: OwnedFrame::copy(frame), view, origin, icon_scales: self.objective_scales, elsewhere: self.elsewhere, now_ms, decided: self.current.is_some(), current: self.current_id() });
        self.collect_ident();
    }

    /// The current map's id, and whether its objective layout decided it (and nothing has
    /// contradicted it since).
    fn current_id(&self) -> Option<(&'static str, bool)> {
        self.current.as_ref().map(|c| (c.info.id.as_str(), self.held))
    }

    /// Takes `info` as the map on screen (decided on `view`), unless it already is.
    fn adopt(&mut self, decided: MapMatch, info: &'static MapInfo, view: MapView) {
        if self.current.as_ref().is_some_and(|c| c.info.id == info.id) {
            return;
        }
        log::info!(
            "Map: {} ({} {}, score {:.2}, lead {:.2})",
            info.name,
            view_name(view),
            if decided.by_layout { "by objective layout" } else { "by thumbnail" },
            decided.score,
            decided.margin
        );
        crate::diag::note(crate::diag::Event::Map(info.id.clone(), if decided.by_layout { "layout" } else { "thumbnail" }));
        self.set_current(info);
        self.no_reference = false;
        if std::mem::take(&mut self.debug_chosen) {
            self.debug_dropped = true;
            log::info!("Map: {} recognised over the debug map chosen in the settings: back to automatic", info.name);
        }
    }

    /// A V1 frame at rest to the game-made reference (`game_ref.rs`): taken while the canvas has the
    /// whole map (1×) and the frame looks unzoomed to the registrar; checked while one is in use.
    fn offer_game_reference(&mut self, frame: &FrameView, origin: (i32, i32)) {
        let now = self.now();
        let (Some(info), Some(score)) = (self.current.as_ref().map(|c| c.info), self.last_unzoomed) else { return };
        let whole = self.canvas.transform().is_some_and(|c| (c.zoom - 1.0).abs() < 1e-6 && c.origin == (0.0, 0.0));
        let Some(g) = self.game_ref.as_mut().filter(|_| whole && score >= UNZOOMED_HINT) else { return };
        if g.check(self.opening, score) {
            log::info!("In-game reference ({}): several full-map openings did not match, collecting again", info.name);
            let _ = mtc_maps::remove_game_reference(info);
            self.reference_generation += 1;
            return;
        }
        if let Some(path) = g.offer(info, frame, &MapTransform::fixed(MapView::Full, origin), self.opening, now) {
            log::info!("In-game reference ({}): composed and saved to {}; the full map registers against it now", info.name, path.display());
            self.reference_generation += 1;
        }
    }

    /// Clears all per-map transient state when switching maps or dropping the debug map.
    fn clear_map_state(&mut self) {
        self.held = false;
        self.held_told = None;
        self.last_unzoomed = None;
        self.fresh_registration = false;
        self.last_method = None;
        self.book.reset();
        self.gun = None;
        self.reported_gun = None;
        self.last_arrow = None;
        self.arrow_fit_on = None;
        self.marker_drag = None;
        self.marker_sample = None;
        self.signature.clear();
        self.opaque_mask = None;
        self.full_transform = None;
        self.full_at = None;
        self.last_reg_sent = None;
        self.bump_view_epoch();
        self.offsets = [None; 3];
        self.canvas.forget();
        self.last_motion = None;
        self.last_wheel = None;
        self.pending_zoom = None;
        self.reset_from = None;
        self.rebase_streak = 0;
        self.vote.clear();
        self.impacts = ImpactTracker::default();
        self.new_impacts.clear();
        self.swarms = SwarmWatch::default();
    }

    /// `info` becomes the map: what was known about the last one goes.
    fn set_current(&mut self, info: &'static MapInfo) {
        self.current = Some(CurrentMap { info });
        self.game_ref = Some(GameReference::for_map(info));
        self.clear_map_state();
        self.book.set_objectives(mtc_maps::objectives(&info.id).iter().map(|o| (o.u, o.v)).collect());
        // The debug map's size is measured off its signs, not exact enough for the lattice.
        self.book.set_map_size((info.id != mtc_maps::debug_map().id).then(|| info.size_m()));
    }

    /// The nudge that puts the remembered markers on the diamonds just read on `t`: the median of
    /// their differences, smoothed while the transform stays the same.
    fn update_offset(&mut self, view: MapView, t: &MapTransform, found: &[MarkerSighting]) {
        let radius = if view == MapView::Mini { MATCH_MINI_PX } else { MATCH_PX };
        let pairs = match_sightings(self.book.targets(), found, t, radius);
        if pairs.is_empty() {
            return;
        }
        let mut dx: Vec<f64> = pairs.iter().map(|(m, f)| f.0 - t.to_frame(m.0, m.1).0).collect();
        let mut dy: Vec<f64> = pairs.iter().map(|(m, f)| f.1 - t.to_frame(m.0, m.1).1).collect();
        let (dx, dy) = (median(&mut dx), median(&mut dy));
        let on = transform_key(t);
        let slot = &mut self.offsets[view_index(view)];
        *slot = Some(match *slot {
            Some(o) if o.on == on => Offset { dx: o.dx + OFFSET_SMOOTHING * (dx - o.dx), dy: o.dy + OFFSET_SMOOTHING * (dy - o.dy), on },
            _ => Offset { dx, dy, on },
        });
    }

    /// Checks a moving V1 against its diamonds: matches them to the remembered markers (by label,
    /// then near where the canvas puts them), fits the view to them, and rebases the canvas when it
    /// keeps missing them.
    fn track_v1(&mut self, frame: &FrameView, origin: (i32, i32)) {
        let started = Instant::now();
        let now = self.now();
        let then = now.checked_sub(self.frame_delay()).unwrap_or(now);
        // The canvas as this frame shows it, on the container as read back (no nudge).
        let container = MapTransform::fixed(MapView::Full, origin);
        let Some(seed) = self.canvas.at(then).map(|t| MapTransform { left: container.left, top: container.top, size: container.size, ..t }) else { return };
        let found = self.markers.read_diamonds(frame, &seed);
        let targets = self.book.targets();
        let labelled: Vec<MarkerSighting> = found.iter().filter(|s| s.complete && s.label.is_some()).cloned().collect();
        let mut pairs = match_sightings(targets, &labelled, &seed, f64::INFINITY);
        let (guide, radius) = match fit_transform(&pairs, &seed, false) {
            Some((t, _)) => (t, MATCH_FITTED_PX),
            None => (seed, MATCH_CANVAS_PX),
        };
        let unlabelled: Vec<MarkerSighting> = found.iter().filter(|s| s.complete && s.label.is_none()).cloned().collect();
        let free: Vec<Target> = targets.iter().filter(|t| !pairs.iter().any(|(m, _)| *m == t.map)).cloned().collect();
        pairs.extend(match_sightings(&free, &unlabelled, &guide, radius));
        self.track_stats.frames += 1;
        // A marker being dragged moves alone: those frames say nothing about the view.
        if self.marker_drag.is_none()
            && let Some((transform, _, used)) = fit_robust(&pairs, &seed, false)
        {
            self.track_stats.fitted += 1;
            self.last_measure = Some(V1Measure { at: now, transform, source: "diamonds".to_owned(), pairs: used });
            // The canvas is off when no delay lines it up with the diamonds (a clamp at the edge
            // the game draws elsewhere, a zoom off): a mere timing difference has a delay that
            // fits. A fast drag missed by speed × the frame delay's uncertainty (22–54 ms) when
            // compared at one delay (16–33 wrong rebases a drag); a wide allowance instead let a
            // 30 px offset ride through a whole drag (seen in a screen recording).
            let fit = self.compare_canvas_moving(&pairs, now);
            let now = self.now();
            let still = !self.canvas.panning() && self.last_motion.is_some_and(|at| now.saturating_duration_since(at) >= STILL_AFTER);
            let limit = if still { CANVAS_STILL_REBASE_PX } else { CANVAS_REBASE_PX };
            self.rebase_streak = if fit.is_some_and(|(_, miss)| miss > limit) { self.rebase_streak + 1 } else { 0 };
            if self.rebase_streak >= CANVAS_REBASE_CHECKS
                && let Some((k, _)) = fit
            {
                let then = now.checked_sub(std::time::Duration::from_millis(CANVAS_DELAYS_MS[k])).unwrap_or(now);
                let zooming = self.last_wheel.is_some_and(|w| now.saturating_duration_since(w) < STILL_AFTER);
                if let Some(at_k) = self.canvas.at(then).map(|t| MapTransform { left: container.left, top: container.top, size: container.size, ..t })
                    && let Some((fitted, scale_known, _)) = fit_robust(&pairs, &at_k, zooming)
                    && scale_known
                {
                    let measured = MapTransform { left: seed.left, top: seed.top, size: seed.size, ..fitted };
                    if self.canvas.rebase(measured, then, now) {
                        self.track_stats.rebases += 1;
                        self.rebases_total += 1;
                        self.rebase_streak = 0;
                    }
                }
            }
        }
        self.track_stats.micros += started.elapsed().as_micros();
    }

    /// V1 of a map without a reference picture (the debug map: a dark translucent band whose only
    /// icons, objectives A and B, sit on one spot, so nothing in the picture gives the zoom): the
    /// canvas as the wheel and drags left it, from 1× when first seen. Moving checks still rebase it
    /// on remembered markers' diamonds.
    fn input_registration(&mut self, origin: (i32, i32)) -> (MapTransform, bool) {
        let fresh = match self.canvas.transform() {
            Some(t) => {
                self.full_transform = Some(t);
                return (t, false);
            }
            None => MapTransform::fixed(MapView::Full, origin),
        };
        let now = self.now();
        self.canvas.correct(fresh, now);
        self.full_transform = Some(fresh);
        log::info!("V1 zoom 1.0x (no reference picture, tracked from the input)");
        (fresh, true)
    }

    fn report_tracking(&mut self) {
        self.report_canvas();
        let s = std::mem::take(&mut self.track_stats);
        self.rebase_streak = 0;
        log::info!(
            "V1 checks while moving: {} ({} matched a diamond), {:.1} ms each; canvas rebased on a diamond {} times",
            s.frames,
            s.fitted,
            s.micros as f64 / 1000.0 / f64::from(s.frames.max(1)),
            s.rebases
        );
    }

    /// The V1 registration of `frame`, and whether it was made afresh (not the last one again for an
    /// unchanged picture). A held zoom (`pending_zoom`) asks for a fresh one every time.
    ///
    /// Moving 3D scenes behind transparent or translucent map areas change the container's pixels
    /// on every frame while the map view itself stays put. When input tracking shows no wheel, pan,
    /// or view reset since the last registration, the known view is reused without waiting so
    /// marker reads never starve, while periodic background checks still verify it. Without input
    /// tracking a changed picture waits for a registration: the view may have moved.
    fn register_full(&mut self, frame: &FrameView, origin: (i32, i32), cursor: Option<(f64, f64)>, tracked: bool) -> Option<(MapTransform, bool)> {
        if self.no_reference {
            return Some(self.input_registration(origin));
        }
        self.collect_registration();
        let base = MapTransform::fixed(MapView::Full, origin);
        let sig_view = self.canvas.transform().or(self.full_transform).unwrap_or(base);
        let sig = signature(frame, &base, &sig_view, self.opaque_mask.as_deref().map(Vec::as_slice));
        let same = signatures_close(&sig, &self.signature);
        let same_container = self.full_transform.is_some_and(|t| (t.left - base.left).abs() < 1e-6 && (t.top - base.top).abs() < 1e-6 && (t.size - base.size).abs() < 1e-6);
        if !same_container {
            self.view_dirty = true;
        }
        if let Some(t) = self.full_transform
            && same_container
        {
            if self.fresh_registration {
                if tracked && self.last_reg_epoch != self.view_epoch {
                    self.fresh_registration = false;
                } else if same || tracked {
                    self.fresh_registration = false;
                    if !tracked || self.last_reg_epoch == self.view_epoch {
                        self.view_dirty = false;
                    }
                    return Some((t, true));
                }
            }
            if self.pending_zoom.is_none() {
                if same {
                    return Some((t, false));
                }
                let keep_going = tracked && !self.view_dirty;
                if keep_going {
                    let now = self.now();
                    if !self.register.busy()
                        && self.last_reg_sent.is_none_or(|at| now.saturating_duration_since(at) >= VERIFY_INTERVAL)
                        && let Some(map) = self.current.as_ref().map(|c| c.info)
                    {
                        let prior = self.canvas.transform();
                        if self.register.send(RegisterJob {
                            frame: OwnedFrame::copy(frame),
                            origin,
                            cursor,
                            map,
                            signature: sig,
                            generation: self.reference_generation,
                            prior,
                            tracked,
                            at: self.replay_base.map(|_| now),
                            grid_label_k: self.grid_label_k,
                            view_epoch: self.view_epoch,
                        }) {
                            self.last_reg_sent = Some(now);
                        }
                    }
                    return Some((t, false));
                }
            }
        }
        // A changed picture, or a held zoom asking for a fresh registration: on the worker. This
        // read waits for it (markers and arrow come with the next read on the same picture).
        let map = self.current.as_ref()?.info;
        let prior = self.canvas.transform();
        let now = self.now();
        if self.register.send(RegisterJob {
            frame: OwnedFrame::copy(frame),
            origin,
            cursor,
            map,
            signature: sig,
            generation: self.reference_generation,
            prior,
            tracked,
            at: self.replay_base.map(|_| now),
            grid_label_k: self.grid_label_k,
            view_epoch: self.view_epoch,
        }) {
            self.last_reg_sent = Some(now);
            self.fresh_registration = false;
            // Inline (replay): back at once.
            self.collect_registration();
            if std::mem::take(&mut self.fresh_registration) {
                self.view_dirty = false;
                return self.full_transform.map(|t| (t, true));
            }
        }
        None
    }
}

fn dist_m(a: (f64, f64), b: (f64, f64), info: &MapInfo) -> f64 {
    ((a.0 - b.0).hypot(a.1 - b.1)) * info.size_m()
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n % 2 == 1 { values[n / 2] } else { (values[n / 2 - 1] + values[n / 2]) / 2.0 }
}

/// Pairs (marker map position, diamond frame position) of whole diamonds read on `t`: a labelled
/// diamond goes with the marker of its label, an unlabelled one with the nearest marker within
/// `radius` px that is clearly nearer than the next (half the distance or less).
fn match_sightings(targets: &[Target], found: &[MarkerSighting], t: &MapTransform, radius: f64) -> Vec<((f64, f64), (f64, f64))> {
    let mut used = vec![false; targets.len()];
    let mut pairs = Vec::new();
    for s in found.iter().filter(|s| s.complete && !s.from_label) {
        if let Some(label) = &s.label {
            if let Some(i) = targets.iter().position(|t| &t.label == label)
                && !used[i]
            {
                used[i] = true;
                pairs.push((targets[i].map, s.frame));
            }
            continue;
        }
        let mut near: Vec<(f64, usize)> = targets
            .iter()
            .enumerate()
            .filter(|(i, _)| !used[*i])
            .map(|(i, target)| {
                let p = t.to_frame(target.map.0, target.map.1);
                ((p.0 - s.frame.0).hypot(p.1 - s.frame.1), i)
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        if let Some(&(d, i)) = near.first()
            && d <= radius
            && near.get(1).is_none_or(|&(d2, _)| d2 >= 2.0 * d)
        {
            used[i] = true;
            pairs.push((targets[i].map, s.frame));
        }
    }
    pairs
}

/// `fit_transform` with the worst pair dropped while it misses its diamond by more than
/// `FIT_OUTLIER_PX` and three or more pairs remain: a marker being dragged (or mismatched) does
/// not pull the view along.
fn fit_robust(pairs: &[((f64, f64), (f64, f64))], seed: &MapTransform, zooming: bool) -> Option<(MapTransform, bool, usize)> {
    let mut pairs = pairs.to_vec();
    loop {
        let (t, scale_known) = fit_transform(&pairs, seed, zooming)?;
        let miss = |p: &((f64, f64), (f64, f64))| {
            let (x, y) = t.to_frame(p.0.0, p.0.1);
            (x - p.1.0).hypot(y - p.1.1)
        };
        let worst = (0..pairs.len()).max_by(|&a, &b| miss(&pairs[a]).total_cmp(&miss(&pairs[b])))?;
        if pairs.len() < 3 || miss(&pairs[worst]) <= FIT_OUTLIER_PX {
            return Some((t, scale_known, pairs.len()));
        }
        pairs.remove(worst);
    }
}

/// The V1 transform that puts the paired markers on their diamonds: frame = c + scale * map with
/// the container of `seed`. Two diamonds or more far enough apart give the scale too; otherwise
/// it is `seed`'s, known unless the zoom may be changing. A fit outside the zoom range is a
/// mismatch.
fn fit_transform(pairs: &[((f64, f64), (f64, f64))], seed: &MapTransform, zooming: bool) -> Option<(MapTransform, bool)> {
    if pairs.is_empty() {
        return None;
    }
    let n = pairs.len() as f64;
    let (mx, my) = (pairs.iter().map(|p| p.0.0).sum::<f64>() / n, pairs.iter().map(|p| p.0.1).sum::<f64>() / n);
    let (fx, fy) = (pairs.iter().map(|p| p.1.0).sum::<f64>() / n, pairs.iter().map(|p| p.1.1).sum::<f64>() / n);
    let spread = pairs.iter().map(|p| (p.1.0 - fx).hypot(p.1.1 - fy)).fold(0.0f64, f64::max);
    let (scale, scale_known) = if pairs.len() >= 2 && spread >= MIN_FIT_SPREAD_PX / 2.0 {
        let num: f64 = pairs.iter().map(|p| (p.0.0 - mx) * (p.1.0 - fx) + (p.0.1 - my) * (p.1.1 - fy)).sum();
        let den: f64 = pairs.iter().map(|p| (p.0.0 - mx).powi(2) + (p.0.1 - my).powi(2)).sum();
        (num / den, true)
    } else {
        (seed.scale(), !zooming)
    };
    let zoom = scale / seed.size;
    if !(0.95..=5.25).contains(&zoom) {
        return None;
    }
    let (cx, cy) = (fx - scale * mx, fy - scale * my);
    Some((MapTransform { zoom, origin: ((seed.left - cx) / scale, (seed.top - cy) / scale), ..*seed }, scale_known))
}

/// Coarse luma samples of the container, to tell whether the V1 view moved. Points that fall on
/// transparent margins of `opaque_mask` under `view` are recorded as NaN so a moving 3D background
/// behind non-square maps does not look like a view change.
fn signature(frame: &FrameView, t: &MapTransform, view: &MapTransform, opaque_mask: Option<&[bool]>) -> Vec<f32> {
    let (x0, y0, n) = (t.left as i32, t.top as i32, t.size as usize);
    let mut out = Vec::new();
    for y in (SIGNATURE_STEP / 2..n).step_by(SIGNATURE_STEP) {
        for x in (SIGNATURE_STEP / 2..n).step_by(SIGNATURE_STEP) {
            let (fx, fy) = (x0 + x as i32, y0 + y as i32);
            if !frame.covers(fx, fy, 1, 1) {
                continue;
            }
            if let Some(mask) = opaque_mask {
                let (u, v) = view.to_map(f64::from(fx) + 0.5, f64::from(fy) + 0.5);
                if (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) {
                    let i = ((u * OPAQUE_MASK_GRID as f64) as usize).min(OPAQUE_MASK_GRID - 1);
                    let j = ((v * OPAQUE_MASK_GRID as f64) as usize).min(OPAQUE_MASK_GRID - 1);
                    if !mask[j * OPAQUE_MASK_GRID + i] {
                        out.push(f32::NAN);
                        continue;
                    }
                }
            }
            out.push(frame.luma(fx, fy));
        }
    }
    out
}

/// Whether two V1 signatures show the same picture over their shared opaque samples.
fn signatures_close(a: &[f32], b: &[f32]) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let (mut both, mut either, mut diff) = (0usize, 0usize, 0.0f32);
    for (&va, &vb) in a.iter().zip(b) {
        let (fa, fb) = (va.is_finite(), vb.is_finite());
        if fa || fb {
            either += 1;
        }
        if fa && fb {
            both += 1;
            diff += (va - vb).abs();
        }
    }
    either > 0 && both >= 32 && both * 10 >= either * 9 && diff / both as f32 <= SIGNATURE_CHANGE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decided by its layout: one objective misread among the right ones, or nothing seen, keeps
    /// the map; objectives seen only elsewhere (another map) let the thumbnails decide again.
    #[test]
    fn a_layout_decided_map_goes_only_when_its_objectives_are_clearly_elsewhere() {
        for counts in [(4, 0), (2, 1), (1, 3), (0, 1), (0, 0)] {
            assert!(keeps_current(counts, true), "{counts:?}");
        }
        for counts in [(0, 2), (0, 4)] {
            assert!(!keeps_current(counts, true), "{counts:?}");
        }
    }

    /// A map the thumbnails decided stays only while an objective seen is at its place and none
    /// elsewhere; with nothing read, or one elsewhere, the thumbnails decide again.
    #[test]
    fn a_thumbnail_decided_map_stays_only_while_objectives_confirm_it() {
        for counts in [(1, 0), (3, 0)] {
            assert!(keeps_current(counts, false), "{counts:?}");
        }
        for counts in [(0, 0), (1, 1), (0, 1), (2, 1)] {
            assert!(!keeps_current(counts, false), "{counts:?}");
        }
    }

    /// The drag check: reads count from the cursor's passing the threshold, from frames captured
    /// after it, with the cursor on the map; two opaque reads in a row drop the drag, and once the
    /// hint read translucent the game has the marker for good.
    #[test]
    fn a_drag_the_game_did_not_take_is_dropped() {
        let before = std::time::Instant::now();
        let mut c = DragCheck::default();
        // Not past the threshold yet: nothing counts.
        assert!(!c.read(3.0, true, Some(std::time::Instant::now()), Some(false), std::time::Instant::now()));
        assert!(!c.read(5.0, true, Some(std::time::Instant::now()), Some(false), std::time::Instant::now()));
        // Past it: a frame captured before that moment does not count, later ones do.
        assert!(!c.read(20.0, true, Some(before), Some(false), std::time::Instant::now()));
        let after = std::time::Instant::now();
        assert!(!c.read(30.0, true, Some(after), Some(false), std::time::Instant::now()));
        assert!(c.read(40.0, true, Some(std::time::Instant::now()), Some(false), std::time::Instant::now()));

        // Off the map or undecided breaks the run.
        let mut c = DragCheck::default();
        assert!(!c.read(20.0, true, Some(before), Some(false), std::time::Instant::now()));
        let later = || Some(std::time::Instant::now());
        assert!(!c.read(30.0, true, later(), Some(false), std::time::Instant::now()));
        assert!(!c.read(40.0, false, later(), Some(false), std::time::Instant::now()));
        assert!(!c.read(50.0, true, later(), None, std::time::Instant::now()));
        assert!(!c.read(60.0, true, later(), Some(false), std::time::Instant::now()));
        assert!(c.read(70.0, true, later(), Some(false), std::time::Instant::now()));

        // Translucent once: the game picked the marker up, opaque reads after it are fades.
        let mut c = DragCheck::default();
        assert!(!c.read(20.0, true, later(), Some(true), std::time::Instant::now()));
        for _ in 0..5 {
            assert!(!c.read(30.0, true, later(), Some(false), std::time::Instant::now()));
        }
    }

    /// The debug map given with `--map debug` (no reference picture, V1 at 1× from the input):
    /// the gun read on V1 at the 1000 m and 2000 m distance signs (a calibration recording) is
    /// 1000 m apart, as the signs are.
    #[test]
    fn the_debug_map_puts_the_distance_signs_1000_m_apart() {
        let session = mtc_dataset::raw_dir().join("20261117-135421/frames");
        if !session.is_dir() {
            return;
        }
        let cues = mtc_vision::map::CueReader::new();
        let gun_at = |file: &str| {
            let image = mtc_dataset::image::RgbImage::load_png(&session.join(file)).expect("frame");
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let mut pipeline = MapPipeline::new(false);
            pipeline.force_map(mtc_maps::debug_map());
            let c = cues.read(&view, (0, 34));
            assert_eq!(c.primary(), Some(MapView::Full), "{file}");
            pipeline.process(&view, MapView::Full, &c, (0, 34), None, MapInput::default(), 0);
            let gun = pipeline.arrow().expect("arrow").map;
            let side = mtc_maps::debug_map().size_m();
            (gun.0 * side, gun.1 * side)
        };
        let (a, b) = (gun_at("000168697.png"), gun_at("000269989.png"));
        assert!((b.0 - a.0 - 1000.0).abs() < 3.0 && (b.1 - a.1).abs() < 3.0, "{a:?} {b:?}");
    }

    /// The debug map chosen in the settings puts the signs 1000 m apart as `--map debug` does; a
    /// real map identified takes over and says so once.
    #[test]
    fn the_debug_map_chosen_in_the_settings_gives_way_to_a_real_map() {
        let session = mtc_dataset::raw_dir().join("20261117-135421/frames");
        if !session.is_dir() {
            return;
        }
        let cues = mtc_vision::map::CueReader::new();
        let gun_at = |file: &str| {
            let image = mtc_dataset::image::RgbImage::load_png(&session.join(file)).expect("frame");
            let view = FrameView::rgb(&image.data, image.width, image.height);
            let mut pipeline = MapPipeline::new(false);
            pipeline.choose_debug_map(true);
            let c = cues.read(&view, (0, 34));
            pipeline.process(&view, MapView::Full, &c, (0, 34), None, MapInput::default(), 0);
            let gun = pipeline.arrow().expect("arrow").map;
            let side = mtc_maps::debug_map().size_m();
            (gun.0 * side, gun.1 * side)
        };
        let (a, b) = (gun_at("000168697.png"), gun_at("000269989.png"));
        assert!((b.0 - a.0 - 1000.0).abs() < 3.0 && (b.1 - a.1).abs() < 3.0, "{a:?} {b:?}");

        let mut pipeline = MapPipeline::new(false);
        pipeline.choose_debug_map(true);
        let info = mtc_maps::by_id("fulvia_gap").expect("a library map");
        pipeline.adopt(MapMatch { index: 0, by_layout: true, score: 1.0, margin: 1.0 }, info, MapView::Mini);
        assert_eq!(pipeline.current.as_ref().map(|c| c.info.id.as_str()), Some(info.id.as_str()));
        assert!(!pipeline.no_reference && pipeline.take_debug_dropped() && !pipeline.take_debug_dropped());
    }

    /// V1 closed and opened again shows the whole map (the game resets the zoom);
    /// a cue missed for a frame changes nothing.
    #[test]
    fn a_reopened_v1_is_back_at_1x() {
        let cue = |v1: bool| ViewCues { ping_score: if v1 { 1.0 } else { 0.0 }, m_key_score: if v1 { 0.0 } else { 1.0 }, scope_black: 0.0, scope_lit: 0.0, remove_hint_lead: 0.0, hint_dimmed: None, m_key_min: 0.5 };
        let mut pipeline = MapPipeline::new(false);
        pipeline.canvas.correct(MapTransform::zoomed(MapView::Full, (0, 34), 2.4, (0.3, 0.3)), Instant::now());
        pipeline.see(&cue(true), 0);
        pipeline.see(&cue(false), 100);
        pipeline.see(&cue(true), 140);
        assert!((pipeline.canvas.transform().expect("canvas").zoom - 2.4).abs() < 1e-9, "a 40 ms gap is a missed cue");
        pipeline.see(&cue(false), 200);
        pipeline.see(&cue(true), 600);
        let t = pipeline.canvas.transform().expect("canvas");
        assert_eq!((t.zoom, t.origin), (1.0, (0.0, 0.0)));
        assert_eq!((t.left, t.top, t.size), { let f = MapTransform::fixed(MapView::Full, (0, 34)); (f.left, f.top, f.size) });
    }

    /// The game sets V1 back to 1× when it loses focus and when its window changes size, with V1
    /// staying open: the next frame is read at 1×. A registration of a frame captured before that
    /// does not put the old view back.
    #[test]
    fn v1_is_back_at_1x_once_the_game_lost_focus_or_its_window_changed_size() {
        let cue = ViewCues { ping_score: 1.0, m_key_score: 0.0, scope_black: 0.0, scope_lit: 0.0, remove_hint_lead: 0.0, hint_dimmed: None, m_key_min: 0.5 };
        let zoomed = MapTransform::zoomed(MapView::Full, (0, 34), 5.0, (0.4, 0.3));
        let whole = |p: &MapPipeline| p.canvas.transform().map(|t| (t.zoom, t.origin)) == Some((1.0, (0.0, 0.0)));
        let mut pipeline = MapPipeline::new(false);
        pipeline.replay_clock(Instant::now());
        pipeline.see(&cue, 0);
        pipeline.canvas.correct(zoomed, pipeline.now());
        pipeline.focus(true);
        assert!(!whole(&pipeline), "still in front: the view stays");
        pipeline.canvas.press((1200.0, 700.0), false, pipeline.now());
        pipeline.focus(false);
        assert!(whole(&pipeline) && !pipeline.canvas.panning());
        // The frame on its way then still shows 5×; one later showing 5× is a view zoomed again.
        let old = MapTransform { origin: (0.4003, 0.3), ..zoomed };
        assert!(!pipeline.compare_canvas(&old, false, pipeline.now() + Duration::from_millis(60)));
        assert!(whole(&pipeline));
        assert!(pipeline.compare_canvas(&zoomed, false, pipeline.now() + Duration::from_secs(2)));
        assert!(!whole(&pipeline));
        // Back in front, then out again at 1×: nothing to set back.
        pipeline.focus(true);
        assert!(!whole(&pipeline));

        let placement = |width, height| mtc_vision::layout::Placement::new((0, 34), mtc_vision::layout::UiLayout { width, height, dpi: 144 });
        pipeline.set_placement(&placement(2560, 1334));
        assert!(!whole(&pipeline), "the same window size");
        pipeline.set_placement(&placement(1920, 1009));
        assert!(whole(&pipeline));
    }

    #[test]
    fn diamonds_give_the_v1_transform() {
        let truth = MapTransform::zoomed(MapView::Full, (0, 34), 2.37, (0.31, 0.42));
        let marks = [(0.40, 0.50), (0.55, 0.61), (0.35, 0.70)];
        let pairs: Vec<_> = marks.iter().map(|&m| (m, truth.to_frame(m.0, m.1))).collect();
        // Mid-zoom from an unzoomed seed: two diamonds or more give scale and offset.
        let (t, scale_known) = fit_transform(&pairs, &MapTransform::fixed(MapView::Full, (0, 34)), true).expect("fit");
        assert!(scale_known);
        assert!((t.zoom - 2.37).abs() < 1e-9 && (t.origin.0 - 0.31).abs() < 1e-9 && (t.origin.1 - 0.42).abs() < 1e-9);
        // One diamond: the offset at the seed's scale, which is not known while the zoom changes.
        let (_, known_zooming, _) = fit_robust(&pairs[..1], &truth, true).expect("one diamond zooming");
        let (_, known_panning, _) = fit_robust(&pairs[..1], &truth, false).expect("one diamond panning");
        assert!(!known_zooming && known_panning);
        let seed = MapTransform::zoomed(MapView::Full, (0, 34), 2.37, (0.2, 0.2));
        let (t, scale_known) = fit_transform(&pairs[..1], &seed, true).expect("fit");
        assert!(!scale_known);
        let p = t.to_frame(marks[0].0, marks[0].1);
        assert!((p.0 - pairs[0].1.0).abs() < 1e-9 && (p.1 - pairs[0].1.1).abs() < 1e-9);
        assert!(fit_transform(&pairs[..1], &seed, false).expect("fit").1);
        // A pairing that implies a zoom outside 1–5 (two diamonds swapped) is a mismatch.
        let wrong = [(marks[0], pairs[1].1), (marks[1], pairs[0].1)];
        assert!(fit_transform(&wrong, &seed, true).is_none());
    }

    #[test]
    fn non_reference_placement_learns_marker_templates() {
        let mut pipeline = MapPipeline::new(true);
        let ref_p = mtc_vision::layout::Placement::new((0, 34), mtc_vision::layout::UiLayout::REFERENCE);
        pipeline.set_placement(&ref_p);
        assert!(pipeline.marker_templates.is_none(), "reference uses built-in templates");

        for (w, h, dpi, expect_px) in [(1280, 720, 96, 14.0), (2560, 1369, 96, 18.0), (2560, 1440, 120, 21.0), (2560, 1299, 192, 28.0)] {
            let layout = mtc_vision::layout::UiLayout { width: w, height: h, dpi };
            let other = mtc_vision::layout::Placement::new((0, 23), layout);
            assert_eq!(marker_label_px(layout), expect_px, "{w}x{h} dpi {dpi}");
            let mut full = MarkerReader::with_icon_scale(other.map_icon_scale(MapView::Full));
            let mut scope = MarkerReader::with_icon_scale(other.map_icon_scale(MapView::Scope));
            let (n_full, n_scope) = learn_marker_templates(&other, &mut full, &mut scope);
            assert!(n_full >= 40 && n_scope >= 40, "{w}x{h} dpi {dpi}: full={n_full}, scope={n_scope}");
            pipeline.set_placement(&other);
            assert_eq!(pipeline.marker_templates, Some((layout, [other.map_icon_scale(MapView::Full), other.map_icon_scale(MapView::Scope)])));
        }

        // Switching back to reference restores the built-in templates.
        pipeline.set_placement(&ref_p);
        assert!(pipeline.marker_templates.is_none());
    }

    /// Transparent top/bottom margins of a non-square map are masked out of the V1 signature so a
    /// moving 3D scene behind them does not look like a map view change, while changes inside the
    /// opaque map area still register as changed.
    #[test]
    fn opaque_mask_skips_transparent_margins_in_signature() {
        let (w, h) = (2560u32, 1368u32);
        let base = MapTransform::fixed(MapView::Full, (0, 34));
        // 64x64 RGBA reference with top/bottom 25% transparent (like Normandy Bocage).
        let mut rgba = vec![0u8; 64 * 64 * 4];
        for y in 16..48 {
            for x in 0..64 {
                rgba[(y * 64 + x) * 4 + 3] = 255;
            }
        }
        let mask = build_opaque_mask(64, 64, &rgba).expect("mask");
        let make_frame = |margin_luma: u8, map_luma: u8| {
            let mut data = vec![margin_luma; (w * h * 3) as usize];
            let y0 = (base.top + base.size * 0.25) as u32;
            let y1 = (base.top + base.size * 0.75) as u32;
            for y in y0..y1 {
                for x in (base.left as u32)..((base.left + base.size) as u32) {
                    let i = ((y * w + x) * 3) as usize;
                    data[i..i + 3].copy_from_slice(&[map_luma, map_luma, map_luma]);
                }
            }
            data
        };
        let f1 = make_frame(20, 100);
        let f2 = make_frame(230, 100);
        let f3 = make_frame(20, 140);
        let s1 = signature(&FrameView::rgb(&f1, w, h), &base, &base, Some(mask.as_slice()));
        let s2 = signature(&FrameView::rgb(&f2, w, h), &base, &base, Some(mask.as_slice()));
        let s3 = signature(&FrameView::rgb(&f3, w, h), &base, &base, Some(mask.as_slice()));
        assert!(signatures_close(&s1, &s2), "transparent 3D margin changes must be ignored");
        assert!(!signatures_close(&s1, &s3), "opaque map interior changes must be detected");
    }

    /// With tracked input and no wheel/pan since the last registration, a continuously changing V1
    /// picture (moving 3D scene behind a translucent map) reuses the known transform instead of
    /// returning `None` and starving marker reads; a right click immediately ends a post-release
    /// marker drag settle wait and accelerates minimap polling until confirmed.
    #[test]
    fn tracked_v1_does_not_starve_and_right_click_ends_post_release_drag() {
        let mut pipeline = MapPipeline::new(true);
        let map = mtc_maps::all().first().expect("a map");
        pipeline.set_current(map);
        let base = MapTransform::fixed(MapView::Full, (0, 34));
        pipeline.canvas.correct(base, Instant::now());
        pipeline.full_transform = Some(base);
        pipeline.view_dirty = false;
        pipeline.on_screen = Some(MapView::Full);
        pipeline.signature = vec![10.0; 36 * 36];

        // Even with a completely different luma picture on every frame, tracked steady V1 keeps
        // returning the transform instead of starving.
        let (w, h) = (2560u32, 1368u32);
        for v in [40u8, 120, 210] {
            let data = vec![v; (w * h * 3) as usize];
            let got = pipeline.register_full(&FrameView::rgb(&data, w, h), (0, 34), None, true);
            assert_eq!(got, Some((base, false)));
        }

        // Seed A1, begin & release a marker drag, then immediately right click A1: the post-release
        // drag wait ends at once and V3 switches to fast polling (`WATCH_INTERVAL_MS`).
        let p1 = base.to_frame(0.5, 0.5);
        let m1 = MarkerSighting { frame: p1, map: (0.5, 0.5), label: Some("A1".into()), complete: true, from_label: false };
        for k in 0..2 {
            pipeline.book.observe(&MapFrame { t_ms: 1000 + 100 * k, transform: base, markers: std::slice::from_ref(&m1), remove_hint: false, dragging: false, right_click: None, cursor: None, client_origin: (0, 34), spot_clear: None, spot_no_green: None, placed: None, right_clicked: None, left_clicked: None });
        }
        pipeline.begin_marker_drag("A1", p1, Instant::now());
        pipeline.release_marker_drag((p1.0 as i32, p1.1 as i32));
        assert!(pipeline.marker_dragging());
        pipeline.note_v1_right_click(p1, 1250);
        assert!(!pipeline.marker_dragging(), "post-release drag wait must end on right click");
        assert!(pipeline.book.has_pending_removal(1300));

        // Closed to V3: minimap polls every WATCH_INTERVAL_MS (100 ms) instead of 500 ms.
        let mini_cues = ViewCues { m_key_score: 0.9, ..ViewCues::NONE };
        assert!(pipeline.wanted(&mini_cues, (0, 34), 1300).is_some());
        assert!(pipeline.wanted(&mini_cues, (0, 34), 1350).is_none());
        assert!(pipeline.wanted(&mini_cues, (0, 34), 1400).is_some());

        // A stationary click-drag (unmoved) drops immediately on `end_still_marker_drag`.
        pipeline.on_screen = Some(MapView::Full);
        pipeline.begin_marker_drag("A1", p1, Instant::now());
        assert!(pipeline.marker_dragging());
        pipeline.end_still_marker_drag();
        assert!(!pipeline.marker_dragging());

        // Clicking "Clear all" below V1 does not start a pan or mark the V1 view moving/dirty.
        pipeline.last_motion = None;
        pipeline.view_dirty = false;
        let below_v1 = (base.left + 80.0, base.top + base.size + 25.0);
        pipeline.begin_pan(below_v1, Instant::now());
        pipeline.end_pan();
        assert!(!pipeline.v1_moving());
        assert!(!pipeline.view_dirty);
    }
}

#[cfg(test)]
mod retry_tests {
    use super::{RetiredStep, retry_until_in, try_retired_until_stop};
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    /// Map 1 comes on the first retry, map 2 on the third; the library is made again after each.
    #[test]
    fn pictures_are_retried_until_all_are_in() {
        let attempt = Cell::new(0usize);
        let have = RefCell::new(Vec::new());
        let rebuilds = Cell::new(0);
        retry_until_in(
            vec![1u32, 2],
            |a| {
                attempt.set(a + 1);
                Duration::ZERO
            },
            |m| {
                let arrives = (m == 1 && attempt.get() >= 1) || (m == 2 && attempt.get() >= 3);
                if arrives {
                    have.borrow_mut().push(m);
                }
                arrives
            },
            || {
                rebuilds.set(rebuilds.get() + 1);
                [1u32, 2].into_iter().filter(|m| !have.borrow().contains(m)).collect()
            },
        );
        assert_eq!(rebuilds.get(), 2);
        assert_eq!(attempt.get(), 3);
    }

    #[test]
    fn retired_probe_stops_on_first_failure_or_heavy_stall() {
        let mut tried = Vec::new();
        let mut rebuilds = 0;
        let arrived = try_retired_until_stop(
            &[1u32, 2, 3, 4],
            |&m| {
                tried.push(m);
                if m == 1 { RetiredStep::FailedStop } else { RetiredStep::Arrived }
            },
            || rebuilds += 1,
        );
        assert_eq!(tried, [1]);
        assert_eq!((arrived, rebuilds), (0, 0));

        let mut tried = Vec::new();
        let mut rebuilds = 0;
        let arrived = try_retired_until_stop(
            &[1u32, 2, 3, 4],
            |&m| {
                tried.push(m);
                match m {
                    1 => RetiredStep::AlreadyPresent,
                    2 => RetiredStep::Arrived,
                    3 => RetiredStep::ArrivedThenStop,
                    _ => RetiredStep::Arrived,
                }
            },
            || rebuilds += 1,
        );
        assert_eq!(tried, [1, 2, 3]);
        assert_eq!((arrived, rebuilds), (2, 2));
    }
}

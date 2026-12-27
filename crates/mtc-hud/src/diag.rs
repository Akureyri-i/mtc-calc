//! Diagnostic data, in two tiers.
//!
//! Statistics, sent only when the player has agreed: a line per shot and one record per run.
//! They hold plain numbers only: no screenshots, no player names, no key presses, no file paths,
//! and the only times are the day, how long the run lasted and, per shot, the seconds since start.
//! Each kind of record carries its own random id made at start, so the two kinds cannot be joined
//! and no run can be joined to another. The records wait in a file
//! (`pending.jsonl`) that a sender thread posts every `SEND_EVERY` and at exit, and that "View
//! data" opens; nothing is written while the player has not agreed.
//!
//! A problem report is made by the player on request and takes this run's records whatever the
//! sharing setting (`Diag::run_lines`).
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

/// Bumped when what is collected grows, so the startup question comes back for players who
/// agreed to an earlier version.
pub const RECORD_VERSION: u32 = 6;
/// Where the statistics go: the receiver on our own domain (`tools/diag/worker.js`; workers.dev
/// is blocked in mainland China). `MTC_DIAG_URL` overrides it, for a local test receiver.
const ENDPOINT: Option<&str> = Some("https://stats.mtc-calc.dev/");
pub const SEND_EVERY: Duration = Duration::from_secs(600);
/// The waiting file is kept under this size (the oldest lines go).
const PENDING_MAX_BYTES: u64 = 1 << 20;
/// One post stays within what the receiver takes (`tools/diag/worker.js`: 256 KB, 500 lines); the
/// waiting lines go in as many posts as they need.
const POST_MAX_BYTES: usize = 200 * 1024;
const POST_MAX_LINES: usize = 400;
/// The receiver takes lines of up to 16 KB; the run record is kept under this.
const RUN_LINE_MAX_BYTES: usize = 15 * 1024;

/// The folder of the waiting statistics and of problem reports.
pub fn dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MTC_DIAG_DIR") {
        return Some(PathBuf::from(dir));
    }
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("MTC Calculator").join("diagnostics"))
}

/// A random id for one kind of record in one run.
fn random_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

/// One shot, written when it is settled: its X seen and faded, or given up on.
#[derive(Clone, Debug, Serialize)]
pub struct ShotRecord {
    pub kind: &'static str,
    pub v: u32,
    pub run: String,
    pub app: &'static str,
    pub day: String,
    pub map: String,
    pub weapon: Option<String>,
    pub shell: Option<String>,
    pub charge: Option<String>,
    /// Where the shell came from: "card" (its loading card), "data" (the only shell flying so at
    /// the charge), "bar" (the ammo bar's icon), "hand" (picked in the shell list); and whether
    /// the charge was picked by hand.
    pub shell_source: Option<&'static str>,
    pub charge_by_hand: bool,
    /// The ammo slot (1-based) loaded or lit when the shot was fired.
    pub slot: Option<u8>,
    /// Number of shell types sharing the same trajectory that still fit when fired (1 when decided).
    pub ballistic_candidates: Option<u8>,
    /// The launch point used: constant measured for this weapon, barrel-pivot geometry ("model"),
    /// or borrowed from the named weapon.
    pub launch: Option<String>,
    /// The gun barrel's health ring as it was fired (0..1): below a half each shot leaves the
    /// barrel off its aim. Null when no gun ring showed or read (another seat, a vehicle without
    /// one, a translated interface).
    pub barrel: Option<f64>,
    /// The seat the player sat in when the gun's arrow was read ("gunner", "loader", "commander",
    /// "driver", "bow_gunner", "aa_gunner", "passenger").
    pub gun_seat: Option<&'static str>,
    /// Mean game frame interval (ms) during the shot's flight (or just before firing when none fell
    /// in flight); capped by the display refresh rate when the game runs faster than it.
    pub frame_ms: Option<f64>,
    pub elevation: Option<f64>,
    pub azimuth: Option<f64>,
    /// The readout was the one the shot was fired at.
    pub sure: bool,
    /// The gun (normalised map coordinates), the view its arrow was read on and its pixels a metre.
    pub gun: Option<[f64; 2]>,
    pub gun_view: Option<&'static str>,
    pub gun_px_per_m: Option<f64>,
    pub predicted: Option<[f64; 2]>,
    pub predicted_m: Option<f64>,
    pub predicted_s: Option<f64>,
    pub x: Option<[f64; 2]>,
    pub x_px_per_m: Option<f64>,
    /// Along and across the line of fire (m, beyond and right positive), landed late (s).
    pub along_m: Option<f64>,
    pub across_m: Option<f64>,
    pub late_s: Option<f64>,
    /// "screen": confirmed on screen; "backfill": a press the screen did not confirm, joined to
    /// its X afterwards; "press": such a press with a weapon fired from a pod or belt that no X
    /// joined (a round whose X went unseen, or a press that fired nothing).
    pub recorded: &'static str,
    /// "x": its X seen; "x_far": an X off the prediction near its line of fire (`x`, `along_m`
    /// and the rest from it); "no_x"; "no_x_under_icon": predicted under an objective icon;
    /// "no_prediction".
    pub outcome: &'static str,
    /// The record's number in this run (in the order shots settle, not as fired).
    pub n: u32,
    /// When it was fired: seconds since the calculator started.
    pub fired_s: f64,
    /// How far the readout moved over the 2 s before the shot (degrees).
    pub elevation_moved: Option<f64>,
    pub azimuth_moved: Option<f64>,
    /// Since the previous shot: changes of the player's seat, entries into the driver's seat,
    /// UPDATE GUN presses and how far the arrow moved (m).
    pub seat_changes: u32,
    pub driver_entries: u32,
    pub gun_updates: u32,
    pub gun_moved_m: Option<f64>,
    /// The solution's gun position: how far from the arrow at the shot (m), and how many shots
    /// were fired before this one since it last changed.
    pub solution_gun_off_m: Option<f64>,
    pub gun_age: Option<u32>,
    /// The selected target (normalised map coordinates) and the elevation and azimuth the solution
    /// gave for it.
    pub target: Option<[f64; 2]>,
    pub aim_elevation: Option<f64>,
    pub aim_azimuth: Option<f64>,
    /// Fired on the "low" or the "high" arc to its predicted landing.
    pub arc: Option<&'static str>,
    /// With a prediction: "objects" when the heightmap's trees and houses, which the prediction
    /// leaves out, meet its path short of the landing (`objects_m` from the gun), "clear" when
    /// they do not, "no_layer" on a map without a terrain layer (the prediction counts them).
    pub path: Option<&'static str>,
    pub objects_m: Option<f64>,
    /// Trajectory arc length (m) from launch to the predicted landing.
    pub path_m: Option<f64>,
    /// Data version of the map's ground and obstacle file when used; null on other maps.
    pub world: Option<u32>,
    /// What the predicted landing comes down on ("ground", "water", or an obstacle kind) when
    /// using the map's own ground and obstacle data.
    pub lands_on: Option<&'static str>,
    /// The first destructible obstacle along the path and how far its box sits from the line (m).
    pub may_kind: Option<&'static str>,
    pub may_gap_m: Option<f64>,
    /// A cluster shell's bomblets as the map views showed them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swarm: Option<SwarmRecord>,
}

/// A cluster shell's bomblets as the map views showed them (`mtc_vision::map::swarm::Swarm`):
/// where their Xs came down around the predicted landing and when, for working out later how
/// they spread.
#[derive(Clone, Debug, Serialize)]
pub struct SwarmRecord {
    /// How far to either side of the line of fire the data puts them (m).
    pub half_width_m: f64,
    /// Yellow seen (m² of map); none: the views showed none while they were due.
    pub area_m2: f64,
    /// Its centre from the predicted landing, along the line of fire (beyond positive) and across
    /// it (right positive), m; its 5, 25, 50, 75 and 95 % points along and 5, 50, 95 % across.
    pub along_m: f64,
    pub across_m: f64,
    pub along_q: [f64; 5],
    pub across_q: [f64; 3],
    /// When the first and the last of it showed, from the predicted landing (s).
    pub first_s: f64,
    pub last_s: f64,
    /// Where it showed: [along cell, across cell, first showed (tenths of a second from the
    /// predicted landing), area m²], cells `cell_m` wide.
    pub cell_m: f64,
    pub cells: Vec<[i32; 4]>,
    /// Frames read while it was due, the views ("V1", "V2", "V3"), the finest one's metres per
    /// pixel, the X's side there (m) and the share of the yellow at the view's edge.
    pub frames: u32,
    pub views: Vec<&'static str>,
    pub m_per_px: f64,
    pub glyph_m: f64,
    pub clipped: f64,
    /// Its first bomblet's X (what an ordinary shell's landing would be): along, across (m).
    pub first_x_m: Option<[f64; 2]>,
    /// Predicted 90 % footprint: length along the line of fire, width across it, and centre offset
    /// along the line from the predicted landing (m).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predicted_length_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predicted_width_m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predicted_centre_m: Option<f64>,
}

/// A pick the player made by hand in the shell list: what ("shell", "charge", "gun"), the gun, the
/// slot (1-based), the pick (`None`: back to what is read), what was read and the slot's card text
/// (for a gun: the weapon label read); the seat the loading UI showed then ("gunner", "loader")
/// and where the shell read came from ("card": its card's name, "data": the only shell flying so
/// at the charge, "bar": the ammo bar's icon, as with a teammate loading).
#[derive(Clone, Debug, Serialize)]
pub struct ManualPick {
    pub what: &'static str,
    pub weapon: Option<String>,
    pub slot: Option<u32>,
    pub picked: Option<String>,
    pub read: Option<String>,
    pub card: Option<String>,
    pub seat: Option<&'static str>,
    pub source: Option<&'static str>,
}

/// Picks by hand kept per run record.
const MANUAL_PICKS_KEPT: usize = 100;

/// What a 5 s report measured (`stats::Stats::maybe_report`).
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub cpu_cores: f64,
    pub working_set_mb: f64,
    pub heap_mb: f64,
    /// The private bytes, video memory (local, shared; `None` where DXGI does not say), the height
    /// layers' resident pages and the readback's staging textures (MB).
    pub private_mb: f64,
    pub video_mb: Option<(f64, f64)>,
    pub heights_resident_mb: f64,
    pub staging_mb: f64,
    /// Readout decodes done, and skipped for text the same as on the frame last decoded.
    pub readout_decoded: u32,
    pub readout_reused: u32,
    pub game_frame_ms: f64,
    pub latency_p50_ms: f64,
    pub read: u64,
    pub unreadable: u64,
    pub absent: u64,
    /// Each part of the frame callback (cores).
    pub parts: Vec<(&'static str, f64)>,
}

/// One display configuration the run was in.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ConfigRecord {
    pub client: [u32; 2],
    pub scaling_pct: u32,
    pub monitor: Option<[i32; 2]>,
    /// Refresh rate (Hz) of the display holding the game window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_hz: Option<u32>,
    pub minutes: f64,
    /// The minimap's and the full map's containers found on screen less the rules' (left, top,
    /// side; px).
    pub minimap_found: Option<[f64; 3]>,
    pub full_map_found: Option<[f64; 3]>,
    /// The countdown bar found on screen (reference geometry: x0, y0, x1, y1).
    pub countdown: Option<[i32; 4]>,
    /// The angle readout's text scale found on screen (times the rule's), its value-line offset (px)
    /// and the decode's cost, when the rule read it poorly.
    pub readout_fit: Option<[f64; 3]>,
    /// The loading cards' text size found on screen (times the configuration's table size), when
    /// not the table's.
    pub card_text: Option<f64>,
    /// The whole picture found off where the window geometry puts the client (px), the weapon box
    /// with its group and the angle readout off their rules (rows at the reference geometry) and
    /// the full map's hint row off its rule (px), when they were.
    pub picture_offset: Option<[i32; 2]>,
    pub bottom_shift: Option<i32>,
    pub readout_rows: Option<i32>,
    pub hint_shift: Option<[i32; 2]>,
    /// Elements that should have shown and were not found for a while (`missing::MissingWatch`):
    /// how many times, by element.
    pub missing: BTreeMap<&'static str, u32>,
    /// How often each recognizer found and read what it looks for at this configuration.
    #[serde(skip_serializing_if = "HealthRecord::is_empty")]
    pub health: HealthRecord,
}

/// How often each recognizer found and read what it looks for at one display configuration,
/// counted over the run: what tells a configuration the recognizers were not made for.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HealthRecord {
    /// Map identification tries: objective letters read (none, one, two or more), and what came
    /// of each (decided by the objective layout, by the thumbnails, the current map kept, nothing).
    pub objective_letters: [u32; 3],
    pub identification: [u32; 4],
    /// Full and scope map reads: markers found, and of them with a whole label.
    pub markers: [u32; 2],
    /// Map reads on the minimap, the full map and the scope map: reads, and with the player's
    /// arrow found whole.
    pub arrow: [[u32; 2]; 3],
    /// Readout reads while the gunner's ammo bar shows: read, seen but not made out, not found.
    pub readout_at_gunner: [u32; 3],
    /// Weapon box labels read: matching a weapon in the data, not.
    pub weapon_labels: [u32; 2],
    /// Loading menus read: cards shown, and of them read.
    pub cards: [u32; 2],
    /// Reads of the count under the gunner's lit slot (artillery): read, not made out, and a drop
    /// read too fast to be rounds fired (taken as a misread).
    pub slot_count: [u32; 3],
    /// Problems shown to the player (`status::Problem::ALL`: Roblox elevated, game text not
    /// English, readout not found at the gunner seat, map data not downloaded, map not
    /// recognised): times each came up, and times it went away again.
    pub status: [[u32; 2]; 5],
}

/// One recognizer outcome for `HealthRecord`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Health {
    ObjectiveLetters(usize),
    /// 0 by the objective layout, 1 by the thumbnails, 2 the current map kept, 3 nothing decided.
    Identification(usize),
    Markers(u32, u32),
    /// View (0 minimap, 1 full map, 2 scope map) and whether the arrow was found whole.
    Arrow(usize, bool),
    /// 0 read, 1 seen but not made out, 2 not found.
    ReadoutAtGunner(usize),
    WeaponLabel(bool),
    Cards(u32, u32),
    /// 0 read, 1 not made out, 2 a drop taken as a misread.
    SlotCount(usize),
    /// A problem (`status::Problem::ALL` index) came up (`true`) or went away.
    Status(usize, bool),
}

impl HealthRecord {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn add(&mut self, h: Health) {
        match h {
            Health::ObjectiveLetters(n) => self.objective_letters[n.min(2)] += 1,
            Health::Identification(k) => self.identification[k.min(3)] += 1,
            Health::Markers(found, whole) => {
                self.markers[0] += found;
                self.markers[1] += whole;
            }
            Health::Arrow(view, found) => {
                let v = &mut self.arrow[view.min(2)];
                v[0] += 1;
                v[1] += u32::from(found);
            }
            Health::ReadoutAtGunner(k) => self.readout_at_gunner[k.min(2)] += 1,
            Health::WeaponLabel(matched) => self.weapon_labels[usize::from(!matched)] += 1,
            Health::Cards(shown, read) => {
                self.cards[0] += shown;
                self.cards[1] += read;
            }
            Health::SlotCount(k) => self.slot_count[k.min(2)] += 1,
            Health::Status(problem, came) => self.status[problem.min(4)][usize::from(!came)] += 1,
        }
    }
}

/// Counted over the run.
#[derive(Clone, Debug, Default)]
struct Counts {
    reports: Vec<Report>,
    configs: Vec<ConfigRecord>,
    current_config: Option<usize>,
    config_since: Option<Instant>,
    weapons: BTreeMap<String, u32>,
    unknown_weapon_labels: BTreeMap<String, u32>,
    maps: BTreeMap<String, String>,
    /// The map last recognised, and the readout's frames counted under each map.
    current_map: Option<String>,
    readout_by_map: BTreeMap<String, [u64; 3]>,
    loads: u32,
    shots: BTreeMap<&'static str, u32>,
    seat_reads: u32,
    seat_own_found: u32,
    manual_picks: Vec<ManualPick>,
}

/// The run's record, built when it is sent or viewed.
#[derive(Clone, Debug, Serialize)]
pub struct RunRecord {
    pub kind: &'static str,
    pub v: u32,
    pub run: String,
    pub app: &'static str,
    pub day: String,
    pub windows: Option<String>,
    pub gpu: Option<String>,
    pub cpu_threads: Option<usize>,
    pub minutes: f64,
    pub configs: Vec<ConfigRecord>,
    /// The process's CPU (cores): mean and 95th percentile of the 5 s reports, and each part's mean.
    pub cpu_mean: Option<f64>,
    pub cpu_p95: Option<f64>,
    pub cpu_parts: BTreeMap<&'static str, f64>,
    pub working_set_max_mb: Option<f64>,
    pub heap_max_mb: Option<f64>,
    /// What the memory was made of at the 5 s report with the largest working set.
    pub memory_at_peak: Option<MemoryAtPeak>,
    pub game_frame_ms_median: Option<f64>,
    pub latency_ms_median: Option<f64>,
    /// Frames with the angle readout read, unreadable, absent; and so under each map, counted from
    /// its recognition until the next map's.
    pub readout: [u64; 3],
    pub readout_by_map: BTreeMap<String, [u64; 3]>,
    /// Readout decodes done, and reused for text unchanged since the frame last decoded.
    pub readout_decodes: [u64; 2],
    /// Weapons recognised (data names) and labels not recognised (the game's text) with counts.
    pub weapons: BTreeMap<String, u32>,
    pub unknown_weapon_labels: BTreeMap<String, u32>,
    /// Maps recognised and how.
    pub maps: BTreeMap<String, String>,
    pub loads: u32,
    /// Shots by how they settled (`ShotRecord::outcome`, `recorded`).
    pub shots: BTreeMap<&'static str, u32>,
    pub seat_reads: u32,
    pub seat_own_found: u32,
    /// Shells, charges and guns the player picked by hand (`ManualPick`).
    pub manual_picks: Vec<ManualPick>,
    pub settings: BTreeMap<&'static str, String>,
    pub panics: u32,
    /// The map data is carried inside the program (the build with the `bundle` feature).
    pub bundled_maps: bool,
    /// What the map data downloads did (`mtc_maps::DownloadSummary`).
    pub downloads: mtc_maps::DownloadSummary,
    /// How the Roblox window is captured (`CaptureRecord`); absent before a capture started.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<CaptureRecord>,
}

/// How the Roblox window is captured: "window" (the window named directly), "picker" (the player
/// picked it in the system's picker because naming it failed) or "failed" (no capture started),
/// with the error codes naming it and the picker gave.
#[derive(Clone, Debug, Serialize)]
pub struct CaptureRecord {
    pub way: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picker_error: Option<String>,
}

static CAPTURE: Mutex<Option<CaptureRecord>> = Mutex::new(None);

/// Notes how the capture captures the window (`RunRecord::capture`).
pub fn note_capture(way: &'static str, window_error: Option<String>, picker_error: Option<String>) {
    if let Ok(mut capture) = CAPTURE.lock() {
        *capture = Some(CaptureRecord { way, window_error, picker_error });
    }
}

/// The one record a run whose capture never started sends, when the player says yes in the
/// message or shares statistics: besides what every record has (kind, version, a random id, the
/// day), the Windows version, the graphics card makers and kinds, and the error codes; nothing
/// else. A run record in shape, as the receiver takes (`tools/diag/worker.js`).
#[derive(Serialize)]
struct CaptureFailureRecord {
    kind: &'static str,
    v: u32,
    run: String,
    app: &'static str,
    day: String,
    windows: Option<String>,
    gpu: Option<String>,
    capture: CaptureRecord,
}

/// The capture failure record as its line.
pub fn capture_failure_line(window_error: Option<String>, picker_error: Option<String>) -> String {
    let record = CaptureFailureRecord {
        kind: "run",
        v: RECORD_VERSION,
        run: random_id(),
        app: env!("CARGO_PKG_VERSION"),
        day: crate::logfile::utc_day(),
        windows: windows_version(),
        gpu: gpu_class(),
        capture: CaptureRecord { way: "failed", window_error, picker_error },
    };
    serde_json::to_string(&record).expect("capture failure record")
}

/// Posts the capture failure record now (a few seconds at most); nothing is kept if it fails.
pub fn send_capture_failure(window_error: Option<String>, picker_error: Option<String>) {
    let Some(url) = std::env::var("MTC_DIAG_URL").ok().or_else(|| ENDPOINT.map(str::to_owned)) else { return };
    let body = capture_failure_line(window_error, picker_error) + "\n";
    match post(&url, &body) {
        Ok(_) => log::info!("Statistics: the capture failure record sent"),
        Err(error) => log::info!("Statistics: the capture failure record not sent ({error})"),
    }
}

/// One report's memory, in MB (`RunRecord::memory_at_peak`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct MemoryAtPeak {
    pub working_set: f64,
    pub private: f64,
    pub heap: f64,
    pub heights_resident: f64,
    pub staging: f64,
    pub video_local: Option<f64>,
    pub video_shared: Option<f64>,
}

static PANICS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// What the pipelines saw that the run record counts, noted where it happens and taken by the
/// frame loop (`Diag::take_events`).
#[derive(Clone, Debug)]
pub enum Event {
    Weapon(String),
    /// A weapon label read in full that no weapon in the data matches (the game's text).
    UnknownLabel(String),
    /// A map recognised, and how.
    Map(String, &'static str),
    Load,
    /// A seat menu read, and whether the player's own row was found in it.
    SeatRead(bool),
    /// A map container found on screen (the full map's or the minimap's) less the rule's.
    Container(bool, [f64; 3]),
    Countdown((i32, i32, i32, i32)),
    /// The readout's text scale (times the rule's), value-line offset and decode cost found on screen.
    ReadoutFit(f32, i32, u32),
    /// The cards' text size settled on at this configuration (times the table size).
    #[allow(dead_code)]
    CardText(f32),
    /// The picture found off the window geometry (px).
    PictureOffset((i32, i32)),
    /// The bottom group found off its rule (rows, reference geometry).
    BottomShift(i32),
    ReadoutRows(i32),
    Health(Health),
    /// The full map's hint row found off its rule (px).
    HintShift((i32, i32)),
    /// An element that should show not found for a while (its name).
    Missing(&'static str),
    ManualPick(ManualPick),
}

static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());

/// Notes an event for the run record (dropped past 10 000 untaken, as in a replay).
pub fn note(event: Event) {
    if let Ok(mut events) = EVENTS.lock()
        && events.len() < 10_000
    {
        events.push(event);
    }
}

/// Counts panics for the run record (the message still goes to the log).
pub fn count_panics() {
    // Into the log (and, in development builds, onto the console through it).
    std::panic::set_hook(Box::new(|info| {
        PANICS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        log::error!("thread '{}' {info}", std::thread::current().name().unwrap_or("unnamed"));
    }));
}

pub struct Diag {
    started: Instant,
    shot_id: String,
    run_id: String,
    day: String,
    /// The player agreed to send them.
    sharing: bool,
    shots: Vec<ShotRecord>,
    counts: Counts,
    pending: Option<PathBuf>,
    /// The waiting file is written by the frame loop and emptied by the sender.
    file_lock: Arc<Mutex<()>>,
    last_send: Instant,
    sending: Option<std::thread::JoinHandle<()>>,
    env: (Option<String>, Option<String>, Option<usize>),
}

impl Diag {
    pub fn new(sharing: bool) -> Self {
        let pending = dir().map(|d| d.join("pending.jsonl"));
        Self {
            started: Instant::now(),
            shot_id: random_id(),
            run_id: random_id(),
            day: crate::logfile::utc_day(),
            sharing,
            shots: Vec::new(),
            counts: Counts::default(),
            pending,
            file_lock: Arc::new(Mutex::new(())),
            last_send: Instant::now(),
            sending: None,
            env: (windows_version(), gpu_class(), std::thread::available_parallelism().ok().map(|n| n.get())),
        }
    }

    /// The player turned sharing on or off; off empties the waiting file.
    pub fn set_sharing(&mut self, on: bool) {
        self.sharing = on;
        if !on && let Some(path) = &self.pending {
            let _guard = self.file_lock.lock();
            let _ = std::fs::remove_file(path);
        }
    }

    pub fn day(&self) -> &str {
        &self.day
    }

    /// A settled shot (its run id and day filled in here).
    pub fn add_shot(&mut self, mut record: ShotRecord) {
        record.run.clone_from(&self.shot_id);
        record.day.clone_from(&self.day);
        *self.counts.shots.entry(record.outcome).or_default() += 1;
        *self.counts.shots.entry(record.recorded).or_default() += 1;
        if self.sharing {
            self.append(&[serde_json::to_string(&record).expect("shot record")]);
        }
        self.shots.push(record);
    }

    pub fn add_report(&mut self, report: Report) {
        if let Some(map) = &self.counts.current_map {
            let counts = self.counts.readout_by_map.entry(map.clone()).or_default();
            counts[0] += report.read;
            counts[1] += report.unreadable;
            counts[2] += report.absent;
        }
        self.counts.reports.push(report);
    }

    /// The events noted since the last call.
    pub fn take_events(&mut self) {
        let events = EVENTS.lock().map(|mut e| std::mem::take(&mut *e)).unwrap_or_default();
        for event in events {
            match event {
                Event::Weapon(name) => self.weapon(&name),
                Event::UnknownLabel(text) => self.unknown_weapon_label(&text),
                Event::Map(id, how) => self.map(&id, how),
                Event::Load => self.load(),
                Event::SeatRead(own) => self.seat_read(own),
                Event::Container(full, diff) => self.container_found(full, diff),
                Event::Countdown(interior) => self.countdown_found(interior),
                Event::ReadoutFit(factor, dy, cost) => self.with_config(|c| c.readout_fit = Some([f64::from(factor), f64::from(dy), f64::from(cost)])),
                Event::CardText(factor) => self.with_config(|c| c.card_text = Some((f64::from(factor) * 100.0).round() / 100.0)),
                Event::PictureOffset(o) => self.with_config(|c| c.picture_offset = Some([o.0, o.1])),
                Event::BottomShift(rows) => self.with_config(|c| c.bottom_shift = Some(rows)),
                Event::ReadoutRows(rows) => self.with_config(|c| c.readout_rows = Some(rows)),
                Event::Health(h) => self.with_config(|c| c.health.add(h)),
                Event::HintShift(s) => self.with_config(|c| c.hint_shift = Some([s.0, s.1])),
                Event::Missing(element) => self.with_config(|c| *c.missing.entry(element).or_default() += 1),
                Event::ManualPick(pick) => {
                    if self.counts.manual_picks.len() < MANUAL_PICKS_KEPT {
                        self.counts.manual_picks.push(pick);
                    }
                }
            }
        }
    }

    /// The display configuration on screen now (client size, DPI, monitor size, refresh rate).
    pub fn config(&mut self, client: (u32, u32), dpi: u32, monitor: Option<(i32, i32)>, display_hz: Option<u32>) {
        let key = ([client.0, client.1], dpi * 100 / 96);
        let now = Instant::now();
        let index = match self.counts.configs.iter().position(|c| (c.client, c.scaling_pct) == key) {
            Some(i) => {
                if display_hz.is_some() {
                    self.counts.configs[i].display_hz = display_hz;
                }
                i
            }
            None => {
                self.counts.configs.push(ConfigRecord { client: key.0, scaling_pct: key.1, monitor: monitor.map(|m| [m.0, m.1]), display_hz, ..Default::default() });
                self.counts.configs.len() - 1
            }
        };
        if self.counts.current_config != Some(index) {
            self.close_config(now);
            self.counts.current_config = Some(index);
            self.counts.config_since = Some(now);
        }
    }

    fn close_config(&mut self, now: Instant) {
        if let (Some(i), Some(since)) = (self.counts.current_config, self.counts.config_since) {
            self.counts.configs[i].minutes += now.saturating_duration_since(since).as_secs_f64() / 60.0;
            self.counts.config_since = Some(now);
        }
    }

    /// A map container found on screen for the configuration on screen (less the rule's).
    /// Changes the record of the configuration the run is in.
    fn with_config(&mut self, change: impl FnOnce(&mut ConfigRecord)) {
        if let Some(i) = self.counts.current_config {
            change(&mut self.counts.configs[i]);
        }
    }

    pub fn container_found(&mut self, full_map: bool, diff: [f64; 3]) {
        if let Some(i) = self.counts.current_config {
            let c = &mut self.counts.configs[i];
            if full_map { c.full_map_found = Some(diff) } else { c.minimap_found = Some(diff) }
        }
    }

    pub fn countdown_found(&mut self, interior: (i32, i32, i32, i32)) {
        if let Some(i) = self.counts.current_config {
            self.counts.configs[i].countdown = Some([interior.0, interior.1, interior.2, interior.3]);
        }
    }

    pub fn weapon(&mut self, name: &str) {
        *self.counts.weapons.entry(name.to_owned()).or_default() += 1;
    }

    pub fn unknown_weapon_label(&mut self, text: &str) {
        let n = self.counts.unknown_weapon_labels.len();
        if n < 20 || self.counts.unknown_weapon_labels.contains_key(text) {
            *self.counts.unknown_weapon_labels.entry(text.to_owned()).or_default() += 1;
        }
    }

    pub fn map(&mut self, id: &str, how: &str) {
        self.counts.maps.insert(id.to_owned(), how.to_owned());
        self.counts.current_map = Some(id.to_owned());
    }

    pub fn load(&mut self) {
        self.counts.loads += 1;
    }

    pub fn seat_read(&mut self, own_found: bool) {
        self.counts.seat_reads += 1;
        self.counts.seat_own_found += u32::from(own_found);
    }

    /// The run's record now.
    pub fn run_record(&mut self, settings: BTreeMap<&'static str, String>) -> RunRecord {
        self.close_config(Instant::now());
        let reports = &self.counts.reports;
        let mut cpus: Vec<f64> = reports.iter().map(|r| r.cpu_cores).collect();
        cpus.sort_by(f64::total_cmp);
        let median = |mut v: Vec<f64>| -> Option<f64> {
            v.retain(|x| x.is_finite());
            v.sort_by(f64::total_cmp);
            v.get(v.len() / 2).copied()
        };
        let mut parts: BTreeMap<&'static str, f64> = BTreeMap::new();
        for r in reports {
            for &(name, cores) in &r.parts {
                *parts.entry(name).or_default() += cores / reports.len() as f64;
            }
        }
        let round = |x: f64| (x * 10_000.0).round() / 10_000.0;
        RunRecord {
            kind: "run",
            v: RECORD_VERSION,
            run: self.run_id.clone(),
            app: env!("CARGO_PKG_VERSION"),
            day: self.day.clone(),
            windows: self.env.0.clone(),
            gpu: self.env.1.clone(),
            cpu_threads: self.env.2,
            minutes: (self.started.elapsed().as_secs_f64() / 60.0 * 10.0).round() / 10.0,
            configs: self.counts.configs.iter().map(|c| ConfigRecord { minutes: (c.minutes * 10.0).round() / 10.0, ..c.clone() }).collect(),
            cpu_mean: (!cpus.is_empty()).then(|| round(cpus.iter().sum::<f64>() / cpus.len() as f64)),
            cpu_p95: cpus.get(((cpus.len().max(1) - 1) as f64 * 0.95) as usize).copied().map(round),
            cpu_parts: parts.into_iter().map(|(k, v)| (k, round(v))).collect(),
            working_set_max_mb: reports.iter().map(|r| r.working_set_mb).reduce(f64::max).map(f64::round),
            heap_max_mb: reports.iter().map(|r| r.heap_mb).reduce(f64::max).map(f64::round),
            memory_at_peak: reports.iter().max_by(|a, b| a.working_set_mb.total_cmp(&b.working_set_mb)).map(|r| {
                let mb = |x: f64| (x * 10.0).round() / 10.0;
                MemoryAtPeak {
                    working_set: mb(r.working_set_mb),
                    private: mb(r.private_mb),
                    heap: mb(r.heap_mb),
                    heights_resident: mb(r.heights_resident_mb),
                    staging: mb(r.staging_mb),
                    video_local: r.video_mb.map(|v| mb(v.0)),
                    video_shared: r.video_mb.map(|v| mb(v.1)),
                }
            }),
            game_frame_ms_median: median(reports.iter().map(|r| r.game_frame_ms).collect()).map(|x| (x * 10.0).round() / 10.0),
            latency_ms_median: median(reports.iter().map(|r| r.latency_p50_ms).collect()).map(|x| (x * 10.0).round() / 10.0),
            readout: [reports.iter().map(|r| r.read).sum(), reports.iter().map(|r| r.unreadable).sum(), reports.iter().map(|r| r.absent).sum()],
            readout_by_map: self.counts.readout_by_map.clone(),
            readout_decodes: [reports.iter().map(|r| u64::from(r.readout_decoded)).sum(), reports.iter().map(|r| u64::from(r.readout_reused)).sum()],
            weapons: self.counts.weapons.clone(),
            unknown_weapon_labels: self.counts.unknown_weapon_labels.clone(),
            maps: self.counts.maps.clone(),
            loads: self.counts.loads,
            shots: self.counts.shots.clone(),
            seat_reads: self.counts.seat_reads,
            seat_own_found: self.counts.seat_own_found,
            manual_picks: self.counts.manual_picks.clone(),
            settings,
            panics: PANICS.load(std::sync::atomic::Ordering::Relaxed),
            bundled_maps: crate::bundle::FILES.iter().any(|(p, _)| p.starts_with("maps/")),
            downloads: mtc_maps::download_summary(),
            capture: CAPTURE.lock().ok().and_then(|c| c.clone()),
        }
    }

    /// This run's records as lines (the problem report).
    pub fn run_lines(&mut self, settings: BTreeMap<&'static str, String>) -> Vec<String> {
        let mut lines: Vec<String> = self.shots.iter().map(|s| serde_json::to_string(s).expect("shot record")).collect();
        lines.push(fitted_run_line(self.run_record(settings)));
        lines
    }

    fn append(&self, lines: &[String]) {
        let Some(path) = &self.pending else { return };
        let _guard = self.file_lock.lock();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        append_capped(path, lines);
    }

    /// Writes what would be sent now into a text file and returns it ("View data").
    pub fn view_file(&mut self, settings: BTreeMap<&'static str, String>) -> Option<PathBuf> {
        let dir = dir()?;
        std::fs::create_dir_all(&dir).ok()?;
        let waiting = self.pending.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let run = serde_json::to_string_pretty(&self.run_record(settings)).ok()?;
        let state = if self.sharing { "Sharing is on: these are sent every 10 minutes and when the calculator closes." } else { "Sharing is off: nothing is written or sent. This is what would be sent." };
        let shots = if waiting.is_empty() { "(none waiting)".to_owned() } else { waiting };
        let text = format!("{state}\nOne line per shot, then this run's record. Plain numbers only: no screenshots, no player names, no key presses, no file paths; the only times are the day, how many minutes the run lasted and, per shot, the seconds since the calculator started.\n\n== Shots waiting ==\n{shots}\n\n== This run ==\n{run}\n");
        let path = dir.join("to-send.txt");
        std::fs::write(&path, text).ok()?;
        Some(path)
    }

    /// Every `SEND_EVERY`, and at exit (`last`): this run's record and the waiting shots posted in
    /// the background; what fails to go stays for the next time.
    pub fn maybe_send(&mut self, settings: impl FnOnce() -> BTreeMap<&'static str, String>, last: bool) {
        if !self.sharing || (!last && self.last_send.elapsed() < SEND_EVERY) {
            return;
        }
        self.last_send = Instant::now();
        let Some(url) = std::env::var("MTC_DIAG_URL").ok().or_else(|| ENDPOINT.map(str::to_owned)) else { return };
        let Some(path) = self.pending.clone() else { return };
        if self.sending.as_ref().is_some_and(|t| !t.is_finished()) {
            return;
        }
        let run = fitted_run_line(self.run_record(settings()));
        let waiting = {
            let _guard = self.file_lock.lock();
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let _ = std::fs::remove_file(&path);
            text
        };
        let lock = self.file_lock.clone();
        let handle = std::thread::Builder::new()
            .name("diag-send".to_owned())
            .spawn(move || {
                let mut lines: Vec<String> = waiting.lines().map(str::to_owned).collect();
                lines.push(run.clone());
                let (mut sent, mut kept) = (0, Vec::new());
                for lines in posts(lines) {
                    // After a failed post the rest waits for the next time.
                    if kept.is_empty() {
                        match post(&url, &(lines.join("\n") + "\n")) {
                            Ok(_) => {
                                sent += lines.len();
                                continue;
                            }
                            Err(error) => log::info!("Statistics: not sent ({error}), trying again later"),
                        }
                    }
                    kept.extend(lines);
                }
                if sent > 0 {
                    log::info!("Statistics: sent {sent} lines");
                }
                // The run record is made afresh each time.
                kept.retain(|l| *l != run);
                if !kept.is_empty() {
                    let _guard = lock.lock();
                    append_capped(&path, &kept);
                }
            })
            .ok();
        self.sending = handle;
        if last && let Some(t) = self.sending.take() {
            // At exit: a few seconds for the last post.
            let deadline = Instant::now() + Duration::from_secs(5);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// Posts records with the checksum of this program's file, by which the receiver takes the ones of
/// released builds only: another build can count and work out differently what it records. The
/// checksum is every player's of a version, in no record, and not kept by the receiver.
fn post(url: &str, body: &str) -> Result<ureq::Response, Box<ureq::Error>> {
    static PROGRAM: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let program = PROGRAM.get_or_init(|| std::env::current_exe().and_then(|exe| mtc_maps::sha256_file(&exe)).unwrap_or_default());
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(20)).build();
    agent.post(url).set("Content-Type", "application/x-ndjson").set("X-Program", program).send_string(body).map_err(Box::new)
}

/// The run record as one line within `RUN_LINE_MAX_BYTES` (the receiver refuses longer lines): when
/// it is longer, the configuration used least loses its recognizer counts and then goes, and so on
/// up; the one used most stays, its counts last.
fn fitted_run_line(mut record: RunRecord) -> String {
    let line = |r: &RunRecord| serde_json::to_string(r).expect("run record");
    let mut text = line(&record);
    while text.len() > RUN_LINE_MAX_BYTES {
        let least = record.configs.iter().enumerate().min_by(|a, b| a.1.minutes.total_cmp(&b.1.minutes)).map(|(i, _)| i);
        match least {
            Some(i) if !record.configs[i].health.is_empty() => record.configs[i].health = HealthRecord::default(),
            Some(i) if record.configs.len() > 1 => {
                record.configs.remove(i);
            }
            _ => break,
        }
        text = line(&record);
    }
    text
}

/// `lines` split into posts within `POST_MAX_LINES` and `POST_MAX_BYTES`, in order.
fn posts(lines: Vec<String>) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    let mut size = 0;
    for line in lines {
        let len = line.len() + 1;
        match out.last_mut() {
            Some(post) if post.len() < POST_MAX_LINES && size + len <= POST_MAX_BYTES => {
                size += len;
                post.push(line);
            }
            _ => {
                size = len;
                out.push(vec![line]);
            }
        }
    }
    out
}

/// Appends lines to the waiting file, dropping its oldest half when it grows past the cap.
fn append_capped(path: &Path, lines: &[String]) {
    use std::io::Write;
    if lines.is_empty() {
        return;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > PENDING_MAX_BYTES)
        && let Ok(text) = std::fs::read_to_string(path)
    {
        let kept: Vec<&str> = text.lines().collect();
        let _ = std::fs::write(path, kept[kept.len() / 2..].join("\n") + "\n");
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        for line in lines {
            let _ = writeln!(f, "{line}");
        }
    }
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
}

#[repr(C)]
struct OsVersionInfo {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    csd: [u16; 128],
}

/// "Windows 11 (26200)": the major version and build.
pub fn windows_version() -> Option<String> {
    let (major, build) = windows_build()?;
    let name = if major == 10 && build >= 22_000 { "Windows 11" } else if major == 10 { "Windows 10" } else { "Windows" };
    Some(format!("{name} ({build})"))
}

/// The Windows major version and build number.
pub fn windows_build() -> Option<(u32, u32)> {
    let mut info = OsVersionInfo { size: size_of::<OsVersionInfo>() as u32, major: 0, minor: 0, build: 0, platform: 0, csd: [0; 128] };
    if unsafe { RtlGetVersion(&mut info) } != 0 {
        return None;
    }
    Some((info.major, info.build))
}

/// The graphics adapters by kind only ("NVIDIA dedicated + Intel integrated"): no model, so the
/// hardware does not single anyone out.
fn gpu_class() -> Option<String> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    let mut kinds = Vec::new();
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else { continue };
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let vendor = match desc.VendorId {
            0x10DE => "NVIDIA",
            0x1002 => "AMD",
            0x8086 => "Intel",
            _ => "other",
        };
        let kind = if desc.DedicatedVideoMemory >= 1 << 30 { "dedicated" } else { "integrated" };
        kinds.push(format!("{vendor} {kind}"));
    }
    (!kinds.is_empty()).then(|| kinds.join(" + "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_lines_go_in_posts_the_receiver_takes() {
        // 1 MB of 700-byte lines (a full waiting file): six posts within both limits, in order.
        let lines: Vec<String> = (0..1500).map(|i| format!("{i:06}{}", "x".repeat(694))).collect();
        let sent = posts(lines.clone());
        assert!(sent.iter().all(|p| p.len() <= POST_MAX_LINES && p.iter().map(|l| l.len() + 1).sum::<usize>() <= POST_MAX_BYTES), "{:?}", sent.iter().map(Vec::len).collect::<Vec<_>>());
        assert_eq!(sent.concat(), lines);
        assert_eq!(sent.len(), 6);
        // A few lines: one post.
        assert_eq!(posts(vec!["a".into(), "b".into()]), vec![vec!["a".to_owned(), "b".to_owned()]]);
    }

    #[test]
    fn the_waiting_file_keeps_its_newest_half_past_the_cap() {
        let dir = std::env::temp_dir().join(format!("mtc-diag-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pending.jsonl");
        let _ = std::fs::remove_file(&path);
        let line = "x".repeat(1000);
        for _ in 0..1100 {
            append_capped(&path, std::slice::from_ref(&line));
        }
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(len <= PENDING_MAX_BYTES + 2_000, "{len}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With sharing on, a settled shot waits in the file, and the send posts it with the run's
    /// record to the receiver and empties the file; "View data" shows the same.
    #[test]
    fn shots_wait_and_are_posted_with_the_run_record() {
        use std::io::{Read, Write};
        let dir = std::env::temp_dir().join(format!("mtc-diag-send-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // The test receiver: one request, its body kept (sized or chunked).
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            let body = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                data.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&data).to_string();
                let done = text.find("\r\n\r\n").and_then(|head| {
                    let headers = text[..head].to_ascii_lowercase();
                    let rest = &text[head + 4..];
                    // This test program's own checksum, as every post names its program's.
                    let program = headers.lines().find_map(|l| l.strip_prefix("x-program:")).expect("the program's checksum");
                    assert_eq!(program.trim(), mtc_maps::sha256_file(&std::env::current_exe().unwrap()).unwrap());
                    match headers.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())) {
                        Some(length) => (rest.len() >= length).then(|| rest.to_owned()),
                        None => rest.contains("\r\n0\r\n\r\n").then(|| rest.to_owned()),
                    }
                });
                if let Some(body) = done {
                    break body;
                }
                if n == 0 {
                    break text;
                }
            };
            let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            body
        });
        // SAFETY: only this test reads these variables.
        unsafe {
            std::env::set_var("MTC_DIAG_DIR", &dir);
            std::env::set_var("MTC_DIAG_URL", format!("http://127.0.0.1:{port}/"));
        }
        let mut d = Diag::new(true);
        d.add_shot(ShotRecord {
            kind: "shot", v: RECORD_VERSION, run: String::new(), app: "test", day: String::new(), map: "rohkshort".into(),
            weapon: Some("155mm M284".into()), shell: Some("M107 Low Charge".into()), charge: Some("Low Charge".into()), shell_source: Some("card"), charge_by_hand: false,
            slot: Some(1), ballistic_candidates: Some(1), launch: Some("measured".into()), barrel: Some(1.0), gun_seat: Some("gunner"), frame_ms: Some(16.7),
            elevation: Some(14.96), azimuth: Some(187.49), sure: true, gun: Some([0.7965, 0.3184]), gun_view: Some("V3"), gun_px_per_m: Some(0.077),
            predicted: Some([0.742, 0.742]), predicted_m: Some(1415.4), predicted_s: Some(8.7), x: Some([0.742, 0.742]), x_px_per_m: Some(0.077),
            along_m: Some(1.9), across_m: Some(-7.1), late_s: Some(0.1), recorded: "screen", outcome: "x", n: 1, fired_s: 12.3,
            elevation_moved: Some(0.0), azimuth_moved: Some(0.02), seat_changes: 0, driver_entries: 0, gun_updates: 1, gun_moved_m: Some(0.4),
            solution_gun_off_m: Some(1.2), gun_age: Some(2), target: Some([0.742, 0.741]), aim_elevation: Some(14.97), aim_azimuth: Some(187.5),
            arc: Some("low"), path: Some("clear"), objects_m: None, path_m: Some(1482.6), world: Some(44), lands_on: Some("ground"), may_kind: None, may_gap_m: None, swarm: None,
        });
        let pending = dir.join("pending.jsonl");
        assert!(std::fs::read_to_string(&pending).unwrap().contains("\"along_m\":1.9"));
        let view = std::fs::read_to_string(d.view_file(BTreeMap::new()).unwrap()).unwrap();
        assert!(view.contains("Sharing is on") && view.contains("\"along_m\":1.9") && view.contains("\"kind\": \"run\""), "{view}");
        d.maybe_send(BTreeMap::new, true);
        let body = server.join().unwrap();
        assert!(body.contains("\"kind\":\"shot\"") && body.contains("\"kind\":\"run\""), "{body}");
        assert!(!body.contains("Users"), "{body}");
        // The receiver refuses a record with a field it does not list.
        let receiver = include_str!("../../../tools/diag/worker.js");
        let listed: std::collections::HashSet<&str> = receiver[receiver.find("const FIELDS").unwrap()..receiver.find("const MAX_TEXT").unwrap()].split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).collect();
        for line in body.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()) {
            for field in line.as_object().into_iter().flatten().map(|(k, _)| k.as_str()).chain(["swarm", "capture"]) {
                assert!(listed.contains(field), "tools/diag/worker.js does not list the field {field}");
            }
        }
        assert!(!pending.exists());
        unsafe {
            std::env::remove_var("MTC_DIAG_DIR");
            std::env::remove_var("MTC_DIAG_URL");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_capture_failure_record_holds_only_what_it_says() {
        let line = capture_failure_line(Some("0x80004005 Unspecified error".into()), Some("closed without a pick".into()));
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        let keys: Vec<&str> = value.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["app", "capture", "day", "gpu", "kind", "run", "v", "windows"], "{line}");
        assert!(line.contains("\"capture\":{\"way\":\"failed\",\"window_error\":\"0x80004005 Unspecified error\",\"picker_error\":\"closed without a pick\"}"), "{line}");
    }

    #[test]
    fn the_run_record_says_how_the_window_is_captured() {
        let mut d = Diag::new(false);
        note_capture("window", None, None);
        let line = serde_json::to_string(&d.run_record(BTreeMap::new())).unwrap();
        assert!(line.contains("\"capture\":{\"way\":\"window\"}"), "{line}");
    }

    /// Serialises tests that drain the process-global diagnostic `EVENTS` queue.
    static TEST_EVENTS_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn the_run_record_carries_the_day_and_the_configuration() {
        let _guard = TEST_EVENTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut d = Diag::new(false);
        d.take_events();
        d.config((1920, 1080), 96, Some((2560, 1440)), Some(144));
        note(Event::Container(false, [0.1, -0.4, 0.1]));
        d.take_events();
        let record = d.run_record(BTreeMap::new());
        assert_eq!(record.v, 6);
        assert_eq!(record.day.len(), 10);
        assert_eq!(record.configs[0].client, [1920, 1080]);
        assert_eq!(record.configs[0].scaling_pct, 100);
        assert_eq!(record.configs[0].display_hz, Some(144));
        assert_eq!(record.configs[0].minimap_found, Some([0.1, -0.4, 0.1]));
    }

    /// Each recognizer outcome lands in its own count; out-of-range indices go to the last slot.
    #[test]
    fn health_counts_add_up() {
        let mut h = HealthRecord::default();
        for e in [
            Health::ObjectiveLetters(0),
            Health::ObjectiveLetters(4),
            Health::Identification(0),
            Health::Identification(2),
            Health::Markers(3, 2),
            Health::Markers(1, 1),
            Health::Arrow(0, true),
            Health::Arrow(0, false),
            Health::Arrow(1, true),
            Health::ReadoutAtGunner(0),
            Health::ReadoutAtGunner(2),
            Health::WeaponLabel(true),
            Health::WeaponLabel(false),
            Health::Cards(4, 3),
            Health::Status(1, true),
            Health::Status(1, false),
            Health::Status(9, true),
        ] {
            h.add(e);
        }
        assert_eq!(h.objective_letters, [1, 0, 1]);
        assert_eq!(h.identification, [1, 0, 1, 0]);
        assert_eq!(h.markers, [4, 3]);
        assert_eq!(h.arrow, [[2, 1], [1, 1], [0, 0]]);
        assert_eq!(h.readout_at_gunner, [1, 0, 1]);
        assert_eq!(h.weapon_labels, [1, 1]);
        assert_eq!(h.cards, [4, 3]);
        assert_eq!(h.status, [[0, 0], [1, 1], [0, 0], [0, 0], [1, 0]]);
    }

    /// The counts go with the configuration they were made at, in the run record.
    #[test]
    fn the_run_record_carries_each_configurations_health() {
        let _guard = TEST_EVENTS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut d = Diag::new(false);
        d.take_events();
        d.config((2560, 1369), 96, None, None);
        note(Event::Health(Health::WeaponLabel(true)));
        d.take_events();
        let record = d.run_record(BTreeMap::new());
        assert!(record.configs[0].health.weapon_labels[0] >= 1);
        let line = serde_json::to_string(&record).unwrap();
        assert!(line.contains("\"health\":{\"objective_letters\""), "{line}");
    }

    /// A run with many configurations stays under the receiver's line limit: the counts of the
    /// configurations used least go first, then those configurations.
    #[test]
    fn a_long_run_record_is_cut_to_fit() {
        let mut d = Diag::new(false);
        for i in 0..60u32 {
            d.config((1000 + i, 700), 96, None, None);
            let mut h = HealthRecord::default();
            h.add(Health::Markers(1000, 999));
            h.add(Health::Arrow(1, true));
            d.counts.configs[i as usize].health = h;
            d.counts.configs[i as usize].minutes = f64::from(i);
        }
        let line = fitted_run_line(d.run_record(BTreeMap::new()));
        assert!(line.len() <= RUN_LINE_MAX_BYTES, "{}", line.len());
        let record: serde_json::Value = serde_json::from_str(&line).unwrap();
        let configs = record["configs"].as_array().unwrap();
        assert!(configs.iter().any(|c| c["client"][0] == 1059 && c.get("health").is_some()), "the longest-used keeps its counts");
    }

    /// The memory parts kept are those of the report with the largest working set.
    #[test]
    fn the_memory_at_the_peak_is_one_reports() {
        let mut d = Diag::new(false);
        let report = |ws: f64, private: f64, staging: f64| Report { working_set_mb: ws, private_mb: private, staging_mb: staging, video_mb: Some((16.0, 11.0)), ..Default::default() };
        d.add_report(report(120.0, 60.0, 2.0));
        d.add_report(report(310.0, 90.0, 4.5));
        d.add_report(report(150.0, 95.0, 1.0));
        let peak = d.run_record(BTreeMap::new()).memory_at_peak.expect("a peak");
        assert_eq!((peak.working_set, peak.private, peak.staging, peak.video_shared), (310.0, 90.0, 4.5, Some(11.0)));
    }

    /// Readout frames count under the map last recognised; none before the first.
    #[test]
    fn readout_frames_count_under_the_map_they_were_on() {
        let mut d = Diag::new(false);
        let report = |read, unreadable, absent| Report { read, unreadable, absent, ..Default::default() };
        d.add_report(report(5, 1, 2));
        d.map("roinburg", "objective layout");
        d.add_report(report(10, 3, 0));
        d.add_report(report(4, 0, 1));
        d.map("normandy", "objective layout");
        d.add_report(report(7, 0, 0));
        let record = d.run_record(BTreeMap::new());
        assert_eq!(record.readout, [26, 4, 3]);
        assert_eq!(record.readout_by_map.get("roinburg"), Some(&[14, 3, 1]));
        assert_eq!(record.readout_by_map.get("normandy"), Some(&[7, 0, 0]));
        assert_eq!(record.readout_by_map.len(), 2);
    }
}

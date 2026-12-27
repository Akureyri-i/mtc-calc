//! MTC HUD: live angle readout, map, player position and targets, loading state, firing
//! solutions and the aim strip.
//!
//! Captures the Roblox window with Windows Graphics Capture and reads back only small regions:
//! the angle readout box and the map-view cues every processed frame, the container of the map
//! view on screen at that view's rate, and the loading UI region at its rate. Every 5 s it prints
//! throughput, per-stage cost, capture-to-result latency and this process's CPU and memory use.
// Release builds have no console window: the output goes to the log file.
#![cfg_attr(feature = "gui", windows_subsystem = "windows")]

mod bundle;
mod clicks;
mod diag;
mod failshots;
mod flight;
mod fire;
mod game_ref;
mod hdr;
mod hint_row;
mod latency;
mod loading;
mod bottom;
mod locator;
mod missing;
mod logfile;
mod open;
mod maps;
mod marks;
mod plan;
mod prefs;
mod readout_fit;
mod readout_guard;
mod readout_rows;
mod readout_skip;
mod retry;
mod route;
mod scrub;
mod seats;
mod shots;
mod stats;
mod status;
mod top_view;
mod tray;
mod ui_text;
mod worker;
mod zip;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mtc_capture::readback::{Readback, Region};
use mtc_capture::window::{WindowGeometry, cursor_position, enable_per_monitor_dpi_awareness, find_roblox, foreground_handle, is_foreground};
use mtc_capture::windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use mtc_capture::windows_capture::frame::Frame;
use mtc_capture::windows_capture::graphics_capture_api::InternalCaptureControl;
use mtc_capture::windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};
use mtc_capture::windows_capture::window::Window;
use mtc_vision::aim::{AimReader, AimReading, AimResult};
use mtc_vision::layout::{Placement, UiLayout, picture_shift, shift_probes};
use mtc_vision::map::CueReader;
use mtc_vision::map::canvas::{DRAG_LOST_UI_PX, DRAG_START_UI_PX};
use mtc_overlay::{
    AimRow, AimStrip, Axis, ChargeDot, ChargeMarks, DragMark, Overlay, PANEL_WIDTH, PanelAction, PanelArc, PanelLoad, PanelSolution, PanelState, PanelTarget,
    PlanState, hud_right, loader_panel_anchor, panel_anchor,
};
use mtc_vision::{FrameView, PixelFormat};
use stats::Stats;

#[global_allocator]
static GLOBAL: stats::CountingAlloc = stats::CountingAlloc;

/// Frames closer together than this are not processed (the readout changes at human speed),
/// except while V1 moves or a marker on it is dragged: then every captured frame, which come at
/// most every `CAPTURE_INTERVAL`.
const PROCESS_INTERVAL: Duration = Duration::from_millis(33);
/// The plan panel's distance right of the full map (px): clear of the map marks window, which
/// extends 60 px past the map for marker text.
const PLAN_GAP: i32 = 64;
/// The plan panel keeps this far (px) inside the game window's right and bottom edges.
const PLAN_MARGIN: i32 = 8;
/// Frames are delivered at most this often: about every frame the game draws (it redrew its map
/// every ~14 ms while V1 was dragged; at 16 ms the HUD saw 50 of them a second), so the arrivals
/// tell the game's frame interval. Processing keeps its own pace.
const CAPTURE_INTERVAL: Duration = Duration::from_millis(4);
/// While V1 pans (the overlay moves the marks with the cursor between frames) frames are
/// processed this often at most; a marker drag or a view key is followed every frame.
const PAN_PROCESS_INTERVAL: Duration = Duration::from_millis(12);
/// With no angle readout and no map view on screen (menus, other games) frames are processed
/// this often, and the wide search for an absent readout runs at this rate too.
const IDLE_INTERVAL: Duration = Duration::from_millis(200);
/// A readout seen but not made out for this long (snow too bright for its text) is read at
/// `UNREAD_INTERVAL` until it reads again: each try then costs some 10–20 ms.
const UNREAD_SLOW_AFTER: Duration = Duration::from_secs(1);
const UNREAD_INTERVAL: Duration = Duration::from_millis(100);
/// The game draws the readout for artillery weapons only: under a weapon decided to be another
/// kind it is looked for this seldom, which still finds it soon after a switch to an artillery
/// weapon whose name has not read yet.
const OTHER_WEAPON_INTERVAL: Duration = Duration::from_secs(1);
/// The readout's anchor (reader x, from the bottom group's origin) on the reference layout: where
/// the status card stands before the readout was ever read.
const DEFAULT_READOUT_ANCHOR_X: i32 = 934;
/// The gunner's strip and panel stay this long after the readout was last on screen.
const READOUT_HOLD_MS: u64 = 400;
/// Held through a longer dropout at the gunner seat, the strip shows the last amounts in grey up
/// to this long after the readout was last on screen, then dashes.
const READOUT_GREY_MS: u64 = 2_000;
/// Where the gunner's bar is not found (its header is not on every vehicle: the AVRE's was in 17
/// of 419 frames that read), the panel is held this long after the readout was last on screen;
/// where it is found, as long as it shows.
const HOLD_WITHOUT_BAR_MS: u64 = 3_000;

/// A charge mark sits this far (px) inside a card's right border, on the row's middle.
const CHARGE_DOT_INSET: f64 = 14.0;
/// A dragged panel keeps at least this much of itself (px) inside the game window.
const PANEL_KEEP_IN: i32 = 60;

/// Which seat's panel is on screen (each keeps its own dragged position).
/// The last reading at an artillery weapon's gunner seat: while the player stays there (the
/// gunner's bar or menu on screen, the same weapon) the panel stays when the readout drops out,
/// as it does over bright sand, and the strip says the readout does not read.
struct GunnerHold {
    weapon: String,
    reading: AimReading,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelSeat {
    Gunner,
    Loader,
}

/// Development snapshots (`--snapshots`) at most this often, and while V1 zooms or pans.
const SNAPSHOT_INTERVAL: Duration = Duration::from_secs(2);
const SNAPSHOT_MOVING: Duration = Duration::from_millis(200);
/// Snapshots in one run at most (a frame is 3–6 MB).
const SNAPSHOT_MAX: u32 = 1_500;

/// Running hidden (`--hidden`): the overlay shows nothing; snapshots keep their slow rate.
fn hidden() -> bool {
    mtc_overlay::HIDDEN.load(std::sync::atomic::Ordering::Relaxed)
}

/// Saves the primary monitor as composited (game plus overlay windows).
fn snapshot(path: &std::path::Path) {
    use mtc_capture::windows_capture::dxgi_duplication_api::DxgiDuplicationApi;
    use mtc_capture::windows_capture::encoder::ImageFormat;
    use mtc_capture::windows_capture::monitor::Monitor;
    let Ok(monitor) = Monitor::primary() else { return };
    let Ok(mut duplication) = DxgiDuplicationApi::new(monitor) else { return };
    for _ in 0..3 {
        if let Ok(mut frame) = duplication.acquire_next_frame(200)
            && let Ok(mut buffer) = frame.buffer()
            && buffer.save_as_image(path, ImageFormat::Png).is_ok()
        {
            log::info!("Snapshot {}", path.display());
            return;
        }
    }
}

/// Keys read (virtual-key codes): M (map), X (sight), F (fire), 1–6 (loading). Mouse buttons and
/// wheel are read too. Used only while Roblox has focus; nothing is kept.
const INPUT_KEYS: [u16; 9] = [VK_M, VK_X, VK_F, VK_1, 0x32, 0x33, 0x34, 0x35, VK_6];
/// The number keys that load slots 1–6.
const VK_1: u16 = 0x31;
const VK_6: u16 = 0x36;
/// `--follow-tune` (development): [ and ] take the cursor for a dragged map's marks 2 ms later
/// (ahead) or earlier (further back), to set it by eye.
const VK_OEM_4: u16 = 0xDB;
const VK_OEM_6: u16 = 0xDD;
const FOLLOW_TUNE_STEP_US: i64 = 2_000;
const VK_M: u16 = 0x4D;
const VK_X: u16 = 0x58;
/// F, the game's only fire key: its press starts the shot check.
const VK_F: u16 = 0x46;
/// After M (map) or X (sight) goes down, every captured frame is processed this long, so a view
/// change is seen on the first frame that has it (input says when to look; the screen says what
/// the view is).
const VIEW_KEY_WINDOW: Duration = Duration::from_millis(600);
/// The readout gone this soon after it was read is a lost readout (a picture for the problem
/// report), not the player leaving the gunner's seat a while ago.
const READOUT_LOST_WITHIN: Duration = Duration::from_millis(2_000);
/// From M to the game's frame with the new view before any press was measured (ms; measured
/// in play: processed 44–74 ms after the key, the frame arriving at once).
const VIEW_SWITCH_DEFAULT_MS: f64 = 40.0;
/// The menu marks switch this much (ms) before the game's frame is due: a composition later they
/// are on screen with it.
const VIEW_SWITCH_LEAD_MS: f64 = 5.0;
/// A V1 click: press and release this close (px) and this quick; on a marker point within
/// `CLICK_MARKER_PX` (its ~30 px diamond), on an objective icon within `CLICK_OBJECTIVE_PX`.
const CLICK_MAX_MOVE: i32 = 4;
const CLICK_MAX_TIME: Duration = Duration::from_millis(400);
const CLICK_MARKER_PX: f32 = 16.0;
/// With the game's "Remove marker" hint showing, the marker pressed is the nearest within this
/// (px): its hit area takes in the label beside the diamond.
const CLICK_MARKER_HINTED_PX: f32 = 48.0;
/// A "Remove marker" deletion counts within this long after a right click.
const RIGHT_CLICK_WINDOW: Duration = Duration::from_millis(1500);
const CLICK_OBJECTIVE_PX: f32 = 20.0;

struct Flags {
    window: Window,
    stop: Arc<AtomicBool>,
    overlay: Arc<Overlay>,
    /// Elevation and azimuth given on the command line, used while there is no firing solution.
    manual: Option<(f64, f64)>,
    /// `--mirror`: the strip shows the readout's own text, to compare the renderings.
    mirror: bool,
    /// `--follow-tune`: [ and ] set the marks' follow delay.
    follow_tune: bool,
    /// `--snapshots <dir>` (development): the composited screen every `SNAPSHOT_INTERVAL` while
    /// Roblox has focus and a map view or the sight is shown, to check the HUD in play.
    snapshots: Option<std::path::PathBuf>,
    /// `--v1-log <file>` (development): every V1 measurement and map input as CSV, to fit the
    /// game's zoom and pan.
    v1_log: Option<std::path::PathBuf>,
    /// `--arrow-log <file>` (development): every sighting of the player's arrow as CSV (time, view,
    /// zoom, map position, heading, in a vehicle), to measure how steady and how true it is.
    arrow_log: Option<std::path::PathBuf>,
    /// `--latency` (development): what the screen probe needs from the loop (`latency.rs`).
    latency: Option<Arc<std::sync::Mutex<latency::Shared>>>,
    /// Captured in 16-bit colour (the game's display has HDR on): its SDR white level over 80 nits.
    hdr_white: Option<f32>,
    /// The Roblox process runs as administrator and this one does not: its keys and clicks may
    /// not reach the input thread (`Hud::input_blocked`).
    roblox_elevated: bool,
}

/// The V1 model log: one line per input event (`wheel`, and each mouse button's `left_down`,
/// `right_up`, `middle_down`…) and per processed V1 frame, written unbuffered (the HUD is often
/// stopped by killing it). Times are ms since the HUD started; positions are frame px.
struct V1Log {
    file: std::fs::File,
    logged: Option<Instant>,
}

impl V1Log {
    fn create(path: &std::path::Path) -> std::io::Result<Self> {
        use std::io::Write;
        let mut file = std::fs::File::create(path)?;
        writeln!(file, "kind,t_ms,x,y,left,notches,source,pairs,zoom,u0,v0,drawn_zoom,drawn_u0,drawn_v0,canvas_zoom,canvas_u0,canvas_v0,map_left,map_top")?;
        Ok(Self { file, logged: None })
    }

    fn line(&mut self, text: std::fmt::Arguments) {
        use std::io::Write;
        let _ = writeln!(self.file, "{text}");
    }
}

/// A mouse button event's name in the V1 log, each button its own: a right click deletes or
/// places a marker, the middle button does neither.
fn v1_log_button(button: mtc_input::MouseButton, down: bool) -> &'static str {
    use mtc_input::MouseButton::{Left, Middle, Right};
    match (button, down) {
        (Left, true) => "left_down",
        (Left, false) => "left_up",
        (Right, true) => "right_down",
        (Right, false) => "right_up",
        (Middle, true) => "middle_down",
        (Middle, false) => "middle_up",
    }
}

struct Hud {
    /// The capture library calls back on its own thread: named on the first frame.
    capture_thread_named: bool,
    flags: Flags,
    readback: Readback,
    /// Ordinary content's white in a 16-bit capture, as measured on the frames.
    hdr: Option<hdr::HdrWhite>,
    /// Another member's marker clicked on V1: selected once their markers are the targets.
    pending_select: Option<(String, Instant)>,
    /// Aim readout box, then the three cue regions.
    regions: Vec<Region>,
    /// The readout's whole search area, read back from the same frame when its last place fails.
    aim_area: [Region; 1],
    /// The two strips `picture_shift` reads, the shift they last gave, and whether to read them
    /// again (with each geometry query).
    shift_regions: Vec<Region>,
    shift: (i32, i32),
    shift_due: bool,
    /// The configuration the readout reader is set for.
    aim_layout: UiLayout,
    /// The last frame's placement (input handled before this frame's is known).
    placement: Placement,
    /// Screen minus frame coordinates this frame: where the geometry puts the client on screen,
    /// less where the placement found it in the frame (the frame's own offset unless the picture
    /// is shifted).
    screen_offset: (i32, i32),
    /// The picture's offset from the window geometry the readout's fit was made at.
    picture_offset: (i32, i32),
    /// The aim strip's and the panel's scale for this frame's configuration (`overlay_scales`).
    overlay_scales: (f32, f32),
    /// The shell list's open page on the panels (`None`: closed), and whether the charge list is
    /// open.
    shell_list: Option<loading::ListPage>,
    charge_list_open: bool,
    map_region: Region,
    loading_region: Region,
    seat_region: Region,
    ring_region: Region,
    /// The last F press (ms) whose gun ring is still to be read.
    fire_pressed: Option<u64>,
    seats: seats::SeatWatch,
    aim: AimReader,
    /// The readout's scale and line offset found on screen when the rule reads it poorly.
    readout_fit: readout_fit::ReadoutFitter,
    readout_skip: readout_skip::ReadoutSkip,
    readout_guard: readout_guard::ReadoutGuard,
    /// Roblox's text size as the readout measures it (1 at its default): the loading UI's text and
    /// the view cues' letters and hint row follow it.
    text_factor: f32,
    cues: CueReader,
    maps: maps::MapPipeline,
    loading: loading::LoadingPipeline,
    /// The loading UI's text reader for the configuration on screen.
    ui_text: ui_text::UiText,
    /// The minimap's and the full map's containers found on screen per configuration.
    locator: locator::Locator,
    /// Where the weapon box with its group sits, and where the angle readout does: found apart.
    bottom: bottom::BottomLocator,
    readout_rows: readout_rows::ReadoutRows,
    /// A display configuration was taken before (the first one is already laid out).
    configs_seen: bool,
    missing: missing::MissingWatch,
    fire: fire::FireControl,
    /// Keyboard and mouse events, handled only while Roblox has focus.
    input: Option<mtc_input::Input>,
    /// Events taken from the input thread on frame arrival, handled with the next processed frame.
    pending_input: Vec<mtc_input::InputEvent>,
    /// A key, or a click or wheel turn off the HUD's windows, came through since the capture
    /// started.
    input_seen: bool,
    /// When Roblox was first in front since the capture started.
    foreground_since: Option<Instant>,
    /// The panels say input does not come through (for the log when that starts and ends).
    input_blocked_shown: bool,
    /// The last M or X press (virtual-key code, when), until the view changes or the window ends.
    view_key: Option<(u16, Instant)>,
    /// From M to the game's frame showing the new view (ms), the latest presses: leaving V3, and
    /// back to it (about 10 ms longer).
    view_switch_ms: [std::collections::VecDeque<f64>; 2],
    /// The M press the loading menu's marks already switched for.
    view_predicted: Option<Instant>,
    /// What the view cues showed on the last processed frame (map view, scoped).
    last_view: Option<(Option<mtc_vision::map::MapView>, bool)>,
    /// Left button held: where and when it went down (click selection, drags).
    press: Option<((i32, i32), Instant)>,
    /// The last frame's capture time (ms, system-relative), and the last intervals between frames
    /// (ms): the game's frame interval.
    last_arrival: Option<f64>,
    game_intervals: std::collections::VecDeque<f64>,
    /// Refresh rate (Hz) of the display holding the Roblox window.
    display_hz: Option<u32>,
    /// The target under the pointer on V1's map, and on the plan panel's list: its row
    /// and its label light up together, the map shows its firing data.
    map_hover: Option<String>,
    panel_hover: Option<String>,
    /// The place enlarged on the plan's line of fire after the player clicked another, and the arc
    /// it is on (another arc goes back to its first).
    spot: Option<(plan::SpotKey, usize)>,
    /// Each shot, its predicted landing and its X.
    shots: shots::ShotLog,
    flight: flight::FlightBoard,
    /// UPDATE GUN presses so far (for the shot records).
    gun_updates: u32,
    /// Last right button press (a marker deletion needs one).
    last_right_click: Option<Instant>,
    /// The latest right click on V1 away from any marker (placing one) and where (frame px).
    last_place: Option<(Instant, (f64, f64))>,
    /// The latest right click on V1 (where on V1's recognizers' frame), whatever it did.
    last_right_v1: Option<(Instant, (f64, f64))>,
    /// The latest left click on V1: when the button came up, where it went down and up.
    last_left_v1: Option<(Instant, (f64, f64), (f64, f64))>,
    last_snapshot: Option<Instant>,
    snapshots_taken: u32,
    v1_log: Option<V1Log>,
    arrow_log: Option<(std::fs::File, Option<Instant>)>,
    /// The lowest and highest elevation the readout has shown for the current weapon: on a slope or
    /// on built-up ground the gun reaches past its flat-ground range.
    elevation_seen: Option<(String, f64, f64)>,
    /// When the map step totals were last printed (`[map parts]`).
    stats_since: Instant,
    /// When the height layers' pages were last taken out of the working set.
    height_pages_released: Instant,
    /// The last elevation and azimuth read.
    reading: Option<(f64, f64)>,
    prefs: prefs::Prefs,
    /// The settings window is open.
    settings_open: bool,
    /// Diagnostic data: the run's records, sent when the player agreed.
    diag: diag::Diag,
    /// The startup question about sending statistics is up this run, and its "Don't ask again".
    consent_open: bool,
    consent_dont_ask: bool,
    /// A problem report was asked for (made on the next frame, with its screenshots), and what
    /// the last one did.
    report_pending: bool,
    /// The full map's hint row looked for along its band where the rules miss it.
    hint_row: hint_row::HintRowSearch,
    /// The pending report was asked for with screenshots, whatever the setting says.
    report_shots_asked: bool,
    report_note: Option<String>,
    /// Where the calculator is stuck (`status`), the checklist window open, when the translated
    /// labels were last looked for, and whether a panel showed this frame (the status card shows
    /// only without one).
    status: status::StatusWatch,
    checklist_open: bool,
    foreign_checked_ms: Option<u64>,
    panel_shown: std::cell::Cell<bool>,
    /// The readout's anchor (reader x) last shown at: where the status card stands in for the panel.
    readout_anchor_x: std::cell::Cell<Option<i32>>,
    /// The seat whose panel was shown last (where a drop belongs), the place it sits by default
    /// there (screen px) and its scale (a drop is kept as the offset from that place, by it).
    panel_seat: std::cell::Cell<Option<PanelSeat>>,
    gunner_hold: std::cell::RefCell<Option<GunnerHold>>,
    /// When the readout dropped out with the panel kept (for the log).
    hold_lost_ms: std::cell::Cell<Option<u64>>,
    panel_default: std::cell::Cell<Option<((i32, i32), f32)>>,
    /// A place saved in client px by older versions, taken as this offset (saved after the frame).
    panel_migrated: std::cell::Cell<Option<(PanelSeat, (f32, f32))>>,
    started: Instant,
    geometry: Option<WindowGeometry>,
    geometry_checked: Instant,
    last_processed: Instant,
    /// Last time the angle readout was searched for or read.
    last_aim: Instant,
    aim_present: bool,
    /// Since when the readout has been seen but not made out, frame after frame.
    unread_since: Option<Instant>,
    /// When the readout was last on screen (read or found unreadable; ms since start).
    readout_seen_ms: Option<u64>,
    idle: bool,
    last_text: Option<(String, String)>,
    /// When the readout was last read, and pictures of recent recognition failures for problem
    /// reports.
    last_read_at: Option<Instant>,
    fail_shots: failshots::FailShots,
    /// The last shot (`Shot::lit_ms`) whose readout picture was held.
    pictured_shot: Option<u64>,
    stats: Stats,
}

impl GraphicsCaptureApiHandler for Hud {
    type Flags = Flags;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        let v1_log = ctx.flags.v1_log.as_deref().map(|p| V1Log::create(p).expect("V1 log file"));
        let arrow_log = ctx.flags.arrow_log.as_deref().map(|p| {
            use std::io::Write;
            let mut file = std::fs::File::create(p).expect("arrow log file");
            writeln!(file, "t_ms,view,zoom,u,v,heading_deg,mounted,shape").expect("arrow log header");
            (file, None)
        });
        let keys: Vec<u16> = INPUT_KEYS.iter().copied().chain(ctx.flags.follow_tune.then_some([VK_OEM_4, VK_OEM_6]).into_iter().flatten()).collect();
        // Events count only while this game window is in front, checked as each arrives. Wheel
        // notches and left button state are also forwarded straight to the overlay so V1 zoom
        // follows at the game's display pace without waiting for the next captured frame.
        let game = ctx.flags.window.as_raw_hwnd() as isize;
        let overlay_input = ctx.flags.overlay.input_handle();
        let input = mtc_input::Input::spawn_with_hook(
            keys,
            move || foreground_handle() == game,
            move |event| match event {
                mtc_input::InputEvent::Wheel { notches, pos, at } if !own_window_at(pos) => overlay_input.wheel(notches, pos, at),
                mtc_input::InputEvent::Button { button: mtc_input::MouseButton::Left, down, pos, .. } if !down || !own_window_at(pos) => overlay_input.left_button(down),
                _ => {}
            },
        )
        .map_err(|e| log::warn!("Input reading unavailable: {e}; shots are recorded from the screen only"))
        .ok();
        let mut loading = loading::LoadingPipeline::new();
        loading.set_action_color(prefs::Prefs::load().action_color);
        // With Roblox elevated, F may never come through: shots are timed from the screen until a
        // key or click shows that input does.
        if input.is_some() && !ctx.flags.roblox_elevated {
            loading.keys_live();
        }
        let mut readback = Readback::new();
        if let Some(white) = ctx.flags.hdr_white {
            readback.set_white(white);
        }
        let display_hz = mtc_capture::window::display_refresh_hz(windows::Win32::Foundation::HWND(ctx.flags.window.as_raw_hwnd()));
        Ok(Self {
            capture_thread_named: false,
            geometry: WindowGeometry::query(&ctx.flags.window).ok(),
            hdr: ctx.flags.hdr_white.map(hdr::HdrWhite::new),
            pending_select: None,
            flags: ctx.flags,
            readback,
            regions: Vec::new(),
            aim_area: [Region::default()],
            shift_regions: Vec::new(),
            shift: (0, 0),
            shift_due: true,
            aim_layout: UiLayout::REFERENCE,
            placement: Placement::new(Placement::VIRTUAL_ORIGIN, UiLayout::REFERENCE),
            screen_offset: (0, 0),
            picture_offset: (0, 0),
            overlay_scales: (1.0, 1.0),
            shell_list: None,
            charge_list_open: false,
            map_region: Region::default(),
            loading_region: Region::default(),
            seat_region: Region::default(),
            ring_region: Region::default(),
            fire_pressed: None,
            seats: seats::SeatWatch::new(),
            aim: AimReader::new(),
            readout_fit: readout_fit::ReadoutFitter::new(mtc_vision::aim::TextScale::REFERENCE),
            readout_skip: readout_skip::ReadoutSkip::default(),
            readout_guard: readout_guard::ReadoutGuard::default(),
            text_factor: 1.0,
            cues: CueReader::new(),
            maps: {
                let mut maps = forced_map(maps::MapPipeline::new(true));
                if prefs::Prefs::load().debug_map && arg_value("--map").is_none() {
                    maps.choose_debug_map(true);
                }
                // Development (`--measure`): the X is looked for under every objective
                // icon on every map read, so the cost of that search shows outside artillery too.
                if std::env::args().any(|a| a == "--measure") {
                    maps.look_under_every_icon();
                }
                maps
            },
            loading,
            ui_text: ui_text::UiText::new(),
            locator: locator::Locator::new(),
            bottom: bottom::BottomLocator::default(),
            readout_rows: readout_rows::ReadoutRows::default(),
            configs_seen: false,
            missing: missing::MissingWatch::default(),
            fire: fire::FireControl::new(true),
            input,
            pending_input: Vec::new(),
            input_seen: false,
            foreground_since: None,
            input_blocked_shown: false,
            view_key: None,
            view_switch_ms: Default::default(),
            view_predicted: None,
            last_view: None,
            press: None,
            last_arrival: None,
            game_intervals: std::collections::VecDeque::new(),
            display_hz,
            map_hover: None,
            panel_hover: None,
            spot: None,
            shots: shots::ShotLog::default(),
            flight: flight::FlightBoard::default(),
            gun_updates: 0,
            last_right_click: None,
            last_place: None,
            last_right_v1: None,
            last_left_v1: None,
            last_snapshot: None,
            snapshots_taken: 0,
            v1_log,
            arrow_log,
            elevation_seen: None,
            stats_since: Instant::now(),
            height_pages_released: Instant::now(),
            reading: None,
            diag: diag::Diag::new(prefs::Prefs::load().sharing()),
            consent_open: prefs::Prefs::load().ask_consent(),
            consent_dont_ask: false,
            report_pending: false,
            hint_row: hint_row::HintRowSearch::default(),
            report_shots_asked: false,
            report_note: None,
            status: status::StatusWatch::default(),
            checklist_open: false,
            foreign_checked_ms: None,
            panel_shown: std::cell::Cell::new(false),
            readout_anchor_x: std::cell::Cell::new(None),
            prefs: prefs::Prefs::load(),
            settings_open: false,
            panel_seat: std::cell::Cell::new(None),
            gunner_hold: std::cell::RefCell::new(None),
            hold_lost_ms: std::cell::Cell::new(None),
            panel_default: std::cell::Cell::new(None),
            panel_migrated: std::cell::Cell::new(None),
            started: Instant::now(),
            geometry_checked: Instant::now(),
            last_processed: Instant::now() - PROCESS_INTERVAL,
            last_aim: Instant::now() - IDLE_INTERVAL,
            aim_present: false,
            unread_since: None,
            readout_seen_ms: None,
            idle: false,
            last_text: None,
            last_read_at: None,
            fail_shots: failshots::FailShots::default(),
            pictured_shot: None,
            stats: Stats::new(),
        })
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, control: InternalCaptureControl) -> Result<(), Self::Error> {
        let handler_cycles = stats::HandlerCycles::start();
        if self.flags.stop.load(Ordering::SeqCst) {
            control.stop();
            return Ok(());
        }
        if !self.capture_thread_named {
            stats::name_this_thread("capture");
            self.capture_thread_named = true;
        }
        let arrived = Instant::now();
        self.stats.frames_arrived += 1;
        if let Some(hdr) = &mut self.hdr
            && let Some(white) = hdr.update(arrived, || self.readback.take_peak())
        {
            self.readback.set_white(white);
            log::info!("HDR: ordinary content's white measures {white:.2} on screen ({:.0} nits; the display reports {:.0})", white * 80.0, hdr.system * 80.0);
        }
        // The game's frame interval from the frames' capture times (one frame per frame it draws,
        // at most one per composition), not from when they reach this callback (which a busy frame
        // loop delays). The drag follow's lead goes by it (`mtc_overlay::follow_lag_us`).
        if let Ok(stamp) = frame.timestamp() {
            mtc_overlay::GAME_FRAME_STAMP.store(stamp.Duration, Ordering::Relaxed);
        }
        if let Ok(stamp) = frame.timestamp()
            && let Some(last) = self.last_arrival.replace(stamp.Duration as f64 / 1e4)
        {
            let gap = stamp.Duration as f64 / 1e4 - last;
            if gap > 0.0 && gap < 200.0 {
                self.stats.game_intervals.push(gap);
                self.shots.note_frame_interval(self.started.elapsed().as_millis() as u64, gap);
                self.game_intervals.push_back(gap);
                while self.game_intervals.len() > 120 {
                    self.game_intervals.pop_front();
                }
                if self.stats.frames_arrived % 30 == 0 {
                    let mut gaps: Vec<f64> = self.game_intervals.iter().copied().collect();
                    gaps.sort_by(f64::total_cmp);
                    let median = gaps[gaps.len() / 2];
                    mtc_overlay::GAME_FRAME_US.store((median * 1000.0).round() as i64, Ordering::Relaxed);
                }
            }
        }
        // The HUD hides while another window is in front, and an open shell or charge list closes
        // with it (input from then on is not read).
        if (self.shell_list.is_some() || self.charge_list_open) && !is_foreground(&self.flags.window) {
            self.shell_list = None;
            self.charge_list_open = false;
        }
        // Input is taken on every arriving frame: M or X lifts the processing interval at once.
        if let Some(input) = &self.input {
            for event in input.drain() {
                let through_game = match event {
                    mtc_input::InputEvent::Key { .. } => true,
                    mtc_input::InputEvent::Button { pos, .. } | mtc_input::InputEvent::Wheel { pos, .. } => !own_window_at(pos),
                };
                if through_game && !self.input_seen {
                    self.input_seen = true;
                    if self.flags.roblox_elevated {
                        self.loading.keys_live();
                        let notice = if std::mem::take(&mut self.input_blocked_shown) { ": the notice goes" } else { "" };
                        log::info!("Keys and clicks reach the calculator although Roblox seemed to run as administrator{notice}");
                    }
                }
                if let mtc_input::InputEvent::Key { vk: vk @ (VK_OEM_4 | VK_OEM_6), down: true, .. } = event
                    && self.flags.follow_tune
                    && is_foreground(&self.flags.window)
                {
                    use std::sync::atomic::Ordering::Relaxed;
                    let step = if vk == VK_OEM_4 { -FOLLOW_TUNE_STEP_US } else { FOLLOW_TUNE_STEP_US };
                    let now = mtc_overlay::FOLLOW_OFFSET_US.load(Relaxed);
                    let next = (now + step).clamp(-60_000, 60_000);
                    mtc_overlay::FOLLOW_OFFSET_US.store(next, Relaxed);
                    // The automatic part is the overlay's (`[drag timing]` lines every 5 s while dragging).
                    log::info!("Drag follow fine-tuning {:+.0} ms ([ earlier, ] later, 2 ms a step; the automatic part in [drag timing])", next as f64 / 1000.0);
                }
                if let mtc_input::InputEvent::Key { vk: VK_F, down: true, at } = event
                    && is_foreground(&self.flags.window)
                {
                    let key_ms = at.saturating_duration_since(self.started).as_millis() as u64;
                    self.loading.fire_key(key_ms);
                    self.fire_pressed = Some(key_ms);
                }
                if let mtc_input::InputEvent::Key { vk: VK_1..=VK_6, down: true, at } = event
                    && is_foreground(&self.flags.window)
                {
                    self.loading.load_key(at.saturating_duration_since(self.started).as_millis() as u64);
                }
                // A click off the HUD's windows closes an open shell or charge list.
                if let mtc_input::InputEvent::Button { button: mtc_input::MouseButton::Left, down: true, pos, .. } = event
                    && (self.shell_list.is_some() || self.charge_list_open)
                    && !own_window_at(pos)
                {
                    self.shell_list = None;
                    self.charge_list_open = false;
                }
                // Seats change by holding the mouse on the seat menu: read it soon after.
                if let mtc_input::InputEvent::Button { button: mtc_input::MouseButton::Left, down, pos, at } = event {
                    let at_ms = at.saturating_duration_since(self.started).as_millis() as u64;
                    if !down {
                        self.seats.released(at_ms);
                    } else if through_game && is_foreground(&self.flags.window) && self.geometry.is_some() {
                        let (fx, fy) = (pos.0 - self.screen_offset.0, pos.1 - self.screen_offset.1);
                        self.seats.pressed((f64::from(fx) + 0.5, f64::from(fy) + 0.5), at_ms);
                    }
                }
                if let mtc_input::InputEvent::Key { vk: vk @ (VK_M | VK_X), down: true, at } = event
                    && is_foreground(&self.flags.window)
                {
                    self.view_key = Some((vk, at));
                    if let Some(l) = &self.flags.latency {
                        l.lock().expect("latency lock").key = Some(at);
                    }
                }
                let forward_to_game = match event {
                    mtc_input::InputEvent::Key { .. } | mtc_input::InputEvent::Button { down: false, .. } => true,
                    mtc_input::InputEvent::Button { down: true, .. } | mtc_input::InputEvent::Wheel { .. } => through_game,
                };
                if forward_to_game {
                    self.pending_input.push(event);
                }
            }
        }
        if self.foreground_since.is_none() && is_foreground(&self.flags.window) {
            self.foreground_since = Some(Instant::now());
        }
        if self.input_blocked() && !self.input_blocked_shown {
            self.input_blocked_shown = true;
            log::warn!(
                "No key or click has reached the calculator in {} s with Roblox in front (Roblox runs as administrator): the panels ask to run the calculator as administrator too; shots are timed from the screen",
                INPUT_BLOCKED_AFTER.as_secs()
            );
        }
        let looking = self.view_key.is_some_and(|(_, at)| at.elapsed() < VIEW_KEY_WINDOW);
        let v1_input = self.last_view.is_some_and(|(v, _)| v == Some(mtc_vision::map::MapView::Full))
            && self.pending_input.iter().any(|e| matches!(e, mtc_input::InputEvent::Wheel { .. } | mtc_input::InputEvent::Button { button: mtc_input::MouseButton::Left, .. }));
        let interval = if looking || self.maps.marker_dragging() || v1_input {
            Duration::ZERO
        } else if self.maps.v1_moving() {
            PAN_PROCESS_INTERVAL
        } else if self.idle {
            IDLE_INTERVAL
        } else {
            PROCESS_INTERVAL
        };
        if self.last_processed.elapsed() < interval {
            self.stats.skipped_work += arrived.elapsed();
            self.stats.part(stats::Part::Skipped, handler_cycles.started());
            return Ok(());
        }
        self.last_processed = Instant::now();
        // How old the picture is on arrival (from the frame's capture time).
        let frame_age = frame.timestamp().ok().map(|t| stats::frame_age_ms(t.Duration));
        if let Some(age) = frame_age {
            self.stats.frame_ages.push(age);
        }
        let captured = frame_age.map(|age| Instant::now().checked_sub(Duration::from_secs_f64(age.max(0.0) / 1000.0)).unwrap_or_else(Instant::now));
        if self.geometry_checked.elapsed() > Duration::from_secs(1) {
            self.geometry = WindowGeometry::query(&self.flags.window).ok().or(self.geometry);
            self.display_hz = mtc_capture::window::display_refresh_hz(windows::Win32::Foundation::HWND(self.flags.window.as_raw_hwnd())).or(self.display_hz);
            self.geometry_checked = Instant::now();
            self.shift_due = true;
        }
        let Some(geometry) = self.geometry else {
            return Ok(());
        };
        let frame_size = (frame.width(), frame.height());
        // A restored window's picture can sit up-left of its geometry: told by the black it
        // leaves at the frame's bottom and right, with each geometry query.
        if std::mem::take(&mut self.shift_due) && frame_size.0 as i32 > geometry.client.width {
            self.shift_regions.resize_with(2, Region::default);
            self.readback.read_regions(frame, &shift_probes(frame_size), &mut self.shift_regions)?;
            if let Some(shift) = picture_shift(&region_view(&self.shift_regions[0]), &region_view(&self.shift_regions[1]))
                && shift != self.shift
            {
                log::info!("The picture is ({}, {}) px up-left of the window geometry", shift.0, shift.1);
                self.shift = shift;
            }
        }
        let mut placement = placement_of(&geometry, frame_size.0 as i32, self.shift);
        // Where the geometry puts the client: the containers are looked for from there.
        let geometry_origin = placement.origin;
        self.locator.place(&mut placement);
        if placement.layout != self.aim_layout {
            // The first configuration is already on screen; a later one is laid out anew.
            let changed_at = self.configs_seen.then(|| self.started.elapsed().as_millis() as u64);
            self.configs_seen = true;
            self.bottom.reset(changed_at, self.prefs.rows_off(&placement.layout, true));
            self.readout_rows.reset(changed_at, self.prefs.rows_off(&placement.layout, false));
            self.missing.reset();
        }
        let origin = placement.origin;
        self.screen_offset = (geometry.client.x - origin.0, geometry.client.y - origin.1);
        self.placement = placement;
        self.overlay_scales = placement.layout.overlay_scales();
        if placement.layout != self.aim_layout {
            self.aim_layout = placement.layout;
            self.aim.set_scale(self.aim_layout.readout_text());
            self.aim.set_shadow_offsets(self.aim_layout.readout_shadow());
            self.aim.set_line_offset(0);
            self.readout_fit.reset(self.aim_layout.readout_text());
            self.ui_text.set_factor(1.0);
            self.text_factor = 1.0;
            self.start_from_remembered_fit();
            self.cues = CueReader::for_placement(&placement);
            self.cues.set_text_factor(self.text_factor);
            self.hint_row.reset();
            self.maps.set_placement(&placement);
            let l = self.aim_layout;
            let mapped = if placement.is_reference() { "the reference configuration" } else { "read mapped to the reference geometry, the HUD placed for it" };
            let c = geometry.client_in_frame();
            log::info!("Display configuration: {}x{}, {}% ({mapped}); captured frame {}x{}, client at ({}, {}) in it", l.width, l.height, l.dpi * 100 / 96, frame_size.0, frame_size.1, c.x, c.y);
        }
        // The picture found off the window geometry: the readout's line offset was fitted at the
        // old place, so the readout is fitted again.
        let offset = self.locator.picture_offset();
        if offset != self.picture_offset {
            self.picture_offset = offset;
            self.aim.set_scale(self.aim_layout.readout_text());
            self.aim.set_line_offset(0);
            self.readout_fit.reset(self.aim_layout.readout_text());
            self.ui_text.set_factor(1.0);
            self.text_factor = 1.0;
            self.start_from_remembered_fit();
            self.cues.set_text_factor(self.text_factor);
        }
        let started = Instant::now();
        let cyc = self.stats.part(stats::Part::Top, handler_cycles.started());
        if let Some(l) = &self.flags.latency {
            l.lock().expect("latency lock").client = Some((geometry.client.x, geometry.client.y));
        }
        // The readout is searched for at the idle rate while absent (`OTHER_WEAPON_INTERVAL` under a
        // weapon decided to be no artillery); once found, only the columns around it are read back.
        let unread_long = self.unread_since.is_some_and(|t| t.elapsed() >= UNREAD_SLOW_AFTER);
        let artillery_or_unknown = self.loading.weapon().is_none() || self.loading.is_artillery();
        let read_aim = if self.aim_present {
            !unread_long || self.last_aim.elapsed() >= UNREAD_INTERVAL
        } else {
            self.last_aim.elapsed() >= if artillery_or_unknown { IDLE_INTERVAL } else { OTHER_WEAPON_INTERVAL }
        };
        let near = read_aim && self.aim.knows_place();
        // The readout's region as the reader sees it (at its placement's `bottom_origin`: the
        // readout's own rows, `readout_rows`) and the frame rectangle read for it.
        let rp = placement.bottom_moved(self.readout_rows.shift());
        self.fail_shots.screen = failshots::Screen {
            frame: frame_size,
            client: [origin.0, origin.1, placement.layout.width as i32, placement.layout.height as i32],
            dpi: placement.layout.dpi,
            readout_rows: self.readout_rows.shift().1,
        };
        let bottom = rp.bottom_origin();
        let aim_rect = if read_aim { self.aim.wanted_region(bottom) } else { (0, 0, 0, 0) };
        let (x, y, w, h) = if read_aim { rp.bottom_source(aim_rect, frame_size) } else { (0, 0, 0, 0) };
        let mut rects = vec![(x, y, w as u32, h as u32)];
        // The cues where this configuration puts them (`CueReader::for_placement`).
        rects.extend(self.cues.regions(origin).iter().map(|&(x, y, w, h)| (x, y, w as u32, h as u32)));
        // Strips round the map containers not found on screen yet (`locator`).
        let probes_from = rects.len();
        let full_wanted = self.last_view.is_some_and(|(v, _)| v == Some(mtc_vision::map::MapView::Full))
            && self.maps.canvas().is_some_and(|t| t.zoom <= 1.0 + 1e-6);
        rects.extend(self.locator.wanted(placement.layout, full_wanted, self.started.elapsed().as_millis() as u64).into_iter().map(|(x, y, w, h)| (x + geometry_origin.0, y + geometry_origin.1, w as u32, h as u32)));
        // The band under the full map, while its hint row is looked for along it.
        let band_at = rects.len();
        let cue_ms = self.started.elapsed().as_millis() as u64;
        if let Some((x, y, w, h)) = self.hint_row.due(cue_ms).then(|| self.cues.ping_band(origin)) {
            rects.push((x, y, w as u32, h as u32));
        }
        self.regions.resize_with(rects.len(), Region::default);
        self.readback.read_regions(frame, &rects, &mut self.regions)?;
        let read_back = started.elapsed();
        let mut cyc = self.stats.part(stats::Part::Readback, cyc);

        let views: Vec<FrameView> = self.regions.iter().map(region_view).collect();
        let decode_start = Instant::now();
        let mut area_bytes = 0;
        let (result, readout_fresh) = if read_aim {
            self.last_aim = Instant::now();
            self.aim.set_clock(cue_ms);
            // The translated labels, looked for once a second while the readout does not read: not
            // only at the gunner seat, as the seat menu does not read translated either.
            // Once confirmed English or already flagged, skip translated-label checks.
            let foreign_due = artillery_or_unknown
                && !self.status.not_english()
                && !self.status.english_confirmed()
                && self.foreign_checked_ms.is_none_or(|t| cue_ms.saturating_sub(t) >= status::FOREIGN_CHECK_MS);
            let mut foreign = None;
            // The region's text as on the frame last decoded, with the reader set as then: that
            // result stands, and neither the resampling nor the decode is done again.
            let mask = readout_skip::TextMask::of(&views[0], (x, y, w as u32, h as u32));
            let settings = (self.aim.scale(), self.aim.line_offset());
            let (r, fresh) = match self.readout_skip.reuse(mask.as_ref(), settings, Instant::now()) {
                Some(r) => (r, false),
                None => {
                    let remapped = (!placement.is_reference()).then(|| rp.bottom_remap(&views[0], aim_rect));
                    cyc = self.stats.part(stats::Part::Remap, cyc);
                    let aim_view = remapped.as_ref().map_or(views[0], |r| r.view());
                    let (r, this_region) = match near.then(|| self.aim.read_near(&aim_view, bottom)).flatten() {
                        Some(r) => (r, true),
                        None if near => {
                            // Not at its last place: the whole area, from the same frame.
                            let area = self.aim.wanted_region(bottom);
                            let (x, y, w, h) = rp.bottom_source(area, frame_size);
                            self.readback.read_regions(frame, &[(x, y, w as u32, h as u32)], &mut self.aim_area)?;
                            area_bytes = self.aim_area[0].data.len();
                            let remapped = (!placement.is_reference()).then(|| rp.bottom_remap(&region_view(&self.aim_area[0]), area));
                            let whole = remapped.as_ref().map_or(region_view(&self.aim_area[0]), |r| r.view());
                            let r = self.aim.read(&whole, bottom);
                            if foreign_due && !matches!(r, AimResult::Read(_)) {
                                foreign = Some(self.aim.foreign_labels(&whole, bottom));
                            }
                            (r, false)
                        }
                        None => {
                            let r = self.aim.read(&aim_view, bottom);
                            if foreign_due && !matches!(r, AimResult::Read(_)) {
                                foreign = Some(self.aim.foreign_labels(&aim_view, bottom));
                            }
                            (r, true)
                        }
                    };
                    if let Some(f) = foreign {
                        self.foreign_checked_ms = Some(cue_ms);
                        let found = f.is_some_and(|f| f.found);
                        if found && !self.status.not_english() {
                            log::info!("Readout labels in another language at x {} (score {:.2}, azimuth {:.2})", f.map_or(0, |f| f.centre), f.map_or(0.0, |f| f.score), f.map_or(0.0, |f| f.azimuth));
                        }
                        self.status.foreign_labels(found, cue_ms);
                    }
                    self.readout_skip.decoded(mask.filter(|_| this_region), settings, &r, Instant::now());
                    (r, true)
                }
            };
            if let Some(x) = self.aim.take_new_place() {
                log::info!("Angle readout found off the places the ammo bar's rule gives, at reader x {x}: looked at there from now on");
            }
            // A reading that moved faster than the gun turns is a misread: not read.
            let r = self.readout_guard.check(r, self.loading.weapon(), Instant::now());
            // A tank's gunner seat has no readout to read.
            if artillery_or_unknown && self.loading.gunner_seen(self.started.elapsed().as_millis() as u64) {
                let kind = match &r {
                    AimResult::Read(_) => 0,
                    AimResult::Unreadable { .. } => 1,
                    AimResult::Absent => 2,
                };
                diag::note(diag::Event::Health(diag::Health::ReadoutAtGunner(kind)));
            }
            self.aim_present = !matches!(r, AimResult::Absent);
            self.unread_since = match &r {
                AimResult::Unreadable { .. } => self.unread_since.or(Some(Instant::now())),
                _ => None,
            };
            // The readout lost right after it was read, or seen but not made out: the region just
            // read, for a problem report.
            let now_s = self.started.elapsed().as_secs_f64();
            let kind = match &r {
                AimResult::Read(_) => {
                    self.last_read_at = Some(Instant::now());
                    None
                }
                AimResult::Unreadable { .. } => Some("readout-unread"),
                AimResult::Absent => self.last_read_at.filter(|t| t.elapsed() <= READOUT_LOST_WITHIN).map(|_| "readout-lost"),
            };
            if let Some(kind) = kind.filter(|k| self.fail_shots.wants(k, now_s)) {
                self.fail_shots.add(kind, now_s, &[&self.regions[0]]);
            }
            (r, fresh)
        } else {
            (AimResult::Absent, false)
        };
        // Read poorly at the rule's scale: the scale and line offset found on screen
        // (`readout_fit`), from the whole area read back on the frame a try starts.
        if read_aim {
            let now = Instant::now();
            self.readout_fit.note(&result, now);
            if self.readout_fit.wants_area(now) {
                let area = AimReader::whole_region(bottom);
                let (x, y, w, h) = rp.bottom_source(area, frame_size);
                self.readback.read_regions(frame, &[(x, y, w as u32, h as u32)], &mut self.aim_area)?;
                let remapped = (!placement.is_reference()).then(|| rp.bottom_remap(&region_view(&self.aim_area[0]), area));
                let copy = readout_fit::AreaCopy::of(&remapped.as_ref().map_or(region_view(&self.aim_area[0]), |r| r.view()));
                self.readout_fit.offer(copy, bottom, now);
            }
            if let Some(fit) = self.readout_fit.poll(now) {
                self.aim.set_scale(self.readout_fit.scale_for(fit));
                self.aim.set_line_offset(fit.dy);
                log::info!("Angle readout fitted on screen: text {:.3} times the rule's, value lines {:+} px (decode cost {})", fit.factor, fit.dy, fit.cost);
                diag::note(diag::Event::ReadoutFit(fit.factor, fit.dy, fit.cost));
                // A text size step up (not a rule a little off): the loading UI's text is as much
                // larger.
                self.text_factor = if fit.factor >= readout_fit::TEXT_SIZE_RAISED { fit.factor } else { 1.0 };
                self.ui_text.set_factor(self.text_factor);
                self.cues.set_text_factor(self.text_factor);
                self.prefs.remember_readout_fit(&self.aim_layout, fit);
                self.prefs.save();
            }
        }
        let cues = self.cues.read_views(&views[1..probes_from], origin);
        let cues = self.hint_row.after_read(&mut self.cues, cues, views.get(band_at), &views[1..probes_from], origin, cue_ms);
        // A whole-picture offset found from the minimap: the cues and the map views move with it.
        let full_open = cues.shows(mtc_vision::map::MapView::Full)
            && self.maps.canvas().is_some_and(|t| t.zoom <= 1.0 + 1e-6);
        if band_at > probes_from && self.locator.take(&views[probes_from..band_at], geometry_origin, full_open) {
            placement.origin = geometry_origin;
            self.locator.place(&mut placement);
            self.cues = CueReader::for_placement(&placement);
            self.cues.set_text_factor(self.text_factor);
            self.hint_row.apply(&mut self.cues);
            self.maps.set_placement(&placement);
        }
        let cyc = self.stats.part(stats::Part::Decode, cyc);
        self.idle = !self.aim_present && cues.primary().is_none();
        // The readout not found where it is looked for while it may be on screen: looked for over
        // the rows around (`readout_rows`), its own search apart from the weapon box's.
        if read_aim {
            let ms = self.started.elapsed().as_millis() as u64;
            self.readout_rows.note(matches!(result, AimResult::Read(_)), matches!(result, AimResult::Absent), ms);
            let may_show = self.seats.may_be_gunner(ms, SEAT_MENU_RECENT_MS) && plain_view(&cues) && (self.loading.weapon().is_none() || self.loading.is_artillery());
            if self.readout_rows.due(may_show, seat_weapon_key(self.seats.seat_changes().0, self.loading.weapon()), ms) {
                let area = AimReader::rows_region(bottom);
                let (x, y, w, h) = rp.bottom_source(area, frame_size);
                self.readback.read_regions(frame, &[(x, y, w as u32, h as u32)], &mut self.aim_area)?;
                let remapped = (!placement.is_reference()).then(|| rp.bottom_remap(&region_view(&self.aim_area[0]), area));
                let found = self.aim.find_rows(&remapped.as_ref().map_or(region_view(&self.aim_area[0]), |r| r.view()), bottom);
                if let Some(rows) = self.readout_rows.found(found.as_ref().map(|f| f.0)) {
                    log::info!("Angle readout found {rows:+} rows from its rule (read there: {} {}); read there from now on at this configuration", found.as_ref().map_or("", |f| f.1.elevation_text.as_str()), found.as_ref().map_or("", |f| f.1.azimuth_text.as_str()));
                    diag::note(diag::Event::ReadoutRows(rows));
                    self.prefs.remember_rows_off(&self.aim_layout, false, rows);
                    self.prefs.save();
                }
            }
        }
        let view = (cues.primary(), cues.scoped());
        let full = |v: (Option<mtc_vision::map::MapView>, bool)| v.0 == Some(mtc_vision::map::MapView::Full);
        let mini = |v: (Option<mtc_vision::map::MapView>, bool)| v.0 == Some(mtc_vision::map::MapView::Mini);
        // Back on V3 from V1 or V2 (not from nothing: a respawn or a loading screen), or left it.
        let v1_or_v2 = |v: (Option<mtc_vision::map::MapView>, bool)| matches!(v.0, Some(mtc_vision::map::MapView::Full | mtc_vision::map::MapView::Scope));
        let back_on_v3 = mini(view) && self.last_view.is_some_and(v1_or_v2);
        let left_v3 = v1_or_v2(view) && self.last_view.is_some_and(mini);
        if let (Some(l), Some(last)) = (&self.flags.latency, self.last_view)
            && full(last) != full(view)
        {
            l.lock().expect("latency lock").detected = Some((full(view), started));
        }
        if let Some(last) = self.last_view.filter(|&v| v != view)
            && let Some((vk, at)) = self.view_key.take()
        {
            let key = if vk == VK_M { "M" } else { "X" };
            let processed = started.saturating_duration_since(at).as_secs_f64() * 1000.0;
            // When the game's frame with the new view was composed, from the key.
            let shown = frame_age.map(|age| processed - age).filter(|&ms| ms > 0.0 && ms < VIEW_KEY_WINDOW.as_secs_f64() * 1000.0);
            if let Some(ms) = shown.filter(|_| vk == VK_M) {
                let times = &mut self.view_switch_ms[usize::from(mini(view))];
                times.push_back(ms);
                while times.len() > 20 {
                    times.pop_front();
                }
            }
            let shown = shown.map_or(String::new(), |ms| format!(", the picture changed {ms:.0} ms after the key"));
            log::info!("View {} -> {}: handled {processed:.0} ms after {key}{shown}", view_name(last), view_name(view));
        }
        if let Some((vk, _)) = self.view_key.filter(|&(_, at)| at.elapsed() >= VIEW_KEY_WINDOW) {
            log::info!("No view change within {} ms of {} ({})", if vk == VK_M { "M" } else { "X" }, VIEW_KEY_WINDOW.as_millis(), view_name(view));
            // The view cues' regions (the full map's hint row, the minimap's M box), for a report.
            let now_s = self.started.elapsed().as_secs_f64();
            if self.fail_shots.wants("view-none", now_s) && self.regions.len() > 2 {
                self.fail_shots.add("view-none", now_s, &[&self.regions[1], &self.regions[2]]);
            }
            self.view_key = None;
        }
        self.last_view = Some(view);
        // M pressed and the view not changed yet (a change takes the key above): the loading
        // menu's marks go with the view to come. Off V3 at once (the menu went 49–65 ms after the
        // key, with the view; marks removed a little early look in step, removed late they lag);
        // back to V3 when the game's frame shows it, measured on earlier presses. The screen
        // decides once it changes, or 600 ms on, unchanged.
        let m_pressed = self.view_key.filter(|&(vk, at)| vk == VK_M && at.elapsed() < VIEW_KEY_WINDOW).map(|(_, at)| at);
        let due_ms = if mini(view) { 0.0 } else { self.view_switch_due_ms(true) };
        let switch_due = m_pressed.filter(|at| at.elapsed().as_secs_f64() * 1000.0 >= due_ms);
        let menu_view = if switch_due.is_some() { v1_or_v2(view) } else { mini(view) };
        let decoded = decode_start.elapsed();
        let bytes = self.regions.iter().map(|r| r.data.len()).sum::<usize>() + area_bytes;
        self.stats.record(read_back, decoded, bytes, started.elapsed().as_secs_f64() * 1000.0, &result);
        if let (AimResult::Read(r), Some(weapon)) = (&result, self.loading.weapon()) {
            plan::see_elevation(&mut self.elevation_seen, weapon, r.elevation);
        }
        // The readout the landing prediction is made from: kept through an unreadable
        // frame (a muzzle flash over the digits).
        self.reading = match &result {
            AimResult::Read(r) => Some((r.elevation, r.azimuth)),
            AimResult::Unreadable { .. } => self.reading,
            AimResult::Absent => None,
        };
        self.fire.predict(self.reading);
        self.fire.set_rule(self.prefs.charge_rule, self.reading.map(|r| r.0));

        let now_ms = self.started.elapsed().as_millis() as u64;
        if let Some(at) = switch_due.filter(|&at| self.view_predicted != Some(at)) {
            self.view_predicted = Some(at);
            let marks_before = self.loading.menu_cards(now_ms).is_some();
            let key_ms = at.saturating_duration_since(self.started).as_millis() as u64;
            if mini(view) {
                self.loading.left_v3(now_ms);
                if marks_before {
                    self.loading.m_on_v3(key_ms);
                }
            } else if v1_or_v2(view) {
                self.loading.back_on_v3(now_ms);
            }
            let elapsed = at.elapsed().as_secs_f64() * 1000.0;
            if marks_before && mini(view) {
                log::info!("Loading menu marks: removed {elapsed:.0} ms after M");
            } else if self.loading.menu_cards(now_ms).is_some() {
                let due = self.view_switch_due_ms(true) + VIEW_SWITCH_LEAD_MS;
                log::info!("Loading menu marks: drawn {elapsed:.0} ms after M (the picture is back on V3 after about {due:.0} ms, as measured)");
            }
        }
        if left_v3 {
            self.loading.left_v3(now_ms);
        }
        if back_on_v3 {
            self.loading.back_on_v3(now_ms);
        }
        self.maps.see(&cues, now_ms);
        self.maps.focus(is_foreground(&self.flags.window));
        let v1 = cues.shows(mtc_vision::map::MapView::Full);
        self.handle_input(&placement, cues.remove_hint(), v1);
        self.map_hover = if v1 { self.target_under_pointer(&placement) } else { None };
        if !v1 {
            self.panel_hover = None;
        }
        // The panels follow the view before the map work below (a V1 registration takes 25–50
        // ms): measured on screen, the plan panel showed 72 ms after V1 was seen when it waited
        // (`--latency`). The panels show the solutions as of the last frame meanwhile.
        let cyc = self.stats.part(stats::Part::Logic, cyc);
        if !matches!(result, AimResult::Absent) {
            self.readout_seen_ms = Some(now_ms);
        }
        self.update_overlay(&geometry, &placement, &result, now_ms, cues.scoped(), v1);
        if let Some((seat, offset)) = self.panel_migrated.take() {
            self.set_panel_offset(seat, offset);
        }
        // The status card at the panel's place while no panel shows.
        let card = (is_foreground(&self.flags.window) && !self.panel_shown.get()).then(|| self.status.card(self.status_anchor(&geometry, &placement), placement.layout.overlay_scales().1)).flatten();
        self.flags.overlay.show_status(card);
        // One settings window, centred on the game, at the screen's display scaling like
        // an ordinary program (at most its 150 % size); the startup question likewise.
        let centre = (geometry.client.x + geometry.client.width / 2, geometry.client.y + geometry.client.height / 2);
        let window_scale = (placement.layout.dpi as f32 / 144.0).min(1.0);
        self.flags.overlay.show_settings(self.settings_open.then(|| self.prefs.settings_state(centre, window_scale, self.report_note.clone())));
        self.flags.overlay.show_consent(self.consent_open.then_some(mtc_overlay::ConsentState { centre, dont_ask: self.consent_dont_ask, scale: window_scale }));
        self.flags.overlay.show_checklist(self.checklist_open.then(|| self.checklist_state(centre, window_scale, now_ms)));
        // A real map recognised over the debug map chosen in the settings: the setting goes back to
        // automatic.
        if self.maps.take_debug_dropped() {
            self.prefs.debug_map = false;
            self.prefs.save();
        }
        // A report asked for from the notification area: the full one, on this frame.
        if REPORT_ASKED.swap(0, Ordering::SeqCst) != 0 {
            self.report_pending = true;
            self.report_shots_asked = REPORT_SHOTS.swap(false, Ordering::SeqCst);
        }
        if self.report_pending {
            self.report_pending = false;
            let shots = self.prefs.report_screenshots || std::mem::take(&mut self.report_shots_asked);
            self.report_note = Some(match self.problem_report(frame, &placement, frame_size, shots) {
                Ok(zip) => {
                    show_in_explorer(&zip);
                    let detected: Vec<&str> = self.status.active().iter().map(|p| p.title()).collect();
                    if detected.is_empty() {
                        mtc_overlay::lang::t("report.saved").to_owned()
                    } else {
                        format!("{} {}", mtc_overlay::lang::t("report.saved"), mtc_overlay::lang::tf("report.detected", &[&detected.join(" · ")]))
                    }
                }
                Err(e) => mtc_overlay::lang::tf("report.failed", &[&e]),
            });
        }
        // The marks likewise: on the view now on screen with the last registration (a reopened V1
        // keeps its canvas), drawn again below if the map work moves them. While V1 moves (the
        // canvas follows the input) they are drawn here only, before the map work (2–4 ms), so
        // they reach the screen with the game's step; again below only if the work rebased it.
        let rebases_before = self.maps.canvas_rebases();
        self.show_marks(&placement);
        let cyc = self.stats.part(stats::Part::Panels, cyc);
        // Off the reference a view is read where its container is here and resampled onto the
        // reference container.
        let map_origin = placement.bottom_origin();
        let map_due = self.maps.wanted(&cues, map_origin, now_ms);
        let map_read = map_due.is_some();
        self.stats.part(stats::Part::MapCheck, cyc);
        if let Some((view, rect)) = map_due {
            let map_started = Instant::now();
            let c = stats::cycles();
            let (mx, my, mw, mh) = placement.map_source(view, rect, frame_size);
            self.readback.read_region(frame, mx, my, mw as u32, mh as u32, &mut self.map_region)?;
            let c = self.stats.part(stats::Part::MapReadback, c);
            let cursor = cursor_position().map(|(cx, cy)| {
                let (fx, fy) = (cx - self.screen_offset.0, cy - self.screen_offset.1);
                placement.frame_to_map(view, (f64::from(fx) + 0.5, f64::from(fy) + 0.5))
            });
            let input = maps::MapInput {
                dragging: self.press.is_some(),
                right_click: self.input.as_ref().map(|_| self.last_right_click.is_some_and(|t| t.elapsed() <= RIGHT_CLICK_WINDOW)),
                placed: self.last_place.map(|(at, pos)| (at.saturating_duration_since(self.started).as_millis() as u64, pos)),
                right_clicked: self.last_right_v1.map(|(at, pos)| (at.saturating_duration_since(self.started).as_millis() as u64, pos)),
                left_clicked: self.last_left_v1.map(|(at, down, up)| (at.saturating_duration_since(self.started).as_millis() as u64, down, up)),
                captured,
                tracked: self.input.is_some() && (!self.flags.roblox_elevated || self.input_seen),
            };
            let remapped = (!placement.is_reference()).then(|| placement.map_remap(view, &region_view(&self.map_region), rect));
            let c = self.stats.part(stats::Part::Remap, c);
            let map_view = remapped.as_ref().map_or_else(|| region_view(&self.map_region), |r| r.view());
            self.maps.process(&map_view, view, &cues, map_origin, cursor, input, now_ms);
            self.stats.part(stats::Part::Map, c);
            self.stats.map_reads += 1;
            self.stats.map_work += map_started.elapsed();
            if view == mtc_vision::map::MapView::Full {
                self.log_v1_frame(cursor);
            }
            self.log_arrow();
        }
        // Not with no game view on screen (lobby, menus): no loading UI or seat menu there. At
        // another configuration the region is read where the bottom group puts it and resampled
        // to the reference geometry.
        if let Some(reader) = self.ui_text.poll(placement.layout) {
            self.loading.set_reader(reader, placement.layout);
        }
        // The weapon box with its group read where it sits (`bottom`), apart from the readout.
        let bp = self.bottom.place(&placement);
        let box_origin = bp.bottom_origin();
        if !self.idle
            && let Some(rect) = self.loading.wanted(box_origin, now_ms)
        {
            let t = Instant::now();
            let c = stats::cycles();
            let (lx, ly, lw, lh) = bp.bottom_source(rect, frame_size);
            self.readback.read_region(frame, lx, ly, lw as u32, lh as u32, &mut self.loading_region)?;
            let c = self.stats.part(stats::Part::LoadingReadback, c);
            let remapped = (!placement.is_reference()).then(|| bp.bottom_remap(&region_view(&self.loading_region), rect));
            let c = self.stats.part(stats::Part::Remap, c);
            let view = remapped.as_ref().map_or_else(|| region_view(&self.loading_region), |r| r.view());
            // With the readout dropped out at the gunner seat, the bar is looked for where it last was.
            let held_x = self.gunner_hold.borrow().as_ref().map(|h| h.reading.anchor_x);
            self.loading.watch_label(held_x.is_some());
            self.loading.set_countdown_box(bp.countdown_box());
            let screen = mtc_vision::layout::Screen { view: region_view(&self.loading_region), placement: bp };
            self.loading.process(&view, &screen, box_origin, label_centre(&result), held_x, cues.shows(mtc_vision::map::MapView::Full), now_ms);
            if let Some(color) = self.loading.take_action_color() {
                self.prefs.action_color = color;
                self.prefs.save();
            }
            // Measured only as at the gunner seat: the readout read on this frame, no map or sight
            // over the screen.
            let gunner_view = matches!(result, AimResult::Read(_)) && cues.primary() == Some(mtc_vision::map::MapView::Mini) && !cues.scoped();
            if let Some(rows) = self.bottom.observe(&view, box_origin, gunner_view, now_ms) {
                self.prefs.remember_rows_off(&placement.layout, true, rows);
                self.prefs.save();
            }
            let now_s = self.started.elapsed().as_secs_f64();
            if self.loading.take_failure() && self.fail_shots.wants("loading-unread", now_s) {
                self.fail_shots.add("loading-unread", now_s, &[&self.loading_region]);
            }
            let [texts, weapon, decide] = std::mem::take(&mut self.loading.cost);
            self.stats.part_less(stats::Part::Loading, c, texts.0 + weapon.0 + decide.0);
            self.stats.add(stats::Part::LoadingTexts, texts);
            self.stats.add(stats::Part::LoadingWeapon, weapon);
            self.stats.add(stats::Part::LoadingDecide, decide);
            self.stats.loading.0 += 1;
            self.stats.loading.1 += t.elapsed();
            if let Some((cards, read)) = self.loading.take_text_health() {
                diag::note(diag::Event::Health(diag::Health::Cards(cards as u32, read as u32)));
            }
        }
        // The seat menu, with the seat this frame shows (as the panel decides it): the column it was
        // last in, then, when it left it, all of them.
        let seat = frame_seat(&result, &self.loading, now_ms);
        while !self.idle
            && let Some((x, y, w, h)) = self.seats.wanted(&placement, frame_size, seat, now_ms)
        {
            let t = Instant::now();
            let c = stats::cycles();
            self.readback.read_region(frame, x, y, w as u32, h as u32, &mut self.seat_region)?;
            let c = self.stats.part(stats::Part::SeatReadback, c);
            self.seats.process(&region_view(&self.seat_region), &placement, seat, now_ms);
            self.stats.part(stats::Part::Seats, c);
            self.stats.seats.0 += 1;
            self.stats.seats.1 += t.elapsed();
        }
        let gunner = self.seats.gunner_now() && !cues.shows(mtc_vision::map::MapView::Full);
        let readout_scale = self.aim.scale().label.1 / self.aim_layout.readout_text().label.1;
        watch_missing(&mut self.missing, &self.bottom, self.readout_rows.shift().1, gunner, (self.loading.is_artillery(), self.aim_present), readout_scale, now_ms);
        self.loading.look_wider(self.missing.look_wider(now_ms));
        self.status.update(status::Seen {
            admin: self.input_blocked(),
            readout_missing: self.missing.missing_long(now_ms),
            map_data_failed: self.fire.heights_failed(),
            map_unknown: self.maps.unrecognised(),
            readout_read: matches!(&result, AimResult::Read(r) if r.label >= status::ENGLISH_LABEL_MIN),
            readout_fresh: readout_fresh && matches!(result, AimResult::Read(_)),
            now_ms,
        });
        let c = stats::cycles();
        for action in self.flags.overlay.take_actions() {
            match action {
                PanelAction::Select(label) => self.fire.select(&label),
                PanelAction::Follow(letter) => {
                    log::info!("Following {letter}'s markers (squad row)");
                    self.maps.follow(letter);
                }
                // The shell and charge lists: one open at a time; a click elsewhere closes them.
                PanelAction::Menu(open) => {
                    self.shell_list = open.then(|| self.loading.first_page());
                    self.charge_list_open = false;
                }
                PanelAction::ChargeMenu(open) => {
                    self.charge_list_open = open;
                    self.shell_list = None;
                }
                PanelAction::Pick(pick) => match pick {
                    mtc_overlay::MenuPick::More(start) | mtc_overlay::MenuPick::Back(Some(start)) => self.shell_list = Some(loading::ListPage::Guns(start)),
                    mtc_overlay::MenuPick::Back(None) => self.shell_list = Some(loading::ListPage::Shells),
                    // A gun picked: its shells next.
                    mtc_overlay::MenuPick::Gun(_) => {
                        self.loading.pick_from_list(&pick);
                        self.shell_list = Some(loading::ListPage::Shells);
                    }
                    _ => {
                        self.loading.pick_from_list(&pick);
                        self.shell_list = None;
                        self.charge_list_open = false;
                    }
                },
                PanelAction::UpdateGun => {
                    self.fire.update_gun(&self.maps, self.seats.own_seat());
                    self.gun_updates += 1;
                    match (self.fire.gun(), self.fire.map()) {
                        (Some(g), Some(m)) => log::info!("Gun updated by the player: x {:.1} m  y {:.1} m", g.map.0 * m.size_m(), g.map.1 * m.size_m()),
                        _ => log::info!("Gun update pressed with no arrow seen"),
                    }
                }
                PanelAction::Arc(high) => self.fire.choose_arc(high),
                PanelAction::ArcAuto => self.fire.arc_auto(),
                PanelAction::Hover(label) => self.panel_hover = label,
                PanelAction::Spot(i) => self.spot = plan::spot_key(&self.fire).map(|key| (key, i)),
                PanelAction::Terrain(open) => {
                    self.prefs.plan_terrain_open = open;
                    self.prefs.save();
                }
                PanelAction::Lock(locked) => {
                    log::info!("Gunner panel: {}", if locked { "locked" } else { "unlocked" });
                    self.prefs.panel_locked = locked;
                    self.prefs.save();
                }
                PanelAction::Settings(open) => self.settings_open = open,
                PanelAction::Dismiss(kind) => self.status.dismiss(&kind),
                PanelAction::Checklist(open) => self.checklist_open = open,
                PanelAction::Targets(open) => {
                    self.prefs.plan_targets_open = open;
                    self.prefs.save();
                }
                PanelAction::Diag(mtc_overlay::DiagAction::ViewData) => {
                    if let Some(path) = self.diag.view_file(self.prefs.diag_settings()) {
                        open::text_file(&path);
                    }
                }
                PanelAction::Diag(mtc_overlay::DiagAction::OpenLogs) => {
                    if let Some(dir) = logfile::dir() {
                        let _ = std::fs::create_dir_all(&dir);
                        open::folder(&dir);
                    }
                }
                PanelAction::Diag(mtc_overlay::DiagAction::CreateReport) => self.report_pending = true,
                PanelAction::Consent(choice) => match choice {
                    mtc_overlay::ConsentChoice::DontAsk(on) => self.consent_dont_ask = on,
                    mtc_overlay::ConsentChoice::Send => {
                        self.prefs.apply(mtc_overlay::Setting::Share(true));
                        self.prefs.consent_never = false;
                        self.prefs.save();
                        self.diag.set_sharing(true);
                        self.consent_open = false;
                        log::info!("Statistics: the player agreed to send them");
                    }
                    mtc_overlay::ConsentChoice::NotNow => {
                        if self.consent_dont_ask {
                            self.prefs.consent_never = true;
                            self.prefs.save();
                        }
                        self.consent_open = false;
                        log::info!("Statistics: the player chose not now{}", if self.consent_dont_ask { ", don't ask again" } else { "" });
                    }
                },
                PanelAction::Set(setting) => {
                    self.prefs.apply(setting);
                    self.prefs.save();
                    if let mtc_overlay::Setting::Share(_) = setting {
                        self.diag.set_sharing(self.prefs.sharing());
                    }
                    if let mtc_overlay::Setting::DebugMap(on) = setting {
                        self.maps.choose_debug_map(on);
                    }
                    if let mtc_overlay::Setting::Language(language) = setting {
                        mtc_overlay::lang::set_language(language);
                    }
                    if let mtc_overlay::Setting::Step(mtc_overlay::Stepper::DragOffset, _) = setting {
                        mtc_overlay::FOLLOW_OFFSET_US.store(i64::from(self.prefs.drag_offset_ms) * 1000, Ordering::Relaxed);
                    }
                    log::info!("Setting: {setting:?}");
                }
                PanelAction::Moved((x, y)) => {
                    if let Some(((dx, dy), scale)) = self.panel_default.get() {
                        let offset = ((x - dx) as f32 / scale, (y - dy) as f32 / scale);
                        self.set_panel_offset(self.panel_seat.get().unwrap_or(PanelSeat::Gunner), offset);
                    }
                }
            }
        }
        // A dragged marker moves every frame: its solutions wait for the drop. Nor while V1 pans or
        // zooms: solving takes 47–70 ms in the frame loop with nine targets, which stalled the
        // marks mid-drag, and nothing to solve for changes meanwhile.
        let c = self.stats.part(stats::Part::Actions, c);
        self.fire.set_elevation_range(plan::gun_range(&self.loading, self.elevation_seen.as_ref()));
        let solved = if !self.maps.marker_dragging() && !self.maps.v1_moving() { self.fire.update(&self.maps, self.loading.shell(), self.seats.own_seat()) } else { None };
        // A clicked marker of the member followed now, once it is among the targets.
        if let Some((label, at)) = &self.pending_select
            && (self.fire.select_listed(label) || at.elapsed() > PENDING_SELECT_MAX)
        {
            self.pending_select = None;
        }
        if let Some(took) = solved {
            self.stats.solves.0 += 1;
            self.stats.solves.1 += took;
        }
        let c = self.stats.part_n(stats::Part::Solve, c, u32::from(solved.is_some()));
        let (seat_changes, driver_entries) = self.seats.seat_changes();
        self.shots.note_counters(seat_changes, driver_entries, self.gun_updates);
        // The barrel's health from the gun's ring beside the seat menu, as F goes down and for a
        // shot just seen: read before updating shots so presses on this frame attach immediately.
        let pressed = self.fire_pressed.take();
        let mut ring_read: Option<Option<f32>> = None;
        if let Some(key_ms) = pressed {
            let (x, y, w, h) = mtc_vision::gun_ring::region(&placement, frame_size);
            let mut ring = None;
            if w > 0 && h > 0 {
                self.readback.read_region(frame, x, y, w as u32, h as u32, &mut self.ring_region)?;
                ring = mtc_vision::gun_ring::read(&region_view(&self.ring_region), &placement, self.text_factor).map(|r| r.health);
            }
            self.shots.barrel_at_press(key_ms, ring);
            ring_read = Some(ring);
        }
        self.shots.update(now_ms, self.reading, &mut self.loading, &mut self.maps, &self.fire, self.seats.own_seat());
        if self.shots.barrel_wanted() {
            let ring = match ring_read {
                Some(r) => r,
                None => {
                    let (x, y, w, h) = mtc_vision::gun_ring::region(&placement, frame_size);
                    if w > 0 && h > 0 {
                        self.readback.read_region(frame, x, y, w as u32, h as u32, &mut self.ring_region)?;
                        mtc_vision::gun_ring::read(&region_view(&self.ring_region), &placement, self.text_factor).map(|r| r.health)
                    } else {
                        None
                    }
                }
            };
            self.shots.barrel_read(ring);
        }
        // A shot's pictures for a problem report: the readout as it is fired, the map as it is due
        // to land; kept when the shot comes to no usable X, dropped otherwise.
        let now_s = self.started.elapsed().as_secs_f64();
        if let Some(shot) = self.shots.shots().last().filter(|s| self.pictured_shot.is_none_or(|k| s.lit_ms > k)) {
            self.pictured_shot = Some(shot.lit_ms);
            self.fail_shots.hold("shot-readout", shot.lit_ms, now_s, &self.regions[0]);
        }
        if map_read {
            for key in self.shots.landing_due(now_ms) {
                if !self.fail_shots.holds("landing-map", key) {
                    self.fail_shots.hold("landing-map", key, now_s, &self.map_region);
                }
            }
        }
        for settled in self.shots.take_settled() {
            if settled.worth_pictures() {
                log::info!("{}", settled.describe());
                self.fail_shots.release(settled.key);
            } else {
                self.fail_shots.forget(settled.key);
            }
        }
        // The flight panel under the minimap, while it shows (not with a map opened, as V1's
        // plan panel and V2's map take the screen's right side).
        self.flight.set_view(self.prefs.flight_view, &self.fire);
        self.flight.set_scenery(self.prefs.show_scenery);
        self.flight.update(&self.shots, &self.fire, now_ms, Instant::now());
        let minimap = cues.shows(mtc_vision::map::MapView::Mini) && !cues.shows(mtc_vision::map::MapView::Full) && !cues.shows(mtc_vision::map::MapView::Scope);
        let flight = (self.prefs.show_flight && minimap && is_foreground(&self.flags.window)).then(|| self.flight.state(&placement, self.screen_offset, self.prefs.flight_folded)).flatten();
        if let Some(state) = self.flight.changed(flight) {
            self.flags.overlay.show_flight(state);
        }
        for record in self.shots.take_records() {
            self.diag.add_shot(record);
        }
        self.diag.config((placement.layout.width, placement.layout.height), placement.layout.dpi, None, self.display_hz);
        self.diag.take_events();
        self.diag.maybe_send(|| self.prefs.diag_settings(), false);
        let c = self.stats.part(stats::Part::Shots, c);
        // The game shows the loading menu only on V3 (3019 recorded frames): its charge marks go
        // with V1 or V2 as the game's frame shows it, not with the next read of the menu.
        let charges = (is_foreground(&self.flags.window) && menu_view).then(|| self.charge_marks(&placement, now_ms)).flatten();
        self.flags.overlay.show_charges(charges);
        self.stats.part(stats::Part::Charges, c);

        // A sight counts with a map view beside it: a loading or vote screen is all black and
        // reads as scoped too (30 of 42 snapshots in one test session).
        if let Some(dir) = &self.flags.snapshots
            && (cues.shows(mtc_vision::map::MapView::Full)
                || cues.shows(mtc_vision::map::MapView::Scope)
                || (cues.scoped() && cues.primary().is_some()))
            && self.last_snapshot.is_none_or(|t| t.elapsed() >= if self.maps.v1_moving() && !hidden() { SNAPSHOT_MOVING } else { SNAPSHOT_INTERVAL })
            && is_foreground(&self.flags.window)
            && self.snapshots_taken < SNAPSHOT_MAX
        {
            self.last_snapshot = Some(Instant::now());
            self.snapshots_taken += 1;
            if self.snapshots_taken == SNAPSHOT_MAX {
                log::info!("{SNAPSHOT_MAX} snapshots taken, no more");
            }
            let path = dir.join(format!("{:07}.png", now_ms));
            std::thread::spawn(move || snapshot(&path));
        }
        let c = stats::cycles();
        if !self.maps.v1_active() || self.maps.canvas_rebases() != rebases_before {
            self.show_marks(&placement);
        }
        self.stats.part(stats::Part::Marks, c);
        match result {
            AimResult::Read(r) => {
                let text = (r.elevation_text.clone(), r.azimuth_text.clone());
                if self.last_text.as_ref() != Some(&text) {
                    let landing = self.fire.prediction().map(|p| format!("  -> lands {:.0} m out, {:.1} s", p.distance_m, p.time_s)).unwrap_or_default();
                    log::info!("elevation {:>7}°  azimuth {}°{landing}   (cost {}, area {}x{}) @{now_ms}", r.elevation_text, r.azimuth_text, r.cost, w, h);
                    self.last_text = Some(text);
                }
            }
            AimResult::Absent if self.last_text.is_some() => {
                log::info!("(angle readout not on screen)");
                self.last_text = None;
            }
            _ => {}
        }
        self.stats.frame_work += started.elapsed();
        let (n, t) = self.flags.overlay.take_map_draws();
        self.stats.map_draws.0 += n;
        self.stats.map_draws.1 += t;
        let c = stats::cycles();
        let since = self.stats_since;
        if let Some(mut report) = self.stats.maybe_report() {
            // What the working set holds beyond the private bytes and the heap: the height layers'
            // mapped pages read, and the readback's staging textures (driver memory).
            let heights: Vec<(f64, f64)> = self.fire.height_layers(|b| (stats::resident_mb(b), b.len() as f64 / 1e6));
            let (textures, staging) = self.readback.staging_bytes();
            report.heights_resident_mb = heights.iter().map(|h| h.0).sum();
            report.staging_mb = staging as f64 / 1e6;
            (report.readout_reused, report.readout_decoded) = self.readout_skip.take_counts();
            if report.readout_reused > 0 {
                log::info!("[readout] {} decoded, {} reused (text unchanged)", report.readout_decoded, report.readout_reused);
            }
            self.diag.add_report(report);
            // Every map step's share (not only those of the frames over 30 ms): cores, and calls a
            // second × ms a call.
            let seconds = since.elapsed().as_secs_f64().max(1.0);
            let laps = self.maps.take_laps();
            if !laps.is_empty() {
                let parts: Vec<String> = laps.iter().map(|(view, step, ms, n)| format!("{view} {step} {:.3} ({:.1}/s × {:.1} ms)", ms / 1000.0 / seconds, f64::from(*n) / seconds, ms / f64::from(*n))).collect();
                log::info!("[map parts] {}", parts.join(" · "));
            }
            let heights: Vec<String> = heights.iter().map(|(resident, mapped)| format!("{resident:.1}/{mapped:.0}")).collect();
            log::info!(
                "[memory parts] heap {:.1} MB · heightmap resident/mapped {} MB · readback staging textures {textures}, {:.1} MB · identification thumbnails {}",
                stats::heap_mb(),
                if heights.is_empty() { "-".to_owned() } else { heights.join(" + ") },
                staging as f64 / 1e6,
                thumbnails_note(self.maps.thumbnail_state())
            );
            if self.height_pages_released.elapsed() >= HEIGHT_PAGES_RELEASE {
                self.fire.release_height_pages();
                self.height_pages_released = Instant::now();
            }
            self.stats_since = Instant::now();
        }
        self.stats.part(stats::Part::Report, c);
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        self.flags.overlay.show_aim(None);
        Ok(())
    }
}

/// Where the angle readout's label is, when it is on screen.
fn label_centre(result: &AimResult) -> Option<i32> {
    match result {
        AimResult::Read(r) => Some(r.anchor_x),
        AimResult::Unreadable { anchor_x, .. } => Some(*anchor_x),
        AimResult::Absent => None,
    }
}

/// A view as the log names it: V1 full map, V2 scope map, V3 minimap.
fn view_name((map, scoped): (Option<mtc_vision::map::MapView>, bool)) -> String {
    use mtc_vision::map::MapView;
    let map = match map {
        Some(MapView::Full) => "V1",
        Some(MapView::Scope) => "V2",
        Some(MapView::Mini) => "V3",
        None => "no map",
    };
    if scoped { format!("{map} (scoped)") } else { map.to_owned() }
}

/// The seat a frame shows: the gunner's when the angle readout is read, the loader's when the
/// loader's ammo bar is there (the panel's rule).
/// Development (`--coverage`): one line for this replayed frame: its configuration, the view the
/// cues read, the readout, the loading UI's state, the seat menu, the map, and on the minimap the
/// objective letters read, on the full map the markers found with whole labels and on both whether
/// the player's arrow was found whole.
#[allow(clippy::too_many_arguments)]
fn coverage_line(placement: &Placement, frame: &FrameView, size: (u32, u32), cues: &mtc_vision::map::cues::ViewCues, aim: &AimResult, loading: &loading::LoadingPipeline, seats: &seats::SeatWatch, map: Option<&str>, t_ms: u64) {
    use mtc_vision::map::{MapTransform, MapView};
    let l = placement.layout;
    let view = match (cues.primary(), cues.scoped()) {
        (Some(MapView::Full), _) => "V1",
        (Some(MapView::Scope), _) => "V2",
        (Some(MapView::Mini), true) => "V3s",
        (Some(MapView::Mini), false) => "V3",
        (None, true) => "scoped",
        (None, false) => "none",
    };
    let readout = match aim {
        AimResult::Read(_) => "R",
        AimResult::Unreadable { .. } => "U",
        AimResult::Absent => "A",
    };
    let mut extra = String::new();
    if let Some(v) = cues.primary().filter(|v| matches!(v, MapView::Mini | MapView::Full)) {
        let origin = placement.bottom_origin();
        let rect = v.frame_rect(origin);
        let remapped = (!placement.is_reference()).then(|| {
            let (x, y, w, h) = placement.map_source(v, rect, size);
            placement.map_remap(v, &frame.sub(x, y, w as u32, h as u32), rect)
        });
        let view = remapped.as_ref().map_or(*frame, |r| r.view());
        let t = MapTransform::fixed(v, origin);
        let k = placement.map_icon_scale(v);
        // 1: a whole arrow, 2: fitted to a blob cut by the container's edge, 0: none.
        let arrow = mtc_vision::map::arrow::find_player_arrow_at(&view, &t, k).map_or(0, |a| if a.clipped { 2 } else { 1 });
        if v == MapView::Mini {
            let reader = mtc_vision::map::ObjectiveReader::new();
            let k = mtc_vision::map::objectives::objective_icon_scale(placement, v);
            let letters = if placement.is_reference() { reader.read_at(&view, &t, k) } else { reader.read_elsewhere(&view, &t, k) }.len();
            extra = format!(" obj={letters} arrow={arrow}");
        } else {
            let found = mtc_vision::map::markers::MarkerReader::with_icon_scale(k).read(&view, &t);
            let whole = found.iter().filter(|m| m.label.as_deref().is_some_and(|s| !s.starts_with('?'))).count();
            extra = format!(" marks={}/{whole} arrow={arrow}", found.len());
        }
    }
    let cards = loading.menu_cards(t_ms).map(|(_, _, cards)| {
        let shown: Vec<_> = cards.iter().filter(|c| c.rows_shown).collect();
        format!(" cards={}/{}", shown.len(), shown.iter().filter(|c| !c.families.is_empty()).count())
    });
    println!(
        "COV {}% {}x{} t={t_ms} view={view} readout={readout} gunner_bar={} loader={} weapon={} seat_gunner={} map={}{extra}{}",
        l.dpi * 100 / 96,
        l.width,
        l.height,
        u8::from(loading.gunner_seen(t_ms)),
        u8::from(loading.loader_layout(t_ms).is_some()),
        u8::from(loading.weapon().is_some()),
        u8::from(seats.gunner_now()),
        map.unwrap_or("-"),
        cards.unwrap_or_default()
    );
}

/// The seat menu read this recently counts for where the player sits.
const SEAT_MENU_RECENT_MS: u64 = 2500;

/// No map or sight over the screen: the minimap's view, as at the gunner seat (the full map folds
/// the ammo bar and moves the weapon box down).
fn plain_view(cues: &mtc_vision::map::cues::ViewCues) -> bool {
    !matches!(cues.primary(), Some(mtc_vision::map::MapView::Full | mtc_vision::map::MapView::Scope)) && !cues.scoped()
}

/// A key for the player's seat and weapon: fruitless readout searches start over when it changes.
fn seat_weapon_key(seat_changes: u32, weapon: Option<&str>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (seat_changes, weapon).hash(&mut h);
    h.finish()
}

fn frame_seat(aim: &AimResult, loading: &loading::LoadingPipeline, now_ms: u64) -> Option<PanelSeat> {
    match aim {
        AimResult::Read(_) => Some(PanelSeat::Gunner),
        _ => loading.loader_layout(now_ms).map(|_| PanelSeat::Loader),
    }
}

fn region_view(r: &Region) -> FrameView<'_> {
    FrameView {
        data: &r.data,
        format: PixelFormat::Bgra,
        origin: (r.x, r.y),
        width: r.width,
        height: r.height,
        stride: r.width as usize * 4,
    }
}

/// At exit: what the map data downloads did, in the log; the last statistics sent, when the
/// player agreed.
impl Drop for Hud {
    fn drop(&mut self) {
        if let Some(line) = download_summary_line(&mtc_maps::download_summary()) {
            log::info!("{line}");
        }
        let settings = self.prefs.diag_settings();
        self.diag.maybe_send(|| settings, true);
    }
}

/// What should show at the gunner seat (`gunner`: the seat menu just read says so, off the full
/// map) and is not found, told by `MissingWatch`: the bottom group while the loading UI's region is
/// looked at; the readout (`readout`: whether it should show, whether it was there when last
/// searched for) of an artillery weapon while the weapon box shows.
fn watch_missing(missing: &mut missing::MissingWatch, bottom: &bottom::BottomLocator, readout_rows: i32, gunner: bool, readout: (bool, bool), readout_scale: f32, now_ms: u64) {
    let (looked, box_found) = bottom.box_watch(now_ms, 1000);
    let shift = bottom.shift().1;
    let measured = if bottom.settled() { "measured" } else { "not measured yet" };
    missing.check(missing::Element::BottomGroup, gunner && looked, box_found || readout.1, now_ms, || {
        format!("neither the weapon box (looked for {shift:+} rows from its rule, {measured}) nor the angle readout ({readout_rows:+} rows) found")
    });
    missing.check(missing::Element::Readout, gunner && readout.0 && box_found, readout.1, now_ms, || {
        format!("the weapon box is in place, the readout's label not found along its strip {readout_rows:+} rows from its rule at {readout_scale:.3} times the rule's text size")
    });
}

/// The map data downloads of this run in a line; `None` when nothing was missing or tried.
fn download_summary_line(s: &mtc_maps::DownloadSummary) -> Option<String> {
    let tried = s.arrived.iter().chain(&s.failed).sum::<u32>() + s.not_connected + s.stalled + s.other;
    if s.missing.iter().sum::<u32>() == 0 && tried == 0 {
        return None;
    }
    let speed = if s.seconds > 0.0 { format!(" ({:.0} KB/s)", s.bytes as f64 / 1024.0 / s.seconds) } else { String::new() };
    Some(format!(
        "Map data downloads (pictures/heightmaps/terrain layers/profile layers/ground and obstacles): missing {:?}, arrived {:?}, failed {:?}; blocks {} arrived, {} asked for again, {} from an earlier run; connections not made {}, stalled {}, other failures {}; {} stalls of 5 s or more; {:.1} MB whole in {:.0} s{speed}; {} through the Windows proxy, {} direct after it failed",
        s.missing,
        s.arrived,
        s.failed,
        s.blocks,
        s.blocks_again,
        s.blocks_kept,
        s.not_connected,
        s.stalled,
        s.other,
        s.stalls,
        s.bytes as f64 / 1e6,
        s.seconds,
        s.via_proxy,
        s.proxy_failed
    ))
}

/// A path as shown to the player: the user's folders written as their variables.
fn short_path(path: &std::path::Path) -> String {
    scrub_paths(&path.display().to_string())
}

/// Text with the user's own folders replaced by their variables (`%LOCALAPPDATA%` and the like)
/// and the user's name by `%USERNAME%` (`scrub`), as every log line already is when written.
fn scrub_paths(text: &str) -> String {
    scrub::scrub(text)
}

impl Hud {
    /// A problem report: a folder with this run's records, the last minutes of the log (folders as
    /// their variables), the settings and the places found on screen; with "Screenshots" ticked,
    /// what the HUD reads on this frame: the readout box, the loading area, the map view and the
    /// seat menu with the names blacked out. The same files go into a zip beside the folder, whose
    /// path is returned.
    fn problem_report(&mut self, frame: &mut Frame, placement: &Placement, frame_size: (u32, u32), screenshots: bool) -> Result<std::path::PathBuf, String> {
        let dir = report_dir(&diag::dir().ok_or("no folder")?)?;
        let l = placement.layout;
        let summary = format!(
            "MTC Calculator {} problem report, {}\nWindow client {}x{}, display scaling {}%, gun {}\n{}Settings: {:?}\n\nDescribe what went wrong and when (the log below has the seconds since start).\n",
            env!("CARGO_PKG_VERSION"),
            self.diag.day(),
            l.width,
            l.height,
            l.dpi * 100 / 96,
            self.loading.weapon().unwrap_or("none recognised"),
            self.status.active().iter().map(|p| format!("Detected: {}\n", p.report_line())).collect::<String>(),
            self.prefs.diag_settings()
        );
        std::fs::write(dir.join("report.txt"), summary).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("records.jsonl"), self.diag.run_lines(self.prefs.diag_settings()).join("\n") + "\n").map_err(|e| e.to_string())?;
        let mut taken: Vec<(&str, [i32; 4])> = Vec::new();
        let mut failed = serde_json::Map::new();
        if screenshots {
            // The readout and the loading UI each where its part is placed, taller by the rows
            // either is looked for around its rule.
            let rp = placement.bottom_moved(self.readout_rows.shift());
            let bp = self.bottom.place(placement);
            let (lx, ly, lw, lh) = mtc_vision::loading::LOADING_REGION;
            let lw = self.loading.reads_to().map_or(lw, |right| lw.max(right - lx));
            let (reach, b) = (mtc_vision::loading::WEAPON_BOX_FIND_REACH, bp.bottom_origin());
            let mut shots = vec![
                ("readout", rp.bottom_source(AimReader::rows_region(rp.bottom_origin()), frame_size), None),
                ("loading", bp.bottom_source((lx + b.0, ly + b.1 - reach, lw, lh + 2 * reach), frame_size), None),
            ];
            if let Some(view) = self.maps.shown_transform(placement.bottom_origin()).map(|t| t.view) {
                let rect = view.frame_rect(placement.bottom_origin());
                shots.push(("map", placement.map_source(view, rect, frame_size), None));
            }
            // Without the names: the picture ends where the leftmost column's start.
            let (x, y, w, h) = mtc_vision::seats::SeatReader::region(placement, &mtc_vision::game_ui::SeatColumn::ALL, frame_size);
            let names_from = mtc_vision::seats::SeatReader::names_from(placement) as i32 + placement.origin.0 - x;
            shots.push(("seats", (x, y, w, h), Some(names_from.max(0) as u32)));
            // Where the map views are told apart: the hint row under the full map (the whole band it
            // is looked for along) and the minimap's M box. Taken
            // whether or not a view is recognised, so a view the cues miss shows why.
            let [_, m_key, probe, scope_row] = self.cues.regions(placement.origin);
            shots.push(("map-hints", self.cues.ping_band(placement.origin), None));
            shots.push(("m-key", m_key, None));
            shots.push(("scope-probe", probe, None));
            shots.push(("scope-row", scope_row, None));
            for (name, (x, y, w, h), mask_from) in shots {
                // Kept inside the frame: a region read back past its edge fails the whole report.
                let (x0, y0) = (x.max(0), y.max(0));
                let (x1, y1) = ((x + w).min(frame_size.0 as i32), (y + h).min(frame_size.1 as i32));
                let (x, y, w, h) = (x0, y0, x1 - x0, y1 - y0);
                if w <= 0 || h <= 0 {
                    continue;
                }
                let mut region = Region::default();
                self.readback.read_region(frame, x, y, w as u32, h as u32, &mut region).map_err(|e| e.to_string())?;
                failshots::image_of(&region, mask_from).save_png(&dir.join(format!("{name}.png"))).map_err(|e| e.to_string())?;
                taken.push((name, [x, y, w, h]));
            }
            // Pictures of recent recognition failures, named by kind and the second (as the log).
            for (kind, at_s, parts) in self.fail_shots.all() {
                for (k, picture) in parts.iter().enumerate() {
                    let part = if parts.len() > 1 { format!("-{}", k + 1) } else { String::new() };
                    let name = format!("failed-{kind}-{at_s:.1}s{part}");
                    picture.image.save_png(&dir.join(format!("{name}.png"))).map_err(|e| e.to_string())?;
                    let s = picture.screen;
                    failed.insert(name, serde_json::json!({ "at": picture.place, "frame": [s.frame.0, s.frame.1], "client": s.client, "dpi": s.dpi, "readout_rows": s.readout_rows }));
                }
            }
        }
        std::fs::write(dir.join("places.json"), self.report_places(placement, frame_size, &taken, failed).to_string() + "
").map_err(|e| e.to_string())?;
        finish_report(&dir)
    }

    /// Where a report's screenshots were taken in the captured frame (x, y, width, height), the
    /// frame and the client in it, and the places and sizes the HUD had found on screen then: the
    /// report is read again from these as a recording (`report_session`). `failed`: the same for
    /// each picture of a recent failure, with the window as it was then.
    fn report_places(&self, placement: &Placement, frame_size: (u32, u32), shots: &[(&str, [i32; 4])], failed: serde_json::Map<String, serde_json::Value>) -> serde_json::Value {
        let l = placement.layout;
        let view = self.last_view.map(|(primary, scoped)| {
            let name = match primary {
                Some(mtc_vision::map::MapView::Full) => "V1",
                Some(mtc_vision::map::MapView::Scope) => "V2",
                Some(mtc_vision::map::MapView::Mini) => "V3",
                None => "none",
            };
            serde_json::json!({ "view": name, "scoped": scoped })
        });
        let text = self.aim.scale().label.0 / l.readout_text().label.0;
        serde_json::json!({
            "version": 1,
            "frame": [frame_size.0, frame_size.1],
            "client": [placement.origin.0, placement.origin.1, l.width, l.height],
            "dpi": l.dpi,
            "picture_offset": [self.picture_offset.0, self.picture_offset.1],
            "box_rows": self.bottom.shift().1,
            "box_settled": self.bottom.settled(),
            "readout_rows": self.readout_rows.shift().1,
            "readout_settled": self.readout_rows.settled(),
            "readout_text": [(text * 1000.0).round() / 1000.0, self.aim.line_offset()],
            "hint_shift": [self.hint_row.shift().0, self.hint_row.shift().1],
            "action_color": self.loading.action_color(),
            "weapon_column": self.loading.reads_to().is_some(),
            "view": view,
            "shots": shots.iter().map(|(name, r)| (name.to_string(), serde_json::json!(r))).collect::<serde_json::Map<_, _>>(),
            "failed": failed,
        })
    }

    /// Input since the last frame, while Roblox has focus: a left click on a marker or a selected
    /// objective in V1 selects it (a press and release less than `CLICK_MAX_MOVE` px apart within
    /// `CLICK_MAX_TIME`); drags (moving a marker, panning) are the game's.
    /// `hovering_marker`: the game shows "Remove marker" (the cursor is in a marker's hit area,
    /// larger than the diamond: its label too), so a press drags that marker, not the map.
    fn handle_input(&mut self, placement: &Placement, hovering_marker: bool, v1: bool) {
        if self.input.is_none() {
            return;
        }
        let events = std::mem::take(&mut self.pending_input);
        if !is_foreground(&self.flags.window) {
            self.press = None;
            self.maps.end_pan();
            self.maps.end_marker_drag();
            return;
        }
        // Screen points where V1's recognizers see them (on the view mapped to the reference
        // container off the reference).
        let to_frame = |(x, y): (i32, i32)| {
            let (fx, fy) = (x - self.screen_offset.0, y - self.screen_offset.1);
            placement.frame_to_map(mtc_vision::map::MapView::Full, (f64::from(fx) + 0.5, f64::from(fy) + 0.5))
        };
        if self.press.is_some()
            && let Some(cursor) = cursor_position()
        {
            self.maps.pan_to(to_frame(cursor));
        }
        for event in events {
            if let Some(log) = self.v1_log.as_mut() {
                let ms = |at: Instant| at.saturating_duration_since(self.started).as_secs_f64() * 1000.0;
                match event {
                    mtc_input::InputEvent::Wheel { notches, pos, at } => {
                        let (x, y) = to_frame(pos);
                        log.line(format_args!("wheel,{:.1},{x:.1},{y:.1},,{notches},,,,,,,,,,,,,", ms(at)));
                    }
                    mtc_input::InputEvent::Button { button, down, pos, at } => {
                        let (x, y) = to_frame(pos);
                        let kind = v1_log_button(button, down);
                        log.line(format_args!("{kind},{:.1},{x:.1},{y:.1},,,,,,,,,,,,,,,", ms(at)));
                    }
                    _ => {}
                }
            }
            if v1 && matches!(event, mtc_input::InputEvent::Button { .. } | mtc_input::InputEvent::Wheel { .. }) {
                self.maps.note_input(self.started.elapsed().as_millis() as u64);
            }
            if let mtc_input::InputEvent::Button { button: mtc_input::MouseButton::Right, down: true, at, pos } = event {
                self.last_right_click = Some(at);
                // The game decides at the press what it does (deletes the player's marker under
                // the cursor, places one): the target book applies it.
                if v1 {
                    let frame_pos = to_frame(pos);
                    self.last_right_v1 = Some((at, frame_pos));
                    if self.press.is_none() {
                        let at_ms = at.saturating_duration_since(self.started).as_millis() as u64;
                        self.maps.note_v1_right_click(frame_pos, at_ms);
                    }
                }
                // Away from any marker the game adds one there ("Add marker"): it tells the
                // player's letter.
                if v1 && !hovering_marker {
                    self.last_place = Some((at, to_frame(pos)));
                }
            }
            // The cursor as it was at the notch (the game zooms about it), not at processing. With
            // the left button held (dragging the map) the game does not zoom.
            if let mtc_input::InputEvent::Wheel { notches, pos, at } = event
                && self.press.is_none()
            {
                self.maps.wheel(notches, to_frame(pos), at);
            }
            let mtc_input::InputEvent::Button { button: mtc_input::MouseButton::Left, down, pos, at } = event else { continue };
            if down {
                self.press = Some((pos, at));
                // Pressed on a marker: the game drags the marker; elsewhere on V1 it pans the map.
                let (x, y) = (pos.0 as f32, pos.1 as f32);
                // The game's hover hint decides whether the press is on a marker; which marker is
                // the nearest one (its hit area reaches over the label, up and to the right).
                let marks = marks::map_marks(&self.maps, &self.fire, placement, self.screen_offset, None);
                // The hit areas at the marks' size (the game's markers follow its HUD scale).
                let k = placement.map_marks_scale(mtc_vision::map::MapView::Full);
                let reach = k * if hovering_marker { CLICK_MARKER_HINTED_PX } else { CLICK_MARKER_PX };
                let on_marker = marks.and_then(|m| {
                    m.marks
                        .into_iter()
                        .filter(|k| !k.objective && (k.x - x).hypot(k.y - y) <= reach)
                        .min_by(|a, b| (a.x - x).hypot(a.y - y).total_cmp(&(b.x - x).hypot(b.y - y)))
                        .map(|k| k.label)
                });
                if hovering_marker && on_marker.is_none() {
                    // A marker the HUD does not know: the map does not move either.
                    continue;
                }
                match on_marker {
                    Some(label) => self.maps.begin_marker_drag(&label, to_frame(pos), at),
                    None => self.maps.begin_pan(to_frame(pos), at),
                }
                continue;
            }
            // The last stretch of a pan, up to where the button came up.
            self.maps.pan_to(to_frame(pos));
            self.maps.end_pan();
            let Some((start, pressed)) = self.press.take() else {
                self.maps.release_marker_drag(pos);
                continue;
            };
            let still = (pos.0 - start.0).abs() <= CLICK_MAX_MOVE && (pos.1 - start.1).abs() <= CLICK_MAX_MOVE;
            // A drag that did not move is dropped at once; one that did (its marker read off its
            // place meanwhile) settles as any released drag does.
            if still {
                self.maps.end_still_marker_drag();
            }
            self.maps.release_marker_drag(pos);
            // Pressed and released on "Clear all" empties the map (the target book checks where).
            if v1 {
                let (down_f, up_f) = (to_frame(start), to_frame(pos));
                let at_ms = at.saturating_duration_since(self.started).as_millis() as u64;
                self.last_left_v1 = Some((at, down_f, up_f));
                self.maps.note_v1_left_click(down_f, up_f, placement.bottom_origin(), at_ms);
            }
            if !still || at.duration_since(pressed) > CLICK_MAX_TIME {
                continue;
            }
            let Some(marks) = marks::map_marks(&self.maps, &self.fire, placement, self.screen_offset, None).filter(|m| m.planning.is_some()) else { continue };
            let k = marks.scale;
            let (x, y) = (pos.0 as f32, pos.1 as f32);
            // Markers first: an objective counts here only when selected, else after them below.
            let hit = |m: &&mtc_overlay::MapMark| (!m.objective || m.selected) && (m.x - x).hypot(m.y - y) <= k * if m.objective { CLICK_OBJECTIVE_PX } else { CLICK_MARKER_PX };
            let label = marks.marks.iter().filter(hit).min_by(|a, b| (a.x - x).hypot(a.y - y).total_cmp(&(b.x - x).hypot(b.y - y))).map(|m| m.label.clone());
            // Another member's marker: their markers become the targets, this one selected.
            if label.is_none()
                && let Some(other) = self.squad_marker_at(placement, self.screen_offset, (x, y))
                && let Some(letter) = other.chars().next()
            {
                log::info!("Selected {other} (V1 click): following {letter}'s markers");
                self.maps.follow(letter);
                self.pending_select = Some((other, Instant::now()));
                continue;
            }
            let label = label.or_else(|| self.objective_at(placement, self.screen_offset, (x, y)));
            if let Some(label) = label {
                log::info!("Selected target {label} (V1 click)");
                self.fire.select(&label);
            }
        }
    }

    /// The hovered target: on the plan panel's list, else on the map.
    fn hovered(&self) -> Option<&str> {
        self.panel_hover.as_deref().or(self.map_hover.as_deref())
    }

    /// The target under the pointer on V1's map, as a click would pick it (markers before
    /// objectives); none while the button is held (a drag or a pan).
    fn target_under_pointer(&self, placement: &Placement) -> Option<String> {
        if self.press.is_some() || !is_foreground(&self.flags.window) {
            return None;
        }
        let (x, y) = cursor_position()?;
        let (x, y) = (x as f32, y as f32);
        let marks = marks::map_marks(&self.maps, &self.fire, placement, self.screen_offset, None).filter(|m| m.planning.is_some())?;
        let k = marks.scale;
        let (x0, y0) = (marks.left as f32, marks.top as f32);
        if x < x0 || y < y0 || x >= x0 + marks.size as f32 || y >= y0 + marks.size as f32 {
            return None;
        }
        let near = |objective: bool| {
            marks
                .marks
                .iter()
                .filter(|m| m.objective == objective && (m.x - x).hypot(m.y - y) <= k * if objective { CLICK_OBJECTIVE_PX } else { CLICK_MARKER_PX })
                .min_by(|a, b| (a.x - x).hypot(a.y - y).total_cmp(&(b.x - x).hypot(b.y - y)))
                .map(|m| m.label.clone())
        };
        near(false).or_else(|| near(true))
    }

    /// Whether the planning layer (plan panel, map marks) may show: not while the weapon on screen
    /// is a known non-artillery one (a tank or helicopter seat; the HUD is for artillery, as for
    /// the loader's panel). On foot, before any weapon was read, it shows.
    fn planning_allowed(&self) -> bool {
        self.loading.weapon().is_none_or(mtc_ammo::is_artillery_weapon)
    }

    /// The map marks and a dragged marker's window, for the view on screen.
    fn show_marks(&self, placement: &Placement) {
        let mut marks = (is_foreground(&self.flags.window) && self.planning_allowed()).then(|| marks::map_marks(&self.maps, &self.fire, placement, self.screen_offset, self.hovered())).flatten();
        // The pipeline's V1 points and lengths (on the view mapped to the reference container off
        // the reference) on screen.
        let full = mtc_vision::map::MapView::Full;
        let frame = (f64::from(self.screen_offset.0), f64::from(self.screen_offset.1));
        let to_screen = |p: (f64, f64)| {
            let (x, y) = placement.map_to_frame(full, p);
            (x + frame.0, y + frame.1)
        };
        let length = |px: f64| placement.map_length_to_frame(full, px);
        // Dragging V1: the overlay moves the marks with the cursor between these drawings.
        if let Some(m) = marks.as_mut().filter(|m| m.planning.is_some() && self.press.is_some()) {
            m.follow = self.maps.pan_follow().map(|(at, limits, (press, pressed_at))| {
                let l = |v: f32| length(f64::from(v)) as f32;
                let ui_px = f64::from(placement.layout.dpi) / 96.0;
                let (start_px, lost_px) = (DRAG_START_UI_PX * ui_px, DRAG_LOST_UI_PX * ui_px);
                mtc_overlay::PanFollow { at, limits: (l(limits.0), l(limits.1), l(limits.2), l(limits.3)), press: to_screen(press), pressed_at, start_px, lost_px }
            });
        }
        // A dragged marker leaves the map drawing for the overlay's drag window, which keeps it at
        // the cursor (its blast waits for the drop).
        let drag = self.maps.drag().and_then(|(label, grab, released_at, (pressed, pressed_at))| {
            let marks = marks.as_mut()?;
            let i = marks.marks.iter().position(|m| !m.objective && m.label == label)?;
            let mark = marks.marks.remove(i);
            if mark.selected {
                marks.blast = None;
                marks.zone = None;
            }
            // `grab` is from the cursor's pixel centre; the drag window counts from the pixel.
            let snap = self.maps.drag_snap().map(|(a, step)| (to_screen(a), length(step)));
            let grab = (length(grab.0), length(grab.1));
            Some(DragMark { mark, coarse_m: marks.coarse_m, grab: ((grab.0 + 0.5).round() as i32, (grab.1 + 0.5).round() as i32), released_at, snap, press: to_screen(pressed), pressed_at, scale: marks.scale })
        });
        // The drag probe (`--latency`): the selected marker while the map is dragged on V1.
        if let Some(l) = &self.flags.latency {
            let probe = marks.as_ref().filter(|m| m.planning.is_some() && self.press.is_some() && self.maps.v1_moving()).and_then(|m| m.marks.iter().find(|k| k.selected && !k.objective)).map(|k| (k.x.round() as i32, k.y.round() as i32));
            let mut shared = l.lock().expect("latency lock");
            if probe.is_some() {
                shared.arrivals.push((self.last_processed, Instant::now()));
            }
            shared.drag = probe;
        }
        if let Some(m) = marks.as_mut() {
            if !self.prefs.show_pred {
                m.pred = None;
            }
            if let Some(p) = m.planning.as_mut() {
                p.fields = self.prefs.map_labels;
            }
        }
        self.flags.overlay.show_map(marks);
        self.flags.overlay.show_drag(drag);
    }

    /// A new arrow sighting for the arrow log.
    fn log_arrow(&mut self) {
        use std::io::Write;
        let (Some((file, logged)), Some((arrow, view, zoom, at))) = (self.arrow_log.as_mut(), self.maps.last_arrow()) else { return };
        if logged.is_some_and(|l| *at <= l) {
            return;
        }
        *logged = Some(*at);
        let view = match view {
            mtc_vision::map::MapView::Full => "V1",
            mtc_vision::map::MapView::Scope => "V2",
            mtc_vision::map::MapView::Mini => "V3",
        };
        let t = at.saturating_duration_since(self.started).as_secs_f64() * 1000.0;
        let _ = writeln!(file, "{t:.1},{view},{zoom:.2},{:.6},{:.6},{:.1},{},{:.3}", arrow.map.0, arrow.map.1, arrow.heading_deg, u8::from(arrow.mounted), arrow.shape);
    }

    /// One processed V1 frame for the model log: the cursor, the button, the measurement made in
    /// this frame (if any) and the input prediction.
    fn log_v1_frame(&mut self, cursor: Option<(f64, f64)>) {
        let Some(log) = self.v1_log.as_mut() else { return };
        let t = self.started.elapsed().as_secs_f64() * 1000.0;
        let (x, y) = cursor.unwrap_or((f64::NAN, f64::NAN));
        let fresh = self.maps.last_measure().filter(|m| log.logged.is_none_or(|at| m.at > at));
        let measured = fresh.map_or(",,,,".to_owned(), |m| {
            format!("{},{},{:.5},{:.6},{:.6}", m.source, m.pairs, m.transform.zoom, m.transform.origin.0, m.transform.origin.1)
        });
        let container = self.maps.last_measure().map_or(",".to_owned(), |m| format!("{:.1},{:.1}", m.transform.left, m.transform.top));
        if let Some(m) = fresh {
            log.logged = Some(m.at);
        }
        let predicted = self.maps.drawn().map_or(",,".to_owned(), |p| format!("{:.5},{:.6},{:.6}", p.zoom, p.origin.0, p.origin.1));
        let canvas = self.maps.canvas().map_or(",,".to_owned(), |c| format!("{:.5},{:.6},{:.6}", c.zoom, c.origin.0, c.origin.1));
        log.line(format_args!("frame,{t:.1},{x:.1},{y:.1},{},,{measured},{predicted},{canvas},{container}", u8::from(self.press.is_some())));
        // A dragged marker: cursor in x, y; the game's diamond in source, pairs; the transform it
        // was read with in zoom, u0, v0 (columns reused).
        if let Some((c, s, tr)) = self.maps.take_marker_sample() {
            log.line(format_args!("marker,{t:.1},{:.1},{:.1},,,{:.2},{:.2},{:.5},{:.6},{:.6},,,,,,,{:.1},{:.1}", c.0, c.1, s.0, s.1, tr.zoom, tr.origin.0, tr.origin.1, tr.left, tr.top));
        }
    }

    /// The objective whose icon is under a screen point on the map on screen.
    /// The label of a marker of a letter not followed under (`x`, `y`) (screen px) on the map shown,
    /// as the latest V1/V2 frame read it.
    fn squad_marker_at(&self, placement: &Placement, offset: (i32, i32), (x, y): (f32, f32)) -> Option<String> {
        let t = placement.map_transform_to_frame(self.maps.shown_transform(placement.bottom_origin())?);
        let reach = CLICK_MARKER_PX * placement.map_marks_scale(t.view);
        let following = self.maps.following();
        self.maps
            .labelled()
            .iter()
            .filter(|(label, _)| !label.starts_with(following))
            .map(|(label, m)| {
                let (fx, fy) = t.to_frame(m.0, m.1);
                (label, (fx as f32 + offset.0 as f32 - x).hypot(fy as f32 + offset.1 as f32 - y))
            })
            .filter(|&(_, d)| d <= reach)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(label, _)| label.clone())
    }

    fn objective_at(&self, placement: &Placement, offset: (i32, i32), (x, y): (f32, f32)) -> Option<String> {
        let t = placement.map_transform_to_frame(self.maps.shown_transform(placement.bottom_origin())?);
        let map = self.maps.map()?;
        let reach = CLICK_OBJECTIVE_PX * placement.map_marks_scale(t.view);
        mtc_maps::objectives(&map.id).iter().find_map(|o| {
            let (ox, oy) = t.to_frame(o.u, o.v);
            let d = (ox as f32 + offset.0 as f32 - x).hypot(oy as f32 + offset.1 as f32 - y);
            (d <= reach).then(|| o.letter.clone())
        })
    }

    /// While the game has focus: the aim strip and the panel beside the angle readout (gunner
    /// seat; an unreadable readout keeps what is shown), or the panel beside the loader's menu.
    fn update_overlay(&self, geometry: &WindowGeometry, placement: &Placement, result: &AimResult, now_ms: u64, scoped: bool, v1: bool) {
        let overlay = &self.flags.overlay;
        let foreground = is_foreground(&self.flags.window);
        // V1 is for planning: the plan panel docks beside the big map instead of the gunner's
        // panel; the strip stays by the readout below it. Not in a tank or helicopter.
        if v1 && self.planning_allowed() {
            // V1 plans: no status card over the big map either.
            self.panel_shown.set(true);
            overlay.show_panel(None);
            overlay.show_plan(Some(self.plan_state(placement)));
            match result {
                AimResult::Read(r) if foreground => overlay.show_aim(self.aim_strip(geometry, placement, r)),
                AimResult::Unreadable { .. } if foreground => {}
                _ => overlay.show_aim(None),
            }
            return;
        }
        overlay.show_plan(None);
        let (fx, fy) = self.screen_offset;
        let held: AimReading;
        let (r, lost) = match result {
            AimResult::Read(r) if foreground => {
                *self.gunner_hold.borrow_mut() = self.loading.weapon().filter(|_| self.loading.is_artillery()).map(|w| GunnerHold { weapon: w.to_owned(), reading: r.clone() });
                if let Some(t) = self.hold_lost_ms.take() {
                    log::info!("Angle readout back after {:.1} s", now_ms.saturating_sub(t) as f64 / 1000.0);
                }
                (r, false)
            }
            AimResult::Unreadable { .. } if foreground => return,
            // Missed for a frame or two (the camera swinging past a bright background): what is
            // shown stays rather than blinking off.
            AimResult::Absent if foreground && self.readout_seen_ms.is_some_and(|t| now_ms.saturating_sub(t) < READOUT_HOLD_MS) => return,
            // Gone longer at an artillery weapon's gunner seat the player has not left (sand
            // behind the readout): the panel stays where it was, the strip says it does not read.
            _ if foreground && self.loading.loader_layout(now_ms).is_none() && let Some(reading) = self.held_reading(now_ms) => {
                if self.hold_lost_ms.get().is_none() {
                    self.hold_lost_ms.set(Some(now_ms));
                    let weapon = self.gunner_hold.borrow().as_ref().map(|h| h.weapon.clone()).unwrap_or_default();
                    log::info!("Angle readout not read at the gunner seat ({weapon}): the panel stays, the strip shows no readout");
                }
                held = reading;
                (&held, true)
            }
            _ => {
                if self.gunner_hold.borrow_mut().take().is_some()
                    && let Some(t) = self.hold_lost_ms.take()
                {
                    log::info!("Gunner seat left or weapon changed {:.1} s after the readout went: panel hidden", now_ms.saturating_sub(t) as f64 / 1000.0);
                }
                overlay.show_aim(None);
                match self.loading.loader_layout(now_ms).filter(|_| foreground) {
                    Some(n) => {
                        let bp = self.bottom.place(placement);
                        let b = bp.bottom_origin();
                        let (left, bottom) = bp.bottom_to_frame((f64::from(b.0) + mtc_vision::loading::menu_left(n), f64::from(b.1 + mtc_vision::loading::LOADER_STRIP_BOTTOM)));
                        let beside_cards = loader_panel_anchor(fx + left as i32, fy + bottom as i32);
                        let anchor = self.panel_anchor(geometry, placement, PanelSeat::Loader, beside_cards, placement.layout.overlay_scales().1);
                        self.panel_seat.set(Some(PanelSeat::Loader));
                        self.panel_shown.set(true);
                        overlay.show_panel(Some(self.panel_state(anchor, false)));
                    }
                    None => {
                        self.panel_shown.set(false);
                        overlay.show_panel(None);
                    }
                }
                return;
            }
        };
        let (x, [(el, _), _]) = placement.bottom_moved(self.readout_rows.shift()).readout_rows(r.anchor_x);
        let (sx, sy) = screen_point(geometry, placement, (x, el));
        let (strip, hud) = placement.layout.overlay_scales();
        let right = hud_right(sx, geometry.client.x + geometry.client.width / 2, strip, hud);
        // Third person and scoped share the gunner's position (the scoped line follows it).
        let anchor = self.panel_anchor(geometry, placement, PanelSeat::Gunner, panel_anchor(right, sy, hud), hud);
        self.panel_seat.set(Some(PanelSeat::Gunner));
        self.panel_shown.set(true);
        self.readout_anchor_x.set(Some(r.anchor_x));
        overlay.show_panel(Some(self.panel_state(anchor, scoped)));
        let grey = lost && self.readout_seen_ms.is_some_and(|t| now_ms.saturating_sub(t) < READOUT_GREY_MS);
        overlay.show_aim(self.aim_strip(geometry, placement, r).map(|s| AimStrip { lost: lost && !grey, stale: grey, ..s }));
    }

    /// The readout fit remembered for this configuration put in use (the reader's scale and line
    /// offset, the loading UI's and the cues' text size), when there is one.
    fn start_from_remembered_fit(&mut self) {
        let Some(fit) = self.prefs.readout_fit(&self.aim_layout) else { return };
        self.aim.set_scale(self.readout_fit.scale_for(fit));
        self.aim.set_line_offset(fit.dy);
        self.readout_fit.start_from(fit);
        self.text_factor = if fit.factor >= readout_fit::TEXT_SIZE_RAISED { fit.factor } else { 1.0 };
        self.ui_text.set_factor(self.text_factor);
        log::info!("Angle readout started from the fit made before at this configuration: text {:.3} times the rule's, value lines {:+} px", fit.factor, fit.dy);
    }

    /// Where the status card stands: the gunner's panel's place by the readout where it was last
    /// read (by its rule's place before that), moved as the player moved the panel.
    fn status_anchor(&self, geometry: &WindowGeometry, placement: &Placement) -> (i32, i32) {
        let rp = placement.bottom_moved(self.readout_rows.shift());
        let anchor_x = self.readout_anchor_x.get().unwrap_or(rp.bottom_origin().0 + DEFAULT_READOUT_ANCHOR_X);
        let (x, [(el, _), _]) = rp.readout_rows(anchor_x);
        let (sx, sy) = screen_point(geometry, placement, (x, el));
        let (strip, hud) = placement.layout.overlay_scales();
        let right = hud_right(sx, geometry.client.x + geometry.client.width / 2, strip, hud);
        self.panel_anchor(geometry, placement, PanelSeat::Gunner, panel_anchor(right, sy, hud), hud)
    }

    /// The checklist: each stage the calculator goes through and where it is.
    fn checklist_state(&self, centre: (i32, i32), scale: f32, now_ms: u64) -> mtc_overlay::ChecklistState {
        use mtc_overlay::{CheckStatus, ChecklistItem, ChecklistSection};
        use mtc_overlay::lang::{t, tf};
        let item = |name: &str, value: String, status: CheckStatus, fix: Option<&str>| ChecklistItem { name: name.to_owned(), value, status, fix: fix.map(str::to_owned) };
        let read_lately = self.readout_seen_ms.is_some_and(|t| now_ms.saturating_sub(t) <= 10_000) && !self.status.not_english();
        let language = if self.status.not_english() {
            item(t("checklist.language"), t("check.not_english").to_owned(), CheckStatus::Problem, Some(t("fix.language")))
        } else if self.status.english_lately(now_ms, 10_000) || self.status.english_confirmed() {
            item(t("checklist.language"), t("check.english").to_owned(), CheckStatus::Ok, None)
        } else {
            item(t("checklist.language"), t("check.unknown").to_owned(), CheckStatus::Waiting, None)
        };
        let permissions = if self.input_blocked() {
            item(t("checklist.permissions"), t("check.admin").to_owned(), CheckStatus::Problem, Some(t("fix.permissions")))
        } else {
            item(t("checklist.permissions"), t("check.same").to_owned(), CheckStatus::Ok, None)
        };
        let seat = match self.seats.own_seat() {
            Some(mtc_vision::seats::SeatKind::Gunner) => item(t("checklist.seat"), t("check.gunner").to_owned(), CheckStatus::Ok, None),
            Some(mtc_vision::seats::SeatKind::Loader) => item(t("checklist.seat"), t("check.loader").to_owned(), CheckStatus::Ok, None),
            Some(_) => item(t("checklist.seat"), t("check.other_seat").to_owned(), CheckStatus::Waiting, None),
            None => item(t("checklist.seat"), t("check.unknown").to_owned(), CheckStatus::Waiting, None),
        };
        let readout = if read_lately {
            item(t("checklist.readout"), t("check.read").to_owned(), CheckStatus::Ok, None)
        } else if let Some(ms) = self.missing.missing_for(now_ms) {
            item(t("checklist.readout"), tf("check.not_found", &[&(ms / 1000)]), CheckStatus::Problem, Some(t("fix.readout")))
        } else {
            item(t("checklist.readout"), t("check.unknown").to_owned(), CheckStatus::Waiting, None)
        };
        let gun = match self.loading.weapon() {
            Some(w) => item(t("checklist.gun"), w.to_owned(), CheckStatus::Ok, None),
            None => item(t("checklist.gun"), t("check.not_recognised").to_owned(), CheckStatus::Waiting, None),
        };
        let map = match self.fire.map() {
            Some(m) => item(t("checklist.map"), m.name.clone(), CheckStatus::Ok, None),
            None if self.maps.unrecognised() => item(t("checklist.map"), t("check.not_recognised").to_owned(), CheckStatus::Problem, Some(t("fix.map_unknown"))),
            None => item(t("checklist.map"), t("check.identifying").to_owned(), CheckStatus::Waiting, Some(t("fix.open_map"))),
        };
        let data = if self.fire.heights_failed() {
            item(t("checklist.map_data"), t("check.download_failed").to_owned(), CheckStatus::Problem, Some(t("fix.map_data")))
        } else if self.fire.map().is_none() {
            item(t("checklist.map_data"), t("check.unknown").to_owned(), CheckStatus::Waiting, None)
        } else if self.fire.heights_settled() {
            item(t("checklist.map_data"), t("check.downloaded").to_owned(), CheckStatus::Ok, None)
        } else {
            item(t("checklist.map_data"), t("check.downloading").to_owned(), CheckStatus::Waiting, None)
        };
        let gun_position = if self.fire.gun_set() {
            item(t("checklist.gun_position"), t("check.known").to_owned(), CheckStatus::Ok, None)
        } else {
            item(t("checklist.gun_position"), t("check.unknown").to_owned(), CheckStatus::Waiting, Some(t("fix.open_map")))
        };
        let shell = match self.loading.shell() {
            Some(p) => item(t("checklist.shell"), p.display_name(), CheckStatus::Ok, None),
            None => item(t("checklist.shell"), t("check.not_recognised").to_owned(), CheckStatus::Waiting, Some(t("fix.load_shell"))),
        };
        let target = match self.fire.selected_label() {
            Some(l) => item(t("checklist.target"), l.to_owned(), CheckStatus::Ok, None),
            None => item(t("checklist.target"), t("check.none").to_owned(), CheckStatus::Waiting, Some(t("fix.target"))),
        };
        let section = |title: &str, items: Vec<ChecklistItem>| ChecklistSection { title: title.to_owned(), items };
        mtc_overlay::ChecklistState {
            centre,
            scale,
            sections: vec![
                section(t("checklist.capture"), vec![item(t("checklist.screen_capture"), t("check.working").to_owned(), CheckStatus::Ok, None)]),
                section(t("checklist.game"), vec![language, permissions]),
                section(t("checklist.seat_gun"), vec![seat, readout, gun]),
                section(t("checklist.map_section"), vec![map, data, gun_position]),
                section(t("checklist.firing"), vec![shell, target]),
            ],
        }
    }

    /// The reading the gunner's panel is kept by while the readout does not read: the last one at
    /// this artillery weapon, while its gunner's bar or menu is still on screen.
    fn held_reading(&self, now_ms: u64) -> Option<AimReading> {
        let hold = self.gunner_hold.borrow();
        let h = hold.as_ref()?;
        let seat = self.loading.gunner_seen(now_ms) || self.readout_seen_ms.is_some_and(|t| now_ms.saturating_sub(t) < HOLD_WITHOUT_BAR_MS);
        (self.loading.is_artillery() && self.loading.weapon() == Some(h.weapon.as_str()) && !self.loading.label_names_other() && seat).then(|| h.reading.clone())
    }

    /// The aim strip beside the angle readout `r`: to the selected target's chosen arc.
    fn aim_strip(&self, geometry: &WindowGeometry, placement: &Placement, r: &AimReading) -> Option<AimStrip> {
        let (x, rows) = placement.bottom_moved(self.readout_rows.shift()).readout_rows(r.anchor_x);
        let screen_y = |y: i32| screen_point(geometry, placement, (x, y)).1;
        let [(el, ev), (al, av)] = rows.map(|(l, v)| (screen_y(l), screen_y(v)));
        let (scale, hud) = placement.layout.overlay_scales();
        let right = hud_right(screen_point(geometry, placement, (x, 0)).0, geometry.client.x + geometry.client.width / 2, scale, hud);
        let mirror = self.flags.mirror.then_some((r.elevation, r.azimuth));
        let (elevation, azimuth) = mirror.or(self.fire.aim()).or(self.flags.manual)?;
        let tolerance = self.aim_tolerance();
        Some(AimStrip {
            right,
            rows: [
                AimRow {
                    axis: Axis::Elevation,
                    current: r.elevation,
                    target: elevation,
                    tolerance: tolerance.0,
                    label_y: el,
                    value_y: ev,
                    beyond_reach: self.beyond_reach(elevation),
                },
                AimRow { axis: Axis::Azimuth, current: r.azimuth, target: azimuth, tolerance: tolerance.1, label_y: al, value_y: av, beyond_reach: false },
            ],
            mirror: self.flags.mirror, lost: false, stale: false,
            scale,
        })
    }

    /// The elevation and azimuth tolerance (°) by the settings: the angles set, or the miss
    /// set on the ground turned into angles on the trajectory to the selected target — along the
    /// line of fire by how far the landing moves per degree of elevation, across it by the distance.
    /// Without a selected target's trajectory, the angles.
    fn aim_tolerance(&self) -> (f64, f64) {
        let angle = self.prefs.tolerance_angle;
        if self.prefs.tolerance_mode == mtc_overlay::ToleranceMode::Angle {
            return angle;
        }
        let distance = self.fire.selected().map(|(_, s)| s.distance_m);
        prefs::tolerance_from_impact(self.prefs.tolerance_impact, self.fire.aim_slope(), distance, angle)
    }

    /// Whether `elevation` is outside what the current gun reaches (`plan::beyond_reach`).
    fn beyond_reach(&self, elevation: f64) -> bool {
        plan::beyond_reach(&self.loading, self.elevation_seen.as_ref(), elevation)
    }

    /// A dragged panel's place for a seat, kept as its offset from the default place (`Prefs`).
    fn set_panel_offset(&mut self, seat: PanelSeat, offset: (f32, f32)) {
        match seat {
            PanelSeat::Loader => (self.prefs.panel_loader_offset, self.prefs.panel_loader) = (Some(offset), None),
            PanelSeat::Gunner => (self.prefs.panel_gunner_offset, self.prefs.panel_gunner) = (Some(offset), None),
        }
        self.prefs.save();
    }

    /// The panel's anchor for a seat: where it sits by default (`default`, screen px), moved by the
    /// dragged offset at the panel's `scale`, kept on the client.
    fn panel_anchor(&self, geometry: &WindowGeometry, placement: &Placement, seat: PanelSeat, default: (i32, i32), scale: f32) -> (i32, i32) {
        self.panel_default.set(Some((default, scale)));
        let c = &geometry.client;
        let (offset, legacy) = match seat {
            PanelSeat::Gunner => (self.prefs.panel_gunner_offset, self.prefs.panel_gunner),
            PanelSeat::Loader => (self.prefs.panel_loader_offset, self.prefs.panel_loader),
        };
        let offset = offset.or_else(|| {
            let (x, y) = legacy.filter(|_| placement.is_reference())?;
            let offset = ((c.x + x - default.0) as f32 / scale, (c.y + y - default.1) as f32 / scale);
            self.panel_migrated.set(Some((seat, offset)));
            Some(offset)
        });
        let Some((ox, oy)) = offset else { return default };
        let (x, y) = (default.0 + (ox * scale).round() as i32 - c.x, default.1 + (oy * scale).round() as i32 - c.y);
        let width = (PANEL_WIDTH as f32 * self.overlay_scales.1).ceil() as i32;
        let x = x.clamp(PANEL_KEEP_IN, c.width + width - PANEL_KEEP_IN);
        let y = y.clamp(PANEL_KEEP_IN, c.height);
        (c.x + x, c.y + y)
    }

    /// When (ms after M) the loading menu's marks switch, leaving V3 or back to it: the median of
    /// the measured presses (from the key to the game's frame with the new view), a composition
    /// early.
    fn view_switch_due_ms(&self, to_v3: bool) -> f64 {
        let mut ms: Vec<f64> = self.view_switch_ms[usize::from(to_v3)].iter().copied().collect();
        ms.sort_by(f64::total_cmp);
        ms.get(ms.len() / 2).copied().unwrap_or(VIEW_SWITCH_DEFAULT_MS) - VIEW_SWITCH_LEAD_MS
    }

    /// Green and red dots beside each charge of each card of the loading menu on screen: whether
    /// that shell at that charge reaches the selected target.
    fn charge_marks(&mut self, placement: &Placement, now_ms: u64) -> Option<ChargeMarks> {
        use mtc_ammo::ChargeLevel;
        use mtc_vision::loading::{CARD_HALF, Charge, charge_row_centre};
        let (shift, weapon, cards) = self.loading.menu_cards(now_ms)?;
        self.fire.selected()?;
        let (fx, fy) = (f64::from(self.screen_offset.0), f64::from(self.screen_offset.1));
        let mut dots = Vec::new();
        for card in cards.iter().filter(|c| c.rows_shown) {
            // Each charge's mark where every kind the card can be agrees (still tracing: none yet).
            let mut by_level: Vec<(ChargeLevel, Vec<Option<bool>>)> = Vec::new();
            for family in &card.families {
                let reach = self.fire.reach(&weapon, family);
                for (shell, reaches) in family.iter().zip(reach) {
                    let Some(level) = shell.charge() else { continue };
                    match by_level.iter_mut().find(|(l, _)| *l == level) {
                        Some((_, all)) => all.push(reaches),
                        None => by_level.push((level, vec![reaches])),
                    }
                }
            }
            for (level, all) in by_level {
                let Some(reaches) = all.iter().copied().collect::<Option<Vec<bool>>>().filter(|r| r.windows(2).all(|w| w[0] == w[1])).and_then(|r| r.first().copied()) else {
                    continue;
                };
                let charge = match level {
                    ChargeLevel::Low => Charge::Low,
                    ChargeLevel::Medium => Charge::Medium,
                    ChargeLevel::High => Charge::High,
                };
                // Read at the bottom origin; on screen where the bottom group puts it.
                let bp = self.bottom.place(placement);
                let (x, y) = bp.bottom_to_frame((card.centre_x + CARD_HALF - CHARGE_DOT_INSET, f64::from(bp.bottom_origin().1) + charge_row_centre(shift, charge)));
                dots.push(ChargeDot { x: (fx + x) as f32, y: (fy + y) as f32, reaches });
            }
        }
        let fold = |f: fn(f32, f32) -> f32, start: f32, pick: fn(&ChargeDot) -> f32| dots.iter().map(pick).fold(start, f);
        let (x0, x1) = (fold(f32::min, f32::MAX, |d| d.x), fold(f32::max, f32::MIN, |d| d.x));
        let (y0, y1) = (fold(f32::min, f32::MAX, |d| d.y), fold(f32::max, f32::MIN, |d| d.y));
        let scale = placement.layout.overlay_scales().1;
        (!dots.is_empty()).then(|| {
            let (left, top) = (x0.floor() as i32 - 10, y0.floor() as i32 - 10);
            ChargeMarks { left, top, width: x1.ceil() as i32 + 10 - left, height: y1.ceil() as i32 + 10 - top, dots, scale }
        })
    }

    /// The V1 plan panel: docked right of the full map, top on its top, clear of the map marks
    /// window's text margin; a row per target with the charge to fire it with.
    fn plan_state(&self, placement: &Placement) -> PlanState {
        let (at, scale) = plan_place(placement, self.screen_offset);
        let spot = self.spot.as_ref().filter(|s| Some(&s.0) == plan::spot_key(&self.fire).as_ref()).map_or(0, |s| s.1);
        let sources = plan::PlanSources { maps: &self.maps, fire: &self.fire, loading: &self.loading, elevation_seen: self.elevation_seen.as_ref(), hover: self.hovered(), terrain_open: self.prefs.plan_terrain_open, spot, scenery: self.prefs.show_scenery };
        let state = plan::plan_state(at, &sources);
        // What is missing for solutions first (it passes); input not coming through after it.
        let notice = state.notice.clone().or_else(|| self.input_blocked().then(|| mtc_overlay::lang::t("notice.admin_line").to_owned()));
        PlanState {
            settings_open: self.settings_open,
            targets_open: self.prefs.plan_targets_open,
            scale,
            menu: self.shell_menu(),
            charge_manual: self.loading.charge_list(false).map(|m| m.manual),
            notice,
            ..state
        }
    }

    /// The shell list as the panels show it: open on its page, or closed on the first.
    fn shell_menu(&self) -> Option<mtc_overlay::PanelMenu> {
        self.loading.shell_list(self.shell_list.unwrap_or_else(|| self.loading.first_page()), self.shell_list.is_some())
    }

    /// Keys and clicks in the game do not reach the calculator: Roblox runs as administrator and
    /// none has come through in `INPUT_BLOCKED_AFTER` with it in front.
    fn input_blocked(&self) -> bool {
        self.flags.roblox_elevated && self.input.is_some() && !self.input_seen && self.foreground_since.is_some_and(|t| t.elapsed() >= INPUT_BLOCKED_AFTER)
    }

    /// What the panel shows: targets, the selected target's solution, the shell, and the first
    /// thing missing for a firing solution (only while it is missing).
    fn panel_state(&self, anchor: (i32, i32), compact: bool) -> PanelState {
        let fire = &self.fire;
        let shell = fire.shell();
        let aim = fire.aim();
        let selected = fire.selected();
        let arc = |a: Option<mtc_ballistics::Arc>, airburst_short: bool| {
            a.map(|a| PanelArc {
                elevation: a.elevation,
                time_of_flight: a.time_of_flight,
                active: aim.is_some_and(|(e, _)| e == a.elevation),
                beyond_reach: self.beyond_reach(a.elevation),
                airburst_short,
            })
        };
        let solution = selected.map(|(_, s)| PanelSolution { distance_m: s.distance_m, height_m: s.height_m, azimuth: s.azimuth, low: arc(s.low, s.low_airburst), high: arc(s.high, s.high_airburst) });
        let targets = fire
            .aimpoints()
            .iter()
            .map(|a| {
                let row = fire.rows.iter().find(|(r, _)| r.label == a.label);
                let reachable = shell.is_none() || row.is_none_or(|(_, s)| s.low.is_some() || s.high.is_some());
                PanelTarget { label: a.label.clone(), objective: a.objective, reachable }
            })
            .collect();
        let notice = if fire.map().is_none() {
            Some(mtc_overlay::lang::t("notice.open_map"))
        } else if !fire.gun_set() {
            Some(mtc_overlay::lang::t("notice.gun_show_map"))
        } else if !fire.heights_settled() {
            Some(mtc_overlay::lang::t("notice.heightmap"))
        } else if fire.selected_label().is_none() {
            None
        } else if shell.is_none() {
            Some(mtc_overlay::lang::t("notice.load_shell"))
        } else if selected.is_some_and(|(_, s)| s.low.is_none() && s.high.is_none()) {
            Some(mtc_overlay::lang::t("notice.out_of_range"))
        } else {
            None
        };
        let short = |c: mtc_ammo::ChargeLevel| (c.word().trim_end_matches(" Charge").to_owned(), marks::charge_index(c));
        PanelState {
            anchor,
            targets,
            selected: fire.selected_label().map(str::to_owned),
            solution,
            shell: shell.map(loading::ShellPick::display_name),
            load: if self.loading.is_loading() {
                PanelLoad::Loading
            } else if self.loading.is_loaded() {
                PanelLoad::Loaded
            } else if self.loading.is_fired() {
                PanelLoad::Fired
            } else {
                PanelLoad::Empty
            },
            charge: shell.and_then(|p| p.loaded_charge()).map(short),
            recommended: fire.recommendation.as_ref().map(|r| short(r.charge)),
            gun_set: fire.gun_set(),
            notice: notice.map(str::to_owned),
            alert: self.status.panel_alert(),
            precision: self.maps.map().zip(fire.selected_label()).and_then(|(map, label)| {
                let target = self.maps.targets().iter().find(|t| t.label == label)?;
                let metres = marks::precision_m(map.size_m(), target.scale);
                Some((metres as f32, metres > marks::COARSE_PRECISION_M))
            }),
            compact,
            locked: self.prefs.panel_locked,
            settings_open: self.settings_open,
            scale: self.overlay_scales.1,
            menu: self.shell_menu(),
            shell_kind: shell.and_then(|p| p.known_kind().map(str::to_owned)),
            charge_menu: self.loading.charge_list(self.charge_list_open),
            arc_auto: selected.and(fire.arc_is_auto()),
            no_disperse: fire.aim_no_disperse(),
        }
    }
}

/// A problem report asked for from the notification area (ms since the Unix epoch; 0: none). The
/// frame loop takes it on its next processed frame and makes the full report; when no frame comes
/// (no Roblox window, or a capture with no frames) the main loop makes one without the screenshots.
static REPORT_ASKED: AtomicU64 = AtomicU64::new(0);
/// The asked report is to carry screenshots (the notification area's item for it).
static REPORT_SHOTS: AtomicBool = AtomicBool::new(false);
/// How long the main loop leaves an asked report to the frame loop while a capture runs (ms).
const REPORT_FRAME_WAIT_MS: u64 = 3_000;

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Asks for a problem report (the notification area's menu).
pub fn ask_report(screenshots: bool) {
    REPORT_SHOTS.store(screenshots, Ordering::SeqCst);
    REPORT_ASKED.store(unix_ms().max(1), Ordering::SeqCst);
}

/// The asked report, taken by the main loop: at once with no capture running, else when the frame
/// loop has not taken it within `REPORT_FRAME_WAIT_MS`; made without a frame (`reason` says why)
/// and shown in Explorer.
fn report_if_asked(capturing: bool, reason: &str) {
    if !take_asked_report(capturing) {
        return;
    }
    match diag::dir().ok_or_else(|| "no folder".to_owned()).and_then(|base| report_without_frame(&base, reason)) {
        Ok(zip) => show_in_explorer(&zip),
        Err(e) => log::warn!("Could not save the problem report: {e}"),
    }
}

/// Takes the asked report for the main loop (`report_if_asked`): whether it is the main loop's to
/// make now.
fn take_asked_report(capturing: bool) -> bool {
    let asked = REPORT_ASKED.load(Ordering::SeqCst);
    if asked == 0 || (capturing && unix_ms().saturating_sub(asked) < REPORT_FRAME_WAIT_MS) {
        return false;
    }
    REPORT_ASKED.compare_exchange(asked, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// A new report folder under `base` (the diagnostics folder), named by the time.
fn report_dir(base: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let dir = base.join("reports").join(format!("report-{}", logfile::day_time_stamp()));
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// The report's last minutes of log (folders as their variables) and the folder's files as one zip
/// beside it, whose path is returned.
fn finish_report(dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    if let Some(log) = logfile::get() {
        let lines: Vec<String> = log.recent(logfile::RECENT).iter().map(|l| scrub_paths(l)).collect();
        std::fs::write(dir.join("log.txt"), lines.join("\n") + "\n").map_err(|e| e.to_string())?;
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
        let path = entry.path();
        if path.is_file() {
            files.push((entry.file_name().to_string_lossy().into_owned(), std::fs::read(&path).map_err(|e| e.to_string())?));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let zip = dir.with_extension("zip");
    zip::write_stored(&zip, &files).map_err(|e| e.to_string())?;
    log::info!("Problem report: {} and {}", short_path(dir), short_path(&zip));
    Ok(zip)
}

/// A problem report with no game frame to read, under `base`: the version, why, the settings and
/// the log.
fn report_without_frame(base: &std::path::Path, reason: &str) -> Result<std::path::PathBuf, String> {
    let dir = report_dir(base)?;
    let summary = format!(
        "MTC Calculator {} problem report, {}\n{reason}\nSettings: {:?}\n\nDescribe what went wrong and when (the log below has the seconds since start).\n",
        env!("CARGO_PKG_VERSION"),
        logfile::utc_day(),
        prefs::Prefs::load().diag_settings()
    );
    std::fs::write(dir.join("report.txt"), summary).map_err(|e| e.to_string())?;
    finish_report(&dir)
}

/// The report's zip selected in its folder, ready to drag into a chat.
fn show_in_explorer(zip: &std::path::Path) {
    open::select(zip);
}

/// Whether the screen point is on one of this process's windows (the HUD's panels).
fn own_window_at(pos: (i32, i32)) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, WindowFromPoint};
    let hwnd = unsafe { WindowFromPoint(POINT { x: pos.0, y: pos.1 }) };
    if hwnd.0.is_null() {
        return false;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid == std::process::id()
}

fn arg_value(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

/// Development switches that save the screen or input, read the whole monitor or listen to more
/// keys are not taken by the release program (`gui`).
const DEV_SWITCHES: bool = !cfg!(feature = "gui");

fn dev_arg_value(name: &str) -> Option<String> {
    arg_value(name).filter(|_| DEV_SWITCHES)
}

fn dev_flag(name: &str) -> bool {
    DEV_SWITCHES && std::env::args().any(|a| a == name)
}

/// The height layers' pages read are taken out of the working set this often: each line a shot
/// is checked along brings in its tiles, and over a match the aimed sectors add up (replaying a
/// recorded match: 11 MB after 19 minutes with tiles, all 33 MB of both layers in rows).
const HEIGHT_PAGES_RELEASE: Duration = Duration::from_secs(30);

/// The identification thumbnails' state for the memory lines.
fn thumbnails_note(state: Option<(bool, u32)>) -> String {
    match state {
        Some((dropped, reloads)) => format!("{} (read back {reloads} times)", if dropped { "dropped" } else { "in memory" }),
        None => "-".to_owned(),
    }
}

/// `--map <id>` (development): the map given, not identified (`debug` for the debug map).
fn forced_map(mut pipeline: maps::MapPipeline) -> maps::MapPipeline {
    if let Some(id) = arg_value("--map") {
        let info = mtc_maps::by_id_or_debug(&id).unwrap_or_else(|| panic!("--map: no map with id {id:?} (ids are in data/maps.json, or debug)"));
        pipeline.force_map(info);
    }
    pipeline
}

/// `--target <elevation>,<azimuth>`.
fn parse_manual() -> Option<(f64, f64)> {
    let target = arg_value("--target")?;
    let (e, a) = target.split_once(',')?;
    Some((e.trim().parse().ok()?, a.trim().parse().ok()?))
}

/// The game's font folder (Montserrat, Titillium Web), which the HUD draws in and makes its text
/// templates from: next to the running Roblox when there is one, else the newest Roblox install
/// among the places installers and launchers put it, else the copy the program carries. Without it
/// the renderer falls back to Segoe UI, whose templates do not read the game's text.
/// Threads decoding a replay's frames ahead of the loop (a 2560x1334 PNG takes about 50 ms; a long
/// session replayed alone spends most of its time there).
const REPLAY_DECODERS: usize = 3;

/// The frames at `paths` decoded on `threads` threads, handed out in order; a few frames ahead.
fn decode_ahead(paths: Vec<std::path::PathBuf>, threads: usize) -> impl Iterator<Item = mtc_dataset::image::RgbImage> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let paths = std::sync::Arc::new(paths);
    let next = std::sync::Arc::new(AtomicUsize::new(0));
    let (tx, rx) = std::sync::mpsc::sync_channel(threads);
    for _ in 0..threads {
        let (paths, next, tx) = (paths.clone(), next.clone(), tx.clone());
        std::thread::Builder::new()
            .name("replay-decode".into())
            .spawn(move || {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(path) = paths.get(i) else { break };
                    let image = mtc_dataset::image::RgbImage::load_png(path).unwrap_or_else(|e| panic!("frame {}: {e}", path.display()));
                    if tx.send((i, image)).is_err() {
                        break;
                    }
                }
            })
            .expect("decoder thread");
    }
    let mut waiting = std::collections::BTreeMap::new();
    let mut want = 0usize;
    std::iter::from_fn(move || {
        loop {
            if let Some(image) = waiting.remove(&want) {
                want += 1;
                return Some(image);
            }
            let (i, image) = rx.recv().ok()?;
            waiting.insert(i, image);
        }
    })
}

fn roblox_font_dir() -> std::path::PathBuf {
    // `MTC_FONT_DIR` (development): a fixed copy, so replays draw the same templates after Roblox
    // updates.
    if let Some(dir) = std::env::var_os("MTC_FONT_DIR") {
        return std::path::PathBuf::from(dir);
    }
    let has_fonts = |dir: &std::path::Path| dir.join("Montserrat-Medium.ttf").is_file();
    let running = mtc_capture::window::find_roblox()
        .and_then(|w| w.process_id().ok())
        .and_then(|pid| mtc_capture::window::process_image_path(pid).ok())
        .and_then(|exe| exe.parent().map(|d| d.join("content").join("fonts")))
        .filter(|d| has_fonts(d));
    let installed = || {
        let env = |name: &str| std::env::var_os(name).map(std::path::PathBuf::from);
        let roots = [
            env("LOCALAPPDATA").map(|d| d.join("Roblox")),
            env("ProgramFiles(x86)").map(|d| d.join("Roblox")),
            env("ProgramFiles").map(|d| d.join("Roblox")),
            env("LOCALAPPDATA").map(|d| d.join("Bloxstrap")),
            env("LOCALAPPDATA").map(|d| d.join("Fishstrap")),
        ];
        roots
            .into_iter()
            .flatten()
            .filter_map(|root| std::fs::read_dir(root.join("Versions")).ok())
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path().join("content").join("fonts"))
            .filter(|d| has_fonts(d))
            .max_by_key(|d| std::fs::metadata(d.join("Montserrat-Medium.ttf")).and_then(|m| m.modified()).ok())
    };
    // The copy the program carries (`bundle`): the game's own when it cannot be found.
    let carried = || crate::bundle::font_dir().filter(|d| has_fonts(d));
    match running.or_else(installed).or_else(carried) {
        Some(dir) => {
            log::info!("Game fonts: {}", dir.display());
            dir
        }
        None => {
            log::warn!("Game fonts (Montserrat) not found next to Roblox, in its install folders or in the program's own copy: the HUD draws in Segoe UI and the weapon names and shell cards are not read");
            std::path::PathBuf::new()
        }
    }
}

/// The V1 plan panel's top-left (screen px; `offset` turns frame into screen px) and scale: docked
/// right of the full map at its top, at the map's size against the reference (so it stands beside
/// the map as it does there on every screen), smaller only where its tallest would leave the game
/// window. It grows down with its rows, past the map's bottom with many targets.
fn plan_place(placement: &Placement, offset: (i32, i32)) -> ((i32, i32), f32) {
    let full = mtc_vision::map::MapView::Full;
    let (left, top, side) = placement.map_container(full);
    let (sx, sy) = (offset.0 + placement.origin.0, offset.1 + placement.origin.1);
    let at = (sx + (left + side).round() as i32 + PLAN_GAP, sy + top.round() as i32);
    let room = (sx + placement.layout.width as i32 - PLAN_MARGIN - at.0, sy + placement.layout.height as i32 - PLAN_MARGIN - at.1);
    let map = (side / UiLayout::REFERENCE.map_container(full).2) as f32;
    let scale = map.min(room.0 as f32 / mtc_overlay::PLAN_WIDTH as f32).min(room.1 as f32 / mtc_overlay::PLAN_LIMIT_HEIGHT as f32).max(0.3);
    (at, scale)
}

/// Where a frame shows the client and the configuration it is laid out for: a restored window's
/// picture can sit `shift` up-left of its geometry (`picture_shift`).
fn placement_of(geometry: &WindowGeometry, frame_width: i32, shift: (i32, i32)) -> Placement {
    let c = geometry.client_in_frame();
    let shift = if frame_width > c.width { shift } else { (0, 0) };
    Placement::new((c.x - shift.0, c.y - shift.1), UiLayout { width: c.width as u32, height: c.height as u32, dpi: geometry.dpi })
}

/// A frame point on screen: the client sits on screen where the geometry says, in the frame where
/// the placement found it.
fn screen_point(geometry: &WindowGeometry, placement: &Placement, (x, y): (i32, i32)) -> (i32, i32) {
    (geometry.client.x + x - placement.origin.0, geometry.client.y + y - placement.origin.1)
}

/// The overlay layers blended onto a frame (premultiplied BGRA over RGB).
fn composite(image: &mut mtc_dataset::image::RgbImage, layers: &[mtc_overlay::Layer]) {
    for layer in layers {
        for y in 0..layer.height as i32 {
            for x in 0..layer.width as i32 {
                let (fx, fy) = (layer.x + x, layer.y + y);
                if fx < 0 || fy < 0 || fx >= image.width as i32 || fy >= image.height as i32 {
                    continue;
                }
                let i = (y as usize * layer.width as usize + x as usize) * 4;
                let keep = 255 - u32::from(layer.bgra[i + 3]);
                let j = (fy as usize * image.width as usize + fx as usize) * 3;
                for (k, src) in [layer.bgra[i + 2], layer.bgra[i + 1], layer.bgra[i]].into_iter().enumerate() {
                    image.data[j + k] = (u32::from(src) + (u32::from(image.data[j + k]) * keep + 127) / 255).min(255) as u8;
                }
            }
        }
    }
}

/// Replay mode: runs the map and loading pipelines over a recorded session (frame timestamps as
/// the clock) instead of capturing. `--render-marks <dir>` saves the map views with the target
/// marks drawn on them (at most one image every 2 s); `--select <label>` selects that target
/// whenever it is on the map. `--render-aim <dir>` saves the aim strip (comparison mode) where the
/// HUD would put it beside the readout, one image per configuration every 10 s; `--aim-frames`
/// prints every frame's readout. Off the reference the readout and the loading UI are read too,
/// the loading UI with templates drawn for the configuration.
fn replay(id: &str) {
    logfile::console_only();
    // `--zh`: what is rendered (`--render-marks`, `--render-flight`) in the Chinese interface.
    if std::env::args().any(|a| a == "--zh") {
        mtc_overlay::lang::set_language(mtc_overlay::lang::Language::Chinese);
    }
    let render_dir = arg_value("--render-marks").map(std::path::PathBuf::from);
    // `--drop-readout <ms>`: in every `ms` the readout is taken as gone for the first half, at the
    // frames it reads, to check the gunner's panel is kept through dropouts (as over sand) and let
    // go when the player really leaves the seat. Counted and printed at the end.
    let drop_period: Option<u64> = arg_value("--drop-readout").map(|v| v.parse().expect("--drop-readout <ms>"));
    let mut hold: Option<(String, i32)> = None;
    let (mut dropped, mut dropped_kept, mut gap_kept) = (0u32, 0u32, 0u32);
    // Why a dropped frame was not kept: no hold, not artillery, another weapon, no bar, loader.
    let mut why_not = [0u32; 5];
    // Frames the readout read, by the weapon decided then and whether it is artillery.
    let mut read_by_weapon: std::collections::BTreeMap<(String, bool), u32> = std::collections::BTreeMap::new();
    let mut kept_since: Option<u64> = None;
    let mut seen_ms: Option<u64> = None;
    let mut kept_stretches: Vec<(u64, u64)> = Vec::new();
    // `--render-flight <dir>`: the flight panel on the frames while it has cards, every 500 ms.
    let flight_dir = arg_value("--render-flight").map(std::path::PathBuf::from);
    let mut flight_board = flight::FlightBoard::default();
    let flight_view = match std::env::var("MTC_FLIGHT_VIEW").as_deref() {
        Ok("map") => mtc_overlay::FlightView::Map,
        Ok("off") => mtc_overlay::FlightView::Off,
        _ => mtc_overlay::FlightView::Terrain,
    };
    let mut last_flight_render: Option<u64> = None;
    // The recording's clock as instants, for the flight panel's times.
    let replay_start = Instant::now();
    // How often the map marks are rendered (ms of recording; 0: every frame).
    let render_every: u64 = arg_value("--render-every").map_or(2000, |v| v.parse().expect("--render-every <ms>"));
    let select = arg_value("--select");
    let font_dir = roblox_font_dir();
    let mut last_render: Option<u64> = None;
    let session = mtc_dataset::Session::open(mtc_dataset::raw_dir().join(id)).expect("session");
    let mut cues = CueReader::new();
    let mut hint_row = hint_row::HintRowSearch::default();
    let mut picture_offset = (0, 0);
    // The configuration the cue reader and the map pipeline are set for, and the containers found.
    let mut map_layout = UiLayout::REFERENCE;
    let mut locator = locator::Locator::new();
    let mut bottom_locator = bottom::BottomLocator::default();
    let mut readout_rows = readout_rows::ReadoutRows::default();
    let mut configs_seen = false;
    // `--coverage` (development): one line per frame with what each recognizer made of it, for the
    // recognizer x configuration coverage table (`tools/regress/coverage.py`).
    let coverage = std::env::args().any(|a| a == "--coverage");
    // `--stats-record` (development): the statistics' per-configuration records as the live HUD
    // would send them, printed at the end.
    let mut stats_record = std::env::args().any(|a| a == "--stats-record").then(|| diag::Diag::new(false));
    // `--remembered-rows R,B` (development): the rows the readout and the weapon box sit off their
    // rules as if remembered at the recording's configuration.
    let remembered_rows: Option<(i32, i32)> = std::env::args().skip_while(|a| a != "--remembered-rows").nth(1).and_then(|v| {
        let (r, b) = v.split_once(',')?;
        Some((r.trim().parse().ok()?, b.trim().parse().ok()?))
    });
    let mut missing_watch = missing::MissingWatch::default();
    let mut pipeline = forced_map(maps::MapPipeline::new(false));
    // Frame times on the recording's timeline, so two replays of a session log the same; with
    // `--wall-clock` (development) the map pipeline runs on the computer's clock, as live, to look
    // into what depends on how fast frames are processed.
    if !std::env::args().any(|a| a == "--wall-clock") {
        pipeline.replay_clock(replay_start);
    }
    // Game-made map references made in a replay stay in it: not saved to the cache.
    mtc_maps::keep_game_references_in_memory();
    // `--debug-map`: as the debug map chosen in the settings.
    if std::env::args().any(|a| a == "--debug-map") {
        pipeline.choose_debug_map(true);
    }
    if std::env::args().any(|a| a == "--under-all") {
        pipeline.look_under_every_icon();
    }
    // `--canvas tracked|untracked` (development): before every full-map frame the canvas is put
    // where the whole registration finds V1, as the wheel and drags (not in a recording) keep it
    // live, and the pipeline is told that it follows them or not. The map work by step is printed
    // at the end. `--canvas-save FILE` writes those views (frame time, zoom, origin), and
    // `--canvas-from FILE` takes them from such a file instead of registering again: to measure the
    // program's own time with the canvas known.
    let canvas_mode = arg_value("--canvas").map(|v| v == "tracked");
    let mut whole: Option<(String, mtc_vision::map::zoom::V1Registrar)> = None;
    let mut canvas_save = arg_value("--canvas-save").map(|p| std::io::BufWriter::new(std::fs::File::create(p).expect("--canvas-save file")));
    let canvas_from: std::collections::HashMap<u64, (f64, (f64, f64))> = arg_value("--canvas-from").map_or_else(Default::default, |p| {
        std::fs::read_to_string(p)
            .expect("--canvas-from file")
            .lines()
            .filter_map(|l| {
                let v: Vec<f64> = l.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                (v.len() == 4).then(|| (v[0] as u64, (v[1], (v[2], v[3]))))
            })
            .collect()
    });
    let mut aim = AimReader::new();
    // Off the reference the readout is read on its area resampled to the reference geometry.
    let aim_area = AimReader::new().wanted_region(Placement::VIRTUAL_ORIGIN);
    let mut aim_layout = UiLayout::REFERENCE;
    let mut readout_fit = readout_fit::ReadoutFitter::new(mtc_vision::aim::TextScale::REFERENCE);
    let replay_clock = Instant::now();
    let mut readout_guard = readout_guard::ReadoutGuard::default();
    let mut shift = (0, 0);
    let mut aim_counts: std::collections::BTreeMap<(u32, u32, u32), (u32, u32)> = Default::default();
    let render_aim = arg_value("--render-aim").map(std::path::PathBuf::from);
    let aim_frames = std::env::args().any(|a| a == "--aim-frames");
    let mut aim_rendered: std::collections::HashMap<(u32, u32, u32), u64> = Default::default();
    let mut loading = loading::LoadingPipeline::new();
    // `--log-cards` (development): every menu read, card by card.
    let log_cards = std::env::args().any(|a| a == "--log-cards");
    // `--log-records` (development): the statistics record of each shot as it settles.
    let log_records = std::env::args().any(|a| a == "--log-records");
    // `--check-readout-skip` (development): every frame read as before, and on each frame whose
    // readout text matches the frame last read (`readout_skip`), the two results compared.
    let check_skip = std::env::args().any(|a| a == "--check-readout-skip");
    let mut skip_last: Option<(readout_skip::TextMask, readout_skip::ReaderSettings, AimResult)> = None;
    // The readout seen on the frame before, and the last look for it under a weapon that is no
    // artillery (`OTHER_WEAPON_INTERVAL`), as live.
    let (mut aim_present, mut other_weapon_look_ms) = (false, None::<u64>);
    // Where the calculator would say it is stuck, as live (the log names each problem as it comes
    // and goes).
    let mut status_watch = status::StatusWatch::default();
    let mut foreign_checked_ms: Option<u64> = None;
    let (mut skip_same, mut skip_differs) = (0u32, 0u32);
    let (mut skip_masks, mut skip_mask_time) = (0u32, Duration::ZERO);
    let mut fire = fire::FireControl::new(false);
    let mut seat_watch = seats::SeatWatch::new();
    let mut loading_work = Duration::ZERO;
    let mut loading_remap = Duration::ZERO;
    let mut loading_reads = 0u32;
    let mut frames: Vec<_> = session.frames.iter().collect();
    frames.sort_by_key(|m| m.t_ms);
    let mut work = Duration::ZERO;
    let mut processed = 0u32;
    let mut reading: Option<(f64, f64)> = None;
    // The lowest and highest elevation read for the weapon, as live.
    let mut elevation_seen: Option<(String, f64, f64)> = None;
    let mut last_prediction: Option<String> = None;
    let mut last_kinds: Option<String> = None;
    let mut shot_log = shots::ShotLog::default();
    let mut fire_pressed: Option<u64> = None;
    // F presses logged by the recorder, fed as they would arrive live.
    if session.dir.join("keys.jsonl").exists() {
        loading.keys_live();
    }
    // A key's first down only: recordings made before the input dropped repeats log a held key's
    // typematic repeats as more downs.
    let mut held = [false; 256];
    let mut fire_keys = session
        .keys()
        .into_iter()
        .filter(|(_, k)| {
            let was = std::mem::replace(&mut held[usize::from(k.vk & 0xFF)], k.down);
            let first = k.down && !was;
            first && (k.vk == VK_F || (VK_1..=VK_6).contains(&k.vk))
        })
        .map(|(t, k)| (t, k.vk))
        .peekable();
    // Right clicks logged by the recorder, fed as they would arrive live.
    let mut right_clicks = clicks::RightClicks::of(&session);
    // The wheel and the left button, fed to the full map's canvas as live.
    let mut mouse_feed = clicks::MouseFeed::of(&session);
    // Where the left button went down, and the latest left click on V1 (up, down and up).
    let mut left_down: Option<(i32, i32)> = None;
    let mut left_clicked: Option<mtc_vision::map::targets::LeftClick> = None;
    // What the frame before showed: V1 up, and "Remove marker" (the cursor on a marker).
    let mut before_click = (false, false);
    let mut last_view: Option<mtc_vision::map::MapView> = None;
    // The configuration the loading pipeline's text reader is for.
    let mut text_layout: Option<(UiLayout, u32)> = None;
    // Roblox's text size multiple from the readout's fit (1: the default), as live.
    let mut text_factor = 1.0f32;
    let mut memory_at: Option<u64> = None;
    let mut pages_released_at = 0u64;
    let mut last_frame_ms: Option<u64> = None;
    let mut decoded = decode_ahead(frames.iter().map(|m| session.frame_path(m)).collect(), REPLAY_DECODERS);
    for meta in frames {
        if let Some(prev) = last_frame_ms.replace(meta.t_ms)
            && meta.t_ms > prev
        {
            shot_log.note_frame_interval(meta.t_ms, (meta.t_ms - prev) as f64);
        }
        // Memory as the session goes (what the program's own heap holds, against the working set).
        if memory_at.is_none_or(|t| meta.t_ms.saturating_sub(t) >= 60_000) {
            memory_at = Some(meta.t_ms);
            let (ws, private) = stats::memory_mb();
            let heights = fire.height_layers(stats::resident_mb).iter().fold(0.0, |a, b| a + b);
            log::info!(
                "[memory] {:.0} s: working set {ws:.0} MB · private {private:.0} MB · heap {:.1} MB · heightmap resident {heights:.1} MB · identification thumbnails {}",
                meta.t_ms as f64 / 1000.0,
                stats::heap_mb(),
                thumbnails_note(pipeline.thumbnail_state())
            );
            pages_released_at = 0;
        }
        // As live, every 30 s; the memory line shows the 30 s before a release.
        if meta.t_ms.saturating_sub(pages_released_at) >= HEIGHT_PAGES_RELEASE.as_millis() as u64 {
            fire.release_height_pages();
            pages_released_at = meta.t_ms;
        }
        while let Some((t, vk)) = fire_keys.next_if(|&(t, _)| t <= meta.t_ms) {
            if vk == VK_F {
                loading.fire_key(t);
                fire_pressed = Some(t);
            } else {
                loading.load_key(t);
            }
        }
        let image = decoded.next().expect("frame");
        let view = FrameView::rgb(&image.data, image.width, image.height);
        let o = meta.geometry.client_in_frame();
        if image.width as i32 > o.width {
            let [(bx, by, bw, bh), (rx, ry, rw, rh)] = shift_probes((image.width, image.height));
            shift = picture_shift(&view.sub(bx, by, bw, bh), &view.sub(rx, ry, rw, rh)).unwrap_or(shift);
        }
        let mut placement = placement_of(&meta.geometry, image.width as i32, shift);
        let geometry_origin = placement.origin;
        locator.place(&mut placement);
        if placement.layout != aim_layout {
            let changed_at = configs_seen.then_some(meta.t_ms);
            configs_seen = true;
            bottom_locator.reset(changed_at, remembered_rows.map(|r| r.1));
            readout_rows.reset(changed_at, remembered_rows.map(|r| r.0));
            missing_watch.reset();
        }
        let mut origin = placement.origin;
        let started = Instant::now();
        // The cues where this configuration puts them; the map views mapped to the reference
        // containers.
        if placement.layout != map_layout {
            map_layout = placement.layout;
            cues = CueReader::for_placement(&placement);
            cues.set_text_factor(text_factor);
            hint_row.reset();
            pipeline.set_placement(&placement);
        }
        if !locator.wanted(placement.layout, false, meta.t_ms).is_empty() && locator.take(&[view], geometry_origin, false) {
            placement.origin = geometry_origin;
            locator.place(&mut placement);
            origin = placement.origin;
            cues = CueReader::for_placement(&placement);
            cues.set_text_factor(text_factor);
            hint_row.apply(&mut cues);
            pipeline.set_placement(&placement);
        }
        // As live: the band looked along when due (the frame holds it whole).
        let band = hint_row.due(meta.t_ms).then_some(view);
        let c = cues.read(&view, origin);
        let c = hint_row.after_read(&mut cues, c, band.as_ref(), std::slice::from_ref(&view), origin, meta.t_ms);
        let full_open = c.shows(mtc_vision::map::MapView::Full)
            && pipeline.canvas().is_some_and(|t| t.zoom <= 1.0 + 1e-6);
        if full_open && !locator.wanted(placement.layout, true, meta.t_ms).is_empty() {
            locator.take(&[view], geometry_origin, true);
        }
        // V1 or V2 opened from V3, or V3 again, as live (a press on the map waits for V3).
        {
            use mtc_vision::map::MapView;
            let (now, before) = (c.primary(), last_view);
            let away = |v: Option<MapView>| matches!(v, Some(MapView::Full | MapView::Scope));
            if away(now) && before == Some(MapView::Mini) {
                loading.left_v3(meta.t_ms);
            } else if now == Some(MapView::Mini) && away(before) {
                loading.back_on_v3(meta.t_ms);
            }
            if now.is_some() {
                last_view = now;
            }
        }
        let to_map = |(x, y): (i32, i32)| placement.frame_to_map(mtc_vision::map::MapView::Full, (f64::from(x) + 0.5, f64::from(y) + 0.5));
        for click in right_clicks.take(meta.t_ms, before_click.0, before_click.1, to_map) {
            log::info!("Right click at {:.2} s, frame ({}, {}): {}", click.t_ms as f64 / 1000.0, click.pos.0, click.pos.1, click.note());
        }
        let (v1_before, on_marker_before) = before_click;
        before_click = (c.shows(mtc_vision::map::MapView::Full), c.remove_hint());
        let map_origin = placement.bottom_origin();
        pipeline.focus(meta.roblox_foreground);
        pipeline.see(&c, meta.t_ms);
        let at = |t: u64| replay_start + Duration::from_millis(t);
        for input in mouse_feed.take(meta.t_ms, on_marker_before) {
            match input {
                clicks::CanvasInput::Wheel { t_ms, notches, pos } => pipeline.wheel(notches, to_map(pos), at(t_ms)),
                clicks::CanvasInput::Press { t_ms, pos, on_marker } => {
                    left_down = Some(pos);
                    if !on_marker {
                        pipeline.begin_pan(to_map(pos), at(t_ms));
                    }
                }
                clicks::CanvasInput::Release { t_ms, pos } => {
                    pipeline.pan_to(to_map(pos));
                    pipeline.end_pan();
                    if let Some(down) = left_down.take().filter(|_| v1_before) {
                        left_clicked = Some((t_ms, to_map(down), to_map(pos)));
                    }
                }
            }
        }
        let map_input = maps::MapInput {
            tracked: mouse_feed.logged,
            dragging: mouse_feed.held(),
            left_clicked,
            ..right_clicks.input(meta.t_ms, RIGHT_CLICK_WINDOW.as_millis() as u64)
        };
        if mouse_feed.held()
            && let Some((x, y)) = meta.cursor
        {
            pipeline.pan_to(to_map((x, y)));
        }
        if let Some((map_view, rect)) = pipeline.wanted(&c, map_origin, meta.t_ms) {
            let cursor = meta.cursor.map(|(x, y)| placement.frame_to_map(map_view, (f64::from(x) + 0.5, f64::from(y) + 0.5)));
            log::info!("-- {:.1}s", meta.t_ms as f64 / 1000.0);
            let remapped = (!placement.is_reference()).then(|| {
                // From the frame rectangle the HUD reads back, as live.
                let (x, y, w, h) = placement.map_source(map_view, rect, (image.width, image.height));
                placement.map_remap(map_view, &view.sub(x, y, w as u32, h as u32), rect)
            });
            let (map_frame, map_at) = remapped.as_ref().map_or((view, origin), |r| (r.view(), map_origin));
            let map_input = maps::MapInput { tracked: canvas_mode == Some(true), ..map_input };
            if canvas_mode.is_some() && map_view == mtc_vision::map::MapView::Full && !canvas_from.is_empty() {
                if let Some(&(zoom, origin)) = canvas_from.get(&meta.t_ms) {
                    pipeline.place_canvas(mtc_vision::map::MapTransform::zoomed(map_view, map_at, zoom, origin));
                }
            } else if canvas_mode.is_some()
                && map_view == mtc_vision::map::MapView::Full
                && let Some(map) = pipeline.map()
            {
                if whole.as_ref().is_none_or(|(id, _)| *id != map.id) {
                    whole = mtc_maps::load_reference(map).ok().map(|img| {
                        let reference = mtc_vision::map::MapReference::from_rgba(&map.id, map.size_m(), img.width, img.height, &img.data);
                        (map.id.clone(), mtc_vision::map::zoom::V1Registrar::new(&reference, map.grid_cell_m))
                    });
                }
                if let Some(r) = whole.as_mut().and_then(|(_, w)| w.register(&map_frame, map_at, cursor)) {
                    pipeline.place_canvas(r.transform);
                    if let Some(out) = canvas_save.as_mut() {
                        use std::io::Write as _;
                        writeln!(out, "{} {} {} {}", meta.t_ms, r.transform.zoom, r.transform.origin.0, r.transform.origin.1).expect("--canvas-save write");
                    }
                }
            }
            pipeline.process(&map_frame, map_view, &c, map_at, cursor, map_input, meta.t_ms);
            processed += 1;
        }
        work += started.elapsed();
        if placement.layout != aim_layout || locator.picture_offset() != picture_offset {
            aim_layout = placement.layout;
            picture_offset = locator.picture_offset();
            aim.set_scale(aim_layout.readout_text());
            aim.set_shadow_offsets(aim_layout.readout_shadow());
            aim.set_line_offset(0);
            readout_fit.reset(aim_layout.readout_text());
            text_factor = 1.0;
        }
        // The readout at its own rows (`readout_rows`), as live.
        let rp = placement.bottom_moved(readout_rows.shift());
        let remapped = (!placement.is_reference()).then(|| rp.bottom_remap(&view, aim_area));
        let (aim_view, aim_origin) = remapped.as_ref().map_or((view, rp.bottom_origin()), |r| (r.view(), Placement::VIRTUAL_ORIGIN));
        let skip_mask = if check_skip {
            let (x, y, w, h) = rp.bottom_source(aim.wanted_region(aim_origin), (image.width, image.height));
            let started = Instant::now();
            let mask = readout_skip::TextMask::of(&view, (x, y, w.max(0) as u32, h.max(0) as u32));
            skip_mask_time += started.elapsed();
            skip_masks += 1;
            mask
        } else {
            None
        };
        let settings = (aim.scale(), aim.line_offset());
        aim.set_clock(meta.t_ms);
        // As live: under a weapon decided to be no artillery an absent readout is looked for once a
        // second.
        let artillery_or_unknown = loading.weapon().is_none() || loading.is_artillery();
        let look = artillery_or_unknown || aim_present || other_weapon_look_ms.is_none_or(|t| meta.t_ms.saturating_sub(t) >= OTHER_WEAPON_INTERVAL.as_millis() as u64);
        if !artillery_or_unknown && look {
            other_weapon_look_ms = Some(meta.t_ms);
        }
        let result = if look { aim.read(&aim_view, aim_origin) } else { AimResult::Absent };
        aim_present = !matches!(result, AimResult::Absent);
        if let Some(x) = aim.take_new_place() {
            log::info!("Angle readout found off the places the ammo bar's rule gives, at reader x {x}: looked at there from now on");
        }
        if artillery_or_unknown
            && !matches!(result, AimResult::Read(_))
            && !status_watch.not_english()
            && !status_watch.english_confirmed()
            && foreign_checked_ms.is_none_or(|t| meta.t_ms.saturating_sub(t) >= status::FOREIGN_CHECK_MS)
        {
            foreign_checked_ms = Some(meta.t_ms);
            let f = aim.foreign_labels(&aim_view, aim_origin);
            if let Some(f) = f.filter(|f| f.found) {
                log::info!("Readout labels in another language at x {} (score {:.2}, azimuth {:.2})", f.centre, f.score, f.azimuth);
            }
            status_watch.foreign_labels(f.is_some_and(|f| f.found), meta.t_ms);
        }
        if let Some(mask) = skip_mask {
            if let Some((last, last_settings, last_result)) = &skip_last
                && *last == mask
                && *last_settings == settings
            {
                skip_same += 1;
                if !readout_skip::same_reading(last_result, &result) {
                    skip_differs += 1;
                    log::info!("Readout skip check: {} has the text of the frame last read but reads {:?} (that frame {:?})", meta.file, result, last_result);
                }
            }
            skip_last = Some((mask, settings, result.clone()));
        }
        // As live (`readout_fit`), each try finished on the frame it starts on.
        let now = replay_clock + Duration::from_millis(meta.t_ms);
        // As live: a reading that moved faster than the gun turns is not read. Imported screenshots
        // carry no capture time and are not one after another: each is read on its own.
        if meta.unix_ms == 0 {
            readout_guard = readout_guard::ReadoutGuard::default();
        }
        let result = readout_guard.check(result, loading.weapon(), now);
        if loading.gunner_seen(meta.t_ms) {
            let kind = match &result {
                AimResult::Read(_) => 0,
                AimResult::Unreadable { .. } => 1,
                AimResult::Absent => 2,
            };
            diag::note(diag::Event::Health(diag::Health::ReadoutAtGunner(kind)));
        }
        // As live: not found where it is looked for, the readout looked for over the rows around.
        readout_rows.note(matches!(result, AimResult::Read(_)), matches!(result, AimResult::Absent), meta.t_ms);
        let may_show = seat_watch.may_be_gunner(meta.t_ms, SEAT_MENU_RECENT_MS) && plain_view(&c) && (loading.weapon().is_none() || loading.is_artillery());
        if readout_rows.due(may_show, seat_weapon_key(seat_watch.seat_changes().0, loading.weapon()), meta.t_ms) {
            let area = AimReader::rows_region(Placement::VIRTUAL_ORIGIN);
            let remapped = (!placement.is_reference()).then(|| rp.bottom_remap(&view, area));
            let found = aim.find_rows(&remapped.as_ref().map_or(view, |r| r.view()), aim_origin);
            if let Some(rows) = readout_rows.found(found.as_ref().map(|f| f.0)) {
                log::info!(
                    "Angle readout found {rows:+} rows from its rule ({:.1} s, read there: {} {}); read there from now on at this configuration",
                    meta.t_ms as f64 / 1000.0,
                    found.as_ref().map_or("", |f| f.1.elevation_text.as_str()),
                    found.as_ref().map_or("", |f| f.1.azimuth_text.as_str())
                );
            }
        }
        // `MTC_NO_READOUT_FIT` (development): the rule's scale only, to compare.
        if std::env::var_os("MTC_NO_READOUT_FIT").is_none() {
            readout_fit.note(&result, now);
        }
        if readout_fit.wants_area(now) {
            readout_fit.offer(readout_fit::AreaCopy::of(&aim_view), aim_origin, now);
            readout_fit.block();
        }
        if let Some(fit) = readout_fit.poll(now) {
            aim.set_scale(readout_fit.scale_for(fit));
            aim.set_line_offset(fit.dy);
            log::info!("Angle readout fitted on screen ({:.1} s): text {:.3} times the rule's, value lines {:+} px (decode cost {})", meta.t_ms as f64 / 1000.0, fit.factor, fit.dy, fit.cost);
            text_factor = if fit.factor >= readout_fit::TEXT_SIZE_RAISED { fit.factor } else { 1.0 };
            cues.set_text_factor(text_factor);
        }
        let key = (aim_layout.dpi, aim_layout.width, aim_layout.height);
        let count = aim_counts.entry(key).or_default();
        count.1 += 1;
        if aim_frames {
            let shown = match &result {
                AimResult::Read(r) => format!("{} / {}", r.elevation_text, r.azimuth_text),
                AimResult::Unreadable { .. } => "unreadable".to_owned(),
                AimResult::Absent => "none".to_owned(),
            };
            log::info!("Readout frame {} {}% {}x{} {shown}", meta.file, key.0 * 100 / 96, key.1, key.2);
        }
        if let AimResult::Read(r) = &result {
            count.0 += 1;
            // The strip in comparison mode (the readout's own words) where the HUD would put it.
            if let Some(dir) = &render_aim
                && aim_rendered.get(&key).is_none_or(|&t| meta.t_ms.saturating_sub(t) >= 10_000)
            {
                aim_rendered.insert(key, meta.t_ms);
                let (x, [(el, ev), (al, av)]) = rp.readout_rows(r.anchor_x);
                let row = |axis, current, label_y, value_y| AimRow { axis, current, target: current, tolerance: 0.05, label_y, value_y, beyond_reach: false };
                let (scale, hud) = aim_layout.overlay_scales();
                let strip = AimStrip { right: hud_right(x, origin.0 + o.width / 2, scale, hud), rows: [row(Axis::Elevation, r.elevation, el, ev), row(Axis::Azimuth, r.azimuth, al, av)], mirror: true, lost: false, stale: false, scale };
                let layers = mtc_overlay::render_offscreen(&font_dir, Some(&strip), None, None).expect("render aim");
                let mut shown = image.clone();
                composite(&mut shown, &layers);
                let x0 = (strip.right - 240).max(0) as u32;
                let y0 = (el - 50).max(0) as u32;
                let (w, h) = ((x + 140 - x0 as i32).max(1) as u32, (av + 40 - y0 as i32).max(1) as u32);
                let (w, h) = (w.min(shown.width - x0), h.min(shown.height - y0));
                shown.crop(x0, y0, w, h).save_png(&dir.join(format!("{}-{}x{}_{:07}.png", key.0, key.1, key.2, meta.t_ms))).expect("save");
            }
        }
        let text_key = (placement.layout, (text_factor * 1000.0).round() as u32);
        if text_layout != Some(text_key) {
            text_layout = Some(text_key);
            loading.set_reader(mtc_vision::text::TextReader::for_layout(&placement.layout, f64::from(text_factor)), placement.layout);
        }
        // The weapon box with its group where it sits (`bottom`), as live.
        let bp = bottom_locator.place(&placement);
        let bottom = bp.bottom_origin();
        if let Some(rect) = loading.wanted(bottom, meta.t_ms) {
            let started = Instant::now();
            // From the frame rectangle the HUD reads back, as live.
            let remapped = (!placement.is_reference()).then(|| {
                let (x, y, w, h) = bp.bottom_source(rect, (image.width, image.height));
                bp.bottom_remap(&view.sub(x, y, w as u32, h as u32), rect)
            });
            loading_remap += started.elapsed();
            let loading_view = remapped.as_ref().map_or(view, |r| r.view());
            let drop = drop_period.is_some_and(|p| meta.t_ms % p < p / 2) && matches!(result, AimResult::Read(_));
            let at = if drop { None } else { label_centre(&result) };
            loading.watch_label(hold.is_some());
            loading.set_countdown_box(bp.countdown_box());
            loading.process(&loading_view, &mtc_vision::layout::Screen { view, placement: bp }, bottom, at, hold.as_ref().map(|h| h.1), c.shows(mtc_vision::map::MapView::Full), meta.t_ms);
            if let Some((cards, read)) = loading.take_text_health() {
                diag::note(diag::Event::Health(diag::Health::Cards(cards as u32, read as u32)));
            }
            if log_cards && let Some(line) = loading.menu_line(meta.t_ms) {
                log::info!("[cards] {}x{}@{} {line}", placement.layout.width, placement.layout.height, placement.layout.dpi);
            }
            let gunner_view = matches!(result, AimResult::Read(_)) && c.primary() == Some(mtc_vision::map::MapView::Mini) && !c.scoped();
            bottom_locator.observe(&loading_view, bottom, gunner_view, meta.t_ms);
            loading_work += started.elapsed();
            loading_reads += 1;
            // What each card of the menu can be (the charge marks' shells), when it changes.
            if let Some((_, _, cards)) = loading.menu_cards(meta.t_ms) {
                let kinds: Vec<String> = cards
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.rows_shown)
                    .map(|(i, c)| {
                        let names: Vec<String> = c.families.iter().filter_map(|f| f.first()).map(|s| s.base_name()).collect();
                        format!("#{} {}", i + 1, if names.is_empty() { "?".to_owned() } else { names.join(" or ") })
                    })
                    .collect();
                let line = kinds.join(" · ");
                if !line.is_empty() && last_kinds.as_ref() != Some(&line) {
                    log::info!("Charge marks' shells: {line}");
                    last_kinds = Some(line);
                }
            }
        }
        let seat = frame_seat(&result, &loading, meta.t_ms);
        while let Some((x, y, w, h)) = seat_watch.wanted(&placement, (image.width, image.height), seat, meta.t_ms) {
            seat_watch.process(&view.sub(x, y, w as u32, h as u32), &placement, seat, meta.t_ms);
        }
        let gunner = seat_watch.gunner_now() && !c.shows(mtc_vision::map::MapView::Full);
        let readout_scale = aim.scale().label.1 / aim_layout.readout_text().label.1;
        watch_missing(&mut missing_watch, &bottom_locator, readout_rows.shift().1, gunner, (loading.is_artillery(), !matches!(result, AimResult::Absent)), readout_scale, meta.t_ms);
        loading.look_wider(missing_watch.look_wider(meta.t_ms));
        status_watch.update(status::Seen {
            admin: false,
            readout_missing: missing_watch.missing_long(meta.t_ms),
            map_data_failed: false,
            map_unknown: pipeline.unrecognised(),
            readout_read: matches!(&result, AimResult::Read(r) if r.label >= status::ENGLISH_LABEL_MIN),
            readout_fresh: matches!(result, AimResult::Read(_)),
            now_ms: meta.t_ms,
        });
        if let Some(d) = stats_record.as_mut() {
            d.config((placement.layout.width, placement.layout.height), placement.layout.dpi, None, None);
            d.take_events();
        }
        if coverage {
            coverage_line(&placement, &view, (image.width, image.height), &c, &result, &loading, &seat_watch, pipeline.map().map(|m| m.id.as_str()), meta.t_ms);
        }
        // Not on V1: the plan panel shows there, and the gunner's panel is not held.
        if drop_period.is_some() && c.shows(mtc_vision::map::MapView::Full) {
            if let Some(a) = kept_since.take() {
                kept_stretches.push((a, meta.t_ms));
            }
        }
        if drop_period.is_some() && !c.shows(mtc_vision::map::MapView::Full) {
            let drop = drop_period.is_some_and(|p| meta.t_ms % p < p / 2) && matches!(result, AimResult::Read(_));
            match &result {
                AimResult::Read(r) if !drop => {
                    seen_ms = Some(meta.t_ms);
                    *read_by_weapon.entry((format!("{} bar {}", loading.weapon().unwrap_or("none"), loading.gunner_seen(meta.t_ms)), loading.is_artillery())).or_default() += 1;
                    hold = loading.weapon().filter(|_| loading.is_artillery()).map(|w| (w.to_owned(), r.anchor_x));
                    if let Some(a) = kept_since.take() {
                        kept_stretches.push((a, meta.t_ms));
                    }
                }
                AimResult::Unreadable { .. } => seen_ms = Some(meta.t_ms),
                _ => {
                    let seat = loading.gunner_seen(meta.t_ms) || seen_ms.is_some_and(|t| meta.t_ms.saturating_sub(t) < HOLD_WITHOUT_BAR_MS);
                    let keep = hold.as_ref().is_some_and(|(w, _)| loading.is_artillery() && loading.weapon() == Some(w.as_str()) && !loading.label_names_other() && seat && loading.loader_layout(meta.t_ms).is_none());
                    let reason = match &hold {
                        None => 0,
                        Some(_) if !loading.is_artillery() => 1,
                        Some((w, _)) if loading.weapon() != Some(w.as_str()) => 2,
                        Some(_) if !seat => 3,
                        Some(_) => 4,
                    };
                    if !keep {
                        hold = None;
                    }
                    if drop {
                        dropped += 1;
                        dropped_kept += u32::from(keep);
                        if !keep {
                            why_not[reason] += 1;
                        }
                    } else if keep {
                        gap_kept += 1;
                        kept_since.get_or_insert(meta.t_ms);
                    } else if let Some(a) = kept_since.take() {
                        kept_stretches.push((a, meta.t_ms));
                    }
                }
            }
        }
        if let Some(label) = &select {
            fire.select_listed(label);
        }
        if let (AimResult::Read(r), Some(weapon)) = (&result, loading.weapon()) {
            plan::see_elevation(&mut elevation_seen, weapon, r.elevation);
        }
        fire.set_elevation_range(plan::gun_range(&loading, elevation_seen.as_ref()));
        fire.update(&pipeline, loading.shell(), seat_watch.own_seat());
        reading = match &result {
            AimResult::Read(r) => Some((r.elevation, r.azimuth)),
            AimResult::Unreadable { .. } => reading,
            AimResult::Absent => None,
        };
        fire.predict(reading);
        let (seat_changes, driver_entries) = seat_watch.seat_changes();
        shot_log.note_counters(seat_changes, driver_entries, 0);
        let pressed = fire_pressed.take();
        let mut ring_read: Option<Option<f32>> = None;
        if let Some(key_ms) = pressed {
            let health = mtc_vision::gun_ring::read(&view, &placement, text_factor).map(|r| r.health);
            shot_log.barrel_at_press(key_ms, health);
            ring_read = Some(health);
        }
        shot_log.update(meta.t_ms, reading, &mut loading, &mut pipeline, &fire, seat_watch.own_seat());
        if shot_log.barrel_wanted() {
            let health = ring_read.unwrap_or_else(|| mtc_vision::gun_ring::read(&view, &placement, text_factor).map(|r| r.health));
            shot_log.barrel_read(health);
        }
        for settled in shot_log.take_settled().into_iter().filter(shots::Settled::worth_pictures) {
            log::info!("{}", settled.describe());
        }
        for record in shot_log.take_records() {
            if log_records {
                log::info!("[record] {}", serde_json::to_string(&record).expect("shot record"));
            }
        }
        let at = replay_start + Duration::from_millis(meta.t_ms);
        // As live, the setting; `MTC_FLIGHT_VIEW` (terrain, map, off) to render another.
        flight_board.set_view(flight_view, &fire);
        flight_board.update(&shot_log, &fire, meta.t_ms, at);
        if let Some(dir) = &flight_dir
            && last_flight_render.is_none_or(|t| meta.t_ms.saturating_sub(t) >= 500)
            && let Some(state) = flight_board.state(&placement, (0, 0), false)
        {
            last_flight_render = Some(meta.t_ms);
            let layer = mtc_overlay::render_flight_offscreen(&font_dir, &state, at).expect("render flight panel");
            let mut shown = image.clone();
            composite(&mut shown, std::slice::from_ref(&layer));
            let left = (layer.x - 700).max(0) as u32;
            shown.crop(left, 0, shown.width - left, shown.height).save_png(&dir.join(format!("{:07}.png", meta.t_ms))).expect("save");
        }
        if let (AimResult::Read(r), Some(p)) = (&result, fire.prediction()) {
            let text = format!("elevation {:>7}°  azimuth {}°  -> lands {:.0} m out, {:.1} s", r.elevation_text, r.azimuth_text, p.distance_m, p.time_s);
            if last_prediction.as_ref() != Some(&text) {
                log::info!("{text}");
                last_prediction = Some(text);
            }
        }
        if let Some(dir) = &render_dir
            && last_render.is_none_or(|t| meta.t_ms.saturating_sub(t) >= render_every)
            && let Some(marks) = marks::map_marks(&pipeline, &fire, &placement, (0, 0), None).filter(|m| !m.marks.is_empty())
        {
            last_render = Some(meta.t_ms);
            let mut layers = mtc_overlay::render_offscreen(&font_dir, None, None, Some(&marks)).expect("render marks");
            // V1: the plan panel beside the map, on a canvas widened to take it.
            let mut right = 0;
            if marks.planning.is_some() {
                let (at, scale) = plan_place(&placement, (0, 0));
                let sources = plan::PlanSources { maps: &pipeline, fire: &fire, loading: &loading, elevation_seen: elevation_seen.as_ref(), hover: None, terrain_open: true, spot: 0, scenery: true };
                let layer = mtc_overlay::render_plan(&font_dir, &PlanState { scale, ..plan::plan_state(at, &sources) }).expect("render plan");
                right = layer.x + layer.width as i32 + 16;
                layers.push(layer);
            }
            let mut image = if right as u32 > image.width {
                let mut wide = mtc_dataset::image::RgbImage::new(right as u32, image.height);
                wide.data.fill(40);
                for y in 0..image.height as usize {
                    let (w, ow) = (image.width as usize * 3, wide.width as usize * 3);
                    wide.data[y * ow..y * ow + w].copy_from_slice(&image.data[y * w..(y + 1) * w]);
                }
                wide
            } else {
                image.clone()
            };
            composite(&mut image, &layers);
            let margin = 60;
            let (x, y) = ((marks.left - margin).max(0) as u32, (marks.top - margin).max(0) as u32);
            let side = (marks.size + 2 * margin) as u32;
            let (w, h) = ((side.max((right - x as i32).max(0) as u32)).min(image.width - x), side.min(image.height - y));
            let view = if marks.small { "V3" } else if marks.planning.is_some() { "V1" } else { "V2" };
            image.crop(x, y, w, h).save_png(&dir.join(format!("{:07}_{view}.png", meta.t_ms))).expect("save");
        }
    }
    if drop_period.is_some() {
        let longest = kept_stretches.iter().map(|&(a, b)| b - a).max().unwrap_or(0);
        log::info!("Readout dropout check: {dropped} frames dropped at the gunner seat, the panel kept in {dropped_kept}; with no readout really there the panel kept in {gap_kept} frames, longest {:.1} s", longest as f64 / 1000.0);
        log::info!("  read by weapon: {read_by_weapon:?}");
        log::info!("  not kept because: no hold {}, not artillery {}, another weapon {}, no bar seen {}, loader seat {}", why_not[0], why_not[1], why_not[2], why_not[3], why_not[4]);
        for (a, b) in kept_stretches.iter().filter(|&&(a, b)| b - a >= 1000) {
            log::info!("  kept with no readout {:.1}-{:.1} s", *a as f64 / 1000.0, *b as f64 / 1000.0);
        }
    }
    shot_log.flush();
    log::info!("Replay done: {processed} map views processed, {:.1} ms on average", work.as_secs_f64() * 1000.0 / f64::from(processed.max(1)));
    if canvas_mode.is_some() {
        for (view, step, ms, n) in pipeline.take_laps() {
            log::info!("[map work] {view} {step}: {n} times, {:.2} ms each, {:.0} ms in all", ms / f64::from(n.max(1)), ms);
        }
    }
    if let Some(mut d) = stats_record {
        d.take_events();
        for c in d.run_record(std::collections::BTreeMap::new()).configs {
            log::info!("Stats record config: {}", serde_json::json!({"client": c.client, "scaling_pct": c.scaling_pct, "health": c.health}));
        }
    }
    let per_read = |d: Duration| d.as_secs_f64() * 1000.0 / f64::from(loading_reads.max(1));
    log::info!("Loading UI: read {loading_reads} times, {:.2} ms on average (of which {:.2} ms mapping another configuration to the reference geometry)", per_read(loading_work), per_read(loading_remap));
    let counts: Vec<String> = aim_counts.iter().map(|((dpi, w, h), (read, n))| format!("{}% {w}×{h} {read}/{n}", dpi * 100 / 96)).collect();
    log::info!("Angle readout (by display configuration): {}", counts.join(" · "));
    if check_skip {
        log::info!("Readout skip check: {skip_same} frames with the text of the frame last read, {skip_differs} of them read differently");
        log::info!("Readout skip check: {skip_masks} masks, {:.1} µs each", skip_mask_time.as_secs_f64() * 1e6 / f64::from(skip_masks.max(1)));
    }
}

fn main() {
    if let Some(i) = std::env::args().position(|a| a == "--replay") {
        replay(&std::env::args().nth(i + 1).expect("session id after --replay"));
        return;
    }
    enable_per_monitor_dpi_awareness();
    stats::name_this_thread("main");
    // The log also goes to a file per run, set up before anything is printed.
    diag::count_panics();
    // Development builds print the messages as well; the release build has no console.
    if let Some(log) = logfile::start(Instant::now(), !cfg!(feature = "gui")) {
        log::info!("Log file: {}", log.path().display());
    }
    // The language of the calculator's own text: the player's choice, else Windows' display
    // language (before anything shows, the already-running notice included).
    let language = prefs::Prefs::load().language.unwrap_or_else(mtc_overlay::lang::Language::of_windows);
    mtc_overlay::lang::set_language(language);
    log::info!("Language: {language:?}");
    // Hidden mode (development) draws nothing, so it may run beside the player's copy.
    let hidden = std::env::args().any(|a| a == "--hidden");
    if !hidden && already_running() {
        log::info!("Another copy is already running; this one ends");
        return;
    }
    // Before anything reads the map cache or the fonts.
    bundle::unpack();
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst)).expect("Ctrl+C handler");
    }
    let tray = tray::spawn(stop.clone());
    let manual = parse_manual();
    let mirror = std::env::args().any(|a| a == "--mirror");
    let follow_tune = dev_flag("--follow-tune");
    // `--capture-picker` (development): the window is picked in the system's picker from the start,
    // as on a system where naming it fails.
    let force_picker = dev_flag("--capture-picker");
    if hidden {
        mtc_overlay::HIDDEN.store(true, std::sync::atomic::Ordering::Relaxed);
        log::info!("Hidden mode: no windows, recognition and logging only");
    }
    // The drag follow's fine-tuning from the settings; `--follow-offset <ms>` (development) to start
    // from another (positive: later), not saved.
    let prefs = prefs::Prefs::load();
    let offset_ms = arg_value("--follow-offset").and_then(|v| v.parse::<f64>().ok()).unwrap_or(f64::from(prefs.drag_offset_ms));
    mtc_overlay::FOLLOW_OFFSET_US.store((offset_ms * 1000.0) as i64, std::sync::atomic::Ordering::Relaxed);
    if follow_tune {
        log::info!("Drag follow tuning: while dragging the full map press [ to move the marks {} ms earlier, ] {} ms later, until they look stuck to it", FOLLOW_TUNE_STEP_US / 1000, FOLLOW_TUNE_STEP_US / 1000);
    }
    let snapshots = dev_arg_value("--snapshots").map(std::path::PathBuf::from);
    let v1_log = dev_arg_value("--v1-log").map(std::path::PathBuf::from);
    let arrow_log = dev_arg_value("--arrow-log").map(std::path::PathBuf::from);
    let latency = dev_flag("--latency").then(|| {
        let shared = Arc::new(std::sync::Mutex::new(latency::Shared::default()));
        let c = mtc_vision::map::MapView::Full.container();
        let plan = ((c.x + c.size).round() as i32 + PLAN_GAP, c.y.round() as i32);
        let marks = (c.x.round() as i32 - mtc_overlay::MAP_MARGIN, c.y.round() as i32 - mtc_overlay::MAP_MARGIN);
        latency::spawn(shared.clone(), plan, marks);
        shared
    });
    if let Some(dir) = &snapshots {
        std::fs::create_dir_all(dir).expect("snapshot folder");
    }
    // The HUD shows only over the game: hidden the moment another window is in front, even if the
    // game, now covered, sends no more frames to process.
    let roblox_handle = Arc::new(std::sync::atomic::AtomicIsize::new(0));
    let gate_handle = roblox_handle.clone();
    let overlay = Arc::new(Overlay::spawn_gated(roblox_font_dir(), move || {
        let front = foreground_handle();
        front != 0 && front == gate_handle.load(Ordering::Relaxed)
    }));
    log::info!("MTC Calculator {} · quit from the notification area icon (Ctrl+C in a console)", env!("CARGO_PKG_VERSION"));
    if let Some((e, a)) = manual {
        log::info!("Manual target (used with no firing solution): elevation {e:+.2}°  azimuth {a:06.2}°");
    }
    match prefs.tolerance_mode {
        mtc_overlay::ToleranceMode::Angle => log::info!("Aim tolerance (settings): elevation ±{:.2}°, azimuth ±{:.2}°", prefs.tolerance_angle.0, prefs.tolerance_angle.1),
        mtc_overlay::ToleranceMode::Impact => log::info!("Aim tolerance (settings): impact along the line of fire ±{:.0} m, across ±{:.0} m", prefs.tolerance_impact.0, prefs.tolerance_impact.1),
    }
    if mirror {
        log::info!("Mirror mode: the aim strip shows the same text as the game's readout");
    }
    if let Some((major, build)) = diag::windows_build()
        && (major < 10 || build < MIN_WINDOWS_BUILD)
    {
        log::warn!("Windows build {build}: before Windows 10 1803 there is no screen capture a program can use; the calculator closes");
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW};
        let text = windows::core::HSTRING::from(mtc_overlay::lang::tf("dialog.windows_too_old", &[&build.to_string()]));
        unsafe { MessageBoxW(None, windows::core::PCWSTR(text.as_ptr()), windows::core::w!("MTC Calculator"), MB_OK | MB_ICONWARNING) };
        tray.remove();
        return;
    }
    let support = CaptureSupport::query();
    let windows = diag::windows_version().unwrap_or_else(|| "Windows (version unknown)".into());
    match support.defaults_kept() {
        kept if kept.is_empty() => log::info!("{windows} · screen capture: every option available"),
        kept => log::info!("{windows} · screen capture keeps this system's defaults: {}", kept.join(", ")),
    }
    log::info!("{}", mtc_capture::device::describe());
    let mut waiting_said = false;
    // Starts that failed in a row, and the last error (logged when it changes).
    let (mut failures, mut last_error, mut told) = (0u32, String::new(), false);
    // Windows titled like Roblox but not taken for it (logged when they change), the window last
    // checked for administrator rights and the display, and whether it runs as administrator.
    let (mut lookalikes, mut checked, mut elevated) = (Vec::new(), None, false);
    // The game display's HDR state last logged.
    let mut last_hdr: Option<Option<(bool, f32)>> = None;
    // Naming the window failed start after start (Windows 10 before 1903 has no way to; some
    // systems refuse it): the player picks it in the system's picker instead. The error naming it
    // gave, and the window the picker was declined or failed for (not asked again until Roblox
    // opens a new window).
    let (mut picker, mut window_error, mut picker_declined) = (force_picker, None::<String>, None::<isize>);
    // A run whose capture never starts offers one short statistics record, once
    // (`diag::send_capture_failure`).
    let mut failure_sent = false;
    while !stop.load(Ordering::SeqCst) {
        let Some(window) = find_roblox() else {
            report_if_asked(false, "No Roblox window found");
            if !waiting_said {
                log::info!("Waiting for the Roblox window...");
                waiting_said = true;
            }
            let seen = mtc_capture::window::roblox_lookalikes();
            if seen != lookalikes {
                if !seen.is_empty() {
                    log::info!("Windows titled like Roblox, not taken for the player: {}", seen.join(", "));
                }
                lookalikes = seen;
            }
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        waiting_said = false;
        roblox_handle.store(window.as_raw_hwnd() as isize, Ordering::Relaxed);
        let hwnd = windows::Win32::Foundation::HWND(window.as_raw_hwnd());
        if checked != Some(window.as_raw_hwnd() as isize) {
            checked = Some(window.as_raw_hwnd() as isize);
            // Input from an elevated window does not reach a process without elevation. A token
            // that cannot be opened counts as elevated, so the panels say so only once no key or
            // click has come through either (`Hud::input_blocked`).
            elevated = window.process_id().is_ok_and(mtc_capture::window::elevated_above_this);
            if elevated {
                log::warn!("Roblox seems to run as administrator and the calculator does not: its keys and clicks may not reach the calculator");
            }
        }
        // With HDR on, an 8-bit capture clips everything brighter than ordinary content's white
        // (washed-out text the readers cannot read): the capture is taken in 16-bit colour and
        // brought back to ordinary brightness (`Readback::set_white`).
        let hdr = mtc_capture::window::display_hdr(hwnd);
        if last_hdr != Some(hdr) {
            match hdr {
                Some((true, nits)) => log::info!("The game's display has HDR on (ordinary content at {nits:.0} nits): captured in 16-bit colour and brought back to ordinary brightness"),
                Some((false, _)) => log::info!("The game's display has HDR off"),
                None => log::info!("The game's display: HDR state unknown"),
            }
            last_hdr = Some(hdr);
        }
        let hdr_white = match hdr {
            Some((true, nits)) => Some(nits / 80.0),
            _ => None,
        };
        let flags = Flags {
            window,
            stop: stop.clone(),
            overlay: overlay.clone(),
            manual,
            mirror,
            follow_tune,
            snapshots: snapshots.clone(),
            v1_log: v1_log.clone(),
            arrow_log: arrow_log.clone(),
            latency: latency.clone(),
            hdr_white,
            roblox_elevated: elevated,
        };
        let format = if hdr_white.is_some() { ColorFormat::Rgba16F } else { ColorFormat::Bgra8 };
        // The picker's owner window and apartment, kept on this thread while the capture runs.
        let mut _held_pick = None;
        let started = if picker {
            if picker_declined == Some(window.as_raw_hwnd() as isize) {
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
            match pick_roblox(&window) {
                Ok(picked) => {
                    log::info!("Capture: the Roblox window picked in the system's picker");
                    let item = PickedWindow { item: picked.item.clone(), window };
                    _held_pick = Some(picked);
                    let settings = Settings::new(item, support.cursor(), support.border(), SecondaryWindowSettings::Default, support.interval(), DirtyRegionSettings::Default, format, flags);
                    Hud::start_free_threaded(settings).map_err(|e| e.to_string())
                }
                Err(why) => {
                    picker_declined = Some(window.as_raw_hwnd() as isize);
                    log::warn!("Capture: the system's picker gave no Roblox window ({why}); asked again when Roblox opens a new window");
                    let report = (!failure_sent).then(|| (window_error.clone(), Some(why)));
                    failure_sent = true;
                    tell_capture_failed(format!("{} · {}", window_error.as_deref().unwrap_or("window capture not used"), mtc_overlay::lang::t("dialog.picker_none")), report, prefs.sharing());
                    continue;
                }
            }
        } else {
            let settings = Settings::new(window, support.cursor(), support.border(), SecondaryWindowSettings::Default, support.interval(), DirtyRegionSettings::Default, format, flags);
            Hud::start_free_threaded(settings).map_err(|e| e.to_string())
        };
        match started {
            Ok(capture) => {
                (failures, told) = (0, false);
                last_error.clear();
                diag::note_capture(if picker { "picker" } else { "window" }, window_error.clone(), None);
                let mut hdr_checked = Instant::now();
                while !capture.is_finished() && !stop.load(Ordering::SeqCst) {
                    report_if_asked(true, "Capturing the Roblox window, but no frame was processed within 3 s (minimised, or the capture delivers nothing)");
                    // HDR turned on or off, or the window moved to a display where it differs:
                    // the capture starts again in the other colour format.
                    if hdr_checked.elapsed() >= HDR_CHECK_INTERVAL {
                        hdr_checked = Instant::now();
                        let now = mtc_capture::window::display_hdr(hwnd);
                        if now.is_some_and(|n| n.0) != hdr.is_some_and(|h| h.0) {
                            log::info!("HDR {} on the game's display: the capture starts again", if now.is_some_and(|n| n.0) { "came on" } else { "went off" });
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                if let Err(error) = capture.stop() {
                    log::warn!("The capture ended with an error: {error}");
                    if !stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
            }
            Err(error) => {
                if error != last_error {
                    log::warn!("Capture failed to start: {error} (tried again every 2 s)");
                    last_error.clone_from(&error);
                }
                failures += 1;
                report_if_asked(false, &format!("The capture of the Roblox window fails to start: {error}"));
                // Naming the window keeps failing: the player picks it instead (the picker's own
                // failures go on to the message below).
                if !picker && failures >= CAPTURE_FAILURES_TOLD && error.contains("GraphicsCaptureItem") {
                    window_error = Some(mtc_capture::window::capture_item_error(window.as_raw_hwnd()).unwrap_or_else(|| error.clone()));
                    log::warn!("Capture: the window cannot be named for capture ({}); the player picks it in the system's picker", window_error.as_deref().unwrap_or(""));
                    picker = true;
                    failures = 0;
                    continue;
                }
                if failures >= CAPTURE_FAILURES_TOLD && !told {
                    told = true;
                    let report = (!failure_sent).then(|| (window_error.clone().or_else(|| Some(error.clone())), None));
                    failure_sent = true;
                    tell_capture_failed(error, report, prefs.sharing());
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
    tray.remove();
}

/// Failed starts in a row before the player is told nothing can show (a window still coming up
/// can fail once or twice), or picks the window in the system's picker.
const CAPTURE_FAILURES_TOLD: u32 = 3;
/// Tries at the picker before giving up on it for this window (a wrong window picked).
const PICKER_TRIES: u32 = 3;

/// The Roblox window's capture item as picked in the system's picker, with the window it is (the
/// picked item checked to be it), for the capture thread.
struct PickedWindow {
    item: windows::Graphics::Capture::GraphicsCaptureItem,
    window: Window,
}

impl TryInto<mtc_capture::windows_capture::settings::GraphicsCaptureItemType> for PickedWindow {
    type Error = windows::core::Error;

    fn try_into(self) -> Result<mtc_capture::windows_capture::settings::GraphicsCaptureItemType, Self::Error> {
        Ok(mtc_capture::windows_capture::settings::GraphicsCaptureItemType::Window((self.item, self.window)))
    }
}

/// The Roblox window picked by the player in the system's picker, told first what to pick; or why
/// there is none: the picker closed without a pick, another window picked every time, or the
/// picker's error code.
fn pick_roblox(window: &Window) -> Result<mtc_capture::windows_capture::graphics_capture_picker::PickedGraphicsCaptureItem, String> {
    use mtc_capture::windows_capture::graphics_capture_picker::GraphicsCapturePicker;
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW};
    let title = window.title().unwrap_or_default();
    for attempt in 0..PICKER_TRIES {
        let text = windows::core::HSTRING::from(if attempt == 0 { mtc_overlay::lang::t("dialog.pick_roblox") } else { mtc_overlay::lang::t("dialog.picked_other") });
        unsafe { MessageBoxW(None, windows::core::PCWSTR(text.as_ptr()), windows::core::w!("MTC Calculator"), MB_OK | MB_ICONINFORMATION | MB_TOPMOST | MB_SETFOREGROUND) };
        let picked = match GraphicsCapturePicker::pick_item() {
            Ok(Some(picked)) => picked,
            Ok(None) | Err(mtc_capture::windows_capture::graphics_capture_picker::Error::Canceled) => return Err("closed without a pick".into()),
            Err(mtc_capture::windows_capture::graphics_capture_picker::Error::WindowsError(e)) => return Err(format!("0x{:08X} {}", e.code().0, e.message())),
        };
        let name = picked.item.DisplayName().map(|n| n.to_string()).unwrap_or_default();
        if name == title {
            return Ok(picked);
        }
        // Not its title: it may be any of the player's windows.
        log::info!("Capture: another window picked instead of the Roblox window");
    }
    Err("another window picked each time".into())
}

/// Windows 10 before 1803 has no screen capture a program can use: the player is told and the
/// calculator closes.
const MIN_WINDOWS_BUILD: u32 = 17_134;

/// With Roblox elevated, the panels say input does not come through after this long with the game
/// in front and no key or click: a player in a game presses F, a number key, M or a mouse button
/// well within it, so input that does come through clears the doubt first.
const INPUT_BLOCKED_AFTER: Duration = Duration::from_secs(20);

/// A clicked marker of another member waits this long to be among the targets.
const PENDING_SELECT_MAX: Duration = Duration::from_secs(5);

/// How often a running capture checks whether the game display's HDR state changed.
const HDR_CHECK_INTERVAL: Duration = Duration::from_secs(2);

/// Which capture options this Windows lets the calculator change. Turning the yellow capture
/// border off came with Windows 10 2104 and Windows 11, leaving the cursor out with Windows 10
/// 2004, a minimum frame interval with Windows 11 24H2. Asking for one the system lacks fails the
/// whole capture, so each is asked for only where it exists; elsewhere the system default stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CaptureSupport {
    cursor: bool,
    border: bool,
    interval: bool,
}

impl CaptureSupport {
    /// What this system supports. `--capture-defaults` (development) acts as a system with none
    /// of it.
    fn query() -> Self {
        use windows_capture::graphics_capture_api::GraphicsCaptureApi as Api;
        if std::env::args().any(|a| a == "--capture-defaults") {
            return Self { cursor: false, border: false, interval: false };
        }
        Self {
            cursor: Api::is_cursor_settings_supported().unwrap_or(false),
            border: Api::is_border_settings_supported().unwrap_or(false),
            interval: Api::is_minimum_update_interval_supported().unwrap_or(false),
        }
    }

    fn cursor(self) -> CursorCaptureSettings {
        if self.cursor { CursorCaptureSettings::WithoutCursor } else { CursorCaptureSettings::Default }
    }

    fn border(self) -> DrawBorderSettings {
        if self.border { DrawBorderSettings::WithoutBorder } else { DrawBorderSettings::Default }
    }

    /// Without the interval option frames come at most one per composition, capped near 60 a
    /// second.
    fn interval(self) -> MinimumUpdateIntervalSettings {
        if self.interval { MinimumUpdateIntervalSettings::Custom(CAPTURE_INTERVAL) } else { MinimumUpdateIntervalSettings::Default }
    }

    /// What the player sees of the defaults this system keeps.
    fn defaults_kept(self) -> Vec<&'static str> {
        [
            (self.border, "a yellow border round the game window"),
            (self.cursor, "the cursor in the captured picture"),
            (self.interval, "at most about 60 frames a second"),
        ]
        .into_iter()
        .filter(|(supported, _)| !supported)
        .map(|(_, kept)| kept)
        .collect()
    }
}

/// Tells the player that nothing can show in the game: the capture keeps failing to start. With
/// `report` (the error codes naming the window and from the picker; once a run), the capture
/// failure record is sent: asked for in the message, or sent with statistics already shared, which
/// cover it. The main statistics stay as they are either way. On its own thread, so the calculator
/// keeps trying meanwhile.
fn tell_capture_failed(error: String, report: Option<(Option<String>, Option<String>)>, sharing: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONWARNING, MB_OK, MB_YESNO, MessageBoxW};
    std::thread::spawn(move || {
        let mut text = mtc_overlay::lang::tf("dialog.capture_failed", &[&error]);
        let ask = report.is_some() && !sharing;
        if ask {
            text.push_str("\n\n");
            text.push_str(&mtc_overlay::lang::t("dialog.capture_failed_send"));
        }
        let text = windows::core::HSTRING::from(text);
        let style = if ask { MB_YESNO } else { MB_OK };
        let answer = unsafe { MessageBoxW(None, windows::core::PCWSTR(text.as_ptr()), windows::core::w!("MTC Calculator"), style | MB_ICONWARNING) };
        if let Some((window_error, picker_error)) = report {
            if !ask || answer == IDYES {
                diag::send_capture_failure(window_error, picker_error);
            } else {
                log::info!("Statistics: the player chose not to send the capture failure record");
            }
        }
    });
}

/// Whether another copy of the calculator is running (two would draw over each other); that one
/// is pointed to.
fn already_running() -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    // Held until the process ends.
    let Ok(_mutex) = (unsafe { CreateMutexW(None, true, windows::core::w!(r"Local\MTCCalculator")) }) else { return false };
    if unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
        return false;
    }
    let text = windows::core::HSTRING::from(mtc_overlay::lang::t("dialog.already_running"));
    unsafe { MessageBoxW(None, windows::core::PCWSTR(text.as_ptr()), windows::core::w!("MTC Calculator"), MB_OK | MB_ICONINFORMATION) };
    true
}

#[cfg(test)]
mod report_tests {
    /// A problem report's log carries the user's folders as their variables.
    #[test]
    fn report_paths_carry_no_user_name() {
        let Ok(local) = std::env::var("LOCALAPPDATA") else { return };
        let line = format!("Log file: {local}\\MTC Calculator\\logs\\hud.log");
        let scrubbed = super::scrub_paths(&line);
        assert_eq!(scrubbed, "Log file: %LOCALAPPDATA%\\MTC Calculator\\logs\\hud.log");
    }

    /// A report asked for from the notification area: the main loop makes it at once with no
    /// capture running, and leaves it to the frame loop for a while when one runs.
    #[test]
    fn an_asked_report_goes_to_the_frame_loop_first() {
        use std::sync::atomic::Ordering;
        super::ask_report(true);
        assert!(super::REPORT_SHOTS.load(Ordering::SeqCst), "asked with screenshots");
        assert!(!super::take_asked_report(true), "a capture runs: the frame loop's first");
        assert!(super::take_asked_report(false), "no capture: at once");
        assert!(!super::take_asked_report(false), "taken once");
        super::REPORT_ASKED.store(super::unix_ms() - super::REPORT_FRAME_WAIT_MS - 1, Ordering::SeqCst);
        assert!(super::take_asked_report(true), "no frame took it in time");
    }

    /// A report made with no frame: the summary with the reason, zipped beside its folder.
    #[test]
    fn a_report_without_a_frame_is_one_zip() {
        let base = std::env::temp_dir().join(format!("mtc-report-test-{}", std::process::id()));
        let zip = super::report_without_frame(&base, "No Roblox window found").expect("report");
        let bytes = std::fs::read(&zip).expect("zip");
        let folder = zip.with_extension("");
        let summary = std::fs::read_to_string(folder.join("report.txt")).expect("summary");
        let _ = std::fs::remove_dir_all(&base);
        assert!(summary.contains("No Roblox window found") && summary.contains(env!("CARGO_PKG_VERSION")));
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        assert!(bytes.windows(10).any(|w| w == b"report.txt"));
    }
}

#[cfg(test)]
mod v1_log_tests {
    use mtc_input::MouseButton::{Left, Middle, Right};

    /// The right and the middle button are told apart in the V1 log.
    #[test]
    fn each_button_has_its_own_name() {
        let names: Vec<&str> = [Left, Right, Middle].into_iter().flat_map(|b| [super::v1_log_button(b, true), super::v1_log_button(b, false)]).collect();
        assert_eq!(names, ["left_down", "left_up", "right_down", "right_up", "middle_down", "middle_up"]);
    }
}

#[cfg(test)]
mod capture_support_tests {
    use super::*;

    /// A system without the border and interval options gets their defaults, and the log says so;
    /// one with every option gets none.
    #[test]
    fn an_old_system_keeps_its_defaults() {
        let old = CaptureSupport { cursor: true, border: false, interval: false };
        assert_eq!(old.cursor(), CursorCaptureSettings::WithoutCursor);
        assert_eq!(old.border(), DrawBorderSettings::Default);
        assert_eq!(old.interval(), MinimumUpdateIntervalSettings::Default);
        assert_eq!(old.defaults_kept(), ["a yellow border round the game window", "at most about 60 frames a second"]);
        let new = CaptureSupport { cursor: true, border: true, interval: true };
        assert_eq!(new.border(), DrawBorderSettings::WithoutBorder);
        assert_eq!(new.interval(), MinimumUpdateIntervalSettings::Custom(CAPTURE_INTERVAL));
        assert!(new.defaults_kept().is_empty());
    }
}

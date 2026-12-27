//! Loading pipeline: the loading menu, the countdown and the loaded slot, and which shell is
//! loaded.
//!
//! One read-back region covers the cards in all three layouts, the countdown bar, both bars and
//! the weapon labels; it is read at most every `READ_INTERVAL_MS`. Card text (shell name, VEL)
//! costs ~15 ms per menu, so it is read when the cards appear or a card's charge changes, at most
//! every `TEXT_INTERVAL_MS`; each slot keeps its name and velocity with the charge they were read
//! at. When a slot is loaded its shell is looked up in the ammunition data from the weapon label,
//! the slot's name and the loaded charge. The shell of the newest loading (from its start, when
//! the slot is known) is the current shell for the firing solution.

use std::path::PathBuf;

use mtc_ammo::{AmmoData, ChargeLevel, Shell, same_ballistics, stand_in};
use mtc_overlay::{MenuItem, MenuPick, PanelMenu};
use mtc_vision::FrameView;
use mtc_vision::layout::Screen;
use mtc_vision::bar::{BarLayout, BarReader};
use mtc_vision::loading::{CardCharge, Charge, CountdownBox, CountdownKey, COUNTDOWN_BOX, Menu, MenuSeat, ShellIcons, countdown_key, countdown_progress_in, countdown_shown_in, gunner_bar_bags, gunner_bar_highlight, gunner_bar_key_card, gunner_bar_keyed_bags, gunner_strip_highlight, read_card_texts_among, read_loader_bar, read_menu, read_weapon_box_among_on_screen, read_weapon_column_among_on_screen, read_weapon_label_among_on_screen, weapon_box};

/// Readout label jitter (reference px) tolerated when matching the collapsed bar on V1 to the
/// open bar last seen on V3 (another vehicle's bar shifts the label by half a cell pitch, 55 px).
const OPEN_BAR_LABEL_SLACK: i32 = 4;
/// The loader layout counts as on screen this long after it was last seen (ms): three reads.
const LOADER_SEEN_MS: u64 = 600;
use mtc_vision::loading_state::{Loaded, LoadingEvent, LoadingFrame, LoadingTracker, SlotCharge};
use mtc_vision::count::CountReader;
use mtc_vision::text::TextReader;

const READ_INTERVAL_MS: u64 = 200;
/// The game's "Action bar color" (`ui_color`) is measured on the open bar at most this often, and
/// taken when so many readings in a row agree, each channel within `COLOR_SAME`.
const COLOR_READ_MS: u64 = 2_000;
const COLOR_SIGHTINGS: usize = 3;
const COLOR_SAME: u8 = 16;
/// The gunner's bar or menu seen within this counts as the gunner still in the seat (five reads:
/// a game notice or the menu covers the bar for a moment).
const GUNNER_SEEN_MS: u64 = 1_000;
/// A press of F (the fire key) is matched to a shot the screen shows within this long (ms): the
/// slot can read lit for 0.8–1.4 s after the shot (Centurion AVRE; 0.65 s now and then on the
/// 2S33).
const FIRE_CONFIRM_MS: u64 = 1_500;
/// After a press the slot, the menu and the countdown are probed on every frame this long (ms),
/// the rest of the loading UI only at its usual interval: the game shows a shot 70–190 ms after
/// its press.
const PROBE_MS: u64 = 400;
/// The screen shows a shot at least and (lag aside) at most this long (ms) after its press: a
/// key's effect shows 45 ms after it (median of 146 presses), a shot 70–190 ms after (three
/// recorded at 20 frames a second).
const SHOWN_AFTER_MS: (u64, u64) = (30, 150);
/// A number key's loading shows its countdown at most this long (ms) after the key: 140–190 ms over
/// four recorded loadings (the first reading taken for it can be a frame of the bars changing over,
/// before its countdown shows).
const LOAD_SHOWN_WITHIN_MS: u64 = 400;
/// After a shot, a countdown run up this far (0–1) from its lowest reading since, which was below
/// `RELOAD_FROM`, is the next shell's loading: the completed countdown reads full and its run-out
/// bar empty, neither runs.
const RELOAD_RUN: f64 = 0.1;
const RELOAD_FROM: f64 = 0.5;
/// The menu read this long (ms) with no countdown is settled: its card reads tell the text size
/// (it fades in over 0.3 s at a shot and out over 0.5 s as a loading starts).
const SETTLED_MENU_MS: u64 = 400;
/// A press with the countdown short of this (0–1) does nothing: the gun fires from a moment
/// before the countdown shows it done (0.1–0.3 s by eye), not seconds before.
const EARLY_PROGRESS: f64 = 0.8;
/// A press made with V1 or V2 open waits for the screen until `FIRE_CONFIRM_MS` after the view is
/// back on V3 (the loading menu shows only there), at most this long (ms): the X then confirms it
/// (`take_unconfirmed`).
const AWAY_PENDING_MAX_MS: u64 = 20_000;
/// A press waiting for V3 has this deadline until the view comes back.
const PENDING: u64 = u64::MAX;
/// The game shows the menu only on V3 (3019 recorded frames) and fades it back in after V1 or V2:
/// it read 196–259 ms after the view came back (three switches measured). The menu cannot change
/// meanwhile (no loading on V1; an open menu means nothing is loading), so the one shown when the
/// view left V3 stands in from the first frame back, for this long (ms) or until the menu reads,
/// with the region read every frame meanwhile. Otherwise the menu's charge marks would vanish and
/// reappear a beat late when V1 is toggled with M.
const BACK_ON_V3_MS: u64 = 500;
/// A menu kept as M was pressed stays kept through this long (ms) to the view's change.
const KEPT_FROM_KEY_MS: u64 = 1_000;
const TEXT_INTERVAL_MS: u64 = 1_000;
/// The weapon label is read this often (ms), whatever else shows: a new vehicle (another gun)
/// shows in its label first, often without a menu or a readout (third person).
const WEAPON_RECHECK_MS: u64 = 2_000;
/// The label is looked for this often (ms) while no weapon is decided.
const WEAPON_SEARCH_MS: u64 = 500;
/// Another weapon's label read this many times in a row is another weapon.
const LABEL_SWITCH_READS: u32 = 2;
/// Weapon names read as no weapon's label at all (not "<calibre> mm <name>") before the log says
/// so once, while no weapon was ever decided this run.
const UNREADABLE_LABELS_LOGGED: u32 = 10;

/// Counts a weapon name read that is not shaped like one and logs once when they keep coming with
/// no weapon decided. Only logged: the reading fails for our own reasons (a size the glyphs don't
/// fit) as well as for a font pack or translation, and the two can't be told apart here.
fn note_unreadable_label(label: &str, weapon_known: bool) {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    static COUNT: AtomicU32 = AtomicU32::new(0);
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if weapon_known || shaped_like_weapon_label(label) {
        return;
    }
    if COUNT.fetch_add(1, Ordering::Relaxed) + 1 < UNREADABLE_LABELS_LOGGED || LOGGED.swap(true, Ordering::Relaxed) {
        return;
    }
    log::warn!("The weapon name keeps reading as no weapon's name (last \"{label}\"), and no weapon was recognised this run");
}

/// Whether `label` looks like a weapon name: a calibre in mm, then a name ("155 mm M185" or
/// "227mm M269").
fn shaped_like_weapon_label(label: &str) -> bool {
    let mut words = label.split_whitespace();
    let Some(first) = words.next() else { return false };
    let is_cal = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.') && s.chars().any(|c| c.is_ascii_digit());
    let has_model = |w: Option<&str>| w.is_some_and(|m| m.chars().any(char::is_alphanumeric));
    if let Some(cal) = first.strip_suffix("mm") {
        return is_cal(cal) && has_model(words.next());
    }
    is_cal(first) && words.next() == Some("mm") && has_model(words.next())
}

/// Whether `label` either names a weapon in the ammunition data or has a weapon-label shape.
/// Game notice pills read through the weapon box produce arbitrary words that match neither.
fn looks_like_weapon(ammo: &AmmoData, label: &str) -> bool {
    shaped_like_weapon_label(label)
        || ammo.weapon_for_label(label).is_some()
        || ammo.weapon_for_menu(label, &[], 0).is_some()
        || !ammo.label_weapons(label).is_empty()
}
/// Guns on a page of the gun list.
const GUNS_PER_PAGE: usize = 6;

/// A page of the shell list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListPage {
    /// The gun's shells.
    Shells,
    /// The guns from this one on (the calibre the label read first).
    Guns(usize),
}

/// A charge's name without " Charge" ("Medium").
fn charge_word(c: ChargeLevel) -> &'static str {
    c.word().trim_end_matches(" Charge")
}

/// A hidden countdown counts as run out this long (ms) after its predicted end.
const RAN_OUT_MARGIN_MS: u64 = 500;
/// A new loaded slot or charge on the gunner's bar is taken after this many reads in a row.
const BAR_SWITCH_READS: u32 = 2;
/// A slot shown loaded this long (ms) with the weapon still not known counts as a failure to read,
/// kept for the problem report: a name covered for a moment on boarding is not one.
const GUNLESS_MS: u64 = 10_000;
/// The count is right-aligned: a reading whose units digit sits this share of a digit's spacing
/// or more off the settled one's lost a digit (10 read as 1, its 0 missed). Read so this many
/// times in a row it is taken as the count instead (the settled one was the misread), with no
/// rounds.
const UNITS_SLACK: f32 = 0.5;
const COUNT_RETAKE_READS: u32 = 3;
/// A pod's slot is watched this long (ms) after another slot lights: an emptied pod's last round
/// shows only as its count turning 0 while the game moves to the next slot.
const EMPTY_WATCH_MS: u64 = 3_000;
/// A pod's count dropping more than this between two reads is a misread, not rounds fired; and
/// between reads close together (`COUNT_GAP_MS`), more than one round and this many a second (the
/// fastest seen is a BM-21's ripple, about 2 a second; a digit lost to the count's rolling
/// animation or to the shell icon, 32 read as 3 or 14 as 4, drops ten or more at once).
const MAX_COUNT_DROP: u32 = 60;
const MAX_ROUNDS_PER_S: f64 = 3.0;
/// Rounds of a drop with no F press of their own are timed between the two reads when these are at
/// most this far apart (ms); after a longer spell out of sight (the full map) only a window is
/// known. An F press this long before that spell may still be held (a held F fires on its own).
const COUNT_GAP_MS: u64 = 2_000;
const HELD_FIRE_MS: u64 = 60_000;
/// The bar showing no lit slot this many reads in a row, over at least a read interval, after a
/// loading: fired.
const FIRED_READS: u32 = 2;
/// The slot read lit for longer than this (ms) counts as a shell loaded: sitting down in the seat
/// shows the slot of the shell picked for a moment before the menu or the loading takes over,
/// while a loaded gun is laid for seconds before it fires.
const ARM_LIT_MS: u64 = 1_500;

/// An F press waiting for the screen: when (ms), until when it may be matched (`PENDING` while V1
/// or V2 is open), and whether the gun could not fire then: the countdown well short of its end
/// (`EARLY_PROGRESS`). Such a press is not probed for, not reported unconfirmed, and is a shot's
/// press only when no other fits. (Not the menu up: it pops up as the gunner sits down, loaded or
/// not. Not the wait for the next shell after a shot: a shell loaded from the loader seat can go
/// unseen. Presses in both were shots their X recorded afterwards.)
#[derive(Clone, Copy, Debug)]
struct Press {
    at: u64,
    until: u64,
    cannot_fire: bool,
}

/// What the gunner's bar shows loaded: the slot and its charge, and the type of shell its icon
/// stands for (`None` when not read).
#[derive(Clone, Copy, Debug, PartialEq)]
struct BarShell {
    loaded: Loaded,
    kind: Option<&'static str>,
}

/// A slot's text as last read, with the charge shown then.
struct CardRead {
    name: String,
    velocity: Option<u32>,
    charge: SlotCharge,
    /// The name matched a shell the weapon has (not read glyph by glyph).
    matched: bool,
    /// The shell type of the card's icon (`None` when unread or unneeded).
    icon_kind: Option<&'static str>,
}

/// The shell being loaded or loaded last, resolved in the ammunition data.
#[derive(Clone, Debug, PartialEq)]
pub struct ShellPick {
    pub weapon: String,
    pub slot: usize,
    /// Representative shell standing for shells that fly alike (`mtc_ammo::stand_in`); when
    /// `ambiguous_kind` is set, every variant in `candidates` shares this shell's trajectory.
    pub shell: Shell,
    /// The same shell at each of its charges, Low to High (just `shell` without charges).
    pub family: Vec<Shell>,
    /// The shell was picked by hand (the shell list), not read.
    pub by_hand: bool,
    /// The loaded charge is known: read for this loading or picked by hand. Otherwise `shell` is
    /// the family's member at the charge last seen, standing in for the family.
    pub charge_known: bool,
    /// The charge was picked by hand for this shot.
    pub charge_by_hand: bool,
    /// Several shells with the same trajectory but different types (such as time-fuze and
    /// proximity-fuze variants) still fit: the trajectory is known, the exact type is not.
    pub ambiguous_kind: bool,
    /// Base names of the fitting variants when `ambiguous_kind` is set (empty when one shell type
    /// is decided).
    pub candidates: Vec<String>,
    /// Where the shell came from: "card" (its loading card), "data" (the only shell flying so at
    /// the charge), "bar" (the ammo bar's icon), "hand" (picked in the shell list); `None` when
    /// the read it was taken from did not say.
    pub source: Option<&'static str>,
}

impl ShellPick {
    /// The loaded charge, when known.
    pub fn loaded_charge(&self) -> Option<ChargeLevel> {
        self.shell.charge().filter(|_| self.charge_known)
    }

    /// Shell label for the HUD and menus: the shell's base name when one type is decided, or a
    /// compact list of fitting variants when fuze/type remains ambiguous.
    pub fn display_name(&self) -> String {
        if !self.ambiguous_kind || self.candidates.len() < 2 {
            self.shell.base_name()
        } else {
            format_ambiguous_names(&self.candidates)
        }
    }

    /// Full shell name for logs and shot records (with charge when known), never claiming a single
    /// fuze variant when `ambiguous_kind` is set.
    pub fn log_name(&self) -> String {
        if !self.ambiguous_kind || self.candidates.len() < 2 {
            if self.charge_known { self.shell.name.clone() } else { self.shell.base_name() }
        } else {
            let base = self.display_name();
            match self.loaded_charge() {
                Some(c) => format!("{base} ({})", charge_word(c)),
                None => base,
            }
        }
    }

    /// The shell's type when decided (`None` while several shell types still fit).
    pub fn known_kind(&self) -> Option<&str> {
        (!self.ambiguous_kind).then_some(self.shell.kind.as_str())
    }
}

/// Joins variant names compactly: shares a common leading word prefix when every variant extends
/// it (`["M107 VT", "M107 PF"]` -> `"M107 VT/PF"`), else `"A / B"`.
fn format_ambiguous_names(names: &[String]) -> String {
    let words: Vec<Vec<&str>> = names.iter().map(|n| n.split_whitespace().collect()).collect();
    let min_len = words.iter().map(Vec::len).min().unwrap_or(0);
    let mut prefix = 0;
    while prefix + 1 < min_len {
        let w = words[0][prefix];
        if words.iter().all(|v| v[prefix] == w) {
            prefix += 1;
        } else {
            break;
        }
    }
    if prefix > 0 {
        let head = words[0][..prefix].join(" ");
        let tails: Vec<String> = words.iter().map(|v| v[prefix..].join(" ")).collect();
        format!("{head} {}", tails.join("/"))
    } else {
        names.join(" / ")
    }
}

/// Distinct base names of `candidates` when they span more than one shell type; empty otherwise.
fn ambiguous_variants(candidates: &[&Shell]) -> Vec<String> {
    let Some(first) = candidates.first() else { return Vec::new() };
    if candidates.iter().all(|s| s.kind == first.kind) {
        return Vec::new();
    }
    let mut names = Vec::new();
    for s in candidates {
        let base = s.base_name();
        if !names.contains(&base) {
            names.push(base);
        }
    }
    names
}

pub struct LoadingPipeline {
    /// Cycles and calls of the costly steps since the frame loop last took them: card texts, the
    /// weapon name, deciding the weapon.
    pub cost: [(u64, u32); 3],
    /// A loading's charge or shell was not read (`take_failure`).
    failed: bool,
    /// Since when the bar has shown a slot loaded with the weapon not known (`GUNLESS_MS`), and
    /// whether that was marked as a failure in this run.
    gunless_since: Option<u64>,
    gunless_kept: bool,
    /// The "Action bar color" in use when not the default (`ui_color`), the readings of another one
    /// that agree so far, when it was last read, and whether it changed since `take_action_color`.
    action_color: Option<[u8; 3]>,
    color_sightings: Vec<[u8; 3]>,
    color_read_ms: Option<u64>,
    color_changed: bool,
    bar: BarReader,
    reader: TextReader,
    /// Another display configuration than the reference is on screen (`set_reader`).
    elsewhere: bool,
    /// The countdown bar for the configuration on screen (`UiLayout::countdown_box`), whether it has
    /// been seen there yet, and whether the bar showing is ammo moved between racks rather than a
    /// loading (its X key hides as it finishes, so it is kept until the bar is gone).
    countdown_box: CountdownBox,
    countdown_seen: bool,
    moving_ammo: bool,
    tracker: LoadingTracker,
    ammo: Option<AmmoData>,
    /// The labels the data's weapons show (`AmmoData::label_texts`): what the gunner's weapon box
    /// is compared with whole before it is read glyph by glyph.
    labels: Vec<String>,
    /// On a first start without the data: what a background retry downloaded, taken on the next
    /// read (`retry_ammo_data`).
    ammo_arrived: std::sync::Arc<std::sync::Mutex<Option<AmmoData>>>,
    /// Weapon (data name) and when its label was last read.
    weapon: Option<String>,
    last_weapon_read: Option<u64>,
    cards: Vec<Option<CardRead>>,
    layout: Option<(MenuSeat, usize)>,
    /// The last full read (ms); between full reads after a press only the slot, the menu and the
    /// countdown are probed.
    last_full_read: Option<u64>,
    /// The countdown's progress at the last read that showed it (ms, 0–1).
    last_progress: Option<(u64, f64)>,
    /// A loading started before its slot showed: the slot is taken when it does.
    slot_pending: bool,
    /// The view came back to V3 then (ms): read every frame for `BACK_ON_V3_MS`, until the menu.
    back_on_v3: Option<u64>,
    /// M went down on V3 with the menu open then (ms): the region is read every frame until the
    /// menu is gone, for how soon the game hides it.
    m_on_v3: Option<u64>,
    /// The menu on screen when the view left V3 (and when), and whether it stands in since
    /// coming back.
    menu_on_leave: Option<(Menu, u64)>,
    menu_restored: bool,
    last_text: Option<u64>,
    last_icon: Option<u64>,
    reported_charges: Vec<SlotCharge>,
    /// The weapon label as last read: with the cards it decides the weapon.
    weapon_label: Option<String>,
    /// The label everything weapon-dependent (cards, charges, the loaded shell) belongs to, and
    /// another label being read, with how many reads in a row.
    vehicle_label: Option<String>,
    label_change: Option<(String, u32)>,
    /// The gunner's bar as last applied: the highlighted (loaded) slot, the charge its capsule
    /// shows and the shell type its icon shows. A teammate's loading shows only here: the gunner
    /// sees no menu, and the bar's slot order differs from the menu's.
    bar_loaded: Option<BarShell>,
    /// A different bar reading and how many reads in a row it held (applied at `BAR_SWITCH_READS`).
    bar_pending: Option<(BarShell, u32)>,
    /// A loading just ended with the charge the menu showed: the bar, read again, has the last
    /// word on the charge (the menu read can be stale; the bar's capsule is what is loaded).
    bar_check: bool,
    icons: ShellIcons,
    /// The current loading's countdown went out of view and its predicted end has passed.
    ran_out: bool,
    /// The loaded shell was fired: the bar's lit slot went dark, open or collapsed (the game
    /// lights the slot from the loading's start until the shot; a rocket pod's until its last
    /// rocket). Cleared by the next loading or a lit slot. And how many reads in a row showed no
    /// lit slot.
    fired: bool,
    fired_reads: u32,
    /// The last read with the slot lit and the first read since that showed it dark or showed the
    /// menu (ms): the shot's press came before the latter (`timed_by_key`). And the first of the
    /// dark reads counted for `FIRED_READS`.
    last_lit_ms: Option<u64>,
    unlit_since: Option<u64>,
    /// The last spell of the slot not lit that ended with it lit again: the last lit read before
    /// it, its first read and the lit read that ended it (ms). A loading keyed in at once is taken
    /// as one only a few reads later, when the slot is lit again.
    dark_spell: Option<(u64, u64, u64)>,
    first_dark_ms: Option<u64>,
    /// The gunner's bar showed a lit (loaded) slot since the last shot: loaded as far as the bar
    /// tells, with no menu or countdown on this screen (with a player in the loader seat the
    /// loading menu never pops up; without this no shot was counted in a whole match).
    lit_since_shot: bool,
    /// The loading menu showed on the last read (as read, not a menu kept over a view change).
    menu_was_shown: bool,
    /// A shot was counted and the next shell has not been seen loaded yet: one shot per loading
    /// (the loading right after a shot is that shot's reload, not another).
    awaiting_load: bool,
    /// Since the shot, the reload was seen: its countdown showed, or (with no menu since) the slot
    /// read dark off the full map (a loader reloads out of the gunner's sight: dark until he has).
    reload_seen: bool,
    /// When the slot first read lit in the current run of lit reads.
    lit_run_from: Option<u64>,
    /// F presses the screen has not matched to a shot yet, each matched until `FIRE_CONFIRM_MS`
    /// after it, or after the view is back on V3 for a press made on V1 or V2 (`PENDING` until
    /// then; the menu shows only once the map closes, so shots fired on V1 went unrecorded
    /// otherwise). Presses while the gun is loading do nothing, the first after it can fire does.
    fire_keys: Vec<Press>,
    /// Number-key (loading) presses in the last `FIRE_CONFIRM_MS` (ms).
    load_keys: Vec<u64>,
    /// V1 or V2 is open (between `left_v3` and `back_on_v3`).
    away: bool,
    /// Presses the screen did not confirm with the gun loaded (ms): shots if their X shows where
    /// they would land (`take_unconfirmed`, the shot log).
    unconfirmed: Vec<u64>,
    /// Key presses come through (the input thread runs, or the replayed recording logged keys):
    /// a screen change with no F press before it is no shot (a seat or vehicle change).
    keys_live: bool,
    /// A shot not yet taken by the shot log: between these reads (ms).
    shot: Option<(u64, u64)>,
    /// A weapon that loads a pod or belt at once (`Shell::salvo`) fires a round each time the count
    /// under its lit slot drops: the count as settled (slot, value, the last read that showed it),
    /// another value read once (slot, value, when), and the rounds so told not yet taken (between
    /// these reads, or at their F press).
    counts: CountReader,
    /// The count as settled: slot, value, the last read that showed it (ms) and where its units
    /// digit sits (px in the count's area).
    count: Option<(usize, u32, u64, f32)>,
    /// The F presses of the last `HELD_FIRE_MS` (ms), whether or not a shot took them.
    recent_fire_keys: std::collections::VecDeque<u64>,
    /// The bar the count was read on: another (another vehicle, its label not read again yet)
    /// starts the count over.
    count_bar: Option<BarLayout>,
    /// The gunner's bar the weapon in use was first seen with: another bar is another weapon's
    /// (another vehicle or weapon while a notice covers the label), so the weapon goes.
    weapon_bar: Option<BarLayout>,
    /// When another slot lit while a pod's slot was counted (`EMPTY_WATCH_MS`).
    count_left: Option<u64>,
    /// Another reading: slot, value, its first read (ms), its units digit, and how many reads in a
    /// row showed it.
    count_new: Option<(usize, u32, u64, f32, u32)>,
    rounds: std::collections::VecDeque<(u64, u64)>,
    /// The last shot was timed by an F press (not between screen reads).
    shot_keyed: bool,
    /// The latest time the last shot recorded may have been fired (ms).
    last_shot_ms: Option<u64>,
    /// The last card read against a known weapon's shells: (cards shown, cards read), not yet taken
    /// for health telemetry. Only of a menu up for `SETTLED_MENU_MS` with no countdown.
    text_health: Option<(usize, usize)>,
    /// When the menu on screen was first read (ms).
    menu_since: Option<u64>,
    /// Where the current shell came from: "card" (its card's name), "data" (the only shell flying
    /// so at the charge), "bar" (the ammo bar's icon).
    shell_source: Option<&'static str>,
    /// The lowest countdown reading since the last shot: a countdown running up from it is the
    /// next shell's loading.
    reload_low: Option<f64>,
    /// The open bar's layout as last read, with the readout label x it was read at: the bar
    /// collapsed under the full map keeps its columns.
    open_bar: Option<(i32, BarLayout)>,
    /// The client x the region read back reaches to while the weapon box is looked for in its
    /// column right of the bar (the game's "Weapon selection layout" at Vertical): set when the box
    /// above the bar is not there with the bar found, dropped when it is.
    column_right: Option<i32>,
    /// The region is read back as far as the column beside any bar (`look_wider`).
    wider: bool,
    /// The bar folded to its headers outside the full map, as under it (the game's "Keep action bar
    /// expanded while loading" off with the menu up, or the bar collapsed with its button): the
    /// weapon box stands `FULL_MAP_WEAPON_SHIFT` lower and the cells are the strip under it, read
    /// where the readout puts them; their bodies (icon, bags, count) are not shown.
    folded: bool,
    /// What the log last said of the bar: folded, the weapon box in its column.
    said: (bool, bool),
    /// The last menu read: cards counted, the weapon's shell slots known, cards kept after the
    /// check (`checked_menu`).
    recount: Option<(usize, Option<usize>, Option<usize>)>,
    /// Per slot, the last charge selected on screen. The menu fades out for about half a second
    /// when a loading key is pressed, and a fading charge column reads as none; a card with
    /// charges always shows one, so a slot that has shown one keeps it.
    last_selected: Vec<Option<SlotCharge>>,
    current: Option<ShellPick>,
    /// Slots of the loader's menu or simplified bar, and when it was last seen.
    loader: Option<(usize, u64)>,
    /// The card menu in the latest read and when it was read (`None` once a read misses it).
    menu: Option<(Menu, u64)>,
    /// The weapon label names an artillery weapon (tank guns get no HUD).
    artillery: bool,
    /// When the gunner's bar (its header, at the readout's place) or the gunner's loading menu was
    /// last seen.
    gunner_seen: Option<u64>,
    /// The HUD holds the gunner's panel through a readout dropout: the weapon's label is read at
    /// every read too, and one naming another weapon (the vehicle's machine gun, another vehicle)
    /// ends it at once. (The label shows at other seats too, so it does not tell the seat.)
    label_watch: bool,
    label_other: bool,
    /// A different loader slot count seen, and in how many reads in a row: the panel's place
    /// changes only when it holds (a vehicle interior behind the bar can flicker the count).
    loader_pending: Option<(usize, u32)>,
    /// Per slot, the last menu read did not show its charge (the charge column and the bag
    /// capsule unread): the slot's charge is the one remembered from before, which may have
    /// changed since.
    charge_unread: Vec<bool>,
    /// The slot last seen loading or loaded, its charge as read, and whether that charge was read
    /// for this loading.
    loaded_at: Option<(Loaded, bool)>,
    /// Shells picked by hand per slot (names without the charge): that slot holds it from now on
    /// whatever is read, until Auto or another weapon.
    manual: Vec<Option<String>>,
    /// Picked with no slot seen loading yet: the next slot loaded takes it.
    manual_next: Option<String>,
    /// This shot's charge picked by hand, with the slot it was picked for; until the next loading.
    manual_charge: Option<(Option<usize>, ChargeLevel)>,
    /// The gun was picked by hand: the label read does not change it (another label does).
    weapon_by_hand: bool,
    /// The current shell with the player's picks over what was read (`apply_manual`).
    chosen: Option<ShellPick>,
}

/// The weapon's label as read while watched (`label_watch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WatchedLabel {
    /// The current weapon's.
    Current,
    /// Another weapon's (the vehicle's machine gun, another vehicle).
    Other,
    /// None read: covered by a game notice, under the loading menu, or not there.
    Unread,
}

/// A new loader slot count is taken after this many reads in a row.
const LOADER_SWITCH_READS: u32 = 2;

/// A card of the menu on screen: where it is, whether its charge rows show, and its shell at
/// each charge (Low to High; empty while the shell is not known).
#[derive(Clone, Debug)]
pub struct MenuCard {
    pub centre_x: f64,
    pub rows_shown: bool,
    /// The charge family of each kind of shell the card can be (one when its text tells; more
    /// when a cut-short name fits shells that fly apart, e.g. "M107 High..." the HE, VT and PF
    /// M107, whose lifetimes differ at Medium and High).
    pub families: Vec<Vec<Shell>>,
}

/// The ammunition data: `MTC_AMMO_DATA` when set (development); else the copy downloaded from the
/// wiki data service (`mtc_ammo::fetch`), fetched now when there is none (`refresh_wiki_data`
/// keeps it fresh); else, with no network on a first start, the newest development snapshot
/// (`reference/wiki/*/*/shells.json`).
fn ammo_data_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MTC_AMMO_DATA") {
        return Some(PathBuf::from(p));
    }
    let cached = mtc_ammo::fetch::shells_path();
    if cached.is_file() {
        return Some(cached);
    }
    log::info!("Ammunition data: none on this computer, downloading from the wiki data service");
    match mtc_ammo::fetch::download_shells(mtc_maps::system_proxy().as_deref()) {
        Ok(_) => return Some(cached),
        Err(e) => log::warn!("Ammunition data could not be downloaded: {e}"),
    }
    let root = PathBuf::from("reference/wiki");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|service| std::fs::read_dir(service.path()).into_iter().flatten().flatten())
        .map(|dated| dated.path().join("shells.json"))
        .filter(|p| p.is_file())
        .collect();
    found.sort();
    found.pop()
}

/// The artillery weapon table: the one built from the downloaded wiki data, else the one compiled
/// in (a first start, or no network so far). Installed before anything asks whether a weapon is
/// artillery.
fn install_weapon_table() {
    match mtc_ammo::fetch::load_weapons() {
        Some(table) => {
            let count = table.weapons.len();
            if table.install() {
                log::info!("Artillery weapons: wiki data, {count}");
            }
        }
        None => log::info!("Artillery weapons: the built-in table ({}), wiki data downloading in the background", mtc_ammo::WeaponTable::current().weapons.len()),
    }
}

/// Where the ammunition data tried again in the background arrives: one retry per run, shared by
/// every pipeline (a capture started again makes a new one).
fn ammo_retry_slot() -> std::sync::Arc<std::sync::Mutex<Option<AmmoData>>> {
    static SLOT: std::sync::OnceLock<std::sync::Arc<std::sync::Mutex<Option<AmmoData>>>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        retry_ammo_data(slot.clone());
        slot
    })
    .clone()
}

/// The ammunition data not downloaded on a first start, tried again in the background
/// (`retry::delay`) until it comes; handed over through `arrived`.
fn retry_ammo_data(arrived: std::sync::Arc<std::sync::Mutex<Option<AmmoData>>>) {
    std::thread::Builder::new()
        .name("ammo-retry".into())
        .spawn(move || {
            for attempt in 0.. {
                std::thread::sleep(crate::retry::delay(attempt));
                let data = mtc_ammo::fetch::download_shells(mtc_maps::system_proxy().as_deref())
                    .ok()
                    .and_then(|_| std::fs::read_to_string(mtc_ammo::fetch::shells_path()).ok())
                    .and_then(|json| AmmoData::from_json(&json).ok());
                match data {
                    Some(data) => {
                        log::info!("Ammunition data: downloaded on retry {}", attempt + 1);
                        *arrived.lock().expect("ammo slot") = Some(data);
                        return;
                    }
                    None => log::info!("Ammunition data: retry {} failed again, next try in {} s", attempt + 1, crate::retry::delay(attempt + 1).as_secs()),
                }
            }
        })
        .expect("ammo retry thread");
}

/// Refreshes the downloaded wiki data that is missing or a day old, on a thread, once per run:
/// the next start reads it. `shells`: the ammunition data comes from the cache (not
/// `MTC_AMMO_DATA`).
fn refresh_wiki_data(shells: bool) {
    static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if STARTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let shells = shells && mtc_ammo::fetch::stale(&mtc_ammo::fetch::shells_path());
    let weapons = mtc_ammo::fetch::stale(&mtc_ammo::fetch::weapons_path());
    if !shells && !weapons {
        return;
    }
    std::thread::Builder::new().name("wiki-refresh".into()).spawn(move || {
        let proxy = mtc_maps::system_proxy();
        if shells {
            match mtc_ammo::fetch::download_shells(proxy.as_deref()) {
                Ok(true) => log::info!("Ammunition data updated in the background, used from the next start"),
                Ok(false) => {}
                Err(e) => log::warn!("Ammunition data could not be updated ({e}), using the cached copy"),
            }
        }
        if weapons {
            match mtc_ammo::fetch::download_weapons(proxy.as_deref()) {
                Ok(true) => log::info!("Artillery weapons updated in the background, used from the next start"),
                Ok(false) => {}
                Err(e) => log::warn!("Artillery weapons could not be updated ({e}), keeping the current table"),
            }
        }
    }).expect("wiki refresh thread");
}

fn level(charge: SlotCharge) -> Option<ChargeLevel> {
    match charge {
        SlotCharge::Selected(Charge::Low) => Some(ChargeLevel::Low),
        SlotCharge::Selected(Charge::Medium) => Some(ChargeLevel::Medium),
        SlotCharge::Selected(Charge::High) => Some(ChargeLevel::High),
        SlotCharge::None | SlotCharge::Unknown => None,
    }
}

fn charge_name(charge: SlotCharge) -> &'static str {
    match charge {
        SlotCharge::Selected(Charge::Low) => "Low",
        SlotCharge::Selected(Charge::Medium) => "Medium",
        SlotCharge::Selected(Charge::High) => "High",
        SlotCharge::None => "no charge",
        SlotCharge::Unknown => "charge unknown",
    }
}

impl LoadingPipeline {
    pub fn new() -> Self {
        install_weapon_table();
        let ammo = ammo_data_path().and_then(|p| {
            let data = std::fs::read_to_string(&p).ok().and_then(|json| AmmoData::from_json(&json).ok());
            match &data {
                Some(_) => log::info!("Ammunition data: {}", p.display()),
                None => log::info!("Ammunition data unreadable: {}", p.display()),
            }
            data
        });
        let mut ammo_arrived = std::sync::Arc::new(std::sync::Mutex::new(None));
        if ammo.is_none() {
            log::info!("No ammunition data: only slots and charges are reported");
            if std::env::var_os("MTC_AMMO_DATA").is_none() {
                ammo_arrived = ammo_retry_slot();
            }
        }
        refresh_wiki_data(std::env::var_os("MTC_AMMO_DATA").is_none());
        Self {
            bar: BarReader::new(),
            folded: false,
            said: (false, false),
            recount: None,
            counts: CountReader::new(),
            count: None,
            recent_fire_keys: std::collections::VecDeque::new(),
            count_bar: None,
            weapon_bar: None,
            count_left: None,
            count_new: None,
            rounds: std::collections::VecDeque::new(),
            reader: TextReader::new(),
            elsewhere: false,
            countdown_box: COUNTDOWN_BOX,
            countdown_seen: false,
            moving_ammo: false,
            tracker: LoadingTracker::default(),
            labels: ammo.as_ref().map(AmmoData::label_texts).unwrap_or_default(),
            ammo,
            ammo_arrived,
            weapon: None,
            last_weapon_read: None,
            cost: [(0, 0); 3],
            failed: false,
            gunless_since: None,
            gunless_kept: false,
            action_color: None,
            color_sightings: Vec::new(),
            color_read_ms: None,
            color_changed: false,
            cards: Vec::new(),
            layout: None,
            last_full_read: None,
            last_progress: None,
            slot_pending: false,
            back_on_v3: None,
            m_on_v3: None,
            menu_on_leave: None,
            menu_restored: false,
            last_text: None,
            last_icon: None,
            reported_charges: Vec::new(),
            weapon_label: None,
            vehicle_label: None,
            label_change: None,
            bar_loaded: None,
            bar_pending: None,
            bar_check: false,
            icons: ShellIcons::new(),
            ran_out: false,
            fired: false,
            fired_reads: 0,
            last_lit_ms: None,
            unlit_since: None,
            dark_spell: None,
            first_dark_ms: None,
            lit_since_shot: false,
            menu_was_shown: false,
            awaiting_load: false,
            reload_seen: false,
            lit_run_from: None,
            fire_keys: Vec::new(),
            load_keys: Vec::new(),
            away: false,
            unconfirmed: Vec::new(),
            keys_live: false,
            shot: None,
            shot_keyed: false,
            last_shot_ms: None,
            text_health: None,
            menu_since: None,
            shell_source: None,
            reload_low: None,
            open_bar: None,
            column_right: None,
            wider: false,
            last_selected: Vec::new(),
            current: None,
            loader: None,
            menu: None,
            artillery: false,
            gunner_seen: None,
            label_watch: false,
            label_other: false,
            loader_pending: None,
            charge_unread: Vec::new(),
            loaded_at: None,
            manual: Vec::new(),
            manual_next: None,
            manual_charge: None,
            weapon_by_hand: false,
            chosen: None,
        }
    }

    /// The text reader for the display configuration on screen (`ui_text::UiText`).
    pub fn set_reader(&mut self, reader: TextReader, layout: mtc_vision::layout::UiLayout) {
        let elsewhere = !layout.is_reference();
        self.bar = BarReader::with_text(&reader);
        self.counts = CountReader::for_layout(&layout, reader.factor());
        self.reader = reader;
        self.elsewhere = elsewhere;
        self.countdown_seen = false;
        // Card names read with the old templates (another configuration, or the text size before a
        // readout fit) are read again with these.
        self.cards.clear();
        self.last_text = None;
        self.last_icon = None;
    }

    /// The menu read at `now_ms` as one line (development, `--log-cards`): per card the charge
    /// column, the bag count and the name and velocity read.
    pub fn menu_line(&self, now_ms: u64) -> Option<String> {
        let (menu, at) = self.menu.as_ref().filter(|(_, at)| *at == now_ms)?;
        let cards: Vec<String> = menu
            .cards
            .iter()
            .enumerate()
            .map(|(i, card)| {
                let charge = match card.charge {
                    CardCharge::Selected(c) => format!("{c:?}"),
                    CardCharge::None => "none".to_owned(),
                    CardCharge::Hidden => "hidden".to_owned(),
                };
                let read = self.cards.get(i).and_then(Option::as_ref).map_or("-".to_owned(), |c| format!("{} {}", c.name, c.velocity.map_or("-".to_owned(), |v| v.to_string())));
                format!("#{} {charge} bags {} \"{read}\"", i + 1, card.bags)
            })
            .collect();
        Some(format!("{:.1} s {:?} weapon {}: {}", *at as f64 / 1000.0, menu.seat, self.weapon.as_deref().unwrap_or("-"), cards.join(" | ")))
    }

    /// The card menu on screen now (read within two read intervals), with the weapon and each
    /// card's shell family.
    pub fn menu_cards(&self, now_ms: u64) -> Option<(i32, String, Vec<MenuCard>)> {
        let (menu, _) = self.menu.as_ref().filter(|(_, at)| self.artillery && now_ms.saturating_sub(*at) <= 2 * READ_INTERVAL_MS)?;
        let (Some(ammo), Some(weapon)) = (&self.ammo, &self.weapon) else { return None };
        let cards = menu
            .cards
            .iter()
            .enumerate()
            .map(|(slot, card)| {
                let rows_shown = matches!(card.charge, CardCharge::Selected(_));
                let families = if rows_shown {
                    let shown = self.tracker.charges().get(slot).copied().filter(|c| matches!(c, SlotCharge::Selected(_)));
                    let charge = shown.or(self.last_selected.get(slot).copied().flatten()).unwrap_or(SlotCharge::Unknown);
                    // One family per kind (fuze variants of one kind are one family).
                    let mut kinds: Vec<&Shell> = Vec::new();
                    for shell in self.card_shells(Loaded { slot, charge }) {
                        match kinds.iter_mut().find(|k| k.base_name() == shell.base_name()) {
                            Some(k) if shell.name.len() < k.name.len() => *k = shell,
                            Some(_) => {}
                            None => kinds.push(shell),
                        }
                    }
                    kinds.into_iter().map(|shell| ammo.charge_family(weapon, shell).into_iter().cloned().collect()).collect()
                } else {
                    Vec::new()
                };
                MenuCard { centre_x: card.centre_x, rows_shown, families }
            })
            .collect();
        Some((menu.shift, weapon.clone(), cards))
    }

    /// Slot count of the loader seat's menu or bar, while it shows (the panel's place there) and
    /// the weapon is one of the artillery data's: tanks have a menu built the same way (in a tank
    /// match it read as "loaded, no charge" with no weapon recognised).
    pub fn loader_layout(&self, now_ms: u64) -> Option<usize> {
        if !self.artillery {
            return None;
        }
        self.loader.filter(|&(_, t)| now_ms.saturating_sub(t) <= LOADER_SEEN_MS).map(|(n, _)| n)
    }

    /// The weapon's elevation range where it was checked against the readout.
    pub fn elevation_range(&self) -> Option<(f64, f64)> {
        self.weapon.as_deref().and_then(mtc_ammo::elevation_limits)
    }

    /// Reads the weapon's label at every read while on (`label_watch`).
    pub fn watch_label(&mut self, on: bool) {
        self.label_watch = on;
        if !on {
            self.label_other = false;
        }
    }

    /// While watched, the label last read names another weapon than the current one.
    pub fn label_names_other(&self) -> bool {
        self.label_other
    }

    /// What the weapon's label on screen says against the current weapon.
    fn watched_label(&self, view: &FrameView, screen: &Screen, origin: (i32, i32)) -> WatchedLabel {
        let (Some(ammo), Some(current)) = (&self.ammo, self.vehicle_label.as_deref()) else { return WatchedLabel::Unread };
        let Some(label) = read_weapon_label_among_on_screen(view, Some(screen), origin, &self.reader, &self.labels) else { return WatchedLabel::Unread };
        let weapon = ammo.weapon_for_label(&label);
        if mtc_ammo::same_weapon_label(current, &label) || mtc_ammo::cut_off_label(&label, current) || weapon.is_some_and(|w| ammo.weapon_for_label(current) == Some(w)) {
            WatchedLabel::Current
        } else if weapon.is_some() {
            WatchedLabel::Other
        } else {
            WatchedLabel::Unread
        }
    }

    /// The weapon decided names an artillery weapon.
    pub fn is_artillery(&self) -> bool {
        self.artillery
    }

    /// The gunner's bar or loading menu was on screen a moment ago: the player is in the gunner
    /// seat, whether or not the angle readout reads.
    pub fn gunner_seen(&self, now_ms: u64) -> bool {
        self.gunner_seen.is_some_and(|t| now_ms.saturating_sub(t) <= GUNNER_SEEN_MS)
    }

    /// The weapon decided (the data's name).
    pub fn weapon(&self) -> Option<&str> {
        self.weapon.as_deref()
    }

    /// The shell being loaded or loaded last, with the player's picks over what was read.
    pub fn shell(&self) -> Option<&ShellPick> {
        self.chosen.as_ref().or(self.current.as_ref())
    }

    /// A loading is in progress.
    pub fn is_loading(&self) -> bool {
        self.tracker.loading().is_some() && !self.ran_out
    }

    /// A shell was loaded (and no loading started since), or a hidden countdown has run out; and
    /// it has not been fired.
    pub fn is_loaded(&self) -> bool {
        (self.tracker.loaded().is_some() || self.ran_out) && !self.fired
    }

    /// The loaded shell was fired and nothing is loaded yet.
    pub fn is_fired(&self) -> bool {
        self.fired
    }

    /// A shot of a single-shot gun since the last call: the last read with the bar's slot lit and
    /// the first without (ms), the shot between them. Only artillery's: a weapon known not to be
    /// artillery (a tank's gun) is not recorded; one not recognised yet still is.
    /// A loading whose charge or shell was not read since the last call (for the problem report's
    /// pictures of failures).
    pub fn take_failure(&mut self) -> bool {
        std::mem::take(&mut self.failed)
    }

    pub fn take_shot(&mut self) -> Option<(u64, u64)> {
        if let Some(round) = self.rounds.pop_front() {
            return Some(round);
        }
        let shot = self.shot.take();
        shot.filter(|_| self.artillery || self.weapon.is_none())
    }

    /// M went down (at `key_ms`) on V3 with the menu open: read every frame until it is gone.
    pub fn m_on_v3(&mut self, key_ms: u64) {
        self.m_on_v3 = Some(key_ms);
    }

    /// The view left V3 for V1 or V2 (or is about to: M was pressed): the menu on screen (read
    /// within two intervals) is kept; called again as the view does leave, after the menu began to
    /// fade, the one kept a moment ago stays.
    pub fn left_v3(&mut self, now_ms: u64) {
        self.away = true;
        let fresh = self.menu.as_ref().filter(|(_, at)| now_ms.saturating_sub(*at) <= 2 * READ_INTERVAL_MS).map(|(m, _)| (m.clone(), now_ms));
        let recent = self.menu_on_leave.take().filter(|(_, at)| now_ms.saturating_sub(*at) <= KEPT_FROM_KEY_MS);
        self.menu_on_leave = fresh.or(recent);
    }

    /// The view came back to V3 from V1 or V2 (or is about to): the menu kept when it left stands
    /// in until the menu reads again, read from the next frame on.
    pub fn back_on_v3(&mut self, now_ms: u64) {
        self.back_on_v3 = Some(now_ms);
        self.away = false;
        for p in &mut self.fire_keys {
            if p.until == PENDING {
                p.until = now_ms + FIRE_CONFIRM_MS;
            }
        }
        if let Some((menu, _)) = self.menu_on_leave.take() {
            self.menu = Some((menu, now_ms));
            self.menu_restored = true;
        }
    }

    /// F presses will come through `fire_key`.
    pub fn keys_live(&mut self) {
        self.keys_live = true;
    }

    /// F, the fire key, went down at `key_ms` (Roblox in front): the shot it may be is confirmed by
    /// the screen within `FIRE_CONFIRM_MS`, timed at the key.
    pub fn fire_key(&mut self, key_ms: u64) {
        self.recent_fire_keys.push_back(key_ms);
        while self.recent_fire_keys.front().is_some_and(|&k| k + 2 * HELD_FIRE_MS < key_ms) {
            self.recent_fire_keys.pop_front();
        }
        self.fire_keys.retain(|p| p.until >= key_ms);
        let early = self.last_progress.is_some_and(|(t, p)| key_ms.saturating_sub(t) <= 2 * READ_INTERVAL_MS && p < EARLY_PROGRESS);
        let cannot_fire = early;
        self.fire_keys.push(Press { at: key_ms, until: if self.away { PENDING } else { key_ms + FIRE_CONFIRM_MS }, cannot_fire });
    }

    /// A number key (loading a slot) went down at `key_ms` (Roblox in front): a loading keyed in
    /// the moment the shell left shows no shot of its own, only its countdown; the shot came
    /// before this key.
    pub fn load_key(&mut self, key_ms: u64) {
        self.load_keys.retain(|&k| key_ms.saturating_sub(k) <= FIRE_CONFIRM_MS);
        self.load_keys.push(key_ms);
    }

    /// The last card read against a known weapon's shells since the last call.
    pub fn take_text_health(&mut self) -> Option<(usize, usize)> {
        self.text_health.take()
    }

    /// Presses the screen did not confirm with the gun loaded, since the last call (ms).
    pub fn take_unconfirmed(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.unconfirmed)
    }

    /// Whether a press at `k` waiting until `until` may still be matched at `now_ms`.
    fn open(k: u64, until: u64, now_ms: u64) -> bool {
        k <= now_ms && now_ms <= until && (until != PENDING || now_ms - k <= AWAY_PENDING_MAX_MS)
    }

    /// The "Action bar color" remembered from an earlier run (`Prefs::action_color`); `None`: the
    /// game's default.
    pub fn set_action_color(&mut self, rgb: Option<[u8; 3]>) {
        self.action_color = rgb.filter(|&c| mtc_vision::ui_color::Custom::of(c).is_some());
        mtc_vision::ui_color::set(self.action_color);
        if let Some([r, g, b]) = self.action_color {
            log::info!("Action bar colour remembered from an earlier run: ({r}, {g}, {b})");
        }
    }

    /// The "Action bar color" in use; `None`: the game's default.
    pub fn action_color(&self) -> Option<[u8; 3]> {
        self.action_color
    }

    /// The client x the weapon box's column right of the bar is looked for up to; `None` while the
    /// box stands above the bar.
    pub fn reads_to(&self) -> Option<i32> {
        self.column_right
    }

    /// The "Action bar color" now in use, once since it changed (to remember it).
    pub fn take_action_color(&mut self) -> Option<Option<[u8; 3]>> {
        std::mem::take(&mut self.color_changed).then_some(self.action_color)
    }

    /// The open bar (`layout`, with no menu or full map over it) read for the colour that fills
    /// the loaded slot's header (`measure_action_color`): another colour than the one in use, read
    /// `COLOR_SIGHTINGS` times in a row, is taken; amber means the default.
    fn watch_action_color(&mut self, view: &FrameView, origin: (i32, i32), layout: Option<BarLayout>, now_ms: u64) {
        let Some(layout) = layout else { return };
        if self.color_read_ms.is_some_and(|t| now_ms.saturating_sub(t) < COLOR_READ_MS) {
            return;
        }
        self.color_read_ms = Some(now_ms);
        let Some(rgb) = mtc_vision::loading::measure_action_color(view, origin, &layout) else { return };
        let same = |a: [u8; 3], b: [u8; 3]| (0..3).all(|k| a[k].abs_diff(b[k]) <= COLOR_SAME);
        let in_use = match self.action_color {
            Some(c) => same(c, rgb),
            None => mtc_vision::ui_color::amber_fill(rgb),
        };
        if in_use {
            self.color_sightings.clear();
            return;
        }
        if self.color_sightings.first().is_some_and(|&first| !same(first, rgb)) {
            self.color_sightings.clear();
        }
        self.color_sightings.push(rgb);
        if self.color_sightings.len() < COLOR_SIGHTINGS {
            return;
        }
        let median: [u8; 3] = std::array::from_fn(|k| {
            let mut c: Vec<u8> = self.color_sightings.iter().map(|s| s[k]).collect();
            c.sort_unstable();
            c[c.len() / 2]
        });
        self.color_sightings.clear();
        self.action_color = mtc_vision::ui_color::Custom::of(median).map(|_| median);
        mtc_vision::ui_color::set(self.action_color);
        self.color_changed = true;
        match self.action_color {
            Some(c) => log::info!("Action bar colour on screen: ({}, {}, {}), read with it from now on", c[0], c[1], c[2]),
            None => log::info!("Action bar colour on screen: the default amber again"),
        }
    }

    /// Whether the next read is a full one: a read interval since the last, or the menu wanted on
    /// every frame (back on V3, M on V3).
    fn full_due(&self, now_ms: u64) -> bool {
        self.back_on_v3.is_some_and(|t| now_ms.saturating_sub(t) < BACK_ON_V3_MS)
            || self.m_on_v3.is_some_and(|t| now_ms.saturating_sub(t) < BACK_ON_V3_MS)
            || self.last_full_read.is_none_or(|t| now_ms.saturating_sub(t) >= READ_INTERVAL_MS)
    }

    /// Whether to read back the region as far as the weapon column beside any bar, for
    /// `mtc_vision::loading::weapon_column_box_beside_any`.
    pub fn look_wider(&mut self, wider: bool) {
        self.wider = wider;
    }

    /// The frame region to read back now, if any: for a full read, or right after a press that
    /// may fire for a probe.
    pub fn wanted(&self, origin: (i32, i32), now_ms: u64) -> Option<(i32, i32, i32, i32)> {
        let probing = self.fire_keys.iter().any(|p| !p.cannot_fire && p.until != PENDING && p.at <= now_ms && now_ms - p.at < PROBE_MS);
        if !probing && !self.full_due(now_ms) {
            return None;
        }
        let (x, y, w, h) = mtc_vision::loading::LOADING_REGION;
        let w = self.column_right.map_or(w, |right| w.max(right - x));
        let w = if self.wider { w.max(mtc_vision::loading::COLUMN_REACH - x) } else { w };
        Some((origin.0 + x, origin.1 + y, w, h))
    }

    /// The gunner's bar on this read (`open`: the open bar, as read where the readout puts it): its
    /// layout, the lit slot on it, and whether a lit slot shows (the open bar without the menu,
    /// which hides the highlight, or under the full map the collapsed bar in the open bar's
    /// columns; `None`: not on screen).
    fn read_slot(&mut self, view: &FrameView, origin: (i32, i32), label_x: Option<i32>, open: Option<BarLayout>, menu_shown: bool, full_map: bool) -> (Option<BarLayout>, Option<usize>, Option<Option<usize>>) {
        let mut layout = open;
        // No open bar where the readout puts it, and the weapon box as much lower as under the full
        // map, or in its column right of the bar (which does not move), or one of the cells there
        // filled with a colour (the loaded slot's header): the bar is folded (`folded`).
        let lowered = (origin.0, origin.1 + mtc_vision::loading::FULL_MAP_WEAPON_SHIFT);
        let folded_origin = (origin.0, origin.1 + mtc_vision::loading::FOLDED_SHIFTS[0]);
        let unread = label_x.filter(|_| layout.is_none() && !full_map).and_then(|x| mtc_vision::bar::unread_layout(origin, x));
        self.folded = unread.is_some_and(|l| {
            let column = || self.column_right.is_some() && mtc_vision::loading::weapon_column_box(view, origin, l.cell_x(l.cells - 1) + BarLayout::CELL_WIDTH).is_some();
            // A cell evenly filled with the action-bar colour itself (amber, or the one measured):
            // a strip of bright ground or sky with no bar on it can be evenly filled too.
            let coloured = || mtc_vision::loading::measure_action_color(view, folded_origin, &l).is_some_and(mtc_vision::ui_color::is_action_fill);
            weapon_box(view, origin).is_none() && (weapon_box(view, lowered).is_some() || column() || coloured())
        });
        if self.folded != self.said.0 && (self.folded || layout.is_some()) {
            self.said.0 = self.folded;
            log::info!("Ammo bar: {}", if self.folded { "folded to its headers" } else { "open again" });
        }
        if self.folded {
            layout = unread;
            let strip = layout.as_ref().filter(|_| !menu_shown).and_then(|l| gunner_strip_highlight(view, origin, l));
            return (layout, strip.flatten(), strip);
        }
        let gunner_slot = layout.as_ref().and_then(|l| gunner_bar_highlight(view, origin, l));
        if let (Some(x), Some(l)) = (label_x, layout) {
            self.open_bar = Some((x, l));
        }
        let lit = if full_map {
            self.open_bar.filter(|(x, _)| label_x.is_some_and(|lx| (lx - *x).abs() <= OPEN_BAR_LABEL_SLACK)).and_then(|(_, l)| gunner_strip_highlight(view, origin, &l))
        } else if !menu_shown {
            layout.map(|_| gunner_slot)
        } else {
            None
        };
        (layout, gunner_slot, lit)
    }

    /// Whether the countdown shows, and how far it has run.
    /// Where the countdown bar is (`Placement::countdown_box`, for the placement the loading UI is
    /// read with).
    pub fn set_countdown_box(&mut self, bar: CountdownBox) {
        self.countdown_box = bar;
    }

    /// Ammo moved between racks shows the same bar with an X key beside it: no loading.
    fn read_countdown(&mut self, view: &FrameView, origin: (i32, i32), now_ms: u64) -> (bool, Option<f64>) {
        let bar = self.countdown_box;
        let shown = countdown_shown_in(view, origin, &bar);
        if !shown {
            self.moving_ammo = false;
        } else if !self.moving_ammo && countdown_key(view, origin, &bar) == Some(CountdownKey::Move) {
            self.moving_ammo = true;
            log::info!("Loading countdown bar: ammo moved between racks (X key), not a loading");
        }
        let countdown = shown && !self.moving_ammo;
        if countdown && !self.countdown_seen && self.elsewhere {
            self.countdown_seen = true;
            let (x0, y0, x1, y1) = bar.interior;
            let (r0, s0, r1, s1) = COUNTDOWN_BOX.interior;
            log::info!("Loading countdown bar: on screen at x {x0}–{x1}, y {y0}–{y1} (reference geometry; at the reference x {r0}–{r1}, y {s0}–{s1})");
            crate::diag::note(crate::diag::Event::Countdown(bar.interior));
        }
        let progress = if countdown { countdown_progress_in(view, origin, &bar) } else { None };
        self.last_progress = progress.map(|p| (now_ms, p));
        (countdown, progress)
    }

    /// One read-back (or full) frame. `label_x`: the angle readout label's centre (gunner
    /// seat), for the bar layout. `held_x`: where it last was while the HUD holds the gunner's
    /// panel through a dropout: the bar is looked for there only to tell the gunner is still in the
    /// seat (`gunner_seen`), nothing else is read from it. `full_map`: V1 is open (the bar is
    /// collapsed, its label moved).
    pub fn process(&mut self, view: &FrameView, screen: &Screen, origin: (i32, i32), label_x: Option<i32>, held_x: Option<i32>, full_map: bool, now_ms: u64) {
        // The recognizers test for the colour on the thread they run on.
        mtc_vision::ui_color::set(self.action_color);
        let full = self.full_due(now_ms);
        if full {
            self.last_full_read = Some(now_ms);
        }
        // The data a background retry got on a first start (`retry_ammo_data`).
        if self.ammo.is_none()
            && let Some(data) = self.ammo_arrived.lock().ok().and_then(|mut slot| slot.take())
        {
            self.labels = data.label_texts();
            self.ammo = Some(data);
            log::info!("Ammunition data: using the copy a retry downloaded");
        }
        // A press the screen did not confirm while the gun read loaded may be a shot missed; only
        // for artillery (a tank's or a machine gun's F printed it 558 times in one match).
        if let Some(p) = self.fire_keys.iter().rev().find(|p| !p.cannot_fire && !Self::open(p.at, p.until, now_ms) && p.at <= now_ms).copied()
            && !self.awaiting_load
            && self.artillery
        {
            let when = if p.until == PENDING || p.until > p.at + FIRE_CONFIRM_MS { " (pressed on the full or scope map, waited until back on the minimap view)".to_owned() } else { String::new() };
            log::info!("F with no shot confirmed on screen within {FIRE_CONFIRM_MS} ms{when} ({:.1} s): recorded later if an X matches the prediction", p.at as f64 / 1000.0);
            self.unconfirmed.push(p.at);
        }
        self.fire_keys.retain(|p| Self::open(p.at, p.until, now_ms) || p.at > now_ms);
        // The open bar on this read: its shell slots are the menu's cards (one each). Over a folded
        // bar the menu stands lower: looked for there while the bar was folded on the last read,
        // with no count to check it against.
        let open = label_x.and_then(|x| self.bar.layout(view, origin, x));
        let menu = self.checked_menu(view, origin, read_menu(view, origin), open.map(|l| l.shell_slots))
            .or_else(|| if self.folded { self.checked_menu(view, origin, mtc_vision::loading::read_folded_menu(view, origin), None) } else { None });
        if !full {
            // A probe between full reads: only what tells a shot.
            let (layout, gunner_slot, lit) = self.read_slot(view, origin, label_x, open, menu.is_some(), full_map);
            self.check_weapon_bar(layout.filter(|_| !self.folded));
            self.read_count(view, origin, layout, gunner_slot, menu.is_some() || full_map || self.folded, now_ms);
            let (countdown, progress) = self.read_countdown(view, origin, now_ms);
            self.shot_by_menu(menu.is_some(), false, None, now_ms);
            self.shot_by_slot(menu.is_some(), lit, countdown, progress, false, full_map, now_ms);
            return;
        }
        let (layout, gunner_slot, lit) = self.read_slot(view, origin, label_x, open, menu.is_some(), full_map);
        let loader_bar = read_loader_bar(view, origin);
        let header_origin = if self.folded { (origin.0, origin.1 + mtc_vision::loading::FOLDED_SHIFTS[0]) } else { origin };
        self.watch_action_color(view, header_origin, layout.filter(|_| menu.is_none() && !full_map), now_ms);
        // A folded bar's cells are not told from its headers: not compared with the open bar's.
        self.check_weapon_bar(layout.filter(|_| !self.folded));
        self.read_count(view, origin, layout, gunner_slot, menu.is_some() || full_map || self.folded, now_ms);
        // The cells' bodies (icon, bags, the R key) show on the open bar only.
        let body = layout.filter(|_| !self.folded);
        // A rocket whose charge is switched with R (one load fires several, its shells come in
        // charges): an R key box covers the capsule's cap and first bag, and pressing R opens a
        // card above the loaded slot with the charge picked, over the weapon's label.
        let keyed = self.ammo.as_ref().zip(self.weapon.as_ref()).is_some_and(|(a, w)| {
            let shells = a.shells(w);
            !shells.is_empty() && shells.iter().all(|s| s.salvo()) && shells.iter().any(|s| s.charge().is_some())
        });
        let key_card = body.as_ref().zip(gunner_slot).filter(|_| keyed).and_then(|(l, slot)| gunner_bar_key_card(view, origin, l, slot));
        self.label_other = self.label_watch && !full_map && key_card.is_none() && self.watched_label(view, screen, origin) == WatchedLabel::Other;
        let held_bar = label_x.is_none() && held_x.is_some_and(|x| self.bar.layout(view, origin, x).is_some());
        if layout.is_some() || held_bar || menu.as_ref().is_some_and(|m| m.seat == MenuSeat::Gunner) {
            self.gunner_seen = Some(now_ms);
        }
        // The loaded slot's charge from its capsule (1 bag Low, 2 Medium, 3 High). A weapon whose
        // shells have no charges shows no capsule or a single bag (TOS-1A none, M270 and BM-21
        // one), which says nothing of a charge.
        let uncharged = self.ammo.as_ref().zip(self.weapon.as_ref()).is_some_and(|(a, w)| {
            let shells = a.shells(w);
            !shells.is_empty() && shells.iter().all(|s| s.charge().is_none())
        });
        let bar_loaded = body.as_ref().zip(gunner_slot).and_then(|(l, slot)| {
            let bags = if keyed { gunner_bar_keyed_bags(view, origin, l, slot).unwrap_or(0) } else { gunner_bar_bags(view, origin, l, slot) };
            let charge = match (key_card, uncharged, bags) {
                (Some(c), _, _) => SlotCharge::Selected(c),
                (None, true, 0 | 1) => SlotCharge::None,
                (None, false, 1) => SlotCharge::Selected(Charge::Low),
                (None, false, 2) => SlotCharge::Selected(Charge::Medium),
                (None, false, 3) => SlotCharge::Selected(Charge::High),
                _ => return None,
            };
            // Only this weapon's shell types compete (cluster and incendiary look alike).
            let kinds: Option<Vec<&str>> = self.ammo.as_ref().zip(self.weapon.as_ref()).map(|(a, w)| {
                let mut k: Vec<&str> = a.shells(w).iter().map(|s| s.kind.as_str()).collect();
                k.sort_unstable();
                k.dedup();
                k
            });
            let kind = self.icons.read_among(view, origin, l, slot, kinds.as_deref()).map(|m| m.kind);
            Some(BarShell { loaded: Loaded { slot, charge }, kind })
        });
        let (countdown, progress) = self.read_countdown(view, origin, now_ms);
        let frame = LoadingFrame { t_ms: now_ms, menu: menu.as_ref(), countdown, progress, gunner_slot, loader_bar: loader_bar.as_ref() };
        let events = self.tracker.observe(&frame);
        // A countdown hidden before its end (the full map opened over it, the bar collapsed): once
        // past its predicted end, loaded as far as the panel tells; the bar confirms it later.
        self.ran_out = !countdown && self.tracker.predicted_end_ms().is_some_and(|end| now_ms > end + RAN_OUT_MARGIN_MS);
        let loader_slots = match (&menu, &loader_bar) {
            (Some(m), _) if m.seat != MenuSeat::Gunner => Some(m.cards.len()),
            (_, Some(bar)) => Some(bar.slots),
            _ => None,
        };
        if let Some(n) = loader_slots {
            self.loader = match self.loader {
                Some((m, _)) if m != n => {
                    let reads = match self.loader_pending {
                        Some((p, c)) if p == n => c + 1,
                        _ => 1,
                    };
                    if reads >= LOADER_SWITCH_READS {
                        self.loader_pending = None;
                        Some((n, now_ms))
                    } else {
                        self.loader_pending = Some((n, reads));
                        Some((m, now_ms))
                    }
                }
                _ => {
                    self.loader_pending = None;
                    Some((n, now_ms))
                }
            };
        }
        if let Some(key) = self.m_on_v3 {
            let after = now_ms.saturating_sub(key);
            if menu.is_none() {
                log::info!("Loading menu: gone {after} ms after M");
                self.m_on_v3 = None;
            } else if after >= BACK_ON_V3_MS {
                log::info!("Loading menu: still read {BACK_ON_V3_MS} ms after M");
                self.m_on_v3 = None;
            }
        }
        let fading_in = self.back_on_v3.is_some_and(|back| now_ms.saturating_sub(back) < BACK_ON_V3_MS);
        match (&menu, self.menu.as_mut()) {
            // Back from V1 or V2, the menu still fading in: the one kept stands in.
            (None, Some((_, at))) if fading_in && self.menu_restored => *at = now_ms,
            _ => self.menu = menu.clone().map(|m| (m, now_ms)),
        }
        if let Some(back) = self.back_on_v3 {
            let shown = if self.menu_restored { ", the menu from before leaving shown meanwhile" } else { "" };
            if menu.is_some() {
                log::info!("Loading menu: read {} ms after back on V3{shown}", now_ms.saturating_sub(back));
                self.back_on_v3 = None;
                self.menu_restored = false;
            } else if !fading_in {
                if self.menu_restored {
                    log::info!("Loading menu: not read {BACK_ON_V3_MS} ms after back on V3, the menu from before dropped");
                }
                self.back_on_v3 = None;
                self.menu_restored = false;
            }
        }
        self.menu_since = menu.as_ref().map(|_| self.menu_since.unwrap_or(now_ms));
        if let Some(menu) = &menu {
            self.charge_unread = menu.cards.iter().map(|card| card.charge == CardCharge::Hidden && !(1..=3).contains(&card.bags)).collect();
            let settled = !countdown && self.menu_since.is_some_and(|t| now_ms.saturating_sub(t) >= SETTLED_MENU_MS);
            self.read_texts(view, screen, origin, menu, settled, now_ms);
            self.last_selected.resize(menu.cards.len(), None);
            for (slot, &charge) in self.tracker.charges().iter().enumerate() {
                if matches!(charge, SlotCharge::Selected(_)) && slot < self.last_selected.len() {
                    self.last_selected[slot] = Some(charge);
                }
            }
            self.report_charges();
            self.decide_weapon();
        }
        let every = if self.weapon.is_none() { WEAPON_SEARCH_MS } else { WEAPON_RECHECK_MS };
        let due = self.last_weapon_read.is_none_or(|t| now_ms.saturating_sub(t) >= every);
        // Under the full map too: a player who opens it on boarding would wait for the label until
        // it closes, with the last vehicle's weapon standing meanwhile.
        if due {
            let bar_right = layout.map(|l| l.cell_x(l.cells - 1) + BarLayout::CELL_WIDTH);
            self.read_weapon(view, screen, origin, full_map || self.folded, bar_right, now_ms);
        }
        let started = events.iter().any(|e| matches!(e, LoadingEvent::Started { .. }));
        let spent = events.iter().find_map(|e| match e {
            LoadingEvent::Spent { since_ms, .. } => Some(*since_ms),
            _ => None,
        });
        self.shot_by_menu(menu.is_some(), started, spent, now_ms);
        // A loading started: whatever was fired, the next shell is coming.
        if started {
            self.fired = false;
        }
        for event in events {
            match event {
                LoadingEvent::Started { slot } => {
                    // Another loading: a charge picked by hand was for the shot before.
                    self.manual_charge = None;
                    self.slot_pending = slot.is_none();
                    match slot {
                        Some(s) => self.loading_slot(s),
                        None => log::info!("Loading"),
                    }
                }
                LoadingEvent::Spent { loaded, .. } => {
                    let slot = loaded.map(|l| format!(" (slot {})", l.slot + 1)).unwrap_or_default();
                    log::info!("Loading{slot} ended before the slot showed loaded: fired the moment it could");
                }
                LoadingEvent::Loaded(loaded) => {
                    self.fired = false;
                    self.awaiting_load = false;
                    let loaded = self.with_shown_charge(loaded);
                    let known = self.charge_read(loaded.slot) || loaded.charge == SlotCharge::None;
                    log::info!("Loaded: {}{}", self.describe(loaded), if known { "" } else { " (charge not read for this loading: shown as unknown)" });
                    self.failed |= !known;
                    crate::diag::note(crate::diag::Event::Load);
                    self.note_loading(loaded, known);
                    self.pick(loaded, known);
                    self.bar_check = true;
                }
            }
        }
        // The slot of a loading that started before it showed.
        if self.slot_pending
            && let Some(Some(l)) = self.tracker.loading()
        {
            self.slot_pending = false;
            self.loading_slot(l.slot);
        }
        self.shot_by_slot(menu.is_some(), lit, countdown, progress, started, full_map, now_ms);
        self.shell_by_bar(bar_loaded.filter(|_| menu.is_none()), now_ms);
        self.apply_manual();
    }

    /// What the gunner's bar shows loaded is what will be fired: a teammate's loading (no menu on
    /// this screen, often no countdown either) or a charge the menu did not show. Not before the
    /// weapon is known: its shells are what the slot's icon and charge pick from.
    fn shell_by_bar(&mut self, bar_loaded: Option<BarShell>, now_ms: u64) {
        if self.weapon.is_some() || bar_loaded.is_none() {
            self.gunless_since = None;
        } else if !self.gunless_kept && now_ms.saturating_sub(*self.gunless_since.get_or_insert(now_ms)) >= GUNLESS_MS {
            self.gunless_kept = true;
            self.failed = true;
        }
        let confirmed = match (bar_loaded.filter(|_| self.weapon.is_some()), self.bar_pending) {
            // The bar as before, after a loading took the menu's charge: the bar's charge or icon
            // stands where they differ or where the card read left the fuze/type undecided.
            (Some(loaded), _) if self.bar_loaded == Some(loaded) => {
                self.bar_pending = None;
                let differs = !self.current_is(loaded);
                let check = std::mem::take(&mut self.bar_check) || self.current.as_ref().is_some_and(|c| c.ambiguous_kind);
                (check && differs && loaded.kind.is_some()).then_some(loaded)
            }
            (Some(loaded), Some((pending, reads))) if pending == loaded => {
                self.bar_pending = Some((loaded, reads + 1));
                (reads + 1 >= BAR_SWITCH_READS).then_some(loaded)
            }
            (Some(loaded), _) => {
                self.bar_pending = Some((loaded, 1));
                (BAR_SWITCH_READS <= 1).then_some(loaded)
            }
            (None, _) => None,
        };
        if let Some(bar) = confirmed {
            self.bar_pending = None;
            self.bar_loaded = Some(bar);
            self.bar_check = false;
            // The shell from the icon's type and the capsule's charge, never from cards read
            // earlier: with a loader aboard the gunner may never see the cards, and in older game
            // versions the bar's order changed with the loader seat.
            self.note_loading(bar.loaded, true);
            if !self.current_is(bar) {
                let loaded = bar.loaded;
                match self.pick_by_kind(bar) {
                    Some(name) => log::info!("Ammo bar: slot {} · {} · icon {} → {name}", loaded.slot + 1, charge_name(loaded.charge), bar.kind.unwrap_or("")),
                    None if bar.kind.is_none() => {
                        if let Some(name) = self.update_current_charge(loaded) {
                            log::info!("Ammo bar: slot {} · {} · icon not recognised (kept card shell → {name})", loaded.slot + 1, charge_name(loaded.charge));
                        } else {
                            log::info!("Ammo bar: slot {} · {} · icon not recognised (shell not decided)", loaded.slot + 1, charge_name(loaded.charge));
                            self.failed = true;
                            self.current = None;
                            self.shell_source = None;
                        }
                    }
                    None => {
                        log::info!("Ammo bar: slot {} · {} · icon {} (shell not decided)", loaded.slot + 1, charge_name(loaded.charge), bar.kind.unwrap_or("not recognised"));
                        self.failed = true;
                        self.current = None;
                        self.shell_source = None;
                    }
                }
            }
        }
    }

    /// A loading of slot `s` (0-based): its shell becomes the current one.
    fn loading_slot(&mut self, s: usize) {
        let charge = self.tracker.charges().get(s).copied().unwrap_or(SlotCharge::Unknown);
        let loaded = self.with_shown_charge(Loaded { slot: s, charge });
        let known = self.charge_read(s) || loaded.charge == SlotCharge::None;
        log::info!("Loading: slot {}{}", s + 1, if known { "" } else { " (its charge not read for this loading)" });
        self.failed |= !known;
        self.note_loading(loaded, known);
        self.pick(loaded, known);
        self.bar_check = true;
    }

    /// A shot by how the game shows it: with no loader in his seat the loading menu pops up the
    /// moment the shell leaves (nothing is loaded) and the player picks the next one at once,
    /// often within the second, so the lit slot may never read dark; with a loader the menu never
    /// shows, the slot goes dark until he has loaded; on the full map the gunner cannot load, so
    /// the collapsed bar's slot stays dark. So after a lit slot (or a loading seen through),
    /// whichever comes first is the shot: the menu popping up, a loading starting (here), or the
    /// slot dark on `FIRED_READS` reads (`shot_by_slot`). A loading the tracker ended with its shell
    /// gone (`spent`: when that loading began) is a shot whatever else was seen, unless one was
    /// recorded since it began (a shell loaded from the loader seat can go unseen, and the wait for
    /// it then held back the shots after).
    /// The weapon loads a pod or belt at once (every shell of it `Shell::salvo`).
    fn salvo_weapon(&self) -> bool {
        self.ammo.as_ref().zip(self.weapon.as_ref()).is_some_and(|(a, w)| {
            let shells = a.shells(w);
            !shells.is_empty() && shells.iter().all(|s| s.salvo())
        })
    }

    /// A pod's rounds are being told by its count (`read_count`), and every F press that may have
    /// fired one was taken by it: the slot going dark with the last round is no round of its own. A
    /// press the count has not answered (reads far apart, or another vehicle's gun fired before its
    /// label was read again: a menu popping up after F is never a rocket's) leaves the shot to the
    /// screen rules.
    fn counting(&self, now_ms: u64) -> bool {
        self.salvo_weapon() && self.count.is_some() && !self.fire_keys.iter().any(|p| !p.cannot_fire && Self::open(p.at, p.until, now_ms))
    }

    /// The count under the gunner's lit slot (or the slot last counted: an emptied pod's slot goes
    /// dark with its last round), for an artillery weapon. A new value counts once read twice in a
    /// row. A weapon that loads a pod or belt at once fires a round each time it drops
    /// (`count_drop`); a gun's drops as each loading starts, only logged. A rise is a refill. Not
    /// under the menu or on the full map (`hidden`), where the count does not show.
    fn read_count(&mut self, view: &FrameView, origin: (i32, i32), layout: Option<BarLayout>, lit: Option<usize>, hidden: bool, now_ms: u64) {
        // Artillery only: a tank's autocannon also carries a spread in the data.
        if hidden || !self.artillery {
            return;
        }
        let Some(layout) = layout else { return };
        if self.count_bar != Some(layout) {
            if self.count.is_some() {
                log::info!("Slot count: another ammo bar ({} cells), counted again", layout.cells);
            }
            self.count = None;
            self.count_new = None;
            self.count_bar = Some(layout);
        }
        let salvo = self.salvo_weapon();
        // A pod's slot no longer lit (emptied, the game lights the next slot or Z): watched a moment
        // longer for its last rounds, its count turning a red 0.
        let left = match self.count {
            Some((s, ..)) if lit.is_some() && lit != Some(s) => *self.count_left.get_or_insert(now_ms),
            _ => {
                self.count_left = None;
                now_ms
            }
        };
        if salvo
            && let Some((s, v, last, units)) = self.count
            && lit != Some(s)
            && v > 0
            && s < layout.shell_slots
            && now_ms.saturating_sub(left) <= EMPTY_WATCH_MS
        {
            if self.counts.read(view, origin, &layout, s).is_some_and(|c| c.value == 0) {
                if self.count_new.is_some_and(|n| n.0 == s && n.1 == 0) {
                    let first = self.count_new.take().map_or(now_ms, |n| n.2);
                    self.count = Some((s, 0, now_ms, units));
                    self.count_drop(s, v, 0, last, first);
                } else {
                    self.count_new = Some((s, 0, now_ms, units, 1));
                }
            }
            return;
        }
        let Some(slot) = lit.or(self.count.map(|c| c.0).filter(|_| salvo)).filter(|&s| s < layout.shell_slots) else { return };
        let read = self.counts.read(view, origin, &layout, slot);
        crate::diag::note(crate::diag::Event::Health(crate::diag::Health::SlotCount(usize::from(read.is_none()))));
        let Some(read) = read else { return };
        let (value, units) = (read.value, read.units_x);
        let slack = UNITS_SLACK * self.counts.pitch();
        let same_place = |a: f32| (a - units).abs() <= slack;
        if let Some((s, v, _, u)) = self.count
            && s == slot
            && v == value
            && same_place(u)
        {
            self.count = Some((s, v, now_ms, u));
            self.count_new = None;
            return;
        }
        let reads = match self.count_new {
            Some((s, v, first, u, n)) if s == slot && v == value && same_place(u) => {
                self.count_new = Some((s, v, first, u, n + 1));
                n + 1
            }
            _ => {
                self.count_new = Some((slot, value, now_ms, units, 1));
                1
            }
        };
        let first = self.count_new.map_or(now_ms, |n| n.2);
        match self.count {
            // A digit lost or gained by the count's own place: a misread, unless it holds.
            Some((s, v, _, u)) if s == slot && !same_place(u) => {
                if reads >= COUNT_RETAKE_READS {
                    log::info!("Slot count (slot {}): {v} -> {value} read {reads} times with its units digit moved: taken as the count, no rounds", slot + 1);
                    self.count = Some((slot, value, now_ms, units));
                    self.count_new = None;
                    crate::diag::note(crate::diag::Event::Health(crate::diag::Health::SlotCount(2)));
                }
            }
            Some((s, v, last, _)) if s == slot && reads >= 2 => {
                self.count_new = None;
                let gap = first.saturating_sub(last);
                if value < v && gap <= COUNT_GAP_MS && f64::from(v - value) > 1.0 + gap as f64 / 1000.0 * MAX_ROUNDS_PER_S {
                    log::info!("Slot count (slot {}): {v} -> {value} read {gap} ms apart, faster than rounds fire: taken as a misread", slot + 1);
                    crate::diag::note(crate::diag::Event::Health(crate::diag::Health::SlotCount(2)));
                    return;
                }
                self.count = Some((slot, value, now_ms, units));
                match (value < v, salvo) {
                    (true, true) => self.count_drop(slot, v, value, last, first),
                    (true, false) => log::info!("Slot count (slot {}): {v} -> {value}", slot + 1),
                    (false, _) => log::info!("Slot count (slot {}): {v} -> {value}, refilled", slot + 1),
                }
            }
            Some((s, ..)) if s == slot => {}
            _ if reads >= 2 => {
                self.count = Some((slot, value, now_ms, units));
                self.count_new = None;
                log::info!("Slot count (slot {}): {value}", slot + 1);
            }
            _ => {}
        }
    }

    /// The count of `slot` went from `from` to `to` between the reads at `last` (the last to show
    /// `from`) and `first` (the first to show `to`): that many rounds. Each takes an F press made
    /// in between (the latest ones, a press showing `SHOWN_AFTER_MS` after it). The rest, fired
    /// with F held, are timed between the two reads; after a spell out of sight (the full map,
    /// longer than `COUNT_GAP_MS`) they have no time of their own: each is recorded as fired
    /// somewhere from the spell's first press (or the last read) to the read that showed it, so its
    /// X is matched by place within that window. With no F pressed in a long while before, a drop
    /// is no rounds.
    fn count_drop(&mut self, slot: usize, from: u32, to: u32, last: u64, first: u64) {
        let n = from - to;
        if n > MAX_COUNT_DROP {
            log::info!("Pod count (slot {}): {from} -> {to} read, too great a drop: taken as a misread", slot + 1);
            return;
        }
        let (soonest, latest) = SHOWN_AFTER_MS;
        let mut presses: Vec<u64> = self.fire_keys.iter().filter(|p| !p.cannot_fire && p.at + soonest <= first && p.at + latest > last).map(|p| p.at).collect();
        presses.sort_unstable();
        let spell_from = presses.first().copied().filter(|&k| k > last).unwrap_or(last);
        let keyed = presses.split_off(presses.len() - presses.len().min(n as usize));
        let mut unkeyed = n as usize - keyed.len();
        // A round the screen rules recorded between the two reads (its press then still open, the
        // slot went dark first) is one of these.
        let screened = unkeyed > 0 && self.last_shot_ms.is_some_and(|t| t > last && t <= first);
        if screened {
            unkeyed -= 1;
        }
        let gap = first - last;
        let held = self.recent_fire_keys.iter().any(|&k| k + HELD_FIRE_MS >= last && k <= first);
        let (window, note) = if unkeyed == 0 {
            (None, String::new())
        } else if gap <= COUNT_GAP_MS {
            (Some((last, first)), String::new())
        } else if held {
            (Some((spell_from, first)), format!(", {unkeyed} fired out of sight, known only between {:.2} and {:.2} s", spell_from as f64 / 1000.0, first as f64 / 1000.0))
        } else {
            (None, format!(", {unkeyed} not recorded (no F pressed before)"))
        };
        if let Some(w) = window {
            self.rounds.extend(std::iter::repeat_n(w, unkeyed));
        }
        self.rounds.extend(keyed.iter().map(|&k| (k, k)));
        self.fire_keys.retain(|p| p.at > first || !(p.at + latest > last));
        self.last_shot_ms = Some(first);
        log::info!(
            "Fired: pod count (slot {}) {from} -> {to} between {:.2} and {:.2} s: {n} round{}, {} at F{}{note}",
            slot + 1,
            last as f64 / 1000.0,
            first as f64 / 1000.0,
            if n == 1 { "" } else { "s" },
            keyed.len(),
            if screened { ", 1 recorded already as the slot went dark" } else { "" },
        );
    }

    fn shot_by_menu(&mut self, menu_shown: bool, started: bool, spent: Option<u64>, now_ms: u64) {
        let loaded_before = self.tracker.loaded().is_some() || self.ran_out || self.lit_since_shot;
        let menu_popped = menu_shown && !self.menu_was_shown;
        self.menu_was_shown = menu_shown;
        if menu_shown && self.last_lit_ms.is_some() {
            self.unlit_since.get_or_insert(now_ms);
        }
        let spent = spent.filter(|&since| self.last_shot_ms.is_none_or(|t| t < since));
        // The menu popping up after F: a shot, whatever the wait for the next shell or a loaded gun
        // seen says (fired on the full map, the shell loaded from the loader seat, the vehicle just
        // taken over). The menu popping up as the gunner sits down has no F, and a press a shot was
        // recorded for is spent.
        let keyed_pop = menu_popped && self.fire_keys.iter().any(|p| !p.cannot_fire && Self::open(p.at, p.until, now_ms));
        if (loaded_before && !self.awaiting_load && (menu_popped || started)) || spent.is_some() || keyed_pop {
            let what = match (menu_popped, started) {
                (true, _) => "loading menu popped up",
                (false, true) => "loading started",
                (false, false) => "loading ended under the menu",
            };
            let (lit, change, before) = if menu_popped || !started {
                (self.last_lit_ms, self.unlit_since.unwrap_or(now_ms), None)
            } else {
                // A loading keyed in the moment the shell left, taken as one a few reads later:
                // the slot dark since the last countdown's last reading (when it started over from
                // that), up to the new loading lighting it, tells the shot; failing that it came
                // before the key that started the loading (the slot may never read dark).
                let before = self.tracker.restarted_after();
                let after_last = |t: u64| before.is_none_or(|b| t >= b);
                let shown = self.tracker.started_ms().min(now_ms);
                if let Some(dark) = self.unlit_since.filter(|&t| after_last(t)) {
                    (self.last_lit_ms, dark, before)
                } else if let Some((lit, dark, _)) = self.dark_spell.filter(|&(_, d, end)| after_last(d) && d <= shown + LOAD_SHOWN_WITHIN_MS && end + LOAD_SHOWN_WITHIN_MS >= shown) {
                    (Some(lit), dark, before)
                } else {
                    let key = self.load_keys.iter().rev().find(|&&k| k <= shown && k + LOAD_SHOWN_WITHIN_MS >= shown).copied();
                    let change = key.unwrap_or(shown);
                    let lit = [before, self.last_lit_ms].into_iter().flatten().filter(|&t| t <= change).max();
                    (lit, change, before)
                }
            };
            let by_screen = (lit.filter(|&t| t <= change).unwrap_or(change), change);
            // A loading that shows only now (its countdown hidden on the full map, or read
            // sparsely) after a shot already recorded from the dark slot is that shot's reload.
            if self.last_shot_ms.is_some_and(|t| t >= before.unwrap_or(by_screen.0)) && started && !menu_popped && spent.is_none() {
                return;
            }
            self.lit_since_shot = false;
            if self.counting(now_ms) {
                self.fired = true;
                self.fired_reads = 0;
                self.awaiting_load = true;
                self.reload_seen = false;
                self.reload_low = None;
                log::info!("{what}: the pod's rounds are told by its count");
                return;
            }
            let keys = self.no_key_note(by_screen, now_ms);
            match self.timed_by_key(by_screen, now_ms) {
                Some(shot) => {
                    self.shot = Some(shot);
                    self.last_shot_ms = Some(shot.1);
                    self.fired = true;
                    self.fired_reads = 0;
                    self.awaiting_load = true;
                    self.reload_seen = false;
                    self.reload_low = None;
                    log::info!("Fired: {what}{}", self.key_note(now_ms));
                    // The loading this shell came from is over: the next countdown is the reload.
                    if menu_popped && self.tracker.spend() {
                        log::info!("Loading ended with the shot");
                    }
                }
                None => log::info!("{what} with no F pressed before: no shot recorded (seat or vehicle change, or a menu opened){keys}"),
            }
        }
    }

    /// The shot by the gunner's bar: the lit slot dark on `FIRED_READS` reads after it was lit for
    /// a loaded or loading shell. And when the next shell is coming after a shot.
    #[allow(clippy::too_many_arguments)]
    fn shot_by_slot(&mut self, menu_shown: bool, lit: Option<Option<usize>>, countdown: bool, progress: Option<f64>, started: bool, full_map: bool, now_ms: u64) {
        if self.awaiting_load {
            // A menu after the shot: the gunner reloads, and seeing that takes his countdown.
            if menu_shown {
                self.reload_seen = false;
            }
            if countdown {
                self.reload_seen = true;
            }
            // The next shell's countdown running, from whichever seat it is loaded (a player
            // loading in the loader seat and firing from the gunner's full map never shows the
            // gunner's bar lit).
            if let Some(p) = progress {
                let low = self.reload_low.map_or(p, |l| l.min(p));
                self.reload_low = Some(low);
                if low < RELOAD_FROM && p >= low + RELOAD_RUN {
                    self.awaiting_load = false;
                }
            }
        }
        if lit == Some(None) && self.last_lit_ms.is_some() {
            self.unlit_since.get_or_insert(now_ms);
        }
        let loaded_before = (self.tracker.loaded().is_some() || self.ran_out || self.lit_since_shot) && !started;
        match lit {
            Some(Some(_)) => {
                // Lit after the reload was seen: the next shell is coming or in (the slot lights
                // from the countdown's start and stays lit until the shot; a player firing the
                // moment he can never shows it lit without the countdown, and waiting for that once
                // lost every later shot). The slot reads lit under the menu that pops at the shot
                // and in the moment between picking the shell and the countdown (which once
                // counted three loadings again): the reload counts from its countdown on.
                if self.awaiting_load && self.reload_seen {
                    self.awaiting_load = false;
                }
                self.fired_reads = 0;
                if let Some(dark) = self.unlit_since.take() {
                    self.dark_spell = Some((self.last_lit_ms.unwrap_or(dark), dark, now_ms));
                }
                if !self.awaiting_load {
                    self.fired = false;
                    self.last_lit_ms = Some(now_ms);
                    let from = *self.lit_run_from.get_or_insert(now_ms);
                    // With the countdown on screen the slot is lit for a loading, not for a moment
                    // as the gunner sits down.
                    if countdown || now_ms.saturating_sub(from) >= ARM_LIT_MS {
                        self.lit_since_shot = true;
                    }
                }
            }
            Some(None) if self.awaiting_load => {
                // Dark with no menu: a loader's reload (on the full map the collapsed bar is dark
                // whatever is loaded).
                if !full_map && !menu_shown {
                    self.reload_seen = true;
                }
                self.lit_run_from = None;
            }
            Some(None) if loaded_before && !countdown && !self.fired => {
                self.lit_run_from = None;
                self.fired_reads += 1;
                if self.fired_reads == 1 {
                    self.first_dark_ms = Some(now_ms);
                }
                let dark = self.first_dark_ms.unwrap_or(now_ms);
                if self.fired_reads >= FIRED_READS && now_ms.saturating_sub(dark) >= READ_INTERVAL_MS {
                    // `fired` either way: one decision per dark spell.
                    self.fired = true;
                    self.fired_reads = 0;
                    self.lit_since_shot = false;
                    let change = self.unlit_since.unwrap_or(dark);
                    let by_screen = (self.last_lit_ms.filter(|&t| t <= change).unwrap_or(change), change);
                    if self.counting(now_ms) {
                        self.awaiting_load = true;
                        self.reload_seen = false;
                        self.reload_low = None;
                        log::info!("No lit slot on the ammo bar: the pod's rounds are told by its count");
                        return;
                    }
                    let keys = self.no_key_note(by_screen, now_ms);
                    match self.timed_by_key(by_screen, now_ms) {
                        Some(shot) => {
                            self.awaiting_load = true;
                            self.reload_seen = false;
                            self.reload_low = None;
                            self.shot = Some(shot);
                            self.last_shot_ms = Some(shot.1);
                            log::info!("Fired: no lit slot on the ammo bar, waiting for the next loading{}", self.key_note(now_ms));
                        }
                        None => log::info!("No lit slot on the ammo bar with no F pressed before: no shot recorded{keys}"),
                    }
                }
            }
            Some(None) => {
                self.fired_reads = 0;
                self.lit_run_from = None;
            }
            None => self.fired_reads = 0,
        }
    }

    /// The current shell is the bar's: its slot, at its charge, of its icon's type, and not
    /// ambiguous between shell types.
    fn current_is(&self, bar: BarShell) -> bool {
        self.current.as_ref().is_some_and(|c| !c.ambiguous_kind && c.slot == bar.loaded.slot && c.charge_known && c.shell.charge() == level(bar.loaded.charge) && bar.kind.is_some_and(|k| c.shell.kind == k))
    }

    /// Makes the shell of the bar's type and charge the current one (one ballistic choice); its
    /// name, `None` when the type is not read or does not decide.
    fn pick_by_kind(&mut self, bar: BarShell) -> Option<String> {
        let (Some(ammo), Some(weapon)) = (&self.ammo, &self.weapon) else { return None };
        // The icon not read, or read as a type the weapon has none of (the HESH icon is not in
        // the library): the weapon's shells at this charge, when they all fly alike (the
        // TOS-1A's three rockets, whose icons the library has but the bar did not decide).
        let mut candidates: Vec<&mtc_ammo::Shell> = bar.kind.map_or_else(Vec::new, |kind| ammo.shells_of_kind(weapon, kind, level(bar.loaded.charge)));
        if candidates.is_empty() {
            candidates = self.alike_at(bar.loaded.charge);
        }
        if candidates.is_empty() || !same_ballistics(&candidates) {
            return None;
        }
        let variants = ambiguous_variants(&candidates);
        let ambiguous_kind = variants.len() >= 2;
        let shell = stand_in(candidates.iter().copied())?;
        let pick = ShellPick {
            weapon: weapon.clone(),
            slot: bar.loaded.slot,
            shell: (*shell).clone(),
            family: ammo.charge_family(weapon, shell).into_iter().cloned().collect(),
            by_hand: false,
            charge_known: true,
            charge_by_hand: false,
            ambiguous_kind,
            candidates: variants,
            source: Some("bar"),
        };
        let name = pick.log_name();
        self.current = Some(pick);
        self.shell_source = Some("bar");
        Some(name)
    }

    /// When the ammo bar confirms the charge of the currently loaded slot but its icon could not
    /// be recognised, updates the active card-picked shell within its charge family instead of
    /// discarding it (e.g. a keyed rocket family chosen from the menu before its charge was read).
    fn update_current_charge(&mut self, loaded: Loaded) -> Option<String> {
        let weapon = self.weapon.as_deref()?;
        let wanted = level(loaded.charge)?;
        let current = self.current.as_mut()?;
        if current.weapon != weapon || current.slot != loaded.slot {
            return None;
        }
        let matched = current.family.iter().find(|s| s.charge() == Some(wanted))?.clone();
        current.shell = matched;
        current.charge_known = true;
        current.charge_by_hand = false;
        Some(current.log_name())
    }

    /// The decided weapon's shells at `charge` when they all fly alike (the Centurion AVRE's one
    /// shell, the TOS-1A's three rockets): the shell is known whatever its card or icon read.
    /// Empty when the charge is not known (a weapon's shells without charges are not the ones of
    /// an unread charge) or the shells differ.
    fn alike_at(&self, charge: SlotCharge) -> Vec<&Shell> {
        let (Some(ammo), Some(weapon)) = (&self.ammo, &self.weapon) else { return Vec::new() };
        if charge == SlotCharge::Unknown {
            return Vec::new();
        }
        let shells: Vec<&Shell> = ammo.shells(weapon).iter().filter(|s| s.charge() == level(charge)).collect();
        if same_ballistics(&shells) { shells } else { Vec::new() }
    }

    /// A loaded slot whose charge read as none while a charge was shown on it before (the
    /// fading menu): that charge.
    fn with_shown_charge(&self, loaded: Loaded) -> Loaded {
        match (loaded.charge, self.last_selected.get(loaded.slot).copied().flatten()) {
            (SlotCharge::None | SlotCharge::Unknown, Some(shown)) => Loaded { charge: shown, ..loaded },
            _ => loaded,
        }
    }

    /// Adds the cycles since `since` to cost slot `slot` as one call.
    fn count(&mut self, slot: usize, since: u64) {
        self.cost[slot].0 += crate::stats::cycles().saturating_sub(since);
        self.cost[slot].1 += 1;
    }

    fn read_weapon(&mut self, view: &FrameView, screen: &Screen, origin: (i32, i32), full_map: bool, bar_right: Option<i32>, now_ms: u64) {
        // An attempt counts whether or not a label shows: at most one per `WEAPON_RECHECK_MS`.
        self.last_weapon_read = Some(now_ms);
        let c = crate::stats::cycles();
        // Under the full map the bar collapses and the gunner's box moves down; the loader's strip
        // is not there.
        let label = if full_map {
            read_weapon_box_among_on_screen(view, Some(screen), (origin.0, origin.1 + mtc_vision::loading::FULL_MAP_WEAPON_SHIFT), &self.reader, &self.labels)
        } else {
            read_weapon_label_among_on_screen(view, Some(screen), origin, &self.reader, &self.labels)
        };
        // None above the bar with the bar found: the column right of it, read back from the next
        // read on when this one does not reach it.
        let label = match (label, bar_right) {
            (Some(label), _) => {
                self.column_right = None;
                Some(label)
            }
            (None, Some(right)) => {
                self.column_right = Some(right - origin.0 + mtc_vision::loading::COLUMN_GAP + mtc_vision::loading::COLUMN_BOX_WIDEST);
                read_weapon_column_among_on_screen(view, Some(screen), origin, right, &self.reader, &self.labels)
            }
            (None, None) => None,
        };
        let in_column = self.column_right.is_some();
        if label.is_some() && in_column != self.said.1 {
            self.said.1 = in_column;
            log::info!("Weapon box: {}", if in_column { "read in the column right of the ammo bar" } else { "read above the ammo bar again" });
        }
        self.count(1, c);
        let (Some(ammo), Some(label)) = (&self.ammo, label) else { return };
        // A label with glyphs that could not be read (`?`) is partly covered or too soft to trust,
        // whether switching away from a weapon or adopting the first one after a bar change.
        if label.contains('?') {
            return;
        }
        crate::diag::note(crate::diag::Event::Health(crate::diag::Health::WeaponLabel(ammo.weapon_for_label(&label).is_some())));
        // The label cut off (as while the 2S33 loads) is the same weapon, not a switch.
        if self.vehicle_label.as_deref().is_some_and(|current| mtc_ammo::cut_off_label(&label, current)) {
            return;
        }
        // Two misreadings of one gun name the same data weapon: not a switch ("165 mm L941" and
        // "165 mm 29A1" for the AVRE's "165 mm L9A1" used to reset its loaded shell).
        if let (Some(current), Some(ammo)) = (self.vehicle_label.as_deref(), &self.ammo)
            && let Some(weapon) = ammo.weapon_for_label(&label)
            && ammo.weapon_for_label(current) == Some(weapon)
        {
            self.label_change = None;
            return;
        }
        // A label of the current calibre naming no weapon is the current one partly covered: a game
        // notice ("Match progression bonus") over "220 mm TOS-1A" read "220 mm T6" and reset the
        // loading five times in one match.
        if let (Some(current), Some(ammo)) = (self.vehicle_label.as_deref(), &self.ammo)
            && mtc_ammo::same_calibre(&label, current)
            && ammo.weapon_for_label(&label).is_none()
        {
            return;
        }
        match &self.vehicle_label {
            Some(current) if !mtc_ammo::same_weapon_label(current, &label) => {
                // Ignore arbitrary non-weapon text (such as a game notice pill overlapping the
                // weapon box) rather than clearing the active weapon and manual picks.
                if !looks_like_weapon(ammo, &label) {
                    return;
                }
                let reads = match &self.label_change {
                    Some((pending, n)) if mtc_ammo::same_weapon_label(pending, &label) => n + 1,
                    _ => 1,
                };
                if reads < LABEL_SWITCH_READS {
                    self.label_change = Some((label, reads));
                    return;
                }
                self.switch_weapon(&label);
            }
            Some(_) => self.label_change = None,
            None => {
                if !looks_like_weapon(ammo, &label) {
                    note_unreadable_label(&label, self.weapon.is_some());
                    return;
                }
                self.vehicle_label = Some(label.clone());
            }
        }
        self.weapon_label = Some(label);
        self.decide_weapon();
    }

    /// A menu read checked against the weapon's shell slots (`checked_menu`): those of the open bar
    /// on the same read, one card each, or none. A change of its card count, or the menu dropped,
    /// is logged when it differs from the last one.
    fn checked_menu(&mut self, view: &FrameView, origin: (i32, i32), menu: Option<Menu>, slots: Option<usize>) -> Option<Menu> {
        let read = menu.as_ref().map(|m| m.cards.len())?;
        let checked = mtc_vision::loading::checked_menu(view, origin, menu, slots);
        let now = checked.as_ref().map(|m| m.cards.len());
        if now != Some(read) && self.recount != Some((read, slots, now)) {
            let known = slots.map_or("unknown".to_owned(), |k| k.to_string());
            let outcome = now.map_or("not used".to_owned(), |n| format!("read again as {n}"));
            log::info!("Loading menu: {read} cards counted, the weapon's shell slots {known}: {outcome}");
        }
        self.recount = Some((read, slots, now));
        checked
    }

    /// The gunner's bar on this read against the one the weapon in use was seen with: another
    /// layout drops the weapon until the label decides one again. Bars of one cell are left out:
    /// the loader's single box, or a bar whose keys did not read.
    fn check_weapon_bar(&mut self, layout: Option<BarLayout>) {
        let (Some(layout), Some(weapon)) = (layout.filter(|l| l.cells >= 2), self.weapon.as_deref()) else { return };
        match self.weapon_bar {
            None => self.weapon_bar = Some(layout),
            Some(seen) if (seen.cells, seen.shell_slots) != (layout.cells, layout.shell_slots) => {
                log::info!("Ammo bar: {} of {} cells where {weapon} showed {} of {}: another weapon, not decided until its name reads", layout.shell_slots, layout.cells, seen.shell_slots, seen.cells);
                self.vehicle_label = None;
                self.forget_weapon();
            }
            Some(_) => {}
        }
    }

    /// Another weapon on screen (another vehicle or seat): the old weapon's cards, charges and
    /// loaded shell go, and nothing shows until the new one is decided.
    fn switch_weapon(&mut self, label: &str) {
        log::info!("Weapon changed: screen \"{label}\" (before \"{}\")", self.vehicle_label.as_deref().unwrap_or(""));
        self.vehicle_label = Some(label.to_owned());
        self.forget_weapon();
    }

    /// The weapon, its cards, charges and loaded shell gone: nothing shows until one is decided.
    fn forget_weapon(&mut self) {
        self.weapon_label = None;
        self.label_change = None;
        self.weapon = None;
        self.weapon_bar = None;
        self.artillery = false;
        self.cards.clear();
        self.last_selected.clear();
        self.layout = None;
        self.last_text = None;
        self.last_icon = None;
        self.reported_charges.clear();
        self.current = None;
        self.shell_source = None;
        self.tracker = LoadingTracker::default();
        self.loader = None;
        self.loader_pending = None;
        self.menu = None;
        self.bar_loaded = None;
        self.bar_pending = None;
        self.fired = false;
        self.fired_reads = 0;
        self.open_bar = None;
        self.count = None;
        self.count_new = None;
        self.rounds.clear();
        self.lit_since_shot = false;
        self.last_lit_ms = None;
        self.awaiting_load = false;
        self.reload_seen = false;
        self.lit_run_from = None;
        self.menu_was_shown = false;
        self.charge_unread.clear();
        self.loaded_at = None;
        self.manual.clear();
        self.manual_next = None;
        self.manual_charge = None;
        self.weapon_by_hand = false;
        self.chosen = None;
    }

    /// The shot of a screen change (`by_screen`: the last read with the slot lit, the first read
    /// since without): at the first F press that the change can follow (`SHOWN_AFTER_MS`: a
    /// player pressing again and again fires with the first press the gun takes), or failing that
    /// the last press before the change within `FIRE_CONFIRM_MS` (F is the only key that fires,
    /// and the slot may stay lit after the shot: 0.8–1.4 s on the Centurion AVRE and now and then
    /// 0.65 s on the 2S33, going by where those shots' X appeared); presses with the countdown
    /// well short of its end only when no other fits. The key's time is the shot's. With no press,
    /// none when presses come through (`keys_live`), else between the screen's reads. Every press
    /// up to now is spent.
    fn timed_by_key(&mut self, by_screen: (u64, u64), now_ms: u64) -> Option<(u64, u64)> {
        let (lit, change) = by_screen;
        let (soonest, latest) = SHOWN_AFTER_MS;
        self.shot_keyed = false;
        let open: Vec<Press> = self.fire_keys.iter().filter(|p| Self::open(p.at, p.until, now_ms)).copied().collect();
        let before = |p: &&Press| p.at + soonest <= change;
        let key = open
            .iter()
            .filter(|p| !p.cannot_fire)
            .find(|p| before(p) && p.at + latest > lit)
            .or_else(|| open.iter().filter(|p| !p.cannot_fire).filter(before).last())
            .or_else(|| open.iter().filter(before).last())
            .or_else(|| open.last())
            .map(|p| p.at);
        self.fire_keys.retain(|p| p.at > now_ms);
        self.shot_keyed = key.is_some();
        match key {
            Some(k) => Some((k, k)),
            None if self.keys_live => None,
            None => Some(by_screen),
        }
    }

    /// For a screen change taken as no shot: the F presses received in the last `FIRE_CONFIRM_MS`
    /// and how early a press may be to count. It tells a press that never reached the HUD from one
    /// that came too early for the rule (a shot fired between two loading reads once went
    /// unrecorded although the recorder logged three F presses).
    fn no_key_note(&self, by_screen: (u64, u64), now_ms: u64) -> String {
        let recent: Vec<String> = self.fire_keys.iter().filter(|p| Self::open(p.at, p.until, now_ms)).map(|p| format!("{} ms ago", now_ms - p.at)).collect();
        let earliest = (by_screen.0.saturating_sub(SHOWN_AFTER_MS.1) as i64 - now_ms as i64).unsigned_abs();
        if recent.is_empty() {
            format!("; no F in these {FIRE_CONFIRM_MS} ms")
        } else {
            format!("; F received: {}, a shot counts from {earliest} ms ago at the earliest (last lit less {} ms)", recent.join(", "), SHOWN_AFTER_MS.1)
        }
    }

    fn key_note(&self, now_ms: u64) -> String {
        match self.shot {
            Some((a, _)) if self.shot_keyed => format!(" (confirmed on screen {} ms after F)", now_ms.saturating_sub(a)),
            _ => " (no F received, recorded from the screen)".to_owned(),
        }
    }

    /// The weapon from the label and the card names read (a converted weapon differs from the
    /// original by a letter; its cards tell them apart).
    fn decide_weapon(&mut self) {
        let (Some(ammo), Some(label)) = (&self.ammo, &self.weapon_label) else { return };
        let names: Vec<&str> = self.cards.iter().flatten().map(|c| c.name.as_str()).collect();
        let c = crate::stats::cycles();
        let decided = ammo.weapon_for_menu(label, &names, self.cards.len());
        let cycles = crate::stats::cycles().saturating_sub(c);
        self.cost[2].0 += cycles;
        self.cost[2].1 += 1;
        let Some(weapon) = decided else {
            if !label.contains('?') {
                crate::diag::note(crate::diag::Event::UnknownLabel(label.clone()));
            }
            note_unreadable_label(label, self.weapon.is_some());
            return;
        };
        // A gun picked by hand stands while this label is on screen.
        if self.weapon_by_hand {
            return;
        }
        // No card read yet, or none that fits a shell of a weapon the label can name (the menu
        // fading in after a shot reads as one garbled card for a frame): a label that can name the
        // weapon in use keeps it (a converted weapon shows the original's label, and its cards
        // decided it before).
        let cards_fit = !names.is_empty() && ammo.cards_fit_label(label, &names);
        if !cards_fit && self.weapon.as_deref().is_some_and(|w| w != weapon && ammo.label_weapons(label).contains(&w)) {
            return;
        }
        let mut repick = None;
        if self.weapon.as_deref() != Some(weapon) {
            log::info!("Weapon: {weapon} (screen \"{label}\", cards {names:?})");
            crate::diag::note(crate::diag::Event::Weapon(weapon.to_owned()));
            // Another weapon (another vehicle) has other cards; a correction by the cards keeps them.
            if self.weapon.is_some() && names.is_empty() {
                self.cards.clear();
                self.last_selected.clear();
            }
            // When cards refine a shared-label variant (e.g. 152mm 2A64 -> 152mm 2A64M under the
            // same screen box), keep the active loaded slot/charge to re-pick under the refined
            // weapon; on an actual switch to a different weapon, drop all stale shell state.
            let refined = cards_fit
                && self.weapon.as_deref().is_some_and(|prev| ammo.label_weapons(label).contains(&prev));
            repick = refined
                .then(|| {
                    self.current
                        .as_ref()
                        .map(|c| {
                            let charge = match c.shell.charge() {
                                Some(ChargeLevel::Low) => SlotCharge::Selected(Charge::Low),
                                Some(ChargeLevel::Medium) => SlotCharge::Selected(Charge::Medium),
                                Some(ChargeLevel::High) => SlotCharge::Selected(Charge::High),
                                None => SlotCharge::None,
                            };
                            (Loaded { slot: c.slot, charge }, c.charge_known)
                        })
                        .or_else(|| self.bar_loaded.map(|b| (b.loaded, true)))
                })
                .flatten();
            if self.weapon.is_some() || self.current.as_ref().is_some_and(|c| c.weapon != weapon) {
                self.current = None;
                self.chosen = None;
                self.shell_source = None;
                self.bar_loaded = None;
                self.bar_pending = None;
                self.loaded_at = None;
                self.manual.clear();
                self.manual_next = None;
                self.manual_charge = None;
            }
            self.weapon = Some(weapon.to_owned());
            self.weapon_bar = None;
            self.count = None;
            self.count_new = None;
        }
        // The decided weapon, not the label as read (a misread label decides nothing).
        let artillery = mtc_ammo::is_artillery_weapon(weapon);
        if artillery != self.artillery {
            if !artillery {
                log::info!("Weapon {weapon} is not artillery: no HUD");
            }
            self.artillery = artillery;
        }
        if let Some((loaded, charge_known)) = repick {
            self.note_loading(loaded, charge_known);
            self.pick(loaded, charge_known);
        }
        self.pick_only_shell();
    }

    /// A weapon with one shell and no charges in the data: that shell is the one fired, known as
    /// soon as the weapon is, without waiting for its card or the ammo bar (a rocket pod sat in
    /// already loaded shows neither). Several shells that fly alike still wait for the bar's icon,
    /// which tells their names apart.
    fn pick_only_shell(&mut self) {
        if self.current.is_some() || !self.artillery {
            return;
        }
        let (Some(ammo), Some(weapon)) = (&self.ammo, &self.weapon) else { return };
        let [shell] = ammo.shells(weapon) else { return };
        if shell.charge().is_some() {
            return;
        }
        log::info!("Shell from the data: {weapon} has one shell, {}", shell.name);
        self.current = Some(ShellPick {
            weapon: weapon.clone(),
            slot: 0,
            shell: shell.clone(),
            family: vec![shell.clone()],
            by_hand: false,
            charge_known: true,
            charge_by_hand: false,
            ambiguous_kind: false,
            candidates: Vec::new(),
            source: Some("data"),
        });
        self.shell_source = Some("data");
    }

    /// Card text (and card shell icons when a weapon carries more than one shell type) when the
    /// cards first show or a card's charge changed since it was read.
    fn read_texts(&mut self, view: &FrameView, screen: &Screen, origin: (i32, i32), menu: &Menu, settled: bool, now_ms: u64) {
        let layout = (menu.seat, menu.cards.len());
        if self.layout.is_some_and(|(_, n)| n != layout.1) {
            // Other cards (another weapon, or a frame caught mid-fade): read them again.
            self.cards.clear();
            self.last_selected.clear();
        }
        self.layout = Some(layout);
        self.cards.resize_with(menu.cards.len(), || None);
        let charges = self.tracker.charges().to_vec();
        let known = self.weapon.is_some();
        let due = |t: Option<u64>| t.is_none_or(|t| now_ms.saturating_sub(t) >= TEXT_INTERVAL_MS);
        // Card names compared with the names the cards can show: the decided weapon's shells, or
        // those of every weapon the label can name (a conversion's cards decide between them).
        let weapons: Vec<String> = match (&self.weapon, &self.weapon_label, &self.ammo) {
            (Some(w), _, _) => vec![w.clone()],
            (None, Some(label), Some(ammo)) => ammo.label_weapons(label).into_iter().map(str::to_owned).collect(),
            _ => Vec::new(),
        };
        let weapons: Vec<&str> = weapons.iter().map(String::as_str).collect();
        let ammo = self.ammo.as_ref();
        let weapon_kinds: Vec<&str> = ammo.map_or_else(Vec::new, |a| {
            let mut k: Vec<&str> = weapons.iter().flat_map(|w| a.shells(w).iter().map(|s| s.kind.as_str())).collect();
            k.sort_unstable();
            k.dedup();
            k
        });
        let need_icon = weapon_kinds.len() >= 2;
        // A card not read yet, not yet matched with its VEL, or whose charge changed, or any while
        // the weapon is not decided.
        let stale = self.cards.iter().zip(&charges).any(|(c, &now)| {
            c.as_ref().is_none_or(|c| !c.matched || c.velocity.is_none() || (c.charge != now && now != SlotCharge::Unknown))
        });
        let stale_icon = need_icon && self.cards.iter().any(|c| c.as_ref().is_some_and(|c| c.icon_kind.is_none()));
        if !stale && known {
            if stale_icon && due(self.last_icon) {
                self.last_icon = Some(now_ms);
                let c = crate::stats::cycles();
                for (i, slot) in self.cards.iter_mut().enumerate() {
                    if let Some(card) = slot.as_mut()
                        && card.icon_kind.is_none()
                    {
                        card.icon_kind = self.icons.read_card_among(view, origin, menu, i, Some(&weapon_kinds)).map(|m| m.kind);
                    }
                }
                self.count(0, c);
            }
            return;
        }
        if !due(self.last_text) {
            return;
        }
        self.last_text = Some(now_ms);
        if need_icon {
            self.last_icon = Some(now_ms);
        }
        let c = crate::stats::cycles();
        let velocities = || ammo.map_or_else(Vec::new, |a| a.card_velocities(&weapons));
        let candidates = |velocity| ammo.map_or_else(Vec::new, |a| a.card_texts(&weapons, velocity));
        let texts = read_card_texts_among(view, origin, menu, &self.reader, &velocities, &candidates, screen);
        // A card reads when its name matched a shell of the weapon and its VEL value read.
        let read = texts.iter().filter(|t| t.matched.is_some() && t.velocity.is_some()).count();
        let named = texts.iter().filter(|t| t.matched.is_some()).count();
        let valued = texts.iter().filter(|t| t.velocity.is_some()).count();
        // VEL values read at this size but no name matched the decided weapon's shells: the cards
        // are another weapon's (a conversion decided before its cards read), no measure of health.
        let maybe_other = known && named == 0 && valued * 2 >= texts.len();
        if settled && !weapons.is_empty() && ammo.is_some() && !maybe_other {
            self.text_health = Some((texts.len(), read));
        }
        for (i, ((slot, text), &charge)) in self.cards.iter_mut().zip(texts).zip(&charges).enumerate() {
            let prev_icon = slot.as_ref().and_then(|c| c.icon_kind);
            let icon_kind = prev_icon.or_else(|| need_icon.then(|| self.icons.read_card_among(view, origin, menu, i, Some(&weapon_kinds)).map(|m| m.kind)).flatten());
            // A card read against the weapon's shells with its VEL value stays until its charge
            // changes: the read again is for the cards that did not read.
            if let Some(existing) = slot.as_mut()
                && existing.matched
                && existing.velocity.is_some()
                && (existing.charge == charge || charge == SlotCharge::Unknown)
            {
                existing.icon_kind = icon_kind;
                continue;
            }
            let matched = text.matched.is_some();
            if let Some(name) = text.name.filter(|n| n.len() >= 2) {
                *slot = Some(CardRead { name, velocity: text.velocity, charge, matched, icon_kind });
            }
        }
        self.count(0, c);
    }

    fn report_charges(&mut self) {
        let charges = self.tracker.charges();
        if charges != self.reported_charges.as_slice() && !charges.contains(&SlotCharge::Unknown) {
            let list: Vec<String> = charges.iter().enumerate().map(|(i, &c)| format!("#{} {}", i + 1, charge_name(c))).collect();
            log::info!("Charges: {}", list.join(" · "));
            self.reported_charges = charges.to_vec();
        }
    }

    /// The shells a loaded slot can be: one ballistic choice, or empty when not decided.
    fn candidates(&self, loaded: Loaded) -> Vec<&Shell> {
        let candidates = self.card_shells(loaded);
        if same_ballistics(&candidates) { candidates } else { Vec::new() }
    }

    /// Every shell the slot's card can be at its charge, flying alike or not: by its name,
    /// velocity and charge, less the kinds other cards of the menu are known to be (a menu holds
    /// each shell once: beside the card "M107", the HE M107, "M107 High..." is the VT or PF one).
    fn card_shells(&self, loaded: Loaded) -> Vec<&Shell> {
        let shells_of = |slot: usize, charge: SlotCharge| -> Vec<&Shell> {
            let (Some(ammo), Some(weapon), Some(Some(card))) = (&self.ammo, &self.weapon, self.cards.get(slot)) else {
                return Vec::new();
            };
            let velocity = card.velocity.filter(|_| card.charge == charge);
            let shells = ammo.card_candidates(weapon, &card.name, velocity, level(charge));
            if let Some(kind) = card.icon_kind {
                let by_icon: Vec<&Shell> = shells.iter().copied().filter(|s| s.kind == kind).collect();
                if !by_icon.is_empty() {
                    return by_icon;
                }
            }
            shells
        };
        // Even shells that fly alike at this charge: their families may not at the others.
        let shells = shells_of(loaded.slot, loaded.charge);
        if shells.is_empty() {
            // The card not read, or read as no name of the weapon's (small text: the Centurion
            // AVRE's "L33A1" read "AP"): what the data leaves. When a card name was read and
            // matched nothing, only fall back if every shell of the weapon flies alike so a
            // multi-shell gun never adopts its lone uncharged shell for another weapon's card.
            let card_read = self.cards.get(loaded.slot).is_some_and(Option::is_some);
            let all_alike = self.ammo.as_ref().zip(self.weapon.as_ref()).is_some_and(|(a, w)| {
                let all: Vec<&Shell> = a.shells(w).iter().collect();
                !all.is_empty() && same_ballistics(&all)
            });
            if !card_read || all_alike {
                return self.alike_at(loaded.charge);
            }
            return Vec::new();
        }
        if shells.len() < 2 {
            return shells;
        }
        let taken: Vec<String> = (0..self.cards.len())
            .filter(|&slot| slot != loaded.slot)
            .filter_map(|slot| {
                let card = self.cards[slot].as_ref()?;
                let theirs = shells_of(slot, card.charge);
                let kind = theirs.first()?.base_name();
                theirs.iter().all(|s| s.base_name() == kind).then_some(kind)
            })
            .collect();
        let left: Vec<&Shell> = shells.iter().copied().filter(|s| !taken.contains(&s.base_name())).collect();
        if left.is_empty() { shells } else { left }
    }

    /// Makes the slot's shell the current one, when it is known; whether it was. `charge_known`:
    /// the charge was read for this loading (else the shell is found by the charge last seen and
    /// its charge shown as unknown).
    fn pick(&mut self, loaded: Loaded, charge_known: bool) -> bool {
        let mut candidates = self.candidates(loaded);
        let mut charge_known = charge_known;
        // A keyed-charge rocket's loading card carries no charge column (loaded with no charge):
        // when the card names one shell family whose charges fly apart, adopt that family with
        // unknown charge until the ammo bar reads its capsule.
        if candidates.is_empty() && loaded.charge == SlotCharge::None {
            let family = self.card_shells(loaded);
            if let Some(first) = family.first()
                && family.iter().all(|s| s.charge().is_some() && s.base_name() == first.base_name())
            {
                let chosen = self
                    .last_selected
                    .get(loaded.slot)
                    .copied()
                    .flatten()
                    .and_then(level)
                    .and_then(|c| family.iter().copied().find(|s| s.charge() == Some(c)))
                    .or_else(|| family.iter().copied().min_by_key(|s| s.charge().map(|c| c as u8)));
                if let Some(shell) = chosen {
                    candidates = vec![shell];
                    charge_known = false;
                }
            }
        }
        let variants = ambiguous_variants(&candidates);
        let ambiguous_kind = variants.len() >= 2;
        // Fuze variants (HE, VT, PF) fly alike: one stands for them.
        let (Some(shell), Some(ammo), Some(weapon)) = (stand_in(candidates.iter().copied()), &self.ammo, &self.weapon) else { return false };
        let pick = ShellPick {
            weapon: weapon.clone(),
            slot: loaded.slot,
            shell: (*shell).clone(),
            family: ammo.charge_family(weapon, shell).into_iter().cloned().collect(),
            by_hand: false,
            charge_known: charge_known || shell.charge().is_none(),
            charge_by_hand: false,
            ambiguous_kind,
            candidates: variants,
            source: Some(if self.cards.get(loaded.slot).is_some_and(Option::is_some) { "card" } else { "data" }),
        };
        self.shell_source = pick.source;
        if self.current.as_ref() != Some(&pick) {
            self.current = Some(pick);
        }
        true
    }

    /// The slot's charge was read on the last menu read (the game keeps each card's charge, so a
    /// charge read long before still stands; one remembered past an unread column may not).
    fn charge_read(&self, slot: usize) -> bool {
        !self.charge_unread.get(slot).copied().unwrap_or(false)
    }

    /// A slot seen loading or loaded: the slot the player's picks go to. A shell picked before any
    /// was seen goes to this one.
    fn note_loading(&mut self, loaded: Loaded, charge_known: bool) {
        self.loaded_at = Some((loaded, charge_known));
        if let Some(name) = self.manual_next.take() {
            self.set_slot_pick(loaded.slot, Some(name));
        }
    }

    fn set_slot_pick(&mut self, slot: usize, shell: Option<String>) {
        if self.manual.len() <= slot {
            self.manual.resize(slot + 1, None);
        }
        self.manual[slot] = shell;
    }

    /// The slot the player's picks go to (`None`: none seen loading yet).
    fn pick_slot(&self) -> Option<usize> {
        self.loaded_at.map(|(l, _)| l.slot)
    }

    /// The shell picked by hand for that slot.
    fn slot_pick(&self) -> Option<&String> {
        match self.pick_slot() {
            Some(slot) => self.manual.get(slot).and_then(Option::as_ref),
            None => self.manual_next.as_ref(),
        }
    }

    /// What was read for the slot the picks go to: the shell (name without its charge) and its
    /// charge, when known.
    fn read_for_slot(&self) -> (Option<String>, Option<ChargeLevel>) {
        let slot = self.pick_slot();
        match self.current.as_ref().filter(|c| Some(c.slot) == slot) {
            Some(c) => (Some(c.shell.base_name()), c.loaded_charge()),
            None => (None, self.loaded_at.filter(|&(_, known)| known).and_then(|(l, _)| level(l.charge))),
        }
    }

    /// The current shell with the player's picks over what was read: the shell picked for the
    /// slot, at the charge read or picked for this shot. With no slot seen loading yet, a pick
    /// stands for whatever is loaded.
    fn apply_manual(&mut self) {
        self.chosen = None;
        let slot = self.pick_slot();
        let picked = self.slot_pick().cloned();
        let charge = self.manual_charge.filter(|&(s, _)| s == slot).map(|(_, c)| c);
        if picked.is_none() && charge.is_none() {
            return;
        }
        let (Some(ammo), Some(weapon)) = (&self.ammo, &self.weapon) else { return };
        let (read_shell, read_charge) = self.read_for_slot();
        let Some(base) = picked.clone().or(read_shell) else { return };
        let shells: Vec<&Shell> = ammo.shells(weapon).iter().filter(|s| s.base_name() == base).collect();
        let charged = shells.iter().any(|s| s.charge().is_some());
        let want = charge.or(read_charge);
        let shell = match want {
            Some(c) if charged => shells.iter().find(|s| s.charge() == Some(c)).or(shells.first()),
            _ => shells.first(),
        };
        let Some(shell) = shell else { return };
        let keep_ambiguous = picked.is_none()
            && self.current.as_ref().is_some_and(|c| Some(c.slot) == slot && c.ambiguous_kind);
        let variants = if keep_ambiguous {
            self.current.as_ref().map_or_else(Vec::new, |c| c.candidates.clone())
        } else {
            Vec::new()
        };
        self.chosen = Some(ShellPick {
            weapon: weapon.clone(),
            slot: slot.unwrap_or_default(),
            shell: (*shell).clone(),
            family: ammo.charge_family(weapon, shell).into_iter().cloned().collect(),
            by_hand: picked.is_some(),
            charge_known: !charged || shell.charge().is_some() && shell.charge() == want,
            charge_by_hand: charge.is_some(),
            ambiguous_kind: keep_ambiguous,
            candidates: variants,
            source: if picked.is_some() { Some("hand") } else { self.shell_source },
        });
    }

    /// A row of the shell or charge list was clicked: the pick taken (paging is the caller's).
    pub fn pick_from_list(&mut self, pick: &MenuPick) {
        match pick {
            MenuPick::Auto => self.set_manual_shell(None),
            MenuPick::Shell(name) => self.set_manual_shell(Some(name.clone())),
            MenuPick::Gun(name) => self.set_manual_weapon(name),
            MenuPick::Charge(index) => self.set_manual_charge(index.map(|i| ChargeLevel::ALL[usize::from(i.min(2))])),
            MenuPick::More(_) | MenuPick::Back(_) => {}
        }
        self.apply_manual();
    }

    /// The seat the loading UI showed at the last read: the menu's, else the gunner's bar seen
    /// lately, else the loader's layout.
    fn seat(&self) -> Option<&'static str> {
        let now = self.last_full_read?;
        let recent = |t: u64, within: u64| now.saturating_sub(t) <= within;
        match &self.menu {
            Some((menu, at)) if recent(*at, 2 * READ_INTERVAL_MS) => Some(if menu.seat == MenuSeat::Gunner { "gunner" } else { "loader" }),
            _ if self.gunner_seen.is_some_and(|t| recent(t, GUNNER_SEEN_MS)) => Some("gunner"),
            _ if self.loader.is_some_and(|(_, t)| recent(t, LOADER_SEEN_MS)) => Some("loader"),
            _ => None,
        }
    }

    /// The shell picked for the slot the picks go to (`None`: as read again).
    fn set_manual_shell(&mut self, shell: Option<String>) {
        let slot = self.pick_slot();
        let (read, _) = self.read_for_slot();
        let card = slot.and_then(|s| self.cards.get(s)).and_then(Option::as_ref).map(|c| c.name.clone());
        match slot {
            Some(s) => self.set_slot_pick(s, shell.clone()),
            None => self.manual_next = shell.clone(),
        }
        let at = slot.map_or("the next slot loaded".to_owned(), |s| format!("slot {}", s + 1));
        log::info!("Shell picked by hand: {} for {at} (read {}, card {})", shell.as_deref().unwrap_or("Auto"), read.as_deref().unwrap_or("nothing"), card.as_deref().unwrap_or("not read"));
        crate::diag::note(crate::diag::Event::ManualPick(crate::diag::ManualPick { what: "shell", weapon: self.weapon.clone(), slot: slot.map(|s| s as u32 + 1), picked: shell, read, card, seat: self.seat(), source: self.shell_source }));
    }

    /// This shot's charge picked (`None`: as read again).
    fn set_manual_charge(&mut self, charge: Option<ChargeLevel>) {
        let slot = self.pick_slot();
        let (_, read) = self.read_for_slot();
        self.manual_charge = charge.map(|c| (slot, c));
        log::info!("Charge picked by hand: {} (read {})", charge.map_or("Auto", charge_word), read.map_or("nothing", charge_word));
        let picked = charge.map(|c| charge_word(c).to_owned());
        crate::diag::note(crate::diag::Event::ManualPick(crate::diag::ManualPick { what: "charge", weapon: self.weapon.clone(), slot: slot.map(|s| s as u32 + 1), picked, read: read.map(|c| charge_word(c).to_owned()), card: None, seat: self.seat(), source: self.shell_source }));
    }

    /// The gun picked by hand: its cards read and its shells listed from now on, until another
    /// weapon's label is read.
    fn set_manual_weapon(&mut self, weapon: &str) {
        log::info!("Gun picked by hand: {weapon} (recognised {}, label {})", self.weapon.as_deref().unwrap_or("none"), self.weapon_label.as_deref().unwrap_or("not read"));
        crate::diag::note(crate::diag::Event::ManualPick(crate::diag::ManualPick { what: "gun", weapon: Some(weapon.to_owned()), slot: None, picked: Some(weapon.to_owned()), read: self.weapon.clone(), card: self.weapon_label.clone(), seat: self.seat(), source: None }));
        if self.weapon.as_deref() != Some(weapon) {
            // The other gun's shells, cards and bar reading go: read again as this gun's.
            self.weapon_bar = None;
            self.manual.clear();
            self.manual_next = None;
            self.manual_charge = None;
            self.current = None;
            self.shell_source = None;
            self.cards.clear();
            self.last_selected.clear();
            self.last_text = None;
            self.last_icon = None;
            self.bar_loaded = None;
            self.bar_pending = None;
            self.loaded_at = None;
            self.count = None;
            self.count_new = None;
        }
        self.weapon = Some(weapon.to_owned());
        self.weapon_by_hand = true;
        self.artillery = mtc_ammo::is_artillery_weapon(weapon);
        self.pick_only_shell();
    }

    /// The page the shell list opens on: the shells, or the guns while no gun is known.
    pub fn first_page(&self) -> ListPage {
        if self.weapon.is_some() { ListPage::Shells } else { ListPage::Guns(0) }
    }

    /// Every artillery gun with shells in the data, for the gun list: those of the calibre the
    /// weapon label reads first, then by calibre.
    fn gun_order(&self) -> Vec<String> {
        let Some(ammo) = &self.ammo else { return Vec::new() };
        let read = [self.weapon_label.as_deref(), self.vehicle_label.as_deref(), self.weapon.as_deref()].into_iter().flatten().find_map(mtc_ammo::calibre);
        let mut guns: Vec<(bool, u32, &str)> = ammo.artillery_weapons().into_iter().map(|g| {
            let calibre = mtc_ammo::calibre(g);
            (read.is_none() || calibre != read, calibre.unwrap_or(u32::MAX), g)
        }).collect();
        guns.sort_unstable();
        guns.into_iter().map(|(_, _, g)| g.to_owned()).collect()
    }

    /// The shell list on `page` (`None` with no ammunition data): "Auto" with what was read, the
    /// gun's shells with their icons, another gun; or a page of guns with what carries them.
    pub fn shell_list(&self, page: ListPage, open: bool) -> Option<PanelMenu> {
        let ammo = self.ammo.as_ref()?;
        let picked = self.slot_pick();
        let row = |label: String, kind: Option<String>, detail: Option<String>, current: bool, pick: MenuPick| MenuItem { label, kind, detail, current, pick };
        let mut items = Vec::new();
        // With no gun known the list is the guns'.
        let page = match (page, &self.weapon) {
            (ListPage::Shells, None) => ListPage::Guns(0),
            (page, _) => page,
        };
        match page {
            ListPage::Shells => {
                let weapon = self.weapon.as_ref()?;
                let read = self.current.as_ref().filter(|c| Some(c.slot) == self.pick_slot()).map(ShellPick::display_name);
                items.push(row(mtc_overlay::lang::t("common.auto").into(), None, Some(read.map_or(mtc_overlay::lang::t("menu.not_read").to_owned(), |r| mtc_overlay::lang::tf("menu.read", &[&r]))), picked.is_none(), MenuPick::Auto));
                let mut listed: Vec<String> = Vec::new();
                for shell in ammo.shells(weapon) {
                    let base = shell.base_name();
                    if !listed.contains(&base) {
                        items.push(row(base.clone(), Some(shell.kind.clone()), None, picked == Some(&base), MenuPick::Shell(base.clone())));
                        listed.push(base);
                    }
                }
                items.push(row(mtc_overlay::lang::t("menu.other_gun").into(), None, None, false, MenuPick::More(0)));
            }
            ListPage::Guns(start) => {
                let guns = self.gun_order();
                if start > 0 {
                    items.push(row(mtc_overlay::lang::t("menu.back").into(), None, None, false, MenuPick::Back(Some(start.saturating_sub(GUNS_PER_PAGE)))));
                } else if self.weapon.is_some() {
                    items.push(row(mtc_overlay::lang::t("menu.shells").into(), None, None, false, MenuPick::Back(None)));
                }
                for gun in guns.iter().skip(start).take(GUNS_PER_PAGE) {
                    let detail = mtc_ammo::carriers(gun).first().cloned();
                    items.push(row(gun.clone(), None, detail, self.weapon.as_deref() == Some(gun.as_str()), MenuPick::Gun(gun.clone())));
                }
                if guns.len() > start + GUNS_PER_PAGE {
                    items.push(row(mtc_overlay::lang::t("menu.more_guns").into(), None, None, false, MenuPick::More(start + GUNS_PER_PAGE)));
                }
            }
        }
        Some(PanelMenu { open, items, manual: picked.is_some() })
    }

    /// The charge list for the current shell (`None` when it has no charges): "Auto" with the
    /// charge read, then each charge.
    pub fn charge_list(&self, open: bool) -> Option<PanelMenu> {
        let shell = self.shell()?;
        if shell.shell.charge().is_none() {
            return None;
        }
        let slot = self.pick_slot();
        let picked = self.manual_charge.filter(|&(s, _)| s == slot).map(|(_, c)| c);
        let (_, read) = self.read_for_slot();
        let mut items = vec![MenuItem { label: mtc_overlay::lang::t("common.auto").into(), kind: None, detail: Some(read.map_or(mtc_overlay::lang::t("menu.not_read").to_owned(), |c| mtc_overlay::lang::tf("menu.read", &[&charge_word(c)]))), current: picked.is_none(), pick: MenuPick::Charge(None) }];
        for member in &shell.family {
            let Some(c) = member.charge() else { continue };
            items.push(MenuItem { label: charge_word(c).into(), kind: None, detail: None, current: picked == Some(c), pick: MenuPick::Charge(Some(c as u8)) });
        }
        Some(PanelMenu { open, items, manual: picked.is_some() })
    }

    /// "slot 2 · High · M107 High Charge · 684 m/s", or the slot and charge when the shell is not
    /// known.
    fn describe(&self, loaded: Loaded) -> String {
        let plain = format!("slot {} · {}", loaded.slot + 1, charge_name(loaded.charge));
        let candidates = self.candidates(loaded);
        let variants = ambiguous_variants(&candidates);
        match stand_in(candidates.iter().copied()) {
            Some(shell) if variants.len() >= 2 => {
                let full_names: Vec<String> = candidates.iter().map(|s| s.name.clone()).collect();
                let label = format_ambiguous_names(&full_names);
                format!("{plain} · {label} ({} with the same trajectory) · {:.0} m/s", candidates.len(), shell.velocity)
            }
            Some(shell) => {
                let alike = if candidates.len() > 1 { format!(" (and {} with the same trajectory)", candidates.len() - 1) } else { String::new() };
                format!("{plain} · {}{alike} · {:.0} m/s", shell.name, shell.velocity)
            }
            None => match self.cards.get(loaded.slot) {
                Some(Some(card)) if self.ammo.is_some() && self.weapon.is_some() => format!("{plain} · shell not decided (card \"{}\")", card.name),
                _ => plain,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    /// Weapon names in the game's font have a calibre in mm; what a font pack's glyphs read as
    /// does not.
    #[test]
    fn weapon_label_shape() {
        for label in ["155 mm M185", "152.4 mm 2A64", "120 mm Rh120 L/44"] {
            assert!(super::shaped_like_weapon_label(label), "{label}");
        }
        for label in ["1 o5 nn Y113o", "tJ", "ELuATr", "h(ULUlVUU jUFfVLdD", "155 mm"] {
            assert!(!super::shaped_like_weapon_label(label), "{label}");
        }
    }

    use super::*;

    fn low(slot: usize) -> Loaded {
        Loaded { slot, charge: SlotCharge::Selected(Charge::Low) }
    }

    /// A weapon with one shell and no charges has it as soon as the weapon is known; one with
    /// several shells waits for what is read.
    #[test]
    fn a_weapon_with_one_shell_has_it_at_once() {
        let mut p = LoadingPipeline::new();
        if p.ammo.is_none() {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        }
        p.weapon = Some("L9A1 165mm".into());
        p.artillery = true;
        p.pick_only_shell();
        let shell = p.shell().expect("the only shell");
        assert_eq!((shell.shell.name.as_str(), shell.charge_known, shell.source), ("L33A1", true, Some("data")));
        for weapon in ["155mm M284", "220mm TOS-1A", "227mm M269"] {
            let mut p = LoadingPipeline::new();
            p.weapon = Some(weapon.into());
            p.artillery = true;
            p.pick_only_shell();
            assert!(p.shell().is_none(), "{weapon}");
        }
    }

    /// The bar read before the weapon's name decides nothing, and decides the shell once the name is
    /// read, with the slot as it was; a name that stays unread is kept as a failure, once.
    #[test]
    fn the_bars_shell_waits_for_the_weapon() {
        let mut p = LoadingPipeline::new();
        if p.ammo.is_none() {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        }
        let bar = BarShell { loaded: Loaded { slot: 1, charge: SlotCharge::Selected(Charge::Medium) }, kind: Some("HE") };
        for t in 0..5 {
            p.shell_by_bar(Some(bar), t * 100);
        }
        assert!(p.current.is_none() && p.bar_loaded.is_none() && !p.take_failure());
        p.shell_by_bar(Some(bar), GUNLESS_MS);
        assert!(p.take_failure());
        p.shell_by_bar(Some(bar), 2 * GUNLESS_MS);
        assert!(!p.take_failure());
        p.weapon = Some("152mm 2A64".into());
        p.artillery = true;
        for t in 0..u64::from(BAR_SWITCH_READS) {
            p.shell_by_bar(Some(bar), 3 * GUNLESS_MS + t * 100);
        }
        assert_eq!(p.bar_loaded, Some(bar));
        assert_eq!(p.shell().expect("the shell").shell.charge(), Some(ChargeLevel::Medium));
        assert!(!p.take_failure());
    }

    /// A shell picked by hand holds for its slot, at the charge read, until Auto; another slot is
    /// read as before; a pick before any loading goes to the next slot loaded.
    #[test]
    fn a_pods_count_drop_is_rounds_timed_by_key_reads_or_window() {
        let mut p = LoadingPipeline::new();
        p.keys_live();
        // Two rounds between reads 200 ms apart, one at its F, one held: timed between the reads.
        p.fire_key(10_000);
        p.count_drop(0, 12, 10, 9_950, 10_150);
        assert_eq!(p.rounds.drain(..).collect::<Vec<_>>(), vec![(9_950, 10_150), (10_000, 10_000)]);
        // F pressed on the full map and held: three rounds counted when it closed 9 s later, the
        // first at the press, the others known only from it to the read that showed them.
        p.fire_key(20_000);
        p.count_drop(0, 10, 7, 19_500, 28_500);
        assert_eq!(p.rounds.drain(..).collect::<Vec<_>>(), vec![(20_000, 28_500), (20_000, 28_500), (20_000, 20_000)]);
        // A drop after a long spell with no F in a long while is no rounds.
        p.count_drop(0, 7, 5, 100_000, 110_000);
        assert!(p.rounds.is_empty());
    }

    #[test]
    fn a_shell_picked_by_hand_stays_with_its_slot() {
        let mut p = LoadingPipeline::new();
        if p.ammo.is_none() {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        }
        p.weapon = Some("155mm M284".into());
        p.note_loading(low(1), true);
        p.pick_from_list(&MenuPick::Shell("M110".into()));
        let shell = p.shell().expect("picked");
        assert_eq!((shell.shell.base_name().as_str(), shell.loaded_charge(), shell.by_hand), ("M110", Some(ChargeLevel::Low), true));
        p.note_loading(low(2), true);
        p.apply_manual();
        assert!(p.shell().is_none(), "slot 3 is read, and nothing was");
        p.note_loading(low(1), true);
        p.apply_manual();
        assert_eq!(p.shell().map(|s| s.shell.base_name()), Some("M110".into()), "slot 2 again");
        p.pick_from_list(&MenuPick::Auto);
        assert!(p.shell().is_none(), "Auto: as read");

        let mut p = LoadingPipeline::new();
        p.weapon = Some("155mm M284".into());
        p.pick_from_list(&MenuPick::Shell("M107 VT".into()));
        assert_eq!(p.shell().map(|s| (s.shell.base_name(), s.charge_known)), Some(("M107 VT".into(), false)), "before any loading: charge unknown");
        p.note_loading(low(0), true);
        p.apply_manual();
        assert_eq!(p.manual.first().cloned().flatten().as_deref(), Some("M107 VT"), "the next slot loaded took it");
        assert_eq!(p.shell().and_then(ShellPick::loaded_charge), Some(ChargeLevel::Low));
    }

    /// A charge picked by hand is this shot's; a gun picked by hand stands against the label it
    /// was picked over and goes with another weapon's.
    #[test]
    fn charges_and_guns_picked_by_hand() {
        let mut p = LoadingPipeline::new();
        if p.ammo.is_none() {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        }
        p.weapon = Some("155mm M284".into());
        p.note_loading(Loaded { slot: 0, charge: SlotCharge::Unknown }, false);
        p.pick_from_list(&MenuPick::Shell("M107".into()));
        assert_eq!(p.shell().map(|s| s.charge_known), Some(false), "charge not read");
        p.pick_from_list(&MenuPick::Charge(Some(2)));
        let shell = p.shell().expect("picked");
        assert_eq!((shell.loaded_charge(), shell.charge_by_hand), (Some(ChargeLevel::High), true));
        assert!(p.charge_list(false).is_some_and(|m| m.manual));
        p.note_loading(low(1), true);
        p.apply_manual();
        assert!(p.shell().is_none(), "another slot: the charge was the other shot's");

        let mut p = LoadingPipeline::new();
        p.weapon_label = Some("155 mm M284".into());
        p.pick_from_list(&MenuPick::Gun("155mm M185".into()));
        assert_eq!((p.weapon.as_deref(), p.artillery), (Some("155mm M185"), true));
        p.decide_weapon();
        assert_eq!(p.weapon.as_deref(), Some("155mm M185"), "the label it was picked over");
        let guns = p.gun_order();
        assert!(guns.iter().take(3).all(|g| mtc_ammo::calibre(g) == Some(155)), "the label's calibre first: {guns:?}");
        p.switch_weapon("152.4 mm 2A64");
        assert!(!p.weapon_by_hand && p.weapon.is_none(), "another weapon's label");
    }

    /// A weapon whose shells fly alike at the slot's charge has its shell whatever the card or the
    /// bar's icon read; not at an unknown charge, nor where the shells differ.
    #[test]
    fn shells_that_fly_alike_need_no_card() {
        let mut p = LoadingPipeline::new();
        if p.ammo.is_none() {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        }
        p.weapon = Some("L9A1 165mm".into());
        p.cards = vec![Some(CardRead { name: "AP".into(), velocity: Some(239), charge: SlotCharge::None, matched: false, icon_kind: None })];
        let none = Loaded { slot: 0, charge: SlotCharge::None };
        assert_eq!(p.candidates(none).iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["L33A1"], "card read wrong");
        p.cards = vec![None];
        assert_eq!(p.candidates(none).len(), 1, "card not read");
        assert!(p.candidates(Loaded { slot: 0, charge: SlotCharge::Unknown }).is_empty(), "charge unknown");
        assert_eq!(p.pick_by_kind(BarShell { loaded: none, kind: Some("HE") }).as_deref(), Some("L33A1"), "an icon type the gun has none of");

        p.weapon = Some("155mm M284".into());
        p.cards = vec![None, None];
        assert!(p.candidates(low(1)).is_empty(), "M107 and M110 fly apart at Low");
        assert!(p.pick_by_kind(BarShell { loaded: low(1), kind: Some("HESH") }).is_none());
    }

    /// A slot's charge counts for a loading unless the last menu read left it unread.
    #[test]
    fn a_charge_remembered_past_an_unread_column_is_unknown() {
        let mut p = LoadingPipeline::new();
        assert!(p.charge_read(0), "no menu read: as before");
        p.charge_unread = vec![false, true];
        assert!(p.charge_read(0));
        assert!(!p.charge_read(1));
    }

    #[test]
    fn only_artillery_shots_are_recorded() {
        let mut p = LoadingPipeline::new();
        let shot = |p: &mut LoadingPipeline, weapon: Option<&str>, artillery: bool| {
            (p.weapon, p.artillery, p.shot) = (weapon.map(str::to_owned), artillery, Some((1_000, 1_100)));
            p.take_shot()
        };
        assert_eq!(shot(&mut p, Some("155mm M284"), true), Some((1_000, 1_100)));
        assert_eq!(shot(&mut p, Some("120mm TKG"), false), None, "a tank's gun");
        assert_eq!(shot(&mut p, None, false), Some((1_000, 1_100)), "a weapon not recognised yet");
    }

    #[test]
    fn a_shot_is_timed_at_its_fire_key() {
        let mut p = LoadingPipeline::new();
        // Pressed while loading (nothing fires), then pressed with the gun loaded.
        p.fire_key(10_000);
        p.fire_key(11_000);
        // Last lit read at 10 950, the menu seen at 11 080.
        assert_eq!(p.timed_by_key((10_950, 11_080), 11_080), Some((11_000, 11_000)));
        assert!(p.fire_keys.is_empty());
    }

    #[test]
    fn a_shot_without_a_recent_key_is_timed_by_the_screen() {
        let mut p = LoadingPipeline::new();
        p.fire_key(5_000);
        assert_eq!(p.timed_by_key((7_000, 7_200), 7_200), Some((7_000, 7_200)));
        // No key at all (input unavailable).
        assert_eq!(p.timed_by_key((9_000, 9_200), 9_200), Some((9_000, 9_200)));
    }

    #[test]
    fn with_keys_coming_through_a_screen_change_without_f_is_no_shot() {
        let mut p = LoadingPipeline::new();
        p.keys_live();
        // A seat change: the menu pops with no F before it.
        assert_eq!(p.timed_by_key((20_000, 20_200), 20_200), None);
        p.fire_key(30_000);
        assert_eq!(p.timed_by_key((29_900, 30_100), 30_100), Some((30_000, 30_000)));
    }

    #[test]
    fn a_slot_lit_after_the_key_still_takes_the_key() {
        let mut p = LoadingPipeline::new();
        p.keys_live();
        // Centurion AVRE: the slot read lit until 850 ms after F, the menu at 900 ms.
        p.fire_key(40_000);
        assert_eq!(p.timed_by_key((40_850, 40_900), 40_900), Some((40_000, 40_000)));
        // F pressed three times before the slot went dark: the last of them.
        for k in [50_000, 50_300, 50_600] {
            p.fire_key(k);
        }
        assert_eq!(p.timed_by_key((51_000, 51_100), 51_100), Some((50_600, 50_600)));
        // F pressed every 150 ms through the loading's end (a 2S33 in a recording): the slot read
        // lit at 870 ms, dark at 940 ms, so the press at 840 ms, not the one at 720 ms before it.
        for k in [55_570, 55_720, 55_840, 55_870] {
            p.fire_key(k);
        }
        assert_eq!(p.timed_by_key((55_870, 55_940), 55_940), Some((55_840, 55_840)));
        // A press older than `FIRE_CONFIRM_MS` is no shot.
        p.fire_key(60_000);
        assert_eq!(p.timed_by_key((61_600, 61_700), 61_700), None);
    }

    #[test]
    fn a_press_well_before_the_countdown_ends_is_a_shot_only_if_no_other_fits() {
        let mut p = LoadingPipeline::new();
        p.keys_live();
        p.last_progress = Some((10_000, 0.5));
        p.fire_key(10_100);
        assert!(p.fire_keys[0].cannot_fire);
        assert!(p.wanted((0, 0), 10_150).is_some(), "a full read is due");
        p.last_full_read = Some(10_150);
        assert!(p.wanted((0, 0), 10_200).is_none(), "an early press is not probed for");
        // The countdown near its end: probed for, and the shot's press over the early one.
        p.last_progress = Some((14_600, 0.95));
        p.fire_key(14_700);
        assert!(p.wanted((0, 0), 14_750).is_some());
        assert_eq!(p.timed_by_key((14_700, 14_800), 14_800), Some((14_700, 14_700)));
        // Only an early press: still the shot's.
        p.last_progress = Some((20_000, 0.5));
        p.fire_key(20_100);
        assert_eq!(p.timed_by_key((20_150, 20_300), 20_300), Some((20_100, 20_100)));
    }

    #[test]
    fn a_press_on_the_full_map_waits_for_v3() {
        let mut p = LoadingPipeline::new();
        p.keys_live();
        // Centurion AVRE, from a recorded match: F on V1, the map closed 1.6 s later, the loading
        // menu 190 ms after that.
        p.left_v3(100_000);
        p.fire_key(101_000);
        p.back_on_v3(102_600);
        assert_eq!(p.timed_by_key((102_790, 102_790), 102_790), Some((101_000, 101_000)));
        // The seat changed on V1 and the map closed 5 s after F: still the press.
        p.left_v3(110_000);
        p.fire_key(111_000);
        p.back_on_v3(116_000);
        assert_eq!(p.timed_by_key((116_050, 116_050), 116_050), Some((111_000, 111_000)));
        // Back on V3 more than `FIRE_CONFIRM_MS` before the menu: no shot by the screen.
        p.left_v3(120_000);
        p.fire_key(121_000);
        p.back_on_v3(122_000);
        assert_eq!(p.timed_by_key((123_600, 123_600), 123_600), None);
        // Left on V1 longer than `AWAY_PENDING_MAX_MS`: no longer the screen's to confirm.
        p.left_v3(130_000);
        p.fire_key(131_000);
        assert_eq!(p.timed_by_key((152_000, 152_000), 152_000), None);
    }

    /// Both M185 and M284 carry VT (slot 1), HE (slot 2), PF (slot 3) and M110 (slot 4) with
    /// truncated card names "M107 High..." shared by VT and PF. Verify on synthetic frames across
    /// every slot (1..4) for both weapons that:
    /// 1) loading-card icons identify VT, HE, PF and M110 unambiguously;
    /// 2) highlighted gunner-bar icons identify every slot (1..4) accurately;
    /// 3) when card icons are unreadable, VT/PF stays explicitly ambiguous instead of silently
    ///    claiming VT, and the highlighted gunner bar still resolves it on repeated loads.
    #[test]
    fn m185_and_m284_identify_vt_he_pf_smoke_across_all_slots() {
        use mtc_vision::layout::{Placement, Screen, UiLayout};
        use mtc_vision::loading::{Card, CardCharge, Charge, Menu, MenuSeat, card_centre};

        let probe = LoadingPipeline::new();
        if probe.ammo.is_none() {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        }
        let icons = ShellIcons::new();
        let side = icons.side();
        let slots = [
            (0usize, "M107 High...", "time-fuze", "TIME FUZE", "M107 VT", "M107 High Charge VT"),
            (1usize, "M107", "he", "HE", "M107", "M107 High Charge"),
            (2usize, "M107 High...", "proximity-fuze", "PROXIMITY FUZE", "M107 PF", "M107 High Charge PF"),
            (3usize, "M110", "smoke-shell", "SMOKE", "M110", "M110 High Charge"),
        ];
        let (w, h) = (2560usize, 1368usize);
        let origin = (0i32, 34i32);
        let layout = BarLayout { cells: 4, shell_slots: 4, first_cell_x: 1062 };

        let paint_icon = |img: &mut [u8], name: &str, left: i32, top: i32, bg: f32| {
            let (premul, alpha) = icons.icon_layer(name).expect("icon in library");
            for y in 0..side {
                for x in 0..side {
                    let idx = y * side + x;
                    let v = (premul[idx] + bg * (1.0 - alpha[idx])).clamp(0.0, 255.0).round() as u8;
                    let px = ((top + y as i32) as usize * w + (left + x as i32) as usize) * 3;
                    img[px..px + 3].copy_from_slice(&[v, v, v]);
                }
            }
        };

        for weapon in ["155mm M185", "155mm M284"] {
            // 1. Loading menu card icons (both Gunner and Loader seats) disambiguate all 4 slots.
            for (seat, shift) in [(MenuSeat::Gunner, 0i32), (MenuSeat::Loader, mtc_vision::loading::LOADER_SHIFT)] {
                let mut img = vec![36u8; w * h * 3];
                let cards: Vec<Card> = (0..4)
                    .map(|i| Card { centre_x: card_centre(i, 4), charge: CardCharge::Selected(Charge::High), bags: 3 })
                    .collect();
                let menu = Menu { seat, cards, shift };
                for &(i, _, icon_name, ..) in &slots {
                    let left = menu.cards[i].centre_x.round() as i32 - (side / 2) as i32;
                    let top = origin.1 + shift + 901;
                    paint_icon(&mut img, icon_name, left, top, 36.0);
                }
                let view = FrameView::rgb(&img, w as u32, h as u32);
                let mut p = LoadingPipeline::new();
                p.weapon = Some(weapon.into());
                p.artillery = true;
                let kinds = ["TIME FUZE", "HE", "PROXIMITY FUZE", "SMOKE"];
                p.cards = slots
                    .iter()
                    .map(|&(i, card_name, ..)| {
                        let icon_kind = p.icons.read_card_among(&view, origin, &menu, i, Some(&kinds)).map(|m| m.kind);
                        Some(CardRead {
                            name: card_name.into(),
                            velocity: Some(684),
                            charge: SlotCharge::Selected(Charge::High),
                            matched: true,
                            icon_kind,
                        })
                    })
                    .collect();

                for &(slot, _, _, want_kind, want_base, want_full) in &slots {
                    let loaded = Loaded { slot, charge: SlotCharge::Selected(Charge::High) };
                    assert!(p.pick(loaded, true), "{weapon} {seat:?} slot {}", slot + 1);
                    let got = p.shell().expect("shell picked");
                    assert!(!got.ambiguous_kind, "{weapon} {seat:?} slot {} must not be ambiguous", slot + 1);
                    assert_eq!(got.known_kind(), Some(want_kind), "{weapon} {seat:?} slot {}", slot + 1);
                    assert_eq!(got.display_name(), want_base, "{weapon} {seat:?} slot {}", slot + 1);
                    assert_eq!(got.log_name(), want_full, "{weapon} {seat:?} slot {}", slot + 1);
                }
            }

            // 2. Highlighted gunner bar icons identify every highlighted slot (1..4) for both guns.
            for &(lit_slot, _, icon_name, want_kind, want_base, want_full) in &slots {
                let mut img = vec![34u8; w * h * 3];
                let cell_x = layout.cell_x(lit_slot);
                // Yellow selected header band (client y 1195..1213).
                for y in 1195..1213 {
                    for x in cell_x..cell_x + BarLayout::CELL_WIDTH {
                        let px = ((origin.1 + y) as usize * w + x as usize) * 3;
                        img[px..px + 3].copy_from_slice(&[226, 174, 70]);
                    }
                }
                // Shell icon at (cell_x + 3, origin.1 + 1219).
                paint_icon(&mut img, icon_name, cell_x + 3, origin.1 + 1219, 34.0);
                // 3-bag High charge capsule along client y 1226..1232 (three 10 px white segments).
                for seg in 0..3 {
                    let sx = cell_x + 12 + seg * 14;
                    for y in 1226..1233 {
                        for x in sx..sx + 10 {
                            let px = ((origin.1 + y) as usize * w + x as usize) * 3;
                            img[px..px + 3].copy_from_slice(&[250, 250, 250]);
                        }
                    }
                }
                let view = FrameView::rgb(&img, w as u32, h as u32);
                assert_eq!(gunner_bar_highlight(&view, origin, &layout), Some(lit_slot), "{weapon} slot {} lit", lit_slot + 1);
                assert_eq!(gunner_bar_bags(&view, origin, &layout, lit_slot), 3, "{weapon} slot {} bags", lit_slot + 1);
                let kinds = ["TIME FUZE", "HE", "PROXIMITY FUZE", "SMOKE"];
                let icon = icons.read_among(&view, origin, &layout, lit_slot, Some(&kinds)).expect("bar icon");
                assert_eq!(icon.kind, want_kind, "{weapon} bar slot {}", lit_slot + 1);

                let mut p = LoadingPipeline::new();
                p.weapon = Some(weapon.into());
                p.artillery = true;
                let bar = BarShell { loaded: Loaded { slot: lit_slot, charge: SlotCharge::Selected(Charge::High) }, kind: Some(icon.kind) };
                let picked_name = p.pick_by_kind(bar).expect("picked by bar icon");
                assert_eq!(picked_name, want_full, "{weapon} bar slot {}", lit_slot + 1);
                let got = p.shell().expect("shell picked");
                assert!(!got.ambiguous_kind, "{weapon} bar slot {}", lit_slot + 1);
                assert_eq!(got.known_kind(), Some(want_kind), "{weapon} bar slot {}", lit_slot + 1);
                assert_eq!(got.display_name(), want_base, "{weapon} bar slot {}", lit_slot + 1);
            }

            // 3. When card icons are unreadable on slot 1 and slot 3, VT/PF stays ambiguous (never
            //    claiming VT), and a bar read on slot 3 still resolves it even on a repeated load.
            let mut p = LoadingPipeline::new();
            p.weapon = Some(weapon.into());
            p.artillery = true;
            p.cards = slots
                .iter()
                .map(|&(_, card_name, ..)| {
                    Some(CardRead {
                        name: card_name.into(),
                        velocity: Some(684),
                        charge: SlotCharge::Selected(Charge::High),
                        matched: true,
                        icon_kind: None,
                    })
                })
                .collect();
            let slot3 = Loaded { slot: 2, charge: SlotCharge::Selected(Charge::High) };
            assert!(p.pick(slot3, true), "{weapon} occluded card pick");
            let got = p.shell().expect("ambiguous pick");
            assert!(got.ambiguous_kind, "{weapon} occluded slot 3 must be ambiguous");
            assert_eq!(got.known_kind(), None, "{weapon} occluded slot 3 must not claim VT");
            assert_eq!(got.display_name(), "M107 VT/PF", "{weapon} occluded slot 3 label");
            assert_eq!(got.log_name(), "M107 VT/PF (High)", "{weapon} occluded slot 3 log name");
            assert!(!p.describe(slot3).contains("Charge VT "), "describe must not claim VT: {}", p.describe(slot3));
            // Same bar reading as a prior shot still resolves ambiguity because `current_is` is false.
            let bar3 = BarShell { loaded: slot3, kind: Some("PROXIMITY FUZE") };
            p.bar_loaded = Some(bar3);
            assert!(!p.current_is(bar3), "{weapon} ambiguous current must not satisfy bar check");
            let _ = Screen { view: FrameView::rgb(&[0; 12], 2, 2), placement: Placement::new((0, 0), UiLayout { width: 2560, height: 1334, dpi: 144 }) };
            let resolved = p.pick_by_kind(bar3).expect("bar resolves PF");
            assert_eq!(resolved, "M107 High Charge PF");
            assert!(p.current_is(bar3));
        }
    }

    #[test]
    fn switching_weapon_clears_stale_label_and_shell_and_rejects_garbled_cards() {
        let mut p = LoadingPipeline::new();
        if p.ammo.is_none() {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        }
        // Bar layout change forgets both vehicle_label and weapon_label.
        p.weapon = Some("155mm M185".into());
        p.vehicle_label = Some("155 mm M185".into());
        p.weapon_label = Some("155 mm M185".into());
        p.weapon_bar = Some(BarLayout { cells: 5, shell_slots: 4, first_cell_x: 1007 });
        p.check_weapon_bar(Some(BarLayout { cells: 3, shell_slots: 2, first_cell_x: 1117 }));
        assert!(p.weapon.is_none());
        assert!(p.vehicle_label.is_none());
        assert!(p.weapon_label.is_none());

        // A garbled card ("M3IA2") on 155mm L62 must not fall back to its lone uncharged DM702A1.
        p.weapon = Some("155mm L62".into());
        p.artillery = true;
        p.cards = vec![
            Some(CardRead { name: "M26AI".into(), velocity: None, charge: SlotCharge::None, matched: false, icon_kind: None }),
            Some(CardRead { name: "M3IA2".into(), velocity: None, charge: SlotCharge::None, matched: false, icon_kind: None }),
        ];
        assert!(p.candidates(Loaded { slot: 1, charge: SlotCharge::None }).is_empty());

        // Even if a previous weapon had a shell loaded, correcting to another weapon clears it.
        p.cards = vec![None, None];
        assert!(p.pick(Loaded { slot: 1, charge: SlotCharge::None }, true));
        assert_eq!(p.shell().map(|s| s.weapon.as_str()), Some("155mm L62"));
        p.weapon_label = Some("227mm M269".into());
        p.decide_weapon();
        assert_eq!(p.weapon.as_deref(), Some("227mm M269"));
        assert!(p.shell().is_none(), "stale shell from previous weapon must be cleared");
    }

    #[test]
    fn notice_garbage_does_not_look_like_weapon_and_m270_card_picks_family() {
        let mut p = LoadingPipeline::new();
        let Some(ammo) = &p.ammo else {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        };
        for garbage in [
            "h1dtCP UfU)ErB55lUP UUHU5, TUU",
            "bUU8UP18TB DflBPTV UlHEBU d lUC8TlUP",
            "mm M2(",
            "N1dfLR 0fUET8SSlUR BURUS, -fULI",
            "1(0U BIPEBU 8 L0Slfl0B",
        ] {
            assert!(!looks_like_weapon(ammo, garbage), "should reject notice text: {garbage}");
        }
        for valid in ["227mm M269", "155 mm M185", "120 mm M256", "30 mm M230E-1", ".50 Cal M2", "M8 Rocket Launcher", "Propane Cannon"] {
            assert!(looks_like_weapon(ammo, valid), "should accept real weapon: {valid}");
        }
        // M270 menu load with no charge column still adopts the M31A2 family (charge unknown)
        // until the ammo bar reports the exact charge.
        p.weapon = Some("227mm M269".into());
        p.artillery = true;
        p.cards = vec![
            Some(CardRead { name: "M26AI".into(), velocity: None, charge: SlotCharge::None, matched: false, icon_kind: None }),
            Some(CardRead { name: "M3IA2".into(), velocity: None, charge: SlotCharge::None, matched: false, icon_kind: None }),
        ];
        assert!(p.pick(Loaded { slot: 1, charge: SlotCharge::None }, true));
        let pick = p.shell().expect("M31A2 family picked");
        assert_eq!(pick.shell.base_name(), "M31A2");
        assert!(!pick.charge_known, "charge stays unknown until ammo bar confirms");
        assert_eq!(pick.family.len(), 3);

        // When the bar confirms the charge without recognising the icon, keep M31A2 and update its charge.
        let bar = BarShell { loaded: Loaded { slot: 1, charge: SlotCharge::Selected(Charge::High) }, kind: None };
        assert!(p.pick_by_kind(bar).is_none());
        let updated = p.update_current_charge(bar.loaded).expect("updates card shell charge");
        assert!(updated.contains("M31A2"), "got {updated}");
        let pick = p.shell().expect("M31A2 kept");
        assert!(pick.charge_known);
        assert_eq!(pick.shell.charge(), Some(ChargeLevel::High));
    }

    #[test]
    fn same_label_weapon_refinement_preserves_slot_and_charge_controls() {
        let mut p = LoadingPipeline::new();
        let Some(ammo) = &p.ammo else {
            eprintln!("skipped: no ammunition data on this machine");
            return;
        };
        let label = "152.4 mm 2A64";
        let variants = ammo.label_weapons(label);
        if variants.len() < 2 {
            eprintln!("skipped: shared-label variants not present in data");
            return;
        }
        let (base, refined) = (variants[0].to_owned(), variants[1].to_owned());
        let base_shell = ammo.shells(&base).iter().find(|s| s.charge().is_some()).expect("charged base shell").clone();
        let refined_shell = ammo.shells(&refined).iter().find(|s| s.charge().is_some()).expect("charged refined shell").clone();

        for charge_known in [true, false] {
            p.forget_weapon();
            p.weapon = Some(base.clone());
            p.weapon_label = Some(label.to_owned());
            p.artillery = true;
            let loaded = Loaded { slot: 0, charge: SlotCharge::Selected(Charge::High) };
            p.cards = vec![Some(CardRead {
                name: base_shell.base_name().to_owned(),
                velocity: None,
                charge: loaded.charge,
                matched: true,
                icon_kind: None,
            })];
            p.note_loading(loaded, charge_known);
            assert!(p.pick(loaded, charge_known));
            assert_eq!(p.current.as_ref().map(|c| c.charge_known), Some(charge_known));

            // Cards now refine the weapon to its shared-label variant.
            p.cards = vec![Some(CardRead {
                name: refined_shell.base_name().to_owned(),
                velocity: None,
                charge: loaded.charge,
                matched: true,
                icon_kind: None,
            })];
            p.decide_weapon();
            assert_eq!(p.weapon.as_deref(), Some(refined.as_str()));
            let cur = p.current.as_ref().expect("refined shell must be kept");
            assert_eq!(cur.weapon, refined);
            assert_eq!(cur.charge_known, charge_known);
            assert_eq!(p.loaded_at.map(|(l, _)| l.slot), Some(0), "loaded_at must be restored after refinement");

            // Manual charge override must take effect immediately after refinement.
            p.pick_from_list(&mtc_overlay::MenuPick::Charge(Some(0)));
            let chosen = p.shell().expect("manual charge applied");
            assert!(chosen.charge_by_hand, "manual charge click must not be dropped");
        }
    }
}

//! The fire-control panel: the targets to pick, the gun update button
//! and the selected target's solution, built like the game's ammo cards: a translucent dark card
//! (about 60 % opaque, measured on the cards) with 1 px light lines across its full width between
//! sections, Montserrat Medium, grey labels and white values without shadows, and choices as
//! joined cells whose selected cell is filled with the game's amber — like the cards' charge rows.
//! Objectives carry a diamond like the game's objective icons.
//!
//! It sits above the aim strip, right edges aligned, so the HUD stays one group beside the
//! game's angle readout, and grows upwards only as far as its content: empty sections are left
//! out. The window is exactly the card: it takes clicks without taking focus, and no transparent
//! part of it swallows clicks meant for the game.
//!
//! The gear beside the padlock opens the settings window (`settings.rs`); amber while it
//! is open.
//!
//! The padlock at the top left unlocks the card: unlocked (open padlock, amber edge) it can be
//! dragged anywhere and reports where it was dropped; locked, presses are only clicks. Clicks act
//! on release, so a drag never selects anything. The low and high arcs are cells to click: the
//! chosen one is amber and the aim strip guides to it.
//!
//! Off the reference configuration the card is drawn at `PanelState::scale`, the game's HUD scale
//! (its ammo cards scale so): laid out at scale 1, the surface scales the drawing,
//! the window takes the scaled size and pointer positions are scaled back.

use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};

use crate::lang::t;
use crate::render::{Graphics, Surface, rgba};
use crate::window;

/// Window width and largest height in physical pixels.
pub const WIDTH: i32 = 336;
/// Tall enough for the full card with the shell list open (eight rows) and the administrator
/// notice above it.
const MAX_HEIGHT: i32 = 560 + ADMIN_H as i32 + SWITCH_H as i32 + ROW_H as i32;
/// The surface is made for scales up to this; the window shows the scaled card.
const MAX_SCALE: f32 = 1.6;
const SURFACE: (u32, u32) = ((WIDTH as f32 * MAX_SCALE) as u32, (MAX_HEIGHT as f32 * MAX_SCALE) as u32);
const PAD: f32 = 12.0;
/// Width of one target cell: six markers fill the card.
const CELL_W: f32 = WIDTH as f32 / 6.0;
/// A press moves the card once the pointer has gone this far (px), else it is a click.
const DRAG_START_PX: i32 = 4;
/// The padlock's box (top left of the header), the gear's after it, and where the header label
/// starts after them.
const LOCK_LEFT: f32 = PAD;
const GEAR_LEFT: f32 = PAD + 18.0;
const LABEL_LEFT: f32 = PAD + 42.0;
/// The gun button's width, at the right of the header.
const GUN_W: f32 = 106.0;
const HEADER_H: f32 = 34.0;
/// The administrator notice: what is wrong on one line, what to do on the next.
/// The alert above the header: its title row, and a row per line of what to do.
const ALERT_TITLE_H: f32 = 27.0;
const ALERT_LINE_H: f32 = 17.0;
const ALERT_PAD: f32 = 6.0;
/// At most this many lines of what to do.
const ALERT_LINES: usize = 2;
const ADMIN_H: f32 = ALERT_TITLE_H + ALERT_LINES as f32 * ALERT_LINE_H + ALERT_PAD;
const SWITCH_H: f32 = 28.0;
const CELL_H: f32 = 36.0;
const ROW_H: f32 = 30.0;
/// A charge's bags with the space after them, and where an arc cell's angle starts after its icon
/// (px).
const BAGS_W: f32 = 28.0;
const ARC_TEXT: f32 = 33.0;
/// The shell list's left edge: under the SHELL row's value.
const MENU_LEFT: f32 = PAD + 68.0;

#[derive(Clone, Debug, PartialEq)]
pub struct PanelTarget {
    /// "A3", or the objective's letter.
    pub label: String,
    pub objective: bool,
    /// The current shell reaches it (true while no shell is known).
    pub reachable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelArc {
    pub elevation: f64,
    pub time_of_flight: f64,
    /// The arc the aim strip guides to.
    pub active: bool,
    /// Outside the elevation the gun is known to reach: its angle is drawn amber.
    pub beyond_reach: bool,
    /// Time-fuze path exceeds the maximum travel distance and airbursts short of the target.
    pub airburst_short: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelSolution {
    pub distance_m: f64,
    pub height_m: f64,
    pub azimuth: f64,
    pub low: Option<PanelArc>,
    pub high: Option<PanelArc>,
}

/// What a row of the shell list does when clicked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuPick {
    /// The shell read from the screen again for this slot.
    Auto,
    /// This shell (its name without the charge) for the slot.
    Shell(String),
    /// This gun (the data's name).
    Gun(String),
    /// This shot's charge (0 Low, 1 Medium, 2 High; `None`: as read).
    Charge(Option<u8>),
    /// The list's next page, from this gun on (drawn with a "›").
    More(usize),
    /// Back a page (drawn with a "‹"): the guns from this one on, or the shells (`None`).
    Back(Option<usize>),
}

/// A charge's colour (`CHARGE_COLORS`).
fn charge_colour(index: u8) -> D2D1_COLOR_F {
    let (r, g, b) = crate::map_marks::CHARGE_COLORS[usize::from(index.min(2))];
    rgba(r, g, b, 1.0)
}

/// A list row's text: a page back with a "‹" before it, the next page with a "›" after.
pub(crate) fn menu_label(item: &MenuItem) -> String {
    match item.pick {
        MenuPick::Back(_) => format!("\u{2039}  {}", item.label),
        MenuPick::More(_) => format!("{}  \u{203A}", item.label),
        _ => item.label.clone(),
    }
}

/// One row of the shell list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub label: String,
    /// The shell data's `type` ("HE", "TIME FUZE"): its icon from the game's library beside the
    /// name.
    pub kind: Option<String>,
    /// Dim text at the row's right ("read", "6 guns").
    pub detail: Option<String>,
    /// What is in use now (drawn selected).
    pub current: bool,
    pub pick: MenuPick,
}

/// The SHELL row's list: the loaded slot's shell picked by hand when it was not read or read
/// wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PanelMenu {
    /// The list is shown (above the SHELL row).
    pub open: bool,
    pub items: Vec<MenuItem>,
    /// The loaded slot's shell was picked by hand.
    pub manual: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelLoad {
    /// Nothing known loaded.
    Empty,
    Loading,
    Loaded,
    /// The loaded shell was fired (a rocket pod: its last rocket) and nothing is loaded since.
    Fired,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PanelState {
    /// Screen position of the card's bottom-right corner.
    pub anchor: (i32, i32),
    pub targets: Vec<PanelTarget>,
    pub selected: Option<String>,
    /// The selected target's solution.
    pub solution: Option<PanelSolution>,
    /// Name of the current shell without its charge ("M107 VT").
    pub shell: Option<String>,
    /// Its data `type` ("TIME FUZE"): the game's icon before the name.
    pub shell_kind: Option<String>,
    pub load: PanelLoad,
    /// The charge of the current shell ("Low") and its colour index (`CHARGE_COLORS`, the bags
    /// filled less one), when it has charges.
    pub charge: Option<(String, u8)>,
    /// Recommended charge ("High") and its index, when the shell has charges.
    pub recommended: Option<(String, u8)>,
    pub gun_set: bool,
    /// Shown in place of the arcs when there is something to fix.
    pub notice: Option<String>,
    /// Something in the way, above the header: what it is in amber, what to do in white (Roblox
    /// runs as administrator and keys and clicks do not reach the calculator; the map data did not
    /// download). Not in the scoped line.
    pub alert: Option<PanelAlert>,
    /// The selected marker's location precision (m) and whether it is too coarse.
    pub precision: Option<(f32, bool)>,
    /// Scoped: one line with the selected target, its distance and the charge.
    pub compact: bool,
    /// The card stays where it is; unlocked it can be dragged.
    pub locked: bool,
    /// The settings window is open (the gear shows amber).
    pub settings_open: bool,
    /// The scale the card is drawn at (1 at the reference configuration).
    pub scale: f32,
    /// The shell list behind the SHELL row (`None`: no ammunition data to list).
    pub menu: Option<PanelMenu>,
    /// The charge list behind the CHARGE row (`None`: no shell with charges).
    pub charge_menu: Option<PanelMenu>,
    /// The selected target's arc is picked automatically (`Some(true)`) or is the one the player
    /// clicked (`Some(false)`): a switch over the arcs. `None`: no switch.
    pub arc_auto: Option<bool>,
    /// The active aimed arc of the loaded cluster shell hits before it can disperse.
    pub no_disperse: bool,
}

/// A problem shown above the panel's header (`PanelState::alert`).
#[derive(Clone, Debug, PartialEq)]
pub struct PanelAlert {
    pub title: String,
    pub fix: String,
}

/// The diagnostics buttons in the settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagAction {
    /// Open the statistics waiting to be sent, as text.
    ViewData,
    /// Make a problem report in a folder and open it.
    CreateReport,
    /// Open the folder of the log files.
    OpenLogs,
}

/// An answer in the startup question about sending statistics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsentChoice {
    /// Send them (the question does not come back).
    Send,
    /// Not now: asked again at the next start, or never with "Don't ask again" ticked.
    NotNow,
    /// "Don't ask again" ticked or not.
    DontAsk(bool),
}

/// What a click or a drag on the panel asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum PanelAction {
    Diag(DiagAction),
    /// Follow this squad letter's markers (the plan panel's squad row).
    Follow(char),
    Consent(ConsentChoice),
    Select(String),
    UpdateGun,
    /// Aim with the high arc (`true`) or the low arc.
    Arc(bool),
    /// Go back to the automatic arc for the selected target.
    ArcAuto,
    /// Lock (`true`) or unlock the card's position.
    Lock(bool),
    /// The card was dropped with its bottom-right corner here (screen px).
    Moved((i32, i32)),
    /// The pointer is over this target's row on the plan panel (`None`: over no row).
    Hover(Option<String>),
    /// Open (`true`) or close the plan panel's terrain profile.
    Terrain(bool),
    /// Another of the places in the way on the plan's line of fire, enlarged.
    Spot(usize),
    /// Open (`true`) or close the settings window.
    Settings(bool),
    /// List every target on the plan panel (`true`) or only the selected one.
    Targets(bool),
    /// A change in the settings window.
    Set(crate::settings::Setting),
    /// Open (`true`) or close the shell list.
    Menu(bool),
    /// Open (`true`) or close the charge list.
    ChargeMenu(bool),
    /// A row of the shell list.
    Pick(MenuPick),
    /// The status card's cross: this problem (`StatusCard::kind`) not shown again this run.
    Dismiss(String),
    /// Open (`true`) or close the checklist window.
    Checklist(bool),
}

/// A press on the card: where (window px and screen px) and where the card was then.
#[derive(Clone, Copy, Debug)]
struct Press {
    at: (i32, i32),
    screen: (i32, i32),
    window: (i32, i32),
    dragging: bool,
}

pub struct PanelWindow {
    hwnd: HWND,
    surface: Surface,
    label: IDWriteTextFormat,
    label_right: IDWriteTextFormat,
    caption: IDWriteTextFormat,
    caption_right: IDWriteTextFormat,
    cell: IDWriteTextFormat,
    value: IDWriteTextFormat,
    value_right: IDWriteTextFormat,
    headline: IDWriteTextFormat,
    button: IDWriteTextFormat,
    shown: Option<PanelState>,
    /// The language it was drawn in (a change redraws it).
    drawn_in: crate::lang::Language,
    /// Window position and size (screen px).
    placed: Option<(i32, i32, i32, i32)>,
    /// The pointer over the card, in its scale-1 layout.
    hover: Option<(i32, i32)>,
    /// The scale of the card on screen.
    scale: f32,
    /// Clickable areas of the last drawing.
    hits: Vec<(D2D_RECT_F, PanelAction)>,
    press: Option<Press>,
    /// After a drop: the anchor the HUD still sends until it takes the new one, and the new one.
    dropped: Option<((i32, i32), (i32, i32))>,
    /// The current drag's moves, logged on the drop.
    trace: Option<DragTrace>,
}

/// How closely a drag followed the pointer: moves applied and the gaps between them.
#[derive(Clone, Copy, Debug)]
struct DragTrace {
    started: std::time::Instant,
    last: std::time::Instant,
    moves: u32,
    longest: std::time::Duration,
}

pub(crate) struct Palette {
    pub(crate) white: D2D1_COLOR_F,
    pub(crate) grey: D2D1_COLOR_F,
    pub(crate) dim: D2D1_COLOR_F,
    pub(crate) amber: D2D1_COLOR_F,
    /// Text on amber: dark, as the game writes on its amber selections (the loading menu's
    /// chosen charge, the bar's loaded slot; measured about (24-60, 18-45, 7-18)).
    pub(crate) ink: D2D1_COLOR_F,
    /// Something to notice, on amber (amber text would not show there).
    pub(crate) ink_alert: D2D1_COLOR_F,
    pub(crate) green: D2D1_COLOR_F,
    pub(crate) line: D2D1_COLOR_F,
    pub(crate) hover: D2D1_COLOR_F,
}

pub(crate) fn palette() -> Palette {
    Palette {
        white: rgba(242, 243, 238, 1.0),
        grey: rgba(206, 210, 203, 0.78),
        dim: rgba(206, 210, 203, 0.42),
        amber: rgba(226, 174, 70, 1.0),
        ink: rgba(30, 24, 12, 1.0),
        ink_alert: rgba(140, 28, 20, 1.0),
        green: rgba(118, 214, 128, 1.0),
        line: rgba(235, 238, 228, 0.34),
        hover: rgba(255, 255, 255, 0.10),
    }
}

pub(crate) fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

/// The window size (px) of a card `height` tall at scale 1, drawn at `scale`.
fn scaled(height: i32, scale: f32) -> (i32, i32) {
    ((WIDTH as f32 * scale).ceil() as i32, (height as f32 * scale).ceil() as i32)
}

pub(crate) fn inside(r: &D2D_RECT_F, (x, y): (i32, i32)) -> bool {
    let (x, y) = (x as f32, y as f32);
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// A padlock 12 px wide and 15 px tall with its top left at (`x`, `y`): the shackle closed into
/// the body, or lifted with its left leg free.
fn padlock(s: &Surface, x: f32, y: f32, locked: bool, color: D2D1_COLOR_F) -> windows::core::Result<()> {
    let body_top = y + 7.0;
    let lift = if locked { 0.0 } else { 3.5 };
    let (left, right) = (x + 2.5, x + 9.5);
    let r = (right - left) / 2.0;
    let (cx, cy) = (x + 6.0, y + 1.0 + r - lift);
    let mut points = vec![(left, if locked { body_top } else { cy + 1.5 })];
    points.extend((0..=8).map(|k| {
        let a = std::f32::consts::PI * (1.0 - k as f32 / 8.0);
        (cx + r * a.cos(), cy - r * a.sin())
    }));
    points.push((right, body_top + 1.0));
    s.polyline(&points, color, 2.0)?;
    s.fill_rect(rect(x, body_top, x + 12.0, body_top + 8.0), color);
    Ok(())
}

impl PanelWindow {
    pub fn new(graphics: &Rc<Graphics>) -> windows::core::Result<Self> {
        let hwnd = window::create_interactive(SURFACE.0 as i32, SURFACE.1 as i32)?;
        let surface = Surface::new(graphics, hwnd, SURFACE.0, SURFACE.1)?;
        Self::with_surface(hwnd, surface)
    }

    /// The panel drawn offscreen where it would show.
    pub fn render_offscreen(graphics: &Rc<Graphics>, state: &PanelState) -> windows::core::Result<crate::Layer> {
        let mut window = Self::with_surface(HWND::default(), Surface::offscreen(graphics, SURFACE.0, SURFACE.1)?)?;
        let (w, h) = scaled(window.draw(state)?, state.scale);
        let full = window.surface.pixels()?;
        let row = SURFACE.0 as usize * 4;
        let bgra = (0..h as usize).flat_map(|r| full[r * row..r * row + w as usize * 4].iter().copied()).collect();
        Ok(crate::Layer { x: state.anchor.0 - w, y: state.anchor.1 - h, width: w as u32, height: h as u32, bgra })
    }

    fn with_surface(hwnd: HWND, surface: Surface) -> windows::core::Result<Self> {
        let format = |size, weight, align| surface.text_format(size, weight, align);
        Ok(Self {
            label: format(15.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            label_right: format(15.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            caption: format(12.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            caption_right: format(12.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            cell: format(17.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            value: format(17.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            value_right: format(17.0, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            headline: format(23.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            button: format(13.5, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            hwnd,
            surface,
            shown: None,
            drawn_in: crate::lang::Language::English,
            placed: None,
            hover: None,
            scale: 1.0,
            hits: Vec::new(),
            press: None,
            dropped: None,
            trace: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Whether the card is following the pointer: the overlay then passes about every
    /// millisecond, as for a dragged map or marker, instead of waiting up to 15 ms per pass.
    pub fn dragging(&self) -> bool {
        self.press.is_some_and(|p| p.dragging)
    }

    /// The surface made again after a device loss (`Graphics::recover`), the shown panel redrawn.
    pub fn rebuild(&mut self) -> windows::core::Result<()> {
        self.surface.rebuild()?;
        match self.shown.take() {
            Some(shown) => self.show(Some(&shown)),
            None => Ok(()),
        }
    }

    pub fn show(&mut self, state: Option<&PanelState>) -> windows::core::Result<()> {
        let Some(state) = state else {
            if self.shown.take().is_some() {
                window::hide(self.hwnd);
                self.placed = None;
                self.hover = None;
                self.press = None;
                self.trace = None;
            }
            return Ok(());
        };
        if self.shown.as_ref() == Some(state) && self.drawn_in == crate::lang::language() {
            return Ok(());
        }
        self.scale = state.scale;
        let (width, height) = scaled(self.draw(state)?, state.scale);
        let anchor = match self.dropped {
            Some((stale, new)) if state.anchor == stale => new,
            _ => {
                self.dropped = None;
                state.anchor
            }
        };
        match (self.press, self.placed) {
            // Mid-drag the card stays under the pointer.
            (Some(p), Some((x, y, _, _))) if p.dragging => {
                window::place_sized(self.hwnd, x, y, width, height);
                self.placed = Some((x, y, width, height));
            }
            _ => self.place(anchor, width, height),
        }
        self.shown = Some(state.clone());
        self.drawn_in = crate::lang::language();
        Ok(())
    }

    /// The button went down at `at` (window px).
    pub fn press(&mut self, at: (i32, i32)) {
        if let Some((x, y, _, _)) = self.placed {
            self.press = Some(Press { at, screen: (x + at.0, y + at.1), window: (x, y), dragging: false });
            self.trace = None;
        }
    }

    /// Capture was lost or cancelled: abort any in-flight drag, snap the card back to where the
    /// drag started, and drop any pending click.
    pub fn cancel_drag(&mut self) {
        if let Some(p) = self.press.take()
            && p.dragging
            && let Some((_, _, width, height)) = self.placed
        {
            window::place_sized(self.hwnd, p.window.0, p.window.1, width, height);
            self.placed = Some((p.window.0, p.window.1, width, height));
        }
        self.trace = None;
    }

    /// The pointer moved to `at` (window px) with the button down: an unlocked card follows it.
    /// Whether the card is being dragged.
    pub fn drag(&mut self, at: (i32, i32)) -> bool {
        let (Some(press), Some(state), Some((x, y, width, height))) = (self.press.as_mut(), self.shown.as_ref(), self.placed) else { return false };
        if state.locked {
            return false;
        }
        let (dx, dy) = (x + at.0 - press.screen.0, y + at.1 - press.screen.1);
        if !press.dragging && dx.abs().max(dy.abs()) < DRAG_START_PX {
            return false;
        }
        press.dragging = true;
        let to = (press.window.0 + dx, press.window.1 + dy);
        window::place_sized(self.hwnd, to.0, to.1, width, height);
        self.placed = Some((to.0, to.1, width, height));
        let now = std::time::Instant::now();
        self.trace = Some(match self.trace {
            Some(t) => DragTrace { last: now, moves: t.moves + 1, longest: t.longest.max(now - t.last), ..t },
            None => DragTrace { started: now, last: now, moves: 1, longest: std::time::Duration::ZERO },
        });
        true
    }

    /// The button came up: the end of a drag (where the card went), or a click where it went down.
    pub fn release(&mut self) -> Option<PanelAction> {
        let press = self.press.take()?;
        if !press.dragging {
            return self.click(press.at);
        }
        if let Some(t) = self.trace.take() {
            let span = (t.last - t.started).as_secs_f64() * 1000.0;
            log::info!(
                "[overlay] panel drag: {} moves, {span:.0} ms, mean gap {:.1} ms, longest {:.1} ms",
                t.moves,
                span / f64::from(t.moves.saturating_sub(1).max(1)),
                t.longest.as_secs_f64() * 1000.0
            );
        }
        let (x, y, width, height) = self.placed?;
        let anchor = (x + width, y + height);
        if let Some(state) = &self.shown {
            self.dropped = Some((state.anchor, anchor));
        }
        Some(PanelAction::Moved(anchor))
    }

    fn place(&mut self, anchor: (i32, i32), width: i32, height: i32) {
        let at = (anchor.0 - width, anchor.1 - height, width, height);
        if self.placed != Some(at) {
            window::place_sized(self.hwnd, at.0, at.1, width, height);
            self.placed = Some(at);
        }
    }

    /// A window point in the card's scale-1 layout.
    fn unscaled(&self, (x, y): (i32, i32)) -> (i32, i32) {
        ((x as f32 / self.scale) as i32, (y as f32 / self.scale) as i32)
    }

    /// Pointer moved (window px) or left (`None`): redraws the hover highlight.
    pub fn hover(&mut self, at: Option<(i32, i32)>) -> windows::core::Result<()> {
        let at = at.map(|p| self.unscaled(p));
        let before = self.hits.iter().position(|(r, _)| self.hover.is_some_and(|p| inside(r, p)));
        let after = self.hits.iter().position(|(r, _)| at.is_some_and(|p| inside(r, p)));
        self.hover = at;
        if before != after
            && let Some(state) = self.shown.clone()
        {
            self.draw(&state)?;
        }
        Ok(())
    }

    /// The action under a click (window px).
    pub fn click(&self, at: (i32, i32)) -> Option<PanelAction> {
        let at = self.unscaled(at);
        self.hits.iter().find(|(r, _)| inside(r, at)).map(|(_, a)| a.clone())
    }

    fn hovered(&self, r: &D2D_RECT_F) -> bool {
        self.hover.is_some_and(|p| inside(r, p))
    }

    /// A charge right-aligned at `right` on `cy`: its bags and its name in its colour, after "Use"
    /// in amber when it is the advice.
    fn charge_right(&self, advice: bool, name: &str, index: u8, right: f32, cy: f32, format: &IDWriteTextFormat) -> windows::core::Result<()> {
        let p = palette();
        let s = &self.surface;
        let colour = charge_colour(index);
        let name_w = s.text_width(name, format)?;
        let bags_x = right - name_w - BAGS_W;
        // A box exactly the measured width can trim the text by rounding.
        s.flat_text(name, format, rect(bags_x + BAGS_W - 6.0, cy - ROW_H / 2.0, right, cy + ROW_H / 2.0), colour);
        s.charge_bags(bags_x, cy, index + 1, colour);
        if advice {
            // "Use {0}": the words around the charge in amber, the charge itself as above.
            let template = t("panel.use");
            let before = template.split("{0}").next().unwrap_or("").trim_end();
            let before_w = s.text_width(before, format)?;
            s.flat_text(before, format, rect(bags_x - 6.0 - before_w - 2.0, cy - ROW_H / 2.0, bags_x - 6.0, cy + ROW_H / 2.0), p.amber);
        }
        Ok(())
    }

    /// An open list from `y` down: a framed drop-down under the value column, a darker box of
    /// rows; the y under it and its rows' clickable areas. The row in use is tinted and framed
    /// amber, the icons keep their own colours.
    fn list(&self, menu: &PanelMenu, mut y: f32) -> windows::core::Result<(f32, Vec<(D2D_RECT_F, PanelAction)>)> {
        let p = palette();
        let s = &self.surface;
        let (left, right) = (MENU_LEFT, WIDTH as f32 - PAD + 4.0);
        let top = y;
        let mut hits = Vec::new();
        s.fill_rect(rect(left, top + 4.0, right, top + ROW_H * menu.items.len() as f32), rgba(10, 13, 15, 0.55));
        // Names line up after the icon column when any row has an icon.
        let bags = |item: &MenuItem| match item.pick {
            MenuPick::Charge(Some(index)) => Some(index),
            _ => None,
        };
        let iconned = menu.items.iter().any(|i| i.kind.as_deref().and_then(crate::shell_icons::for_kind).is_some() || bags(i).is_some());
        for (i, item) in menu.items.iter().enumerate() {
            let r = rect(left, y + if i == 0 { 4.0 } else { 0.0 }, right, y + ROW_H);
            if item.current {
                s.fill_rect(r, rgba(226, 174, 70, 0.22));
                s.stroke_rect(r, p.amber, 1.0);
            } else if self.hovered(&r) {
                s.fill_rect(r, p.hover);
            }
            let detail = if item.current { p.amber } else { p.grey };
            let text_left = if iconned { left + 36.0 } else { left + 8.0 };
            if let Some(icon) = item.kind.as_deref().and_then(crate::shell_icons::for_kind) {
                s.image(icon, crate::shell_icons::SIDE, rect(left + 6.0, y + 3.0, left + 30.0, y + 27.0))?;
            }
            if let Some(index) = bags(item) {
                s.charge_bags(left + 7.0, y + ROW_H / 2.0, index + 1, charge_colour(index));
            }
            s.flat_text(&menu_label(item), &self.value, rect(text_left, y + 1.0, right - 90.0, y + ROW_H + 1.0), p.white);
            if let Some(d) = &item.detail {
                s.flat_text(d, &self.label_right, rect(right - 120.0, y + 1.0, right - 8.0, y + ROW_H + 1.0), detail);
            }
            hits.push((r, PanelAction::Pick(item.pick.clone())));
            y += ROW_H;
        }
        s.stroke_rect(rect(left, top + 4.0, right, y), p.line, 1.0);
        Ok((y, hits))
    }

    /// The one-line card used while scoped: target, distance, charge, or what is missing.
    fn draw_compact(&mut self, state: &PanelState) -> windows::core::Result<i32> {
        let p = palette();
        let (w, h) = (WIDTH as f32, HEADER_H);
        self.hits.clear();
        let s = &self.surface;
        s.set_scale(state.scale);
        s.begin();
        s.fill_rect(rect(0.0, 0.0, w, h), rgba(10, 13, 15, 0.60));
        let mut x = PAD;
        if let Some(label) = &state.selected {
            s.flat_text(label, &self.value, rect(x, 0.0, x + 50.0, h), p.amber);
            x += s.text_width(label, &self.value)? + 14.0;
        }
        if let Some(notice) = &state.notice {
            s.flat_text(notice, &self.label, rect(x, 0.0, w - PAD, h), p.amber);
        } else if let Some(sol) = &state.solution {
            let dist = format!("{:.0} m", sol.distance_m);
            s.flat_text(&dist, &self.value, rect(x, 0.0, x + 100.0, h), p.white);
            let charge = match (&state.charge, &state.recommended) {
                (now, Some(best)) if now.as_ref() != Some(best) => Some((true, best)),
                (Some(now), _) => Some((false, now)),
                (None, _) => None,
            };
            let mut right_limit = w - PAD;
            if let Some((advice, (name, index))) = charge {
                self.charge_right(advice, name, *index, w - PAD, h / 2.0, &self.value_right)?;
                right_limit -= s.text_width(name, &self.value_right)? + BAGS_W;
                if advice {
                    let before = t("panel.use").split("{0}").next().unwrap_or("").trim_end();
                    right_limit -= 6.0 + s.text_width(before, &self.value_right)?;
                }
            }
            let tag = if state.no_disperse {
                Some(t("plan.no_disperse"))
            } else if Self::active_airburst(sol) {
                Some(t("plan.airburst"))
            } else {
                None
            };
            if let Some(text) = tag {
                let left = x + s.text_width(&dist, &self.value)? + 10.0;
                if left + s.text_width(text, &self.caption)? + 8.0 <= right_limit {
                    s.flat_text(text, &self.caption, rect(left, 0.0, right_limit - 6.0, h), p.amber);
                }
            }
        } else if state.selected.is_none() {
            s.flat_text(t("panel.no_target"), &self.label, rect(x, 0.0, w - PAD, h), p.dim);
        }
        s.stroke_rect(rect(0.0, 0.0, w, h), if state.locked { p.line } else { p.amber }, 1.0);
        s.end()?;
        Ok(h as i32)
    }

    /// Draws the card from the top down and returns its height.
    fn draw(&mut self, state: &PanelState) -> windows::core::Result<i32> {
        if state.compact {
            return self.draw_compact(state);
        }
        let p = palette();
        let w = WIDTH as f32;
        let height = self.height(state);
        let h = height as f32;
        self.hits.clear();
        let s = &self.surface;
        s.set_scale(state.scale);
        s.begin();
        s.fill_rect(rect(0.0, 0.0, w, h), rgba(10, 13, 15, 0.60));
        let line = |y: f32| s.fill_rect(rect(0.0, y, w, y + 1.0), p.line);

        // Something in the way: on top, the rest of the card where it was.
        let top = match &state.alert {
            Some(alert) => {
                let lines = crate::status::wrap(s, &alert.fix, &self.caption, w - 2.0 * PAD)?;
                let lines = &lines[..lines.len().min(ALERT_LINES)];
                s.flat_text(&alert.title, &self.label, rect(PAD, 4.0, w - PAD, 28.0), p.amber);
                let mut y = ALERT_TITLE_H;
                for l in lines {
                    s.flat_text(l, &self.caption, rect(PAD, y, w - PAD, y + ALERT_LINE_H), p.white);
                    y += ALERT_LINE_H;
                }
                let h = y + ALERT_PAD;
                line(h);
                h
            }
            None => 0.0,
        };

        // Header: the padlock, the label and the gun button.
        let lock = rect(0.0, top, GEAR_LEFT - 2.0, top + HEADER_H);
        let lock_color = if !state.locked { p.amber } else if self.hovered(&lock) { p.white } else { p.grey };
        padlock(s, LOCK_LEFT, top + (HEADER_H - 15.0) / 2.0, state.locked, lock_color)?;
        self.hits.push((lock, PanelAction::Lock(!state.locked)));
        let gear = rect(GEAR_LEFT - 2.0, top, LABEL_LEFT - 6.0, top + HEADER_H);
        let gear_color = if state.settings_open { p.amber } else if self.hovered(&gear) { p.white } else { p.grey };
        crate::settings::gear(s, GEAR_LEFT + 8.0, top + HEADER_H / 2.0, gear_color)?;
        self.hits.push((gear, PanelAction::Settings(!state.settings_open)));
        s.flat_text(t("common.targets"), &self.label, rect(LABEL_LEFT, top, 200.0, top + HEADER_H), p.grey);
        // Too coarse a location: what to do, in the free space of the header; the
        // amber precision under it names the target.
        if let (Some((_, true)), Some(_)) = (state.precision, &state.selected) {
            let x = LABEL_LEFT + s.text_width(t("common.targets"), &self.label)? + 8.0;
            s.flat_text(t("panel.zoom_in_v1"), &self.caption, rect(x, top, w - PAD - GUN_W - 4.0, top + HEADER_H), p.amber);
        }
        let gun = rect(w - PAD - GUN_W, top + 6.0, w - PAD, top + HEADER_H - 6.0);
        let gun_hover = self.hovered(&gun);
        if state.gun_set {
            if gun_hover {
                s.fill_rect(gun, p.hover);
            }
            s.stroke_rect(gun, if gun_hover { p.white } else { p.line }, 1.0);
            s.flat_text(t("common.update_gun"), &self.button, gun, p.white);
        } else {
            s.fill_rect(gun, p.amber);
            s.flat_text(t("common.set_gun"), &self.button, gun, p.ink);
        }
        self.hits.push((gun, PanelAction::UpdateGun));
        let mut y = top + HEADER_H;
        line(y);

        // Target cells: a row of markers, a row of objectives.
        for objective in [false, true] {
            let row: Vec<&PanelTarget> = state.targets.iter().filter(|t| t.objective == objective).collect();
            if row.is_empty() {
                continue;
            }
            for (i, t) in row.iter().enumerate().take(6) {
                let x = i as f32 * CELL_W;
                let r = rect(x, y + 1.0, x + CELL_W, y + CELL_H);
                let selected = state.selected.as_deref() == Some(t.label.as_str());
                if selected {
                    s.fill_rect(r, p.amber);
                } else if self.hovered(&r) {
                    s.fill_rect(r, p.hover);
                }
                if i > 0 {
                    s.fill_rect(rect(x, y + 1.0, x + 1.0, y + CELL_H), p.line);
                }
                let color = if selected {
                    p.ink
                } else if t.reachable {
                    p.white
                } else {
                    p.dim
                };
                if objective {
                    let (cx, cy, d) = (x + CELL_W / 2.0, y + CELL_H / 2.0 + 0.5, 13.0);
                    let diamond = [(cx, cy - d), (cx + d, cy), (cx, cy + d), (cx - d, cy)];
                    s.polygon(&diamond, None, Some((color, 1.2)))?;
                }
                s.flat_text(&t.label, &self.cell, rect(r.left, r.top, r.right, r.bottom + 1.0), color);
                self.hits.push((r, PanelAction::Select(t.label.clone())));
            }
            y += CELL_H;
            line(y);
        }

        // The selected target (its cell above is amber): distance, height difference, azimuth,
        // small labels above the values like the game's readout; then both arcs.
        if let (Some(_), Some(sol)) = (&state.selected, &state.solution) {
            let columns = [PAD, PAD + 132.0];
            let (label_y, value_y) = (y + 6.0, y + 20.0);
            for (x, name) in columns.iter().zip([t("common.distance"), t("common.height")]) {
                s.flat_text(name, &self.caption, rect(*x, label_y, x + 110.0, label_y + 14.0), p.grey);
            }
            // The marker's precision right after DISTANCE; amber when too coarse.
            if let Some((metres, coarse)) = state.precision {
                let x = columns[0] + s.text_width(t("common.distance"), &self.caption)? + 6.0;
                s.flat_text(&format!("±{metres:.1} m"), &self.caption, rect(x, label_y, columns[1] - 4.0, label_y + 14.0), if coarse { p.amber } else { p.grey });
            }
            s.flat_text(t("common.azimuth"), &self.caption_right, rect(w - PAD - 110.0, label_y, w - PAD, label_y + 14.0), p.grey);
            s.flat_text(&format!("{:.0} m", sol.distance_m), &self.headline, rect(columns[0], value_y, columns[1], value_y + 28.0), p.white);
            s.flat_text(&format!("{:+.1} m", sol.height_m), &self.value, rect(columns[1], value_y + 1.0, columns[1] + 100.0, value_y + 28.0), p.white);
            s.flat_text(&format!("{:06.2}°", sol.azimuth), &self.value_right, rect(w - PAD - 110.0, value_y + 1.0, w - PAD, value_y + 28.0), p.white);
            y += 54.0;
            if state.notice.is_none() {
                if let Some(auto) = state.arc_auto {
                    line(y);
                    let hits = self.arc_switch(auto, state.no_disperse, y, w)?;
                    self.hits.extend(hits);
                    y += SWITCH_H;
                }
                line(y);
                // Two cells like the target cells: the chosen arc amber, the other one to click.
                for (i, arc) in [sol.low, sol.high].into_iter().enumerate() {
                    let x = i as f32 * w / 2.0;
                    let cell = rect(x, y + 1.0, x + w / 2.0, y + ROW_H);
                    let chosen = arc.is_some_and(|a| a.active);
                    if chosen {
                        s.fill_rect(cell, p.amber);
                    } else if arc.is_some() && self.hovered(&cell) {
                        s.fill_rect(cell, p.hover);
                    }
                    if i > 0 {
                        s.fill_rect(rect(x, y, x + 1.0, y + ROW_H), p.line);
                    }
                    // The arc as the plan panel's icon (flat or lobbed), not a word: LOW and HIGH
                    // read as the charges' Low and High.
                    s.arc_glyph(x + PAD + 1.0, y + ROW_H / 2.0 + 5.0, 22.0, 11.0, i == 1, if chosen { p.ink } else { p.grey }, 2.0)?;
                    match arc {
                        Some(a) => {
                            // Beyond the gun's reach: amber on the dark cell, dark red on the amber one.
                            let angle_color = match (a.beyond_reach, chosen) {
                                (true, false) => p.amber,
                                (true, true) => p.ink_alert,
                                (false, true) => p.ink,
                                (false, false) => p.white,
                            };
                            s.flat_text(&format!("{:.2}°", a.elevation), &self.value, rect(x + PAD + ARC_TEXT, y, x + PAD + 110.0, y + ROW_H), angle_color);
                            // Seconds written like the game's countdown ("17.1s"); highlighted when
                            // a time-fuze shell airbursts short of the target on this arc.
                            let tof_color = match (a.airburst_short, chosen) {
                                (true, true) => p.ink_alert,
                                (true, false) => p.amber,
                                (false, true) => p.ink,
                                (false, false) => p.white,
                            };
                            s.flat_text(&format!("{:.1}s", a.time_of_flight), &self.label_right, rect(x + PAD + 100.0, y, x + w / 2.0 - PAD, y + ROW_H), tof_color);
                            self.hits.push((cell, PanelAction::Arc(i == 1)));
                        }
                        None => s.flat_text("—", &self.value, rect(x + PAD + ARC_TEXT, y, x + PAD + 110.0, y + ROW_H), p.dim),
                    }
                }
                y += ROW_H;
                y += self.draw_airburst_note(sol, y, w);
            }
            line(y);
        } else if state.notice.is_none() && !state.targets.is_empty() {
            s.flat_text(t("panel.select_target"), &self.label, rect(PAD, y, w - PAD, y + ROW_H), p.dim);
            y += ROW_H;
            line(y);
        }

        // What is missing for a solution.
        if let Some(notice) = &state.notice {
            s.flat_text(notice, &self.label, rect(PAD, y, w - PAD, y + ROW_H), p.amber);
            y += ROW_H;
            line(y);
        }

        // The shell list, opened from the SHELL row: it grows upwards from it (the card stands on
        // its bottom edge), the row in use selected as the target cells are.
        if let Some(menu) = state.menu.as_ref().filter(|m| m.open) {
            let (below, hits) = self.list(menu, y)?;
            self.hits.extend(hits);
            y = below;
            line(y);
        }

        // Shell with its loading state; its charge with the recommended one when that differs.
        // With a list to pick from, the shell is a button: a caret after it, the list on a click.
        s.flat_text(t("common.shell"), &self.label, rect(PAD, y, PAD + 76.0, y + ROW_H), p.grey);
        let shell_box = rect(PAD + 70.0, y + 3.0, w - PAD - 80.0, y + ROW_H - 3.0);
        let mut caret_x = PAD + 76.0;
        match &state.shell {
            Some(shell) => {
                let (tag, tag_color) = match state.load {
                    PanelLoad::Loaded => (t("common.loaded"), p.green),
                    PanelLoad::Loading => (t("common.loading"), p.amber),
                    PanelLoad::Fired => (t("common.empty"), p.amber),
                    PanelLoad::Empty => ("", p.grey),
                };
                let mut x = PAD + 76.0;
                if let Some(icon) = state.shell_kind.as_deref().and_then(crate::shell_icons::for_kind) {
                    s.image(icon, crate::shell_icons::SIDE, rect(x - 2.0, y + 4.0, x + 20.0, y + 26.0))?;
                    x += 26.0;
                }
                s.flat_text(shell, &self.value, rect(x, y, w - PAD - 78.0, y + ROW_H), p.white);
                caret_x = x + s.text_width(shell, &self.value)?;
                s.flat_text(tag, &self.label_right, rect(w - PAD - 76.0, y, w - PAD, y + ROW_H), tag_color);
            }
            // Not seen loading since the HUD started (or nothing loaded yet).
            None => {
                let unknown = t("plan.none_known");
                s.flat_text(unknown, &self.value, rect(PAD + 76.0, y, w - PAD, y + ROW_H), p.dim);
                caret_x += s.text_width(unknown, &self.value)?;
            }
        }
        if let Some(menu) = &state.menu {
            let hovered = self.hovered(&shell_box);
            if hovered || menu.open {
                s.fill_rect(shell_box, p.hover);
            }
            let max_x = shell_box.right - 14.0;
            if menu.manual {
                // Picked by hand: said in amber after the name.
                let x = caret_x + 8.0;
                let mw = s.text_width(t("common.manual"), &self.caption)?;
                if x + mw <= max_x {
                    s.flat_text(t("common.manual"), &self.caption, rect(x, y + 1.0, max_x, y + ROW_H + 1.0), p.amber);
                    caret_x = x + mw;
                }
            }
            let (cx, cy) = ((caret_x + 11.0).min(shell_box.right - 8.0), y + ROW_H / 2.0);
            let caret = if menu.open { [(cx - 4.0, cy + 2.0), (cx + 4.0, cy + 2.0), (cx, cy - 2.5)] } else { [(cx - 4.0, cy - 2.0), (cx + 4.0, cy - 2.0), (cx, cy + 2.5)] };
            s.polygon(&caret, Some(if hovered || menu.open { p.white } else { p.grey }), None)?;
            self.hits.push((shell_box, PanelAction::Menu(!menu.open)));
        }
        y += ROW_H;
        if state.charge.is_some() || state.recommended.is_some() || state.charge_menu.is_some() {
            // The charge list opens above the CHARGE row, as the shell list above the SHELL row.
            if let Some(menu) = state.charge_menu.as_ref().filter(|m| m.open) {
                line(y);
                let (below, hits) = self.list(menu, y)?;
                self.hits.extend(hits);
                y = below;
            }
            line(y);
            s.flat_text(t("common.charge"), &self.label, rect(PAD, y, PAD + 76.0, y + ROW_H), p.grey);
            let mut caret_x = PAD + 76.0;
            match &state.charge {
                Some((now, index)) => {
                    // The bags, then the name in the charge's colour, as everywhere a charge shows.
                    let colour = charge_colour(*index);
                    s.charge_bags(PAD + 76.0, y + ROW_H / 2.0, index + 1, colour);
                    s.flat_text(now, &self.value, rect(PAD + 76.0 + BAGS_W, y, PAD + 200.0, y + ROW_H), colour);
                    caret_x += BAGS_W + s.text_width(now, &self.value)?;
                }
                // A shell with charges whose loaded charge was not read.
                None if state.charge_menu.is_some() && state.shell.is_some() => {
                    let unknown = t("plan.none_known");
                    s.flat_text(unknown, &self.value, rect(PAD + 76.0, y, PAD + 170.0, y + ROW_H), p.dim);
                    caret_x += s.text_width(unknown, &self.value)?;
                }
                None => {}
            }
            if let Some(menu) = &state.charge_menu {
                let has_rec = state.recommended.as_ref().is_some_and(|r| state.charge.as_ref() != Some(r));
                let box_right = if has_rec { w - PAD - 120.0 } else { w - PAD };
                let charge_box = rect(PAD + 70.0, y + 3.0, box_right, y + ROW_H - 3.0);
                let hovered = self.hovered(&charge_box);
                if hovered || menu.open {
                    s.fill_rect(charge_box, p.hover);
                }
                let max_x = charge_box.right - 14.0;
                if menu.manual {
                    let x = caret_x + 8.0;
                    let mw = s.text_width(t("common.manual"), &self.caption)?;
                    if x + mw <= max_x {
                        s.flat_text(t("common.manual"), &self.caption, rect(x, y + 1.0, max_x, y + ROW_H + 1.0), p.amber);
                        caret_x = x + mw;
                    }
                }
                let (cx, cy) = ((caret_x + 11.0).min(charge_box.right - 8.0), y + ROW_H / 2.0);
                let caret = if menu.open { [(cx - 4.0, cy + 2.0), (cx + 4.0, cy + 2.0), (cx, cy - 2.5)] } else { [(cx - 4.0, cy - 2.0), (cx + 4.0, cy - 2.0), (cx, cy + 2.5)] };
                s.polygon(&caret, Some(if hovered || menu.open { p.white } else { p.grey }), None)?;
                self.hits.push((charge_box, PanelAction::ChargeMenu(!menu.open)));
            }
            if let Some((best, index)) = state.recommended.as_ref().filter(|r| state.charge.as_ref() != Some(*r)) {
                self.charge_right(true, best, *index, w - PAD, y + ROW_H / 2.0, &self.value_right)?;
            }
            y += ROW_H;
        }
        debug_assert!((y - h).abs() < 0.5, "drawn height {y} vs measured {h}");
        s.stroke_rect(rect(0.0, 0.0, w, h), if state.locked { p.line } else { p.amber }, 1.0);
        s.end()?;
        Ok(height)
    }

    /// Height of the card for `state`, section by section as `draw` lays them out.
    /// Automatic or the player's arc: a caption, then two segments at the right, the one in force
    /// framed amber. Only AUTO is clicked (to go back); choosing the other arc makes it MANUAL.
    fn arc_switch(&self, auto: bool, no_disperse: bool, y: f32, w: f32) -> windows::core::Result<Vec<(D2D_RECT_F, PanelAction)>> {
        let p = palette();
        let s = &self.surface;
        s.flat_text(t("panel.arc"), &self.caption, rect(PAD, y, 160.0, y + SWITCH_H), p.grey);
        let segments = [(t("plan.auto"), true), (t("common.manual"), false)];
        let mut widths = [0.0f32; 2];
        for (i, (name, _)) in segments.iter().enumerate() {
            widths[i] = s.text_width(name, &self.caption)? + 22.0;
        }
        let (top, bottom) = (y + 5.0, y + SWITCH_H - 5.0);
        let switch_left = w - PAD - widths.iter().sum::<f32>();
        if no_disperse {
            let x = PAD + s.text_width(t("panel.arc"), &self.caption)? + 6.0;
            s.flat_text(&format!("· {}", t("plan.no_disperse")), &self.caption, rect(x, y, switch_left - 6.0, y + SWITCH_H), p.amber);
        }
        let mut x = switch_left;
        let mut hits = Vec::new();
        for ((name, value), width) in segments.iter().zip(widths) {
            let r = rect(x, top, x + width, bottom);
            let on = *value == auto;
            let clickable = !on && *value;
            if on {
                s.stroke_rect(rect(r.left + 0.75, r.top + 0.75, r.right - 0.75, r.bottom - 0.75), p.amber, 1.5);
            } else {
                if clickable && self.hovered(&r) {
                    s.fill_rect(r, p.hover);
                }
                s.stroke_rect(rect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5), p.line, 1.0);
            }
            if clickable {
                hits.push((r, PanelAction::ArcAuto));
            }
            let tw = s.text_width(name, &self.caption)?;
            let color = if on { p.amber } else if clickable { p.grey } else { p.dim };
            s.flat_text(name, &self.caption, rect(r.left + (width - tw) / 2.0, r.top, r.right, r.bottom), color);
            x += width;
        }
        Ok(hits)
    }

    /// The alert's height above the header (0 without one).
    fn alert_height(&self, state: &PanelState) -> f32 {
        let Some(alert) = &state.alert else { return 0.0 };
        let lines = crate::status::wrap(&self.surface, &alert.fix, &self.caption, WIDTH as f32 - 2.0 * PAD).map_or(1, |l| l.len().clamp(1, ALERT_LINES));
        ALERT_TITLE_H + lines as f32 * ALERT_LINE_H + ALERT_PAD
    }

    fn height(&self, state: &PanelState) -> i32 {
        let mut h = HEADER_H + self.alert_height(state);
        for objective in [false, true] {
            if state.targets.iter().any(|t| t.objective == objective) {
                h += CELL_H;
            }
        }
        if let (Some(_), Some(sol)) = (&state.selected, &state.solution) {
            h += 54.0;
            if state.notice.is_none() {
                h += ROW_H + if state.arc_auto.is_some() { SWITCH_H } else { 0.0 } + Self::airburst_note_height(sol);
            }
        } else if state.notice.is_none() && !state.targets.is_empty() {
            h += ROW_H;
        }
        if state.notice.is_some() {
            h += ROW_H;
        }
        if let Some(menu) = state.menu.as_ref().filter(|m| m.open) {
            h += ROW_H * menu.items.len() as f32;
        }
        h += ROW_H;
        if state.charge.is_some() || state.recommended.is_some() || state.charge_menu.is_some() {
            if let Some(menu) = state.charge_menu.as_ref().filter(|m| m.open) {
                h += ROW_H * menu.items.len() as f32;
            }
            h += ROW_H;
        }
        (h as i32).min(MAX_HEIGHT)
    }

    fn active_airburst(sol: &PanelSolution) -> bool {
        [sol.low, sol.high].into_iter().flatten().any(|a| a.active && a.airburst_short)
    }

    fn airburst_note_height(sol: &PanelSolution) -> f32 {
        if Self::active_airburst(sol) { ROW_H } else { 0.0 }
    }

    fn draw_airburst_note(&self, sol: &PanelSolution, y: f32, w: f32) -> f32 {
        if !Self::active_airburst(sol) {
            return 0.0;
        }
        let p = palette();
        self.surface.fill_rect(rect(0.0, y, w, y + 1.0), p.line);
        self.surface.flat_text(t("panel.airburst_short"), &self.label, rect(PAD, y, w - PAD, y + ROW_H), p.amber);
        ROW_H
    }
}

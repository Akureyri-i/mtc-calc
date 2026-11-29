//! The flight panel, under the minimap: each shot while it flies, its path from the gun to where it
//! is predicted to come down over the ground along its line of fire, the shell moving along it in
//! time and the seconds left; then the X it made against the prediction, and the card goes. Shots
//! predicted to come down on one spot share a card; cards stack downwards in the order fired.
//!
//! Drawn like the plan panel's terrain profile (same ground, same charge colours and bag pills) on
//! the game's translucent dark card; the shell flies as its type's icon (`flight_shells`), turned
//! along the path. A button on each card folds the stack to the cards' text rows (one state for
//! all, kept by the HUD). The shell moves on its own: the window redraws itself while a shell
//! flies, from the times the HUD gave, so the motion does not wait for the HUD's frames.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};

use crate::lang::{t, tf};
use crate::map_marks::{CHARGE_COLORS, UNCHARGED_COLOR};
use crate::panel::{PanelAction, inside, palette, rect};
use crate::plan::HeightScale;
use crate::render::{CapMetrics, Graphics, Kept, Surface, rgba};
use crate::settings::Setting;
use crate::window;

/// Card width at scale 1: the minimap's width in the reference layout, so the stack lines up under it.
pub const WIDTH: i32 = 354;
const PAD: f32 = 14.0;
const HEADER_H: f32 = 36.0;
const PROFILE_H: f32 = 104.0;
const CARD_H: f32 = HEADER_H + PROFILE_H;
/// A folded card: its text row.
const FOLDED_H: f32 = HEADER_H + 4.0;
/// The fold button at the right of each card's text row.
const BUTTON: f32 = 26.0;
/// Space between cards, and between the minimap and the first.
pub const GAP: f32 = 8.0;
/// Cards on screen at most.
pub const MAX_CARDS: usize = 3;
/// Points of a path per second (the ballistics' frame rate).
const PATH_HZ: f32 = 60.0;
/// Redraws while a shell flies: often enough that it moves about `STEP_PX` on screen a redraw,
/// between these (a flat shot crosses the card in a few seconds, a lobbed one in a minute; the
/// seconds left show tenths, which is all a folded stack redraws for). The overlay thread sleeps to
/// each (`next_frame`): waiting on the system timer's 15.6 ms steps they came 11–21 a second,
/// unevenly, and the shell moved in jumps.
const FRAME: Duration = Duration::from_micros(33_333);
const FRAME_SLOW: Duration = Duration::from_millis(100);
const STEP_PX: f32 = 0.5;
/// The game's yellow X.
const X_COLOUR: (u8, u8, u8) = (226, 194, 22);
const INK: (u8, u8, u8) = (14, 17, 19);

#[derive(Clone, Debug, PartialEq)]
pub struct FlightState {
    /// Screen position of the stack's top-right corner (under the minimap's right edge).
    pub right: i32,
    pub top: i32,
    /// The HUD's scale (1 at the reference layout).
    pub scale: f32,
    /// The cards show their text rows only.
    pub folded: bool,
    pub cards: Vec<FlightCard>,
}

/// One landing spot and the shots fired at it.
#[derive(Clone, Debug, PartialEq)]
pub struct FlightCard {
    /// Where it comes down: m from the gun, and the ground there above the gun's (m).
    pub distance_m: f32,
    pub landing_m: f32,
    /// The charge's name and colour index (`CHARGE_COLORS`); `None` for a shell without charges.
    pub charge: Option<(String, u8)>,
    /// The shell's data `type` ("HE"): the icon it flies as.
    pub kind: Option<String>,
    /// (m from the gun, m above the gun's ground), a little past the landing.
    pub ground: Vec<(f32, f32)>,
    /// The shell's path, one point every 1/60 s from launch to the landing.
    pub path: Vec<(f32, f32)>,
    pub shells: Vec<FlightShell>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlightShell {
    pub fired_at: Instant,
    /// The predicted flight time (s).
    pub time_s: f32,
    pub landed: Landing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Landing {
    Flying,
    /// Its X off the predicted point along the line of fire (beyond positive) and across it (right
    /// positive), in metres, read on a map at `m_per_px`.
    Seen { along_m: f32, across_m: f32, m_per_px: f32 },
    /// No X seen for it.
    Unseen,
}

impl FlightShell {
    fn elapsed(&self, now: Instant) -> f32 {
        now.saturating_duration_since(self.fired_at).as_secs_f32()
    }
}

impl FlightCard {
    fn flying(&self) -> impl Iterator<Item = &FlightShell> {
        self.shells.iter().filter(|s| s.landed == Landing::Flying)
    }
}

fn card_h(folded: bool) -> f32 {
    if folded { FOLDED_H } else { CARD_H }
}

/// The window's size (px) for `cards` cards at `scale`.
fn window_size(cards: usize, scale: f32, folded: bool) -> (i32, i32) {
    let h = cards as f32 * card_h(folded) + cards.saturating_sub(1) as f32 * GAP;
    ((WIDTH as f32 * scale).ceil() as i32, (h * scale).ceil() as i32)
}

/// Card `i`'s fold button (window px at scale 1).
fn button_rect(i: usize, folded: bool) -> D2D_RECT_F {
    let top = i as f32 * (card_h(folded) + GAP) + (HEADER_H - BUTTON) / 2.0 + 1.0;
    let right = WIDTH as f32 - PAD;
    rect(right - BUTTON, top, right, top + BUTTON)
}

/// Where the header's right-hand text ends: left of the fold button.
const TEXT_RIGHT: f32 = WIDTH as f32 - PAD - BUTTON - 8.0;

struct Font {
    format: IDWriteTextFormat,
    metrics: CapMetrics,
}

struct Fonts {
    distance: Font,
    tag: Font,
    small: Font,
    count_right: Font,
    unit_right: Font,
    result_right: Font,
    result_small_right: Font,
}

pub struct FlightWindow {
    hwnd: HWND,
    surface: Surface,
    fonts: Fonts,
    shown: Option<FlightState>,
    drawn_in: crate::lang::Language,
    placed: Option<(i32, i32, i32, i32)>,
    drawn_at: Option<Instant>,
    capacity: f32,
    /// Redraws and their time since `take_draws`.
    draws: (u32, Duration),
    /// Each card's still parts as last drawn, and what they were drawn from.
    kept: RefCell<Vec<(StillKey, Kept)>>,
    /// The flying shells' pictures on this surface's device, by name.
    pictures: RefCell<Vec<(&'static str, Kept)>>,
    /// The pointer over the window (window px) and the fold button under it.
    hover: Option<(i32, i32)>,
    hovered: Option<usize>,
    /// Where the button went down (window px at scale 1).
    press: Option<(f32, f32)>,
}

fn charge_colour(card: &FlightCard) -> D2D1_COLOR_F {
    let (r, g, b) = card.charge.as_ref().map_or(UNCHARGED_COLOR, |(_, i)| CHARGE_COLORS[usize::from((*i).min(2))]);
    rgba(r, g, b, 1.0)
}

/// The point of `points` (x ascending) at `x`, interpolated.
fn height_at(points: &[(f32, f32)], x: f32) -> f32 {
    match points.iter().position(|p| p.0 >= x) {
        Some(0) => points[0].1,
        Some(i) => {
            let (a, b) = (points[i - 1], points[i]);
            let k = if b.0 > a.0 { (x - a.0) / (b.0 - a.0) } else { 0.0 };
            a.1 + (b.1 - a.1) * k
        }
        None => points.last().map_or(0.0, |p| p.1),
    }
}

/// Where along `path` the shell is `elapsed` s after launch (the last point once it is there).
fn along_path(path: &[(f32, f32)], elapsed: f32) -> (f32, f32) {
    let f = (elapsed * PATH_HZ).max(0.0);
    let i = f.floor() as usize;
    if i + 1 >= path.len() {
        return path.last().copied().unwrap_or((0.0, 0.0));
    }
    let (a, b, k) = (path[i], path[i + 1], f - i as f32);
    (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k)
}

/// A miss in metres to the step the map it was read on allows.
fn rounded(m: f32, m_per_px: f32) -> i32 {
    let step = if m_per_px >= 5.0 {
        10.0
    } else if m_per_px >= 2.0 {
        5.0
    } else {
        1.0
    };
    ((m.abs() / step).round() * step) as i32
}

/// "30 m long · 10 m right", each part only when it rounds to something.
pub fn miss_text(along_m: f32, across_m: f32, m_per_px: f32) -> String {
    let (along, across) = (rounded(along_m, m_per_px), rounded(across_m, m_per_px));
    let mut parts = Vec::new();
    if along > 0 {
        let m = along.to_string();
        parts.push(if along_m > 0.0 { tf("flight.long", &[&m]) } else { tf("flight.short", &[&m]) });
    }
    if across > 0 {
        let m = across.to_string();
        parts.push(if across_m > 0.0 { tf("flight.right", &[&m]) } else { tf("flight.left", &[&m]) });
    }
    if parts.is_empty() { t("flight.on_point").to_owned() } else { parts.join(" · ") }
}

impl FlightWindow {
    pub fn new(graphics: &Rc<Graphics>) -> windows::core::Result<Self> {
        let (w, h) = window_size(MAX_CARDS, 1.0, false);
        let hwnd = window::create_interactive(w, h)?;
        let surface = Surface::new(graphics, hwnd, w as u32, h as u32)?;
        Self::with_surface(hwnd, surface)
    }

    /// The stack drawn offscreen where it would show, as at `now`.
    pub fn render_offscreen(graphics: &Rc<Graphics>, state: &FlightState, now: Instant) -> windows::core::Result<crate::Layer> {
        let (sw, sh) = window_size(MAX_CARDS, state.scale.max(1.0), false);
        let window = Self::with_surface(HWND::default(), Surface::offscreen(graphics, sw as u32, sh as u32)?)?;
        let (w, h) = window_size(state.cards.len().min(MAX_CARDS), state.scale, state.folded);
        window.draw(state, now)?;
        let full = window.surface.pixels()?;
        let row = sw as usize * 4;
        let bgra = (0..h as usize).flat_map(|y| full[y * row..y * row + w as usize * 4].iter().copied()).collect();
        Ok(crate::Layer { x: state.right - w, y: state.top, width: w as u32, height: h as u32, bgra })
    }

    fn with_surface(hwnd: HWND, surface: Surface) -> windows::core::Result<Self> {
        let font = |size: f32, weight: DWRITE_FONT_WEIGHT, align: DWRITE_TEXT_ALIGNMENT| -> windows::core::Result<Font> {
            let format = surface.text_format(size, weight, align)?;
            let metrics = surface.cap_metrics(&format)?;
            Ok(Font { format, metrics })
        };
        let (l, r) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING);
        let (reg, med, bold) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_BOLD);
        let fonts = Fonts {
            distance: font(17.0, med, l)?,
            tag: font(12.0, bold, l)?,
            small: font(13.0, reg, l)?,
            count_right: font(22.0, bold, r)?,
            unit_right: font(14.0, med, r)?,
            result_right: font(15.0, med, r)?,
            result_small_right: font(13.0, med, r)?,
        };
        Ok(Self {
            hwnd,
            surface,
            fonts,
            shown: None,
            drawn_in: crate::lang::Language::English,
            placed: None,
            drawn_at: None,
            capacity: 1.0,
            draws: (0, Duration::ZERO),
            kept: RefCell::new(Vec::new()),
            pictures: RefCell::new(Vec::new()),
            hover: None,
            hovered: None,
            press: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// The surface made again after a device loss, the shown stack redrawn.
    pub fn rebuild(&mut self) -> windows::core::Result<()> {
        self.surface.rebuild()?;
        self.kept.borrow_mut().clear();
        self.pictures.borrow_mut().clear();
        match self.shown.take() {
            Some(shown) => self.show(Some(&shown)),
            None => Ok(()),
        }
    }

    pub fn show(&mut self, state: Option<&FlightState>) -> windows::core::Result<()> {
        let Some(state) = state.filter(|s| !s.cards.is_empty()) else {
            if self.shown.take().is_some() {
                window::hide(self.hwnd);
                self.placed = None;
                self.hover = None;
                self.hovered = None;
                self.press = None;
            }
            return Ok(());
        };
        if self.shown.as_ref() == Some(state) && self.drawn_in == crate::lang::language() {
            return Ok(());
        }
        self.shown = Some(state.clone());
        self.drawn_in = crate::lang::language();
        self.hovered = self.button_at(self.hover);
        self.redraw(Instant::now())
    }

    /// The fold button under `at` (window px).
    fn button_at(&self, at: Option<(i32, i32)>) -> Option<usize> {
        let state = self.shown.as_ref()?;
        let (x, y) = at?;
        let p = ((x as f32 / state.scale) as i32, (y as f32 / state.scale) as i32);
        (0..state.cards.len().min(MAX_CARDS)).find(|&i| inside(&button_rect(i, state.folded), p))
    }

    /// The pointer moved to `at` (window px), or left the window (`None`).
    pub fn hover(&mut self, at: Option<(i32, i32)>) -> windows::core::Result<()> {
        self.hover = at;
        let hovered = self.button_at(at);
        if hovered != self.hovered {
            self.hovered = hovered;
            self.redraw(Instant::now())?;
        }
        Ok(())
    }

    /// The button went down at `at` (window px).
    pub fn press(&mut self, at: (i32, i32)) {
        self.press = self.button_at(Some(at)).map(|_| (at.0 as f32, at.1 as f32));
    }

    /// The button came up: a press on a fold button folds or unfolds the stack.
    pub fn release(&mut self) -> Option<PanelAction> {
        let folded = self.shown.as_ref()?.folded;
        self.press.take().map(|_| PanelAction::Set(Setting::FlightFold(!folded)))
    }

    /// How soon to redraw while shells fly (`None`: nothing moves): the fastest crosses the card
    /// in its flight time, and moves about `STEP_PX` a redraw; a folded stack only counts down.
    fn frame(state: &FlightState) -> Option<Duration> {
        let span = (WIDTH as f32 - 2.0 * PAD) * state.scale;
        let fastest = state.cards.iter().flat_map(|c| c.flying()).map(|sh| sh.time_s).fold(f32::INFINITY, f32::min);
        if !fastest.is_finite() {
            return None;
        }
        Some(if state.folded { FRAME_SLOW } else { Duration::from_secs_f32(STEP_PX * fastest.max(0.1) / span).clamp(FRAME, FRAME_SLOW) })
    }

    /// When the next redraw is due while shells fly (`None`: nothing moves).
    pub fn next_frame(&self) -> Option<Instant> {
        let frame = self.shown.as_ref().and_then(Self::frame)?;
        Some(self.drawn_at.map_or_else(Instant::now, |at| at + frame))
    }

    /// Redraws while a shell flies; returns whether it drew.
    pub fn tick(&mut self, now: Instant) -> windows::core::Result<bool> {
        let Some(frame) = self.shown.as_ref().and_then(Self::frame) else { return Ok(false) };
        if self.drawn_at.is_some_and(|at| now.saturating_duration_since(at) < frame) {
            return Ok(false);
        }
        self.redraw(now)?;
        Ok(true)
    }

    /// Redraws and their total time since the last call.
    pub fn take_draws(&mut self) -> (u32, Duration) {
        std::mem::take(&mut self.draws)
    }

    /// The time `frames` redraws of `state` take offscreen, a shell's flight apart.
    pub fn draw_cost(graphics: &Rc<Graphics>, state: &FlightState, frames: u32) -> windows::core::Result<Duration> {
        let (sw, sh) = window_size(MAX_CARDS, state.scale.max(1.0), false);
        let window = Self::with_surface(HWND::default(), Surface::offscreen(graphics, sw as u32, sh as u32)?)?;
        let start = Instant::now();
        for i in 0..frames {
            window.draw(state, start + FRAME * i)?;
        }
        Ok(start.elapsed())
    }

    fn redraw(&mut self, now: Instant) -> windows::core::Result<()> {
        let started = Instant::now();
        let Some(state) = self.shown.clone() else { return Ok(()) };
        if state.scale > self.capacity {
            let (w, h) = window_size(MAX_CARDS, state.scale, false);
            self.surface.resize_window((w as u32, h as u32))?;
            self.capacity = state.scale;
        }
        self.draw(&state, now)?;
        let (w, h) = window_size(state.cards.len().min(MAX_CARDS), state.scale, state.folded);
        let at = (state.right - w, state.top, w, h);
        if self.placed != Some(at) {
            window::place_sized(self.hwnd, at.0, at.1, at.2, at.3);
            self.placed = Some(at);
        }
        self.drawn_at = Some(now);
        self.draws.0 += 1;
        self.draws.1 += started.elapsed();
        Ok(())
    }

    fn txt(&self, text: &str, font: &Font, left: f32, right: f32, cy: f32, color: D2D1_COLOR_F) {
        self.surface.text_on_caps(text, &font.format, &font.metrics, left, right, cy, color);
    }

    fn width(&self, text: &str, font: &Font) -> windows::core::Result<f32> {
        self.surface.text_width(text, &font.format)
    }

    fn draw(&self, state: &FlightState, now: Instant) -> windows::core::Result<()> {
        let s = &self.surface;
        s.set_scale(state.scale);
        // Each card's still parts are kept in a bitmap while they stay the same; only what moves
        // is drawn on every redraw (redrawing all of it took about three times as long).
        let cards: Vec<&FlightCard> = state.cards.iter().take(MAX_CARDS).collect();
        let height = card_h(state.folded);
        {
            let mut kept = self.kept.borrow_mut();
            kept.truncate(cards.len());
            let size = ((WIDTH as f32 * state.scale).ceil() as u32, (height * state.scale).ceil() as u32);
            let language = crate::lang::language();
            for (i, card) in cards.iter().enumerate() {
                let key = StillKey::of(card, state.scale, state.folded, language);
                if kept.get(i).is_some_and(|k| k.0 == key) {
                    continue;
                }
                let bitmap = s.keep(size, |_| self.still(card, state.folded))?;
                if i < kept.len() {
                    kept[i] = (key, bitmap);
                } else {
                    kept.push((key, bitmap));
                }
            }
        }
        s.begin();
        let kept = self.kept.borrow();
        for (i, card) in cards.iter().enumerate() {
            let top = i as f32 * (height + GAP);
            s.draw_kept(&kept[i].1, (0.0, top));
            self.moving(card, top, now, state.folded)?;
            self.button(i, state.folded);
        }
        s.end()
    }

    /// Card `i`'s fold button: a square key like the plan panel's TERRAIN toggle, its chevron
    /// pointing where the card goes (up: fold, down: unfold).
    fn button(&self, i: usize, folded: bool) {
        let p = palette();
        let s = &self.surface;
        let r = button_rect(i, folded);
        let hovered = self.hovered == Some(i);
        if hovered {
            s.fill_rect(r, p.hover);
        }
        s.stroke_rect(rect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5), if hovered { p.white } else { rgba(235, 238, 228, 0.43) }, 1.0);
        let (cx, cy) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        let d = if folded { 1.0 } else { -1.0 };
        s.line((cx - 5.0, cy - 2.5 * d), (cx, cy + 2.5 * d), p.white, 2.0);
        s.line((cx, cy + 2.5 * d), (cx + 5.0, cy - 2.5 * d), p.white, 2.0);
    }

    /// The game's bag capsule for a charge: three pills, `bags` filled.
    fn pills(&self, x: f32, cy: f32, bags: u8, color: D2D1_COLOR_F) {
        let s = &self.surface;
        for i in 0..3u8 {
            let bx = x + f32::from(i) * 8.0;
            if i < bags {
                s.rounded(rect(bx, cy - 6.0, bx + 6.0, cy + 6.0), 2.0, Some(color), None);
            } else {
                s.rounded(rect(bx + 0.5, cy - 5.5, bx + 5.5, cy + 5.5), 2.0, None, Some((D2D1_COLOR_F { a: color.a * 0.6, ..color }, 1.0)));
            }
        }
    }

    /// The card's parts that stay as they are while it shows, its top at 0: the card, distance
    /// and charge, how it came down, and unless folded the ground, the whole path, the gun, the
    /// predicted landing and the Xs.
    fn still(&self, c: &FlightCard, folded: bool) -> windows::core::Result<()> {
        let p = palette();
        let s = &self.surface;
        let f = &self.fonts;
        let w = WIDTH as f32;
        let colour = charge_colour(c);
        s.fill_rect(rect(0.0, 0.0, w, card_h(folded)), rgba(14, 17, 19, 0.80));
        // A thin line of the charge's colour along the top edge: which card is which charge at a glance.
        s.fill_rect(rect(0.0, 0.0, w, 2.0), D2D1_COLOR_F { a: 0.85, ..colour });
        let cy = HEADER_H / 2.0 + 1.0;
        let n = c.shells.len();
        let seen = c.shells.iter().filter(|sh| matches!(sh.landed, Landing::Seen { .. })).count();
        let flying = c.flying().next().is_some();
        // How it came down, on the right once all are down.
        let result = (!flying).then(|| {
            if n > 1 {
                (tf("flight.landed", &[&seen.to_string(), &n.to_string()]), p.white)
            } else if let Some(Landing::Seen { along_m, across_m, m_per_px }) = c.shells.first().map(|sh| sh.landed) {
                (miss_text(along_m, across_m, m_per_px), p.white)
            } else {
                (t("flight.unseen").to_owned(), p.grey)
            }
        });
        // Several shots: how many, and while some still fly how many are down.
        let count = (n > 1).then(|| if flying && seen > 0 { tf("flight.landed", &[&seen.to_string(), &n.to_string()]) } else { format!("×{n}") });
        let distance = format!("{:.0} m", c.distance_m);
        let distance_w = self.width(&distance, &f.distance)?;
        let name_w = match &c.charge {
            Some((name, _)) => self.width(name, &f.tag)? + 10.0,
            None => 0.0,
        };
        let count_w = match &count {
            Some(text) => self.width(text, &f.small)?,
            None => 0.0,
        };
        let pills_w = if c.charge.is_some() { 3.0 * 8.0 + 6.0 } else { 0.0 };
        let left_end = |name: bool| PAD + distance_w + 12.0 + pills_w + if name { name_w } else { 0.0 } + count_w;
        // The result fits beside the rest, in a smaller size if need be, else without the charge's
        // name (its bag capsule and colour still say it).
        let (mut result_font, mut show_name) = (&f.result_right, true);
        if let Some((text, _)) = &result {
            let (big, small) = (self.width(text, &f.result_right)?, self.width(text, &f.result_small_right)?);
            let room = |name: bool| TEXT_RIGHT - left_end(name) - 10.0;
            if big > room(true) {
                if small <= room(true) {
                    result_font = &f.result_small_right;
                } else {
                    show_name = false;
                    result_font = if big <= room(false) { &f.result_right } else { &f.result_small_right };
                }
            }
        }
        self.txt(&distance, &f.distance, PAD, w, cy, p.white);
        let mut x = PAD + distance_w + 12.0;
        // The charge as the game shows it on its cards: the bag capsule, then its name.
        if let Some((name, index)) = &c.charge {
            self.pills(x, cy, index + 1, colour);
            x += pills_w;
            if show_name {
                self.txt(name, &f.tag, x, w, cy, colour);
                x += name_w;
            }
        }
        if let Some(text) = &count {
            self.txt(text, &f.small, x, w, cy, p.grey);
        }
        if let Some((text, colour)) = &result {
            self.txt(text, result_font, TEXT_RIGHT - 260.0, TEXT_RIGHT, cy, *colour);
        }
        if folded {
            return Ok(());
        }

        let g = Frame::of(c, 0.0);
        s.push_clip(rect(g.left - 6.0, g.top - 6.0, g.right + 6.0, g.bottom + 1.0));
        let mut outline: Vec<(f32, f32)> = vec![(g.x(0.0), g.bottom)];
        outline.extend(c.ground.iter().map(|&(x, h)| (g.x(x), g.y(h))));
        outline.push((g.x(g.ground_end), g.bottom));
        s.polygon(&outline, Some(rgba(206, 210, 203, 0.14)), None)?;
        let ridge: Vec<(f32, f32)> = c.ground.iter().map(|&(x, h)| (g.x(x), g.y(h))).collect();
        if ridge.len() >= 2 {
            s.polyline(&ridge, rgba(235, 238, 228, 0.62), 1.5)?;
        }
        // The path: dashed and faint while a shell is still on it (the flown part is drawn solid
        // over it as it goes); once all are down, solid and a little dimmer.
        let all: Vec<(f32, f32)> = g.points(c).iter().map(|&(_, q)| q).collect();
        if all.len() >= 2 {
            if c.flying().next().is_some() {
                s.dashed_polyline(&all, D2D1_COLOR_F { a: 0.5, ..colour }, 1.5, (6.0, 5.0))?;
            } else {
                s.polyline(&all, D2D1_COLOR_F { a: 0.7, ..colour }, 2.0)?;
            }
        }
        s.pop_clip();
        // The gun, and the predicted landing as the map's white sight.
        s.circle(g.x(0.0), g.y(0.0), 3.5, p.white);
        let (lx, ly) = (g.x(c.distance_m), g.y(c.landing_m));
        let ink = rgba(INK.0, INK.1, INK.2, 0.9);
        s.ring(lx, ly, 6.0, ink, 3.5);
        s.ring(lx, ly, 6.0, p.white, 1.5);
        for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            s.line((lx + dx * 8.0, ly + dy * 8.0), (lx + dx * 11.0, ly + dy * 11.0), p.white, 1.5);
        }
        // The Xs where the game drew them along the line, in its yellow; past the frame an arrow.
        let yellow = rgba(X_COLOUR.0, X_COLOUR.1, X_COLOUR.2, 1.0);
        for sh in &c.shells {
            let Landing::Seen { along_m, .. } = sh.landed else { continue };
            let at_m = c.distance_m + along_m;
            if at_m > g.end {
                let gy = g.y(height_at(&c.ground, g.ground_end)) - 8.0;
                let tip = g.right + 8.0;
                s.triangle([(tip - 11.0, gy - 8.0), (tip + 1.5, gy), (tip - 11.0, gy + 8.0)], ink)?;
                s.triangle([(tip - 9.0, gy - 5.5), (tip, gy), (tip - 9.0, gy + 5.5)], yellow)?;
                continue;
            }
            let (cx, cy) = (g.x(at_m), g.y(height_at(&c.ground, at_m)));
            let arm = 5.5;
            for (dx, dy) in [(1.0, 1.0), (1.0, -1.0)] {
                s.line((cx - arm * dx, cy - arm * dy), (cx + arm * dx, cy + arm * dy), ink, 5.0);
            }
            for (dx, dy) in [(1.0, 1.0), (1.0, -1.0)] {
                s.line((cx - arm * dx, cy - arm * dy), (cx + arm * dx, cy + arm * dy), yellow, 2.5);
            }
        }
        Ok(())
    }

    /// What moves, over the kept card at `top`: the seconds left, and unless folded the flown
    /// part of the path and the shells in flight.
    fn moving(&self, c: &FlightCard, top: f32, now: Instant, folded: bool) -> windows::core::Result<()> {
        let next = c.flying().map(|sh| sh.time_s - sh.elapsed(now)).fold(f32::INFINITY, f32::min);
        if !next.is_finite() {
            return Ok(());
        }
        let p = palette();
        let s = &self.surface;
        let f = &self.fonts;
        let cy = top + HEADER_H / 2.0 + 1.0;
        let left = next.max(0.0);
        let unit = " s";
        let uw = self.width(unit, &f.unit_right)?;
        self.txt(unit, &f.unit_right, TEXT_RIGHT - uw - 2.0, TEXT_RIGHT, cy, p.grey);
        self.txt(&format!("{left:.1}"), &f.count_right, TEXT_RIGHT - 200.0, TEXT_RIGHT - uw, cy, if left > 0.0 { p.white } else { p.dim });
        if folded {
            return Ok(());
        }
        let g = Frame::of(c, top);
        let colour = charge_colour(c);
        let lead = c.flying().map(|sh| sh.elapsed(now)).fold(f32::NEG_INFINITY, f32::max);
        let reached = (lead * PATH_HZ).floor() as usize;
        let mut flown: Vec<(f32, f32)> = g.points(c).iter().take_while(|&&(i, _)| i <= reached).map(|&(_, q)| q).collect();
        let (hx, hy) = along_path(&c.path, lead);
        flown.push((g.x(hx), g.y(hy)));
        if flown.len() >= 2 {
            s.push_clip(rect(g.left - 6.0, g.top - 6.0, g.right + 6.0, g.bottom + 1.0));
            s.polyline(&flown, colour, 2.5)?;
            s.pop_clip();
        }
        // The shells: their type's icon turned along the path (a white dot for types without
        // one); one past its time waits at the landing.
        let sprite = c.kind.as_deref().and_then(crate::flight_shells::for_kind);
        let ink = rgba(INK.0, INK.1, INK.2, 0.9);
        s.push_clip(rect(0.0, top + HEADER_H, WIDTH as f32, top + CARD_H));
        for sh in c.flying() {
            let e = sh.elapsed(now);
            let (x, h) = along_path(&c.path, e);
            let (px, py) = (g.x(x), g.y(h));
            match sprite {
                Some(sp) => {
                    // The direction on screen: towards where it is a moment later (or from a
                    // moment before, once it waits at the end of its path).
                    let last = c.path.len().saturating_sub(1) as f32 / PATH_HZ;
                    let (e0, e1) = if e + 0.05 < last { (e, e + 0.05) } else { ((last - 0.05).max(0.0), last) };
                    let (a, b) = (along_path(&c.path, e0), along_path(&c.path, e1));
                    let degrees = (g.y(b.1) - g.y(a.1)).atan2(g.x(b.0) - g.x(a.0)).to_degrees();
                    let picture = self.picture(sp)?;
                    s.draw_turned(&picture, sp.anchor, (px, py), 1.0 / crate::flight_shells::store(), degrees);
                }
                None => {
                    s.circle(px, py, 8.0, rgba(255, 255, 255, 0.16));
                    s.circle(px, py, 5.0, ink);
                    s.circle(px, py, 3.5, p.white);
                }
            }
        }
        s.pop_clip();
        Ok(())
    }

    /// A flying shell's picture on this surface's device, made once.
    fn picture(&self, sp: &'static crate::flight_shells::Sprite) -> windows::core::Result<std::cell::Ref<'_, Kept>> {
        let index = {
            let mut pictures = self.pictures.borrow_mut();
            match pictures.iter().position(|(n, _)| *n == sp.name.as_str()) {
                Some(i) => i,
                None => {
                    pictures.push((sp.name.as_str(), self.surface.picture(&sp.bgra, sp.width, sp.height)?));
                    pictures.len() - 1
                }
            }
        };
        Ok(std::cell::Ref::map(self.pictures.borrow(), |p| &p[index].1))
    }
}

/// What a card's kept bitmap was drawn from: everything but the shells' launch times.
#[derive(Clone, Debug, PartialEq)]
struct StillKey {
    distance_m: f32,
    landing_m: f32,
    charge: Option<(String, u8)>,
    ground: Vec<(f32, f32)>,
    path_len: usize,
    path_end: Option<(f32, f32)>,
    landed: Vec<Landing>,
    scale: f32,
    folded: bool,
    language: crate::lang::Language,
}

impl StillKey {
    fn of(c: &FlightCard, scale: f32, folded: bool, language: crate::lang::Language) -> Self {
        Self {
            distance_m: c.distance_m,
            landing_m: c.landing_m,
            charge: c.charge.clone(),
            ground: c.ground.clone(),
            path_len: c.path.len(),
            path_end: c.path.last().copied(),
            landed: c.shells.iter().map(|sh| sh.landed).collect(),
            scale,
            folded,
            language,
        }
    }
}

/// A card's profile frame: metres along and heights to px, as the plan panel's profile.
struct Frame {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    end: f32,
    ground_end: f32,
    heights: HeightScale,
}

impl Frame {
    fn of(c: &FlightCard, card_top: f32) -> Self {
        let (left, right) = (PAD + 4.0, WIDTH as f32 - PAD - 4.0);
        let (top, bottom) = (card_top + HEADER_H + 6.0, card_top + CARD_H - 12.0);
        let ground_end = c.ground.last().map_or(c.distance_m, |g| g.0);
        let end = ground_end.max(c.distance_m * 1.04).max(1.0);
        let (gmin, gmax) = c.ground.iter().map(|g| g.1).chain([0.0, c.landing_m]).fold((f32::MAX, f32::MIN), |(lo, hi), h| (lo.min(h), hi.max(h)));
        let apex = c.path.iter().map(|q| q.1).fold(f32::MIN, f32::max);
        Self { left, right, top, bottom, end, ground_end, heights: HeightScale::new(gmin, gmax, apex, c.distance_m, bottom - top) }
    }

    fn x(&self, m: f32) -> f32 {
        self.left + (self.right - self.left) * m / self.end
    }

    fn y(&self, h: f32) -> f32 {
        self.bottom - self.heights.px(h)
    }

    /// The path's points a pixel or more apart (a point a frame is thousands for a lobbed shot),
    /// each with its index in the path.
    fn points(&self, c: &FlightCard) -> Vec<(usize, (f32, f32))> {
        let mut points: Vec<(usize, (f32, f32))> = Vec::new();
        for (i, &(x, h)) in c.path.iter().enumerate() {
            let q = (self.x(x), self.y(h));
            if points.last().is_none_or(|&(_, l)| (q.0 - l.0).hypot(q.1 - l.1) >= 1.0 || i + 1 == c.path.len()) {
                points.push((i, q));
            }
        }
        points
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_follows_its_path_in_time() {
        let path: Vec<(f32, f32)> = (0..=120).map(|i| (i as f32 * 10.0, 0.0)).collect();
        assert_eq!(along_path(&path, 0.0), (0.0, 0.0));
        assert_eq!(along_path(&path, 1.0), (600.0, 0.0));
        assert!((along_path(&path, 1.0 / 120.0).0 - 5.0).abs() < 1e-3);
        // Past its time it waits at the end.
        assert_eq!(along_path(&path, 5.0), (1200.0, 0.0));
    }

    #[test]
    fn misses_round_to_what_the_map_shows() {
        assert_eq!(rounded(34.0, 15.0), 30);
        assert_eq!(rounded(-7.0, 3.0), 5);
        assert_eq!(rounded(2.4, 0.8), 2);
        assert_eq!(rounded(4.0, 15.0), 0);
    }

    #[test]
    fn a_folded_stack_is_its_text_rows() {
        let (_, open) = window_size(3, 1.0, false);
        let (_, folded) = window_size(3, 1.0, true);
        assert_eq!(open, (3.0 * CARD_H + 2.0 * GAP) as i32);
        assert_eq!(folded, (3.0 * FOLDED_H + 2.0 * GAP) as i32);
        // Each card's button sits in its own text row.
        for folded in [false, true] {
            for i in 0..3 {
                let r = button_rect(i, folded);
                let top = i as f32 * (card_h(folded) + GAP);
                assert!(r.top >= top && r.bottom <= top + HEADER_H, "{i} {folded}");
            }
        }
    }
}

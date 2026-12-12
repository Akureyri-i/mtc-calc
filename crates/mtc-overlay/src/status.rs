//! The status card: where the calculator is stuck and what to do about it, shown at the panel's
//! place while the panel does not show (no readout to stand by). One problem at a time: a title
//! in amber, what to do under it in white, a cross that hides it for the run, and buttons for a
//! problem report and the checklist when they help.

use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, IDWriteTextFormat};

use crate::lang::t;
use crate::panel::{DiagAction, PanelAction, WIDTH, inside, palette, rect};
use crate::render::{Graphics, Surface, rgba};
use crate::window;

/// Layout at scale 1 (the reference configuration), as the panel's.
const PAD: f32 = 12.0;
const TITLE_H: f32 = 30.0;
const LINE_H: f32 = 18.0;
const BUTTON_H: f32 = 22.0;
const BUTTON_GAP: f32 = 8.0;
/// The tallest card: a title, four lines and the buttons.
const MAX_HEIGHT: f32 = TITLE_H + 4.0 * LINE_H + BUTTON_GAP + BUTTON_H + PAD;
const MAX_SCALE: f32 = 1.6;
const SURFACE: (u32, u32) = ((WIDTH as f32 * MAX_SCALE) as u32, (MAX_HEIGHT * MAX_SCALE) as u32 + 2);

#[derive(Clone, Debug, PartialEq)]
pub struct StatusCard {
    /// Screen position of the card's bottom-right corner (the panel's anchor).
    pub anchor: (i32, i32),
    /// The scale the card is drawn at (the panel's).
    pub scale: f32,
    /// Which problem it is: the cross hides this one for the run (`PanelAction::Dismiss`).
    pub kind: String,
    pub title: String,
    pub body: String,
    /// Buttons: make a problem report, open the checklist.
    pub report: bool,
    pub checklist: bool,
}

pub struct StatusWindow {
    hwnd: HWND,
    surface: Surface,
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    button: IDWriteTextFormat,
    shown: Option<StatusCard>,
    drawn_in: crate::lang::Language,
    placed: Option<(i32, i32, i32, i32)>,
    hover: Option<(i32, i32)>,
    scale: f32,
    hits: Vec<(D2D_RECT_F, PanelAction)>,
    pressed: Option<(i32, i32)>,
}

/// `text` broken into lines no wider than `width` in `format`: at spaces, and between any two
/// Chinese characters; closing punctuation stays with what it closes, opening punctuation with
/// what it opens, and a name in Chinese quotation marks (a setting's) stays whole.
pub(crate) fn wrap(surface: &Surface, text: &str, format: &IDWriteTextFormat, width: f32) -> windows::core::Result<Vec<String>> {
    let wide = |c: char| c as u32 >= 0x2E80;
    let opening = |c: char| "\u{201c}\u{2018}\u{ff08}\u{300c}\u{300a}(".contains(c);
    let mut tokens: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in text.chars() {
        if quoted {
            word.push(c);
            quoted = c != '\u{201d}';
            continue;
        }
        let closing = "\u{ff0c}\u{3002}\u{3001}\u{ff1a}\u{ff1b}\u{ff09}\u{300d}\u{201d}\u{ff01}\u{ff1f},.;:)".contains(c);
        if closing {
            word.push(c);
            if wide(c) {
                tokens.push(std::mem::take(&mut word));
            }
            continue;
        }
        if opening(c) {
            if !word.is_empty() && !word.chars().all(opening) {
                tokens.push(std::mem::take(&mut word));
            }
            word.push(c);
            quoted = c == '\u{201c}';
            continue;
        }
        if wide(c) {
            if !word.is_empty() && !word.chars().all(opening) {
                tokens.push(std::mem::take(&mut word));
            }
            word.push(c);
            continue;
        }
        if word.chars().last().is_some_and(wide) && !word.chars().all(opening) {
            tokens.push(std::mem::take(&mut word));
        }
        word.push(c);
        if c == ' ' {
            tokens.push(std::mem::take(&mut word));
        }
    }
    if !word.is_empty() {
        tokens.push(word);
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for token in tokens {
        let candidate = format!("{line}{token}");
        if !line.is_empty() && surface.text_width(candidate.trim_end(), format)? > width {
            lines.push(line.trim_end().to_owned());
            line = token.trim_start().to_owned();
        } else {
            line = candidate;
        }
    }
    if !line.trim().is_empty() {
        lines.push(line.trim_end().to_owned());
    }
    Ok(lines)
}

impl StatusWindow {
    pub fn new(graphics: &Rc<Graphics>) -> windows::core::Result<Self> {
        let hwnd = window::create_interactive(SURFACE.0 as i32, SURFACE.1 as i32)?;
        let surface = Surface::new(graphics, hwnd, SURFACE.0, SURFACE.1)?;
        Self::with_surface(hwnd, surface)
    }

    /// The card drawn offscreen where it would show.
    pub fn render_offscreen(graphics: &Rc<Graphics>, card: &StatusCard) -> windows::core::Result<crate::Layer> {
        let mut window = Self::with_surface(HWND::default(), Surface::offscreen(graphics, SURFACE.0, SURFACE.1)?)?;
        window.scale = card.scale;
        let (w, h) = window.draw(card)?;
        let full = window.surface.pixels()?;
        let row = SURFACE.0 as usize * 4;
        let bgra = (0..h as usize).flat_map(|r| full[r * row..r * row + w as usize * 4].iter().copied()).collect();
        Ok(crate::Layer { x: card.anchor.0 - w, y: card.anchor.1 - h, width: w as u32, height: h as u32, bgra })
    }

    fn with_surface(hwnd: HWND, surface: Surface) -> windows::core::Result<Self> {
        let format = |size, align| surface.text_format(size, DWRITE_FONT_WEIGHT_MEDIUM, align);
        Ok(Self {
            title: format(15.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            body: format(13.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            button: format(12.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            hwnd,
            surface,
            shown: None,
            drawn_in: crate::lang::Language::English,
            placed: None,
            hover: None,
            scale: 1.0,
            hits: Vec::new(),
            pressed: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn rebuild(&mut self) -> windows::core::Result<()> {
        self.surface.rebuild()?;
        match self.shown.take() {
            Some(shown) => self.show(Some(&shown)),
            None => Ok(()),
        }
    }

    pub fn show(&mut self, card: Option<&StatusCard>) -> windows::core::Result<()> {
        let Some(card) = card else {
            if self.shown.take().is_some() {
                window::hide(self.hwnd);
                self.placed = None;
                self.hover = None;
                self.pressed = None;
            }
            return Ok(());
        };
        if self.shown.as_ref() == Some(card) && self.drawn_in == crate::lang::language() {
            return Ok(());
        }
        self.scale = card.scale;
        let (w, h) = self.draw(card)?;
        let at = (card.anchor.0 - w, card.anchor.1 - h, w, h);
        if self.placed != Some(at) {
            window::place_sized(self.hwnd, at.0, at.1, w, h);
            self.placed = Some(at);
        }
        self.shown = Some(card.clone());
        self.drawn_in = crate::lang::language();
        Ok(())
    }

    fn unscaled(&self, (x, y): (i32, i32)) -> (i32, i32) {
        ((x as f32 / self.scale).round() as i32, (y as f32 / self.scale).round() as i32)
    }

    pub fn press(&mut self, at: (i32, i32)) {
        self.pressed = Some(self.unscaled(at));
    }

    /// Capture was lost or cancelled: drop any pending click.
    pub fn cancel(&mut self) {
        self.pressed = None;
    }

    /// The button came up: the click where it went down.
    pub fn release(&mut self) -> Option<PanelAction> {
        let at = self.pressed.take()?;
        self.hits.iter().find(|(r, _)| inside(r, at)).map(|(_, a)| a.clone())
    }

    pub fn hover(&mut self, at: Option<(i32, i32)>) -> windows::core::Result<()> {
        let at = at.map(|p| self.unscaled(p));
        let before = self.hits.iter().position(|(r, _)| self.hover.is_some_and(|p| inside(r, p)));
        let after = self.hits.iter().position(|(r, _)| at.is_some_and(|p| inside(r, p)));
        self.hover = at;
        if before != after
            && let Some(card) = self.shown.clone()
        {
            self.draw(&card)?;
        }
        Ok(())
    }

    fn hovered(&self, r: &D2D_RECT_F) -> bool {
        self.hover.is_some_and(|p| inside(r, p))
    }

    /// Draws the card; its size on screen.
    fn draw(&mut self, card: &StatusCard) -> windows::core::Result<(i32, i32)> {
        let p = palette();
        let w = WIDTH as f32;
        let lines = wrap(&self.surface, &card.body, &self.body, w - 2.0 * PAD)?;
        let lines = &lines[..lines.len().min(4)];
        let buttons = card.report || card.checklist;
        let h = TITLE_H + LINE_H * lines.len() as f32 + if buttons { BUTTON_GAP + BUTTON_H } else { 0.0 } + PAD;
        self.hits.clear();
        let s = &self.surface;
        s.set_scale(card.scale);
        s.begin();
        s.fill_rect(rect(0.0, 0.0, w, h), rgba(10, 13, 15, 0.60));
        s.flat_text(&card.title, &self.title, rect(PAD, 7.0, w - PAD - 24.0, TITLE_H), p.amber);
        // The cross: hides this problem for the run.
        let close = rect(w - 30.0, 0.0, w, TITLE_H);
        let cross = if self.hovered(&close) { p.white } else { p.grey };
        let (cx, cy) = (w - PAD - 5.0, 17.0);
        s.polyline(&[(cx - 5.0, cy - 5.0), (cx + 5.0, cy + 5.0)], cross, 1.6)?;
        s.polyline(&[(cx - 5.0, cy + 5.0), (cx + 5.0, cy - 5.0)], cross, 1.6)?;
        self.hits.push((close, PanelAction::Dismiss(card.kind.clone())));
        let mut y = TITLE_H;
        for line in lines {
            s.flat_text(line, &self.body, rect(PAD, y, w - PAD, y + LINE_H), p.white);
            y += LINE_H;
        }
        if buttons {
            y += BUTTON_GAP;
            let mut x = PAD;
            let mut add = |label: &str, action: PanelAction, s: &Surface, hits: &mut Vec<(D2D_RECT_F, PanelAction)>, hover: Option<(i32, i32)>| -> windows::core::Result<()> {
                let bw = s.text_width(label, &self.button)? + 18.0;
                let r = rect(x, y, x + bw, y + BUTTON_H);
                if hover.is_some_and(|h| inside(&r, h)) {
                    s.fill_rect(r, p.hover);
                }
                s.stroke_rect(rect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5), p.line, 1.0);
                s.flat_text(label, &self.button, r, p.white);
                hits.push((r, action));
                x += bw + 8.0;
                Ok(())
            };
            if card.report {
                add(t("status.report"), PanelAction::Diag(DiagAction::CreateReport), s, &mut self.hits, self.hover)?;
            }
            if card.checklist {
                add(t("status.checklist"), PanelAction::Checklist(true), s, &mut self.hits, self.hover)?;
            }
        }
        s.stroke_rect(rect(0.5, 0.5, w - 0.5, h - 0.5), p.line, 1.0);
        s.end()?;
        Ok(((w * card.scale).ceil() as i32, (h * card.scale).ceil() as i32))
    }
}

//! The loading UI's text reader for the display configuration on screen: the game's characters as
//! the engine draws them there (`mtc_vision::game_font`), at the size Roblox's text setting gives
//! (`set_factor`, from the angle readout's fit).

use mtc_vision::layout::UiLayout;
use mtc_vision::text::TextReader;

/// A configuration and the text size multiple its templates are drawn at, in thousandths (a key
/// that compares exactly).
type Key = (UiLayout, u32);

fn milli(factor: f32) -> u32 {
    (factor * 1000.0).round() as u32
}

pub struct UiText {
    /// Roblox's text size multiple (1: the default), from the angle readout's fit.
    factor: f32,
    /// The configuration and multiple the reader last handed out is for.
    ready: Option<Key>,
}

impl UiText {
    pub fn new() -> Self {
        Self { factor: 1.0, ready: None }
    }

    /// The game's text this many times its default size (Roblox's text size raised).
    pub fn set_factor(&mut self, factor: f32) {
        self.factor = factor;
    }

    /// Called every frame with the configuration on screen: the reader for it, when that is not the
    /// one last handed out.
    pub fn poll(&mut self, layout: UiLayout) -> Option<TextReader> {
        let key = (layout, milli(self.factor));
        if self.ready.replace(key) == Some(key) {
            return None;
        }
        Some(TextReader::for_layout(&layout, f64::from(self.factor)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configuration_gets_its_reader_once() {
        let mut text = UiText::new();
        let other = UiLayout { width: 1920, height: 840, dpi: 120 };
        assert!(text.poll(UiLayout::REFERENCE).is_some());
        assert!(text.poll(UiLayout::REFERENCE).is_none(), "handed out once");
        assert!(text.poll(other).is_some());
        text.set_factor(1.2);
        assert!(text.poll(other).is_some(), "drawn again at another text size");
        assert!(text.poll(other).is_none());
    }
}

//! Logs the game's keys (F fires, M and X open the maps, 1–6 pick shells) to `keys.jsonl` and
//! the mouse buttons and wheel to `mouse.jsonl` while Roblox is in front, so the HUD's reads
//! triggered by a key or a click can be replayed offline. Only these keys and only in development
//! recordings: the HUD itself logs no input.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use mtc_capture::window::WindowGeometry;
use mtc_dataset::{KeyEvent, MouseEvent, MouseKind};
use mtc_input::{InputEvent, MouseButton};

use crate::Control;

/// F, M, X, 1–6 (virtual-key codes).
const KEYS: [u16; 9] = [0x46, 0x4D, 0x58, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36];

/// A mouse event as the session keeps it: the cursor in frame coordinates (the window at
/// `geometry`), stamped `unix_ms`. `None` for a key.
fn mouse_event(event: &InputEvent, geometry: &WindowGeometry, unix_ms: u64) -> Option<MouseEvent> {
    match *event {
        InputEvent::Button { button, down, pos, .. } => {
            let kind = match button {
                MouseButton::Left => MouseKind::Left,
                MouseButton::Right => MouseKind::Right,
                MouseButton::Middle => MouseKind::Middle,
            };
            Some(MouseEvent { kind, down, notches: 0.0, pos: geometry.screen_to_frame(pos.0, pos.1), unix_ms })
        }
        InputEvent::Wheel { notches, pos, .. } => Some(MouseEvent { kind: MouseKind::Wheel, down: false, notches, pos: geometry.screen_to_frame(pos.0, pos.1), unix_ms }),
        InputEvent::Key { .. } => None,
    }
}

/// One JSON line.
fn write_line(file: &mut BufWriter<File>, json: serde_json::Result<String>) {
    if let Ok(json) = json {
        let _ = writeln!(file, "{json}");
    }
}

/// `dir`: the session folder. The mouse log is created at once (a session with the file and no
/// lines had no clicks); the key log with the first key.
pub fn spawn(dir: &Path, control: Arc<Control>) {
    let keys_path: PathBuf = dir.join("keys.jsonl");
    let mouse_path: PathBuf = dir.join("mouse.jsonl");
    std::thread::spawn(move || {
        let input = match mtc_input::Input::spawn(KEYS.to_vec(), || true) {
            Ok(input) => input,
            Err(error) => {
                eprintln!("Key and mouse log unavailable: {error}");
                return;
            }
        };
        let mut keys: Option<BufWriter<File>> = None;
        let mut mouse = File::create(&mouse_path).ok().map(BufWriter::new);
        let mut roblox = None;
        while !control.stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
            let events = input.drain();
            if events.is_empty() {
                continue;
            }
            if roblox.as_ref().is_none_or(|w| !mtc_capture::window::is_foreground(w)) {
                roblox = mtc_capture::window::find_roblox();
            }
            let Some(window) = roblox.as_ref().filter(|w| mtc_capture::window::is_foreground(w)) else { continue };
            let geometry = WindowGeometry::query(window).ok();
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            for event in events {
                let (InputEvent::Key { at, .. } | InputEvent::Button { at, .. } | InputEvent::Wheel { at, .. }) = event;
                let unix_ms = now.saturating_sub(at.elapsed().as_millis() as u64);
                if let InputEvent::Key { vk, down, .. } = event {
                    if keys.is_none() {
                        keys = File::create(&keys_path).ok().map(BufWriter::new);
                    }
                    if let Some(file) = keys.as_mut() {
                        write_line(file, serde_json::to_string(&KeyEvent { vk, down, unix_ms }));
                    }
                } else if let (Some(file), Some(geometry)) = (mouse.as_mut(), geometry.as_ref())
                    && let Some(event) = mouse_event(&event, geometry, unix_ms)
                {
                    write_line(file, serde_json::to_string(&event));
                }
            }
            for file in [keys.as_mut(), mouse.as_mut()].into_iter().flatten() {
                let _ = file.flush();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtc_capture::window::Rect;
    use std::time::Instant;

    /// A window whose visible frame starts at (100, 50) on screen.
    fn geometry() -> WindowGeometry {
        WindowGeometry { frame: Rect { x: 100, y: 50, width: 2560, height: 1368 }, client: Rect { x: 100, y: 84, width: 2560, height: 1334 }, dpi: 144 }
    }

    #[test]
    fn each_button_keeps_its_own_kind_and_the_cursor_in_frame_coordinates() {
        let at = Instant::now();
        for (button, kind) in [(MouseButton::Left, MouseKind::Left), (MouseButton::Right, MouseKind::Right), (MouseButton::Middle, MouseKind::Middle)] {
            for down in [true, false] {
                let event = mouse_event(&InputEvent::Button { button, down, pos: (1380, 750), at }, &geometry(), 7).expect("a mouse event");
                assert_eq!(event, MouseEvent { kind, down, notches: 0.0, pos: (1280, 700), unix_ms: 7 });
            }
        }
    }

    #[test]
    fn a_wheel_turn_keeps_its_notches() {
        let event = mouse_event(&InputEvent::Wheel { notches: -3.0, pos: (90, 60), at: Instant::now() }, &geometry(), 9).expect("a mouse event");
        assert_eq!(event, MouseEvent { kind: MouseKind::Wheel, down: false, notches: -3.0, pos: (-10, 10), unix_ms: 9 });
    }

    #[test]
    fn a_key_is_no_mouse_event() {
        assert_eq!(mouse_event(&InputEvent::Key { vk: 0x46, down: true, at: Instant::now() }, &geometry(), 1), None);
    }
}

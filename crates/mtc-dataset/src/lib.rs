//! Dataset layout shared by the recorder, the labelling tools and the recognizer tests.
//!
//! ```text
//! datasets/
//!   raw/<session>/              local only (git-ignored)
//!     session.json              SessionInfo
//!     frames.jsonl              one FrameMeta per saved frame, in save order
//!     frames/<t_ms>.png         full captured frame, BGRA converted to RGB
//!     keys.jsonl                one KeyEvent per game key pressed or released (newer recordings)
//!     mouse.jsonl               one MouseEvent per mouse button or wheel event (newer recordings)
//!   labels/<session>.jsonl      committed: one FrameLabel per labelled frame
//! ```
//!
//! Frame coordinates are pixels of the captured frame (the window's visible bounds, title bar
//! included). `FrameMeta::geometry` converts them to client or screen coordinates.

pub mod eval;
pub mod image;
pub mod labels;

use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

use mtc_capture::window::WindowGeometry;
use serde::{Deserialize, Serialize};

pub use labels::FrameLabel;

/// Written once when a recording session starts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    /// Local start time, RFC 3339.
    pub started_at: String,
    pub recorder_version: String,
    /// Window geometry when capture first started.
    pub geometry: Option<WindowGeometry>,
}

/// Why a frame was saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveReason {
    /// Regular sample for background and scene variety.
    Periodic,
    /// From the in-memory history dumped by a mark.
    MarkHistory,
    /// Recorded at the burst rate right after a mark.
    MarkFollow,
    /// Single snapshot requested by hotkey.
    Snapshot,
    /// Continuous recording toggled by hotkey.
    Continuous,
    /// Saved automatically while the full map (V1) or the scope map (V2) is open.
    Map,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameMeta {
    /// Image path relative to the session directory.
    pub file: String,
    /// Capture time in milliseconds since the session started (frame timestamp, not save time).
    pub t_ms: u64,
    /// Wall clock at capture, Unix milliseconds.
    pub unix_ms: u64,
    pub reason: SaveReason,
    /// Index of the mark this frame belongs to, for mark history and follow frames.
    pub mark: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub geometry: WindowGeometry,
    /// Cursor in frame coordinates (can lie outside the frame).
    pub cursor: Option<(i32, i32)>,
    pub roblox_foreground: bool,
    /// What the saved frame keeps (`mtc_vision::kept::Keep`: "hud", "bottom"), the rest painted
    /// black; absent for a whole frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
}

/// A game key (F, M, X, 1–6) pressed or released while Roblox was in front.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct KeyEvent {
    /// Virtual-key code.
    pub vk: u16,
    pub down: bool,
    /// Wall clock, Unix milliseconds.
    pub unix_ms: u64,
}

/// What a logged mouse event was.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseKind {
    Left,
    Right,
    Middle,
    Wheel,
}

/// A mouse button pressed or released, or the wheel turned, while Roblox was in front.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MouseEvent {
    pub kind: MouseKind,
    /// A button went down (up otherwise); false for the wheel.
    #[serde(default)]
    pub down: bool,
    /// Wheel notches, positive away from the user; 0 for a button.
    #[serde(default)]
    pub notches: f32,
    /// Cursor in frame coordinates then (can lie outside the frame).
    pub pos: (i32, i32),
    /// Wall clock, Unix milliseconds.
    pub unix_ms: u64,
}

/// A recorded session on disk.
pub struct Session {
    pub dir: PathBuf,
    pub info: SessionInfo,
    pub frames: Vec<FrameMeta>,
}

impl Session {
    pub fn open(dir: impl AsRef<Path>) -> io::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        let info = serde_json::from_reader(File::open(dir.join("session.json"))?)?;
        let frames = read_jsonl(&dir.join("frames.jsonl"))?;
        Ok(Self { dir, info, frames })
    }

    pub fn frame_path(&self, meta: &FrameMeta) -> PathBuf {
        self.dir.join(&meta.file)
    }

    /// The wall clock (Unix ms) at session time 0: the median over the frames, each stamped with
    /// both clocks. `None` for a session without frames.
    fn clock_offset(&self) -> Option<i64> {
        let mut offsets: Vec<i64> = self.frames.iter().map(|f| f.unix_ms as i64 - f.t_ms as i64).collect();
        offsets.sort_unstable();
        offsets.get(offsets.len() / 2).copied()
    }

    /// The game keys logged, oldest first, each with its session time (ms, the frames' clock);
    /// none for recordings made before keys were logged.
    pub fn keys(&self) -> Vec<(u64, KeyEvent)> {
        let Some(offset) = self.clock_offset() else { return Vec::new() };
        let keys: Vec<KeyEvent> = read_jsonl(&self.dir.join("keys.jsonl")).unwrap_or_default();
        keys.into_iter().map(|k| ((k.unix_ms as i64 - offset).max(0) as u64, k)).collect()
    }

    /// Whether the recorder logged the mouse for this session: it creates the file when it
    /// starts, so a session with the file and no events had no clicks.
    pub fn has_mouse_log(&self) -> bool {
        self.dir.join("mouse.jsonl").is_file()
    }

    /// The mouse buttons and wheel turns logged, oldest first, each with its session time (ms,
    /// the frames' clock); none for recordings made before the mouse was logged.
    pub fn mouse(&self) -> Vec<(u64, MouseEvent)> {
        let Some(offset) = self.clock_offset() else { return Vec::new() };
        let events: Vec<MouseEvent> = read_jsonl(&self.dir.join("mouse.jsonl")).unwrap_or_default();
        let mut events: Vec<(u64, MouseEvent)> = events.into_iter().map(|e| ((e.unix_ms as i64 - offset).max(0) as u64, e)).collect();
        events.sort_by_key(|(t, _)| *t);
        events
    }
}

/// The repository's `datasets/` folder: the nearest one at or above the current folder (tests run
/// in their crate's folder, the tools at the repository root). Found at run time so the build
/// keeps no folder of the machine it was made on.
pub fn datasets_dir() -> PathBuf {
    let here = std::env::current_dir().unwrap_or_default();
    here.ancestors().map(|d| d.join("datasets")).find(|d| d.is_dir()).unwrap_or_else(|| here.join("datasets"))
}

/// The folder of recorded sessions: the nearest `datasets/raw` at or above the current folder.
/// The recordings stay out of version control, so a second working tree of the repository has
/// the labels but not them; one kept inside the first tree finds the first tree's here.
pub fn raw_dir() -> PathBuf {
    let here = std::env::current_dir().unwrap_or_default();
    here.ancestors().map(|d| d.join("datasets").join("raw")).find(|d| d.is_dir()).unwrap_or_else(|| datasets_dir().join("raw"))
}

/// Whether the recorded sessions are on this machine (`datasets/`, kept out of the public
/// repository): the tests over them skip without them.
pub fn recordings_present() -> bool {
    raw_dir().is_dir() && datasets_dir().join("labels").is_dir()
}

/// Every recorded session under `datasets/raw`, oldest first.
pub fn sessions() -> io::Result<Vec<Session>> {
    let raw = raw_dir();
    let mut dirs: Vec<PathBuf> = match std::fs::read_dir(&raw) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.join("session.json").is_file())
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    dirs.sort();
    dirs.into_iter().map(Session::open).collect()
}

/// Labels of one session, from `datasets/labels/<session>.jsonl`.
pub fn labels(session_id: &str) -> io::Result<Vec<FrameLabel>> {
    let path = datasets_dir().join("labels").join(format!("{session_id}.jsonl"));
    if !path.is_file() {
        return Ok(Vec::new());
    }
    read_jsonl(&path)
}

pub fn read_jsonl<T: for<'de> Deserialize<'de>>(path: &Path) -> io::Result<Vec<T>> {
    let mut items = Vec::new();
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        items.push(serde_json::from_str(&line)?);
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtc_capture::window::Rect;

    fn frame(t_ms: u64, unix_ms: u64) -> FrameMeta {
        let rect = Rect { x: 0, y: 0, width: 2560, height: 1368 };
        FrameMeta {
            file: format!("frames/{t_ms}.png"),
            t_ms,
            unix_ms,
            reason: SaveReason::Map,
            mark: None,
            width: 2560,
            height: 1368,
            geometry: WindowGeometry { frame: rect, client: rect, dpi: 144 },
            cursor: None,
            roblox_foreground: true,
            kept: None,
        }
    }

    fn session_in(dir: &Path, frames: Vec<FrameMeta>) -> Session {
        let info = SessionInfo { id: "test".into(), started_at: String::new(), recorder_version: String::new(), geometry: None };
        Session { dir: dir.to_path_buf(), info, frames }
    }

    /// A folder of its own under the system's temporary folder, emptied first.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mtc-dataset-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch folder");
        dir
    }

    #[test]
    fn mouse_events_come_back_on_the_frames_clock() {
        let dir = scratch("mouse");
        // Session time 0 is at wall clock 1 000 000 ms.
        let session = session_in(&dir, vec![frame(0, 1_000_000), frame(500, 1_000_500), frame(1000, 1_001_003)]);
        let lines = [
            MouseEvent { kind: MouseKind::Right, down: false, notches: 0.0, pos: (1284, 705), unix_ms: 1_000_790 },
            MouseEvent { kind: MouseKind::Right, down: true, notches: 0.0, pos: (1280, 700), unix_ms: 1_000_700 },
            MouseEvent { kind: MouseKind::Wheel, down: false, notches: -2.0, pos: (-5, 40), unix_ms: 1_000_900 },
        ];
        let text: String = lines.iter().map(|e| serde_json::to_string(e).expect("line") + "
").collect();
        std::fs::write(dir.join("mouse.jsonl"), text).expect("mouse log");
        assert!(session.has_mouse_log());
        let events = session.mouse();
        // Oldest first, whatever the order they were written in.
        assert_eq!(events.iter().map(|(t, _)| *t).collect::<Vec<_>>(), [700, 790, 900]);
        assert_eq!(events[0].1, lines[1]);
        assert_eq!((events[2].1.kind, events[2].1.notches, events[2].1.pos), (MouseKind::Wheel, -2.0, (-5, 40)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_button_line_needs_no_wheel_field() {
        let event: MouseEvent = serde_json::from_str(r#"{"kind":"right","down":true,"pos":[10,20],"unix_ms":5}"#).expect("line");
        assert_eq!(event, MouseEvent { kind: MouseKind::Right, down: true, notches: 0.0, pos: (10, 20), unix_ms: 5 });
    }

    #[test]
    fn a_session_recorded_before_the_mouse_log_has_none() {
        let dir = scratch("no-mouse");
        let session = session_in(&dir, vec![frame(0, 1_000_000)]);
        assert!(!session.has_mouse_log());
        assert!(session.mouse().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

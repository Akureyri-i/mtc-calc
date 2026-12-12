//! Development: one lossless frame of a program's window through the window's own capture
//! (covered windows too):
//!   cargo run --release -p mtc-capture --example window_shot -- <program.exe> out.png [ms]
//! The largest top-level window of that executable is taken; the frame is the whole window, the
//! newest one within `ms` (default 1500).
use std::sync::{Arc, Mutex};

use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::encoder::ImageFormat;
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::settings::{ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings};
use windows_capture::window::Window;

struct Shot {
    out: String,
    saved: Arc<Mutex<bool>>,
    frames: u32,
}

impl GraphicsCaptureApiHandler for Shot {
    type Flags = (String, Arc<Mutex<bool>>);
    type Error = String;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self { out: ctx.flags.0, saved: ctx.flags.1, frames: 0 })
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, _control: InternalCaptureControl) -> Result<(), Self::Error> {
        // Every frame overwrites the file: the last one of the capture window is the newest
        // picture (an idle window sends none after the first).
        self.frames += 1;
        let mut buffer = frame.buffer().map_err(|e| e.to_string())?;
        buffer.save_as_image(&self.out, ImageFormat::Png).map_err(|e| e.to_string())?;
        *self.saved.lock().map_err(|e| e.to_string())? = true;
        Ok(())
    }
}

fn main() {
    mtc_capture::window::enable_per_monitor_dpi_awareness();
    let args: Vec<String> = std::env::args().collect();
    let (exe, out) = (&args[1], args[2].clone());
    let window = Window::enumerate()
        .expect("windows")
        .into_iter()
        .filter(|w| w.process_id().ok().and_then(|pid| mtc_capture::window::process_file_name(pid).ok()).is_some_and(|n| n.eq_ignore_ascii_case(exe)))
        .max_by_key(|w| w.rect().map_or(0, |r| i64::from(r.right - r.left) * i64::from(r.bottom - r.top)))
        .expect("no window of that program");
    let saved = Arc::new(Mutex::new(false));
    let settings = Settings::new(
        window,
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::WithoutBorder,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        (out.clone(), saved.clone()),
    );
    let ms: u64 = args.get(3).map_or(1500, |v| v.parse().expect("milliseconds"));
    let control = Shot::start_free_threaded(settings).expect("capture");
    std::thread::sleep(std::time::Duration::from_millis(ms));
    control.stop().expect("stop");
    assert!(*saved.lock().expect("lock"), "no frame");
    println!("{out}");
}

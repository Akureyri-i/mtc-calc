//! Development: fallback ways to capture the Roblox window, measured on this machine.
//!
//! 1. `picker`: the system's capture picker (Windows 10 1803 on; the way to a window capture
//!    before 1903, where a program cannot name the window itself). The picker opens; pick the
//!    Roblox window; the capture runs 3 s and reports frames and whether they hold a picture.
//! 2. `printwindow`: PrintWindow with full content (Windows 8.1 on; no capture API at all), the
//!    Roblox client 30 times: time per call, and whether the picture is black or one colour.
//!    The first one is saved to `scratch/capture-probe/printwindow.png`.
//! 3. `pacing`: the window's own capture records when Roblox's frames arrive, 4 s idle, then 4 s
//!    with PrintWindow every 33 ms (as the HUD would read), to see whether PrintWindow makes the
//!    game stutter.
//! 4. `item`: only the capture items for the Roblox window and its display, with the error
//!    code Windows gives (the capture library drops it).
//!   cargo run --release -p mtc-capture --example capture_probe -- picker|printwindow|pacing|item
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HGDIOBJ, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::graphics_capture_picker::GraphicsCapturePicker;
use windows_capture::settings::{ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings};

/// PrintWindow: the client area only, with content rendered by the compositor (DirectX).
const PW_CLIENT_FULL_CONTENT: u32 = 0x1 | 0x2;

/// Luminance mean and standard deviation of a BGRA picture, sampled every 7th pixel.
fn picture_stats(bgra: &[u8]) -> (f64, f64) {
    let lum: Vec<f64> = bgra.chunks_exact(4).step_by(7).map(|p| (f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2])) / 3.0).collect();
    let mean = lum.iter().sum::<f64>() / lum.len().max(1) as f64;
    let var = lum.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / lum.len().max(1) as f64;
    (mean, var.sqrt())
}

fn verdict(stats: (f64, f64)) -> &'static str {
    if stats.1 < 2.0 { if stats.0 < 4.0 { "BLACK" } else { "ONE COLOUR" } } else { "a picture" }
}

#[derive(Default)]
struct Seen {
    times: Vec<Instant>,
    first: Option<(u32, u32, (f64, f64))>,
}

struct Probe {
    seen: Arc<Mutex<Seen>>,
    until: Instant,
}

impl GraphicsCaptureApiHandler for Probe {
    type Flags = (Arc<Mutex<Seen>>, Instant);
    type Error = String;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self { seen: ctx.flags.0, until: ctx.flags.1 })
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, control: InternalCaptureControl) -> Result<(), Self::Error> {
        let mut seen = self.seen.lock().map_err(|e| e.to_string())?;
        seen.times.push(Instant::now());
        if seen.first.is_none() {
            let (w, h) = (frame.width(), frame.height());
            let buffer = frame.buffer().map_err(|e| e.to_string())?;
            let mut scratch = Vec::new();
            let raw = buffer.as_nopadding_buffer(&mut scratch);
            seen.first = Some((w, h, picture_stats(raw)));
        }
        if Instant::now() >= self.until {
            control.stop();
        }
        Ok(())
    }
}

fn settings<T: TryInto<windows_capture::settings::GraphicsCaptureItemType>>(item: T, seen: Arc<Mutex<Seen>>, until: Instant) -> Settings<(Arc<Mutex<Seen>>, Instant), T> {
    Settings::new(
        item,
        CursorCaptureSettings::Default,
        DrawBorderSettings::Default,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        (seen, until),
    )
}

/// The Roblox client through PrintWindow: BGRA rows and the time the call took.
fn print_window(hwnd: HWND) -> Option<(u32, u32, Vec<u8>, Duration)> {
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect) }.ok()?;
    let (w, h) = ((rect.right - rect.left).max(1), (rect.bottom - rect.top).max(1));
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let old = SelectObject(dc, HGDIOBJ(bitmap.0));
        let started = Instant::now();
        let ok = PrintWindow(hwnd, dc, PRINT_WINDOW_FLAGS(PW_CLIENT_FULL_CONTENT)).as_bool();
        let took = started.elapsed();
        let data = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
        SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        ok.then_some((w as u32, h as u32, data, took))
    }
}

/// This process's CPU time so far (user + kernel).
fn cpu_time() -> Duration {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    let _ = unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) };
    let t = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    Duration::from_nanos((t(k) + t(u)) * 100)
}

fn intervals(times: &[Instant]) -> String {
    let mut ms: Vec<f64> = times.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1000.0).collect();
    if ms.is_empty() {
        return "no frames".into();
    }
    ms.sort_by(f64::total_cmp);
    let q = |p: f64| ms[((ms.len() - 1) as f64 * p).round() as usize];
    format!("{} frames, interval median {:.1} ms, p95 {:.1}, max {:.1}, over 50 ms {}", times.len(), q(0.5), q(0.95), q(1.0), ms.iter().filter(|&&v| v > 50.0).count())
}

fn main() {
    mtc_capture::window::enable_per_monitor_dpi_awareness();
    let mode = std::env::args().nth(1).unwrap_or_default();
    let roblox = mtc_capture::window::find_roblox();
    match mode.as_str() {
        "picker" => {
            println!("The picker opens: pick the Roblox window.");
            let picked = match GraphicsCapturePicker::pick_item() {
                Ok(Some(p)) => p,
                Ok(None) => return println!("picker: nothing picked"),
                Err(e) => return println!("picker: FAILED {e}"),
            };
            println!("picker: picked {:?}", picked.size());
            let seen = Arc::new(Mutex::new(Seen::default()));
            let until = Instant::now() + Duration::from_secs(3);
            match Probe::start(settings(picked, seen.clone(), until)) {
                Ok(()) => {}
                Err(e) => return println!("picker capture: FAILED {e}"),
            }
            let seen = seen.lock().expect("seen");
            match seen.first {
                Some((w, h, stats)) => println!("picker capture: {} · first frame {w}x{h}, {} (mean {:.0}, sd {:.0})", intervals(&seen.times), verdict(stats), stats.0, stats.1),
                None => println!("picker capture: started, no frame"),
            }
        }
        "printwindow" => {
            let Some(window) = roblox else { return println!("no Roblox window") };
            let hwnd = HWND(window.as_raw_hwnd());
            let mut took = Vec::new();
            let (mut cpu0, mut wall0) = (cpu_time(), Instant::now());
            for i in 0..30 {
                if i == 1 {
                    (cpu0, wall0) = (cpu_time(), Instant::now());
                }
                match print_window(hwnd) {
                    Some((w, h, data, t)) => {
                        took.push(t.as_secs_f64() * 1000.0);
                        if i == 0 {
                            let stats = picture_stats(&data);
                            println!("printwindow: {w}x{h}, {} (mean {:.0}, sd {:.0})", verdict(stats), stats.0, stats.1);
                            let rgb: Vec<u8> = data.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
                            let dir = mtc_dataset::datasets_dir().parent().expect("root").join("scratch/capture-probe");
                            let _ = std::fs::create_dir_all(&dir);
                            let image = mtc_dataset::image::RgbImage { width: w, height: h, data: rgb };
                            let _ = image.save_png(&dir.join("printwindow.png"));
                        }
                    }
                    None => println!("printwindow: call {i} FAILED"),
                }
            }
            let (cpu, wall) = (cpu_time() - cpu0, wall0.elapsed());
            took.sort_by(f64::total_cmp);
            if !took.is_empty() {
                println!("printwindow: {} calls, median {:.1} ms, max {:.1} ms", took.len(), took[took.len() / 2], took[took.len() - 1]);
                println!("printwindow: calls 2-30: this process's CPU {:.0} ms over {:.0} ms ({:.1} ms CPU a call, the pixel copy included)", cpu.as_secs_f64() * 1000.0, wall.as_secs_f64() * 1000.0, cpu.as_secs_f64() * 1000.0 / (took.len() - 1).max(1) as f64);
            }
        }
        "pacing" => {
            let Some(window) = roblox else { return println!("no Roblox window") };
            let hwnd = HWND(window.as_raw_hwnd());
            let seen = Arc::new(Mutex::new(Seen::default()));
            let started = Instant::now();
            let until = started + Duration::from_secs(8);
            let capture = match Probe::start_free_threaded(settings(window, seen.clone(), until)) {
                Ok(c) => c,
                Err(e) => return println!("pacing: capture FAILED {e}"),
            };
            std::thread::sleep(Duration::from_secs(4));
            let half = Instant::now();
            while Instant::now() < until {
                let _ = print_window(hwnd);
                std::thread::sleep(Duration::from_millis(33));
            }
            let _ = capture.stop();
            let seen = seen.lock().expect("seen");
            let (idle, busy): (Vec<Instant>, Vec<Instant>) = seen.times.iter().partition(|&&t| t < half);
            println!("pacing idle: {}", intervals(&idle));
            println!("pacing with PrintWindow every 33 ms: {}", intervals(&busy));
        }
        "item" => {
            use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
            use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
            let Some(window) = roblox else { return println!("no Roblox window") };
            let hwnd = HWND(window.as_raw_hwnd());
            let interop = match windows::core::factory::<windows::Graphics::Capture::GraphicsCaptureItem, IGraphicsCaptureItemInterop>() {
                Ok(i) => i,
                Err(e) => return println!("item: interop FAILED 0x{:08X} {}", e.code().0, e.message()),
            };
            let show = |what: &str, r: windows::core::Result<windows::Graphics::Capture::GraphicsCaptureItem>| match r {
                Ok(item) => println!("item for {what}: OK {:?}", item.Size().map(|s| (s.Width, s.Height))),
                Err(e) => println!("item for {what}: FAILED 0x{:08X} {}", e.code().0, e.message()),
            };
            show("the Roblox window", unsafe { interop.CreateForWindow(hwnd) });
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            show("its display", unsafe { interop.CreateForMonitor(monitor) });
            println!("capture supported (IsSupported): {:?}", windows::Graphics::Capture::GraphicsCaptureSession::IsSupported());
        }
        _ => println!("usage: capture_probe picker|printwindow|pacing|item"),
    }
}

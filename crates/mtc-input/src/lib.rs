//! Keyboard and mouse events through Raw Input: a thread with a hidden
//! message-only window receives the system's copies of input events (`RIDEV_INPUTSINK`, so they
//! arrive while another window — the game — has focus). Nothing is hooked or intercepted: the
//! game receives its input as usual, and nothing is sent to it.
//!
//! Only the keys in the list given at start and the mouse buttons and wheel are passed on, and only
//! while the check given at start holds (the game in the foreground): events at any other time are
//! dropped as they arrive. The consumer keeps none of them. Screen recognition stays the authority on
//! game state: events only say when to look.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
    RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, HWND_MESSAGE, MSG, PostThreadMessageW, RegisterClassExW, WINDOW_EX_STYLE,
    WM_INPUT, WM_QUIT, WNDCLASSEXW, WS_OVERLAPPED,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::w;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    /// A listed key (virtual-key code) went down or up.
    Key { vk: u16, down: bool, at: Instant },
    /// A mouse button went down or up with the cursor at `pos` (screen px).
    Button { button: MouseButton, down: bool, pos: (i32, i32), at: Instant },
    /// Wheel notches, positive away from the user, with the cursor position then (screen px).
    Wheel { notches: f32, pos: (i32, i32), at: Instant },
}

/// Raw Input button flags (winuser.h).
const BUTTONS: [(u16, MouseButton, bool); 6] = [
    (0x0001, MouseButton::Left, true),
    (0x0002, MouseButton::Left, false),
    (0x0004, MouseButton::Right, true),
    (0x0008, MouseButton::Right, false),
    (0x0010, MouseButton::Middle, true),
    (0x0020, MouseButton::Middle, false),
];
const WHEEL: u16 = 0x0400;
/// `RI_KEY_BREAK`: the key went up.
const KEY_BREAK: u16 = 0x0001;

/// Handle to the input thread.
pub struct Input {
    rx: Receiver<InputEvent>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

/// Where the input thread's events go: the channel, the keys passed on, when, and an optional
/// immediate callback on the input thread.
struct Sink {
    tx: Sender<InputEvent>,
    keys: Vec<u16>,
    accept: Box<dyn Fn() -> bool>,
    hook: Option<Box<dyn Fn(InputEvent)>>,
}

thread_local! {
    static SINK: std::cell::RefCell<Option<Sink>> = const { std::cell::RefCell::new(None) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_INPUT {
        let mut raw = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let read = unsafe { GetRawInputData(HRAWINPUT(lparam.0 as *mut _), RID_INPUT, Some((&raw mut raw).cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32) };
        if read != u32::MAX && read > 0 {
            SINK.with(|sink| {
                if let Some(sink) = sink.borrow().as_ref() {
                    pass_on(decode(&raw, &sink.keys), &*sink.accept, &sink.tx, sink.hook.as_deref());
                }
            });
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Sends `events` on when `accept` holds now; asks it only when there is an event (not for every
/// mouse movement). Runs `hook` before queueing on `tx` so a listener always sees the event first.
fn pass_on(events: Vec<InputEvent>, accept: &dyn Fn() -> bool, tx: &Sender<InputEvent>, hook: Option<&dyn Fn(InputEvent)>) {
    if events.is_empty() || !accept() {
        return;
    }
    for event in events {
        if let Some(f) = hook {
            f(event);
        }
        let _ = tx.send(event);
    }
}

thread_local! {
    /// The listed keys held down, by virtual-key code (low byte): when their last down (or repeat)
    /// came.
    static HELD: std::cell::RefCell<[Option<Instant>; 256]> = const { std::cell::RefCell::new([None; 256]) };
}

/// A held key repeats at least this often (the slowest typematic delay is 1 s): a down after a
/// longer silence is a new press, its release having been missed (released while a window of
/// higher privilege, or the secure desktop, was in front).
const HELD_SILENT: std::time::Duration = std::time::Duration::from_millis(1_500);

fn decode(raw: &RAWINPUT, keys: &[u16]) -> Vec<InputEvent> {
    let at = Instant::now();
    let mut events = Vec::new();
    if raw.header.dwType == RIM_TYPEKEYBOARD.0 {
        let k = unsafe { raw.data.keyboard };
        if keys.contains(&k.VKey) {
            // A held key repeats its down (the keyboard's typematic repeat, a dozen a second): only
            // a change is an event, so holding F is one press.
            let down = k.Flags & KEY_BREAK == 0;
            let changed = HELD.with(|held| {
                let mut held = held.borrow_mut();
                let i = usize::from(k.VKey & 0xFF);
                let was = held[i].is_some_and(|last| at.saturating_duration_since(last) < HELD_SILENT);
                held[i] = down.then_some(at);
                was != down
            });
            if changed {
                events.push(InputEvent::Key { vk: k.VKey, down, at });
            }
        }
    } else if raw.header.dwType == RIM_TYPEMOUSE.0 {
        let flags = unsafe { raw.data.mouse.Anonymous.Anonymous };
        let mut pos = POINT::default();
        if flags.usButtonFlags & (0x003F | WHEEL) != 0 {
            unsafe {
                let _ = GetCursorPos(&mut pos);
            }
        }
        for (bit, button, down) in BUTTONS {
            if flags.usButtonFlags & bit != 0 {
                events.push(InputEvent::Button { button, down, pos: (pos.x, pos.y), at });
            }
        }
        if flags.usButtonFlags & WHEEL != 0 {
            events.push(InputEvent::Wheel { notches: f32::from(flags.usButtonData as i16) / 120.0, pos: (pos.x, pos.y), at });
        }
    }
    events
}

impl Input {
    /// Starts the input thread, passing on `keys` (virtual-key codes), mouse buttons and wheel while
    /// `accept` holds when they arrive.
    pub fn spawn(keys: Vec<u16>, accept: impl Fn() -> bool + Send + 'static) -> windows::core::Result<Self> {
        Self::spawn_inner(keys, Box::new(accept), None)
    }

    /// Like `spawn`, also invoking `hook` on the input thread as each accepted event arrives.
    pub fn spawn_with_hook(keys: Vec<u16>, accept: impl Fn() -> bool + Send + 'static, hook: impl Fn(InputEvent) + Send + 'static) -> windows::core::Result<Self> {
        Self::spawn_inner(keys, Box::new(accept), Some(Box::new(hook)))
    }

    fn spawn_inner(keys: Vec<u16>, accept: Box<dyn Fn() -> bool + Send>, hook: Option<Box<dyn Fn(InputEvent) + Send>>) -> windows::core::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = std::thread::Builder::new().name("input".into()).spawn(move || {
            let result = (|| unsafe {
                let instance = GetModuleHandleW(None)?.into();
                let class = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wndproc), hInstance: instance, lpszClassName: w!("MtcInput"), ..Default::default() };
                RegisterClassExW(&class);
                let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("MtcInput"), w!("MTC input"), WS_OVERLAPPED, 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance), None)?;
                // Generic desktop: mouse (usage 2) and keyboard (usage 6).
                let devices = [2u16, 6].map(|usage| RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd });
                RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32)?;
                Ok::<_, windows::core::Error>(GetCurrentThreadId())
            })();
            let started = result.is_ok();
            let _ = ready_tx.send(result);
            if !started {
                return;
            }
            SINK.with(|sink| *sink.borrow_mut() = Some(Sink { tx, keys, accept, hook: hook.map(|f| f as Box<dyn Fn(InputEvent)>) }));
            let mut msg = MSG::default();
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
        }).expect("input thread");
        let thread_id = ready_rx.recv().expect("input thread start")?;
        Ok(Self { rx, thread_id, thread: Some(thread) })
    }

    /// Events received since the last call.
    pub fn drain(&self) -> Vec<InputEvent> {
        self.rx.try_iter().collect()
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn key() -> InputEvent {
        InputEvent::Key { vk: 0x4D, down: true, at: Instant::now() }
    }

    #[test]
    fn events_pass_only_while_accepted() {
        let (tx, rx) = mpsc::channel();
        let hooked = Cell::new(0);
        let hook = |_: InputEvent| hooked.set(hooked.get() + 1);
        pass_on(vec![key(), key()], &|| true, &tx, Some(&hook));
        assert_eq!(rx.try_iter().count(), 2);
        assert_eq!(hooked.get(), 2);
        pass_on(vec![key()], &|| false, &tx, Some(&hook));
        assert_eq!(rx.try_iter().count(), 0);
        assert_eq!(hooked.get(), 2);
    }

    #[test]
    fn no_event_asks_nothing() {
        let (tx, rx) = mpsc::channel();
        let asked = Cell::new(0);
        pass_on(Vec::new(), &|| {
            asked.set(asked.get() + 1);
            true
        }, &tx, None);
        assert_eq!(asked.get(), 0);
        assert_eq!(rx.try_iter().count(), 0);
    }
}

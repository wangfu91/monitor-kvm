// SPDX-License-Identifier: GPL-3.0-only

use std::{sync::mpsc::Receiver, time::Instant};

use crate::error::{AppError, Result};

use super::{
    identity::LogicalBounds,
    settings::{HandoffModifier, PicturePosition, Shortcut},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerMotion {
    pub x: i32,
    pub y: i32,
    pub delta_x: i32,
    pub delta_y: i32,
    pub modifier_pressed: bool,
    pub escape_pressed: bool,
    pub observed_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    PointerMotion(PointerMotion),
    #[cfg(target_os = "windows")]
    SessionChanged(&'static str),
    ShortcutArmed,
    ShortcutReleased,
    ShortcutRegistrationFailed(String),
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
struct EventSender(std::sync::mpsc::Sender<InputEvent>, std::thread::Thread);
#[cfg(any(target_os = "windows", target_os = "macos"))]
impl EventSender {
    fn channel() -> (Self, Receiver<InputEvent>) {
        let (tx, rx) = std::sync::mpsc::channel();
        (Self(tx, std::thread::current()), rx)
    }
    fn send(
        &self,
        event: InputEvent,
    ) -> std::result::Result<(), std::sync::mpsc::SendError<InputEvent>> {
        self.0.send(event)?;
        self.1.unpark();
        Ok(())
    }
}
pub struct InputService {
    inner: platform::PlatformInputService,
    events: Receiver<InputEvent>,
}

impl InputService {
    pub fn start(modifier: HandoffModifier, shortcut: Shortcut) -> Result<Self> {
        let (inner, events) = platform::PlatformInputService::start(modifier, Some(shortcut))?;
        Ok(Self { inner, events })
    }

    pub fn try_recv(&self) -> std::result::Result<InputEvent, std::sync::mpsc::TryRecvError> {
        self.events.try_recv()
    }

    pub fn is_running(&self) -> bool {
        self.inner.is_running()
    }
}

pub fn place_cursor(
    display: LogicalBounds,
    destination_position: PicturePosition,
    edge_fraction: f64,
    inset: f64,
) -> Result<()> {
    let (x, y) = cursor_landing(display, destination_position, edge_fraction, inset);
    platform::place_cursor(x, y)
}

fn cursor_landing(
    display: LogicalBounds,
    destination_position: PicturePosition,
    edge_fraction: f64,
    inset: f64,
) -> (i32, i32) {
    let along = edge_fraction.clamp(0.0, 1.0);
    let (x, y) = match destination_position {
        PicturePosition::Top => (
            display.map_x(along, 0.0),
            display.y + display.height - inset,
        ),
        PicturePosition::Bottom => (display.map_x(along, 0.0), display.y + inset),
        PicturePosition::Left => (
            display.x + display.width - inset,
            display.y + along * (display.height - 1.0),
        ),
        PicturePosition::Right => (
            display.x + inset,
            display.y + along * (display.height - 1.0),
        ),
    };
    (x.round() as i32, y.round() as i32)
}

#[cfg(target_os = "windows")]
mod platform {
    use std::{
        mem::size_of,
        ptr,
        sync::{
            Arc,
            atomic::{AtomicIsize, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
    };

    use windows_sys::Win32::{
        Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
                WTSUnRegisterSessionNotification,
            },
        },
        UI::{
            Input::{
                GetRawInputData,
                KeyboardAndMouse::{
                    GetAsyncKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
                    RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_ESCAPE, VK_LBUTTON,
                    VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_SHIFT, VK_XBUTTON1, VK_XBUTTON2,
                },
                MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTDEVICE, RID_INPUT, RIDEV_INPUTSINK,
                RIM_TYPEMOUSE, RegisterRawInputDevices,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
                GetCursorPos, GetMessageW, GetWindowLongPtrW, HWND_MESSAGE, MSG, PostMessageW,
                PostQuitMessage, RegisterClassW, SetCursorPos, SetTimer, SetWindowLongPtrW,
                TranslateMessage, WM_CLOSE, WM_DESTROY, WM_HOTKEY, WM_INPUT, WM_TIMER,
                WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_CONSOLE_CONNECT, WTS_CONSOLE_DISCONNECT,
                WTS_REMOTE_CONNECT, WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
            },
        },
    };

    use super::*;

    const HOTKEY_ID: i32 = 1;
    const RELEASE_TIMER_ID: usize = 1;
    const ERROR_CLASS_ALREADY_EXISTS: u32 = 1410;
    const KEY_DOWN_MASK: u16 = 0x8000;

    pub(super) struct PlatformInputService {
        hwnd: Arc<AtomicIsize>,
        worker: Option<JoinHandle<()>>,
    }

    struct WindowState {
        events: super::EventSender,
        modifier: HandoffModifier,
        shortcut: Option<(Shortcut, u32)>,
        shortcut_armed: bool,
    }

    impl PlatformInputService {
        pub(super) fn start(
            modifier: HandoffModifier,
            shortcut: Option<Shortcut>,
        ) -> Result<(Self, Receiver<InputEvent>)> {
            let shortcut = shortcut
                .map(|shortcut| virtual_key(&shortcut).map(|key| (shortcut, key)))
                .transpose()?;
            let hwnd = Arc::new(AtomicIsize::new(0));
            let worker_hwnd = hwnd.clone();
            let (events_tx, events_rx) = super::EventSender::channel();
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let worker = thread::Builder::new()
                .name("monitor-kvm-input".into())
                .spawn(move || {
                    let result =
                        run_message_window(worker_hwnd, events_tx, modifier, shortcut, &ready_tx);
                    if let Err(error) = result {
                        let _ = ready_tx.try_send(Err(error));
                    }
                })
                .map_err(|error| {
                    AppError::Transport(format!("start Windows input observer: {error}"))
                })?;

            match ready_rx.recv().map_err(|_| {
                AppError::Transport("Windows input observer stopped during startup".into())
            })? {
                Ok(()) => Ok((
                    Self {
                        hwnd,
                        worker: Some(worker),
                    },
                    events_rx,
                )),
                Err(error) => {
                    let _ = worker.join();
                    Err(error)
                }
            }
        }

        pub(super) fn is_running(&self) -> bool {
            self.hwnd.load(Ordering::Acquire) != 0
        }
    }

    impl Drop for PlatformInputService {
        fn drop(&mut self) {
            let hwnd = self.hwnd.load(Ordering::Acquire) as HWND;
            if !hwnd.is_null() {
                unsafe {
                    PostMessageW(hwnd, WM_CLOSE, 0, 0);
                }
            }
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn run_message_window(
        published_hwnd: Arc<AtomicIsize>,
        events: super::EventSender,
        modifier: HandoffModifier,
        shortcut: Option<(Shortcut, u32)>,
        ready: &mpsc::SyncSender<Result<()>>,
    ) -> Result<()> {
        let class_name = wide("monitor-kvm-input-window");
        let instance = unsafe { GetModuleHandleW(ptr::null()) };
        if instance.is_null() {
            return Err(last_error("get Windows module handle"));
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class_name.as_ptr(),
            ..Default::default()
        };
        let atom = unsafe { RegisterClassW(&class) };
        if atom == 0 {
            let code = unsafe { GetLastError() };
            if code != ERROR_CLASS_ALREADY_EXISTS {
                return Err(AppError::Transport(format!(
                    "register Windows input window class (error {code})"
                )));
            }
        }

        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                ptr::null_mut(),
                instance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(last_error("create Windows input message window"));
        }

        let mut state = Box::new(WindowState {
            events,
            modifier,
            shortcut,
            shortcut_armed: false,
        });
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&mut *state as *mut WindowState) as isize,
            );
        }

        let mouse = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: hwnd,
        };
        if unsafe { RegisterRawInputDevices(&mouse, 1, size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
            unsafe {
                DestroyWindow(hwnd);
            }
            return Err(last_error("register Windows raw mouse input"));
        }

        if let Some((shortcut, shortcut_vk)) = &state.shortcut {
            let hotkey_modifiers = modifiers(shortcut) | MOD_NOREPEAT;
            if unsafe { RegisterHotKey(hwnd, HOTKEY_ID, hotkey_modifiers, *shortcut_vk) } == 0 {
                let code = unsafe { GetLastError() };
                let _ = state
                    .events
                    .send(InputEvent::ShortcutRegistrationFailed(format!(
                        "The shortcut is already in use (Windows error {code})"
                    )));
            }
            unsafe {
                SetTimer(hwnd, RELEASE_TIMER_ID, 16, None);
            }
        }
        // Keep periodic enumeration as a fallback if Terminal Services is not ready.
        if unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } == 0 {
            let _ = state.events.send(InputEvent::SessionChanged(
                "notification-registration-failed",
            ));
        }
        published_hwnd.store(hwnd as isize, Ordering::Release);
        ready.send(Ok(())).map_err(|_| {
            AppError::Transport("Windows input observer startup was abandoned".into())
        })?;

        let mut message = MSG::default();
        loop {
            let result = unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) };
            if result == -1 {
                break;
            }
            if result == 0 {
                break;
            }
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }

        published_hwnd.store(0, Ordering::Release);
        unsafe {
            UnregisterHotKey(hwnd, HOTKEY_ID);
        }
        drop(state);
        Ok(())
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowState };
        match message {
            WM_WTSSESSION_CHANGE if !state.is_null() => {
                let reason = match wparam as u32 {
                    WTS_CONSOLE_CONNECT => "console-connect",
                    WTS_CONSOLE_DISCONNECT => "console-disconnect",
                    WTS_REMOTE_CONNECT => "remote-connect",
                    WTS_REMOTE_DISCONNECT => "remote-disconnect",
                    WTS_SESSION_LOCK => "lock",
                    WTS_SESSION_UNLOCK => "unlock",
                    _ => return 0,
                };
                let state = unsafe { &mut *state };
                state.shortcut_armed = false;
                let _ = state.events.send(InputEvent::SessionChanged(reason));
                return 0;
            }
            WM_INPUT if !state.is_null() => {
                unsafe { handle_raw_input(&mut *state, lparam) };
            }
            WM_HOTKEY if !state.is_null() && wparam == HOTKEY_ID as usize => {
                let state = unsafe { &mut *state };
                if !state.shortcut_armed {
                    state.shortcut_armed = true;
                    let _ = state.events.send(InputEvent::ShortcutArmed);
                }
                return 0;
            }
            WM_TIMER if !state.is_null() && wparam == RELEASE_TIMER_ID => {
                let state = unsafe { &mut *state };
                if state.shortcut_armed && shortcut_released(state) {
                    state.shortcut_armed = false;
                    let _ = state.events.send(InputEvent::ShortcutReleased);
                }
                return 0;
            }
            WM_CLOSE => {
                unsafe { DestroyWindow(hwnd) };
                return 0;
            }
            WM_DESTROY => {
                unsafe { WTSUnRegisterSessionNotification(hwnd) };
                unsafe { PostQuitMessage(0) };
                return 0;
            }
            _ => {}
        }
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    unsafe fn handle_raw_input(state: &mut WindowState, raw_handle: LPARAM) {
        let mut input = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let copied = unsafe {
            GetRawInputData(
                raw_handle as _,
                RID_INPUT,
                (&mut input as *mut RAWINPUT).cast(),
                &mut size,
                size_of::<windows_sys::Win32::UI::Input::RAWINPUTHEADER>() as u32,
            )
        };
        if copied == u32::MAX || input.header.dwType != RIM_TYPEMOUSE {
            return;
        }

        let mouse = unsafe { input.data.mouse };
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) } == 0 {
            return;
        }
        let event = PointerMotion {
            x: point.x,
            y: point.y,
            delta_x: mouse.lLastX,
            delta_y: mouse.lLastY,
            modifier_pressed: modifier_down(state.modifier),
            escape_pressed: key_down(VK_ESCAPE)
                || (state.shortcut.is_none()
                    && (mouse.usFlags & MOUSE_MOVE_ABSOLUTE != 0
                        || [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
                            .into_iter()
                            .any(key_down))),
            observed_at: Instant::now(),
        };
        let _ = state.events.send(InputEvent::PointerMotion(event));
    }

    fn shortcut_released(state: &WindowState) -> bool {
        state.shortcut.as_ref().is_some_and(|(shortcut, key)| {
            !key_down(*key as u16)
                && (!shortcut.control || !key_down(VK_CONTROL))
                && (!shortcut.alt_option || !key_down(VK_MENU))
                && (!shortcut.shift || !key_down(VK_SHIFT))
        })
    }

    fn modifier_down(modifier: HandoffModifier) -> bool {
        match modifier {
            HandoffModifier::None => true,
            HandoffModifier::Control => key_down(VK_CONTROL),
            HandoffModifier::AltOption => key_down(VK_MENU),
            HandoffModifier::Shift => key_down(VK_SHIFT),
        }
    }

    fn key_down(key: u16) -> bool {
        (unsafe { GetAsyncKeyState(key as i32) } as u16 & KEY_DOWN_MASK) != 0
    }

    fn modifiers(shortcut: &Shortcut) -> u32 {
        let mut result = 0;
        if shortcut.control {
            result |= MOD_CONTROL;
        }
        if shortcut.alt_option {
            result |= MOD_ALT;
        }
        if shortcut.shift {
            result |= MOD_SHIFT;
        }
        result
    }

    fn virtual_key(shortcut: &Shortcut) -> Result<u32> {
        shortcut.validate_key()?;
        Ok(shortcut.key.as_bytes()[0].to_ascii_uppercase() as u32)
    }

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(Some(0)).collect()
    }

    fn last_error(context: &str) -> AppError {
        let code = unsafe { GetLastError() };
        AppError::Transport(format!("{context} (Windows error {code})"))
    }

    pub(super) fn place_cursor(x: i32, y: i32) -> Result<()> {
        if unsafe { SetCursorPos(x, y) } == 0 {
            return Err(last_error("place destination cursor"));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };

    use core_foundation::runloop::{CFRunLoop, kCFRunLoopCommonModes, kCFRunLoopDefaultMode};
    use core_graphics::{
        event::{
            CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions,
            CGEventTapPlacement, CGEventType, CGMouseButton, CallbackResult, EventField, KeyCode,
        },
        event_source::{CGEventSource, CGEventSourceStateID},
        geometry::CGPoint,
    };

    use super::*;

    pub(super) struct PlatformInputService {
        stop: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    #[derive(Default)]
    struct TapState {
        shortcut_armed: bool,
        shortcut_key_down: bool,
        escape_down: bool,
    }

    impl PlatformInputService {
        pub(super) fn start(
            modifier: HandoffModifier,
            shortcut: Option<Shortcut>,
        ) -> Result<(Self, Receiver<InputEvent>)> {
            let shortcut = shortcut
                .map(|shortcut| keycode_for(&shortcut).map(|key| (shortcut, key)))
                .transpose()?;
            let stop = Arc::new(AtomicBool::new(false));
            let worker_stop = stop.clone();
            let (events_tx, events_rx) = super::EventSender::channel();
            let (ready_tx, ready_rx) = mpsc::sync_channel(1);
            let worker = thread::Builder::new()
                .name("monitor-kvm-event-tap".into())
                .spawn(move || {
                    let result =
                        run_event_tap(worker_stop, events_tx, modifier, shortcut, &ready_tx);
                    if let Err(error) = result {
                        let _ = ready_tx.try_send(Err(error));
                    }
                })
                .map_err(|error| {
                    AppError::Transport(format!("start macOS input event tap: {error}"))
                })?;

            match ready_rx.recv().map_err(|_| {
                AppError::Transport("macOS input event tap stopped during startup".into())
            })? {
                Ok(()) => Ok((
                    Self {
                        stop,
                        worker: Some(worker),
                    },
                    events_rx,
                )),
                Err(error) => {
                    let _ = worker.join();
                    Err(error)
                }
            }
        }

        pub(super) fn is_running(&self) -> bool {
            !self.stop.load(Ordering::Acquire)
        }
    }

    impl Drop for PlatformInputService {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    fn run_event_tap(
        stop: Arc<AtomicBool>,
        events: super::EventSender,
        modifier: HandoffModifier,
        shortcut: Option<(Shortcut, u16)>,
        ready: &mpsc::SyncSender<Result<()>>,
    ) -> Result<()> {
        let state = std::sync::Mutex::new(TapState::default());
        let mut event_types = vec![
            CGEventType::MouseMoved,
            CGEventType::LeftMouseDragged,
            CGEventType::RightMouseDragged,
            CGEventType::OtherMouseDragged,
        ];
        if shortcut.is_some() {
            event_types.extend([
                CGEventType::KeyDown,
                CGEventType::KeyUp,
                CGEventType::FlagsChanged,
            ]);
        }
        let tap = CGEventTap::new(
            CGEventTapLocation::HID,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::ListenOnly,
            event_types,
            move |_proxy, event_type, event| {
                let mut state = state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                process_event(
                    &events,
                    &mut state,
                    modifier,
                    shortcut.as_ref(),
                    event_type,
                    event,
                );
                CallbackResult::Keep
            },
        )
        .map_err(|_| {
            AppError::PermissionDenied(
                "macOS blocked the global input event tap; enable Accessibility/Input Monitoring for monitor-kvm"
                    .into(),
            )
        })?;
        let source = tap.mach_port().create_runloop_source(0).map_err(|_| {
            AppError::Transport("create macOS input event-tap run-loop source".into())
        })?;
        let run_loop = CFRunLoop::get_current();
        run_loop.add_source(&source, unsafe { kCFRunLoopCommonModes });
        tap.enable();
        ready.send(Ok(())).map_err(|_| {
            AppError::Transport("macOS input observer startup was abandoned".into())
        })?;

        while !stop.load(Ordering::Acquire) {
            CFRunLoop::run_in_mode(
                unsafe { kCFRunLoopDefaultMode },
                Duration::from_millis(100),
                false,
            );
        }
        Ok(())
    }

    fn process_event(
        events: &super::EventSender,
        state: &mut TapState,
        modifier: HandoffModifier,
        shortcut: Option<&(Shortcut, u16)>,
        event_type: CGEventType,
        event: &CGEvent,
    ) {
        let flags = event.get_flags();
        match event_type {
            CGEventType::MouseMoved
            | CGEventType::LeftMouseDragged
            | CGEventType::RightMouseDragged
            | CGEventType::OtherMouseDragged => {
                let point = event.location();
                let _ = events.send(InputEvent::PointerMotion(PointerMotion {
                    x: point.x.round() as i32,
                    y: point.y.round() as i32,
                    delta_x: event.get_integer_value_field(EventField::MOUSE_EVENT_DELTA_X) as i32,
                    delta_y: event.get_integer_value_field(EventField::MOUSE_EVENT_DELTA_Y) as i32,
                    modifier_pressed: modifier_flag(modifier, flags),
                    escape_pressed: state.escape_down
                        || (shortcut.is_none() && !matches!(event_type, CGEventType::MouseMoved)),
                    observed_at: Instant::now(),
                }));
            }
            CGEventType::KeyDown => {
                let Some((shortcut, shortcut_keycode)) = shortcut else {
                    return;
                };
                let keycode =
                    event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
                if keycode == KeyCode::ESCAPE {
                    state.escape_down = true;
                }
                if keycode == *shortcut_keycode {
                    state.shortcut_key_down = true;
                    let repeat =
                        event.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT) != 0;
                    if !state.shortcut_armed && !repeat && shortcut_flags_down(shortcut, flags) {
                        state.shortcut_armed = true;
                        let _ = events.send(InputEvent::ShortcutArmed);
                    }
                }
            }
            CGEventType::KeyUp => {
                let Some((shortcut, shortcut_keycode)) = shortcut else {
                    return;
                };
                let keycode =
                    event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
                if keycode == KeyCode::ESCAPE {
                    state.escape_down = false;
                }
                if keycode == *shortcut_keycode {
                    state.shortcut_key_down = false;
                }
                maybe_release_shortcut(events, state, shortcut, flags);
            }
            CGEventType::FlagsChanged => {
                if let Some((shortcut, _)) = shortcut {
                    maybe_release_shortcut(events, state, shortcut, flags);
                }
            }
            _ => {}
        }
    }

    fn maybe_release_shortcut(
        events: &super::EventSender,
        state: &mut TapState,
        shortcut: &Shortcut,
        flags: CGEventFlags,
    ) {
        if state.shortcut_armed
            && !state.shortcut_key_down
            && shortcut_flags_released(shortcut, flags)
        {
            state.shortcut_armed = false;
            let _ = events.send(InputEvent::ShortcutReleased);
        }
    }

    fn modifier_flag(modifier: HandoffModifier, flags: CGEventFlags) -> bool {
        match modifier {
            HandoffModifier::None => true,
            HandoffModifier::Control => flags.contains(CGEventFlags::CGEventFlagControl),
            HandoffModifier::AltOption => flags.contains(CGEventFlags::CGEventFlagAlternate),
            HandoffModifier::Shift => flags.contains(CGEventFlags::CGEventFlagShift),
        }
    }

    fn shortcut_flags_down(shortcut: &Shortcut, flags: CGEventFlags) -> bool {
        (!shortcut.control || flags.contains(CGEventFlags::CGEventFlagControl))
            && (!shortcut.alt_option || flags.contains(CGEventFlags::CGEventFlagAlternate))
            && (!shortcut.shift || flags.contains(CGEventFlags::CGEventFlagShift))
    }

    fn shortcut_flags_released(shortcut: &Shortcut, flags: CGEventFlags) -> bool {
        (!shortcut.control || !flags.contains(CGEventFlags::CGEventFlagControl))
            && (!shortcut.alt_option || !flags.contains(CGEventFlags::CGEventFlagAlternate))
            && (!shortcut.shift || !flags.contains(CGEventFlags::CGEventFlagShift))
    }

    fn keycode_for(shortcut: &Shortcut) -> Result<u16> {
        shortcut.validate_key()?;
        let keycode = match shortcut.key.to_ascii_lowercase().as_str() {
            "a" => KeyCode::ANSI_A,
            "b" => KeyCode::ANSI_B,
            "c" => KeyCode::ANSI_C,
            "d" => KeyCode::ANSI_D,
            "e" => KeyCode::ANSI_E,
            "f" => KeyCode::ANSI_F,
            "g" => KeyCode::ANSI_G,
            "h" => KeyCode::ANSI_H,
            "i" => KeyCode::ANSI_I,
            "j" => KeyCode::ANSI_J,
            "k" => KeyCode::ANSI_K,
            "l" => KeyCode::ANSI_L,
            "m" => KeyCode::ANSI_M,
            "n" => KeyCode::ANSI_N,
            "o" => KeyCode::ANSI_O,
            "p" => KeyCode::ANSI_P,
            "q" => KeyCode::ANSI_Q,
            "r" => KeyCode::ANSI_R,
            "s" => KeyCode::ANSI_S,
            "t" => KeyCode::ANSI_T,
            "u" => KeyCode::ANSI_U,
            "v" => KeyCode::ANSI_V,
            "w" => KeyCode::ANSI_W,
            "x" => KeyCode::ANSI_X,
            "y" => KeyCode::ANSI_Y,
            "z" => KeyCode::ANSI_Z,
            "0" => KeyCode::ANSI_0,
            "1" => KeyCode::ANSI_1,
            "2" => KeyCode::ANSI_2,
            "3" => KeyCode::ANSI_3,
            "4" => KeyCode::ANSI_4,
            "5" => KeyCode::ANSI_5,
            "6" => KeyCode::ANSI_6,
            "7" => KeyCode::ANSI_7,
            "8" => KeyCode::ANSI_8,
            "9" => KeyCode::ANSI_9,
            _ => {
                return Err(AppError::ConfigInvalid(
                    "macOS shortcut key is unsupported".into(),
                ));
            }
        };
        Ok(keycode)
    }

    pub(super) fn place_cursor(x: i32, y: i32) -> Result<()> {
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).map_err(|_| {
            AppError::PermissionDenied("macOS could not create a cursor event source".into())
        })?;
        let event = CGEvent::new_mouse_event(
            source,
            CGEventType::MouseMoved,
            CGPoint::new(f64::from(x), f64::from(y)),
            CGMouseButton::Left,
        )
        .map_err(|_| AppError::Transport("macOS could not create a cursor event".into()))?;
        event.post(CGEventTapLocation::HID);
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform {
    use super::*;

    pub(super) struct PlatformInputService;

    impl PlatformInputService {
        pub(super) fn start(
            _modifier: HandoffModifier,
            _shortcut: Option<Shortcut>,
        ) -> Result<(Self, Receiver<InputEvent>)> {
            Err(AppError::ConfigInvalid(
                "GUI input observation supports macOS and Windows only".into(),
            ))
        }

        pub(super) fn is_running(&self) -> bool {
            false
        }
    }

    pub(super) fn place_cursor(_x: i32, _y: i32) -> Result<()> {
        Err(AppError::ConfigInvalid(
            "GUI cursor placement supports macOS and Windows only".into(),
        ))
    }
}

#[cfg(test)]
mod landing_tests {
    use super::*;
    #[test]
    fn preserves_fraction_along_each_destination_edge() {
        use PicturePosition::*;
        let display = LogicalBounds {
            x: -200.,
            y: 20.,
            width: 100.,
            height: 101.,
        };
        for (t, x, y) in [(0.01, -199, 21), (0.5, -150, 70), (0.99, -101, 119)] {
            assert_eq!(cursor_landing(display, Top, t, 8.), (x, 113));
            assert_eq!(cursor_landing(display, Bottom, t, 8.), (x, 28));
            assert_eq!(cursor_landing(display, Left, t, 8.), (-108, y));
            assert_eq!(cursor_landing(display, Right, t, 8.), (-192, y));
        }
    }
}

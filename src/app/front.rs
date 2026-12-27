//! Getting the open window in front, and whether it is. The icon in the panel
//! asks that from a thread of its own: a minimized window isn't always drawn.

use parking_lot::Mutex;
use std::sync::Arc;

pub use this::Held;
#[cfg(windows)]
pub use this::Watch;

/// The window as the desktop knows it, for as long as there is one.
#[derive(Clone, Default)]
pub struct Front(Arc<Mutex<Option<Held>>>);

impl Front {
    pub fn set(&self, h: Option<Held>) {
        *self.0.lock() = h;
    }
    /// Whether the person was in this window before going for the icon. `None`
    /// if only the window library knows.
    pub fn in_focus(&self) -> Option<bool> {
        self.0.lock().as_ref().and_then(|h| h.in_focus())
    }
    /// Whether that worked. `token` is the desktop's leave to do so, where one
    /// is needed.
    pub fn raise(&self, token: Option<String>) -> bool {
        self.0.lock().as_ref().is_some_and(|h| h.raise(token))
    }
}

/// The window library can't do it on Wayland, where it takes a token that comes
/// with the click on the icon, and on X11 not if the window is minimized.
#[cfg(target_os = "linux")]
mod this {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use wayland_client::Connection;
    use wayland_client::protocol::wl_surface::WlSurface;
    use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;
    use x11rb::connection::Connection as _;
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};

    pub enum Held {
        Wayland { conn: Connection, surface: WlSurface, activation: Option<XdgActivationV1>, focused: Arc<AtomicBool> },
        X11(u32),
    }

    impl Held {
        /// On X11. On Wayland, [`super::super::dnd`] knows it.
        pub fn of(frame: &eframe::Frame) -> Option<Held> {
            match frame.window_handle().ok()?.as_raw() {
                RawWindowHandle::Xlib(w) => Some(Held::X11(w.window as u32)),
                RawWindowHandle::Xcb(w) => Some(Held::X11(w.window.get())),
                _ => None,
            }
        }
        pub fn in_focus(&self) -> Option<bool> {
            match self {
                Held::Wayland { focused, .. } => Some(focused.load(SeqCst)),
                Held::X11(_) => None,
            }
        }
        pub fn raise(&self, token: Option<String>) -> bool {
            match self {
                Held::Wayland { conn, surface, activation, .. } => {
                    let (Some(a), Some(t)) = (activation, token) else { return false };
                    a.activate(t, surface);
                    conn.flush().is_ok()
                }
                Held::X11(w) => ask(*w).is_ok(),
            }
        }
    }

    /// Asks the window manager, like a taskbar does.
    fn ask(window: u32) -> Result<(), Box<dyn std::error::Error>> {
        let (c, screen) = x11rb::connect(None)?;
        let what = c.intern_atom(false, b"_NET_ACTIVE_WINDOW")?.reply()?.atom;
        let m = ClientMessageEvent::new(32, window, what, [2, 0, 0, 0, 0]);
        c.send_event(false, c.setup().roots[screen].root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, m)?.check()?;
        Ok(())
    }
}

/// On Windows a click on the icon takes the focus to the taskbar first, so
/// what had it before that has to be remembered.
#[cfg(windows)]
mod this {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    /// The window that was in front last, the taskbar aside.
    static LAST: AtomicIsize = AtomicIsize::new(0);

    pub struct Held(isize);

    impl Held {
        pub fn of(frame: &eframe::Frame) -> Option<Held> {
            let RawWindowHandle::Win32(w) = frame.window_handle().ok()?.as_raw() else { return None };
            Some(Held(w.hwnd.get()))
        }
        pub fn in_focus(&self) -> Option<bool> {
            // SAFETY: a window that's gone is only not minimized.
            Some(LAST.load(SeqCst) == self.0 && unsafe { IsIconic(self.0 as HWND) } == 0)
        }
        pub fn raise(&self, _: Option<String>) -> bool {
            let h = self.0 as HWND;
            // SAFETY: as above. Windows lets whoever was clicked do this.
            unsafe {
                if IsIconic(h) != 0 {
                    // As large as it was. It doesn't wait for the window's thread.
                    ShowWindowAsync(h, SW_RESTORE);
                }
                SetForegroundWindow(h) != 0
            }
        }
    }

    /// Keeps [`LAST`] right, on a thread that gets messages, until it's dropped.
    pub struct Watch(HWINEVENTHOOK);

    impl Watch {
        pub fn start() -> Watch {
            // SAFETY: `came` is there for good, and is called on this thread.
            unsafe {
                came(null_mut(), EVENT_SYSTEM_FOREGROUND, GetForegroundWindow(), OBJID_WINDOW, 0, 0, 0);
                Watch(SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(came), 0, 0, WINEVENT_OUTOFCONTEXT))
            }
        }
    }
    impl Drop for Watch {
        fn drop(&mut self) {
            // SAFETY: made by this thread, and taken off once.
            unsafe { UnhookWinEvent(self.0) };
        }
    }

    unsafe extern "system" fn came(_: HWINEVENTHOOK, _: u32, h: HWND, _: i32, _: i32, _: u32, _: u32) {
        // SAFETY: plain questions about a window, which may be gone by now.
        if !h.is_null() && !unsafe { on_the_way(h) } {
            LAST.store(h as isize, SeqCst);
        }
    }

    /// The taskbar, the box with the icons that don't fit on it, and what else
    /// comes up between a window and the icon; and the icon's own menu.
    unsafe fn on_the_way(h: HWND) -> bool {
        // SAFETY: the caller's.
        unsafe {
            let (mut its, mut shell) = (0, 0);
            if GetWindowThreadProcessId(h, &mut its) == GetCurrentThreadId() {
                return true;
            }
            GetWindowThreadProcessId(FindWindowW(windows_sys::w!("Shell_TrayWnd"), null()), &mut shell);
            if its == 0 || its != shell {
                return false;
            }
            // Of the same program, but places to be in: folders and the desktop.
            let mut b = [0u16; 64];
            let n = GetClassNameW(h, b.as_mut_ptr(), b.len() as i32).max(0) as usize;
            !["CabinetWClass", "ExploreWClass", "Progman", "WorkerW"].contains(&String::from_utf16_lossy(&b[..n]).as_str())
        }
    }
}

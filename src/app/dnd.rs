//! Files dropped on the window, on Wayland. winit doesn't do that, so it's
//! done here, on winit's own connection, with an event queue of our own. What
//! it takes to get the window in front is found here too.

use eframe::egui;
use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::front::{Front, Held};

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_data_device_manager::DndAction;
use wayland_client::protocol::{wl_callback, wl_data_device, wl_data_device_manager, wl_data_offer, wl_keyboard, wl_registry, wl_seat, wl_surface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

const URI_MIME: &str = "text/uri-list";

pub struct Dnd {
    events: Receiver<Vec<PathBuf>>,
    over: Arc<AtomicBool>,
    device: wl_data_device::WlDataDevice,
    conn: Connection,
    qh: QueueHandle<State>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Dnd {
    /// `None` where the window library does it itself (X11).
    pub fn connect(frame: &eframe::Frame, ctx: &egui::Context, front: &Front) -> Option<Dnd> {
        let RawDisplayHandle::Wayland(display) = frame.display_handle().ok()?.as_raw() else { return None };
        let RawWindowHandle::Wayland(window) = frame.window_handle().ok()?.as_raw() else { return None };
        // SAFETY: winit's display outlives the window, and so this connection.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=7, ()).ok()?;
        let manager: wl_data_device_manager::WlDataDeviceManager = globals.bind(&qh, 3..=3, ()).ok()?;
        let device = manager.get_data_device(&seat, &qh, ());
        // SAFETY: the window's surface lives as long as the window.
        let ours = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), window.surface.as_ptr().cast()) }.ok()?;
        let focused = Arc::new(AtomicBool::new(ctx.input(|i| i.focused)));
        if let Ok(surface) = wl_surface::WlSurface::from_id(&conn, ours.clone()) {
            front.set(Some(Held::Wayland { conn: conn.clone(), surface, activation: globals.bind(&qh, 1..=1, ()).ok(), focused: focused.clone() }));
        }
        let (tx, events) = mpsc::channel();
        let over = Arc::new(AtomicBool::new(false));
        let mut state = State { conn: conn.clone(), ctx: ctx.clone(), tx, ours, offer: None, good: false, stop: false, over: over.clone(), keyboard: None, focused };
        queue.roundtrip(&mut state).ok()?;
        let thread = std::thread::Builder::new().name("wayland-drop".into()).spawn(move || while queue.blocking_dispatch(&mut state).is_ok() && !state.stop && !state.offer.as_ref().is_some_and(|o| !o.is_alive()) {}).ok();
        Some(Dnd { events, over, device, conn, qh, thread })
    }

    /// Something that could be dropped is over the window.
    pub fn hovering(&self) -> bool {
        self.over.load(SeqCst)
    }
    pub fn dropped(&mut self) -> Vec<PathBuf> {
        self.events.try_iter().flatten().collect()
    }
}

impl Drop for Dnd {
    fn drop(&mut self) {
        self.device.release();
        // An answer to this wakes the thread, which must be gone before the
        // window's connection is.
        self.conn.display().sync(&self.qh, ());
        let _ = self.conn.flush();
        if let Some(t) = self.thread.take() {
            for _ in 0..200 {
                if t.is_finished() {
                    let _ = t.join();
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
}

#[derive(Default)]
struct OfferData {
    mimes: Mutex<Vec<String>>,
    /// The action the compositor settled on; `finish` is only allowed when
    /// there is one, anything else ends the app.
    action: AtomicU32,
}

fn finish(offer: &wl_data_offer::WlDataOffer) {
    if offer.data::<OfferData>().is_some_and(|d| d.action.load(SeqCst) != 0) {
        offer.finish();
    }
    offer.destroy();
}

struct State {
    conn: Connection,
    ctx: egui::Context,
    tx: Sender<Vec<PathBuf>>,
    ours: ObjectId,
    offer: Option<wl_data_offer::WlDataOffer>,
    good: bool,
    stop: bool,
    over: Arc<AtomicBool>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    /// What's typed goes to the window.
    focused: Arc<AtomicBool>,
}

impl State {
    fn let_go_of_keyboard(&mut self) {
        if let Some(k) = self.keyboard.take().filter(|k| k.version() >= 3) {
            k.release();
        }
    }
    fn set_over(&self, on: bool) {
        self.over.store(on, SeqCst);
        self.ctx.request_repaint();
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(s: &mut Self, _: &wl_callback::WlCallback, _: wl_callback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        s.stop = true;
        s.let_go_of_keyboard();
        let _ = s.conn.flush();
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(s: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        // Asking for one that isn't there would end the app.
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(c) } = event {
            if !c.contains(wl_seat::Capability::Keyboard) {
                s.let_go_of_keyboard();
            } else if s.keyboard.is_none() {
                s.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}
impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(s: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => s.focused.store(surface.id() == s.ours, SeqCst),
            wl_keyboard::Event::Leave { .. } => s.focused.store(false, SeqCst),
            _ => {}
        }
    }
}
delegate_noop!(State: ignore XdgActivationV1);
delegate_noop!(State: ignore wl_data_device_manager::WlDataDeviceManager);

impl Dispatch<wl_data_offer::WlDataOffer, OfferData> for State {
    fn event(_: &mut Self, _: &wl_data_offer::WlDataOffer, event: wl_data_offer::Event, data: &OfferData, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_offer::Event::Offer { mime_type } => data.mimes.lock().unwrap().push(mime_type),
            wl_data_offer::Event::Action { dnd_action: WEnum::Value(a) } => data.action.store(a.bits(), SeqCst),
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(s: &mut Self, _: &wl_data_device::WlDataDevice, event: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_data_device::Event::Enter { serial, surface, id, .. } => {
                if let Some(old) = s.offer.take() {
                    old.destroy();
                }
                let Some(offer) = id else { return };
                s.good = surface.id() == s.ours && offer.data::<OfferData>().is_some_and(|d| d.mimes.lock().unwrap().iter().any(|m| m == URI_MIME));
                offer.accept(serial, s.good.then(|| URI_MIME.to_string()));
                let what = if s.good { DndAction::Copy } else { DndAction::None };
                offer.set_actions(what, what);
                s.offer = Some(offer);
                s.set_over(s.good);
            }
            wl_data_device::Event::Leave => {
                if let Some(old) = s.offer.take() {
                    old.destroy();
                }
                s.set_over(false);
            }
            wl_data_device::Event::Drop => {
                s.set_over(false);
                let Some(offer) = s.offer.take() else { return };
                let Some((mut read, write)) = UnixStream::pair().ok().filter(|_| s.good) else { return offer.destroy() };
                offer.receive(URI_MIME.into(), write.as_fd());
                let _ = s.conn.flush();
                drop(write);
                let (conn, tx, ctx) = (s.conn.clone(), s.tx.clone(), s.ctx.clone());
                // The other program may be slow.
                std::thread::spawn(move || {
                    let mut b = vec![];
                    let _ = read.set_read_timeout(Some(Duration::from_secs(10)));
                    let _ = read.read_to_end(&mut b);
                    let _ = tx.send(files(&String::from_utf8_lossy(&b)));
                    ctx.request_repaint();
                    finish(&offer);
                    let _ = conn.flush();
                });
            }
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, OfferData::default()),
    ]);
}

/// The files in a list of addresses.
pub fn files(text: &str) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    text.lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("file://"))
        .map(|p| {
            let b = p.strip_prefix("localhost").unwrap_or(p).as_bytes();
            let mut out = vec![];
            let mut i = 0;
            while i < b.len() {
                let two = b.get(i + 1..i + 3).filter(|_| b[i] == b'%').and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
                out.push(two.unwrap_or(b[i]));
                i += if two.is_some() { 3 } else { 1 };
            }
            PathBuf::from(std::ffi::OsString::from_vec(out))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn addresses_become_files() {
        let l = super::files("file:///home/a/My%20notes.pdf\r\n# no\r\nfile://localhost/b/%D8%B9.epub\r\n");
        assert_eq!(l, ["/home/a/My notes.pdf", "/b/ع.epub"].map(std::path::PathBuf::from));
    }
}

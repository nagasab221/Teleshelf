//! The icon in the panel.

use super::{Msg, Post, show};
use crate::engine::{Engine, Way};
use crate::single::Wish;
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Default)]
struct Look {
    line: String,
    busy: bool,
    trouble: bool,
    /// There's a passcode, and it isn't asked for yet.
    lock: bool,
}

impl Look {
    fn picture(&self) -> Option<image::RgbaImage> {
        let b: &[u8] = if self.trouble { include_bytes!("../../assets/tray-trouble.png") } else if self.busy { include_bytes!("../../assets/tray-busy.png") } else { include_bytes!("../../assets/tray.png") };
        Some(image::load_from_memory(b).ok()?.into_rgba8())
    }
}

pub struct Tray {
    icon: icon::Icon,
    last: Mutex<(Instant, Look)>,
}

impl Tray {
    /// `None` if there's no panel to be in.
    pub fn start(post: Post, rt: &tokio::runtime::Handle) -> Option<Tray> {
        Some(Tray { icon: icon::Icon::new(post, rt)?, last: Mutex::new((Instant::now(), Look::default())) })
    }

    pub fn update(&self, e: Option<&Arc<Engine>>, locked: bool, passcode: bool) {
        let mut last = self.last.lock();
        if last.0.elapsed() < Duration::from_secs(1) {
            return;
        }
        last.0 = Instant::now();
        let Some(e) = e else {
            if locked {
                self.show(&mut last.1, Look { line: "Locked. Open it to enter the passcode.".into(), ..Look::default() });
            }
            return;
        };
        let st = e.remote.status().borrow().clone();
        let t = e.transfers();
        let left: u64 = t.iter().map(|t| t.size.saturating_sub(t.done)).sum();
        let ups = t.iter().filter(|t| t.kind == Way::Up).count();
        let line = if let Some(x) = &st.trouble {
            x.to_string()
        } else if st.offline {
            "No connection".into()
        } else if t.is_empty() {
            "Everything is in the channel".into()
        } else if ups > 0 {
            format!("{} to upload, {}", show::count(ups, "file", "files"), show::size(left))
        } else {
            format!("{} to save, {}", show::count(t.len(), "file", "files"), show::size(left))
        };
        let look = Look { line, busy: !t.is_empty(), trouble: st.trouble.is_some(), lock: passcode && !locked };
        self.show(&mut last.1, look);
    }

    fn show(&self, last: &mut Look, look: Look) {
        if look != *last {
            *last = look.clone();
            self.icon.show(look);
        }
    }

    pub fn close(self) {
        self.icon.close();
    }
}

#[cfg(target_os = "linux")]
mod icon {
    use super::*;
    use ksni::menu::{MenuItem, StandardItem};
    use ksni::{Handle, TrayMethods};

    struct Shown {
        post: Post,
        look: Look,
    }

    /// The panel's leave to come in front, for the click that's just been. It
    /// may be a moment behind the click, and not every panel gives one.
    fn token() -> Option<String> {
        tokio::task::block_in_place(|| {
            let began = Instant::now();
            loop {
                let t = ksni::current_xdg_activation_token().filter(|t| !t.is_empty());
                if t.is_some() || began.elapsed() > Duration::from_millis(30) {
                    return t;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    }

    impl ksni::Tray for Shown {
        fn id(&self) -> String {
            "teleshelf".into()
        }
        fn title(&self) -> String {
            "Teleshelf".into()
        }
        fn icon_name(&self) -> String {
            String::new()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let Some(i) = self.look.picture() else { return vec![] };
            let (width, height) = (i.width() as i32, i.height() as i32);
            // Alpha first, as the panel wants it.
            let data = i.pixels().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
            vec![ksni::Icon { width, height, data }]
        }
        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip { title: "Teleshelf".into(), description: self.look.line.clone(), ..Default::default() }
        }
        fn activate(&mut self, _: i32, _: i32) {
            self.post.clicked(token);
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let mut all = vec![
                StandardItem { label: "Open Teleshelf".into(), activate: Box::new(|t: &mut Self| t.post.bring(token())), ..Default::default() }.into(),
                StandardItem { label: if self.look.line.is_empty() { "Nothing to do".into() } else { self.look.line.clone() }, enabled: false, ..Default::default() }.into(),
                MenuItem::Separator,
                StandardItem { label: "Quit".into(), activate: Box::new(|t: &mut Self| t.post.send(Msg::Wish(Wish::Quit))), ..Default::default() }.into(),
            ];
            if self.look.lock {
                all.insert(1, StandardItem { label: "Lock".into(), activate: Box::new(|t: &mut Self| t.post.send(Msg::Lock)), ..Default::default() }.into());
            }
            all
        }
    }

    pub struct Icon {
        handle: Handle<Shown>,
        rt: tokio::runtime::Handle,
    }

    impl Icon {
        pub fn new(post: Post, rt: &tokio::runtime::Handle) -> Option<Icon> {
            let handle = rt.block_on(async { tokio::time::timeout(Duration::from_secs(3), Shown { post, look: Look::default() }.spawn()).await.ok()?.ok() })?;
            Some(Icon { handle, rt: rt.clone() })
        }
        pub fn show(&self, look: Look) {
            let h = self.handle.clone();
            self.rt.spawn(async move {
                h.update(|i| i.look = look).await;
            });
        }
        pub fn close(self) {
            let h = self.handle.clone();
            // The panel may not answer any more; that's no reason to wait for it.
            let _ = self.rt.block_on(async { tokio::time::timeout(Duration::from_secs(2), async { h.shutdown().await }).await });
        }
    }
}

#[cfg(windows)]
mod icon {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::sync::mpsc::{Receiver, Sender, channel};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    /// It lives on a thread of its own, as Windows tells whoever made it what
    /// happens to it, and the window's thread isn't always there.
    pub struct Icon {
        say: Sender<Option<Look>>,
        thread: u32,
        done: std::thread::JoinHandle<()>,
    }

    impl Icon {
        pub fn new(post: Post, _: &tokio::runtime::Handle) -> Option<Icon> {
            let (say, hear) = channel();
            let (ready, wait) = channel();
            let done = std::thread::Builder::new().name("tray".into()).spawn(move || run(post, hear, ready)).ok()?;
            let thread = wait.recv_timeout(Duration::from_secs(5)).ok()??;
            Some(Icon { say, thread, done })
        }
        fn wake(&self) {
            // SAFETY: only numbers; the thread has a queue since it was ready.
            unsafe { PostThreadMessageW(self.thread, WM_APP, 0, 0) };
        }
        pub fn show(&self, look: Look) {
            let _ = self.say.send(Some(look));
            self.wake();
        }
        pub fn close(self) {
            let _ = self.say.send(None);
            self.wake();
            // Else the icon stays until the mouse is moved over it.
            let _ = self.done.join();
        }
    }

    fn picture(l: &Look) -> Option<tray_icon::Icon> {
        let i = l.picture()?;
        let (w, h) = i.dimensions();
        tray_icon::Icon::from_rgba(i.into_raw(), w, h).ok()
    }

    fn run(post: Post, hear: Receiver<Option<Look>>, ready: Sender<Option<u32>>) {
        let menu = Menu::new();
        let open = MenuItem::with_id("open", "Open Teleshelf", true, None);
        let lock = MenuItem::with_id("lock", "Lock", true, None);
        let line = MenuItem::with_id("line", "Nothing to do", false, None);
        let quit = MenuItem::with_id("quit", "Quit", true, None);
        let _ = menu.append_items(&[&open, &line, &PredefinedMenuItem::separator(), &quit]);
        let p = post.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| match e.id.0.as_str() {
            "open" => p.bring(None),
            "lock" => p.send(Msg::Lock),
            "quit" => p.send(Msg::Wish(Wish::Quit)),
            _ => {}
        })));
        // The first one stays for good; it sends to the same place.
        let twice = AtomicBool::new(false);
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| match e {
            // The second click of two belongs to the first, and doesn't undo it.
            TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => twice.store(true, SeqCst),
            TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } if !twice.swap(false, SeqCst) => post.clicked(|| None),
            _ => {}
        }));
        let mut b = TrayIconBuilder::new().with_menu(Box::new(menu.clone())).with_menu_on_left_click(false).with_tooltip("Teleshelf");
        if let Some(i) = picture(&Look::default()) {
            b = b.with_icon(i);
        }
        let Ok(tray) = b.build() else {
            let _ = ready.send(None);
            return;
        };
        // SAFETY: plain calls on this thread's own queue.
        let mut m: MSG = unsafe {
            let mut m = std::mem::zeroed();
            PeekMessageW(&mut m, std::ptr::null_mut(), WM_USER, WM_USER, PM_NOREMOVE);
            let _ = ready.send(Some(GetCurrentThreadId()));
            m
        };
        let _watch = crate::app::front::Watch::start();
        let mut locks = false;
        // SAFETY: as above.
        while unsafe { GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) } > 0 {
            if m.message != WM_APP || !m.hwnd.is_null() {
                // SAFETY: the message is the one just got.
                unsafe {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                continue;
            }
            for l in hear.try_iter() {
                let Some(l) = l else { return };
                let _ = tray.set_icon(picture(&l));
                let words = if l.line.is_empty() { "Nothing to do" } else { &l.line };
                // Windows shows no more than that.
                let _ = tray.set_tooltip(Some(format!("Teleshelf\n{words}").chars().take(120).collect::<String>()));
                line.set_text(words.replace('&', "&&"));
                if l.lock != locks {
                    locks = l.lock;
                    let _ = if locks { menu.insert(&lock, 1) } else { menu.remove(&lock) };
                }
            }
        }
    }
}

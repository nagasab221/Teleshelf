//! The icon in the panel.

use super::{Msg, Post, show};
use crate::engine::{Engine, Way};
use crate::single::Wish;
use ksni::menu::{MenuItem, StandardItem};
use ksni::{Handle, TrayMethods};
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

struct Icon {
    post: Post,
    look: Look,
}

impl ksni::Tray for Icon {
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
        let b: &[u8] = if self.look.trouble { include_bytes!("../../assets/tray-trouble.png") } else if self.look.busy { include_bytes!("../../assets/tray-busy.png") } else { include_bytes!("../../assets/tray.png") };
        let Ok(i) = image::load_from_memory(b) else { return vec![] };
        let i = i.into_rgba8();
        let (width, height) = (i.width() as i32, i.height() as i32);
        // Alpha first, as the panel wants it.
        let data = i.pixels().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
        vec![ksni::Icon { width, height, data }]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: "Teleshelf".into(), description: self.look.line.clone(), ..Default::default() }
    }
    fn activate(&mut self, _: i32, _: i32) {
        self.post.send(Msg::Wish(Wish::Show));
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let mut all = vec![
            StandardItem { label: "Open Teleshelf".into(), activate: Box::new(|t: &mut Self| t.post.send(Msg::Wish(Wish::Show))), ..Default::default() }.into(),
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

pub struct Tray {
    handle: Handle<Icon>,
    rt: tokio::runtime::Handle,
    last: Mutex<(Instant, Look)>,
}

impl Tray {
    /// `None` if there's no panel to be in.
    pub fn start(post: Post, rt: &tokio::runtime::Handle) -> Option<Tray> {
        let handle = rt.block_on(async { tokio::time::timeout(Duration::from_secs(3), Icon { post, look: Look::default() }.spawn()).await.ok()?.ok() })?;
        Some(Tray { handle, rt: rt.clone(), last: Mutex::new((Instant::now(), Look::default())) })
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
            let h = self.handle.clone();
            self.rt.spawn(async move {
                h.update(|i| i.look = look).await;
            });
        }
    }

    pub fn close(self) {
        let h = self.handle.clone();
        // The panel may not answer any more; that's no reason to wait for it.
        let _ = self.rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(2), async { h.shutdown().await }).await });
    }
}

//! Plays back clicks and keys from a file, to try the window without hands.
//! Only in test builds: `TELESHELF_SCRIPT=file`.

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Script {
    lines: VecDeque<String>,
    until: Option<Instant>,
    at: Pos2,
    held: Option<(PointerButton, Modifiers)>,
    /// Files to act as if they were dropped.
    pub drops: Vec<std::path::PathBuf>,
    /// What's shown now, to wait for.
    pub place: String,
    /// The shape of the pointer in the last frame.
    pub cursor: egui::CursorIcon,
    since: Option<Instant>,
    /// How long each picture took to put together.
    times: Vec<f32>,
}

impl Script {
    pub fn load() -> Script {
        let text = std::env::var("TELESHELF_SCRIPT").ok().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        Script { lines: text.lines().map(str::to_string).filter(|l| !l.trim().is_empty() && !l.starts_with('#')).collect(), ..Default::default() }
    }

    pub fn took(&mut self, d: Duration) {
        if !self.lines.is_empty() {
            self.times.push(d.as_secs_f32() * 1000.0);
        }
    }

    pub fn feed(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.lines.is_empty() && self.held.is_none() {
            return;
        }
        ctx.request_repaint();
        // A mouse moved by another program is wanted.
        if std::env::var_os("TELESHELF_REAL_MOUSE").is_none() {
            raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::MouseMoved(_)));
        }
        raw.focused = true;
        if let Some((button, modifiers)) = self.held.take() {
            raw.events.push(Event::PointerButton { pos: self.at, button, pressed: false, modifiers });
            self.lines.push_front("let go".into());
            return;
        }
        if self.until.is_some_and(|u| Instant::now() < u) {
            return;
        }
        self.until = None;
        let l = self.lines.pop_front().unwrap_or_default();
        let mut w = l.split_whitespace();
        let what = w.next().unwrap_or("");
        let rest = l.split_once(' ').map_or("", |r| r.1);
        let n: Vec<f32> = w.clone().map_while(|x| x.parse().ok()).collect();
        let mods = |l: &str| Modifiers { ctrl: l.contains("ctrl"), command: l.contains("ctrl"), shift: l.contains("shift"), alt: l.contains("alt"), ..Default::default() };
        match what {
            "times" => {
                self.times.sort_by(f32::total_cmp);
                let t = &self.times;
                if !t.is_empty() {
                    eprintln!("{rest}: {} frames, middle {:.1} ms, slowest three {:.1?}", t.len(), t[t.len() / 2], &t[t.len().saturating_sub(3)..]);
                }
                self.times.clear();
            }
            "until" => {
                let long = self.since.get_or_insert_with(Instant::now).elapsed().as_secs() > 40;
                if self.place.contains(rest) || long {
                    if long {
                        eprintln!("script: still {}, not {rest}", self.place);
                    }
                    self.since = None;
                    self.until = Some(Instant::now() + Duration::from_millis(150));
                } else {
                    self.lines.push_front(l.clone());
                    self.until = Some(Instant::now() + Duration::from_millis(50));
                }
            }
            "mem" => eprintln!("{rest}: {} MB", std::fs::read_to_string("/proc/self/statm").ok().and_then(|s| s.split(' ').nth(1)?.parse::<u64>().ok()).unwrap_or(0) * 4 / 1024),
            "say" => eprintln!("{rest}: {}", self.place),
            "tell" => eprintln!("{rest}: {:?}", self.cursor),
            "extra" => {
                let button = if rest == "on" { PointerButton::Extra2 } else { PointerButton::Extra1 };
                for pressed in [true, false] {
                    raw.events.push(Event::PointerButton { pos: self.at, button, pressed, modifiers: Default::default() });
                }
            }
            "copy" => raw.events.push(Event::Copy),
            "paste" => raw.events.push(Event::Paste("x".into())),
            // Ctrl+V with something egui doesn't know.
            "strange" => {
                let modifiers = mods("ctrl");
                raw.events.push(Event::ModifiersChanged(modifiers));
                raw.events.push(Event::Key { key: Key::V, physical_key: None, pressed: false, repeat: false, modifiers });
                raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
            }
            "zoom" => raw.events.push(Event::Zoom(n[0])),
            "wait" => self.until = Some(Instant::now() + Duration::from_millis(n[0] as u64)),
            "move" => {
                self.at = pos2(n[0], n[1]);
                raw.events.push(Event::PointerMoved(self.at));
            }
            "click" | "rclick" | "press" => {
                self.at = pos2(n[0], n[1]);
                let button = if what == "rclick" { PointerButton::Secondary } else { PointerButton::Primary };
                let modifiers = mods(rest);
                raw.events.push(Event::ModifiersChanged(modifiers));
                raw.events.push(Event::PointerMoved(self.at));
                raw.events.push(Event::PointerButton { pos: self.at, button, pressed: true, modifiers });
                if what != "press" {
                    self.held = Some((button, modifiers));
                }
            }
            "release" => raw.events.push(Event::PointerButton { pos: self.at, button: PointerButton::Primary, pressed: false, modifiers: Default::default() }),
            "dclick" => {
                for k in ["click", "click"] {
                    self.lines.push_front(format!("{k} {rest}"));
                }
            }
            "scroll" => raw.events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, n[0]), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Default::default() }),
            "type" => raw.events.push(Event::Text(rest.into())),
            // The last letters of the new key, as someone who wrote it down would.
            "typeend" => raw.events.push(Event::Text(self.place.rsplit("end=").next().unwrap_or("").into())),
            "key" => {
                let modifiers = mods(rest);
                raw.events.push(Event::ModifiersChanged(modifiers));
                let key = Key::from_name(rest.split_whitespace().next().unwrap_or("")).expect("a key");
                for pressed in [true, false] {
                    raw.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                }
            }
            "drop" => self.drops.push(rest.into()),
            "size" => ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(vec2(n[0], n[1]))),
            "shot" => {
                let p = rest.to_string();
                ctx.request_screenshot(move |i| {
                    let b: Vec<u8> = i.pixels().iter().flat_map(|c| [c.r(), c.g(), c.b()]).collect();
                    let _ = image::RgbImage::from_raw(i.width() as u32, i.height() as u32, b).map(|i| i.save(&p));
                });
                self.until = Some(Instant::now() + Duration::from_millis(250));
            }
            "let" => raw.events.push(Event::ModifiersChanged(Modifiers::NONE)),
            "quit" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => eprintln!("script: {l}?"),
        }
    }
}

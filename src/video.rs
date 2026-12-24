//! Playing films with mpv's engine (libmpv).
//!
//! It's loaded when the first film is played, so Teleshelf runs without it.
//! Three rules keep it well-behaved:
//!
//! - Everything mpv is told or asked goes through one thread of its own, the
//!   one in [`run`]. The window's thread only draws ([`Screen`]), and so never
//!   waits for mpv. That's what mpv's render.h asks for.
//! - It draws into a picture of its own, never into the window.
//! - It starts bare: no settings, scripts or keys of the person's own mpv, and
//!   it opens nothing but the file it's given, through [`Feed`].
//!
//! Getting the graphics card ready takes a moment, so one engine is kept for
//! all films in a window. The order at the end matters: first the [`Screen`],
//! while the window's OpenGL is there, then the engine. [`Cinema`] owns both
//! and sees to it.

use eframe::glow::{self, HasContext};
use libloading::Library;
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, OnceLock};

/// Where the film comes from. Called from mpv's own threads.
pub trait Feed: Send + Sync + 'static {
    fn size(&self) -> u64;
    /// Waits for at least one byte, unless it's at the end. An error ends it.
    fn read(&self, at: u64, buf: &mut [u8]) -> Result<usize, ()>;
    /// Nobody waits any more: what's in [`Feed::read`] returns soon.
    fn cancel(&self);
}

// ---- what's used of libmpv ----

mod raw {
    use super::*;
    pub enum Handle {}
    pub enum RenderCtx {}
    #[repr(C)]
    pub struct Param {
        pub kind: c_int,
        pub data: *mut c_void,
    }
    #[repr(C)]
    pub struct GlInit {
        pub get: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
        pub ctx: *mut c_void,
    }
    #[repr(C)]
    pub struct Fbo {
        pub fbo: c_int,
        pub w: c_int,
        pub h: c_int,
        pub format: c_int,
    }
    #[repr(C)]
    pub struct Event {
        pub id: c_int,
        pub error: c_int,
        pub reply: u64,
        pub data: *mut c_void,
    }
    #[repr(C)]
    pub struct Property {
        pub name: *const c_char,
        pub format: c_int,
        pub data: *mut c_void,
    }
    /// Only its beginning; more follows.
    #[repr(C)]
    pub struct EndFile {
        pub reason: c_int,
        pub error: c_int,
    }
    #[repr(C)]
    pub struct Stream {
        pub cookie: *mut c_void,
        pub read: Option<unsafe extern "C" fn(*mut c_void, *mut c_char, u64) -> i64>,
        pub seek: Option<unsafe extern "C" fn(*mut c_void, i64) -> i64>,
        pub size: Option<unsafe extern "C" fn(*mut c_void) -> i64>,
        pub close: Option<unsafe extern "C" fn(*mut c_void)>,
        pub cancel: Option<unsafe extern "C" fn(*mut c_void)>,
    }
    pub type Open = unsafe extern "C" fn(*mut c_void, *mut c_char, *mut Stream) -> c_int;

    // Only those of Param that are used.
    pub const API: c_int = 1;
    pub const GL_INIT: c_int = 2;
    pub const GL_FBO: c_int = 3;
    pub const FLIP: c_int = 4;
    pub const X11: c_int = 8;
    pub const WAYLAND: c_int = 9;
    pub const BLOCK: c_int = 12;

    pub const STRING: c_int = 1;
    pub const FLAG: c_int = 3;
    pub const DOUBLE: c_int = 5;

    pub const SHUTDOWN: c_int = 1;
    pub const LOG: c_int = 2;
    pub const START: c_int = 6;
    pub const END_FILE: c_int = 7;
    pub const LOADED: c_int = 8;
    pub const PROPERTY: c_int = 22;

    pub const GENERIC: c_int = -20;
    pub const LOADING_FAILED: c_int = -13;
}
use raw::{Handle, RenderCtx};

macro_rules! api {
    ($($name:ident: fn($($a:ty),*) $(-> $r:ty)?;)*) => {
        /// The functions, found by name.
        struct Api { $($name: unsafe extern "C" fn($($a),*) $(-> $r)?,)* _lib: Library }
        impl Api {
            fn find(lib: Library) -> Result<Api, libloading::Error> {
                // SAFETY: the names and shapes are those of mpv's client.h,
                // render.h and stream_cb.h; the library stays loaded as long
                // as the pointers.
                unsafe { Ok(Api { $($name: *lib.get(concat!("mpv_", stringify!($name), "\0").as_bytes())?,)* _lib: lib }) }
            }
        }
    };
}

api! {
    client_api_version: fn() -> std::ffi::c_ulong;
    error_string: fn(c_int) -> *const c_char;
    create: fn() -> *mut Handle;
    initialize: fn(*mut Handle) -> c_int;
    terminate_destroy: fn(*mut Handle);
    set_option_string: fn(*mut Handle, *const c_char, *const c_char) -> c_int;
    set_property_string: fn(*mut Handle, *const c_char, *const c_char) -> c_int;
    command: fn(*mut Handle, *const *const c_char) -> c_int;
    observe_property: fn(*mut Handle, u64, *const c_char, c_int) -> c_int;
    request_log_messages: fn(*mut Handle, *const c_char) -> c_int;
    wait_event: fn(*mut Handle, f64) -> *mut raw::Event;
    wakeup: fn(*mut Handle);
    stream_cb_add_ro: fn(*mut Handle, *const c_char, *mut c_void, raw::Open) -> c_int;
    render_context_create: fn(*mut *mut RenderCtx, *mut Handle, *mut raw::Param) -> c_int;
    render_context_set_update_callback: fn(*mut RenderCtx, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void);
    render_context_update: fn(*mut RenderCtx) -> u64;
    render_context_render: fn(*mut RenderCtx, *mut raw::Param) -> c_int;
    render_context_free: fn(*mut RenderCtx);
}

const NAMES: &[&str] = if cfg!(windows) { &["libmpv-2.dll", "mpv-2.dll"] } else if cfg!(target_os = "macos") { &["libmpv.2.dylib"] } else { &["libmpv.so.2"] };

fn api() -> Result<&'static Api, &'static str> {
    static ALL: OnceLock<Result<Api, String>> = OnceLock::new();
    ALL.get_or_init(|| {
        // SAFETY: loading it runs only its own preparations.
        let lib = NAMES.iter().find_map(|n| unsafe { Library::new(*n) }.ok()).ok_or("To play videos here, install mpv. Until then they open with another program.")?;
        let a = Api::find(lib).map_err(|_| "This mpv is too old to play videos here. Update it.")?;
        // SAFETY: it needs nothing.
        let v = unsafe { (a.client_api_version)() };
        // Major 2, and custom streams that can be cancelled.
        if v >> 16 != 2 { Err("Teleshelf doesn't know this version of mpv.".to_string()) } else { Ok(a) }
    })
    .as_ref()
    .map_err(|e| e.as_str())
}

/// Whether films can be played, or why not.
pub fn there() -> Result<(), &'static str> {
    api().map(|_| ())
}

// ---- the engine ----

/// How it's going, as last heard from mpv.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// Its first picture can be shown.
    pub loaded: bool,
    pub at: f64,
    pub length: f64,
    pub paused: bool,
    /// Waiting for more of the file.
    pub waiting: bool,
    /// What's there without waiting reaches this far, in seconds.
    pub ahead: f64,
    pub ended: bool,
    pub volume: f64,
    pub muted: bool,
    /// As it should be seen: turned, and with square pixels.
    pub width: f64,
    pub height: f64,
    /// What unpacks it, empty for the processor.
    pub helper: String,
    pub sound: bool,
    pub problem: Option<String>,
}

enum Say {
    Play(u64, f64),
    Stop(u64),
    Set(&'static CStr, String),
    Do(Vec<String>),
    Quit,
}

struct Shared {
    state: Mutex<State>,
    say: Mutex<VecDeque<Say>>,
    /// The film that's wanted, and where it comes from. Numbered, as mpv may
    /// still be busy with the one before.
    film: Mutex<(u64, Option<Arc<dyn Feed>>)>,
    /// Null until it's there and after it's gone. Whoever uses it holds `use_`.
    handle: AtomicPtr<Handle>,
    use_: Mutex<()>,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn new(changed: impl Fn() + Send + Sync + 'static) -> Arc<Shared> {
        Arc::new(Shared { state: Default::default(), say: Default::default(), film: Default::default(), handle: AtomicPtr::new(null_mut()), use_: Mutex::new(()), changed: Box::new(changed) })
    }

    fn play(self: &Arc<Self>, feed: Arc<dyn Feed>, start: f64, volume: f64, muted: bool) -> Player {
        let mut f = self.film.lock();
        if let Some(old) = f.1.replace(feed) {
            old.cancel();
        }
        f.0 += 1;
        let no = f.0;
        drop(f);
        *self.state.lock() = State { volume, muted, ..Default::default() };
        self.say(Say::Set(c"volume", format!("{volume:.0}")));
        self.say(Say::Set(c"mute", yes(muted)));
        self.say(Say::Play(no, start));
        Player { sh: self.clone(), no }
    }

    fn say(&self, s: Say) {
        self.say.lock().push_back(s);
        let _use = self.use_.lock();
        let h = self.handle.load(SeqCst);
        if let (false, Ok(a)) = (h.is_null(), api()) {
            // SAFETY: it's only taken away while `use_` is held; waking is
            // allowed from any thread.
            unsafe { (a.wakeup)(h) }
        }
    }
}

/// The engine and what it draws on. Belongs to one window, and is made,
/// used and dropped only while that window's OpenGL is current.
pub struct Cinema {
    sh: Arc<Shared>,
    gl: Arc<glow::Context>,
    screen: Option<Screen>,
}

impl Cinema {
    /// `changed` is called from other threads whenever there's something new
    /// to show. It mustn't call back into the player.
    pub fn new(gl: Arc<glow::Context>, changed: impl Fn() + Send + Sync + 'static) -> Result<Cinema, &'static str> {
        api()?;
        let sh = Shared::new(changed);
        // The one connector that suits this card: trying all takes long.
        // SAFETY: asks for a text.
        let maker = unsafe { gl.get_parameter_string(glow::VENDOR) }.to_lowercase();
        let connector = if cfg!(not(target_os = "linux")) { c"auto" } else if maker.contains("nvidia") { c"cuda" } else { c"vaapi" };
        let s = sh.clone();
        std::thread::Builder::new().name("mpv".into()).spawn(move || run(&s, Some(connector))).map_err(|_| "Playing couldn't be started.")?;
        Ok(Cinema { sh, gl, screen: None })
    }

    pub fn play(&self, feed: Arc<dyn Feed>, start: f64, volume: f64, muted: bool) -> Player {
        self.sh.play(feed, start, volume, muted)
    }

    /// Whether the graphics card is ready. Until then the first [`draw`]
    /// takes a moment.
    ///
    /// [`draw`]: Cinema::draw
    pub fn is_ready(&self) -> bool {
        self.screen.is_some()
    }

    /// Draws the newest picture, `size` pixels large, and returns how to put
    /// it on the window.
    pub fn draw(&mut self, find: &Find, display: Display, size: (u32, u32)) -> Option<Picture> {
        if size.0 == 0 || size.1 == 0 {
            return None;
        }
        if self.screen.is_none() {
            let h = self.sh.handle.load(SeqCst);
            if h.is_null() || self.sh.state.lock().problem.is_some() {
                return None;
            }
            match Screen::new(h, self.gl.clone(), find, display, self.sh.clone()) {
                Ok(s) => {
                    self.screen = Some(s);
                    // It waited for this: without something to draw on,
                    // there'd be only sound.
                    self.sh.say(Say::Do(vec![]));
                }
                Err(e) => {
                    self.sh.state.lock().problem = Some(e);
                    return None;
                }
            }
        }
        self.screen.as_mut()?.draw(size)
    }
}

impl Drop for Cinema {
    fn drop(&mut self) {
        if let Some(f) = self.sh.film.lock().1.take() {
            f.cancel();
        }
        self.screen = None;
        self.sh.say(Say::Quit);
    }
}

/// An engine that only makes sound. It needs no window, and goes on without
/// one.
pub struct Sounds(Arc<Shared>);

impl Sounds {
    /// As with [`Cinema::new`].
    pub fn new(changed: impl Fn() + Send + Sync + 'static) -> Result<Sounds, &'static str> {
        api()?;
        let sh = Shared::new(changed);
        let s = sh.clone();
        std::thread::Builder::new().name("mpv sound".into()).spawn(move || run(&s, None)).map_err(|_| "Playing couldn't be started.")?;
        Ok(Sounds(sh))
    }
    pub fn play(&self, feed: Arc<dyn Feed>, start: f64, volume: f64, muted: bool, speed: f64) -> Player {
        self.0.say(Say::Set(c"speed", format!("{speed:.2}")));
        self.0.play(feed, start, volume, muted)
    }
}

impl Drop for Sounds {
    fn drop(&mut self) {
        if let Some(f) = self.0.film.lock().1.take() {
            f.cancel();
        }
        self.0.say(Say::Quit);
    }
}

/// One film, or one track. It stops when this is dropped.
pub struct Player {
    sh: Arc<Shared>,
    no: u64,
}

impl Player {
    pub fn state(&self) -> State {
        self.sh.state.lock().clone()
    }
    pub fn pause(&self, on: bool) {
        self.sh.state.lock().paused = on;
        self.sh.say(Say::Set(c"pause", yes(on)));
    }
    /// `exact`: to this very picture. Otherwise to the nearest that's quick.
    pub fn seek(&self, to: f64, exact: bool) {
        {
            let mut s = self.sh.state.lock();
            s.at = to;
            s.ended = false;
        }
        self.sh.say(Say::Do(vec!["seek".into(), format!("{to:.3}"), if exact { "absolute+exact" } else { "absolute+keyframes" }.into()]));
    }
    pub fn volume(&self, v: f64) {
        self.sh.state.lock().volume = v;
        self.sh.say(Say::Set(c"volume", format!("{v:.0}")));
    }
    /// 1 is as it was made. Voices keep their pitch.
    pub fn speed(&self, v: f64) {
        self.sh.say(Say::Set(c"speed", format!("{v:.2}")));
    }
    pub fn mute(&self, on: bool) {
        self.sh.state.lock().muted = on;
        self.sh.say(Say::Set(c"mute", yes(on)));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let mut f = self.sh.film.lock();
        if f.0 == self.no {
            if let Some(f) = f.1.take() {
                f.cancel();
            }
            drop(f);
            self.sh.say(Say::Stop(self.no));
        }
    }
}

fn yes(on: bool) -> String {
    if on { "yes" } else { "no" }.into()
}

/// Reaches into this program for the film, and nowhere else.
const BARE: &[(&CStr, &CStr)] = &[
    (c"config", c"no"),
    (c"load-scripts", c"no"),
    (c"ytdl", c"no"),
    (c"osc", c"no"),
    (c"osd-level", c"0"),
    (c"terminal", c"no"),
    (c"input-default-bindings", c"no"),
    (c"input-builtin-bindings", c"no"),
    (c"input-vo-keyboard", c"no"),
    (c"input-media-keys", c"no"),
    (c"load-unsafe-playlists", c"no"),
    (c"access-references", c"no"),
    (c"sub-auto", c"no"),
    (c"audio-file-auto", c"no"),
    (c"cover-art-auto", c"no"),
    (c"save-position-on-quit", c"no"),
    (c"resume-playback", c"no"),
    // Pictures come to us.
    (c"vo", c"libmpv"),
    // The graphics card if it can, otherwise the processor. Only ways that
    // mpv trusts.
    (c"hwdec", c"auto-safe"),
    (c"idle", c"yes"),
    (c"keep-open", c"yes"),
    (c"audio-client-name", c"Teleshelf"),
    (c"title", c"Teleshelf"),
    // Some of it in advance, but not whole films in memory.
    (c"cache", c"yes"),
    (c"demuxer-max-bytes", c"96MiB"),
    (c"demuxer-max-back-bytes", c"48MiB"),
    (c"demuxer-readahead-secs", c"20"),
    (c"cache-pause-wait", c"2"),
];
/// Those an older or newer mpv may not have, and can do without.
const PERHAPS: &[&CStr] = &[c"input-builtin-bindings", c"input-media-keys", c"load-unsafe-playlists", c"access-references", c"cover-art-auto", c"osc", c"ytdl", c"load-scripts"];

const WATCHED: &[(&CStr, c_int)] = &[
    (c"time-pos", raw::DOUBLE),
    (c"duration", raw::DOUBLE),
    (c"pause", raw::FLAG),
    (c"paused-for-cache", raw::FLAG),
    (c"seeking", raw::FLAG),
    (c"demuxer-cache-time", raw::DOUBLE),
    (c"eof-reached", raw::FLAG),
    (c"dwidth", raw::DOUBLE),
    (c"dheight", raw::DOUBLE),
    (c"hwdec-current", raw::STRING),
    (c"current-ao", raw::STRING),
];

/// The thread that talks to mpv, from beginning to end. Without a connector
/// for pictures it's only for sound.
fn run(sh: &Arc<Shared>, connector: Option<&CStr>) {
    let Ok(a) = api() else { return };
    let fail = |s: String| {
        sh.state.lock().problem = Some(s);
        (sh.changed)();
    };
    // SAFETY: called as client.h says; the texts live as long as each call.
    let h = unsafe { (a.create)() };
    if h.is_null() {
        return fail("mpv couldn't be started.".into());
    }
    let ok = (|| {
        let more: &[(&CStr, &CStr)] = match connector {
            Some(c) => &[(c"gpu-hwdec-interop", c)],
            None => &[(c"vo", c"null"), (c"vid", c"no"), (c"audio-display", c"no")],
        };
        for (k, v) in BARE.iter().chain(more) {
            // SAFETY: as above.
            let r = unsafe { (a.set_option_string)(h, k.as_ptr(), v.as_ptr()) };
            if r < 0 && !PERHAPS.contains(k) {
                return Err(format!("mpv didn't take a setting ({}): {}", k.to_string_lossy(), told(a, r)));
            }
        }
        // SAFETY: as above. `sh` outlives this function, and so mpv.
        unsafe {
            check(a, (a.initialize)(h))?;
            check(a, (a.stream_cb_add_ro)(h, c"shelf".as_ptr(), Arc::as_ptr(sh).cast_mut().cast(), stream::open))?;
            for (k, f) in WATCHED {
                check(a, (a.observe_property)(h, 0, k.as_ptr(), *f))?;
            }
            (a.request_log_messages)(h, if cfg!(debug_assertions) && std::env::var_os("TELESHELF_MPV_LOG").is_some() { c"v".as_ptr() } else { c"error".as_ptr() });
        }
        Ok(())
    })();
    match ok {
        Ok(()) => {
            sh.handle.store(h, SeqCst);
            (sh.changed)();
            talk(a, sh, h, connector.is_none());
        }
        Err(e) => fail(e),
    }
    {
        let _use = sh.use_.lock();
        sh.handle.store(null_mut(), SeqCst);
    }
    // SAFETY: nobody has the handle any more: the screen was freed before Quit
    // was said, and `say` finds null.
    unsafe { (a.terminate_destroy)(h) }
}

fn talk(a: &Api, sh: &Arc<Shared>, h: *mut Handle, only_sound: bool) {
    // Why it went wrong is only in what it logs.
    let mut last_error = String::new();
    let (mut starved, mut seeking) = (false, false);
    // Until the new film begins, whatever is heard is about the old one.
    let mut old = true;
    // Films wait until there's a screen, which says so with an empty command.
    let (mut screen, mut waits) = (only_sound, None);
    loop {
        loop {
            let next = sh.say.lock().pop_front();
            match next {
                None => break,
                Some(Say::Quit) => return,
                Some(Say::Set(k, v)) => set(a, h, k, &v),
                Some(Say::Do(l)) if l.is_empty() => screen = true,
                Some(Say::Do(l)) => order(a, h, &l),
                Some(Say::Play(no, start)) => waits = Some((no, start)),
                Some(Say::Stop(no)) => {
                    old = true;
                    if waits.take_if(|w| w.0 == no).is_none() {
                        order(a, h, &["stop".into()]);
                    }
                }
            }
        }
        if screen && let Some((no, start)) = waits.take() {
            old = true;
            set(a, h, c"pause", "no");
            set(a, h, c"start", &if start > 1.0 { format!("{start:.3}") } else { "none".into() });
            order(a, h, &["loadfile".into(), format!("shelf://{no}")]);
        }
        // SAFETY: only this thread waits. What it returns is good until the
        // next call.
        let e = unsafe { &*(a.wait_event)(h, 30.0) };
        let mut st = sh.state.lock();
        let before = st.clone();
        match e.id {
            raw::SHUTDOWN => {
                drop(st);
                return;
            }
            raw::LOG if !e.data.is_null() => {
                // SAFETY: prefix, level and text: three texts.
                let t = unsafe { std::slice::from_raw_parts(e.data.cast::<*const c_char>(), 3) };
                let s = |n: usize| unsafe { CStr::from_ptr(t[n]) }.to_string_lossy().trim().to_string();
                if cfg!(debug_assertions) {
                    eprintln!("mpv {}: {}", s(0), s(2));
                }
                if s(1) == "error" || s(1) == "fatal" {
                    last_error = s(2);
                }
            }
            raw::START => {
                old = false;
                (starved, seeking) = (false, false);
                last_error.clear();
                *st = State { volume: st.volume, muted: st.muted, ..Default::default() };
            }
            raw::LOADED | raw::END_FILE | raw::PROPERTY if old => {}
            raw::LOADED => st.loaded = true,
            raw::END_FILE if !e.data.is_null() => {
                // SAFETY: that's what belongs to this event.
                let x = unsafe { &*e.data.cast::<raw::EndFile>() };
                if x.reason == 4 {
                    let why = told(a, x.error);
                    st.problem = Some(if last_error.is_empty() { format!("This can't be played: {why}.") } else { format!("This can't be played: {why}. {last_error}") });
                }
            }
            raw::PROPERTY if !e.data.is_null() => {
                // SAFETY: that's what belongs to this event.
                let p = unsafe { &*e.data.cast::<raw::Property>() };
                let name = unsafe { CStr::from_ptr(p.name) };
                // SAFETY: the format says what's there; none at all is null.
                let (mut num, mut flag, mut text) = (None, None, None);
                if !p.data.is_null() {
                    unsafe {
                        match p.format {
                            raw::DOUBLE => num = Some(*p.data.cast::<f64>()),
                            raw::FLAG => flag = Some(*p.data.cast::<c_int>() != 0),
                            raw::STRING => text = Some(CStr::from_ptr(*p.data.cast::<*const c_char>()).to_string_lossy().into_owned()),
                            _ => {}
                        }
                    }
                }
                match name.to_bytes() {
                    // While it seeks, the place it goes to is shown.
                    b"time-pos" => {
                        if let Some(n) = num.filter(|_| !seeking) {
                            st.at = n;
                        }
                    }
                    b"duration" => st.length = num.unwrap_or(st.length),
                    b"pause" => st.paused = flag.unwrap_or(st.paused),
                    b"paused-for-cache" => starved = flag.unwrap_or(false),
                    b"seeking" => seeking = flag.unwrap_or(false),
                    b"demuxer-cache-time" => st.ahead = num.unwrap_or(0.0),
                    b"eof-reached" => st.ended = flag.unwrap_or(false),
                    b"dwidth" => st.width = num.unwrap_or(st.width),
                    b"dheight" => st.height = num.unwrap_or(st.height),
                    b"hwdec-current" => st.helper = text.filter(|t| t != "no").unwrap_or_default(),
                    b"current-ao" => st.sound = text.is_some_and(|t| !t.is_empty()),
                    _ => {}
                }
                st.waiting = starved || seeking;
            }
            _ => {}
        }
        let new = *st != before;
        drop(st);
        if new {
            (sh.changed)();
        }
    }
}

fn order(a: &Api, h: *mut Handle, l: &[String]) {
    let l: Vec<CString> = l.iter().filter_map(|s| CString::new(s.as_str()).ok()).collect();
    let mut p: Vec<*const c_char> = l.iter().map(|s| s.as_ptr()).collect();
    p.push(null());
    // SAFETY: a list of texts with a null at its end. An error is one of
    // seeking before it's loaded: nothing to do.
    unsafe { (a.command)(h, p.as_ptr()) };
}

fn set(a: &Api, h: *mut Handle, k: &CStr, v: &str) {
    let Ok(v) = CString::new(v) else { return };
    // SAFETY: two texts and a handle that's there.
    unsafe { (a.set_property_string)(h, k.as_ptr(), v.as_ptr()) };
}

fn told(a: &Api, e: c_int) -> String {
    // SAFETY: returns a fixed text for every number.
    unsafe { CStr::from_ptr((a.error_string)(e)) }.to_string_lossy().into_owned()
}
fn check(a: &Api, r: c_int) -> Result<(), String> {
    if r < 0 { Err(format!("mpv couldn't be started: {}", told(a, r))) } else { Ok(()) }
}

// ---- the file, for mpv ----

mod stream {
    use super::*;

    struct Open {
        feed: Arc<dyn Feed>,
        at: AtomicU64,
        stop: AtomicBool,
    }

    /// Nothing may unwind into mpv.
    fn safely<R>(or: R, f: impl FnOnce() -> R) -> R {
        catch_unwind(AssertUnwindSafe(f)).unwrap_or(or)
    }

    /// SAFETY: `user` is what [`run`] works with until mpv is gone; mpv gives
    /// a text and an `info` to fill.
    pub unsafe extern "C" fn open(user: *mut c_void, uri: *mut c_char, info: *mut raw::Stream) -> c_int {
        safely(raw::LOADING_FAILED, || {
            let sh = unsafe { &*user.cast::<Shared>() };
            let no = unsafe { CStr::from_ptr(uri) }.to_str().ok().and_then(|u| u.strip_prefix("shelf://")?.parse::<u64>().ok());
            let feed = {
                let f = sh.film.lock();
                match &f.1 {
                    Some(x) if Some(f.0) == no => x.clone(),
                    _ => return raw::LOADING_FAILED,
                }
            };
            let o = Box::new(Open { feed, at: AtomicU64::new(0), stop: AtomicBool::new(false) });
            unsafe { *info = raw::Stream { cookie: Box::into_raw(o).cast(), read: Some(read), seek: Some(seek), size: Some(size), close: Some(close), cancel: Some(cancel) } };
            0
        })
    }
    // SAFETY for all below: the cookie is the box from `open`, until `close`,
    // which mpv calls last. Several may run at once, hence only `&`.
    unsafe extern "C" fn read(c: *mut c_void, buf: *mut c_char, len: u64) -> i64 {
        safely(-1, || {
            let o = unsafe { &*c.cast::<Open>() };
            if o.stop.load(SeqCst) || len == 0 {
                return -1;
            }
            let buf = unsafe {
                std::ptr::write_bytes(buf, 0, len as usize);
                std::slice::from_raw_parts_mut(buf.cast::<u8>(), len as usize)
            };
            let at = o.at.load(SeqCst);
            match o.feed.read(at, buf) {
                Ok(n) => {
                    o.at.store(at + n as u64, SeqCst);
                    n as i64
                }
                Err(()) => -1,
            }
        })
    }
    unsafe extern "C" fn seek(c: *mut c_void, to: i64) -> i64 {
        safely(raw::GENERIC as i64, || {
            let o = unsafe { &*c.cast::<Open>() };
            if to < 0 || to as u64 > o.feed.size() {
                return raw::GENERIC as i64;
            }
            o.at.store(to as u64, SeqCst);
            to
        })
    }
    unsafe extern "C" fn size(c: *mut c_void) -> i64 {
        safely(raw::GENERIC as i64, || unsafe { &*c.cast::<Open>() }.feed.size() as i64)
    }
    unsafe extern "C" fn cancel(c: *mut c_void) {
        safely((), || {
            let o = unsafe { &*c.cast::<Open>() };
            o.stop.store(true, SeqCst);
            o.feed.cancel();
        })
    }
    unsafe extern "C" fn close(c: *mut c_void) {
        safely((), || drop(unsafe { Box::from_raw(c.cast::<Open>()) }))
    }
}

// ---- the picture ----

/// Finds OpenGL's functions.
pub type Find = dyn Fn(&CStr) -> *const c_void + Send + Sync;

/// The connection to the screen, for graphics cards that unpack films.
#[derive(Clone, Copy)]
pub enum Display {
    Wayland(*mut c_void),
    X11(*mut c_void),
    Other,
}

/// What mpv draws into, and how to get that on the window.
struct Screen {
    ctx: *mut RenderCtx,
    gl: Arc<glow::Context>,
    fbo: Option<glow::Framebuffer>,
    tex: Option<glow::Texture>,
    size: (u32, u32),
    /// Belongs to the callback in `ctx`.
    sh: *const Shared,
}

/// A finished picture. Good until the next one is drawn.
#[derive(Clone)]
pub struct Picture {
    fbo: glow::Framebuffer,
    size: (u32, u32),
}

unsafe extern "C" fn found(find: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: only called while the screen is made, with the pointer below.
    catch_unwind(AssertUnwindSafe(|| unsafe { (*find.cast::<&Find>())(CStr::from_ptr(name)) })).unwrap_or(null()).cast_mut()
}
unsafe extern "C" fn news(sh: *mut c_void) {
    // SAFETY: the count behind it is given back after the callback is off.
    let _ = catch_unwind(AssertUnwindSafe(|| (unsafe { &*sh.cast::<Shared>() }.changed)()));
}

impl Screen {
    fn new(h: *mut Handle, gl: Arc<glow::Context>, find: &Find, display: Display, sh: Arc<Shared>) -> Result<Screen, String> {
        let a = api()?;
        let mut find = find;
        let mut init = raw::GlInit { get: found, ctx: (&raw mut find).cast() };
        let mut l = vec![raw::Param { kind: raw::API, data: c"opengl".as_ptr().cast_mut().cast() }, raw::Param { kind: raw::GL_INIT, data: (&raw mut init).cast() }];
        match display {
            Display::Wayland(d) => l.push(raw::Param { kind: raw::WAYLAND, data: d }),
            Display::X11(d) => l.push(raw::Param { kind: raw::X11, data: d }),
            Display::Other => {}
        }
        l.push(raw::Param { kind: 0, data: null_mut() });
        let mut ctx = null_mut();
        plain(&gl);
        // SAFETY: a list with a zero at its end, all of it alive during the
        // call. The window's OpenGL is current, as `Cinema` asks for.
        let r = unsafe { (a.render_context_create)(&mut ctx, h, l.as_mut_ptr()) };
        if r < 0 || ctx.is_null() {
            return Err(format!("mpv can't draw in this window: {}", told(a, r)));
        }
        let sh = Arc::into_raw(sh);
        // SAFETY: `sh` stays until Drop.
        unsafe { (a.render_context_set_update_callback)(ctx, Some(news), sh.cast_mut().cast()) };
        Ok(Screen { ctx, gl, fbo: None, tex: None, size: (0, 0), sh })
    }

    fn draw(&mut self, size: (u32, u32)) -> Option<Picture> {
        let a = api().ok()?;
        // SAFETY: drawing with the context that's current.
        let new = unsafe { (a.render_context_update)(self.ctx) } & 1 != 0;
        let other = self.size != size;
        if other {
            self.resize(size)?;
        }
        let fbo = self.fbo?;
        if new || other {
            plain(&self.gl);
            let mut to = raw::Fbo { fbo: fbo.0.get() as c_int, w: size.0 as c_int, h: size.1 as c_int, format: glow::RGBA8 as c_int };
            let (mut flip, mut block) = (0 as c_int, 0 as c_int);
            let mut l = [
                raw::Param { kind: raw::GL_FBO, data: (&raw mut to).cast() },
                raw::Param { kind: raw::FLIP, data: (&raw mut flip).cast() },
                // The window has its own pace.
                raw::Param { kind: raw::BLOCK, data: (&raw mut block).cast() },
                raw::Param { kind: 0, data: null_mut() },
            ];
            // SAFETY: as above.
            unsafe {
                (a.render_context_render)(self.ctx, l.as_mut_ptr());
                self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            }
        }
        Some(Picture { fbo, size })
    }

    fn resize(&mut self, size: (u32, u32)) -> Option<()> {
        self.free();
        // SAFETY: plain OpenGL with the context that's current.
        unsafe {
            let gl = &self.gl;
            let tex = gl.create_texture().ok()?;
            self.tex = Some(tex);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, size.0 as i32, size.1 as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
            }
            gl.bind_texture(glow::TEXTURE_2D, None);
            let fbo = gl.create_framebuffer().ok()?;
            self.fbo = Some(fbo);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(tex), 0);
            let ok = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if !ok {
                self.free();
                return None;
            }
        }
        self.size = size;
        Some(())
    }

    fn free(&mut self) {
        self.size = (0, 0);
        // SAFETY: made by `resize` in the same context.
        unsafe {
            if let Some(f) = self.fbo.take() {
                self.gl.delete_framebuffer(f);
            }
            if let Some(t) = self.tex.take() {
                self.gl.delete_texture(t);
            }
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.free();
        if let Ok(a) = api() {
            plain(&self.gl);
            // SAFETY: the callback goes first, so that what it uses can be let
            // go of. The context is current: see `Cinema`.
            unsafe {
                (a.render_context_set_update_callback)(self.ctx, None, null_mut());
                (a.render_context_free)(self.ctx);
                drop(Arc::from_raw(self.sh));
            }
        }
    }
}

impl Picture {
    /// Copies it to where the window's painter is about to draw.
    pub fn show(&self, gl: &glow::Context, to: [i32; 4]) {
        // SAFETY: plain OpenGL with the context that's current. The painter
        // puts everything back in order after such a call.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.fbo));
            let [x, y, w, h] = to;
            // mpv draws from the top, OpenGL counts from the bottom.
            gl.blit_framebuffer(0, 0, self.size.0 as i32, self.size.1 as i32, x, y + h, x + w, y, glow::COLOR_BUFFER_BIT, if (w, h) == (self.size.0 as i32, self.size.1 as i32) { glow::NEAREST } else { glow::LINEAR });
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        }
    }
}

/// mpv wants OpenGL the way it is at first, and the window's painter leaves
/// it otherwise.
fn plain(gl: &glow::Context) {
    // SAFETY: plain OpenGL with the context that's current.
    unsafe {
        for x in [glow::SCISSOR_TEST, glow::BLEND, glow::CULL_FACE, glow::DEPTH_TEST, glow::STENCIL_TEST, glow::FRAMEBUFFER_SRGB] {
            gl.disable(x);
        }
        // Not known everywhere: that's no error of ours.
        for _ in 0..16 {
            if gl.get_error() == glow::NO_ERROR {
                break;
            }
        }
        gl.color_mask(true, true, true, true);
        gl.use_program(None);
        gl.bind_vertex_array(None);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
    }
}

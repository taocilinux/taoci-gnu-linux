//! The ext-session-lock client: one lock surface per output, the keyboard
//! and pointer, and the loop that waits for them, for PAM and for the clock.

use std::error::Error;
use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use glaze_common::config::GlazeConfig;
use glaze_core_shell::draw::Painter;
use glaze_lock_ui::{
    avatar, background, clock_room, draw_clock, login, render, Layout, Look, Note, Password, Soft,
    Tint, View, AROUND, FACE,
};
use smithay_client_toolkit as sctk;

use sctk::compositor::{CompositorHandler, CompositorState};
use sctk::output::{OutputHandler, OutputState};
use sctk::reexports::protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers};
use sctk::seat::pointer::{
    CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer,
};
use sctk::seat::{Capability, SeatHandler, SeatState};
use sctk::session_lock::{
    SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
    SessionLockSurfaceConfigure,
};
use sctk::shm::slot::SlotPool;
use sctk::shm::{Shm, ShmHandler};
use sctk::subcompositor::SubcompositorState;
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use wayland_client::backend::WaylandError;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{
    wl_keyboard::WlKeyboard, wl_output, wl_pointer::WlPointer, wl_seat::WlSeat, wl_shm,
    wl_subsurface::WlSubsurface, wl_surface::WlSurface,
};
use wayland_client::{delegate_noop, Connection, QueueHandle};

use crate::pam::Pam;

/// The refused-password shake, in held poses like the rest of Glaze's motion.
const SHAKE: [f32; 4] = [-8.0, 6.0, -3.0, 0.0];
const POSE: Duration = Duration::from_millis(80);
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(40);
const LEFT_BUTTON: u32 = 0x110;
/// Nothing typed for this long, and only the picture is left again.
const REST: Duration = Duration::from_secs(20);
/// How far below its place the login starts, in logical pixels.
const RISE: f32 = 22.0;
/// The next frame, when the compositor asks for none.
const FRAME: Duration = Duration::from_millis(50);

/// The login on its way in or out: a spring, solved exactly for any time.
struct Rise {
    x: f32,
    v: f32,
    to: f32,
    last: Option<Instant>,
}

impl Rise {
    fn moving(&self) -> bool {
        self.x != self.to || self.v != 0.0
    }

    fn step(&mut self, dt: f32) {
        const TURN: f32 = std::f32::consts::TAU / 0.42;
        const DAMPING: f32 = 0.82;
        let around = TURN * (1.0 - DAMPING * DAMPING).sqrt();
        let y = self.x - self.to;
        let e = (-DAMPING * TURN * dt).exp();
        let (sin, cos) = (around * dt).sin_cos();
        self.x = self.to + e * (y * cos + (self.v + DAMPING * TURN * y) / around * sin);
        self.v = e * (self.v * cos - (y * TURN * TURN + DAMPING * TURN * self.v) / around * sin);
        if (self.x - self.to).abs() < 0.002 && self.v.abs() < 0.03 {
            (self.x, self.v) = (self.to, 0.0);
        }
    }
}

/// What a screen shows, made once for its size.
struct Art {
    size: (u32, u32),
    scale: i32,
    back: Pixmap,
    soft: Soft,
    face: Option<Pixmap>,
    look: Look,
}

impl Art {
    /// `size` is in logical pixels.
    fn new(look: &Look, size: (u32, u32), scale: i32) -> Art {
        let k = scale as u32;
        let back = background(look, size.0 * k, size.1 * k);
        Art {
            size,
            scale,
            soft: Soft::new(&back),
            face: avatar(FACE as u32 * k),
            look: look.tinted(Tint::of(&back)),
            back,
        }
    }
}

/// What is on the surface at the bottom.
#[derive(Clone, Copy, PartialEq)]
enum Shown {
    Nothing,
    Sharp,
    Soft,
}

struct Screen {
    output: wl_output::WlOutput,
    surface: SessionLockSurface,
    /// The picture out of focus, while it fades in or out. Above it the
    /// clock, and above that the login. The compositor moves them apart from
    /// the background when it unlocks.
    veil: Option<(WlSubsurface, WlSurface, WpViewport)>,
    veiled: bool,
    words: (WlSubsurface, WlSurface),
    login: (WlSubsurface, WlSurface),
    /// Stretches the blurred picture, which is small, over the screen.
    port: Option<WpViewport>,
    /// Logical size, known after the first configure.
    size: (u32, u32),
    scale: i32,
    art: Option<Art>,
    pool: Option<SlotPool>,
    shown: Shown,
    /// The time the clock shows.
    told: String,
    /// The login's place, for clicks.
    layout: Option<Layout>,
}

struct App {
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    compositor: CompositorState,
    sub: SubcompositorState,
    ports: Option<WpViewporter>,
    /// Made before the screen is locked, so it never shows nothing.
    ready_art: Vec<Art>,
    rise: Rise,
    /// The last key or click.
    used_at: Instant,
    /// The password was right; unlock with the next frame.
    leaving: Option<Instant>,
    shm: Shm,
    lock: Option<SessionLock>,
    screens: Vec<Screen>,
    keyboard: Option<WlKeyboard>,
    pointer: Option<ThemedPointer>,
    painter: Option<Painter>,
    pam: Arc<Pam>,
    verdict: (mpsc::Sender<Verdict>, mpsc::Receiver<Verdict>),
    /// Written to by the PAM thread to wake the loop.
    waker: UnixStream,
    user: String,
    clock_24h: bool,
    still: bool,
    look: Look,
    password: Password,
    note: Note,
    caps_lock: bool,
    ctrl: bool,
    refused_at: Option<Instant>,
    erase_at: Option<Instant>,
    /// `-f`: told once the screen is locked.
    ready: Option<OwnedFd>,
    dirty: bool,
    denied: bool,
    unlocked: bool,
}

type Verdict = Result<(), Option<String>>;

pub fn run(detach: bool) -> Result<(), Box<dyn Error>> {
    // Before any thread exists: the child goes on, the parent waits for it to lock.
    let ready = if detach { Some(fork()?) } else { None };
    // Keep the password out of core dumps and away from debuggers.
    // SAFETY: a plain prctl without pointers.
    unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) };

    let (login, user) = account().ok_or("no account for this user")?;
    // Nothing is locked until the password can be checked.
    let pam = Arc::new(Pam::open(&login)?);
    let config = config();

    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<App>(&conn)?;
    let qh = queue.handle();
    let (mut wake, waker) = UnixStream::pair()?;
    wake.set_nonblocking(true)?;
    let compositor = CompositorState::bind(&globals, &qh)?;
    let mut app = App {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        sub: SubcompositorState::bind(compositor.wl_compositor().clone(), &globals, &qh)?,
        compositor,
        ports: globals.bind(&qh, 1..=1, ()).ok(),
        ready_art: Vec::new(),
        rise: Rise {
            x: 0.0,
            v: 0.0,
            to: 0.0,
            last: None,
        },
        used_at: Instant::now(),
        leaving: None,
        shm: Shm::bind(&globals, &qh)?,
        lock: None,
        screens: Vec::new(),
        keyboard: None,
        pointer: None,
        painter: None,
        pam,
        verdict: mpsc::channel(),
        waker,
        user,
        clock_24h: config.panel.clock_24h,
        still: config.appearance.reduced_motion,
        look: Look::new(&config),
        password: Password::default(),
        note: Note::None,
        caps_lock: false,
        ctrl: false,
        refused_at: None,
        erase_at: None,
        ready,
        dirty: false,
        denied: false,
        unlocked: false,
    };
    queue.roundtrip(&mut app)?;
    app.prepare();
    let lock = SessionLockState::new(&globals, &qh)
        .lock(&qh)
        .map_err(|_| "this compositor can't lock the session")?;
    app.lock = Some(lock);
    for output in app.outputs.outputs().collect::<Vec<_>>() {
        app.add_screen(&qh, output);
    }

    while !app.unlocked {
        if app.denied {
            return Err("the session is already locked".into());
        }
        app.advance();
        if std::mem::take(&mut app.dirty) {
            app.draw(&qh);
        }
        retry_later(queue.flush())?;
        if let Some(guard) = queue.prepare_read() {
            let mut fds =
                [guard.connection_fd().as_raw_fd(), wake.as_raw_fd()].map(|fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                });
            let wait = app.next_change().as_millis() as libc::c_int + 1;
            // SAFETY: `fds` is a valid array of two entries.
            unsafe { libc::poll(fds.as_mut_ptr(), 2, wait) };
            if fds[0].revents != 0 {
                retry_later(guard.read())?;
            }
            if fds[1].revents != 0 {
                let _ = wake.read(&mut [0; 8]);
            }
        }
        queue.dispatch_pending(&mut app)?;
        if let Ok(verdict) = app.verdict.1.try_recv() {
            app.decide(verdict);
        }
    }
    if let Some(lock) = app.lock.take() {
        lock.unlock();
    }
    // The compositor must have seen the unlock before this connection closes.
    conn.roundtrip()?;
    Ok(())
}

/// A setting this version doesn't know must not cost the user the others.
fn config() -> GlazeConfig {
    let path = glaze_common::paths::config_file();
    let mut config = glaze_common::config_check::load_checked(&path).config;
    // SAFETY: localtime_r writes only into `tm`.
    let hour = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&libc::time(std::ptr::null_mut()), &mut tm);
        tm.tm_hour as u32
    };
    let look = &mut config.appearance;
    look.scheme = look.scheme_mode.resolve(look.scheme, hour);
    config
}

/// Write the lock screen as it would look now to stdout, as a PNG half the
/// size of a 1280x800 screen. Locks nothing. Settings shows this.
pub fn preview() -> Result<(), Box<dyn Error>> {
    const SCALE: f32 = 0.5;
    let config = config();
    let (_, user) = account().ok_or("no account for this user")?;
    let (time, date, _) = now(config.panel.clock_24h);
    let view = View {
        time: &time,
        date: &date,
        user: &user,
        typed: 0,
        note: &Note::None,
        caps_lock: false,
        shift: 0.0,
    };
    let look = Look::new(&config);
    let back = background(&look, 640, 400);
    let look = look.tinted(Tint::of(&back));
    let face = avatar((FACE * SCALE) as u32);
    let frame = render(
        &mut Painter::new(),
        &look,
        &back,
        face.as_ref(),
        SCALE,
        &view,
    );
    std::io::stdout().write_all(&frame.encode_png()?)?;
    Ok(())
}

/// A socket that has nothing (more) to read or no room to write is fine: the
/// loop comes back to it.
fn retry_later<T>(result: Result<T, WaylandError>) -> Result<(), WaylandError> {
    match result {
        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
        other => other.map(|_| ()),
    }
}

/// Go on in a child process. The parent exits with 0 once the child has
/// locked the screen, or with 1 when it died before that.
fn fork() -> Result<OwnedFd, Box<dyn Error>> {
    let mut ends = [0; 2];
    // SAFETY: `ends` holds two descriptors; the process has one thread, so
    // the child may go on normally after fork.
    unsafe {
        if libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let (read, write) = (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1]));
        match libc::fork() {
            -1 => Err(std::io::Error::last_os_error().into()),
            0 => {
                libc::setsid();
                Ok(write)
            }
            _ => {
                drop(write);
                let locked = std::fs::File::from(read).read(&mut [0; 1]).unwrap_or(0) == 1;
                std::process::exit(if locked { 0 } else { 1 });
            }
        }
    }
}

/// Login name and the name to show for the user of this process.
fn account() -> Option<(String, String)> {
    // SAFETY: single-threaded here; the strings are copied before anything
    // else can call getpwuid.
    unsafe {
        let entry = libc::getpwuid(libc::getuid());
        if entry.is_null() {
            return None;
        }
        let text = |p: *const libc::c_char| {
            if p.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };
        let login = text((*entry).pw_name);
        let gecos = text((*entry).pw_gecos);
        let full = gecos.split(',').next().unwrap_or_default().trim();
        let shown = if full.is_empty() { &login } else { full };
        Some((login.clone(), shown.to_owned()))
    }
}

/// The clock and date lines, and how long until the clock changes.
fn now(clock_24h: bool) -> (String, String, Duration) {
    // SAFETY: localtime_r and strftime write only into the given buffers.
    unsafe {
        let mut at: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_REALTIME, &mut at);
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&at.tv_sec, &mut tm);
        let time = if clock_24h {
            format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
        } else {
            format!("{}:{:02}", (tm.tm_hour + 11) % 12 + 1, tm.tm_min)
        };
        let mut buf = [0u8; 128];
        let n = libc::strftime(
            buf.as_mut_ptr().cast(),
            buf.len(),
            c"%A %e %B".as_ptr(),
            &tm,
        );
        let date = String::from_utf8_lossy(&buf[..n]).replace("  ", " ");
        let left = 60 - (tm.tm_sec as u64).min(59);
        (time, date, Duration::from_secs(left))
    }
}

impl App {
    fn add_screen(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let Some(lock) = &self.lock else { return };
        if self.screens.iter().any(|s| s.output == output) {
            return;
        }
        let surface = lock.create_lock_surface(self.compositor.create_surface(qh), &output, qh);
        let under = surface.wl_surface().clone();
        let above = || {
            let made = self.sub.create_subsurface(under.clone(), qh);
            // Clicks go to the surface below, where the places are counted from.
            if let Ok(nowhere) = sctk::compositor::Region::new(&self.compositor) {
                made.1.set_input_region(Some(nowhere.wl_region()));
            }
            made
        };
        // The later one is on top.
        let veil = self.ports.as_ref().map(|ports| {
            let (sub, veil) = above();
            let port = ports.get_viewport(&veil, qh, ());
            (sub, veil, port)
        });
        let (words, login) = (above(), above());
        let port = self
            .ports
            .as_ref()
            .map(|p| p.get_viewport(surface.wl_surface(), qh, ()));
        let scale = self
            .outputs
            .info(&output)
            .map_or(1, |i| i.scale_factor.max(1));
        self.screens.push(Screen {
            output,
            surface,
            veil,
            veiled: false,
            words,
            login,
            port,
            size: (0, 0),
            scale,
            art: None,
            pool: None,
            shown: Shown::Nothing,
            told: String::new(),
            layout: None,
        });
    }

    /// Load what takes long while the desktop is still there.
    fn prepare(&mut self) {
        self.painter = Some(Painter::new());
        for output in self.outputs.outputs() {
            let Some(info) = self.outputs.info(&output) else {
                continue;
            };
            let Some((w, h)) = info.logical_size.filter(|(w, h)| *w > 0 && *h > 0) else {
                continue;
            };
            let (size, scale) = ((w as u32, h as u32), info.scale_factor.max(1));
            self.ready_art.push(Art::new(&self.look, size, scale));
        }
    }

    /// Bring the login up. False when it was there.
    fn wake(&mut self) -> bool {
        self.used_at = Instant::now();
        if self.rise.to == 1.0 {
            return false;
        }
        self.aim(1.0);
        true
    }

    fn aim(&mut self, to: f32) {
        self.rise.to = to;
        if self.still {
            (self.rise.x, self.rise.v) = (to, 0.0);
        }
        self.dirty = true;
    }

    /// Nothing is typed and nothing going on.
    fn resting(&self) -> bool {
        self.password.is_empty() && self.note != Note::Checking && self.leaving.is_none()
    }

    /// Time until something changes without any input.
    fn next_change(&self) -> Duration {
        let mut wait = now(self.clock_24h).2;
        let at = Instant::now();
        if let Some(t) = self.erase_at {
            wait = wait.min(t.saturating_duration_since(at));
        }
        if self.refused_at.is_some() {
            wait = wait.min(POSE / 2);
        }
        if self.rise.moving() || self.leaving.is_some() {
            wait = wait.min(FRAME);
        } else if self.rise.to == 1.0 {
            wait = wait.min(REST.saturating_sub(self.used_at.elapsed()).max(FRAME));
        }
        wait
    }

    /// Whatever is due by the clock: the minute, a held Backspace, the shake.
    fn advance(&mut self) {
        let at = Instant::now();
        if self.erase_at.is_some_and(|t| t <= at) {
            self.password.pop();
            self.erase_at = Some(at + REPEAT_EVERY);
            self.dirty = true;
        }
        if let Some(t) = self.refused_at {
            self.dirty = true;
            if at.duration_since(t) >= POSE * SHAKE.len() as u32 {
                self.refused_at = None;
            }
        }
        if now(self.clock_24h).2 == Duration::from_secs(60) {
            self.dirty = true;
        }
        if self.rise.to == 1.0 && self.resting() && self.used_at.elapsed() >= REST {
            self.note = Note::None;
            self.aim(0.0);
        }
        // No frame was asked for, as on a screen that is off.
        let late = |t: Instant| t.elapsed() >= FRAME;
        self.dirty |= self.rise.moving() && self.rise.last.is_none_or(late);
        self.unlocked |= self.leaving.is_some_and(late);
    }

    fn submit(&mut self) {
        if self.note == Note::Checking {
            return;
        }
        // The entry never holds a NUL: control characters are not accepted.
        let Ok(password) = CString::new(self.password.bytes()) else {
            return;
        };
        self.password.clear();
        self.erase_at = None;
        self.note = Note::Checking;
        self.dirty = true;
        let pam = self.pam.clone();
        let tell = self.verdict.0.clone();
        let waker = self.waker.try_clone();
        std::thread::spawn(move || {
            let verdict = pam.check(&password);
            for b in &mut password.into_bytes() {
                // SAFETY: `b` is a valid reference; volatile so the wipe stays.
                unsafe { std::ptr::write_volatile(b, 0) };
            }
            let _ = tell.send(verdict);
            if let Ok(mut waker) = waker {
                let _ = waker.write_all(&[1]);
            }
        });
    }

    fn decide(&mut self, verdict: Verdict) {
        self.dirty = true;
        match verdict {
            Ok(()) => {
                // It goes from what it ends up as, not from the way there.
                (self.rise.x, self.rise.v, self.rise.to) = (1.0, 0.0, 1.0);
                self.leaving = Some(Instant::now());
            }
            Err(said) => {
                let why = said.unwrap_or_else(|| "Wrong password, try again".to_owned());
                self.note = Note::Refused(why);
                self.refused_at = (!self.still).then(Instant::now);
            }
        }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        if self.screens.iter().all(|s| s.size.0 == 0) {
            return;
        }
        let painter = self.painter.get_or_insert_with(Painter::new);
        let (time, date, _) = now(self.clock_24h);
        let pose = self.refused_at.map(|t| {
            let i = (t.elapsed().as_millis() / POSE.as_millis()) as usize;
            SHAKE.get(i).copied().unwrap_or(0.0)
        });
        if self.rise.moving() {
            let at = Instant::now();
            let last = self.rise.last.replace(at);
            let dt = last.map_or(1.0 / 60.0, |t| (at - t).as_secs_f32().min(0.05));
            self.rise.step(dt);
        }
        let moving = self.rise.moving();
        if !moving {
            self.rise.last = None;
        }
        let risen = self.rise.x;
        let view = View {
            time: &time,
            date: &date,
            user: &self.user,
            typed: self.password.chars(),
            note: &self.note,
            caps_lock: self.caps_lock,
            shift: pose.unwrap_or(0.0),
        };
        let told = format!("{time} {date}");
        for s in self.screens.iter_mut().filter(|s| s.size.0 > 0) {
            let art = s.art.get_or_insert_with(|| {
                let made = |a: &Art| (a.size, a.scale) == (s.size, s.scale);
                match self.ready_art.iter().position(made) {
                    Some(i) => self.ready_art.swap_remove(i),
                    None => Art::new(&self.look, s.size, s.scale),
                }
            });
            let k = s.scale as f32;
            let (w, h) = (art.back.width(), art.back.height());
            let pool = match &mut s.pool {
                Some(pool) => pool,
                empty => match SlotPool::new((w * h * 8) as usize, &self.shm) {
                    Ok(pool) => empty.insert(pool),
                    Err(e) => {
                        eprintln!("glaze-lock-ui: no memory for a frame: {e}");
                        continue;
                    }
                },
            };
            const SEEN: wl_shm::Format = wl_shm::Format::Argb8888;
            const SOLID: wl_shm::Format = wl_shm::Format::Xrgb8888;
            let logical = (s.size.0 as f32, s.size.1 as f32);
            if s.told != told {
                let mut words = Pixmap::new(w, h).expect("a size above 0");
                draw_clock(painter, &art.look, &mut words, k, &view);
                if show(pool, &s.words.1, &words, s.scale, SEEN) {
                    s.told.clone_from(&told);
                }
                s.layout = None;
            }
            let layout = *s.layout.get_or_insert_with(|| {
                let clock = clock_room(painter, &art.look, logical, &view);
                Layout::new(logical, &art.look, clock)
            });

            // The login rises to its place as it comes into sight.
            if risen > 0.0 {
                let face = art.face.as_ref();
                let own = login(painter, &art.look, face, layout.login.w, k, &view);
                // Whole pixels of the screen, and room below to rise from.
                let wide = own.width().next_multiple_of(s.scale as u32);
                let high = (own.height() + (RISE * k) as u32).next_multiple_of(s.scale as u32);
                let mut out = Pixmap::new(wide, high).expect("a size above 0");
                let paint = PixmapPaint {
                    opacity: risen.clamp(0.0, 1.0),
                    quality: FilterQuality::Bilinear,
                    ..Default::default()
                };
                let to = Transform::from_translate(0.0, (1.0 - risen).max(-0.4) * RISE * k);
                out.draw_pixmap(0, 0, own.as_ref(), &paint, to, None);
                let corner = |v: f32| (v - AROUND).round() as i32;
                s.login
                    .0
                    .set_position(corner(layout.login.x), corner(layout.login.y));
                show(pool, &s.login.1, &out, s.scale, SEEN);
            } else {
                s.login.1.attach(None, 0, 0);
                s.login.1.commit();
            }

            // On the way the blurred picture fades in over the sharp one. At
            // the end it takes its place.
            let wl = s.surface.wl_surface();
            let (width, height) = (s.size.0 as i32, s.size.1 as i32);
            let rest = if moving || risen <= 0.0 {
                Shown::Sharp
            } else {
                Shown::Soft
            };
            if let (true, Some((_, veil, port))) = (moving, &s.veil) {
                let mut soft = art.soft.at(risen);
                let seen = (risen * 1.8).clamp(0.0, 1.0);
                for v in soft.data_mut() {
                    *v = (f32::from(*v) * seen) as u8;
                }
                port.set_destination(width, height);
                s.veiled = show(pool, veil, &soft, 1, SEEN);
            }
            // While it covers everything, what is below can wait.
            if s.shown != rest && (!moving || s.shown == Shown::Nothing || risen < 0.9) {
                let done = match (&s.port, rest) {
                    (Some(port), Shown::Soft) => {
                        port.set_destination(width, height);
                        show(pool, wl, &art.soft.at(1.0), 1, SOLID)
                    }
                    (None, Shown::Soft) => {
                        let soft = art.soft.at(1.0);
                        let mut full = art.back.clone();
                        let (kx, ky) = (
                            w as f32 / soft.width() as f32,
                            h as f32 / soft.height() as f32,
                        );
                        let paint = PixmapPaint {
                            quality: FilterQuality::Bilinear,
                            ..Default::default()
                        };
                        let to = Transform::from_scale(kx, ky);
                        full.draw_pixmap(0, 0, soft.as_ref(), &paint, to, None);
                        show(pool, wl, &full, s.scale, SOLID)
                    }
                    _ => {
                        if let Some(port) = &s.port {
                            port.set_destination(width, height);
                        }
                        show(pool, wl, &art.back, s.scale, SOLID)
                    }
                };
                if done {
                    s.shown = rest;
                }
            }
            if let (false, true, Some((_, veil, _))) = (moving, s.veiled, &s.veil) {
                veil.attach(None, 0, 0);
                veil.commit();
                s.veiled = false;
            }
            if moving || self.leaving.is_some() {
                wl.frame(qh, wl.clone());
            }
            // The surfaces above wait for this one.
            wl.commit();
        }
    }
}

/// Put `picture` on `surface`. False when there was no memory for it.
fn show(
    pool: &mut SlotPool,
    surface: &WlSurface,
    picture: &Pixmap,
    scale: i32,
    format: wl_shm::Format,
) -> bool {
    let (w, h) = (picture.width() as i32, picture.height() as i32);
    let (buffer, canvas) = match pool.create_buffer(w, h, w * 4, format) {
        Ok(made) => made,
        Err(e) => {
            eprintln!("glaze-lock-ui: no buffer for a frame: {e}");
            return false;
        }
    };
    for (out, px) in canvas
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(picture.data().as_chunks::<4>().0)
    {
        *out = [px[2], px[1], px[0], px[3]];
    }
    surface.set_buffer_scale(scale);
    surface.damage_buffer(0, 0, w, h);
    let done = buffer.attach_to(surface).is_ok();
    if done {
        surface.commit();
    }
    done
}

impl SessionLockHandler for App {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        if let Some(ready) = self.ready.take() {
            let _ = std::fs::File::from(ready).write_all(&[1]);
        }
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.denied = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        let wl = surface.wl_surface();
        if let Some(s) = self
            .screens
            .iter_mut()
            .find(|s| s.surface.wl_surface() == wl)
        {
            if s.size != configure.new_size {
                s.size = configure.new_size;
                s.art = None;
                s.shown = Shown::Nothing;
                s.told.clear();
            }
            self.dirty = true;
        }
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
    ) {
        self.erase_at = None;
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.erase_at = None;
        if self.note == Note::Checking || self.leaving.is_some() {
            return;
        }
        // Shift alone is not a key, nor are the volume keys.
        let text = event.utf8.as_ref().is_some_and(|t| !t.is_empty());
        let woke = (text || self.rise.to == 1.0) && self.wake();
        match event.keysym {
            Keysym::Return | Keysym::KP_Enter if woke => return,
            Keysym::Return | Keysym::KP_Enter => return self.submit(),
            Keysym::Escape if woke => return,
            Keysym::Escape if self.password.is_empty() => self.aim(0.0),
            Keysym::Escape => self.password.clear(),
            Keysym::u | Keysym::U if self.ctrl => self.password.clear(),
            Keysym::BackSpace if self.ctrl => self.password.clear(),
            Keysym::BackSpace => {
                self.password.pop();
                self.erase_at = Some(Instant::now() + REPEAT_DELAY);
            }
            _ => {
                if self.ctrl || !event.utf8.is_some_and(|t| self.password.push(&t)) {
                    return;
                }
            }
        }
        self.note = Note::None;
        self.dirty = true;
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if event.keysym == Keysym::BackSpace {
            self.erase_at = None;
        }
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: u32,
    ) {
        self.ctrl = modifiers.ctrl;
        self.dirty |= self.caps_lock != modifiers.caps_lock;
        self.caps_lock = modifiers.caps_lock;
    }
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        conn: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    if let Some(pointer) = &self.pointer {
                        let _ = pointer.set_cursor(conn, CursorIcon::Default);
                    }
                }
                PointerEventKind::Press {
                    button: LEFT_BUTTON,
                    ..
                } => {
                    if self.wake() {
                        continue;
                    }
                    let mut screens = self.screens.iter();
                    let hit = screens
                        .find(|s| *s.surface.wl_surface() == event.surface)
                        .and_then(|s| s.layout)
                        .is_some_and(|l| l.button.contains(event.position.0, event.position.1));
                    // The button is there once something is typed.
                    if hit && !self.password.is_empty() {
                        self.submit();
                    }
                }
                _ => {}
            }
        }
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seats.get_keyboard(qh, &seat, None).ok();
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            let cursor = self.compositor.create_surface(qh);
            let shm = self.shm.wl_shm();
            self.pointer = self
                .seats
                .get_pointer_with_theme(qh, &seat, shm, cursor, ThemeSpec::default())
                .ok();
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Keyboard => {
                self.erase_at = None;
                if let Some(keyboard) = self.keyboard.take() {
                    keyboard.release();
                }
            }
            Capability::Pointer => self.pointer = None,
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        self.add_screen(qh, output);
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.screens.retain(|s| s.output != output);
    }
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &WlSurface,
        factor: i32,
    ) {
        let mut screens = self.screens.iter_mut();
        if let Some(s) = screens.find(|s| s.surface.wl_surface() == surface) {
            if s.scale != factor.max(1) {
                s.scale = factor.max(1);
                s.art = None;
                s.shown = Shown::Nothing;
                s.told.clear();
                self.dirty = true;
            }
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {
        self.dirty |= self.rise.moving();
        self.unlocked |= self.leaving.is_some();
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![OutputState, SeatState];
}

delegate_noop!(App: ignore WpViewporter);
delegate_noop!(App: ignore WpViewport);
sctk::delegate_compositor!(App);
sctk::delegate_output!(App);
sctk::delegate_seat!(App);
sctk::delegate_keyboard!(App);
sctk::delegate_pointer!(App);
sctk::delegate_session_lock!(App);
sctk::delegate_shm!(App);
sctk::delegate_subcompositor!(App);
sctk::delegate_registry!(App);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_arrives_whatever_the_frames_are() {
        for rate in [30.0, 60.0, 144.0] {
            let mut rise = Rise {
                x: 0.0,
                v: 0.0,
                to: 1.0,
                last: None,
            };
            let (mut most, mut time) = (0.0f32, 0.0);
            while rise.moving() {
                rise.step(1.0 / rate);
                most = most.max(rise.x);
                time += 1.0 / rate;
                assert!(time < 1.0, "{rate}");
            }
            assert!(most < 1.03 && time > 0.25, "{rate}: {most} {time}");
        }
    }
}

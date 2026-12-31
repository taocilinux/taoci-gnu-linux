//! The Glaze lock screen without its Wayland and PAM parts: the password
//! entry and the drawing. Portable, so both are tested on every host.
//!
//! At first there is only the picture with the clock. The login comes with
//! the first click or key, and the picture goes out of focus behind it.

mod clock;
mod colour;
mod login;
mod soft;

use std::path::{Path, PathBuf};

use glaze_common::config::{
    ColorScheme, GlazeConfig, LockAccent, LockBackground, LockClock, LockFormat, LockPosition,
};
use glaze_common::wallpaper::{self as wallpapers, Orientation};
use glaze_core_shell::draw::{self, Painter, Rgba};
use glaze_core_shell::wallpaper;
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

pub use clock::{clock_area, clock_lines, clock_room, draw_clock, piece, Bit, Line};
pub use colour::Tint;
use login::Paper;
pub use login::{draw_login, login, make_room, wanted, Layout, AROUND, FACE};
pub use soft::Soft;

const CANVAS: Rgba = Rgba::hex(0x1F1E1C, 255);
/// The clock and date: always light, the pictures behind them are dark or dimmed.
const ON_PICTURE: Rgba = Rgba::hex(0xF3EFE6, 255);
/// Laid over any picture but Glaze's own, so the clock reads even on white.
const SCRIM: Rgba = Rgba::hex(0x0E0B08, 140);

/// What the picture behind the lock screen is.
#[derive(Debug, Clone, PartialEq)]
enum Picture {
    /// The login theme's hills.
    Glaze,
    File(PathBuf),
    /// The desktop has no picture, only the plain canvas.
    Plain,
}

/// The user's choices from `[lock]` in `config.toml`, resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    picture: Picture,
    clock: LockClock,
    position: LockPosition,
    format: LockFormat,
    scheme: ColorScheme,
    /// The button's colours, unless they come from the picture.
    accent: Option<(Rgba, Rgba)>,
    paper: Paper,
    ink: Rgba,
    size: f32,
    clock_at: Option<[f64; 2]>,
    sheet_at: Option<[f64; 2]>,
    date: bool,
    text: String,
}

impl Default for Look {
    fn default() -> Self {
        Look::new(&GlazeConfig::default())
    }
}

impl Look {
    pub fn new(cfg: &GlazeConfig) -> Self {
        let lock = &cfg.lock;
        let picture = match lock.background {
            LockBackground::Glaze => Picture::Glaze,
            LockBackground::Custom => lock.wallpaper.clone().map_or(Picture::Glaze, Picture::File),
            LockBackground::Desktop => desktop_picture(cfg).map_or(Picture::Plain, Picture::File),
        };
        let accent = (!lock.match_picture).then(|| match lock.accent {
            LockAccent::Terracotta => (Rgba::hex(0xD97757, 255), Rgba::hex(0x1C1B19, 255)),
            LockAccent::Desktop => {
                let palette = glaze_common::config_check::load_tokens(cfg).0.palette;
                let solid = |c: glaze_design::Color| Rgba(c.r, c.g, c.b, 255);
                (solid(palette.accent), solid(palette.accent_text))
            }
        });
        Look {
            picture,
            clock: lock.clock,
            position: lock.position,
            format: lock.clock_format,
            scheme: lock.sheet,
            accent,
            paper: Paper::new(lock.sheet, Tint::default(), accent),
            ink: lock
                .clock_color
                .as_deref()
                .and_then(|hex| glaze_design::Color::from_hex(hex).ok())
                .map_or(ON_PICTURE, |c| Rgba(c.r, c.g, c.b, 255)),
            size: lock.clock_size as f32,
            clock_at: lock.clock_at,
            sheet_at: lock.sheet_at,
            date: lock.show_date,
            text: lock.text.trim().to_owned(),
        }
    }

    /// With the colours of the picture it is seen on.
    pub fn tinted(&self, tint: Tint) -> Look {
        Look {
            paper: Paper::new(self.scheme, tint, self.accent),
            ..self.clone()
        }
    }

    /// How the clock's block is written, to tell when it has to be again.
    pub fn lettering(&self) -> String {
        format!("{:?} {:?}", self.clock, self.ink)
    }

    /// The same for the login.
    pub fn papers(&self) -> String {
        format!("{:?}", self.paper)
    }

    /// The side the lines of the clock's block are flush with. One that was
    /// moved takes the side it was moved to.
    pub fn flush(&self) -> LockPosition {
        match self.clock_at {
            Some([x, _]) if x < 0.4 => LockPosition::Left,
            Some([x, _]) if x > 0.6 => LockPosition::Right,
            Some(_) => LockPosition::Center,
            None => self.position,
        }
    }

    /// Whether [`background`] draws the same for both.
    pub fn same_background(&self, other: &Look) -> bool {
        let turned = |l: &Look| l.position == LockPosition::Right;
        self.picture == other.picture && turned(self) == turned(other)
    }
}

/// The desktop's own picture. Glaze Core has one of its own.
fn desktop_picture(cfg: &GlazeConfig) -> Option<PathBuf> {
    if std::env::var("GLAZE_PROFILE").is_ok_and(|p| p == "core") {
        return wallpaper::find(cfg.desktop.wallpaper.as_deref());
    }
    wallpapers::resolve(
        cfg,
        cfg.appearance.scheme,
        Orientation::Landscape,
        &wallpapers::search_dirs(),
    )
}

const SERIF: [&str; 6] = [
    "Source Serif 4",
    "Noto Serif",
    "Liberation Serif",
    "DejaVu Serif",
    // On macOS.
    ".New York",
    "Times New Roman",
];
const SANS: [&str; 4] = ["Inter", "Noto Sans", "Cantarell", "DejaVu Sans"];

/// Longest password kept, in bytes (PAM's own limit is 512 with the NUL).
const MAX_PASSWORD: usize = 511;

/// The typed password. The buffer never reallocates and is wiped when it is
/// cleared or dropped.
pub struct Password(Vec<u8>);

impl Default for Password {
    fn default() -> Self {
        Password(Vec::with_capacity(MAX_PASSWORD))
    }
}

impl Password {
    /// Append typed text. Control characters and text that no longer fits are ignored.
    pub fn push(&mut self, text: &str) -> bool {
        if text.is_empty()
            || text.chars().any(char::is_control)
            || self.0.len() + text.len() > MAX_PASSWORD
        {
            return false;
        }
        self.0.extend_from_slice(text.as_bytes());
        true
    }

    /// Remove the last character.
    pub fn pop(&mut self) {
        while let Some(last) = self.0.last_mut() {
            let byte = std::mem::take(last);
            self.0.pop();
            // Stop after the first byte of the character.
            if byte & 0b1100_0000 != 0b1000_0000 {
                break;
            }
        }
    }

    pub fn clear(&mut self) {
        for b in self.0.iter_mut() {
            // SAFETY: `b` is a valid reference; volatile so the wipe is not optimised out.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        self.0.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn chars(&self) -> usize {
        self.0
            .iter()
            .filter(|b| **b & 0b1100_0000 != 0b1000_0000)
            .count()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.clear();
    }
}

/// How the last password went.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Note {
    #[default]
    None,
    Checking,
    /// The password was refused; the text says why.
    Refused(String),
}

/// Everything one frame shows.
pub struct View<'a> {
    pub time: &'a str,
    pub date: &'a str,
    pub user: &'a str,
    pub typed: usize,
    pub note: &'a Note,
    pub caps_lock: bool,
    /// Sideways offset of the field, for the refused-password shake.
    pub shift: f32,
}

/// Rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    /// The same size around `at`, a share of a `w` by `h` screen, but no
    /// part of it off the screen.
    fn around(self, at: [f64; 2], w: f32, h: f32) -> Area {
        Area {
            x: (at[0] as f32 * w - self.w / 2.0).clamp(0.0, (w - self.w).max(0.0)),
            y: (at[1] as f32 * h - self.h / 2.0).clamp(0.0, (h - self.h).max(0.0)),
            ..self
        }
    }

    pub fn contains(&self, x: f64, y: f64) -> bool {
        let (x, y) = (x as f32, y as f32);
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// Left and right edge of what everything is aligned to on a screen `w` wide.
pub fn column(w: f32) -> (f32, f32) {
    let margin = (w * 0.08).clamp(16.0, 160.0);
    (margin, w - margin)
}

/// Left edge of something `width` wide that stands on a side of `column`.
trait Place {
    fn place(self, column: (f32, f32), width: f32) -> f32;
}

impl Place for LockPosition {
    fn place(self, (left, right): (f32, f32), width: f32) -> f32 {
        match self {
            LockPosition::Left => left,
            LockPosition::Center => (left + right - width) / 2.0,
            LockPosition::Right => right - width,
        }
    }
}

/// The picture behind the lock screen. A file that can't be shown gives way
/// to the login screen's hills.
pub fn background(look: &Look, w: u32, h: u32) -> Pixmap {
    let mut out = draw::new_pixmap(w as i32, h as i32);
    let (fw, fh) = (w as f32, h as f32);
    draw::fill(&mut out, 0.0, 0.0, fw, fh, CANVAS);
    let hills = || {
        let mut pm = load_cover(&data_file("login/background.png")?, w, h)?;
        // The sun is on the right. It changes sides when the clock goes there.
        if look.position == LockPosition::Right {
            for row in pm.pixels_mut().chunks_exact_mut(w as usize) {
                row.reverse();
            }
        }
        Some(pm)
    };
    let own = match &look.picture {
        Picture::File(path) => load_cover(path, w, h),
        _ => None,
    };
    if let Some(pm) = own {
        draw::blit(&mut out, &pm, 0, 0);
        draw::fill(&mut out, 0.0, 0.0, fw, fh, SCRIM);
    } else if let Some(pm) = (look.picture != Picture::Plain).then(hills).flatten() {
        draw::blit(&mut out, &pm, 0, 0);
    }
    out
}

fn load_cover(path: &Path, w: u32, h: u32) -> Option<Pixmap> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => {}
        "svg" => return draw::svg_cover(&std::fs::read_to_string(path).ok()?, w, h),
        _ => return wallpaper::load_cover(path, w, h),
    }
    let src = Pixmap::load_png(path).ok()?;
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let k = (w as f32 / sw).max(h as f32 / sh);
    let (dx, dy) = ((w as f32 - sw * k) / 2.0, (h as f32 - sh * k) / 2.0);
    let mut out = Pixmap::new(w, h)?;
    let paint = PixmapPaint {
        quality: FilterQuality::Bicubic,
        ..Default::default()
    };
    out.draw_pixmap(
        0,
        0,
        src.as_ref(),
        &paint,
        Transform::from_scale(k, k).post_translate(dx, dy),
        None,
    );
    Some(out)
}

fn data_file(name: &str) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    roots.extend(std::env::var_os("GLAZE_DATA_DIR").map(PathBuf::from));
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(Path::new(&home).join(".local/share/glaze"));
    }
    roots.push("/usr/local/share/glaze".into());
    roots.push("/usr/share/glaze".into());
    roots
        .into_iter()
        .map(|r| r.join(name))
        .find(|p| p.is_file())
}

/// The login screen's avatar.
pub fn avatar(size: u32) -> Option<Pixmap> {
    draw::image_file(&data_file("login/avatar.svg")?, size)
}

/// The clock and the login over `back`, which is already `scale` times the
/// logical size.
pub fn render(
    painter: &mut Painter,
    look: &Look,
    back: &Pixmap,
    avatar: Option<&Pixmap>,
    scale: f32,
    view: &View,
) -> Pixmap {
    let mut pm = back.clone();
    draw_clock(painter, look, &mut pm, scale, view);
    draw_login(painter, look, &mut pm, avatar, scale, view);
    pm
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_edits_whole_characters_and_wipes() {
        let mut p = Password::default();
        assert!(p.push("a") && p.push("é") && p.push("漢"));
        assert_eq!(p.chars(), 3);
        p.pop();
        assert_eq!(p.bytes(), "aé".as_bytes());
        p.pop();
        assert_eq!(p.bytes(), b"a");
        assert!(!p.push("\r") && !p.push("") && !p.push("\u{15}"));
        let at = p.bytes().as_ptr();
        p.clear();
        assert!(p.is_empty());
        p.pop();
        // It never outgrows its first allocation.
        while p.push("x") {}
        assert_eq!(p.bytes().len(), MAX_PASSWORD);
        assert_eq!(p.bytes().as_ptr(), at);
    }

    const VIEW: View = View {
        time: "09:41",
        date: "Sunday 27 December",
        user: "Ari",
        typed: 0,
        note: &Note::None,
        caps_lock: false,
        shift: 0.0,
    };

    const FORMATS: [LockFormat; 4] = [
        LockFormat::Line,
        LockFormat::Wide,
        LockFormat::Tall,
        LockFormat::Stacked,
    ];

    fn on(a: &Area, (w, h): (f32, f32)) -> bool {
        a.x >= -12.0 && a.y >= 0.0 && a.x + a.w <= w + 12.0 && a.y + a.h <= h
    }

    fn apart(a: &Area, b: &Area) -> bool {
        a.x >= b.x + b.w || b.x >= a.x + a.w || a.y >= b.y + b.h || b.y >= a.y + a.h
    }

    /// Where the clock and the login are.
    fn places(p: &mut Painter, look: &Look, screen: (f32, f32)) -> (Option<Area>, Layout) {
        let clock = clock_area(&clock_lines(p, look, screen, &VIEW));
        let room = clock_room(p, look, screen, &VIEW);
        (clock, Layout::new(screen, look, room))
    }

    #[test]
    fn everything_fits_on_every_screen_in_every_format() {
        let mut p = Painter::new();
        for screen in [
            (1280.0, 800.0),
            (3840.0, 2160.0),
            (800.0, 480.0),
            (360.0, 720.0),
        ] {
            for position in [
                LockPosition::Left,
                LockPosition::Center,
                LockPosition::Right,
            ] {
                for format in FORMATS {
                    let look = Look {
                        position,
                        format,
                        ..Look::default()
                    };
                    let (clock, l) = places(&mut p, &look, screen);
                    let clock = clock.unwrap();
                    let what = format!("{screen:?} {position:?} {format:?} {clock:?} {l:?}");
                    assert!(on(&clock, screen), "{what}");
                    assert!(on(&l.field, screen) && l.login.y >= 0.0, "{what}");
                    assert!(apart(&clock, &l.login), "{what}");
                    let b = l.button;
                    assert!(l.field.contains(b.x.into(), b.y.into()));
                }
            }
        }
    }

    #[test]
    fn a_growing_clock_moves_the_login_and_a_small_one_gives_it_back() {
        let mut p = Painter::new();
        let screen = (1280.0, 800.0);
        let mut cfg = GlazeConfig::default();
        cfg.lock.sheet_at = Some([0.5, 0.42]);
        let own = wanted(screen, &Look::new(&cfg));
        cfg.lock.clock_size = 0.6;
        assert_eq!(places(&mut p, &Look::new(&cfg), screen).1.login, own);
        for format in [LockFormat::Tall, LockFormat::Stacked] {
            cfg.lock.clock_size = 1.4;
            cfg.lock.clock_format = format;
            let (clock, l) = places(&mut p, &Look::new(&cfg), screen);
            assert_ne!(l.login, own);
            assert!(apart(&clock.unwrap(), &l.login) && on(&l.login, screen));
        }
    }

    #[test]
    fn formats_are_shaped_like_their_names() {
        let mut p = Painter::new();
        let mut of = |format| {
            let look = Look {
                format,
                ..Look::default()
            };
            let lines = clock_lines(&mut p, &look, (1280.0, 800.0), &VIEW);
            let find = |bit| lines.iter().find(|l| l.bit == bit).map(|l| l.area);
            (find(Bit::Hours), find(Bit::Colon), find(Bit::Minutes))
        };
        let (line, _, _) = of(LockFormat::Line);
        let (tall, colon, minutes) = of(LockFormat::Tall);
        let (line, tall) = (line.unwrap(), tall.unwrap());
        assert!((tall.h / line.h - 2.0).abs() < 0.02 && (tall.w - line.w).abs() < 1.0);
        assert!(colon.unwrap().x > tall.x && minutes.unwrap().y == tall.y);
        let (hours, colon, minutes) = of(LockFormat::Stacked);
        assert_eq!(colon, None);
        let hours = hours.unwrap();
        assert!(minutes.unwrap().y > hours.y + hours.h);
    }

    #[test]
    fn tall_digits_are_as_tall_as_said_and_no_thicker() {
        let mut p = Painter::new();
        let look = Look {
            format: LockFormat::Tall,
            ..Look::default()
        };
        let lines = clock_lines(&mut p, &look, (1280.0, 800.0), &VIEW);
        let (pm, at) = piece(&mut p, &look, &lines[0], 1.0);
        let rows: Vec<bool> = pm
            .pixels()
            .chunks_exact(pm.width() as usize)
            .map(|r| r.iter().any(|p| p.alpha() > 127))
            .collect();
        let first = rows.iter().position(|r| *r).unwrap() as f32;
        let last = rows.iter().rposition(|r| *r).unwrap() as f32 + 1.0;
        let area = lines[0].area;
        assert!((at.y + first - area.y).abs() < 3.0, "{first} {area:?}");
        assert!(
            (last - first - area.h).abs() < 4.0,
            "{first} {last} {area:?}"
        );
    }

    #[test]
    fn a_frame_shows_the_note_and_the_dots() {
        let mut painter = Painter::new();
        let look = Look::default();
        let back = background(&look, 640, 480);
        let mut frame = |typed, note: Note| {
            let view = View {
                typed,
                note: &note,
                ..VIEW
            };
            render(&mut painter, &look, &back, None, 1.0, &view)
        };
        let empty = frame(0, Note::None);
        let typed = frame(3, Note::None);
        let refused = frame(0, Note::Refused("Wrong password".into()));
        assert_ne!(empty.data(), typed.data());
        assert_ne!(empty.data(), refused.data());
        assert_ne!(empty.data(), frame(0, Note::Checking).data());
    }

    #[test]
    fn the_login_reads_in_every_colour() {
        let on = |c: Rgba| glaze_design::Color::rgb(c.0, c.1, c.2);
        for hex in [0x3355CC, 0x8A4A30, 0x2E7D4F, 0xC0B020, 0x7A2E8A, 0x303030] {
            let mut pm = draw::new_pixmap(64, 40);
            draw::fill(&mut pm, 0.0, 0.0, 64.0, 40.0, Rgba::hex(hex, 255));
            for scheme in [ColorScheme::Dark, ColorScheme::Light] {
                let p = Paper::new(scheme, Tint::of(&pm), None);
                for (a, b) in [(p.text, p.field), (p.hint, p.field), (p.arrow, p.button)] {
                    let ratio = on(a).contrast_ratio(on(b));
                    assert!(ratio > 4.5, "{hex:06x} {scheme:?} {a:?} on {b:?}: {ratio}");
                }
            }
        }
    }

    #[test]
    fn choices_change_the_look_and_bad_ones_do_not_break_it() {
        let mut cfg = GlazeConfig::default();
        assert_ne!(Look::new(&cfg).picture, Picture::Glaze);
        cfg.lock.background = LockBackground::Glaze;
        assert_eq!(Look::new(&cfg).picture, Picture::Glaze);
        cfg.lock.background = LockBackground::Custom;
        // "Custom" without a file keeps the hills.
        assert_eq!(Look::new(&cfg).picture, Picture::Glaze);
        cfg.lock.wallpaper = Some("/nonexistent/photo.jpg".into());
        assert_eq!(background(&Look::new(&cfg), 64, 40).width(), 64);
        let before = Look::new(&cfg);
        assert_eq!(before.accent, None);
        cfg.lock.sheet = ColorScheme::Light;
        cfg.lock.match_picture = false;
        cfg.lock.accent = LockAccent::Desktop;
        cfg.appearance.accent = Some("#2A6FDB".into());
        let look = Look::new(&cfg);
        assert_ne!(look.paper.field, before.paper.field);
        assert_eq!(look.accent.unwrap().0, look.paper.button);
    }

    #[test]
    fn what_was_moved_stays_on_the_screen() {
        let mut p = Painter::new();
        let mut cfg = GlazeConfig::default();
        cfg.lock.text = "Back at noon".into();
        cfg.lock.clock_at = Some([0.5, 0.3]);
        cfg.lock.sheet_at = Some([0.5, 0.8]);
        let (clock, l) = places(&mut p, &Look::new(&cfg), (1280.0, 800.0));
        let clock = clock.unwrap();
        assert!((clock.y + clock.h / 2.0 - 240.0).abs() < 1.0, "{clock:?}");
        assert_eq!(l.login.x + l.login.w / 2.0, 640.0);
        for at in [[0.0, 0.0], [1.0, 1.0]] {
            cfg.lock.sheet_at = Some(at);
            for screen in [(1280.0, 800.0), (360.0, 720.0)] {
                assert!(on(
                    &places(&mut p, &Look::new(&cfg), screen).1.login,
                    screen
                ));
            }
        }
        cfg.lock.clock = LockClock::Hidden;
        assert_eq!(places(&mut p, &Look::new(&cfg), (1280.0, 800.0)).0, None);
    }
}

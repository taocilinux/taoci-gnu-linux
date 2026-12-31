//! The clock with the date and the user's own text: how it is set in each of
//! its formats, and its digits.

use std::cell::RefCell;

use glaze_common::config::{LockClock, LockFormat, LockPosition};
use glaze_core_shell::draw::{self, Painter, Rgba};
use tiny_skia::{Pixmap, PremultipliedColorU8};

use crate::{Area, Look, Place, View, SANS, SERIF};

/// What a piece of the clock's block says. Each is drawn by itself, so that
/// they can go their own ways when the format changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bit {
    Hours,
    Colon,
    Minutes,
    Date,
    Text,
}

impl Bit {
    pub fn is_time(self) -> bool {
        !matches!(self, Bit::Date | Bit::Text)
    }
}

/// One piece of the block, in logical pixels.
#[derive(Debug, Clone, PartialEq)]
pub struct Line<'a> {
    pub bit: Bit,
    pub text: &'a str,
    /// Digits fill it from top to bottom, words have the space of a line.
    pub area: Area,
    size: f32,
    /// How much taller than written the digits are.
    stretch: f32,
}

/// Where the ink of a digit is in its line, as shares of the font size.
#[derive(Debug, Clone, Copy)]
struct Ink {
    top: f32,
    height: f32,
    /// Thickness of a level stroke.
    bar: f32,
}

impl Ink {
    fn of(painter: &mut Painter, text: &str) -> Ink {
        const SIZE: f32 = 200.0;
        let w = painter.width(text, SIZE);
        let mut pm = draw::new_pixmap(w as i32 + 40, Painter::line_height(SIZE) as i32 + 40);
        painter.text(&mut pm, text, 20.0, 0.0, SIZE, Rgba(0, 0, 0, 255), None);
        let wide = pm.width() as usize;
        let seen = |p: &PremultipliedColorU8| p.alpha() > 127;
        let mut rows = pm.pixels().chunks_exact(wide).enumerate();
        let top = rows.find(|(_, r)| r.iter().any(seen)).map_or(0, |r| r.0);
        let last = rows.rfind(|(_, r)| r.iter().any(seen));
        let height = last.map_or(0, |r| r.0 + 1 - top);
        // The top of a round digit, right in the middle of it.
        let middle = 20 + (w / 2.0) as usize;
        let column = pm.pixels().iter().skip(middle).step_by(wide);
        let bar = column.skip_while(|p| !seen(p)).take_while(|p| seen(p));
        Ink {
            top: top as f32 / SIZE,
            height: height as f32 / SIZE,
            bar: bar.count() as f32 / SIZE,
        }
    }

    /// How much larger digits are written that end up `stretch` as tall. The
    /// rest is lost when their level strokes are thinned.
    fn written(&self, stretch: f32) -> f32 {
        (self.height * stretch - self.bar) / (self.height - self.bar).max(0.01)
    }
}

thread_local! {
    /// Measured once for each font.
    static INKS: RefCell<Vec<(bool, String, Ink)>> = const { RefCell::new(Vec::new()) };
}

/// The ink of `text` in the font of the clock, which `painter` is set to.
fn ink(painter: &mut Painter, look: &Look, text: &str) -> Ink {
    let sans = look.clock == LockClock::Sans;
    let known = INKS.with_borrow(|all| {
        let mut all = all.iter();
        all.find(|(s, t, _)| *s == sans && t == text).map(|i| i.2)
    });
    known.unwrap_or_else(|| {
        let ink = Ink::of(painter, text);
        INKS.with_borrow_mut(|all| all.push((sans, text.to_owned(), ink)));
        ink
    })
}

/// Size of the digits for a screen of `w` by `h`: what suits it times the
/// user's choice, as far as it fits.
fn digits(look: &Look, (w, h): (f32, f32), column: f32) -> f32 {
    // About how wide and high the block is, in sizes of the clock.
    let (wide, high) = match look.format {
        LockFormat::Line => (2.9, 1.6),
        LockFormat::Wide => (5.2, 1.0),
        LockFormat::Tall => (2.9, 2.2),
        LockFormat::Stacked => (1.7, 3.0),
    };
    ((h.min(w * 1.2) * 0.18).clamp(40.0, 200.0) * look.size)
        .min(column / wide)
        .min(h * 0.72 / high)
}

/// The pieces of the clock's block that show on a screen of `w` by `h`.
pub fn clock_lines<'a>(
    painter: &mut Painter,
    look: &'a Look,
    (w, h): (f32, f32),
    view: &View<'a>,
) -> Vec<Line<'a>> {
    if look.clock == LockClock::Hidden {
        return Vec::new();
    }
    painter.use_family(match look.clock {
        LockClock::Sans => &SANS,
        _ => &SERIF,
    });
    let column = crate::column(w);
    let room = column.1 - column.0;
    let size = digits(look, (w, h), room);
    let zero = ink(painter, look, "0");
    let colon = ink(painter, look, ":");
    let stretch = match look.format {
        LockFormat::Line | LockFormat::Wide => 1.0,
        LockFormat::Tall => 2.0,
        LockFormat::Stacked => 1.35,
    };
    let k = zero.written(stretch);
    let tall = |share: f32| share * size * k - zero.bar * size * (k - 1.0);
    let high = tall(zero.height);

    let (hours, minutes) = view.time.split_once(':').unwrap_or((view.time, ""));
    let stacked = look.format == LockFormat::Stacked;
    let mut lines: Vec<Line> = Vec::new();
    let (mut x, mut y) = (0.0, 0.0);
    for (bit, text) in [
        (Bit::Hours, hours),
        (Bit::Colon, ":"),
        (Bit::Minutes, minutes),
    ] {
        if text.is_empty() || (bit != Bit::Hours && minutes.is_empty()) {
            continue;
        }
        if stacked && bit == Bit::Colon {
            continue;
        }
        if stacked && bit == Bit::Minutes {
            y = high + size * 0.15;
            x = 0.0;
        }
        let own = if bit == Bit::Colon {
            tall(colon.height)
        } else {
            high
        };
        let area = Area {
            x,
            // A colon between digits stands in their middle.
            y: y + (high - own) / 2.0,
            w: painter.width(text, size),
            h: own,
        };
        x += area.w;
        lines.push(Line {
            bit,
            text,
            area,
            size,
            stretch: k,
        });
    }
    let bottom = y + high;
    let right = lines
        .iter()
        .map(|l| l.area.x + l.area.w)
        .fold(0.0, f32::max);

    let wide = look.format == LockFormat::Wide;
    let small = (size * if wide { 0.2 } else { 0.17 }).max(15.0);
    let line = Painter::line_height(small);
    let words: Vec<_> = [
        (Bit::Date, view.date, look.date),
        (Bit::Text, &look.text, !look.text.is_empty()),
    ]
    .into_iter()
    .filter(|(.., shows)| *shows)
    .collect();
    let (left, mut y) = match look.format {
        LockFormat::Wide => (
            right + size * 0.2,
            (bottom - words.len() as f32 * line) / 2.0,
        ),
        LockFormat::Line => (0.0, Painter::line_height(size) - zero.top * size),
        _ => (0.0, bottom + size * 0.14),
    };
    let room = (room - left).max(40.0);
    for (bit, text, _) in words {
        let area = Area {
            x: left,
            y,
            w: painter.width(text, small).min(room),
            h: line,
        };
        y += line;
        lines.push(Line {
            bit,
            text,
            area,
            size: small,
            stretch: 1.0,
        });
    }

    // Every row stands flush with the side the block is on.
    let flush = look.flush();
    let whole = lines
        .iter()
        .map(|l| l.area.x + l.area.w)
        .fold(0.0, f32::max);
    if !wide {
        for l in &mut lines {
            // Large digits carry visible space on their sides; pull them out to the date's edge.
            let bearing = if l.bit.is_time() { size * 0.05 } else { 0.0 };
            let row = match l.bit {
                _ if stacked => l.area.w,
                bit if bit.is_time() => right,
                _ => l.area.w,
            };
            l.area.x += match flush {
                LockPosition::Left => -bearing,
                LockPosition::Center => (whole - row) / 2.0,
                LockPosition::Right => whole - row + bearing,
            };
        }
    }
    if let Some(block) = clock_area(&lines) {
        let to = match look.clock_at {
            Some(at) => block.around(at, w, h),
            None => Area {
                x: flush.place(column, whole) + block.x,
                y: h * 0.14,
                ..block
            },
        };
        for l in &mut lines {
            l.area.x += to.x - block.x;
            l.area.y += to.y - block.y;
        }
    }
    lines
}

/// What all of the pieces cover together.
pub fn clock_area(lines: &[Line]) -> Option<Area> {
    lines.iter().map(|l| l.area).reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        Area {
            x,
            y,
            w: (a.x + a.w).max(b.x + b.w) - x,
            h: (a.y + a.h).max(b.y + b.h) - y,
        }
    })
}

/// The space the clock takes at any time of the day, so that what stands
/// beside it doesn't move with the minutes.
pub fn clock_room(
    painter: &mut Painter,
    look: &Look,
    screen: (f32, f32),
    view: &View,
) -> Option<Area> {
    let time = view.time.replace(|c: char| c.is_ascii_digit(), "0");
    let view = View {
        time: &time,
        ..*view
    };
    clock_area(&clock_lines(painter, look, screen, &view))
}

/// One piece as a picture of its own, `scale` times the logical size, and
/// what that covers.
pub fn piece(painter: &mut Painter, look: &Look, line: &Line, scale: f32) -> (Pixmap, Area) {
    // Digits reach out of their width a little.
    let pad = (line.size * 0.12).max(4.0);
    let whole = Area {
        x: line.area.x - pad,
        y: line.area.y - pad,
        w: line.area.w + 2.0 * pad,
        h: line.area.h + 2.0 * pad,
    };
    let (w, h) = ((whole.w * scale).ceil(), (whole.h * scale).ceil());
    let mut out = draw::new_pixmap(w as i32, h as i32);
    painter.use_family(match look.clock {
        LockClock::Sans => &SANS,
        _ => &SERIF,
    });
    let (size, at) = (line.size * scale, pad * scale);
    if !line.bit.is_time() {
        // Shaping at another scale can end up a hair wider than measured.
        let room = Some((line.area.w * 1.02 + 2.0) * scale);
        painter.text(&mut out, line.text, at, at, size, look.ink, room);
        return (out, whole);
    }
    let top = if line.bit == Bit::Colon {
        ink(painter, look, ":").top
    } else {
        ink(painter, look, "0").top
    };
    if line.stretch < 1.001 {
        painter.text(
            &mut out,
            line.text,
            at,
            at - top * size,
            size,
            look.ink,
            None,
        );
        return (out, whole);
    }
    // Written larger, pressed together sideways, and the level strokes, which
    // are too thick then, thinned to what they were.
    let k = line.stretch;
    let lost = ink(painter, look, "0").bar * size * (k - 1.0);
    let mut big = draw::new_pixmap((w * k).ceil() as i32, h as i32);
    painter.text(
        &mut big,
        line.text,
        at * k,
        at - lost / 2.0 - top * size * k,
        size * k,
        Rgba(255, 255, 255, 255),
        None,
    );
    let (w, h) = (out.width() as usize, out.height() as usize);
    let wide = big.width() as usize;
    let mut thin = vec![0u8; w * h];
    for (row, to) in big
        .pixels()
        .chunks_exact(wide)
        .zip(thin.chunks_exact_mut(w))
    {
        for (x, to) in to.iter_mut().enumerate() {
            let (from, end) = (x as f32 * k, (x + 1) as f32 * k);
            let mut sum = 0.0;
            let first = from as usize;
            let pixels = &row[first.min(wide)..(end.ceil() as usize).min(wide)];
            for (i, pixel) in pixels.iter().enumerate() {
                let at = (first + i) as f32;
                let part = (end.min(at + 1.0) - from.max(at)).max(0.0);
                sum += f32::from(pixel.alpha()) * part;
            }
            *to = (sum / k + 0.5) as u8;
        }
    }
    let reach = lost.round() as usize;
    let (above, below) = (reach / 2, reach - reach / 2);
    let Rgba(r, g, b, _) = look.ink;
    let pixels = out.pixels_mut();
    for y in 0..h {
        for x in 0..w {
            let rows = y.saturating_sub(above)..=(y + below).min(h - 1);
            let a = rows.map(|y| thin[y * w + x]).min().unwrap_or(0);
            let part = |v: u8| (u32::from(v) * u32::from(a) / 255) as u8;
            if let Some(c) = PremultipliedColorU8::from_rgba(part(r), part(g), part(b), a) {
                pixels[y * w + x] = c;
            }
        }
    }
    (out, whole)
}

/// The time, the date and the user's own text.
pub fn draw_clock(painter: &mut Painter, look: &Look, pm: &mut Pixmap, scale: f32, view: &View) {
    let screen = (pm.width() as f32 / scale, pm.height() as f32 / scale);
    for line in clock_lines(painter, look, screen, view) {
        let (picture, at) = piece(painter, look, &line, scale);
        let (x, y) = ((at.x * scale).round(), (at.y * scale).round());
        draw::blit(pm, &picture, x as i32, y as i32);
    }
}

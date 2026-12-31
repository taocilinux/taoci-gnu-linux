//! The login: the user's picture, the name and the password field, one below
//! the other.

use glaze_common::config::{ColorScheme, LockPosition};
use glaze_core_shell::draw::{self, Painter, Rgba};
use tiny_skia::Pixmap;

use crate::{column, Area, Look, Note, Place, View, ON_PICTURE, SANS};

const WIDTH: f32 = 280.0;
const HEIGHT: f32 = 164.0;
/// The user's picture.
pub const FACE: f32 = 60.0;
const FIELD: (f32, f32) = (208.0, 32.0);
/// Kept free around the login's picture, for the shake.
pub const AROUND: f32 = 16.0;
/// Between the clock and the login.
const GAP: f32 = 24.0;

/// Colours of the login.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Paper {
    pub field: Rgba,
    pub edge: Rgba,
    pub text: Rgba,
    /// What to type, before anything is.
    pub hint: Rgba,
    /// Below the field, on the picture.
    pub note: Rgba,
    pub button: Rgba,
    pub arrow: Rgba,
}

impl Paper {
    /// From the picture, and `button` with what is on it from there as well
    /// unless it is given.
    pub fn new(scheme: ColorScheme, tint: crate::Tint, button: Option<(Rgba, Rgba)>) -> Paper {
        let see = |c: Rgba, a: u8| Rgba(c.0, c.1, c.2, a);
        let note = tint.shade(0.87, 0.06);
        match scheme {
            ColorScheme::Dark => {
                let (button, arrow) =
                    button.unwrap_or((tint.shade(0.84, 0.11), tint.shade(0.22, 0.04)));
                Paper {
                    field: see(tint.shade(0.27, 0.045), 200),
                    edge: see(tint.shade(0.86, 0.05), 46),
                    text: tint.shade(0.97, 0.01),
                    hint: tint.shade(0.8, 0.05),
                    note,
                    button,
                    arrow,
                }
            }
            ColorScheme::Light => {
                let (button, arrow) =
                    button.unwrap_or((tint.shade(0.46, 0.12), tint.shade(0.98, 0.01)));
                Paper {
                    field: see(tint.shade(0.95, 0.025), 228),
                    edge: see(tint.shade(1.0, 0.0), 90),
                    text: tint.shade(0.24, 0.03),
                    hint: tint.shade(0.45, 0.05),
                    note,
                    button,
                    arrow,
                }
            }
        }
    }
}

/// Where the login goes on a screen, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub login: Area,
    pub field: Area,
    pub button: Area,
}

impl Layout {
    /// At the bottom, or where it was moved to, and out of the way of `clock`.
    pub fn new((w, h): (f32, f32), look: &Look, clock: Option<Area>) -> Self {
        Layout::at(make_room(wanted((w, h), look), clock, (w, h)))
    }

    fn at(login: Area) -> Self {
        let field = Area {
            x: login.x + (login.w - FIELD.0) / 2.0,
            y: login.y + FACE + 36.0,
            w: FIELD.0,
            h: FIELD.1,
        };
        let inset = 4.0;
        let round = field.h - 2.0 * inset;
        let button = Area {
            x: field.x + field.w - inset - round,
            y: field.y + inset,
            w: round,
            h: round,
        };
        Layout {
            login,
            field,
            button,
        }
    }
}

/// Where the user has the login.
pub fn wanted((w, h): (f32, f32), look: &Look) -> Area {
    let (left, right) = column(w);
    let size = Area {
        x: 0.0,
        y: 0.0,
        w: WIDTH.min(right - left),
        h: HEIGHT,
    };
    match look.sheet_at {
        Some(at) => size.around(at, w, h),
        None => {
            // What it shows is narrower than it is, and stands at the edge.
            let slack = match look.position {
                LockPosition::Left => -(size.w - FIELD.0) / 2.0,
                LockPosition::Center => 0.0,
                LockPosition::Right => (size.w - FIELD.0) / 2.0,
            };
            Area {
                x: look.position.place((left, right), size.w) + slack,
                y: (h * 0.95 - size.h).max(0.0),
                ..size
            }
        }
    }
}

/// The place nearest to `login` that the clock leaves free.
pub fn make_room(login: Area, clock: Option<Area>, (w, h): (f32, f32)) -> Area {
    let Some(c) = clock else { return login };
    let hits = |a: &Area| {
        a.x < c.x + c.w + GAP
            && c.x - GAP < a.x + a.w
            && a.y < c.y + c.h + GAP
            && c.y - GAP < a.y + a.h
    };
    if !hits(&login) {
        return login;
    }
    let to = |x, y| Area { x, y, ..login };
    let far = |a: &Area| (a.x - login.x).hypot(a.y - login.y);
    [
        to(login.x, c.y + c.h + GAP),
        to(login.x, c.y - GAP - login.h),
        to(c.x + c.w + GAP, login.y),
        to(c.x - GAP - login.w, login.y),
    ]
    .into_iter()
    .filter(|a| a.x >= 0.0 && a.y >= 0.0 && a.x + a.w <= w && a.y + a.h <= h)
    .min_by(|a, b| far(a).total_cmp(&far(b)))
    // No room at all: over the clock rather than off the screen.
    .unwrap_or(login)
}

/// The login on a picture of its own, [`AROUND`] more on every side.
pub fn login(
    painter: &mut Painter,
    look: &Look,
    avatar: Option<&Pixmap>,
    width: f32,
    scale: f32,
    view: &View,
) -> Pixmap {
    let k = scale;
    let l = Layout::at(Area {
        x: AROUND,
        y: AROUND,
        w: width,
        h: HEIGHT,
    });
    let all = |v: f32| ((v + 2.0 * AROUND) * k).ceil() as i32;
    let mut out = draw::new_pixmap(all(width), all(HEIGHT));
    let pm = &mut out;
    let paper = &look.paper;
    painter.use_family(&SANS);
    let dx = view.shift;
    let middle = l.login.x + l.login.w / 2.0;
    let pill = |pm: &mut Pixmap, a: Area, grow: f32, c: Rgba| {
        let (w, h) = (a.w + 2.0 * grow, a.h + 2.0 * grow);
        draw::round_fill(
            pm,
            (a.x + dx - grow) * k,
            (a.y - grow) * k,
            w * k,
            h * k,
            h / 2.0 * k,
            c,
        );
    };
    if let Some(a) = avatar {
        let x = (middle * k - a.width() as f32 / 2.0).round();
        draw::blit(pm, a, x as i32, (l.login.y * k).round() as i32);
    }
    let mut centred = |pm: &mut Pixmap, text: &str, y: f32, size: f32, c: Rgba, dx: f32| {
        let room = l.login.w * k;
        let w = painter.width(text, size * k).min(room);
        let x = (middle + dx) * k - w / 2.0;
        painter.text(pm, text, x, y * k, size * k, c, Some(w * 1.02 + 2.0));
    };
    centred(pm, view.user, l.login.y + FACE + 7.0, 16.0, ON_PICTURE, 0.0);

    let f = l.field;
    pill(pm, f, 0.0, paper.edge);
    pill(pm, f, -1.0, paper.field);
    let busy = *view.note == Note::Checking;
    if view.typed == 0 {
        let hint = if busy {
            "Checking…"
        } else {
            "Enter Password"
        };
        centred(pm, hint, f.y + 7.5, 13.0, paper.hint, dx);
    } else {
        // Dots stop at the button, so a long password still shows as full.
        let (start, step) = (f.x + 14.0, 11.0);
        let fit = ((l.button.x - 8.0 - start) / step).max(1.0) as usize;
        for i in 0..view.typed.min(fit) {
            let dot = Area {
                x: start + i as f32 * step,
                y: f.y + f.h / 2.0 - 3.5,
                w: 7.0,
                h: 7.0,
            };
            pill(pm, dot, 0.0, paper.text);
        }
        let b = l.button;
        pill(pm, b, 0.0, paper.button);
        arrow(pm, b, dx, k, paper.arrow);
    }
    let (note, colour) = match view.note {
        Note::Refused(why) => (why.as_str(), ON_PICTURE),
        _ if view.caps_lock => ("Caps Lock is on", paper.note),
        _ => return out,
    };
    centred(pm, note, f.y + f.h + 9.0, 13.0, colour, 0.0);
    out
}

fn arrow(pm: &mut Pixmap, b: Area, dx: f32, k: f32, c: Rgba) {
    use tiny_skia::{LineCap, LineJoin, Paint, PathBuilder, Stroke, Transform};
    let (x, y) = ((b.x + b.w / 2.0 + dx) * k, (b.y + b.h / 2.0) * k);
    let mut path = PathBuilder::new();
    path.move_to(x - 4.6 * k, y);
    path.line_to(x + 4.6 * k, y);
    path.move_to(x + 0.8 * k, y - 3.9 * k);
    path.line_to(x + 4.7 * k, y);
    path.line_to(x + 0.8 * k, y + 3.9 * k);
    let mut paint = Paint::default();
    paint.set_color_rgba8(c.0, c.1, c.2, c.3);
    let pen = Stroke {
        width: 1.7 * k,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    if let Some(path) = path.finish() {
        pm.stroke_path(&path, &paint, &pen, Transform::identity(), None);
    }
}

/// The login on its screen.
pub fn draw_login(
    painter: &mut Painter,
    look: &Look,
    pm: &mut Pixmap,
    avatar: Option<&Pixmap>,
    scale: f32,
    view: &View,
) {
    let screen = (pm.width() as f32 / scale, pm.height() as f32 / scale);
    let clock = crate::clock_room(painter, look, screen, view);
    let at = Layout::new(screen, look, clock).login;
    let picture = login(painter, look, avatar, at.w, scale, view);
    let place = |v: f32| ((v - AROUND) * scale).round() as i32;
    draw::blit(pm, &picture, place(at.x), place(at.y));
}

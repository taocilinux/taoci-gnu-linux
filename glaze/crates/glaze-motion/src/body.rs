//! One window: everything that moves it, and the outline that comes out.

use glaze_design::motion::Spring;
use sysanim::{Anim, Gel, Motion, Spring as Soft};

use crate::jelly::Jelly;
use crate::motion::{carry, rest, Kind, Params, DONE};
use crate::shape::{self, Rows};

/// Soft enough to see, too calm to bounce.
const ICON: Soft = Soft::new(0.34, 0.8);
/// Heavy enough to be put down, with a small give at the end.
const LAND: Soft = Soft::new(0.62, 0.72);
const FOCUS: Soft = Soft::new(0.40, 1.0);
const LIFT: Soft = Soft::new(0.30, 0.70);
/// Seconds in which a click gets most of its pull on a window.
const PULL: f64 = 0.045;
/// Half the width of the neck a window is poured through.
pub const NECK: f64 = 10.0;

/// Middle of a window's taskbar button, and half the width of the neck.
pub type Button = (f64, f64, f64);

/// Something put down after unlocking, 1 when it is in place.
pub fn landed() -> Anim {
    Anim::at(1.0).with(LAND).eps(0.0005)
}

/// Tell astraOS's engine how lively it is. Every frame starts with this.
pub fn engine(p: &Params) {
    sysanim::set_speed(p.speed as f32);
    sysanim::set_reduce_motion(p.core || p.reduced);
    // Lively is the softness astraOS ships with.
    sysanim::set_soft((p.bounce / 0.9) as f32);
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn on(yes: bool) -> f32 {
    f32::from(u8::from(yes))
}

/// A title bar in someone's hand.
#[derive(Debug, Clone, Copy)]
pub struct Held {
    /// Where the window should be, at the size it has when it floats.
    pub to: shape::Rect,
    /// At which share of its width it is held.
    pub share: f64,
    /// Speed of the pointer, in pixels a second.
    pub speed: [f32; 2],
}

pub struct Body {
    /// x, y, w, h on the desktop.
    pub rect: [Spring; 4],
    pub shown: Spring,
    pub minimized: Spring,
    /// Where it is pulled to right now. It gets to the goal in a few frames, so
    /// a click on the way never tugs at it.
    pub pulled: f64,
    /// How it swings on its way.
    pub jelly: Jelly,
    pub is_minimized: bool,
    pub closing: bool,
    /// Against the edges of the screen, and not floating.
    pub docked: bool,
    /// Where it was started from, while it opens.
    pub origin: Option<(f64, f64)>,
    /// How far the bottom trails behind a drag.
    pub lean: Motion<2>,
    /// Pushed by a window that moved next to it.
    pub gel: Gel,
    /// Put down after unlocking, 1 when it is in place.
    pub land: Anim,
    /// How much its taskbar icon is stretched, as a share.
    pub icon: Anim,
    /// 1 while it floats, 0 against the edges of the screen.
    pub float: Anim,
    /// 1 with the focus, 0 without.
    pub focus: Anim,
    /// 1 while it is held by the title bar.
    pub lift: Anim,
}

impl Body {
    /// In its place, and nothing moves.
    pub fn new(rect: shape::Rect) -> Self {
        Body {
            rect: rect.map(rest),
            shown: rest(DONE),
            minimized: rest(0.0),
            pulled: 0.0,
            jelly: Jelly::default(),
            is_minimized: false,
            closing: false,
            docked: false,
            origin: None,
            lean: Motion::new([0.0; 2]).with(Gel::FREE).eps(0.05),
            gel: Gel::default(),
            land: landed(),
            icon: Anim::at(0.0).with(ICON).eps(0.0005),
            float: Anim::at(1.0).with(FOCUS),
            focus: Anim::at(1.0).with(FOCUS),
            lift: Anim::at(0.0).with(LIFT),
        }
    }

    /// Opening, out of `origin` or else where it is.
    pub fn open(p: &Params, rect: shape::Rect, origin: Option<(f64, f64)>) -> Self {
        let mut body = Body {
            shown: rest(0.0),
            origin,
            ..Body::new(rect)
        };
        p.aim(&mut body.shown, Kind::WindowOpen, DONE);
        body
    }

    pub fn close(&mut self, p: &Params) {
        self.closing = true;
        self.origin = None;
        p.aim(&mut self.shown, Kind::WindowClose, 0.0);
    }

    /// Closed and gone.
    pub fn closed(&self) -> bool {
        self.closing && self.shown.is_settled()
    }

    /// Send it to a new place. `docked` is one against the screen edges.
    pub fn go(&mut self, p: &Params, to: shape::Rect, docked: bool) {
        self.docked = docked;
        let kind = if self.rect.iter().any(|s| !s.is_settled()) {
            Kind::Back
        } else if docked {
            Kind::Edge
        } else {
            Kind::Move
        };
        for (s, to) in self.rect.iter_mut().zip(to) {
            p.aim(s, kind, to);
        }
    }

    /// Put it somewhere at once.
    pub fn put(&mut self, at: shape::Rect) {
        self.rect = at.map(rest);
    }

    /// It belongs at `to`. One that lies still is there at once, one on its way
    /// keeps moving.
    pub fn settle(&mut self, p: &Params, to: shape::Rect, docked: bool) {
        if self.rect.iter().all(Spring::is_settled) {
            self.put(to);
        } else if self.goal() != to {
            self.go(p, to, docked);
        }
        self.docked = docked;
    }

    /// Taken by the title bar. It gets the size it has when it floats.
    pub fn grab(&mut self, p: &Params, size: [f64; 2]) {
        self.docked = false;
        for (s, to) in self.rect[2..].iter_mut().zip(size) {
            if s.target != to {
                p.aim(s, Kind::Move, to);
            }
        }
    }

    /// Keep it under the pointer, which has it at `share` of its width. It is
    /// meant to be at `to`, but may not have that size yet.
    pub fn hold(&mut self, to: shape::Rect, share: f64) {
        self.rect[0] = rest(to[0] + share * (to[2] - self.rect[2].value));
        self.rect[1] = rest(to[1]);
    }

    /// Let go at the speed `v`, on its way to `to`.
    pub fn throw(&mut self, v: [f32; 2], to: shape::Rect) {
        for i in 0..2 {
            self.rect[i].velocity = carry(v[i].into(), to[i] - self.rect[i].value);
        }
    }

    pub fn minimize(&mut self, p: &Params, on: bool) {
        self.is_minimized = on;
        let (kind, to) = match (self.minimized.is_settled(), on) {
            (true, true) => (Kind::Minimize, DONE),
            (true, false) => (Kind::Restore, 0.0),
            // Clicked again on the way: it answers sooner.
            (false, _) => (Kind::Turn, if on { DONE } else { 0.0 }),
        };
        p.aim(&mut self.minimized, kind, to);
        if p.core || p.reduced {
            self.pulled = to;
        } else {
            self.minimized.target = self.pulled;
        }
    }

    /// Middle of the place it is on its way to.
    pub fn middle(&self) -> (f64, f64) {
        let [x, y, w, h] = self.goal();
        (x + w / 2.0, y + h / 2.0)
    }

    /// Pushed away from a window that moved, with its middle at `from`.
    pub fn nudge(&mut self, from: (f64, f64)) {
        let to = self.middle();
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let far = dx.hypot(dy).max(1.0);
        let share = 3.2 / (1.0 + far / 500.0);
        self.gel
            .push([(dx / far * share) as f32, (dy / far * share) as f32]);
    }

    pub fn now(&self) -> shape::Rect {
        [0, 1, 2, 3].map(|i| self.rect[i].value)
    }

    pub fn goal(&self) -> shape::Rect {
        [0, 1, 2, 3].map(|i| self.rect[i].target)
    }

    /// From 0, on the desktop, to 1, in the taskbar.
    pub fn gone(&self) -> f64 {
        self.minimized.value / DONE
    }

    pub fn springs(&mut self) -> impl Iterator<Item = &mut Spring> {
        self.rect
            .iter_mut()
            .chain([&mut self.shown, &mut self.minimized])
    }

    /// One frame, `dt` seconds after the last.
    pub fn advance(
        &mut self,
        dt: f64,
        p: &Params,
        button: Button,
        held: Option<Held>,
        front: bool,
    ) {
        self.springs().for_each(|s| s.step(dt));
        if let Some(h) = &held {
            self.hold(h.to, h.share);
        }
        self.tick(dt as f32, p, button, held.map(|h| h.speed), front);
    }

    /// Everything on top of the springs, which have to be stepped first. `held`
    /// is the speed of the pointer that drags it.
    pub fn tick(
        &mut self,
        dt: f32,
        p: &Params,
        button: Button,
        held: Option<[f32; 2]>,
        focused: bool,
    ) {
        if let Some(v) = held {
            let soft = sysanim::soft();
            let trail = |v: f32, most: f32| -most * soft * (v * 0.045 / most).tanh();
            self.lean
                .go_with([trail(v[0], 70.0), trail(v[1], 40.0)], Gel::HOLD);
        } else {
            self.lean.go_with([0.0; 2], Gel::FREE);
        }
        if !self.gel.still() || self.gel.0.moving {
            self.gel.free();
        }
        // Fuller while the window goes in or comes out.
        let opening = self.origin.is_some() && self.shown.value < 0.7 * DONE;
        let full = (0.45..0.93).contains(&self.gone()) || opening;
        self.icon.set(if full {
            0.11 * sysanim::soft().min(1.0)
        } else {
            0.0
        });
        self.lean.tick(dt);
        self.gel.tick(dt);
        self.icon.tick(dt);
        let goal = self.pull();
        if self.pulled != goal {
            let share = 1.0 - (-f64::from(dt) * p.speed / PULL).exp();
            self.pulled += (goal - self.pulled) * share;
            if (goal - self.pulled).abs() < 0.5 {
                self.pulled = goal;
            }
            self.minimized.target = self.pulled;
        }
        if held.is_some() || p.core || p.reduced {
            self.jelly.rest();
        } else {
            let way = shape::way(self.now(), button, self.gone());
            self.jelly.tick(&way, dt);
        }
        self.float.set(on(!self.docked));
        self.focus.set(on(focused));
        self.lift.set(on(held.is_some()));
        for a in [
            &mut self.land,
            &mut self.float,
            &mut self.focus,
            &mut self.lift,
        ] {
            a.tick(dt);
        }
    }

    fn pull(&self) -> f64 {
        if self.is_minimized {
            DONE
        } else {
            0.0
        }
    }

    /// Something still moves, so another frame is due.
    pub fn moving(&self) -> bool {
        self.bent()
            || [&self.icon, &self.focus, &self.float]
                .iter()
                .any(|a| a.moving)
    }

    /// It is not simply lying in its place.
    pub fn bent(&self) -> bool {
        self.rect
            .iter()
            .chain([&self.shown, &self.minimized])
            .any(|s| !s.is_settled())
            || self.pulled != self.pull()
            || self.lean.moving
            || self.jelly.moving
            || self.gel.0.moving
            || self.land.moving
            || self.lift.moving
            || self.lift.val() != 0.0
    }

    /// Its outline, how solid it is, and how near to the eye.
    pub fn pose(&self, p: &Params, button: Button) -> (Rows, f64, f64) {
        let (shown, gone) = (self.shown.value / DONE, self.gone());
        let land = f64::from(self.land.val());
        let (size, there) = if self.docked {
            shape::docking(land)
        } else {
            shape::landing(land, false)
        };
        if p.core {
            let solid = shown.clamp(0.0, 1.0) * (1.0 - gone.clamp(0.0, 1.0).powi(3));
            return (self.flat(shown, gone, button), there * solid, size);
        }
        // It stays solid until the icon has taken it in.
        let solid = (shown * 1.8).clamp(0.0, 1.0) * ((1.0 - gone) * 12.0).clamp(0.0, 1.0);
        let mut rows = self.soft(shown, gone, button);
        let lift = f64::from(self.lift.val());
        if lift != 0.0 {
            let [x, y, w, h] = self.now();
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            rows = shape::place(&rows, -cx, -cy, 1.0 + 0.008 * lift);
            rows = shape::place(&rows, cx, cy, 1.0);
        }
        (rows, there * solid, size)
    }

    /// On Core a window only fades, moves and shrinks.
    fn flat(&self, shown: f64, gone: f64, (tx, ty, _): Button) -> Rows {
        let [x, y, ww, wh] = self.now();
        let s = 1.0 - 0.88 * gone;
        let (cx, cy) = (x + ww / 2.0, y + wh / 2.0 + (1.0 - shown) * 10.0);
        let (cx, cy) = (cx + (tx - cx) * gone, cy + (ty - cy) * gone);
        shape::flat([cx - ww * s / 2.0, cy - wh * s / 2.0, ww * s, wh * s])
    }

    fn soft(&self, shown: f64, gone: f64, button: Button) -> Rows {
        let [mut x, mut y, mut ww, mut wh] = self.now();
        let of = |[dx, dy, w, h]: [f32; 4]| [dx, dy, w, h].map(f64::from);
        if self.gel.0.moving {
            let [dx, dy, gw, gh] = of(self.gel.shape(ww as f32, wh as f32));
            (x, y, ww, wh) = (x + dx, y + dy, gw, gh);
        }
        // Flying to a new place: longer the way it goes, thinner across.
        let v = [0, 1, 2, 3].map(|i| self.rect[i].velocity as f32);
        if v.iter().any(|v| v.abs() > 1.0) {
            let speed = [v[0] + v[2] / 2.0, v[1] + v[3] / 2.0];
            let [dx, dy, dw, dh] = of(sysanim::drop(speed, ww as f32, wh as f32, 70.0));
            (x, y, ww, wh) = (x + dx, y + dy, dw, dh);
        }
        if shown != 1.0 {
            // Out of the place it was started from, or shrinking where it is.
            let s = if self.origin.is_some() {
                0.08 + 0.92 * shown
            } else {
                0.86 + 0.14 * shown
            };
            let (mut cx, mut cy) = (x + ww / 2.0, y + wh / 2.0);
            if let Some((ox, oy)) = self.origin {
                (cx, cy) = (ox + (cx - ox) * shown, oy + (cy - oy) * shown);
            }
            (ww, wh) = (ww * s, wh * s);
            (x, y) = (cx - ww / 2.0, cy - wh / 2.0);
        }
        if gone > 0.0 || self.jelly.moving {
            let rows = shape::way([x, y, ww, wh], button, gone);
            self.jelly
                .swing(&rows, button.1, self.float.val().clamp(0.0, 1.0))
        } else if self.lean.moving {
            let [dx, dy] = self.lean.x.map(f64::from);
            shape::lean([x, y, ww, wh], dx, dy)
        } else {
            shape::flat([x, y, ww, wh])
        }
    }

    /// Its two soft shadows: a wide one for height and a tight one for contact.
    /// `rows` are in pixels, `k` of them to a point. Against the edges of the
    /// screen it has none.
    pub fn shades(&self, rows: &Rows, opacity: f64, k: f64) -> [(Rows, f64, f64); 2] {
        let here = 1.0 - self.gone().clamp(0.0, 1.0);
        let strong = opacity
            * (0.55 + 0.45 * f64::from(self.focus.val()))
            * f64::from(self.float.val().max(1.0 - self.land.val())).clamp(0.0, 1.0)
            * here;
        let up = k * here * (1.0 + 0.25 * f64::from(self.lift.val()));
        let low = |d: f64| shape::place(rows, 0.0, d * up, 1.0);
        [
            (low(16.0), 4.0 + 30.0 * up, strong * 0.46),
            (low(1.0), 1.0 + 2.5 * up, strong * 0.35),
        ]
    }

    /// Where it melts into its icon, for the shader. `bar` is the top edge of
    /// the taskbar in pixels, `k` of them to a point.
    pub fn sink(&self, bar: f64, k: f64) -> [f32; 4] {
        let warm = 0.15 * smooth((self.gone() - 0.55) / 0.35);
        [bar - 6.0 * k, bar + 20.0 * k, warm, 0.0].map(|v| v as f32)
    }

    /// On its way into the icon a window passes in front of the taskbar, unless
    /// it reaches below `bar`, the top edge of that.
    pub fn in_front(&self, bar: f64) -> bool {
        self.minimized.value > 1.0 && self.rect[1].value + self.rect[3].value <= bar + 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: shape::Rect = [520.0, 210.0, 560.0, 400.0];
    const BUTTON: Button = (468.0, 776.0, NECK);
    const DT: f64 = 1.0 / 120.0;

    fn step(b: &mut Body, p: &Params, held: Option<[f32; 2]>) {
        engine(p);
        b.springs().for_each(|s| s.step(DT));
        b.tick(DT as f32, p, BUTTON, held, true);
    }

    fn settle(b: &mut Body, p: &Params) {
        for _ in 0..600 {
            step(b, p, None);
        }
        assert!(!b.moving());
    }

    #[test]
    fn a_client_that_catches_up_does_not_cut_the_way_short() {
        let p = Params::default();
        let full = [0.0, 0.0, 1280.0, 760.0];
        let mut b = Body::new(WINDOW);
        b.settle(&p, full, true);
        assert_eq!(b.now(), full);

        let mut b = Body::new(WINDOW);
        b.go(&p, full, true);
        for _ in 0..4 {
            step(&mut b, &p, None);
        }
        let (at, speed) = (b.now(), b.rect[0].velocity);
        b.settle(&p, full, true);
        assert_eq!((b.now(), b.rect[0].velocity), (at, speed));
        // It took another size than it was asked for.
        let other = [0.0, 0.0, 1270.0, 750.0];
        b.settle(&p, other, true);
        assert_eq!((b.now(), b.rect[0].velocity), (at, speed));
        settle(&mut b, &p);
        assert_eq!(b.now(), other);
    }

    #[test]
    fn it_ends_flat_and_solid_in_its_place() {
        let p = Params::default();
        let mut b = Body::open(&p, WINDOW, Some((300.0, 780.0)));
        assert_eq!(b.pose(&p, BUTTON).1, 0.0);
        assert!(b.bent());
        settle(&mut b, &p);
        assert_eq!(b.pose(&p, BUTTON), (shape::flat(WINDOW), 1.0, 1.0));
        b.go(&p, [0.0, 0.0, 1280.0, 752.0], true);
        settle(&mut b, &p);
        assert_eq!(b.now(), [0.0, 0.0, 1280.0, 752.0]);
    }

    #[test]
    fn a_minimised_window_is_gone_and_comes_back() {
        let p = Params::default();
        let mut b = Body::new(WINDOW);
        b.minimize(&p, true);
        assert!(b.bent(), "it has to be drawn from the first frame on");
        settle(&mut b, &p);
        assert!(b.is_minimized && !b.bent() && b.pose(&p, BUTTON).1 == 0.0);
        b.minimize(&p, false);
        settle(&mut b, &p);
        assert_eq!(b.pose(&p, BUTTON).0, shape::flat(WINDOW));
    }

    #[test]
    fn a_held_window_stays_under_the_pointer_while_it_shrinks() {
        let p = Params::default();
        let mut b = Body::new([0.0, 0.0, 1280.0, 752.0]);
        let to = [340.0, 20.0, 560.0, 400.0];
        b.grab(&p, [to[2], to[3]]);
        for _ in 0..200 {
            step(&mut b, &p, Some([0.0; 2]));
            b.hold(to, 0.5);
            let [x, _, w, _] = b.now();
            assert!((x + w / 2.0 - 620.0).abs() < 1e-6);
        }
        assert_eq!(b.now(), to);
    }

    #[test]
    fn reduced_motion_is_there_at_once() {
        let p = Params {
            reduced: true,
            ..Params::default()
        };
        let mut b = Body::open(&p, WINDOW, None);
        assert!(!b.bent());
        b.go(&p, [0.0, 0.0, 640.0, 752.0], true);
        b.minimize(&p, true);
        assert!(!b.bent() && b.pose(&p, BUTTON).1 == 0.0);
        b.minimize(&p, false);
        b.close(&p);
        assert!(b.closed());
    }

    #[test]
    fn core_never_bends() {
        let p = Params {
            core: true,
            ..Params::default()
        };
        let mut b = Body::new(WINDOW);
        b.minimize(&p, true);
        for _ in 0..60 {
            step(&mut b, &p, None);
            let rows = b.pose(&p, BUTTON).0;
            assert!(rows
                .iter()
                .all(|r| r[0] == rows[0][0] && r[1] == rows[0][1]));
        }
    }
}

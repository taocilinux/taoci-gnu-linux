// SPDX-License-Identifier: GPL-3.0-or-later
//
// From astraOS, crates/sysanim/src/lib.rs, by the astraOS contributors.
// https://github.com/tnuproject/astraos
// commit eb8da8ba31bc8d1a206aae8d5d97dd7e49fca808
// Copied on 27 December 2026. Only this notice was added.

//! SysAnimEngine: every movement in astraOS comes from here. People know it as
//! "ASTRA Bubble Motion": that is what the settings and the site call it.
//!
//! There are no durations to choose. A value has a target, and a spring takes
//! it there: when the target changes on the way, the movement goes on from
//! where it is, with the speed it has. That is what makes the system feel
//! like one thing you touch and not like a series of films.
//!
//! The springs are solved exactly (no steps added up), so a frame that comes
//! late never makes anything shake or shoot away.
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// `response`: seconds of one swing; `damping`: 1 stops without going past,
/// less than 1 bounces.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spring { pub response: f32, pub damping: f32 }

impl Spring {
    pub const fn new(response: f32, damping: f32) -> Self { Spring { response, damping } }
    /// what follows the finger
    pub const TRACK: Spring = Spring::new(0.12, 1.0);
    /// small answers: a highlight, a tick
    pub const QUICK: Spring = Spring::new(0.22, 0.9);
    /// the usual one
    pub const SNAPPY: Spring = Spring::new(0.36, 0.8);
    /// things that arrive: windows, panels, icons
    pub const BOUNCY: Spring = Spring::new(0.46, 0.66);
    /// things that should make you smile
    pub const PLAYFUL: Spring = Spring::new(0.55, 0.5);
    /// colours, blurs, light: never past the goal
    pub const SMOOTH: Spring = Spring::new(0.4, 1.0);
    /// large surfaces
    pub const GENTLE: Spring = Spring::new(0.62, 0.86);

    pub fn named(n: &str) -> Option<Spring> {
        Some(match n { "track" => Self::TRACK, "quick" => Self::QUICK, "snappy" => Self::SNAPPY, "bouncy" => Self::BOUNCY, "playful" => Self::PLAYFUL, "smooth" => Self::SMOOTH, "gentle" => Self::GENTLE, _ => return None })
    }

    /// As soft as it was chosen. What stops without going past its goal always does.
    pub fn softened(self) -> Spring { if self.damping > 0.94 { return self; } Spring::new(self.response, (1.0 - (1.0 - self.damping) * soft()).clamp(self.damping.min(0.28), 1.0)) }

    /// Place and speed after `dt` seconds.
    pub fn step(self, x: f32, v: f32, to: f32, dt: f32) -> (f32, f32) {
        if self.response <= 0.0 { return (to, 0.0); }
        let w = std::f32::consts::TAU / self.response;
        let (y, z) = (x - to, self.damping);
        let e = (-z * w * dt).exp();
        if z < 0.999 {
            let wd = w * (1.0 - z * z).sqrt();
            let (s, c) = (wd * dt).sin_cos();
            (to + e * (y * c + (v + z * w * y) / wd * s), e * (v * c - (y * w * w + z * w * v) / wd * s))
        } else {
            let b = v + w * y;
            let e = (-w * dt).exp();
            (to + (y + b * dt) * e, (v - w * b * dt) * e)
        }
    }
}

/// How fast everything moves (developer option "slow animations"), and
/// whether things may fly about at all (accessibility: reduce motion).
static SPEED: AtomicU32 = AtomicU32::new(0x3f80_0000);
static CALM: AtomicU32 = AtomicU32::new(0);
pub fn set_speed(s: f32) { SPEED.store(s.clamp(0.05, 4.0).to_bits(), Relaxed); }
pub fn speed() -> f32 { f32::from_bits(SPEED.load(Relaxed)) }
pub fn set_reduce_motion(on: bool) { CALM.store(on as u32, Relaxed); }
pub fn reduce_motion() -> bool { CALM.load(Relaxed) != 0 }
/// How soft things are (setting "Softness"): 0 stiff, 1 as it is meant, more for
/// those who like to play.
static SOFT: AtomicU32 = AtomicU32::new(0x3f80_0000);
pub fn set_soft(s: f32) { SOFT.store(s.clamp(0.0, 1.5).to_bits(), Relaxed); }
pub fn soft() -> f32 { if reduce_motion() { 0.0 } else { f32::from_bits(SOFT.load(Relaxed)) } }

/// `N` numbers that move together: a place, a size, a colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion<const N: usize> { pub x: [f32; N], pub v: [f32; N], pub to: [f32; N], pub spring: Spring, wait: f32, eps: f32, pub moving: bool }

pub type Anim = Motion<1>;

impl<const N: usize> Motion<N> {
    pub fn new(at: [f32; N]) -> Self { Motion { x: at, v: [0.0; N], to: at, spring: Spring::SNAPPY, wait: 0.0, eps: 0.002, moving: false } }
    pub fn with(mut self, s: Spring) -> Self { self.spring = s; self }
    /// How near is near enough: 0.002 for a share, 0.05 for pixels.
    pub fn eps(mut self, e: f32) -> Self { self.eps = e; self }
    pub fn go(&mut self, to: [f32; N]) { if self.to != to { self.to = to; self.moving = true; } }
    pub fn go_with(&mut self, to: [f32; N], s: Spring) { if self.to != to { self.spring = s; self.go(to); } }
    pub fn later(&mut self, to: [f32; N], wait: f32) { self.go(to); self.wait = wait; }
    pub fn jump(&mut self, at: [f32; N]) { *self = Motion { x: at, v: [0.0; N], to: at, moving: false, wait: 0.0, ..*self }; }
    /// Move, without moving the goal's meaning: both shift (a list that scrolls).
    pub fn shift(&mut self, by: [f32; N]) { for i in 0..N { self.x[i] += by[i]; self.to[i] += by[i]; } }
    /// true: it still moves
    pub fn tick(&mut self, dt: f32) -> bool {
        if !self.moving { return false; }
        let mut dt = dt * speed();
        if self.wait > 0.0 { self.wait -= dt; if self.wait > 0.0 { return true; } dt = -self.wait; self.wait = 0.0; }
        let s = if reduce_motion() { Spring::new(self.spring.response.min(0.25), 1.0) } else { self.spring.softened() };
        let mut still = true;
        for i in 0..N {
            (self.x[i], self.v[i]) = s.step(self.x[i], self.v[i], self.to[i], dt);
            still &= (self.x[i] - self.to[i]).abs() < self.eps && self.v[i].abs() < self.eps * 12.0;
        }
        if still { self.x = self.to; self.v = [0.0; N]; self.moving = false; }
        true
    }
}
impl Motion<1> {
    pub fn at(x: f32) -> Self { Motion::new([x]) }
    pub fn val(&self) -> f32 { self.x[0] }
    pub fn goal(&self) -> f32 { self.to[0] }
    pub fn set(&mut self, to: f32) { self.go([to]) }
    pub fn set_with(&mut self, to: f32, s: Spring) { self.go_with([to], s) }
    pub fn snap(&mut self, x: f32) { self.jump([x]) }
    /// A push: the target stays, the thing swings.
    pub fn kick(&mut self, v: f32) { self.v[0] += v; self.moving = true; }
}

/// Something soft that is held. It leans to where the finger pulls it, gets
/// longer that way and thinner across it, and swings back when it is let go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gel(pub Motion<2>);
impl Default for Gel { fn default() -> Self { Gel(Motion::new([0.0; 2]).with(Spring::PLAYFUL).eps(0.03)) } }
impl Gel {
    pub const HOLD: Spring = Spring::new(0.2, 0.7);
    pub const FREE: Spring = Spring::new(0.52, 0.32);
    /// Pressed, and let go again.
    pub const DOWN: Spring = Spring::new(0.24, 0.6);
    pub const UP: Spring = Spring::new(0.44, 0.38);
    /// The finger is this far from where it took hold; the thing is `w` by `h`.
    pub fn pull(&mut self, dx: f32, dy: f32, w: f32, h: f32) { self.reach(dx, dy, (w.min(h) * 0.34).clamp(5.0, 20.0)) }
    pub fn reach(&mut self, dx: f32, dy: f32, room: f32) { if reduce_motion() { return; } let d = dx.hypot(dy); let k = if d > 0.01 { room * (d / (room * 4.5)).tanh() / d } else { 0.0 }; self.0.go_with([dx * k, dy * k], Gel::HOLD); }
    pub fn free(&mut self) { self.0.go_with([0.0; 2], Gel::FREE); }
    pub fn tick(&mut self, dt: f32) -> bool { self.0.tick(dt) }
    pub fn still(&self) -> bool { self.0.x[0].abs() + self.0.x[1].abs() < 0.03 }
    /// How far what is in it goes along.
    pub fn lean(&self) -> [f32; 2] { [self.0.x[0] * 0.55, self.0.x[1] * 0.55] }
    /// The four sides of a thing `w` by `h`: x, y, width, height.
    pub fn shape(&self, w: f32, h: f32) -> [f32; 4] { gel(self.0.x, w, h) }
}
pub fn gel(p: [f32; 2], w: f32, h: f32) -> [f32; 4] {
    let side = |p: f32, n: f32| if p > 0.0 { (p * 0.18, n + p) } else { (p, n + p * 0.18) }; let (mut x0, mut x1) = side(p[0], w); let (mut y0, mut y1) = side(p[1], h);
    let (a, b) = ((p[1].abs() * 0.24).min(w * 0.12), (p[0].abs() * 0.24).min(h * 0.12)); x0 += a; x1 -= a; y0 += b; y1 -= b; [x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0)]
}
/// What flies is a drop: longer the way it goes, most of it behind, and thinner
/// across. The sides of a thing `w` by `h` with the speed `v`, as `gel` gives them.
pub fn drop(v: [f32; 2], w: f32, h: f32, most: f32) -> [f32; 4] {
    let long = |v: f32, n: f32| { let m = most.min(n * 0.4); let p = v * 0.02 * soft(); if m > 0.0 { m * (p / m).tanh() } else { 0.0 } }; let (a, b) = (long(v[0], w), long(v[1], h));
    let thin = |p: f32, n: f32| (p.abs() * 0.12).min(n * 0.08); let (x, y) = (thin(b, w), thin(a, h)); let back = |p: f32| if p > 0.0 { p * 0.7 } else { -p * 0.3 };
    [x - back(a), y - back(b), (w + a.abs() - 2.0 * x).max(1.0), (h + b.abs() - 2.0 * y).max(1.0)]
}
impl Gel {
    /// Something beside it was pressed: a push away from there (`by`: which way, how much of it arrives).
    pub fn push(&mut self, by: [f32; 2]) { let k = 62.0 * soft(); if k < 1.0 { return; } self.0.spring = Gel::FREE; self.0.v[0] += by[0] * k; self.0.v[1] += by[1] * k; self.0.moving = true; }
}
impl Motion<1> {
    pub fn down(&mut self) { self.set_with(1.0, Gel::DOWN); }
    /// Let go: it swings past its size; a short tap is seen as well.
    pub fn up(&mut self) { let v = self.val(); self.set_with(0.0, Gel::UP); if self.v[0] >= 0.0 && v < 0.85 { self.kick((0.95 - v) * 15.0); } }
}

/// A content that is scrolled: it follows the fingers, glides on, and bounces
/// at its ends.
#[derive(Clone, Copy, Debug)]
pub struct Scroller { pub at: f32, pub v: f32, pub max: f32, page: f32, held: bool, goal: Option<f32>, pub moving: bool, pub idle: f32 }
impl Default for Scroller { fn default() -> Self { Scroller { at: 0.0, v: 0.0, max: 0.0, page: 1.0, held: false, goal: None, moving: false, idle: 9.0 } } }

const BACK: Spring = Spring::new(0.42, 0.95);
/// Speed left after one second of gliding.
const GLIDE: f32 = 0.018;

impl Scroller {
    pub fn bounds(&mut self, content: f32, page: f32) {
        let max = (content - page).max(0.0);
        self.page = page.max(1.0);
        if max != self.max { self.max = max; if !self.held && self.over() != 0.0 { self.moving = true; } }
    }
    fn over(&self) -> f32 { if self.at < 0.0 { self.at } else if self.at > self.max { self.at - self.max } else { 0.0 } }
    /// The fingers move by `d` pixels. The further it is pulled over its end,
    /// the harder it pulls back.
    pub fn drag(&mut self, d: f32) {
        self.held = true; self.goal = None; self.idle = 0.0;
        let mut left = d;
        while left.abs() > 0.001 {
            let step = left.clamp(-6.0, 6.0); let o = self.over(); left -= step;
            let k = if o * step > 0.0 || (o == 0.0 && (self.at + step < 0.0 || self.at + step > self.max)) { (1.0 - (o.abs() / (self.page * 0.55)).min(1.0)).powi(2) * 0.55 } else { 1.0 };
            self.at += step * k;
        }
        self.moving = true;
    }
    pub fn release(&mut self, v: f32) { self.held = false; self.v = v.clamp(-9000.0, 9000.0); self.moving = true; }
    /// A step of a mouse wheel: it goes there with a spring.
    pub fn wheel(&mut self, d: f32) {
        self.held = false; self.idle = 0.0;
        let from = self.goal.unwrap_or(self.at);
        self.goal = Some((from + d).clamp(0.0, self.max)); self.moving = true;
        if from + d < 0.0 || from + d > self.max { self.v += d.signum() * 260.0; }
    }
    pub fn to(&mut self, at: f32) { self.held = false; self.goal = Some(at.clamp(0.0, self.max)); self.moving = true; self.idle = 0.0; }
    /// Where it is, or is on its way to.
    pub fn aim(&self) -> f32 { self.goal.unwrap_or(self.at) }
    /// Something above has changed its height: what is seen stays where it is.
    pub fn shift(&mut self, d: f32) { self.at += d; if let Some(g) = &mut self.goal { *g += d; } }
    pub fn jump(&mut self, at: f32) { self.at = at.clamp(0.0, self.max); self.v = 0.0; self.goal = None; self.moving = false; }
    pub fn tick(&mut self, dt: f32) -> bool {
        self.idle += dt;
        if !self.moving || self.held { return self.idle < 1.6; }
        let o = self.over();
        if let Some(g) = self.goal {
            (self.at, self.v) = Spring::new(0.28, 1.0).step(self.at, self.v, g, dt);
            if (self.at - g).abs() < 0.3 && self.v.abs() < 8.0 { self.at = g; self.v = 0.0; self.goal = None; self.moving = false; }
        } else if o != 0.0 {
            let end = if o < 0.0 { 0.0 } else { self.max };
            (self.at, self.v) = BACK.step(self.at, self.v, end, dt);
            if (self.at - end).abs() < 0.3 && self.v.abs() < 8.0 { self.at = end; self.v = 0.0; self.moving = false; }
        } else {
            let k = GLIDE.powf(dt);
            // (the way of a speed that falls off, exactly)
            self.at += self.v * (k - 1.0) / GLIDE.ln();
            self.v *= k;
            if self.v.abs() < 6.0 { self.v = 0.0; self.moving = false; }
        }
        self.idle = 0.0;
        true
    }
}

/// How fast the pointer or the fingers are, from their last places.
#[derive(Clone, Copy, Default, Debug)]
pub struct Speed { t: [f32; 6], p: [[f32; 2]; 6], n: usize }
impl Speed {
    pub fn reset(&mut self) { self.n = 0; }
    pub fn add(&mut self, t: f32, x: f32, y: f32) { self.t[self.n % 6] = t; self.p[self.n % 6] = [x, y]; self.n += 1; }
    pub fn get(&self, now: f32) -> [f32; 2] {
        let k = self.n.min(6);
        let (mut a, mut b) = (None::<usize>, None::<usize>);
        for j in 0..k { let i = (self.n - k + j) % 6; if now - self.t[i] < 0.1 { a = a.or(Some(i)); b = Some(i); } }
        match (a, b) { (Some(a), Some(b)) if self.t[b] - self.t[a] > 0.004 => { let d = self.t[b] - self.t[a]; [(self.p[b][0] - self.p[a][0]) / d, (self.p[b][1] - self.p[a][1]) / d] } _ => [0.0; 2] }
    }
}

/// Curves for the few things that do have a beginning and an end (the hello
/// of the first start, a flash, a pulse).
pub mod curve {
    pub fn out(t: f32) -> f32 { let t = 1.0 - t.clamp(0.0, 1.0); 1.0 - t * t * t }
    pub fn both(t: f32) -> f32 { let t = t.clamp(0.0, 1.0); if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (2.0 - 2.0 * t).powi(3) / 2.0 } }
    /// 0 to 1 and back, for ever
    pub fn pulse(t: f32, period: f32) -> f32 { 0.5 - 0.5 * (t / period * std::f32::consts::TAU).cos() }
    pub fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrives() {
        for s in [Spring::SNAPPY, Spring::BOUNCY, Spring::PLAYFUL, Spring::SMOOTH, Spring::TRACK] {
            let mut a = Anim::at(0.0).with(s); a.set(100.0);
            let mut n = 0; while a.tick(1.0 / 60.0) { n += 1; assert!(n < 400); }
            assert_eq!(a.val(), 100.0);
        }
    }
    #[test]
    fn steps_do_not_matter() {
        let s = Spring::BOUNCY; let one = s.step(0.0, 5.0, 10.0, 0.2);
        let mut p = (0.0, 5.0); for _ in 0..20 { p = s.step(p.0, p.1, 10.0, 0.01); }
        assert!((one.0 - p.0).abs() < 0.01 && (one.1 - p.1).abs() < 0.2);
    }
    #[test]
    fn a_drop_keeps_its_middle() {
        assert_eq!(drop([0.0; 2], 100.0, 30.0, 20.0), [0.0, 0.0, 100.0, 30.0]);
        let r = drop([2000.0, 0.0], 100.0, 30.0, 20.0); assert!(r[2] > 115.0 && r[2] <= 120.0 && r[3] < 30.0 && r[0] < -10.0 && r[0] + r[2] > 100.0);
    }
    #[test]
    fn scroll_comes_back() {
        let mut s = Scroller::default(); s.bounds(1000.0, 300.0);
        s.drag(-200.0); assert!(s.at > -200.0 && s.at < 0.0); s.release(-500.0);
        for _ in 0..200 { s.tick(1.0 / 60.0); } assert_eq!(s.at, 0.0);
        s.release(3000.0); for _ in 0..400 { s.tick(1.0 / 60.0); } assert!(s.at > 100.0 && s.at <= 700.0);
    }
}

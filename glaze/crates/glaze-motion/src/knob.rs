//! A switch, a slider and a row of words with a part that is dragged. Held, it
//! grows and turns into clear glass. Past its end it takes the track along.

use sysanim::{Anim, Gel, Spring as Soft};
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Transform};

pub type Ink = [u8; 4];

/// From one side to the other.
const GLIDE: Soft = Soft::new(0.32, 0.74);
/// Catching up with a pointer that pressed somewhere else.
const CATCH: Soft = Soft::new(0.22, 0.9);
/// Movement before a press counts as a drag.
const SLOP: f32 = 3.0;
/// How far a held knob can be pulled past the end of its track.
const PAST: f32 = 18.0;
/// The slider's knob stays this far inside its ends.
const INSET: f32 = 9.0;
pub const SWITCH: [f32; 2] = [44.0, 24.0];
/// Room around a control for what is pulled out of it, and for shadows.
pub const ROOM: [f32; 2] = [26.0, 14.0];

pub struct Held {
    pub from: f32,
    pub at: f32,
    /// From the pointer to the middle of what it holds.
    pub base: f32,
    pub dragged: bool,
}

/// The part that moves, measured from the left end of its control.
pub struct Grip {
    pub x: Anim,
    /// Still to go to where the pointer wants it.
    pub off: Anim,
    pub press: Anim,
    pub held: Option<Held>,
    pub speed: f32,
}

impl Grip {
    pub fn new(x: f32) -> Self {
        Grip {
            x: Anim::at(x).with(GLIDE).eps(0.02),
            off: Anim::at(0.0).with(CATCH).eps(0.02),
            press: Anim::at(0.0).with(Gel::DOWN),
            held: None,
            speed: 0.0,
        }
    }

    pub fn moving(&self) -> bool {
        self.held.is_some() || self.x.moving || self.press.moving || self.speed != 0.0
    }

    /// How much of it has turned into glass, because it is held.
    pub fn glass(&self) -> f32 {
        self.press.val().clamp(0.0, 1.0)
    }

    /// How much longer it is behind, and thinner across, at this speed.
    pub fn trail(&self) -> f32 {
        12.0 * (self.speed * 0.001).tanh() * sysanim::soft()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Switch,
    /// A slider this long.
    Rail(f32),
    /// Left and right edge of each word, and how high they are.
    Words(Vec<[f32; 2]>, f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inks {
    pub off: Ink,
    pub lit: Ink,
    pub knob: Ink,
    pub shade: Ink,
}

pub struct Knob {
    pub kind: Kind,
    grip: Grip,
    /// How far the slider is pulled past an end.
    pull: Anim,
    rest: f32,
    /// Glaze Core keeps it solid.
    pub flat: bool,
}

impl Knob {
    /// `share` is 0 or 1 for a switch, 0 to 1 for a slider and the number of a
    /// word.
    pub fn new(kind: Kind, share: f32) -> Knob {
        let mut knob = Knob {
            kind,
            grip: Grip::new(0.0),
            pull: Anim::at(0.0).with(Gel::FREE).eps(0.02),
            rest: 0.0,
            flat: false,
        };
        knob.resize(knob.kind.clone(), share);
        knob
    }

    /// Change its size, without a movement.
    pub fn resize(&mut self, kind: Kind, share: f32) {
        self.kind = kind;
        self.rest = self.place(share);
        self.grip.x.snap(self.rest);
    }

    /// Go to a value that was set from elsewhere.
    pub fn set(&mut self, share: f32) {
        self.rest = self.place(share);
    }

    pub fn moving(&self) -> bool {
        self.pull.moving || self.grip.moving() || self.grip.x.goal() != self.rest
    }

    pub fn held(&self) -> bool {
        self.grip.held.is_some()
    }

    pub fn size(&self) -> [f32; 2] {
        match &self.kind {
            Kind::Switch => SWITCH,
            Kind::Rail(w) => [*w, SWITCH[1]],
            Kind::Words(words, h) => [words.last().map_or(0.0, |w| w[1]), *h],
        }
    }

    /// Where the middle of the knob can be.
    fn range(&self) -> [f32; 2] {
        match &self.kind {
            Kind::Switch => [12.0, SWITCH[0] - 12.0],
            Kind::Rail(w) => [INSET, (w - INSET).max(INSET + 1.0)],
            Kind::Words(words, _) => {
                let mid = |w: Option<&[f32; 2]>| w.map_or(0.0, |w| (w[0] + w[1]) / 2.0);
                [mid(words.first()), mid(words.last())]
            }
        }
    }

    fn place(&self, share: f32) -> f32 {
        let [low, high] = self.range();
        match &self.kind {
            Kind::Words(words, _) => words
                .get(share.max(0.0) as usize)
                .map_or(low, |w| (w[0] + w[1]) / 2.0),
            _ => low + (high - low) * share.clamp(0.0, 1.0),
        }
    }

    fn word(&self, x: f32) -> usize {
        let Kind::Words(words, _) = &self.kind else {
            return 0;
        };
        let last = words.len().saturating_sub(1);
        words.iter().position(|w| x < w[1]).unwrap_or(last)
    }

    /// The controls keep their own pace, and a slider is the quickest.
    fn pace(&self) -> f32 {
        if matches!(self.kind, Kind::Rail(_)) {
            2.0
        } else {
            1.0
        }
    }

    /// A press at `x`. A slider gives its new value.
    pub fn press(&mut self, x: f32) -> Option<f32> {
        let now = self.grip.x.val();
        let reach = match &self.kind {
            Kind::Switch => SWITCH[0],
            Kind::Rail(_) => INSET + 2.0,
            Kind::Words(words, _) => words
                .get(self.word(now))
                .map_or(0.0, |w| (w[1] - w[0]) / 2.0),
        };
        // What is taken hold of doesn't jump under the pointer.
        let base = if (x - now).abs() <= reach {
            now - x
        } else {
            0.0
        };
        let g = &mut self.grip;
        g.held = Some(Held {
            from: x,
            at: x,
            base,
            dragged: false,
        });
        g.press.down();
        let (to, pace) = (self.wanted(now), self.pace());
        let g = &mut self.grip;
        g.off.snap(now - to);
        g.off.set(0.0);
        g.off.kick(g.speed / pace);
        self.slid()
    }

    pub fn drag(&mut self, x: f32) -> Option<f32> {
        let now = self.grip.x.val();
        let to = self.wanted(now);
        let g = &mut self.grip;
        let h = g.held.as_mut()?;
        if !h.dragged && (x - h.from).abs() >= SLOP {
            h.dragged = true;
            // From where it is now, so the first pixels don't make it jump.
            match self.kind {
                Kind::Words(..) => h.base = to - x,
                Kind::Rail(_) => {}
                Kind::Switch => {
                    h.base = now - x;
                    g.off.snap(0.0);
                }
            }
        }
        h.at = x;
        self.slid()
    }

    /// Let go. A switch gives 0 or 1 and a row of words the number of one.
    pub fn release(&mut self) -> Option<f32> {
        let [low, high] = self.range();
        let g = &mut self.grip;
        let h = g.held.take()?;
        g.press.up();
        self.pull.go_with([0.0], Gel::FREE);
        // Where it would end up, so a short flick counts.
        let end = g.x.val() + g.speed * 0.1;
        let on = if h.dragged {
            end > (low + high) / 2.0
        } else {
            self.rest < (low + high) / 2.0
        };
        let share = match self.kind {
            Kind::Switch => f32::from(u8::from(on)),
            Kind::Rail(_) => return None,
            Kind::Words(..) => self.word(if h.dragged { end } else { h.from }) as f32,
        };
        self.set(share);
        Some(share)
    }

    /// The slider's value follows at once.
    fn slid(&mut self) -> Option<f32> {
        let h = self.grip.held.as_ref()?;
        let to = h.at + h.base;
        let [low, high] = self.range();
        matches!(self.kind, Kind::Rail(_)).then(|| {
            self.rest = to.clamp(low, high);
            (self.rest - low) / (high - low)
        })
    }

    /// Where the pointer wants it while it is held.
    fn wanted(&self, now: f32) -> f32 {
        let Some(h) = &self.grip.held else {
            return now;
        };
        let [low, high] = self.range();
        match &self.kind {
            Kind::Words(..) if !h.dragged => self.place(self.word(h.from) as f32),
            Kind::Switch if !h.dragged => self.grip.x.goal(),
            Kind::Rail(_) => (h.at + h.base).clamp(low, high),
            // Past the end it comes along, but less and less.
            _ => {
                let to = h.at + h.base;
                let end = to.clamp(low, high);
                end + PAST * ((to - end) / 60.0).tanh()
            }
        }
    }

    pub fn tick(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        let before = self.grip.x.val();
        let (to, pace) = (self.wanted(before), self.pace());
        // The springs multiply this by the speed that is set.
        let step = dt * pace / sysanim::speed();
        let switch = self.kind == Kind::Switch;
        let g = &mut self.grip;
        g.off.tick(step);
        g.press.tick(step);
        if g.held.is_some() {
            if !switch || g.held.as_ref().is_some_and(|h| h.dragged) {
                g.x.snap(to + g.off.val());
            } else {
                // A switch that is only pressed goes on to its side.
                g.x.tick(step);
            }
        } else {
            if g.x.goal() != self.rest {
                // Let go: it keeps the speed the pointer gave it.
                let thrown = !g.x.moving;
                g.x.set(self.rest);
                if thrown {
                    g.x.kick(g.speed / pace);
                }
            }
            g.x.tick(step);
        }
        let raw = (g.x.val() - before) / dt;
        g.speed += (raw - g.speed) * (1.0 - (-dt / 0.025).exp());
        if g.speed.abs() < 1.0 && raw == 0.0 {
            g.speed = 0.0;
        }
        let rail = matches!(self.kind, Kind::Rail(_));
        match self.grip.held.as_ref().filter(|_| rail) {
            Some(h) => {
                let [low, high] = self.range();
                let x = h.at + h.base;
                let over = x - x.clamp(low, high);
                self.pull.snap(14.0 * (over / 90.0).tanh());
            }
            None => {
                self.pull.tick(step);
            }
        }
    }

    /// Everything that is painted of it, with `ROOM` on every side and `k`
    /// pixels for a unit.
    pub fn paint(&self, inks: &Inks, k: f32) -> Option<Pixmap> {
        let [w, h] = self.size();
        let mut pm = Pixmap::new(
            ((w + 2.0 * ROOM[0]) * k).ceil() as u32,
            ((h + 2.0 * ROOM[1]) * k).ceil() as u32,
        )?;
        let (x, middle) = (ROOM[0], ROOM[1] + h / 2.0);
        let g = &self.grip;
        let held = if self.flat { 0.0 } else { g.glass() };
        // Left, top, right and bottom, with round ends unless told otherwise.
        let shape = |pm: &mut Pixmap, [l, t, r, b]: [f32; 4], round: f32, c: Ink| {
            let (w, h) = ((r - l).max(0.5), (b - t).max(0.5));
            let round = round.min(w / 2.0).min(h / 2.0);
            fill_round(pm, [l * k, t * k, r * k, b * k], round * k, c);
        };
        // Longer behind and thinner across while it is fast. A resting knob is
        // pressed flat at the ends of its track, a held one floats over them.
        let body = |at: f32, half: [f32; 2], walls: [f32; 2]| {
            let trail = g.trail();
            let thin = trail.abs() * 0.12;
            let free = 60.0 * held;
            let least = 1.2 * half[0];
            let mut l = (at - half[0] - trail.max(0.0)).max(walls[0] - free);
            let mut r = (at + half[0] - trail.min(0.0)).min(walls[1] + free);
            l = l.min(walls[1] + free - least);
            r = r.max(l + least);
            [
                x + l,
                middle - half[1] + thin,
                x + r,
                middle + half[1] - thin,
            ]
        };
        let [low, high] = self.range();
        let share = ((g.x.val() - low) / (high - low).max(1.0)).clamp(0.0, 1.0);
        let (knob, round) = match &self.kind {
            Kind::Switch => {
                // Its track comes along with a knob that is pulled past the end.
                let past = 0.55 * (g.x.val() - g.x.val().clamp(low, high));
                let more = if self.flat { 0.0 } else { past };
                let (l, r) = (more.min(0.0), w + more.max(0.0));
                let thin = more.abs() * 0.12;
                let track = [x + l, ROOM[1] + thin, x + r, ROOM[1] + h - thin];
                shape(&mut pm, track, 99.0, mix(inks.off, inks.lit, share));
                let half = [10.0 + 8.0 * held, 10.0 + 6.0 * held];
                (body(g.x.val(), half, [l + 2.0, r - 2.0]), 99.0)
            }
            Kind::Rail(_) => {
                let pull = self.pull.val();
                // Pulled past an end the rail gets longer there, and thinner.
                let (l, r) = (x + pull.min(0.0), x + w + pull.max(0.0));
                let thick = 2.5 - pull.abs() * 0.05;
                shape(
                    &mut pm,
                    [l, middle - thick, r, middle + thick],
                    9.0,
                    inks.off,
                );
                // None of it is lit at the low end and all of it at the high
                // end. In between the colour changes somewhere under the knob.
                let lit = l + (r - l) * share;
                if lit - l > 0.5 {
                    let part = [l, middle - thick, lit, middle + thick];
                    shape(&mut pm, part, 9.0, inks.lit);
                }
                let half = [INSET + 8.0 * held, INSET + 4.0 * held];
                (body(g.x.val() + pull, half, [-99.0, w + 99.0]), 99.0)
            }
            Kind::Words(words, _) => {
                // As wide as the word it is on, or something in between.
                let at = g.x.val();
                let mid = |w: &[f32; 2]| (w[0] + w[1]) / 2.0;
                let next = words.iter().position(|w| mid(w) > at);
                let wide = match next {
                    Some(0) => words[0][1] - words[0][0],
                    None => words.last().map_or(0.0, |w| w[1] - w[0]),
                    Some(i) => {
                        let (a, b) = (&words[i - 1], &words[i]);
                        let t = (at - mid(a)) / (mid(b) - mid(a)).max(1.0);
                        (a[1] - a[0]) * (1.0 - t) + (b[1] - b[0]) * t
                    }
                };
                let half = [wide / 2.0 + 5.0 * held, h / 2.0 + 5.0 * held];
                (body(at, half, [0.0, w]), 5.5 + 7.0 * held)
            }
        };
        lens(&mut pm, knob, round, held, k);
        let [l, t, r, b] = knob;
        let below = [l, t + 1.0, r, b + 1.0];
        shape(&mut pm, below, round, fade(inks.shade, 1.0 - held));
        shape(&mut pm, knob, round, fade(inks.knob, 1.0 - held));
        Some(pm)
    }
}

/// With true quarter circles, as the shell's own corners are too square for a
/// knob.
pub fn fill_round(pm: &mut Pixmap, [l, t, r, b]: [f32; 4], round: f32, c: Ink) {
    let k = round * 0.447_715;
    let mut path = PathBuilder::new();
    path.move_to(l + round, t);
    path.line_to(r - round, t);
    path.cubic_to(r - k, t, r, t + k, r, t + round);
    path.line_to(r, b - round);
    path.cubic_to(r, b - k, r - k, b, r - round, b);
    path.line_to(l + round, b);
    path.cubic_to(l + k, b, l, b - k, l, b - round);
    path.line_to(l, t + round);
    path.cubic_to(l, t + k, l + k, t, l + round, t);
    path.close();
    let Some(path) = path.finish() else { return };
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(c[0], c[1], c[2], c[3]);
    pm.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

fn fade(c: Ink, by: f32) -> Ink {
    [c[0], c[1], c[2], (f32::from(c[3]) * by).round() as u8]
}

fn mix(a: Ink, b: Ink, t: f32) -> Ink {
    std::array::from_fn(|i| {
        (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8
    })
}

/// Clear glass over what is painted already: a little nearer in the middle,
/// bent at the rim, with light on the rim from above. `held` fades it in and
/// `k` is how many pixels a unit has.
pub fn lens(pm: &mut Pixmap, [l, t, r, b]: [f32; 4], round: f32, held: f32, k: f32) {
    if held < 0.004 {
        return;
    }
    let (w, h) = (pm.width() as i32, pm.height() as i32);
    let [l, t, r, b] = [l * k, t * k, r * k, b * k];
    let half = [(r - l) / 2.0, (b - t) / 2.0];
    let mid = [l + half[0], t + half[1]];
    let round = (round * k).min(half[0]).min(half[1]);
    let rim = half[1] * 0.7;
    let near = 1.0 - 0.1 * held;
    // Room for the shadow around it.
    let soft = 7.0 * k;
    let (x0, x1) = ((l - soft).floor() as i32, (r + soft).ceil() as i32);
    let (y0, y1) = ((t - soft).floor() as i32, (b + soft).ceil() as i32);
    let (x0, x1) = (x0.clamp(0, w), x1.clamp(0, w));
    let (y0, y1) = (y0.clamp(0, h), y1.clamp(0, h));
    let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
    if bw < 2 || bh < 2 {
        return;
    }
    let mut old = Vec::with_capacity(bw * bh * 4);
    for y in y0..y1 {
        let from = ((y * w + x0) * 4) as usize;
        old.extend_from_slice(&pm.data()[from..from + bw * 4]);
    }
    let sample = |x: f32, y: f32| {
        let x = (x - x0 as f32 - 0.5).clamp(0.0, bw as f32 - 1.001);
        let y = (y - y0 as f32 - 0.5).clamp(0.0, bh as f32 - 1.001);
        let (ix, iy) = (x as usize, y as usize);
        let (fx, fy) = (x - ix as f32, y - iy as f32);
        let i = (iy * bw + ix) * 4;
        [0, 1, 2, 3].map(|c| {
            let at = |i: usize| f32::from(old[i + c]);
            let top = at(i) + (at(i + 4) - at(i)) * fx;
            let low = at(i + bw * 4) + (at(i + bw * 4 + 4) - at(i + bw * 4)) * fx;
            top + (low - top) * fy
        })
    };
    // Distance to the edge, below 0 inside, and the way out.
    let edge = |x: f32, y: f32| {
        let (dx, dy) = (x - mid[0], y - mid[1]);
        let q = [dx.abs() - half[0] + round, dy.abs() - half[1] + round];
        let out = q[0].max(0.0).hypot(q[1].max(0.0));
        let d = out + q[0].max(q[1]).min(0.0) - round;
        let n = if out > 0.001 {
            [q[0].max(0.0) / out, q[1].max(0.0) / out]
        } else if q[0] > q[1] {
            [1.0, 0.0]
        } else {
            [0.0, 1.0]
        };
        (d, [n[0] * dx.signum(), n[1] * dy.signum()])
    };
    let data = pm.data_mut();
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (d, n) = edge(px, py);
            let i = ((y * w + x) * 4) as usize;
            let was = [0, 1, 2, 3].map(|c| f32::from(data[i + c]));
            let inside = (0.5 - d).clamp(0.0, 1.0);
            // The shadow falls a little lower and stays outside.
            let (low, _) = edge(px, py - 2.0 * k);
            let dark = 0.30 * held * (1.0 - low.max(0.0) / soft).clamp(0.0, 1.0).powi(2);
            let mut c = was.map(|v| v * (1.0 - dark));
            c[3] += 255.0 * dark;
            if inside > 0.0 {
                let bend = (1.0 + d / rim).clamp(0.0, 1.0).powi(3) * rim * 0.8 * held;
                let sx = mid[0] + (px - mid[0]) * near - n[0] * bend;
                let sy = mid[1] + (py - mid[1]) * near - n[1] * bend;
                let seen = sample(sx, sy);
                let line = (1.0 - (d + 0.8 * k).abs() / (0.8 * k)).clamp(0.0, 1.0);
                let lit = 0.25 + 0.55 * (-n[1] * 0.85 - n[0] * 0.5).abs().powi(2);
                let white = (0.12 + line * lit) * held;
                let through = seen.map(|v| v + (255.0 - v) * white);
                for (c, v) in c.iter_mut().zip(through) {
                    *c += (v - *c) * inside;
                }
            }
            for (n, c) in c.into_iter().enumerate() {
                data[i + n] = c.round().clamp(0.0, 255.0) as u8;
            }
            // Colours never get past their own alpha.
            for n in 0..3 {
                data[i + n] = data[i + n].min(data[i + 3]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(k: &mut Knob, seconds: f32) {
        for _ in 0..(seconds * 120.0) as usize {
            k.tick(1.0 / 120.0);
        }
    }

    #[test]
    fn a_tap_turns_a_switch_over_and_back() {
        let mut k = Knob::new(Kind::Switch, 0.0);
        for want in [1.0, 0.0] {
            k.press(20.0);
            run(&mut k, 0.05);
            assert_eq!(k.release(), Some(want));
            run(&mut k, 2.0);
            assert!(!k.moving());
        }
    }

    #[test]
    fn a_switch_can_be_pulled_past_its_end_and_springs_back() {
        let mut k = Knob::new(Kind::Switch, 1.0);
        k.press(32.0);
        for i in 0..60 {
            k.drag(32.0 + 2.0 * i as f32);
            k.tick(1.0 / 120.0);
        }
        assert!(k.grip.x.val() > 40.0);
        assert_eq!(k.release(), Some(1.0));
        run(&mut k, 2.0);
        assert!((k.grip.x.val() - 32.0).abs() < 0.1 && !k.moving());
    }

    #[test]
    fn a_slider_follows_the_pointer_and_stretches_at_its_end() {
        let mut k = Knob::new(Kind::Rail(200.0), 0.5);
        k.press(104.0);
        assert_eq!(k.drag(500.0), Some(1.0));
        k.tick(1.0 / 120.0);
        assert!(k.pull.val() > 8.0);
        assert_eq!(k.release(), None);
        run(&mut k, 3.0);
        assert!(k.pull.val() == 0.0 && (k.grip.x.val() - 191.0).abs() < 0.1);
    }

    #[test]
    fn a_word_is_chosen_by_a_click_or_a_drag() {
        let words = vec![[0.0, 40.0], [42.0, 120.0], [122.0, 180.0]];
        let mut k = Knob::new(Kind::Words(words, 26.0), 0.0);
        k.press(150.0);
        run(&mut k, 0.05);
        assert_eq!(k.release(), Some(2.0));
        run(&mut k, 1.0);
        k.press(150.0);
        k.drag(140.0);
        k.drag(80.0);
        run(&mut k, 0.3);
        assert_eq!(k.release(), Some(1.0));
    }
}

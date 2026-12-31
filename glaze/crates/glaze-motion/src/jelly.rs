//! What a window does on top of its way: it is soft and heavy, so every row of
//! it hangs behind when it is sent off and swings past when it stops.

use sysanim::Spring as Soft;

use crate::shape::{Rows, ROWS};

/// The top swings slower than the bottom, so it runs through the window.
const TOP: f32 = 0.36;
const BOTTOM: f32 = 0.24;
const DAMPING: f32 = 0.58;
/// How much of a push gets through, and how far a row can get.
const GAIN: f32 = 0.34;
const FAR: f32 = 30.0;

#[derive(Clone, Copy)]
pub struct Jelly {
    /// Where the rows were sent last, and how fast they went.
    last: Option<(Rows, [[f32; 3]; ROWS + 1])>,
    /// Left, right and height of every row: how far off, and how fast.
    off: [[f32; 3]; ROWS + 1],
    speed: [[f32; 3]; ROWS + 1],
    pub moving: bool,
}

impl Default for Jelly {
    fn default() -> Self {
        Jelly {
            last: None,
            off: [[0.0; 3]; ROWS + 1],
            speed: [[0.0; 3]; ROWS + 1],
            moving: false,
        }
    }
}

impl Jelly {
    /// Its rows are sent to `rows` within this frame.
    pub fn tick(&mut self, rows: &Rows, dt: f32) {
        let dt = dt * sysanim::speed();
        if dt <= 0.0 {
            return;
        }
        if sysanim::soft() < 0.01 {
            *self = Jelly::default();
            return;
        }
        let (was, went) = self.last.unwrap_or((*rows, [[0.0; 3]; ROWS + 1]));
        let mut now = went;
        let mut still = true;
        for i in 0..=ROWS {
            let v = i as f32 / ROWS as f32;
            let spring = Soft::new(TOP + (BOTTOM - TOP) * v, DAMPING).softened();
            for k in 0..3 {
                now[i][k] = (rows[i][k] - was[i][k]) / dt;
                let push = (now[i][k] - went[i][k]) * GAIN * sysanim::soft();
                let (x, s) = (self.off[i][k], self.speed[i][k] - push);
                (self.off[i][k], self.speed[i][k]) = spring.step(x, s, 0.0, dt);
                still &= self.off[i][k].abs() < 0.05
                    && self.speed[i][k].abs() < 1.0
                    && now[i][k].abs() < 1.0;
            }
        }
        self.moving = !still;
        self.last = Some((*rows, now));
        if still {
            self.off = [[0.0; 3]; ROWS + 1];
            self.speed = self.off;
        }
    }

    /// Carried along by hand: it starts anew from where it is let go.
    pub fn rest(&mut self) {
        *self = Jelly::default();
    }

    /// `rows` with the swing on top. What is in the button at height `ty`
    /// stays there. `loose` is 1 for a window that floats and 0 for one against
    /// the edges, which only gets larger, or a gap would open.
    pub fn swing(&self, rows: &Rows, ty: f64, loose: f32) -> Rows {
        let mut out = *rows;
        let mut above = f32::MIN;
        for (i, row) in out.iter_mut().enumerate() {
            // Free of the icon a little above it.
            let t = ((ty as f32 - 20.0 - row[2]) / 160.0).clamp(0.0, 1.0);
            let free = t * t * (3.0 - 2.0 * t);
            let [mut l, mut r, mut y] = self.off[i].map(|v| FAR * (v / FAR).tanh() * free);
            // Inwards only as far as it is loose.
            (l, r) = (l.min(l * loose), r.max(r * loose));
            y = if i == 0 { y.min(y * loose) } else { y * loose };
            let wide = row[1] - row[0];
            let (left, right) = (row[0] + l, row[1] + r);
            // Never thinner than half of what it should be.
            let lack = (wide * 0.5 - (right - left)).max(0.0) / 2.0;
            (row[0], row[1]) = (left - lack, right + lack);
            row[2] = (row[2] + y).max(above);
            above = row[2];
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::{flat, pour};

    const WINDOW: [f64; 4] = [520.0, 210.0, 560.0, 400.0];
    const BUTTON: (f64, f64, f64) = (468.0, 780.0, 10.0);

    #[test]
    fn it_swings_past_its_place_once_and_comes_to_rest() {
        let mut j = Jelly::default();
        let mut p = glaze_design::motion::Spring::new(1.0, 960.0);
        p.retarget(0.0);
        let mut top = f32::MAX;
        for _ in 0..360 {
            p.step(1.0 / 120.0);
            let rows = pour(WINDOW, BUTTON, p.value);
            j.tick(&rows, 1.0 / 120.0);
            top = top.min(j.swing(&rows, 780.0, 1.0)[0][2]);
        }
        assert!(top < 207.0 && top > 180.0, "{top}");
        assert!(!j.moving);
        assert_eq!(j.swing(&flat(WINDOW), 780.0, 1.0), flat(WINDOW));
    }

    #[test]
    fn a_docked_window_never_leaves_a_gap() {
        let full = [0.0, 0.0, 1280.0, 752.0];
        let mut j = Jelly::default();
        let mut p = glaze_design::motion::Spring::new(1.0, 960.0);
        p.retarget(0.0);
        for _ in 0..360 {
            p.step(1.0 / 120.0);
            let target = pour(full, BUTTON, p.value);
            j.tick(&target, 1.0 / 120.0);
            for (a, b) in j.swing(&target, 780.0, 0.0).iter().zip(&target) {
                assert!(a[0] <= b[0] && a[1] >= b[1]);
            }
        }
    }
}

//! One taskbar icon turning into the next. Both are traced into outlines, and
//! the points of the first run over to the places of the second.

use std::collections::HashMap;
use std::f64::consts::TAU;

use tiny_skia::{Color, FillRule, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

type Point = [f64; 2];

/// Points on each outline.
const POINTS: usize = 160;
/// How much later the far side of the icon follows, in seconds. This is what
/// makes it stretch like something wet before it lets go.
const LAG: f64 = 0.045;
/// From here the real icon takes over.
const LANDED: f64 = 0.28;
pub const END: f64 = 0.34;
/// The same for an icon that goes into another one.
pub const BACK: f64 = 0.28;
/// How long the shutter is open, in seconds. Longer than for windows, as an
/// icon is small and has only a short way to go.
pub const SHUTTER: f64 = 1.0 / 40.0;
/// Moments that are drawn and averaged while it is open.
const MOMENTS: usize = 10;

/// Icon pixels cut out of the taskbar.
pub struct Ink {
    cover: Vec<f64>,
    width: usize,
    height: usize,
    color: [f64; 3],
}

impl Ink {
    /// What stands out in the columns from `x`, compared with a column just
    /// inside it. The line under a button is left out.
    pub fn cut(rgba: &[u8], stride: usize, x: usize, width: usize) -> Ink {
        let height = rgba.len() / 4 / stride;
        let at = |x: usize, y: usize| {
            let i = (y * stride + x) * 4;
            [0, 1, 2].map(|k| f64::from(rgba[i + k]))
        };
        let mut cover = vec![0.0; width * height];
        for y in 0..height * 9 / 10 {
            let back = at(x + 3, y);
            for dx in 3..width - 3 {
                let c = at(x + dx, y);
                let off = (0..3).map(|k| (c[k] - back[k]).abs()).fold(0.0, f64::max);
                cover[y * width + dx] = off;
            }
        }
        let most = cover.iter().copied().fold(1.0, f64::max);
        let (mut color, mut sum) = ([0.0; 3], 0.0);
        for (i, c) in cover.iter_mut().enumerate() {
            *c = if most < 24.0 { 0.0 } else { *c / most };
            if *c > 0.7 {
                let ink = at(x + i % width, i / width);
                (0..3).for_each(|k| color[k] += ink[k] / 255.0);
                sum += 1.0;
            }
        }
        Ink {
            cover,
            width,
            height,
            color: color.map(|c| c / f64::max(sum, 1.0)),
        }
    }

    /// Outlines with the ink on one side, so holes run the other way round.
    fn trace(&self) -> Vec<Vec<Point>> {
        let (w, h) = (self.width, self.height);
        let at = |x: usize, y: usize| self.cover[y * w + x];
        // Each crossing is named by its cell and whether it lies on the top
        // side or the left side.
        let mut next: HashMap<(usize, usize, bool), (usize, usize, bool)> = HashMap::new();
        for y in 0..h - 1 {
            for x in 0..w - 1 {
                let (top, left) = ((x, y, true), (x, y, false));
                let (bottom, right) = ((x, y + 1, true), (x + 1, y, false));
                let on = |x, y| usize::from(at(x, y) > 0.5);
                let case = on(x, y) | on(x + 1, y) << 1 | on(x + 1, y + 1) << 2 | on(x, y + 1) << 3;
                let ways: &[_] = match case {
                    1 => &[(left, top)],
                    2 => &[(top, right)],
                    3 => &[(left, right)],
                    4 => &[(right, bottom)],
                    5 => &[(left, top), (right, bottom)],
                    6 => &[(top, bottom)],
                    7 => &[(left, bottom)],
                    8 => &[(bottom, left)],
                    9 => &[(bottom, top)],
                    10 => &[(top, right), (bottom, left)],
                    11 => &[(bottom, right)],
                    12 => &[(right, left)],
                    13 => &[(right, top)],
                    14 => &[(top, left)],
                    _ => &[],
                };
                next.extend(ways.iter().copied());
            }
        }
        let place = |(x, y, flat): (usize, usize, bool)| {
            let (a, b) = if flat {
                (at(x, y), at(x + 1, y))
            } else {
                (at(x, y), at(x, y + 1))
            };
            let t = (0.5 - a) / (b - a);
            let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
            if flat {
                [x + t, y]
            } else {
                [x, y + t]
            }
        };
        let mut starts: Vec<_> = next.keys().copied().collect();
        starts.sort_unstable();
        let mut found = Vec::new();
        for start in starts {
            let (mut line, mut key) = (Vec::new(), start);
            while let Some(to) = next.remove(&key) {
                line.push(place(key));
                key = to;
            }
            if line.len() > 5 {
                found.push(even(&line));
            }
        }
        found
    }
}

fn gap(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The same outline as evenly spaced points.
fn even(line: &[Point]) -> Vec<Point> {
    let n = line.len();
    let whole: f64 = (0..n).map(|i| gap(line[i], line[(i + 1) % n])).sum();
    let (mut i, mut past) = (0, 0.0);
    (0..POINTS)
        .map(|p| {
            let want = whole * p as f64 / POINTS as f64;
            loop {
                let (a, b) = (line[i % n], line[(i + 1) % n]);
                let long = gap(a, b);
                if past + long >= want || i > n {
                    let t = ((want - past) / long.max(1e-9)).clamp(0.0, 1.0);
                    return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                }
                past += long;
                i += 1;
            }
        })
        .collect()
}

fn area(line: &[Point]) -> f64 {
    let n = line.len();
    (0..n)
        .map(|i| {
            let (a, b) = (line[i], line[(i + 1) % n]);
            (b[0] * a[1] - a[0] * b[1]) / 2.0
        })
        .sum()
}

fn middle(line: &[Point]) -> Point {
    let sum = line
        .iter()
        .fold([0.0; 2], |s, p| [s[0] + p[0], s[1] + p[1]]);
    sum.map(|v| v / line.len() as f64)
}

/// `b`, starting at the point that makes the way from `a` shortest.
fn turned(a: &[Point], b: &[Point]) -> Vec<Point> {
    let (ma, mb) = (middle(a), middle(b));
    let cost = |by: usize| -> f64 {
        (0..POINTS)
            .map(|i| {
                let (p, q) = (a[i], b[(i + by) % POINTS]);
                (p[0] - ma[0] - q[0] + mb[0]).powi(2) + (p[1] - ma[1] - q[1] + mb[1]).powi(2)
            })
            .sum()
    };
    let by = (0..POINTS)
        .min_by(|x, y| cost(*x).total_cmp(&cost(*y)))
        .unwrap_or(0);
    (0..POINTS).map(|i| b[(i + by) % POINTS]).collect()
}

/// Where a spring that was let go at 0 is after `t` seconds, on its way to 1.
fn spring(t: f64, response: f64, damping: f64) -> f64 {
    if t <= 0.0 {
        return 0.0;
    }
    let w = TAU / response;
    let d = w * (1.0 - damping * damping).sqrt();
    let fade = (-damping * w * t).exp();
    1.0 - fade * ((d * t).cos() + damping * w / d * (d * t).sin())
}

fn smooth(from: f64, to: f64, t: f64) -> f64 {
    let t = ((t - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone)]
pub struct Morph {
    /// Outlines of both icons, point for point.
    pairs: Vec<(Vec<Point>, Vec<Point>)>,
    colors: [[f64; 3]; 2],
    size: Point,
    /// Into an icon that is already there, which takes it in without a bounce.
    back: bool,
    pub time: f64,
}

impl Morph {
    pub fn new(from: &Ink, to: &Ink) -> Option<Morph> {
        let (a, b) = (from.trace(), to.trace());
        if a.is_empty() || b.is_empty() {
            return None;
        }
        let mut pairs = Vec::new();
        for hole in [false, true] {
            let side = |all: &[Vec<Point>]| {
                let mut own: Vec<_> = all
                    .iter()
                    .filter(|l| (area(l) < 0.0) == hole)
                    .cloned()
                    .collect();
                own.sort_by(|x, y| area(y).abs().total_cmp(&area(x).abs()));
                own
            };
            let (a, b) = (side(&a), side(&b));
            for i in 0..a.len().max(b.len()) {
                // Without a partner it shrinks to a point, or grows from one.
                let dot = |l: &Vec<Point>| vec![middle(l); POINTS];
                pairs.push(match (a.get(i), b.get(i)) {
                    (Some(a), Some(b)) => (a.clone(), turned(a, b)),
                    (Some(a), None) => (a.clone(), dot(a)),
                    (None, Some(b)) => (dot(b), b.clone()),
                    (None, None) => continue,
                });
            }
        }
        Some(Morph {
            pairs,
            colors: [from.color, to.color],
            size: [from.width as f64, from.height as f64],
            back: false,
            time: 0.0,
        })
    }

    pub fn back(mut self) -> Morph {
        self.back = true;
        self
    }

    fn go(&self, t: f64) -> f64 {
        if self.back {
            // It takes the shape first and moves after.
            spring(t - 0.02, 0.24, 0.98)
        } else {
            spring(t, 0.21, 0.66)
        }
    }

    /// How far it is on its way.
    pub fn way(&self) -> f64 {
        self.way_at(self.time)
    }

    pub fn way_at(&self, time: f64) -> f64 {
        self.go(time).clamp(0.0, 1.0)
    }

    /// Start as if it had already come this far.
    pub fn from(mut self, way: f64) -> Morph {
        while self.way() < way && self.time < 0.2 {
            self.time += 0.002;
        }
        self
    }

    /// How much of the new shape it has. This runs ahead of the movement, so
    /// little is left to change once it is there.
    fn shape(&self, t: f64) -> f64 {
        smooth(0.0, if self.back { 0.15 } else { 0.12 }, t)
    }

    /// The outlines now, relative to the first icon. The second is `step` to
    /// the right, or to the left when negative.
    fn lines(&self, step: f64, t: f64) -> Vec<Vec<Point>> {
        let go = |t| self.go(t);
        let shape = self.shape(t);
        // Pulled long, so it gets thinner.
        let thin = 1.0 - 0.22 * (go(t) - go(t - LAG)).clamp(0.0, 1.0);
        let mid = self.size[1] / 2.0;
        let line = |(a, b): &(Vec<Point>, Vec<Point>)| {
            a.iter()
                .zip(b)
                .map(|(a, b)| {
                    let across = (a[0] / self.size[0]).clamp(0.0, 1.0);
                    let late = LAG * if step < 0.0 { across } else { 1.0 - across };
                    let y = a[1] + (b[1] - a[1]) * shape;
                    [
                        a[0] + (b[0] - a[0]) * shape + step * go(t - late),
                        mid + (y - mid) * thin,
                    ]
                })
                .collect()
        };
        self.pairs.iter().map(line).collect()
    }

    /// How much of the real icon shows.
    pub fn real(&self) -> f64 {
        smooth(LANDED, END, self.time)
    }

    /// How wide its button is, from 0 to 1.
    pub fn tile(&self) -> f64 {
        smooth(0.04, 0.20, self.time)
    }

    pub fn done(&self) -> bool {
        self.time >= END
    }

    /// How much of the outlines shows. On the way back the icon they end up in
    /// is there all along, so they fade into it.
    pub fn ink(&self) -> f64 {
        if self.back {
            1.0 - smooth(0.19, BACK, self.time)
        } else {
            (2.0 - 2.0 * self.real()).min(1.0)
        }
    }

    /// Drawn over `width` pixels, with the first icon `left` pixels in. What
    /// it did in the last `shutter` seconds is averaged into motion blur.
    pub fn paint(
        &self,
        step: f64,
        (left, width): (f64, f64),
        scale: f64,
        shutter: f64,
    ) -> Option<Pixmap> {
        let mut pm = Pixmap::new(
            (width * scale).ceil() as u32,
            (self.size[1] * scale).ceil() as u32,
        )?;
        let at = Transform::from_scale(scale as f32, scale as f32).pre_translate(left as f32, 0.0);
        let moments = if shutter > 0.0 { MOMENTS } else { 1 };
        let mut sum = vec![0_u16; pm.data().len()];
        for i in 0..moments {
            pm.fill(Color::TRANSPARENT);
            self.moment(
                &mut pm,
                step,
                self.time - shutter * i as f64 / moments as f64,
                at,
            )?;
            for (all, one) in sum.iter_mut().zip(pm.data()) {
                *all += u16::from(*one);
            }
        }
        for (to, all) in pm.data_mut().iter_mut().zip(sum) {
            *to = (all / moments as u16) as u8;
        }
        Some(pm)
    }

    fn moment(&self, pm: &mut Pixmap, step: f64, t: f64, at: Transform) -> Option<()> {
        let mut path = PathBuilder::new();
        for line in self.lines(step, t) {
            for (i, [x, y]) in line.into_iter().enumerate() {
                if i == 0 {
                    path.move_to(x as f32, y as f32);
                } else {
                    path.line_to(x as f32, y as f32);
                }
            }
            path.close();
        }
        let m = self.shape(t);
        let [a, b] = self.colors;
        let c = [0, 1, 2].map(|k| (a[k] + (b[k] - a[k]) * m).clamp(0.0, 1.0) as f32);
        let path = path.finish()?;
        // On the way only the lines are drawn, or the icon would clot.
        let line = smooth(0.0, 0.03, t) * (1.0 - smooth(0.09, 0.15, t));
        let mut paint = Paint::default();
        let mut ink = |alpha: f64| {
            let color = Color::from_rgba(c[0], c[1], c[2], alpha as f32);
            paint.set_color(color.unwrap_or(Color::WHITE));
            paint.clone()
        };
        pm.fill_path(&path, &ink(1.0 - line), FillRule::Winding, at, None);
        let stroke = Stroke {
            width: 1.2,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &ink(line), &stroke, at, None);
        Some(())
    }
}

/// How long an icon takes to drop under the taskbar.
pub const UNDER: f64 = 0.28;

/// An icon with nothing to its left, coming from under the taskbar or going
/// back there. How far below its place it is after `t` seconds.
pub fn under(t: f64, leaving: bool, height: f64) -> f64 {
    if leaving {
        // A small hop first, then down.
        let t = (t / UNDER).clamp(0.0, 1.0);
        height * t * t * (2.6 * t - 1.6)
    } else {
        height * (1.0 - spring(t, 0.26, 0.68))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A taskbar with a hollow box and a solid one.
    fn bar() -> Vec<u8> {
        let mut rgba = vec![40_u8; 96 * 40 * 4];
        for y in 10..30 {
            for x in (12..36).chain(66..78) {
                let hollow = (15..33).contains(&x) && (13..27).contains(&y);
                if !hollow {
                    rgba[(y * 96 + x) * 4..][..3].fill(240);
                }
            }
        }
        rgba
    }

    fn morph() -> Morph {
        let bar = bar();
        Morph::new(&Ink::cut(&bar, 96, 0, 48), &Ink::cut(&bar, 96, 48, 48)).unwrap()
    }

    #[test]
    fn a_hollow_box_has_an_outside_and_a_hole() {
        let lines = Ink::cut(&bar(), 96, 0, 48).trace();
        let mut areas: Vec<f64> = lines.iter().map(|l| area(l)).collect();
        areas.sort_by(f64::total_cmp);
        assert_eq!(areas.len(), 2);
        assert!((areas[0] + 252.0).abs() < 8.0, "{areas:?}");
        assert!((areas[1] - 480.0).abs() < 8.0, "{areas:?}");
    }

    #[test]
    fn it_starts_as_one_icon_and_ends_as_the_other() {
        let mut m = morph();
        assert_eq!(m.lines(48.0, m.time)[0], m.pairs[0].0);
        m.time = END;
        for (at, to) in m.lines(48.0, m.time)[0].iter().zip(&m.pairs[0].1) {
            let to = [to[0] + 48.0, to[1]];
            assert!(gap(*at, to) < 0.6, "{} px off", gap(*at, to));
        }
    }

    #[test]
    fn on_the_way_back_it_ends_in_the_left_icon_without_a_bounce() {
        let mut m = morph().back();
        let mut furthest = 0.0_f64;
        for i in 0..=48 {
            m.time = f64::from(i) / 100.0;
            for (at, a) in m.lines(-48.0, m.time)[0].iter().zip(&m.pairs[0].1) {
                if i == 48 {
                    furthest = furthest.min(at[0] - (a[0] - 48.0));
                    assert!((at[0] - (a[0] - 48.0)).abs() < 0.6);
                }
            }
        }
        assert!(furthest > -0.6);
        assert!((m.from(0.5).way() - 0.5).abs() < 0.6);
    }

    #[test]
    fn it_has_the_shape_of_the_icon_before_it_touches_it() {
        for step in [-48.0, 48.0] {
            let mut m = morph().back();
            let edge =
                |l: &[Point], sign: f64| l.iter().map(|p| p[0] * sign).fold(f64::MIN, f64::max);
            let sign = f64::signum(step);
            // The near side of the icon it goes into.
            let near = -edge(&m.pairs[0].1, -sign) + step * sign;
            while edge(&m.lines(step, m.time)[0], sign) < near && m.time < 1.0 {
                m.time += 0.001;
            }
            let shape = m.shape(m.time);
            assert!((0.8..0.99).contains(&shape), "{shape} at {}", m.time);
        }
    }

    #[test]
    fn turning_round_starts_where_it_was() {
        let half = morph().back().from(0.5);
        assert!((half.way() - 0.5).abs() < 0.05, "{}", half.way());
    }

    #[test]
    fn it_is_smeared_only_while_it_moves() {
        let solid = |time, shutter| {
            let mut m = morph();
            m.time = time;
            let pm = m.paint(48.0, (72.0, 192.0), 1.0, shutter).unwrap();
            pm.pixels().iter().filter(|p| p.alpha() > 200).count()
        };
        assert!(solid(0.06, SHUTTER) * 2 < solid(0.06, 0.0));
        assert_eq!(solid(0.0, SHUTTER), solid(0.0, 0.0));
    }

    #[test]
    fn under_hops_a_little_then_leaves() {
        let path: Vec<f64> = (0..=28)
            .map(|i| under(f64::from(i) / 100.0, true, 40.0))
            .collect();
        let hop = path.iter().copied().fold(0.0, f64::min);
        assert!((-8.0..-2.0).contains(&hop), "hop of {hop}");
        assert_eq!((path[0], path[28]), (0.0, 40.0));
        assert!(under(0.5, false, 40.0).abs() < 1.0);
    }

    #[test]
    fn the_front_leaves_first_and_springs_past_its_place() {
        let mut m = morph();
        let edges = |m: &Morph| {
            let l = &m.lines(48.0, m.time)[0];
            let x = |f: fn(f64, f64) -> f64, s| l.iter().map(|p| p[0]).fold(s, f);
            (x(f64::min, 1e9), x(f64::max, -1e9))
        };
        let start = edges(&m);
        m.time = 0.04;
        let early = edges(&m);
        assert!(early.1 - start.1 > 10.0 && early.0 - start.0 < 4.0);
        let most = (0..48).fold(0.0, |most: f64, i| {
            m.time = f64::from(i) / 100.0;
            most.max(edges(&m).1)
        });
        assert!(most > 78.0 + 2.0, "no spring, {most}");
        assert!(most < 78.0 + 8.0, "too much, {most}");
    }
}

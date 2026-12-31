//! Unlocking: you go through the lock screen, and behind it the desktop comes
//! into focus while windows, icons and the taskbar land one by one.

use std::collections::HashMap;

use glaze_motion::bar::islands;
use glaze_motion::body::landed;
use glaze_motion::motion::{rest, Kind as Move, Params, Spring, DONE};
use glaze_motion::{shape, sysanim};
use glaze_wm::Rect;
use smithay::backend::renderer::element::texture::TextureRenderElement;
use smithay::backend::renderer::element::{Id, Kind};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::reexports::wayland_server::backend::ObjectId;
use smithay::utils::{Physical, Point, Rectangle, Size};
use sysanim::{Anim, Spring as Soft};

use crate::glass::Glass;
use crate::render::GlazeElement;
use crate::soft::{pixels, Leaf};
use crate::state::GhostSurface;

const SEAT: Soft = Soft::new(0.62, 0.88);
/// Seconds until something that lands is close to its place.
const LANDED: f32 = 0.42;
/// Things nearer than this belong to one icon.
const NEAR: f64 = 8.0;
/// More pieces than this are one piece, or drawing them would take too long.
const MOST: usize = 48;
/// Sizes of the words over each other, which is the blur of their speed.
const COPIES: usize = 12;

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn after(wait: f32) -> Anim {
    let mut a = landed().with(SEAT);
    a.snap(0.0);
    a.later([1.0], wait);
    a
}

struct Window {
    land: Anim,
    way: Way,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Way {
    /// From close to the eye.
    Near,
    /// It fills the screen and comes from behind.
    Full,
    /// Others cover most of it. It would only fly in to vanish behind them, so
    /// it is there once they have landed.
    Under,
}

/// How each of `windows` comes in, which go from back to front, on a screen
/// that is `full` from this size on.
pub fn ways(windows: &[Rect], full: (i32, i32)) -> Vec<Way> {
    const ACROSS: i32 = 24;
    let way = |(i, r): (usize, &Rect)| {
        let above = &windows[i + 1..];
        let seen = (0..ACROSS * ACROSS)
            .filter(|n| {
                let x = r.x + r.w * (2 * (n % ACROSS) + 1) / (2 * ACROSS);
                let y = r.y + r.h * (2 * (n / ACROSS) + 1) / (2 * ACROSS);
                !above
                    .iter()
                    .any(|a| x >= a.x && x < a.right() && y >= a.y && y < a.bottom())
            })
            .count() as i32;
        if 2 * seen < ACROSS * ACROSS {
            Way::Under
        } else if r.w >= full.0 && r.h >= full.1 {
            Way::Full
        } else {
            Way::Near
        }
    };
    windows.iter().enumerate().map(way).collect()
}

struct Piece {
    place: shape::Rect,
    leaf: Leaf,
    land: Anim,
}

/// A taskbar or the desktop's icons, in pieces.
struct Pieces {
    /// An empty column, for the background, and how wide it is.
    back: Option<(f64, f64, Leaf)>,
    parts: Vec<Piece>,
}

struct Screen {
    /// The lock screen as it was last seen, its background last.
    lock: Vec<GhostSurface>,
    picture: Leaf,
    words: Leaf,
    veil: Id,
    layers: HashMap<ObjectId, Pieces>,
}

pub struct Flight {
    lifted: Spring,
    bar: Anim,
    windows: HashMap<String, Window>,
    screens: HashMap<String, Screen>,
    time: f64,
}

/// `r` seen from `size` times as near, on a screen of `w` by `h`.
fn near(r: shape::Rect, size: f64, (w, h): (f64, f64)) -> shape::Rect {
    let at = |v: f64, mid: f64| mid + (v - mid) * size;
    [
        at(r[0], w / 2.0),
        at(r[1], h / 2.0),
        r[2] * size,
        r[3] * size,
    ]
}

/// Paints a window's own elements with its corner at a place.
type Parts<'a> = &'a dyn Fn(&mut GlesRenderer, (f64, f64)) -> Vec<GlazeElement>;

fn still(surfaces: &[GhostSurface], scale: f64) -> Vec<GlazeElement> {
    let element = |s: &GhostSurface| {
        TextureRenderElement::from_static_texture(
            s.id.clone(),
            s.context.clone(),
            Point::<f64, Physical>::from((
                f64::from(s.offset.x) * scale,
                f64::from(s.offset.y) * scale,
            )),
            s.texture.clone(),
            s.scale,
            s.transform,
            None,
            Some(s.src),
            Some(s.size),
            None,
            Kind::Unspecified,
        )
    };
    surfaces
        .iter()
        .map(element)
        .map(GlazeElement::Texture)
        .collect()
}

impl Flight {
    /// `lock` is what each output showed. `windows` go from back to front,
    /// each with the way it comes in.
    pub fn new(
        params: &Params,
        lock: HashMap<String, Vec<GhostSurface>>,
        windows: &[(String, Way)],
    ) -> Option<Flight> {
        if params.core || params.reduced || lock.values().all(Vec::is_empty) {
            return None;
        }
        let mut lifted = rest(0.0);
        params.aim(&mut lifted, Move::Unlock, DONE);
        // However many there are, the last one starts within 0.4 s.
        let flying = windows.iter().filter(|(_, way)| *way == Way::Near).count();
        let gap = (0.28 / flying.max(1) as f32).min(0.09);
        let last = 0.12 + gap * flying.saturating_sub(1) as f32;
        let mut turn = 0.0;
        let windows = windows.iter().map(|(id, way)| {
            let wait = match way {
                // Right behind the lock screen.
                Way::Full => 0.06,
                Way::Near => {
                    turn += 1.0;
                    0.12 + gap * (turn - 1.0)
                }
                Way::Under => last + LANDED,
            };
            let (land, way) = (after(wait), *way);
            (id.clone(), Window { land, way })
        });
        let screen = |lock| Screen {
            lock,
            picture: Leaf::default(),
            words: Leaf::default(),
            veil: Id::new(),
            layers: HashMap::new(),
        };
        Some(Flight {
            lifted,
            bar: after(0.02),
            windows: windows.collect(),
            screens: lock.into_iter().map(|(o, l)| (o, screen(l))).collect(),
            time: 0.0,
        })
    }

    pub fn tick(&mut self, dt: f64) {
        self.time += dt;
        self.lifted.step(dt);
        self.bar.tick(dt as f32);
        for w in self.windows.values_mut() {
            w.land.tick(dt as f32);
        }
        for screen in self.screens.values_mut() {
            screen.picture.tick(dt);
            screen.words.tick(dt);
            for pieces in screen.layers.values_mut() {
                for p in &mut pieces.parts {
                    p.land.tick(dt as f32);
                    p.leaf.tick(dt);
                }
            }
        }
    }

    pub fn done(&self) -> bool {
        let parts = self.screens.values().flat_map(|s| s.layers.values());
        self.lifted.is_settled()
            && !self.bar.moving
            && !self.windows.values().any(|w| w.land.moving)
            && !parts.flat_map(|l| &l.parts).any(|p| p.land.moving)
    }

    /// Size and opacity of a window, while it is on its way.
    pub fn window(&self, id: &str) -> Option<(f64, f64)> {
        let w = self.windows.get(id).filter(|w| w.land.moving)?;
        let land = w.land.val().into();
        Some(match w.way {
            Way::Full => shape::docking(land),
            Way::Near => shape::landing(land, false),
            Way::Under => (1.0, smooth(land * 1.5)),
        })
    }

    /// Whether a window that fills the screen is still on its way. What is
    /// behind it would show around it.
    pub fn covers(&self, id: &str) -> bool {
        self.windows
            .get(id)
            .is_some_and(|w| w.way == Way::Full && w.land.moving)
    }

    /// The lock screen on its way past, above everything on `output`.
    pub fn lock(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &str,
        size: (f64, f64),
        scale: f64,
        out: &mut Vec<GlazeElement>,
    ) {
        let Some(screen) = self.screens.get_mut(output) else {
            return;
        };
        let gone = self.lifted.value / DONE;
        let whole = [0.0, 0.0, size.0, size.1];
        let Some((picture, words)) = screen.lock.split_last() else {
            return;
        };
        let shown = 1.0 - smooth((gone - 0.08) / 0.62);
        if !words.is_empty() && shown > 0.001 {
            let each = 1.0 - (1.0 - shown).powf(1.0 / COPIES as f64);
            let place = |i: usize| {
                let back = i as f64 / (COPIES - 1) as f64;
                let k = 1.0 + 2.2 * gone.max(0.0).powf(1.4) * (1.0 - 0.16 * back);
                let [x, y, w, h] = near(whole, k, size);
                [x, y - 90.0 * gone * k, w, h]
            };
            let places: Vec<_> = (0..COPIES).map(place).collect();
            let parts = still(words, scale);
            out.extend(
                screen
                    .words
                    .stack(renderer, &parts, size, &places, each as f32, scale),
            );
        }
        let shown = 1.0 - smooth(gone / 0.6);
        if shown > 0.001 {
            let parts = still(std::slice::from_ref(picture), scale);
            let place = near(whole, 1.0 + 0.35 * gone, size);
            let leaf = &mut screen.picture;
            out.extend(leaf.draw(
                renderer,
                &parts,
                size,
                place,
                shown as f32,
                crate::soft::RISEN,
                None,
                scale,
            ));
        }
        // Focus comes last, so the windows are seen getting sharp.
        let away = (1.0 - gone).max(0.0);
        let amount = 5.0 * away.powf(0.55);
        if shown < 0.999 && amount > 0.02 {
            let px = |v: f64| (v * scale).round() as i32;
            let area = Rectangle::from_size(Size::from((px(size.0), px(size.1))));
            let veil = Glass::over(screen.veil.clone(), area, amount);
            out.push(GlazeElement::Glass(veil));
        }
    }

    /// How far down a taskbar of height `high` still is.
    pub fn sunk(&self, high: f64) -> f64 {
        f64::from(1.0 - self.bar.val()).max(0.0) * high * 1.3
    }

    /// The layer surface `id` at `at`, taken apart. `parts` draws it with its
    /// corner somewhere. False when it is to be drawn whole.
    #[allow(clippy::too_many_arguments)]
    pub fn layer(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &str,
        id: ObjectId,
        at: shape::Rect,
        bar: bool,
        size: (f64, f64),
        scale: f64,
        parts: Parts,
        out: &mut Vec<GlazeElement>,
    ) -> bool {
        let Some(screen) = self.screens.get_mut(output) else {
            return false;
        };
        let sunk = f64::from(1.0 - self.bar.val()).max(0.0) * at[3] * 1.3;
        let time = self.time as f32;
        let pieces = screen.layers.entry(id).or_insert_with(|| {
            let elements = parts(renderer, (0.0, 0.0));
            let picture = pixels(renderer, &elements, (at[2], at[3]), scale);
            Pieces::new(picture, at, size.0, scale, time)
        });
        if pieces.parts.is_empty() {
            return false;
        }
        for p in pieces.parts.iter_mut().rev() {
            let (k, there) = shape::landing(p.land.val().into(), bar);
            // Already near its place, or it would come in last.
            let k = if bar { 1.0 + (k - 1.0) * 0.4 } else { k };
            let [x, y, w, h] = p.place;
            let place = near([at[0] + x, at[1] + y, w, h], k, size);
            if there <= 0.001 {
                continue;
            }
            let elements = parts(renderer, (-x, -y));
            out.extend(p.leaf.draw(
                renderer,
                &elements,
                (w, h),
                place,
                there as f32,
                crate::soft::RISEN,
                None,
                scale,
            ));
        }
        if let Some((x, wide, leaf)) = &mut pieces.back {
            let elements = parts(renderer, (-*x, 0.0));
            out.extend(leaf.draw(
                renderer,
                &elements,
                (*wide, at[3]),
                [at[0], at[1] + sunk, at[2], at[3]],
                1.0,
                crate::soft::RISEN,
                None,
                scale,
            ));
        }
        true
    }
}

impl Pieces {
    fn new(
        picture: Option<(Vec<u8>, usize)>,
        at: shape::Rect,
        screen: f64,
        scale: f64,
        time: f32,
    ) -> Pieces {
        let (mut back, mut parts) = (None, Vec::new());
        let Some((rgba, width)) = picture else {
            return Pieces { back, parts };
        };
        let (blank, found) = islands(&rgba, width, (NEAR * scale).round() as usize);
        if found.is_empty() || found.len() > MOST {
            return Pieces { back, parts };
        }
        let seen = rgba
            .chunks_exact(width * 4)
            .any(|row| row[blank * 4 + 3] > 0);
        if seen {
            back = Some((blank as f64 / scale, 1.0 / scale, Leaf::default()));
        }
        parts.extend(found.into_iter().map(|b| {
            let place = b.map(|v| v as f64 / scale);
            let mid = at[0] + place[0] + place[2] / 2.0;
            // The middle of the screen first, as on a phone.
            let far = (2.0 * mid / screen - 1.0).abs() as f32;
            Piece {
                place,
                leaf: Leaf::default(),
                land: after((0.03 + 0.17 * far - time).max(0.0)),
            }
        }));
        Pieces { back, parts }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (f64, f64) = (1280.0, 800.0);

    fn flight(fps: f64, secs: f64) -> Flight {
        let mut f = Flight {
            lifted: rest(0.0),
            bar: after(0.02),
            windows: HashMap::from([
                (
                    "a".into(),
                    Window {
                        land: after(0.12),
                        way: Way::Near,
                    },
                ),
                (
                    "b".into(),
                    Window {
                        land: after(0.06),
                        way: Way::Full,
                    },
                ),
            ]),
            screens: HashMap::new(),
            time: 0.0,
        };
        Params::default().aim(&mut f.lifted, Move::Unlock, DONE);
        for _ in 0..(fps * secs) as usize {
            f.tick(1.0 / fps);
        }
        f
    }

    #[test]
    fn it_ends_with_everything_in_its_place() {
        for fps in [30.0, 60.0, 120.0] {
            assert!(!flight(fps, 0.3).done(), "{fps}");
            let f = flight(fps, 4.0);
            assert!(f.done(), "{fps}");
            assert_eq!((f.window("a"), f.covers("b")), (None, false));
            assert!(f.sunk(48.0).abs() < 0.1);
        }
    }

    #[test]
    fn windows_come_from_near_and_full_ones_from_behind() {
        let f = flight(120.0, 0.25);
        assert!(f.window("a").unwrap().0 > 1.0);
        assert!(f.window("b").unwrap().0 < 1.0);
        assert!(f.covers("b") && !f.covers("a"));
    }

    #[test]
    fn a_window_that_others_cover_waits_for_them_in_its_place() {
        let r = Rect::new;
        let all = [
            // Covered by the one in front, shows a strip of it, beside it.
            r(120, 120, 400, 300),
            r(60, 100, 600, 400),
            r(700, 100, 300, 300),
            r(100, 100, 600, 400),
        ];
        let got = ways(&all, (1280, 760));
        assert_eq!(got, [Way::Under, Way::Under, Way::Near, Way::Near]);
        // Two that cover it together do so as well.
        let halves = [r(0, 0, 1280, 760), r(0, 0, 640, 760), r(640, 0, 640, 760)];
        assert_eq!(ways(&halves, (1280, 760))[0], Way::Under);
        assert_eq!(ways(&halves[..1], (1280, 760)), [Way::Full]);

        let mut f = flight(120.0, 0.0);
        let land = after(0.12 + LANDED);
        let way = Way::Under;
        f.windows.insert("c".into(), Window { land, way });
        for _ in 0..48 {
            f.tick(1.0 / 120.0);
        }
        assert_eq!(f.window("c"), Some((1.0, 0.0)));
        assert!(f.window("a").unwrap().1 > 0.99);
    }

    #[test]
    fn it_grows_around_the_middle_of_the_screen() {
        assert_eq!(
            near([640.0, 400.0, 10.0, 10.0], 2.0, SCREEN),
            [640.0, 400.0, 20.0, 20.0]
        );
        assert_eq!(
            near([0.0, 0.0, 1280.0, 800.0], 2.0, SCREEN),
            [-640.0, -400.0, 2560.0, 1600.0]
        );
    }

    #[test]
    fn a_bar_comes_apart_and_a_crowded_one_stays_whole() {
        let mut px = vec![40_u8; 400 * 48 * 4];
        for y in 10..30 {
            for x in [20, 300] {
                px[(y * 400 + x) * 4..(y * 400 + x + 20) * 4].fill(255);
            }
        }
        let at = [0.0, 752.0, 400.0, 48.0];
        let p = Pieces::new(Some((px, 400)), at, 400.0, 1.0, 0.0);
        assert!(p.back.is_some());
        assert_eq!(p.parts.len(), 2);
        assert_eq!(p.parts[0].place, [20.0, 10.0, 20.0, 20.0]);
        assert!(Pieces::new(None, at, 400.0, 1.0, 0.0).parts.is_empty());
    }
}

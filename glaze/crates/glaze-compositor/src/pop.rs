//! Menus, Start, flyouts and notices coming and going, as in the motion
//! preview. While one moves it is painted into a texture and drawn from that,
//! at rest it is drawn as it is.

use glaze_motion::motion::{rest, Kind, Params, Spring, DONE};
use glaze_motion::shape::{self, Slide};
use glaze_motion::sysanim::{Anim, Spring as Soft};
use glaze_wm::anim::RectF;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::utils::{Logical, Rectangle};

use crate::render::GlazeElement;
use crate::soft::Leaf;

/// How a popup comes out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Way {
    /// Out of a fixed point, as a share of its size.
    Grow(f64, f64),
    /// Up from the taskbar, which its bottom edge never leaves.
    Start,
    Slide(Slide),
}

impl Way {
    /// `style` is what the shell asked for. Anything else grows out of the
    /// pointer, or out of the taskbar when it stands on that.
    pub fn new(style: Option<&str>, popup: RectF, pointer: (f64, f64), bar: Option<f64>) -> Way {
        let share = |at: f64, from: f64, len: f64| ((at - from) / len.max(1.0)).clamp(0.0, 1.0);
        let (x, y) = (
            share(pointer.0, popup.x, popup.w),
            share(pointer.1, popup.y, popup.h),
        );
        match style {
            Some("start") => Way::Start,
            Some("slide") => Way::Slide(Slide::Up),
            _ if bar.is_some_and(|b| (popup.y + popup.h - b).abs() < 16.0) => Way::Grow(x, 1.0),
            _ => Way::Grow(x, y),
        }
    }

    fn kind(self, open: bool) -> Kind {
        match (self, open) {
            (Way::Start, true) => Kind::StartOpen,
            (Way::Slide(_), true) => Kind::SlideIn,
            (Way::Slide(_), false) => Kind::SlideOut,
            (Way::Grow(..), true) => Kind::PopupOpen,
            _ => Kind::PopupClose,
        }
    }

    /// Where something that belongs at `g` is, and how much of it shows.
    fn place(self, g: RectF, shown: f64) -> (RectF, f64) {
        let grow = |sx: f64, sy: f64, ax: f64, ay: f64| RectF {
            x: g.x + g.w * (1.0 - sx) * ax,
            y: g.y + g.h * (1.0 - sy) * ay,
            w: g.w * sx,
            h: g.h * sy,
        };
        let opacity = (shown * 1.6).clamp(0.0, 1.0);
        match self {
            Way::Slide(way) => {
                let [x, y, w, h] = shape::slid([g.x, g.y, g.w, g.h], shown, way);
                (RectF { x, y, w, h }, 1.0)
            }
            Way::Start => (grow(1.0, 0.84 + 0.16 * shown, 0.5, 1.0), opacity),
            Way::Grow(ax, ay) => {
                let s = 0.74 + 0.26 * shown;
                (grow(s, s, ax, ay), opacity)
            }
        }
    }
}

pub struct Pop {
    way: Way,
    shown: Spring,
    /// Its content comes in a tenth at a time.
    rows: [Anim; 10],
    closing: bool,
    leaf: Leaf,
}

impl Pop {
    pub fn new(p: &Params, way: Way) -> Pop {
        let mut shown = rest(0.0);
        p.aim(&mut shown, way.kind(true), DONE);
        // Only Start is large enough for that. A menu grows as one piece.
        let from = (way == Way::Start).then_some(1.0);
        let rows = std::array::from_fn(|i| {
            let mut row = Anim::at(0.0).with(Soft::SNAPPY);
            match from.filter(|_| !p.reduced) {
                // Nearest to where it grows from comes first.
                Some(y) => row.later([1.0], (i as f64 / 9.0 - y).abs() as f32 * 0.09),
                None => row.snap(1.0),
            }
            row
        });
        Pop {
            way,
            shown,
            rows,
            closing: false,
            leaf: Leaf::default(),
        }
    }

    /// Turn round from wherever it is, at the speed it has.
    pub fn go(&mut self, p: &Params, open: bool) {
        self.closing = !open;
        let to = if open { DONE } else { 0.0 };
        p.aim(&mut self.shown, self.way.kind(open), to);
    }

    pub fn tick(&mut self, dt: f64) {
        self.shown.step(dt);
        for row in &mut self.rows {
            row.tick(dt as f32);
        }
        if !self.moving() {
            self.leaf.rest();
        }
        self.leaf.tick(dt);
    }

    pub fn moving(&self) -> bool {
        !self.shown.is_settled() || self.rows.iter().any(|r| r.moving)
    }

    /// Closed, and nothing of it is left to see.
    pub fn gone(&self) -> bool {
        self.closing && self.shown.value < 0.004 * DONE
    }

    /// Draw `elements`, a surface laid out at 0, 0, on its way. `surface` is
    /// where that belongs on the output and `g` its part without the shadow.
    /// Nothing is drawn below `end`. Gives the surface's place and opacity.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: &[GlazeElement],
        surface: RectF,
        g: RectF,
        end: Option<f64>,
        scale: f64,
        out: &mut Vec<GlazeElement>,
    ) -> (RectF, f32) {
        let (to, opacity) = self.way.place(g, self.shown.value / DONE);
        let (x0, y0) = to.map_from(&g, surface.x, surface.y);
        let (x1, y1) = to.map_from(&g, surface.x + surface.w, surface.y + surface.h);
        let place = RectF {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        };
        // A plain column just inside the right edge, for what isn't there yet.
        let plain = (g.x + g.w - 6.0 - surface.x) / surface.w.max(1.0);
        out.extend(self.leaf.draw(
            renderer,
            elements,
            (surface.w, surface.h),
            [place.x, place.y, place.w, place.h],
            opacity as f32,
            (
                std::array::from_fn(|i| self.rows[i].val()),
                (26.0 / surface.h.max(1.0)) as f32,
                plain as f32,
            ),
            end,
            scale,
        ));
        (place, opacity as f32)
    }

    pub fn way(&self) -> Way {
        self.way
    }

    /// Drawn behind the taskbar, whose top edge runs on in front of it.
    pub fn from_behind(&self) -> bool {
        self.way == Way::Start
    }
}

/// Where the shell wants live windows in one of its popups.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Previews {
    /// Size of that popup's surface, which tells it from the others.
    pub size: (i32, i32),
    /// Window id and place in the surface.
    pub items: Vec<(String, Rectangle<i32, Logical>)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: RectF = RectF {
        x: 100.0,
        y: 500.0,
        w: 200.0,
        h: 260.0,
    };

    fn run(p: &Params, pop: &mut Pop, seconds: f64) {
        glaze_motion::body::engine(p);
        for _ in 0..(seconds * 120.0) as usize {
            pop.tick(1.0 / 120.0);
        }
    }

    #[test]
    fn a_popup_grows_out_of_what_was_clicked() {
        let bar = Some(760.0);
        assert_eq!(Way::new(None, G, (150.0, 780.0), bar), Way::Grow(0.25, 1.0));
        assert_eq!(Way::new(None, G, (100.0, 500.0), None), Way::Grow(0.0, 0.0));
        assert_eq!(Way::new(Some("start"), G, (0.0, 0.0), bar), Way::Start);
    }

    #[test]
    fn what_stands_on_the_taskbar_stays_on_it() {
        for way in [Way::Start, Way::Grow(0.5, 1.0)] {
            for shown in [0.0, 0.5, 1.0, 1.08] {
                let (r, _) = way.place(G, shown);
                assert!((r.y + r.h - 760.0).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn it_turns_round_without_a_jump_and_lands() {
        let p = Params::default();
        let mut pop = Pop::new(&p, Way::Slide(Slide::Up));
        run(&p, &mut pop, 0.1);
        let before = pop.shown.value;
        assert!(before > 0.0 && before < DONE);
        pop.go(&p, false);
        assert_eq!(pop.shown.value, before);
        run(&p, &mut pop, 0.05);
        pop.go(&p, true);
        run(&p, &mut pop, 2.0);
        assert!(!pop.moving() && !pop.gone() && (pop.shown.value - DONE).abs() < 1.0);
        pop.go(&p, false);
        run(&p, &mut pop, 1.0);
        assert!(pop.gone());
    }
}

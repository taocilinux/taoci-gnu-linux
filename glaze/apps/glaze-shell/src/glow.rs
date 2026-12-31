//! The highlight that glides from row to row under the pointer.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glaze_motion::sysanim::{Anim, Motion, Spring};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{glib, graphene, gsk};

const GLIDE: Spring = Spring::new(0.17, 0.78);
const FADE: Spring = Spring::new(0.10, 1.0);

struct State {
    at: Motion<4>,
    seen: Anim,
}

/// Seconds since the last frame, which `last` keeps.
pub fn step(last: &Cell<Option<i64>>, now: i64) -> f32 {
    match last.replace(Some(now)) {
        Some(last) if last > 0 => ((now - last) as f32 / 1e6).min(0.05),
        _ => 1.0 / 60.0,
    }
}

mod imp {
    use super::*;

    /// Paints the highlight, so moving it lays nothing out again.
    #[derive(Default)]
    pub struct Floor {
        /// Its place and how much it is seen.
        pub look: Cell<([f32; 4], f32)>,
        /// A soft light, and not a plate with edges.
        pub soft: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Floor {
        const NAME: &'static str = "GlazeGlowFloor";
        type Type = super::Floor;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for Floor {}

    impl WidgetImpl for Floor {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let ([x, y, w, h], seen) = self.look.get();
            if seen <= 0.0 || w <= 0.0 || h <= 0.0 {
                return;
            }
            let color = self.obj().color();
            let place = graphene::Rect::new(x, y, w, h);
            if self.soft.get() {
                let full = color.with_alpha(color.alpha() * seen.min(1.0));
                let stops = [(0.0, 1.0), (0.45, 0.55), (1.0, 0.0)].map(|(at, much)| {
                    gsk::ColorStop::new(at, full.with_alpha(full.alpha() * much))
                });
                let middle = graphene::Point::new(x + w / 2.0, y + h / 2.0);
                snapshot.append_radial_gradient(
                    &place,
                    &middle,
                    w / 2.0,
                    h / 2.0,
                    0.0,
                    1.0,
                    &stops,
                );
                return;
            }
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(place, 6.0));
            snapshot.append_color(&color.with_alpha(color.alpha() * seen.min(1.0)), &place);
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Floor(ObjectSubclass<imp::Floor>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

/// Where the light on a letter at `key` is: over it, a little towards the pointer.
fn light(key: &graphene::Rect, pointer: (f32, f32)) -> [f32; 4] {
    const SIZE: f32 = 58.0;
    let mid = |at: f32, len: f32, p: f32| {
        let mid = at + len / 2.0;
        mid + (p - mid) * 0.08 - SIZE / 2.0
    };
    let x = mid(key.x(), key.width(), pointer.0);
    let y = mid(key.y(), key.height(), pointer.1);
    [x, y, SIZE, SIZE]
}

/// A list with its highlight below the rows. Put `root` where the list goes.
#[derive(Clone)]
pub struct Glow {
    pub root: gtk4::Overlay,
    list: gtk4::Widget,
    floor: Floor,
    state: Rc<RefCell<State>>,
    last: Rc<Cell<Option<i64>>>,
}

impl Glow {
    pub fn new(list: &impl IsA<gtk4::Widget>) -> Glow {
        let floor: Floor = glib::Object::new();
        floor.add_css_class("glaze-glow");
        floor.set_overflow(gtk4::Overflow::Hidden);
        let root = gtk4::Overlay::new();
        root.set_child(Some(&floor));
        root.add_overlay(list);
        root.set_measure_overlay(list, true);
        Glow {
            root,
            list: list.clone().upcast(),
            floor,
            state: Rc::new(RefCell::new(State {
                at: Motion::new([0.0; 4]).with(GLIDE).eps(0.05),
                seen: Anim::at(0.0).with(FADE),
            })),
            last: Rc::new(Cell::new(None)),
        }
    }

    /// The button at a point of `root`. The list's own coordinates start
    /// inside its padding, so they are not the same.
    fn button_at(&self, x: f64, y: f64, flags: gtk4::PickFlags) -> Option<gtk4::Widget> {
        let point = graphene::Point::new(x as f32, y as f32);
        let point = self.root.compute_point(&self.list, &point)?;
        let mut at = self.list.pick(point.x().into(), point.y().into(), flags);
        while let Some(w) = at.clone().filter(|w| !w.is::<gtk4::Button>()) {
            at = w.parent().filter(|_| w != self.list);
        }
        at
    }

    /// Go to whatever button of the list the pointer is on.
    pub fn follow(&self) {
        self.root.add_css_class("glaze-glowing");
        let motion = gtk4::EventControllerMotion::new();
        let me = self.clone();
        let under = Rc::new(RefCell::new(None::<gtk4::Widget>));
        let was = under.clone();
        motion.connect_motion(move |_, x, y| {
            let at = me.button_at(x, y, gtk4::PickFlags::DEFAULT);
            if *was.borrow() != at {
                me.go(at.as_ref());
                was.replace(at);
            }
        });
        let me = self.clone();
        motion.connect_leave(move |_| {
            under.replace(None);
            me.go(None);
        });
        self.root.add_controller(motion);
    }

    /// A soft light that leans after the pointer and rests on the letters of
    /// a grid, dimmer on those that lead nowhere.
    pub fn spotlight(&self) {
        self.floor.imp().soft.set(true);
        self.floor.add_css_class("glaze-spotlight");
        let motion = gtk4::EventControllerMotion::new();
        let me = self.clone();
        motion.connect_motion(move |_, x, y| {
            let at = me.button_at(x, y, gtk4::PickFlags::INSENSITIVE);
            let to = at.and_then(|key| {
                let b = key.compute_bounds(&me.floor)?;
                let seen = if key.is_sensitive() { 1.0 } else { 0.4 };
                Some((light(&b, (x as f32, y as f32)), seen))
            });
            me.head(to);
        });
        let me = self.clone();
        motion.connect_leave(move |_| me.head(None));
        self.root.add_controller(motion);
    }

    /// Go to `row`, or fade out with `None`.
    pub fn go(&self, row: Option<&gtk4::Widget>) {
        let place = row.and_then(|r| r.compute_bounds(&self.floor));
        self.head(place.map(|b| ([b.x(), b.y(), b.width(), b.height()], 1.0)));
    }

    /// On its way to a place, and to how much of it is seen there.
    fn head(&self, to: Option<([f32; 4], f32)>) {
        {
            let mut s = self.state.borrow_mut();
            match to {
                Some((to, seen)) => {
                    if s.seen.val() < 0.05 {
                        s.at.jump(to);
                    } else {
                        s.at.go(to);
                    }
                    s.seen.set(seen);
                }
                None => s.seen.set(0.0),
            }
        }
        self.place();
        if self.last.replace(self.last.get().or(Some(0))).is_some() {
            return;
        }
        let me = self.clone();
        self.root
            .add_tick_callback(move |_, clock| me.tick(clock.frame_time()));
    }

    /// The row was chosen: out and in again.
    pub fn blink(&self) {
        let mut s = self.state.borrow_mut();
        s.seen.snap(0.0);
        s.seen.set(1.0);
        drop(s);
        self.place();
    }

    fn tick(&self, now: i64) -> glib::ControlFlow {
        let dt = step(&self.last, now);
        let moving = {
            let mut s = self.state.borrow_mut();
            s.at.tick(dt) | s.seen.tick(dt)
        };
        self.place();
        if moving {
            glib::ControlFlow::Continue
        } else {
            self.last.set(None);
            glib::ControlFlow::Break
        }
    }

    fn place(&self) {
        let s = self.state.borrow();
        self.floor.imp().look.set((s.at.x, s.seen.val()));
        self.floor.queue_draw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_stays_with_its_letter() {
        let key = graphene::Rect::new(100.0, 48.0, 60.0, 48.0);
        let middle = |p| {
            let [x, y, w, h] = light(&key, p);
            (x + w / 2.0, y + h / 2.0)
        };
        assert_eq!(middle((130.0, 72.0)), (130.0, 72.0));
        let (x, y) = middle((160.0, 96.0));
        assert!(x > 130.0 && x < 134.0 && y > 72.0 && y < 75.0);
    }
}

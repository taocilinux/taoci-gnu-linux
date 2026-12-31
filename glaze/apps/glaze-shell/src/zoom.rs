//! Start's app list and its letters in one place. The list zooms out into the
//! letters and back in at the one that was picked, which stays under the
//! pointer's letter the whole way.

use std::cell::{Cell, RefCell};

use glaze_motion::sysanim::{Anim, Spring};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{glib, graphene};

const ZOOM: Spring = Spring::new(0.34, 0.80);
/// The list when it is all the way out, and the letters before they are in.
const FAR: f32 = 0.45;
const NEAR: f32 = 1.9;

/// How to draw one of the two: scale, shift and opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    scale: f32,
    x: f32,
    y: f32,
    seen: f32,
}

/// The list and the letters at `out`, 0 for the list and 1 for the letters.
/// `head` is the letter in the list and `key` the same one in the grid.
fn looks(out: f32, head: (f32, f32), key: (f32, f32)) -> [Look; 2] {
    let mix = |a: f32, b: f32| a + (b - a) * out;
    let at = (mix(head.0, key.0), mix(head.1, key.1));
    let look = |scale: f32, own: (f32, f32), seen: f32| Look {
        scale,
        x: at.0 - own.0 * scale,
        y: at.1 - own.1 * scale,
        seen: seen.clamp(0.0, 1.0),
    };
    [
        look(mix(1.0, FAR), head, 1.0 - out * 1.5),
        look(mix(NEAR, 1.0), key, out * 1.6 - 0.5),
    ]
}

mod imp {
    use super::*;

    pub struct Zoom {
        pub out: RefCell<Anim>,
        pub head: Cell<(f32, f32)>,
        pub key: Cell<(f32, f32)>,
        pub last: Cell<Option<i64>>,
    }

    impl Default for Zoom {
        fn default() -> Self {
            Zoom {
                out: RefCell::new(Anim::at(0.0).with(ZOOM)),
                head: Cell::default(),
                key: Cell::default(),
                last: Cell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Zoom {
        const NAME: &'static str = "GlazeZoom";
        type Type = super::Zoom;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for Zoom {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Zoom {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let obj = self.obj();
            let (Some(list), Some(letters)) = (obj.first_child(), obj.last_child()) else {
                return;
            };
            let looks = looks(self.out.borrow().val(), self.head.get(), self.key.get());
            for (child, look) in [list, letters].iter().zip(looks) {
                if look.seen <= 0.0 {
                    continue;
                }
                snapshot.save();
                snapshot.translate(&graphene::Point::new(look.x, look.y));
                snapshot.scale(look.scale, look.scale);
                snapshot.push_opacity(f64::from(look.seen));
                obj.snapshot_child(child, snapshot);
                snapshot.pop();
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    pub struct Zoom(ObjectSubclass<imp::Zoom>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Zoom {
    pub fn new(list: &impl IsA<gtk4::Widget>, letters: &impl IsA<gtk4::Widget>) -> Self {
        let me: Self = glib::Object::new();
        list.set_parent(&me);
        letters.set_parent(&me);
        me.set_overflow(gtk4::Overflow::Hidden);
        me.settle();
        me
    }

    /// Are the letters there, or on their way?
    pub fn is_out(&self) -> bool {
        self.imp().out.borrow().goal() > 0.5
    }

    /// Zoom to the letters or the list, around the middles of `head` in the
    /// list and `key` in the letters.
    pub fn go(&self, out: bool, head: &gtk4::Widget, key: &gtk4::Widget) {
        let middle = |w: &gtk4::Widget| {
            let b = w.compute_bounds(self)?;
            Some((b.x() + b.width() / 2.0, b.y() + b.height() / 2.0))
        };
        let imp = self.imp();
        if let (Some(h), Some(k)) = (middle(head), middle(key)) {
            imp.head.set(h);
            imp.key.set(k);
        }
        imp.out.borrow_mut().set(f32::from(u8::from(out)));
        self.settle();
        if imp.last.replace(imp.last.get().or(Some(0))).is_none() {
            self.add_tick_callback(|me, clock| me.tick(clock.frame_time()));
        }
    }

    /// Back to the list at once.
    pub fn reset(&self) {
        self.imp().out.borrow_mut().snap(0.0);
        self.settle();
        self.queue_draw();
    }

    /// Only the one that is wanted takes clicks and the keyboard.
    fn settle(&self) {
        let out = self.is_out();
        for (child, on) in [(self.first_child(), !out), (self.last_child(), out)] {
            if let Some(child) = child {
                child.set_can_target(on);
                child.set_can_focus(on);
            }
        }
    }

    fn tick(&self, now: i64) -> glib::ControlFlow {
        let imp = self.imp();
        let dt = crate::glow::step(&imp.last, now);
        let moving = imp.out.borrow_mut().tick(dt);
        self.queue_draw();
        if moving {
            glib::ControlFlow::Continue
        } else {
            imp.last.set(None);
            glib::ControlFlow::Break
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letter_stays_in_one_place_in_both() {
        let (head, key) = ((136.0, 400.0), (100.0, 220.0));
        for step in 0..=10 {
            let [list, letters] = looks(step as f32 / 10.0, head, key);
            let at = |l: Look, own: (f32, f32)| (l.x + own.0 * l.scale, l.y + own.1 * l.scale);
            let (a, b) = (at(list, head), at(letters, key));
            assert!((a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01);
        }
    }

    #[test]
    fn at_rest_only_one_is_seen_and_as_it_is() {
        let [list, letters] = looks(0.0, (10.0, 20.0), (30.0, 40.0));
        let still = |seen| Look {
            scale: 1.0,
            x: 0.0,
            y: 0.0,
            seen,
        };
        assert_eq!((list, letters.seen), (still(1.0), 0.0));
        let [list, letters] = looks(1.0, (10.0, 20.0), (30.0, 40.0));
        assert_eq!((list.seen, letters), (0.0, still(1.0)));
    }
}

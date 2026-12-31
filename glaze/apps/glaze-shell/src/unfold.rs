//! A submenu's card, which springs out of the row it belongs to.

use std::cell::{Cell, RefCell};

use glaze_motion::sysanim::{Anim, Spring};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{glib, graphene};

const OUT: Spring = Spring::new(0.26, 0.74);
const AWAY: Spring = Spring::new(0.16, 1.0);

mod imp {
    use super::*;

    pub struct Unfold {
        pub out: RefCell<Anim>,
        /// The point it comes out of: a share of its width, and pixels down.
        pub from: Cell<(f32, f32)>,
        pub last: Cell<Option<i64>>,
    }

    impl Default for Unfold {
        fn default() -> Self {
            Unfold {
                out: RefCell::new(Anim::at(0.0).with(OUT)),
                from: Cell::default(),
                last: Cell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Unfold {
        const NAME: &'static str = "GlazeUnfold";
        type Type = super::Unfold;
        type ParentType = gtk4::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for Unfold {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Unfold {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let obj = self.obj();
            let Some(child) = obj.first_child() else {
                return;
            };
            let out = self.out.borrow().val();
            let (x, y) = self.from.get();
            let at = graphene::Point::new(x * obj.width() as f32, y);
            let size = 0.8 + 0.2 * out;
            snapshot.save();
            snapshot.translate(&at);
            snapshot.scale(size, size);
            snapshot.translate(&graphene::Point::new(-at.x(), -at.y()));
            snapshot.push_opacity(f64::from((out * 1.6).clamp(0.0, 1.0)));
            obj.snapshot_child(&child, snapshot);
            snapshot.pop();
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    pub struct Unfold(ObjectSubclass<imp::Unfold>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Unfold {
    pub fn new(card: &impl IsA<gtk4::Widget>, from: (f32, f32), instant: bool) -> Self {
        let me: Self = glib::Object::new();
        me.imp().from.set(from);
        card.set_parent(&me);
        if instant {
            me.imp().out.borrow_mut().snap(1.0);
        } else {
            me.go(1.0, OUT);
        }
        me
    }

    /// Go back into the row, and then out of `from`.
    pub fn leave(&self, from: &gtk4::Box, instant: bool) {
        self.set_can_target(false);
        if instant {
            from.remove(self);
        } else {
            self.go(0.0, AWAY);
        }
    }

    pub fn is_leaving(&self) -> bool {
        !self.can_target()
    }

    fn go(&self, to: f32, spring: Spring) {
        let imp = self.imp();
        imp.out.borrow_mut().set_with(to, spring);
        if imp.last.replace(imp.last.get().or(Some(0))).is_some() {
            return;
        }
        self.add_tick_callback(|me, clock| {
            let imp = me.imp();
            let dt = crate::glow::step(&imp.last, clock.frame_time());
            let moving = imp.out.borrow_mut().tick(dt);
            me.queue_draw();
            if moving {
                return glib::ControlFlow::Continue;
            }
            imp.last.set(None);
            if me.is_leaving() {
                if let Some(cols) = me.parent().and_downcast::<gtk4::Box>() {
                    cols.remove(me);
                }
            }
            glib::ControlFlow::Break
        });
    }
}

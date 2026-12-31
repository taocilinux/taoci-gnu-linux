//! Start's icon rail, which springs open over the list. What is in it is laid
//! out once at its full width, so a frame only moves the edge.

use std::cell::{Cell, RefCell};

use glaze_motion::sysanim::{Anim, Spring};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{glib, graphene};

const OUT: Spring = Spring::new(0.34, 0.70);
const BACK: Spring = Spring::new(0.28, 0.80);
/// More of it than is needed, for the swing past its place.
const SPARE: i32 = 32;

mod imp {
    use super::*;

    pub struct Drawer {
        pub edge: RefCell<Anim>,
        /// Closed and open width.
        pub widths: Cell<(i32, i32)>,
        pub open: Cell<bool>,
        /// The last frame while it moves. It is as wide as it can get then.
        pub last: Cell<Option<i64>>,
    }

    impl Default for Drawer {
        fn default() -> Self {
            Drawer {
                edge: RefCell::new(Anim::at(0.0).with(OUT)),
                widths: Cell::default(),
                open: Cell::default(),
                last: Cell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Drawer {
        const NAME: &'static str = "GlazeDrawer";
        type Type = super::Drawer;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for Drawer {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Drawer {
        fn measure(&self, side: gtk4::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let (shut, open) = self.widths.get();
            if side == gtk4::Orientation::Vertical {
                let child = self.obj().last_child();
                return child.map_or((0, 0, -1, -1), |c| {
                    let (min, natural, ..) = c.measure(side, open);
                    (min, natural, -1, -1)
                });
            }
            let wide = self.open.get() || self.last.get().is_some();
            let w = if wide { open + SPARE } else { shut };
            (w, w, -1, -1)
        }

        fn size_allocate(&self, _: i32, height: i32, _: i32) {
            let open = self.widths.get().1;
            for (child, w) in [
                (self.obj().first_child(), open + SPARE),
                (self.obj().last_child(), open),
            ] {
                if let Some(c) = child {
                    c.allocate(w, height, -1, None);
                }
            }
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let obj = self.obj();
            let (Some(plate), Some(items)) = (obj.first_child(), obj.last_child()) else {
                return;
            };
            let (shut, open) = self.widths.get();
            let out = self.edge.borrow().val();
            let w = shut as f32 + (open - shut) as f32 * out;
            snapshot.push_clip(&graphene::Rect::new(0.0, 0.0, w, obj.height() as f32));
            if out > 0.001 {
                snapshot.push_opacity(f64::from((out * 4.0).clamp(0.0, 1.0)));
                obj.snapshot_child(&plate, snapshot);
                snapshot.pop();
            }
            obj.snapshot_child(&items, snapshot);
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Drawer(ObjectSubclass<imp::Drawer>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Drawer {
    pub fn new(items: &impl IsA<gtk4::Widget>, shut: i32, open: i32) -> Self {
        let me: Self = glib::Object::new();
        me.imp().widths.set((shut, open));
        // Or what is too wide for it would still take clicks.
        me.set_overflow(gtk4::Overflow::Hidden);
        let plate = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        plate.add_css_class("glaze-start-rail");
        plate.add_css_class("glaze-rail-open");
        plate.set_can_target(false);
        plate.set_parent(&me);
        items.set_parent(&me);
        me
    }

    pub fn is_open(&self) -> bool {
        self.imp().open.get()
    }

    pub fn set_open(&self, open: bool) {
        let imp = self.imp();
        if imp.open.replace(open) == open {
            return;
        }
        let (to, spring) = if open { (1.0, OUT) } else { (0.0, BACK) };
        imp.edge.borrow_mut().set_with(to, spring);
        if imp.last.replace(imp.last.get().or(Some(0))).is_none() {
            self.queue_resize();
            self.add_tick_callback(|me, clock| {
                let imp = me.imp();
                let dt = crate::glow::step(&imp.last, clock.frame_time());
                let moving = imp.edge.borrow_mut().tick(dt);
                me.queue_draw();
                if moving {
                    glib::ControlFlow::Continue
                } else {
                    imp.last.set(None);
                    // Closed, the list beside it gets the clicks again.
                    me.queue_resize();
                    glib::ControlFlow::Break
                }
            });
        }
    }
}

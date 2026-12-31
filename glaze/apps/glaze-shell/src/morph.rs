//! Start and search are one sheet of glass. It stretches from the height of
//! one to that of the other with a spring, its free edges bending like
//! something wet, while one page melts into the next.

use std::cell::{Cell, RefCell};

use glaze_motion::sysanim::{Anim, Spring};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib, graphene, gsk};

const STRETCH: Spring = Spring::new(0.40, 0.68);
const MELT: Spring = Spring::new(0.30, 1.0);
/// How far the free edge bends at most, and for a speed of 1 px/s.
const BEND: (f32, f32) = (20.0, 0.007);
/// How much a page stretches along with the glass.
const GIVE: f32 = 0.6;
const RADIUS: f32 = 9.0;

/// The outline of the glass, `w` wide, from its free edge at `top` down to
/// `bottom`. The middle of that edge is `bend` ahead of its corners.
fn outline(w: f32, top: f32, bottom: f32, bend: f32) -> gsk::Path {
    let r = RADIUS.min((bottom - top) / 2.0).max(0.0);
    let waist = w - bend.abs() * 0.5;
    let b = gsk::PathBuilder::new();
    b.move_to(0.0, bottom);
    b.line_to(0.0, top + r);
    b.quad_to(0.0, top, r, top);
    b.quad_to(w / 2.0, top - 2.0 * bend, w - r, top);
    b.quad_to(w, top, w, top + r);
    b.quad_to(2.0 * waist - w, (top + bottom) / 2.0, w, bottom);
    b.close();
    b.to_path()
}

mod imp {
    use super::*;

    pub struct Morph {
        /// Width, and the height of each page.
        pub size: Cell<(i32, [i32; 2])>,
        /// It hangs from its top, for a taskbar up there.
        pub hangs: Cell<bool>,
        pub page: Cell<usize>,
        pub height: RefCell<Anim>,
        /// 0 is all the first page, 1 all the second.
        pub melt: RefCell<Anim>,
        pub last: Cell<Option<i64>>,
    }

    impl Default for Morph {
        fn default() -> Self {
            Morph {
                size: Cell::default(),
                hangs: Cell::default(),
                page: Cell::default(),
                height: RefCell::new(Anim::at(0.0).with(STRETCH).eps(0.1)),
                melt: RefCell::new(Anim::at(0.0).with(MELT)),
                last: Cell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Morph {
        const NAME: &'static str = "GlazeMorph";
        type Type = super::Morph;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for Morph {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl Morph {
        /// Top and bottom of `h` out of the full height.
        pub fn span(&self, h: f32) -> (f32, f32) {
            let full = self.obj().height() as f32;
            if self.hangs.get() {
                (0.0, h)
            } else {
                (full - h, full)
            }
        }

        fn bend(&self) -> f32 {
            let v = self.height.borrow().v[0] * BEND.1;
            // Eases into its most, so that it never stops dead.
            BEND.0 * (v / BEND.0).tanh()
        }
    }

    impl WidgetImpl for Morph {
        fn measure(&self, side: gtk4::Orientation, _: i32) -> (i32, i32, i32, i32) {
            // Always the taller one, so the popup itself never resizes.
            let (w, [a, b]) = self.size.get();
            let want = match side {
                gtk4::Orientation::Horizontal => w,
                _ => a.max(b),
            };
            for child in self.obj().children() {
                child.measure(side, -1);
            }
            (want, want, -1, -1)
        }

        fn size_allocate(&self, width: i32, _: i32, _: i32) {
            let kids = self.obj().children();
            let [plate, pages @ ..] = kids.as_slice() else {
                return;
            };
            let moved = |y: f32| gsk::Transform::new().translate(&graphene::Point::new(0.0, y));
            // Behind the bent edge there has to be glass too.
            let bend = self.bend().abs().ceil();
            let (top, bottom) = self.span(self.height.borrow().val());
            let (top, bottom) = if self.hangs.get() {
                (top, bottom + bend)
            } else {
                (top - bend, bottom)
            };
            let tall = (bottom - top).round().max(1.0) as i32;
            plate.allocate(width, tall, -1, Some(moved(top)));
            for (page, h) in pages.iter().zip(self.size.get().1) {
                let (top, _) = self.span(h as f32);
                page.allocate(width, h, -1, Some(moved(top)));
            }
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let obj = self.obj();
            let kids = obj.children();
            let [plate, pages @ ..] = kids.as_slice() else {
                return;
            };
            if self.last.get().is_none() {
                obj.snapshot_child(plate, snapshot);
                obj.snapshot_child(&pages[self.page.get()], snapshot);
                return;
            }
            let (w, tall) = (obj.width() as f32, self.height.borrow().val());
            let (top, bottom) = self.span(tall);
            let hangs = self.hangs.get();
            let path = if hangs {
                outline(w, -bottom, -top, self.bend())
            } else {
                outline(w, top, bottom, self.bend())
            };
            let flip = |snapshot: &gtk4::Snapshot| {
                if hangs {
                    snapshot.scale(1.0, -1.0);
                }
            };
            snapshot.save();
            flip(snapshot);
            snapshot.push_fill(&path, gsk::FillRule::Winding);
            flip(snapshot);
            obj.snapshot_child(plate, snapshot);
            let melt = self.melt.borrow().val().clamp(0.0, 1.0);
            let foot = if hangs { top } else { bottom };
            for (i, page) in pages.iter().enumerate() {
                // The old one is all but gone when the new one comes.
                let there = if i == 1 { melt } else { 1.0 - melt };
                let there = ((there - 0.45) / 0.55).max(0.0);
                if there <= 0.0 {
                    continue;
                }
                let own = self.size.get().1[i].max(1) as f32;
                snapshot.save();
                snapshot.translate(&graphene::Point::new(0.0, foot));
                snapshot.scale(1.0, 1.0 + (tall / own - 1.0) * GIVE);
                snapshot.translate(&graphene::Point::new(0.0, -foot));
                snapshot.push_opacity(f64::from(there));
                obj.snapshot_child(page, snapshot);
                snapshot.pop();
                snapshot.restore();
            }
            snapshot.pop();
            flip(snapshot);
            let line = gdk::RGBA::new(1.0, 1.0, 1.0, 0.10);
            snapshot.append_stroke(&path, &gsk::Stroke::new(1.0), &line);
            snapshot.restore();
        }
    }
}

glib::wrapper! {
    pub struct Morph(ObjectSubclass<imp::Morph>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Morph {
    /// `plate` is what the pages lie on. The first page shows.
    pub fn new(plate: &gtk4::Widget, pages: [&gtk4::Widget; 2], hangs: bool) -> Self {
        let me: Self = glib::Object::new();
        me.imp().hangs.set(hangs);
        plate.set_can_target(false);
        plate.set_parent(&me);
        pages[0].set_parent(&me);
        pages[1].set_parent(&me);
        pages[1].set_child_visible(false);
        me
    }

    fn children(&self) -> Vec<gtk4::Widget> {
        std::iter::successors(self.first_child(), |c| c.next_sibling()).collect()
    }

    pub fn page(&self) -> usize {
        self.imp().page.get()
    }

    /// Whether the glass is there, `y` from the top.
    pub fn covers(&self, y: f64) -> bool {
        let imp = self.imp();
        let (top, bottom) = imp.span(imp.height.borrow().val());
        y >= f64::from(top) && y <= f64::from(bottom)
    }

    pub fn set_sizes(&self, width: i32, heights: [i32; 2]) {
        let imp = self.imp();
        imp.size.set((width, heights));
        if imp.last.get().is_none() {
            imp.height.borrow_mut().snap(heights[self.page()] as f32);
        }
        self.queue_resize();
    }

    /// Go to a page, at once when `jump` is set.
    pub fn show(&self, page: usize, jump: bool) {
        let imp = self.imp();
        let before = imp.page.replace(page);
        let to = imp.size.get().1[page] as f32;
        for (i, child) in self.children().iter().skip(1).enumerate() {
            child.set_can_target(i == page);
            if i == page {
                child.set_child_visible(true);
            }
        }
        if jump || crate::menu::still() || !self.is_mapped() {
            imp.height.borrow_mut().snap(to);
            imp.melt.borrow_mut().snap(page as f32);
            self.landed();
            return;
        }
        if before == page {
            return;
        }
        // Turns round where it is, with the speed it has.
        imp.height.borrow_mut().set_with(to, STRETCH);
        imp.melt.borrow_mut().set_with(page as f32, MELT);
        if imp.last.replace(imp.last.get().or(Some(0))).is_some() {
            return;
        }
        self.add_tick_callback(|me, clock| {
            let imp = me.imp();
            if imp.last.get().is_none() {
                return glib::ControlFlow::Break;
            }
            let dt = crate::glow::step(&imp.last, clock.frame_time());
            let moving = imp.height.borrow_mut().tick(dt) | imp.melt.borrow_mut().tick(dt);
            if moving {
                me.queue_allocate();
                me.queue_draw();
                glib::ControlFlow::Continue
            } else {
                me.landed();
                glib::ControlFlow::Break
            }
        });
    }

    fn landed(&self) {
        self.imp().last.set(None);
        for (i, child) in self.children().iter().skip(1).enumerate() {
            child.set_child_visible(i == self.page());
        }
        self.queue_allocate();
        self.queue_draw();
    }
}

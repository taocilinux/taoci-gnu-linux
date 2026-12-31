//! The lock screen in small, drawn by the locker's own code. What is on it
//! can be taken and put somewhere else, and the clock pulled by its corner into
//! another size and format.
//!
//! Everything has a place, and a distance to it that a spring takes away. A
//! new place adds to that distance, so nothing ever jumps or loses its speed.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use glaze_common::config::{GlazeConfig, LockFormat, LockPosition, LOCK_CLOCK_SIZES};
use glaze_core_shell::draw::Painter;
use glaze_lock_ui::{self as locker, Area, Bit, Layout, Look, Note, Soft, Tint, View};
use glaze_motion::sysanim::{Anim, Motion, Speed, Spring};
use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, gio, glib, graphene, gsk};
use tiny_skia::Pixmap;

/// The least room it takes, and what it asks for.
const LEAST: (i32, i32) = (320, 260);
const WANTED: (i32, i32) = (640, 480);
/// Around the screen; below it are the tools.
const AROUND: f32 = 22.0;
const BELOW: f32 = 60.0;
/// Around the options, which are no wider than this.
const GAP: f32 = 12.0;
const SHEET: i32 = 620;
/// Frame around a part, in pixels of the widget.
const MARGIN: f32 = 7.0;
const RADIUS: f32 = 9.0;
/// How near the pointer has to be to a corner to take it.
const REACH: f32 = 14.0;
/// How near a part has to be to a line to stay on it.
const SNAP: f32 = 8.0;
/// And how far it has to be pulled to leave it.
const LEAVE: f32 = 13.0;
/// How much nearer the pointer has to be to another format to change to it.
const BETTER: f32 = 0.8;
/// The frame goes this far with a pull that changes nothing.
const GIVE: f32 = 34.0;
/// Further than this is a drag.
const SLOP: f64 = 4.0;

const HOME: Spring = Spring::new(0.38, 0.78);
/// The options on their way up and down.
const RISE: Spring = Spring::new(0.40, 0.80);
const CATCH: Spring = Spring::new(0.24, 0.82);
const FADE: Spring = Spring::new(0.22, 1.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Clock,
    /// The date and the user's text. They move with the clock.
    Text,
    Sheet,
}

/// How the user has it now, to be saved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Made {
    pub clock_at: Option<[f64; 2]>,
    pub sheet_at: Option<[f64; 2]>,
    pub size: f64,
    pub format: LockFormat,
}

/// The largest size with the sides of `screen` that has room.
fn fit(screen: (f32, f32), room: (f32, f32)) -> (f32, f32) {
    let k = (room.0 / screen.0).min(room.1 / screen.1).max(0.01);
    ((screen.0 * k).round(), (screen.1 * k).round())
}

/// `size` made large enough to fill all of `room`, in its middle.
fn cover(room: &graphene::Rect, size: (f32, f32)) -> graphene::Rect {
    let k = (room.width() / size.0).max(room.height() / size.1);
    let (w, h) = (size.0 * k, size.1 * k);
    graphene::Rect::new((room.width() - w) / 2.0, (room.height() - h) / 2.0, w, h)
}

/// Whether options that take `room` cover less of something between `top` and
/// `bottom` when they come from above. `whole` is the height of it all.
fn from_above(top: f32, bottom: f32, room: f32, whole: f32) -> bool {
    let below = (bottom - (whole - room)).max(0.0);
    (room - top).max(0.0) < below
}

/// Past an edge things follow less and less, `most` at the end.
fn rubber(past: f32, most: f32) -> f32 {
    past.signum() * (1.0 - 1.0 / (past.abs() * 0.55 / most + 1.0)) * most
}

/// How far past its last place on the screen the pointer has a part, which
/// gives a little.
fn past(at: f32, size: f32, screen: f32) -> f32 {
    let (least, most) = (size / 2.0, (screen - size / 2.0).max(size / 2.0));
    rubber(at - at.clamp(least, most), screen * 0.25)
}

/// The line, and the middle that puts the part on it, nearest to `at`.
fn catch(at: f32, near: f32, lines: &[(f32, f32)]) -> Option<(f32, f32)> {
    let far = |l: &(f32, f32)| (l.1 - at).abs();
    let best = lines.iter().min_by(|a, b| far(a).total_cmp(&far(b)))?;
    (far(best) < near).then_some(*best)
}

/// A share of the screen, short enough to read in the file.
fn share(at: f32, screen: f32) -> f64 {
    let v = f64::from(at / screen).clamp(0.0, 1.0);
    (v * 10_000.0).round() / 10_000.0
}

/// Width and height of the clock's block in one format, at some sizes.
type Stops = Vec<(LockFormat, Vec<(f32, [f32; 2])>)>;

/// The format and size whose block is nearest to `want`. The format changes
/// only when another one is clearly nearer.
fn nearest(stops: &Stops, now: LockFormat, want: [f32; 2]) -> (LockFormat, f32) {
    let mut best = (f32::MAX, now, 1.0);
    for (format, sizes) in stops {
        for pair in sizes.windows(2) {
            let ((from, a), (to, b)) = (pair[0], pair[1]);
            let way = [b[0] - a[0], b[1] - a[1]];
            let long = (way[0] * way[0] + way[1] * way[1]).max(0.001);
            let t = ((want[0] - a[0]) * way[0] + (want[1] - a[1]) * way[1]) / long;
            let t = t.clamp(0.0, 1.0);
            let off = [want[0] - a[0] - way[0] * t, want[1] - a[1] - way[1] * t];
            let far = off[0].hypot(off[1]) * if *format == now { BETTER } else { 1.0 };
            if far < best.0 {
                best = (far, *format, from + (to - from) * t);
            }
        }
    }
    (best.1, best.2)
}

/// What takes long to load. It outlives the page.
struct Kit {
    painter: Painter,
    avatar: Option<Pixmap>,
    back: gdk::Texture,
    /// The picture as it is behind the login.
    soft: gdk::Texture,
    /// The same, darker, as large as the page it lies on.
    around: gdk::Texture,
    tint: Tint,
    /// What `back` and `avatar` were made for.
    look: Look,
    size: (u32, u32),
    whole: (u32, u32),
}

thread_local! {
    static KIT: RefCell<Option<Kit>> = const { RefCell::new(None) };
}

fn texture(pm: &Pixmap) -> gdk::Texture {
    gdk::MemoryTexture::new(
        pm.width() as i32,
        pm.height() as i32,
        gdk::MemoryFormat::R8g8b8a8Premultiplied,
        &glib::Bytes::from(pm.data()),
        pm.width() as usize * 4,
    )
    .upcast()
}

/// What the screen lies on. Made once, since scaling it on every frame costs
/// more than everything that moves.
fn surroundings(soft: &Pixmap, whole: (u32, u32)) -> Pixmap {
    let mut pm = glaze_core_shell::draw::new_pixmap(whole.0 as i32, whole.1 as i32);
    let size = (soft.width() as f32, soft.height() as f32);
    let room = graphene::Rect::new(0.0, 0.0, pm.width() as f32, pm.height() as f32);
    let r = cover(&room, size);
    let k = r.width() / size.0;
    let paint = tiny_skia::PixmapPaint {
        quality: tiny_skia::FilterQuality::Bilinear,
        ..Default::default()
    };
    let to = tiny_skia::Transform::from_row(k, 0.0, 0.0, k, r.x(), r.y());
    pm.draw_pixmap(0, 0, soft.as_ref(), &paint, to, None);
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let shade = glaze_core_shell::draw::Rgba(0, 0, 0, 115);
    glaze_core_shell::draw::fill(&mut pm, 0.0, 0.0, w, h, shade);
    pm
}

/// Something on the screen, and how it is drawn.
struct Sprite {
    /// The picture, and the space around the thing in it as shares of its size.
    picture: Option<(gdk::Texture, [f32; 2])>,
    /// The one before, while it fades.
    old: Option<(gdk::Texture, [f32; 2])>,
    mix: Anim,
    /// What the picture was made of.
    made: String,
    size: [f32; 2],
    /// Where it belongs, as x, y, width and height.
    place: [f32; 4],
    off: Motion<4>,
    seen: Anim,
}

impl Sprite {
    fn new(place: [f32; 4]) -> Self {
        Sprite {
            picture: None,
            old: None,
            mix: Anim::at(1.0).with(FADE).eps(0.005),
            made: String::new(),
            size: [0.0; 2],
            place,
            off: Motion::new([0.0; 4]).with(HOME).eps(0.05),
            seen: Anim::at(0.0).with(FADE).eps(0.005),
        }
    }

    /// Where it is seen.
    fn now(&self) -> Area {
        let at = |i: usize| self.place[i] + self.off.x[i];
        Area {
            x: at(0),
            y: at(1),
            w: at(2).max(1.0),
            h: at(3).max(1.0),
        }
    }

    /// Give it another place. It is there at once, or glides from where it is
    /// seen, with the speed it has.
    fn put(&mut self, place: [f32; 4], glide: Option<Spring>) {
        if let Some(spring) = glide {
            self.off.spring = spring;
            for (i, to) in place.iter().enumerate() {
                self.off.x[i] += self.place[i] - to;
            }
            self.off.moving = true;
        }
        self.place = place;
    }

    /// `v` more speed, in pixels of the screen a second.
    fn push(&mut self, v: [f32; 2]) {
        self.off.v[0] += v[0];
        self.off.v[1] += v[1];
        self.off.moving = true;
    }

    fn dress(&mut self, made: String, size: [f32; 2], picture: gdk::Texture, space: [f32; 2]) {
        // The same at another size doesn't fade.
        if self.made != made && self.picture.is_some() {
            self.old = self.picture.take();
            self.mix.snap(0.0);
            self.mix.set(1.0);
        }
        (self.made, self.size) = (made, size);
        self.picture = Some((picture, space));
    }

    fn tick(&mut self, dt: f32) -> bool {
        let moving = self.off.tick(dt) | self.seen.tick(dt) | self.mix.tick(dt);
        if !self.mix.moving {
            self.old = None;
        }
        moving
    }

    fn snapshot(&self, snapshot: &gtk::Snapshot, k: f32) {
        let a = self.now();
        let seen = self.seen.val().clamp(0.0, 1.0);
        if seen <= 0.0 {
            return;
        }
        let draw = |(picture, space): &(gdk::Texture, [f32; 2])| {
            let (x, y) = (space[0] * a.w, space[1] * a.h);
            let at = graphene::Rect::new(
                (a.x - x) * k,
                (a.y - y) * k,
                (a.w + 2.0 * x) * k,
                (a.h + 2.0 * y) * k,
            );
            snapshot.append_texture(picture, &at);
        };
        if seen < 1.0 {
            snapshot.push_opacity(seen.into());
        }
        match (&self.old, &self.picture) {
            (Some(old), Some(new)) => {
                snapshot.push_cross_fade(self.mix.val().clamp(0.0, 1.0).into());
                draw(old);
                snapshot.pop();
                draw(new);
                snapshot.pop();
            }
            (_, Some(new)) => draw(new),
            _ => {}
        }
        if seen < 1.0 {
            snapshot.pop();
        }
    }
}

fn four(a: Area) -> [f32; 4] {
    [a.x, a.y, a.w, a.h]
}

enum Hold {
    /// Pressed, not moved yet.
    Press { corner: bool },
    Move {
        /// Middle of the part when it was taken.
        from: [f32; 2],
        /// Where the pointer has it now.
        raw: [f32; 2],
        /// The last line it was on, on each side, and whether it still is.
        lines: [Option<(f32, f32)>; 2],
        on: [bool; 2],
        pull: [Anim; 2],
    },
    Size {
        stops: Stops,
        /// What of the block stays: a side or its middle, and its top.
        stays: [f32; 2],
        /// 1 when the block grows to the right of that, -1 to the left. Half
        /// of it is there if it stays in its middle.
        side: f32,
        half: bool,
        /// The corner when it was taken.
        corner: [f32; 2],
        /// Keeps a block that was moved by hand from growing around its middle.
        moved: bool,
    },
}

mod imp {
    use super::*;

    /// Who is told about something the user did.
    type Hook<T> = RefCell<Option<Box<dyn Fn(T)>>>;

    pub struct Stage {
        pub cfg: RefCell<GlazeConfig>,
        /// Logical size of the screen it stands for.
        pub screen: Cell<(f32, f32)>,
        pub(super) clock: RefCell<Vec<(Bit, Sprite)>>,
        pub(super) sheet: RefCell<Sprite>,
        pub(super) hold: RefCell<Option<Hold>>,
        /// How far the frame is ahead of the clock it is pulled off.
        pub(super) give: RefCell<Motion<2>>,
        pub(super) speed: RefCell<Speed>,
        pub(super) flush: Cell<LockPosition>,
        /// How much of the login is seen: the blurred picture.
        pub(super) deep: RefCell<Anim>,
        pub begun: Cell<(f64, f64)>,
        pub part: Cell<Part>,
        pub over: Cell<Option<Part>>,
        /// How much of the frames is seen.
        pub seen: RefCell<Anim>,
        pub last: Cell<Option<i64>>,
        /// The pictures have to be drawn again before the next frame.
        pub stale: Cell<bool>,
        pub turn: Cell<u32>,
        /// A part was clicked, or what is around them.
        pub on_pick: Hook<Option<Part>>,
        /// What stands below the screen.
        pub(super) tools: RefCell<Option<gtk::Widget>>,
        /// The options, which come up over it.
        pub(super) sheet_box: RefCell<Option<gtk::Widget>>,
        pub(super) up: Cell<bool>,
        /// How high they are, and where their top edge is.
        pub(super) tall: Cell<f32>,
        pub(super) top: RefCell<Anim>,
        /// What must not be covered by them.
        pub(super) keep: Cell<Option<Part>>,
        pub(super) on_down: RefCell<Option<Box<dyn Fn()>>>,
        pub on_change: Hook<Made>,
        pub size: Cell<(i32, i32)>,
        pub save: RefCell<Option<glib::SourceId>>,
    }

    impl Default for Stage {
        fn default() -> Self {
            Stage {
                cfg: RefCell::default(),
                screen: Cell::new((1280.0, 800.0)),
                clock: RefCell::default(),
                sheet: RefCell::new(Sprite::new([0.0; 4])),
                give: RefCell::new(Motion::new([0.0; 2]).with(HOME).eps(0.1)),
                speed: RefCell::default(),
                flush: Cell::new(LockPosition::Center),
                deep: RefCell::new(Anim::at(0.0).with(Spring::new(0.42, 1.0)).eps(0.004)),
                hold: RefCell::default(),
                begun: Cell::default(),
                part: Cell::new(Part::Clock),
                over: Cell::default(),
                seen: RefCell::new(Anim::at(0.0).with(FADE).eps(0.005)),
                last: Cell::default(),
                stale: Cell::new(true),
                turn: Cell::default(),
                on_pick: RefCell::default(),
                tools: RefCell::default(),
                sheet_box: RefCell::default(),
                up: Cell::default(),
                tall: Cell::default(),
                top: RefCell::new(Anim::at(0.0).with(RISE).eps(0.2)),
                keep: Cell::default(),
                on_down: RefCell::default(),
                on_change: RefCell::default(),
                size: Cell::default(),
                save: RefCell::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Stage {
        const NAME: &'static str = "GlazeLockStage";
        type Type = super::Stage;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Stage {
        fn dispose(&self) {
            let children = [self.tools.take(), self.sheet_box.take()];
            children.iter().flatten().for_each(|c| c.unparent());
        }
    }

    impl WidgetImpl for Stage {
        fn measure(&self, side: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            match side {
                gtk::Orientation::Horizontal => (LEAST.0, WANTED.0, -1, -1),
                _ => (LEAST.1, WANTED.1, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            self.obj().place(width, height);
            if self.size.replace((width, height)) != (width, height) {
                self.stale.set(true);
                self.obj().load();
            }
        }

        fn unmap(&self) {
            // Leaving the page saves what the keys did.
            self.obj().flush();
            self.parent_unmap();
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            if self.stale.replace(false) {
                obj.draw();
            }
            let all = graphene::Rect::new(0.0, 0.0, obj.width() as f32, obj.height() as f32);
            // The picture itself, far out of focus, is what it lies on.
            snapshot.push_clip(&all);
            KIT.with_borrow(|kit| {
                if let Some(kit) = kit {
                    snapshot.append_texture(&kit.around, &all);
                }
            });
            let (x, y, w, h) = obj.field();
            snapshot.save();
            snapshot.translate(&graphene::Point::new(x, y));
            let full = graphene::Rect::new(0.0, 0.0, w, h);
            let shape = gsk::RoundedRect::from_rect(full, RADIUS);
            snapshot.push_rounded_clip(&shape);
            KIT.with_borrow(|kit| match kit {
                Some(kit) => {
                    let deep = self.deep.borrow().val().clamp(0.0, 1.0);
                    if deep < 1.0 {
                        snapshot.append_texture(&kit.back, &full);
                    }
                    if deep > 0.0 {
                        snapshot.push_opacity(deep.into());
                        snapshot.append_texture(&kit.soft, &full);
                        snapshot.pop();
                    }
                }
                None => snapshot.append_color(&gdk::RGBA::new(0.12, 0.12, 0.11, 1.0), &full),
            });
            let k = obj.scale();
            for (_, piece) in self.clock.borrow().iter() {
                piece.snapshot(snapshot, k);
            }
            self.sheet.borrow().snapshot(snapshot, k);
            obj.draw_lines(snapshot);
            obj.draw_frames(snapshot);
            snapshot.pop();
            snapshot.restore();
            for child in [&self.tools, &self.sheet_box] {
                if let Some(child) = &*child.borrow() {
                    obj.snapshot_child(child, snapshot);
                }
            }
            snapshot.pop();
        }
    }
}

glib::wrapper! {
    pub struct Stage(ObjectSubclass<imp::Stage>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Stage {
    pub fn new(cfg: &GlazeConfig, monitor: Option<gdk::Monitor>) -> Self {
        let me: Self = glib::Object::new();
        let imp = me.imp();
        imp.cfg.replace(cfg.clone());
        if let Some(g) = monitor.map(|m| m.geometry()) {
            if g.width() > 0 && g.height() > 0 {
                imp.screen.set((g.width() as f32, g.height() as f32));
            }
        }
        me.set_hexpand(true);
        me.set_vexpand(true);
        me.set_overflow(gtk::Overflow::Hidden);
        me.set_focusable(true);
        me.add_css_class("fs-stage");
        me.update_property(&[
            gtk::accessible::Property::Label("Lock screen"),
            gtk::accessible::Property::Description(
                "Arrow keys move what is picked, plus and minus change the size of the clock.",
            ),
        ]);
        me.listen();
        me
    }

    /// What stands below the screen, and the options that come up over it.
    pub fn furnish(&self, tools: &impl IsA<gtk::Widget>, sheet: &impl IsA<gtk::Widget>) {
        let imp = self.imp();
        tools.set_parent(self);
        sheet.set_parent(self);
        sheet.set_child_visible(false);
        imp.tools.replace(Some(tools.clone().upcast()));
        imp.sheet_box.replace(Some(sheet.clone().upcast()));
    }

    /// Told when the options are down and out of sight.
    pub fn connect_down(&self, f: impl Fn() + 'static) {
        self.imp().on_down.replace(Some(Box::new(f)));
    }

    /// Bring the options up, without covering `keep`, or put them away.
    pub fn raise(&self, up: bool, keep: Option<Part>) {
        let imp = self.imp();
        imp.keep.set(keep.filter(|_| up));
        imp.up.set(up);
        // The login is only seen on a picture that is out of focus.
        let deep = f32::from(u8::from(imp.keep.get() == Some(Part::Sheet)));
        imp.deep.borrow_mut().set(deep);
        if let (true, Some(sheet)) = (up, &*imp.sheet_box.borrow()) {
            if !sheet.is_child_visible() {
                sheet.set_child_visible(true);
                // Far below: it starts from the edge it is put at.
                *imp.top.borrow_mut() = Anim::at(f32::MAX).with(RISE).eps(0.2);
            }
        }
        if !up {
            self.aim(self.height() as f32);
        }
        self.queue_allocate();
        self.wake();
    }

    pub fn raised(&self) -> bool {
        self.imp().up.get()
    }

    /// Where the screen lies: x, y, width and height.
    fn field(&self) -> (f32, f32, f32, f32) {
        let (w, h) = self.scale_size();
        let x = (self.width() as f32 - w) / 2.0;
        let y = (self.height() as f32 - BELOW + AROUND - h) / 2.0;
        (x.round(), y.round(), w, h)
    }

    fn scale_size(&self) -> (f32, f32) {
        let screen = self.imp().screen.get();
        let room = (
            self.width() as f32 - 2.0 * AROUND,
            self.height() as f32 - AROUND - BELOW,
        );
        fit(screen, room)
    }

    /// The place of what is not drawn by the stage itself.
    fn place(&self, w: i32, h: i32) {
        let imp = self.imp();
        let at = |x: f32, y: f32| gsk::Transform::new().translate(&graphene::Point::new(x, y));
        if let Some(tools) = &*imp.tools.borrow() {
            let (_, size) = tools.preferred_size();
            let x = ((w - size.width()) / 2) as f32;
            let y = h as f32 - (BELOW + size.height() as f32) / 2.0;
            tools.allocate(size.width(), size.height(), -1, Some(at(x, y.round())));
        }
        if let Some(sheet) = imp
            .sheet_box
            .borrow()
            .as_ref()
            .filter(|s| s.is_child_visible())
        {
            let wide = (w - 2 * GAP as i32).min(SHEET);
            let wide = wide.max(sheet.measure(gtk::Orientation::Horizontal, -1).0);
            let (least, wanted, ..) = sheet.measure(gtk::Orientation::Vertical, wide);
            let tall = wanted.min((h as f32 * 0.6) as i32).max(least);
            imp.tall.set(tall as f32);
            self.aim(h as f32);
            let at = at(((w - wide) / 2) as f32, imp.top.borrow().val());
            sheet.allocate(wide, tall, -1, Some(at));
            self.wake();
        }
    }

    /// Send the options where they belong, in a widget `h` high.
    fn aim(&self, h: f32) {
        let imp = self.imp();
        let tall = imp.tall.get();
        let mut top = imp.top.borrow_mut();
        let kept = imp.keep.get().and_then(|part| self.frame(part));
        let above = match kept {
            Some(f) => {
                let y = self.field().1 + f.y;
                from_above(y, y + f.h, tall + 2.0 * GAP, h)
            }
            // Away the way they came.
            None => !imp.up.get() && top.goal() < (h - tall) / 2.0,
        };
        let out = if above { -tall - GAP } else { h + GAP };
        if top.val() == f32::MAX {
            *top = Anim::at(out).with(RISE).eps(0.2);
        }
        top.set(match (imp.up.get(), above) {
            (false, _) => out,
            (true, true) => GAP,
            (true, false) => h - tall - GAP,
        });
    }

    pub fn connect_pick(&self, f: impl Fn(Option<Part>) + 'static) {
        self.imp().on_pick.replace(Some(Box::new(f)));
    }

    pub fn connect_change(&self, f: impl Fn(Made) + 'static) {
        self.imp().on_change.replace(Some(Box::new(f)));
    }

    /// Mark a part, as when its settings are opened.
    pub fn mark(&self, part: Part) {
        self.imp().part.set(part);
        self.queue_draw();
        self.wake();
    }

    /// Show these settings. What moves because of them goes there.
    pub fn show(&self, cfg: &GlazeConfig) {
        self.imp().cfg.replace(cfg.clone());
        self.refresh();
    }

    /// Show something that isn't saved yet.
    pub fn try_out(&self, change: impl FnOnce(&mut GlazeConfig)) {
        change(&mut self.imp().cfg.borrow_mut());
        self.refresh();
    }

    fn refresh(&self) {
        self.imp().stale.set(true);
        self.load();
        self.queue_draw();
    }

    /// Pixels of the widget to one of the screen.
    fn scale(&self) -> f32 {
        (self.scale_size().0 / self.imp().screen.get().0).max(0.01)
    }

    /// Size of the pictures.
    fn pixels(&self) -> (u32, u32) {
        let s = self.scale_factor();
        let (w, h) = self.scale_size();
        ((w * s as f32) as u32, (h * s as f32) as u32)
    }

    /// Get the background, and the fonts the first time, without holding up
    /// the window.
    fn load(&self) {
        let size = self.pixels();
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        let look = Look::new(&self.imp().cfg.borrow());
        let turn = self.imp().turn.get().wrapping_add(1);
        self.imp().turn.set(turn);
        let s = self.scale_factor();
        let whole = ((self.width() * s) as u32, (self.height() * s) as u32);
        let same = |k: &Kit| (k.size, k.whole) == (size, whole) && k.look.same_background(&look);
        if KIT.with_borrow(|k| k.as_ref().is_some_and(same)) {
            return;
        }
        let first = KIT.with_borrow(Option::is_none);
        let face = locker::FACE * self.scale() * self.scale_factor() as f32;
        let job = gio::spawn_blocking(move || {
            let back = locker::background(&look, size.0, size.1);
            let avatar = locker::avatar(face as u32);
            let soft = Soft::new(&back).at(1.0);
            let tint = Tint::of(&back);
            let around = surroundings(&soft, whole);
            let back = (back, soft, around);
            (first.then(Painter::new), avatar, back, tint, look)
        });
        let me = self.downgrade();
        glib::spawn_future_local(async move {
            let Ok((painter, avatar, (back, soft, around), tint, look)) = job.await else {
                return;
            };
            // Only the newest request is shown.
            let Some(me) = me.upgrade().filter(|me| me.imp().turn.get() == turn) else {
                return;
            };
            KIT.with_borrow_mut(|kit| {
                let painter = painter.or_else(|| kit.take().map(|k| k.painter));
                *kit = Some(Kit {
                    painter: painter.unwrap_or_default(),
                    avatar,
                    back: texture(&back),
                    soft: texture(&soft),
                    around: texture(&around),
                    tint,
                    look,
                    size,
                    whole,
                });
            });
            me.imp().stale.set(true);
            me.queue_draw();
        });
    }

    /// Put everything where the settings say, and draw what looks different.
    fn draw(&self) {
        self.arrange(Some(HOME));
        self.wake();
    }

    fn with_view<T>(&self, f: impl FnOnce(&View) -> T) -> T {
        let now = glib::DateTime::now_local();
        let say = |f: &str| {
            let text = now.as_ref().ok().and_then(|n| n.format(f).ok());
            text.map(|t| t.trim().replace("  ", " "))
                .unwrap_or_default()
        };
        let time = say(if self.imp().cfg.borrow().panel.clock_24h {
            "%H:%M"
        } else {
            "%l:%M"
        });
        let date = say("%A %e %B");
        let user = glib::real_name().to_string_lossy().into_owned();
        f(&View {
            time: &time,
            date: &date,
            user: &user,
            typed: 0,
            note: &Note::None,
            caps_lock: false,
            shift: 0.0,
        })
    }

    /// Lay out the screen. Things glide to their places, or are there at once.
    /// What another format or side moves glides in any case.
    fn arrange(&self, glide: Option<Spring>) {
        let imp = self.imp();
        let screen = imp.screen.get();
        // Pixels of the pictures to one of the screen.
        let k = self.scale() * self.scale_factor() as f32;
        let hold = imp.hold.borrow();
        let held = match &*hold {
            Some(Hold::Move { raw, .. }) => Some((imp.part.get(), *raw)),
            _ => None,
        };
        let sizing = matches!(*hold, Some(Hold::Size { .. }));
        let held_look = Look::new(&imp.cfg.borrow());
        KIT.with_borrow_mut(|kit| {
            let Some(kit) = kit else { return };
            let look = held_look.tinted(kit.tint);
            self.with_view(|view| {
                let painter = &mut kit.painter;
                let lines = locker::clock_lines(painter, &look, screen, view);
                let block = locker::clock_area(&lines);
                // Pulled off the screen it gives a little.
                let over = match (held, block) {
                    (Some((part, raw)), Some(b)) if part != Part::Sheet => {
                        [past(raw[0], b.w, screen.0), past(raw[1], b.h, screen.1)]
                    }
                    _ => [0.0; 2],
                };
                let (format, turned) = {
                    let cfg = imp.cfg.borrow();
                    let turned = imp.flush.replace(look.flush()) != look.flush();
                    (cfg.lock.clock_format, turned)
                };
                let mut all = imp.clock.borrow_mut();
                for line in &lines {
                    let mut place = four(line.area);
                    place[0] += over[0];
                    place[1] += over[1];
                    let i = all.iter().position(|(bit, _)| *bit == line.bit);
                    let i = i.unwrap_or_else(|| {
                        all.push((line.bit, Sprite::new(place)));
                        all.len() - 1
                    });
                    let piece = &mut all[i].1;
                    let shape = if line.bit.is_time() {
                        Some(format)
                    } else {
                        None
                    };
                    let made = format!("{} {shape:?} {}", line.text, look.lettering());
                    let other = piece.made != made;
                    piece.put(place, glide.or((other || turned).then_some(HOME)));
                    piece.seen.set(1.0);
                    let size = [line.area.w, line.area.h];
                    // One that is only pulled larger is drawn anew at the end.
                    if other || (!sizing && piece.size != size) {
                        let (pm, whole) = locker::piece(painter, &look, line, k);
                        let space = [
                            (line.area.x - whole.x) / line.area.w.max(1.0),
                            (line.area.y - whole.y) / line.area.h.max(1.0),
                        ];
                        piece.dress(made, size, texture(&pm), space);
                    }
                }
                for (bit, piece) in all.iter_mut() {
                    if !lines.iter().any(|l| l.bit == *bit) {
                        piece.seen.set(0.0);
                    }
                }

                let room = locker::clock_room(painter, &look, screen, view);
                let at = Layout::new(screen, &look, room).login;
                let mut sheet = imp.sheet.borrow_mut();
                let mut place = four(at);
                let mut glide = glide;
                if let Some((Part::Sheet, raw)) = held {
                    // It gets out of the clock's way when it is let go.
                    let size = [at.w, at.h];
                    let screen = [screen.0, screen.1];
                    for i in 0..2 {
                        let last = (screen[i] - size[i] / 2.0).max(size[i] / 2.0);
                        let middle = raw[i].clamp(size[i] / 2.0, last);
                        place[i] = middle + past(raw[i], size[i], screen[i]) - size[i] / 2.0;
                    }
                } else {
                    // Pushed along it stays at the clock, but from one side of
                    // it to another is a way to go.
                    let far = (place[0] - sheet.place[0]).hypot(place[1] - sheet.place[1]);
                    glide = glide.or((far > 14.0).then_some(HOME));
                }
                let made = format!("{} {}", view.user, look.papers());
                if sheet.made != made || sheet.size != [at.w, k] {
                    let face = kit.avatar.as_ref();
                    let pm = locker::login(painter, &look, face, at.w, k, view);
                    let space = [locker::AROUND / at.w, locker::AROUND / at.h];
                    if sheet.made.is_empty() {
                        sheet.place = place;
                    }
                    sheet.dress(made, [at.w, k], texture(&pm), space);
                }
                sheet.put(place, glide);
                sheet.seen.set(1.0);
            });
        });
    }

    /// Run until everything is still.
    fn wake(&self) {
        let imp = self.imp();
        if imp.last.replace(imp.last.get().or(Some(0))).is_some() {
            return;
        }
        self.add_tick_callback(|me, clock| {
            let imp = me.imp();
            let now = clock.frame_time();
            let dt = match imp.last.replace(Some(now)) {
                Some(last) if last > 0 => ((now - last) as f32 / 1e6).min(0.05),
                _ => 1.0 / 60.0,
            };
            let mut moving = imp.seen.borrow_mut().tick(dt);
            moving |= imp.deep.borrow_mut().tick(dt);
            moving |= imp.give.borrow_mut().tick(dt);
            if let Some(Hold::Move { pull, .. }) = &mut *imp.hold.borrow_mut() {
                for p in pull {
                    moving |= p.tick(dt);
                }
            }
            for (_, piece) in imp.clock.borrow_mut().iter_mut() {
                moving |= piece.tick(dt);
            }
            moving |= imp.sheet.borrow_mut().tick(dt);
            let rises = imp.top.borrow_mut().tick(dt);
            if rises {
                me.queue_allocate();
            } else if !me.raised() {
                me.lower();
            }
            moving |= rises;
            me.queue_draw();
            if moving {
                glib::ControlFlow::Continue
            } else {
                imp.last.set(None);
                glib::ControlFlow::Break
            }
        });
    }

    /// They are down: out of reach of the keys too.
    fn lower(&self) {
        let imp = self.imp();
        let sheet = imp.sheet_box.borrow().clone();
        if let Some(sheet) = sheet.filter(|s| s.is_child_visible()) {
            sheet.set_child_visible(false);
            if let Some(f) = &*imp.on_down.borrow() {
                f();
            }
        }
    }

    /// A place in the widget, on the screen in it.
    fn inside(&self, x: f64, y: f64) -> (f64, f64) {
        let (fx, fy, ..) = self.field();
        (x - f64::from(fx), y - f64::from(fy))
    }

    /// Whether the options or the tools are there.
    fn covered(&self, x: f64, y: f64) -> bool {
        self.pick(x, y, gtk::PickFlags::DEFAULT)
            .is_some_and(|w| &w != self.upcast_ref::<gtk::Widget>())
    }

    /// Where a part is seen on the screen it stands for.
    fn area(&self, part: Part) -> Option<Area> {
        if part == Part::Sheet {
            let sheet = self.imp().sheet.borrow();
            return sheet.picture.is_some().then(|| sheet.now());
        }
        let clock = self.imp().clock.borrow();
        let shown = clock.iter().filter(|(_, p)| p.seen.goal() > 0.0);
        shown.map(|(_, p)| p.now()).reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Area {
                x,
                y,
                w: (a.x + a.w).max(b.x + b.w) - x,
                h: (a.y + a.h).max(b.y + b.h) - y,
            }
        })
    }

    /// The frame of a part, in pixels of the widget.
    fn frame(&self, part: Part) -> Option<Area> {
        let k = self.scale();
        let mut f = self.area(part).map(|a| Area {
            x: a.x * k - MARGIN,
            y: a.y * k - MARGIN,
            w: a.w * k + 2.0 * MARGIN,
            h: a.h * k + 2.0 * MARGIN,
        })?;
        if part != Part::Sheet {
            let [x, y] = self.imp().give.borrow().x;
            if self.left() {
                f.x += x;
                f.w -= x;
            } else {
                f.w += x;
            }
            f.h += y;
        }
        Some(f)
    }

    /// The clock is pulled by its left corner: the one away from the side it
    /// stands on.
    fn left(&self) -> bool {
        match &*self.imp().hold.borrow() {
            Some(Hold::Size { side, .. }) => *side < 0.0,
            _ => self.imp().flush.get() == LockPosition::Right,
        }
    }

    fn corner(&self) -> Option<(f32, f32)> {
        self.frame(Part::Clock)
            .map(|f| (if self.left() { f.x } else { f.x + f.w }, f.y + f.h))
    }

    fn at_corner(&self, x: f64, y: f64) -> bool {
        self.corner()
            .is_some_and(|(cx, cy)| (cx - x as f32).abs() < REACH && (cy - y as f32).abs() < REACH)
    }

    fn part_at(&self, x: f64, y: f64) -> Option<Part> {
        let under = |p| self.frame(p).is_some_and(|f| f.contains(x, y));
        // The sheet lies on top.
        if under(Part::Sheet) {
            return Some(Part::Sheet);
        }
        if self.at_corner(x, y) {
            return Some(Part::Clock);
        }
        if !under(Part::Clock) {
            return None;
        }
        let words = |b: Bit| !b.is_time();
        let below = self.imp().clock.borrow().iter().any(|(bit, piece)| {
            let (a, k) = (piece.now(), self.scale());
            let (x, y) = (x as f32 / k, y as f32 / k);
            words(*bit) && x >= a.x && x < a.x + a.w && y >= a.y - 2.0 && y < a.y + a.h + 2.0
        });
        Some(if below { Part::Text } else { Part::Clock })
    }

    fn listen(&self) {
        let motion = gtk::EventControllerMotion::new();
        let me = self.downgrade();
        let hover = move |x: f64, y: f64| {
            let Some(me) = me.upgrade() else { return };
            let imp = me.imp();
            imp.seen.borrow_mut().set(1.0);
            if imp.hold.borrow().is_none() {
                let covered = me.covered(x, y);
                let (x, y) = me.inside(x, y);
                let part = me.part_at(x, y).filter(|_| !covered);
                imp.over.set(part);
                let left = me.left();
                me.set_cursor_from_name(match part {
                    None => None,
                    Some(Part::Sheet) => Some("grab"),
                    _ if !me.at_corner(x, y) => Some("grab"),
                    _ if left => Some("nesw-resize"),
                    _ => Some("nwse-resize"),
                });
            }
            me.wake();
        };
        let enter = hover.clone();
        motion.connect_enter(move |_, x, y| enter(x, y));
        motion.connect_motion(move |_, x, y| hover(x, y));
        let me = self.downgrade();
        motion.connect_leave(move |_| {
            let Some(me) = me.upgrade() else { return };
            me.imp().over.set(None);
            if me.imp().hold.borrow().is_none() && !me.has_focus() {
                me.imp().seen.borrow_mut().set(0.0);
                me.wake();
            }
        });
        self.add_controller(motion);

        let drag = gtk::GestureDrag::new();
        let me = self.downgrade();
        drag.connect_drag_begin(move |g, x, y| {
            let Some(me) = me.upgrade() else { return };
            if me.covered(x, y) {
                g.set_state(gtk::EventSequenceState::Denied);
                return;
            }
            let (x, y) = me.inside(x, y);
            let Some(part) = me.part_at(x, y) else {
                g.set_state(gtk::EventSequenceState::Denied);
                me.picked(None);
                return;
            };
            g.set_state(gtk::EventSequenceState::Claimed);
            let imp = me.imp();
            me.flush();
            me.grab_focus();
            let corner = part != Part::Sheet && me.at_corner(x, y);
            imp.hold.replace(Some(Hold::Press { corner }));
            imp.begun.set((0.0, 0.0));
            imp.speed.borrow_mut().reset();
            // Touch has no hover.
            imp.seen.borrow_mut().set(1.0);
            me.mark(part);
            me.wake();
        });
        let me = self.downgrade();
        drag.connect_drag_update(move |_, x, y| {
            if let Some(me) = me.upgrade() {
                me.dragged(x, y);
            }
        });
        let me = self.downgrade();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(me) = me.upgrade() {
                me.let_go();
            }
        });
        let me = self.downgrade();
        drag.connect_cancel(move |_, _| {
            if let Some(me) = me.upgrade() {
                me.imp().hold.take();
                me.refresh();
            }
        });
        self.add_controller(drag);

        let keys = gtk::EventControllerKey::new();
        let me = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(me) = me.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let far = if state.contains(gdk::ModifierType::SHIFT_MASK) {
                0.05
            } else {
                0.01
            };
            let step = match key {
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                    me.picked(Some(me.imp().part.get()));
                    return glib::Propagation::Stop;
                }
                gdk::Key::Escape if me.raised() => {
                    me.picked(None);
                    return glib::Propagation::Stop;
                }
                gdk::Key::Left => (-far, 0.0),
                gdk::Key::Right => (far, 0.0),
                gdk::Key::Up => (0.0, -far),
                gdk::Key::Down => (0.0, far),
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                    return me.nudge_size(0.05);
                }
                gdk::Key::minus | gdk::Key::KP_Subtract => return me.nudge_size(-0.05),
                _ => return glib::Propagation::Proceed,
            };
            me.nudge(step)
        });
        self.add_controller(keys);
        self.connect_has_focus_notify(|me| {
            let on = me.has_focus() || me.imp().over.get().is_some();
            me.imp().seen.borrow_mut().set(f32::from(u8::from(on)));
            me.wake();
        });
    }

    /// The size of the clock's block in every format, for the pointer to pick.
    fn stops(&self) -> Stops {
        let imp = self.imp();
        let mut cfg = imp.cfg.borrow().clone();
        let formats = [
            LockFormat::Line,
            LockFormat::Wide,
            LockFormat::Tall,
            LockFormat::Stacked,
        ];
        KIT.with_borrow_mut(|kit| {
            let Some(kit) = kit else { return Vec::new() };
            let (least, most) = LOCK_CLOCK_SIZES;
            formats
                .map(|format| {
                    cfg.lock.clock_format = format;
                    let sizes = (0..=8).filter_map(|i| {
                        let size = least + (most - least) * f64::from(i) / 8.0;
                        cfg.lock.clock_size = size;
                        let look = Look::new(&cfg);
                        let lines = self.with_view(|view| {
                            let at = imp.screen.get();
                            let lines = locker::clock_lines(&mut kit.painter, &look, at, view);
                            locker::clock_area(&lines)
                        });
                        lines.map(|b| (size as f32, [b.w, b.h]))
                    });
                    (format, sizes.collect())
                })
                .into()
        })
    }

    /// Take what was pressed.
    fn take(&self, part: Part, corner: bool) -> Option<Hold> {
        let imp = self.imp();
        let a = self.area(part)?;
        let middle = a.x + a.w / 2.0;
        if !corner {
            self.set_cursor_from_name(Some("grabbing"));
            return Some(Hold::Move {
                from: [middle, a.y + a.h / 2.0],
                raw: [middle, a.y + a.h / 2.0],
                lines: [None; 2],
                on: [false; 2],
                pull: [Anim::at(0.0).with(CATCH), Anim::at(0.0).with(CATCH)],
            });
        }
        let flush = imp.flush.get();
        let moved = imp.cfg.borrow().lock.clock_at.is_some();
        // One that was moved keeps the corner across from the pulled one.
        let half = !moved && flush == LockPosition::Center;
        let side = if flush == LockPosition::Right {
            -1.0
        } else {
            1.0
        };
        let (near, far) = if side > 0.0 {
            (a.x, a.x + a.w)
        } else {
            (a.x + a.w, a.x)
        };
        Some(Hold::Size {
            stops: self.stops(),
            stays: [if half { middle } else { near }, a.y],
            side,
            half,
            corner: [far, a.y + a.h],
            moved,
        })
    }

    /// The pointer is `x`, `y` from where it was pressed.
    fn dragged(&self, x: f64, y: f64) {
        let imp = self.imp();
        let part = imp.part.get();
        let k = self.scale();
        let pressed = match &*imp.hold.borrow() {
            Some(Hold::Press { corner }) => Some(*corner),
            _ => None,
        };
        if let Some(corner) = pressed {
            if x.hypot(y) < SLOP {
                return;
            }
            // What it took to count as a drag is not part of it.
            imp.begun.set((x, y));
            let hold = self.take(part, corner);
            imp.hold.replace(hold);
        }
        let (bx, by) = imp.begun.get();
        let by = [(x - bx) as f32 / k, (y - by) as f32 / k];
        let time = || (glib::monotonic_time() % 1_000_000_000) as f32 / 1e6;
        let size = self.area(part).map_or([0.0; 2], |a| [a.w, a.h]);
        let (sw, sh) = imp.screen.get();
        let mut glide = None;
        let mut push = [0.0; 2];
        let mut lock = imp.cfg.borrow().lock.clone();
        match &mut *imp.hold.borrow_mut() {
            Some(Hold::Move {
                from,
                raw,
                lines,
                on,
                pull,
            }) => {
                let to = [from[0] + by[0], from[1] + by[1]];
                let mut speed = imp.speed.borrow_mut();
                let t = time();
                speed.add(t, to[0], to[1]);
                let (l, r) = locker::column(sw);
                let across = [
                    (sw / 2.0, sw / 2.0),
                    (l, l + size[0] / 2.0),
                    (r, r - size[0] / 2.0),
                ];
                let down = [(sh / 2.0, sh / 2.0)];
                *raw = to;
                for (i, all) in [&across[..], &down[..]].into_iter().enumerate() {
                    let reach = if on[i] { LEAVE } else { SNAP } / k;
                    // Its width changes with the side it stands on. The line
                    // it is on is still the same one.
                    let found = catch(to[i], reach, all);
                    if found.is_some() != on[i] {
                        glide = Some(CATCH);
                        // Stopped by a line it still has its speed, and let
                        // off it gets there with the pointer's.
                        let v = speed.get(t)[i];
                        push[i] = if on[i] { -v } else { v };
                        on[i] = found.is_some();
                        pull[i].set(f32::from(u8::from(on[i])));
                    }
                    if let Some(line) = found {
                        raw[i] = line.1;
                        lines[i] = found;
                    }
                }
                let at = [f64::from(raw[0] / sw), f64::from(raw[1] / sh)];
                match part {
                    Part::Sheet => lock.sheet_at = Some(at),
                    _ => lock.clock_at = Some(at),
                }
            }
            Some(Hold::Size {
                stops,
                stays,
                side,
                half,
                corner,
                moved,
            }) => {
                let at = [corner[0] + by[0], corner[1] + by[1]];
                let double = if *half { 2.0 } else { 1.0 };
                let want = [
                    ((at[0] - stays[0]) * *side * double).max(1.0),
                    (at[1] - stays[1]).max(1.0),
                ];
                let (format, size) = nearest(stops, lock.clock_format, want);
                lock.clock_format = format;
                lock.clock_size = f64::from(size);
                if *moved {
                    let own = |s: &Stops| {
                        let (_, sizes) = s.iter().find(|(f, _)| *f == format)?;
                        let i = sizes.partition_point(|(s, _)| *s < size).max(1);
                        let (a, b) = (sizes.get(i - 1)?, sizes.get(i).or(sizes.last())?);
                        let t = if b.0 > a.0 {
                            (size - a.0) / (b.0 - a.0)
                        } else {
                            0.0
                        };
                        Some([0, 1].map(|i| a.1[i] + (b.1[i] - a.1[i]) * t))
                    };
                    if let Some([w, h]) = own(stops) {
                        lock.clock_at = Some([
                            f64::from((stays[0] + *side * w / 2.0) / sw),
                            f64::from((stays[1] + h / 2.0) / sh),
                        ]);
                    }
                }
            }
            _ => return,
        }
        let sizing = matches!(*imp.hold.borrow(), Some(Hold::Size { .. }));
        imp.cfg.borrow_mut().lock = lock;
        self.arrange(glide);
        if push != [0.0; 2] {
            if part == Part::Sheet {
                imp.sheet.borrow_mut().push(push);
            } else {
                for (_, piece) in imp.clock.borrow_mut().iter_mut() {
                    piece.push(push);
                }
            }
        }
        if sizing {
            self.stretch(by);
        }
        self.queue_draw();
        self.wake();
    }

    /// The frame goes a little towards a pointer that is away from the clock.
    fn stretch(&self, by: [f32; 2]) {
        let imp = self.imp();
        let (Some(Hold::Size { corner, side, .. }), Some(a)) =
            (&*imp.hold.borrow(), self.area(Part::Clock))
        else {
            return;
        };
        let k = self.scale();
        let own = if *side < 0.0 { a.x } else { a.x + a.w };
        // Inwards only as far as the frame is away from the clock.
        let give = |past: f32, out: f32| {
            rubber(past * k, if past * out > 0.0 { GIVE } else { MARGIN * 0.6 })
        };
        imp.give.borrow_mut().jump([
            give(corner[0] + by[0] - own, *side),
            give(corner[1] + by[1] - a.y - a.h, 1.0),
        ]);
    }

    fn let_go(&self) {
        let imp = self.imp();
        let part = imp.part.get();
        let hold = imp.hold.take();
        self.set_cursor_from_name(Some("grab"));
        imp.give.borrow_mut().go_with([0.0; 2], HOME);
        let round = |at: &mut Option<[f64; 2]>| {
            if let Some([x, y]) = at {
                (*x, *y) = (share(*x as f32, 1.0), share(*y as f32, 1.0));
            }
        };
        {
            let lock = &mut imp.cfg.borrow_mut().lock;
            match &hold {
                Some(Hold::Move { raw, .. }) => {
                    let (sw, sh) = imp.screen.get();
                    let Some(a) = self.area(part) else { return };
                    let end = |at: f32, size: f32, screen: f32| {
                        let half = size / 2.0;
                        share(at.clamp(half, (screen - half).max(half)), screen)
                    };
                    let at = Some([end(raw[0], a.w, sw), end(raw[1], a.h, sh)]);
                    match part {
                        Part::Sheet => lock.sheet_at = at,
                        _ => lock.clock_at = at,
                    }
                }
                Some(Hold::Size { .. }) => {
                    lock.clock_size = (lock.clock_size * 100.0).round() / 100.0;
                    round(&mut lock.clock_at);
                }
                // Clicked and not moved.
                Some(Hold::Press { .. }) => return self.picked(Some(part)),
                None => return,
            }
        }
        self.arrange(Some(HOME));
        self.wake();
        self.emit();
    }

    fn picked(&self, part: Option<Part>) {
        if let Some(f) = &*self.imp().on_pick.borrow() {
            f(part);
        }
    }

    fn emit(&self) {
        let lock = self.imp().cfg.borrow().lock.clone();
        if let Some(f) = &*self.imp().on_change.borrow() {
            f(Made {
                clock_at: lock.clock_at,
                sheet_at: lock.sheet_at,
                size: lock.clock_size,
                format: lock.clock_format,
            });
        }
    }

    /// Where a part ends up.
    fn rest(&self, part: Part) -> Option<Area> {
        let area = |p: [f32; 4]| Area {
            x: p[0],
            y: p[1],
            w: p[2],
            h: p[3],
        };
        if part == Part::Sheet {
            return Some(area(self.imp().sheet.borrow().place));
        }
        let look = Look::new(&self.imp().cfg.borrow());
        KIT.with_borrow_mut(|kit| {
            let painter = &mut kit.as_mut()?.painter;
            self.with_view(|view| {
                let lines = locker::clock_lines(painter, &look, self.imp().screen.get(), view);
                locker::clock_area(&lines)
            })
        })
    }

    fn nudge(&self, (dx, dy): (f64, f64)) -> glib::Propagation {
        let part = self.imp().part.get();
        let Some(a) = self.rest(part) else {
            return glib::Propagation::Proceed;
        };
        let (sw, sh) = self.imp().screen.get();
        let to = |at: f32, by: f64, size: f32, screen: f32| {
            let half = size / 2.0;
            let at = at + half + by as f32 * screen;
            share(at.clamp(half, (screen - half).max(half)), screen)
        };
        let at = [to(a.x, dx, a.w, sw), to(a.y, dy, a.h, sh)];
        self.later(|c| match part {
            Part::Sheet => c.lock.sheet_at = Some(at),
            _ => c.lock.clock_at = Some(at),
        })
    }

    fn nudge_size(&self, by: f64) -> glib::Propagation {
        let (least, most) = LOCK_CLOCK_SIZES;
        let size = self.imp().cfg.borrow().lock.clock_size + by;
        let size = (size.clamp(least, most) * 100.0).round() / 100.0;
        self.later(|c| c.lock.clock_size = size)
    }

    /// Show it now, save it once the keys rest.
    fn later(&self, change: impl FnOnce(&mut GlazeConfig)) -> glib::Propagation {
        let imp = self.imp();
        self.try_out(change);
        if let Some(old) = imp.save.take() {
            old.remove();
        }
        let me = self.downgrade();
        let id = glib::timeout_add_local_once(Duration::from_millis(450), move || {
            if let Some(me) = me.upgrade() {
                me.imp().save.take();
                me.emit();
            }
        });
        imp.save.replace(Some(id));
        glib::Propagation::Stop
    }

    /// Save what the keys did, if that is still to do.
    fn flush(&self) {
        if let Some(waiting) = self.imp().save.take() {
            waiting.remove();
            self.emit();
        }
    }

    /// The lines that caught what is held.
    fn draw_lines(&self, snapshot: &gtk::Snapshot) {
        let Some(Hold::Move { lines, pull, .. }) = &*self.imp().hold.borrow() else {
            return;
        };
        let k = self.scale();
        let (w, h) = self.scale_size();
        for (i, line) in lines.iter().enumerate() {
            let there = pull[i].val().clamp(0.0, 1.0);
            let Some((at, _)) = line.filter(|_| there > 0.01) else {
                continue;
            };
            let at = (at * k).round();
            let rect = match i {
                0 => graphene::Rect::new(at - 0.5, 0.0, 1.0, h),
                _ => graphene::Rect::new(0.0, at - 0.5, w, 1.0),
            };
            snapshot.append_color(&gdk::RGBA::new(1.0, 1.0, 1.0, 0.7 * there), &rect);
        }
    }

    /// Thin frames around what can be moved, and the corner of the clock.
    fn draw_frames(&self, snapshot: &gtk::Snapshot) {
        let imp = self.imp();
        let seen = imp.seen.borrow().val().clamp(0.0, 1.0);
        if seen < 0.01 {
            return;
        }
        let block = |p: Part| p == Part::Sheet;
        for part in [Part::Clock, Part::Sheet] {
            let Some(f) = self.frame(part) else { continue };
            let picked = block(imp.part.get()) == block(part);
            let over = imp.over.get().is_some_and(|o| block(o) == block(part));
            let strong = match (picked, over) {
                (true, _) => 0.9,
                (_, true) => 0.65,
                _ => 0.35,
            };
            let white = gdk::RGBA::new(1.0, 1.0, 1.0, strong * seen);
            let rect = graphene::Rect::new(f.x, f.y, f.w, f.h);
            let shape = gsk::RoundedRect::from_rect(rect, RADIUS);
            snapshot.append_border(&shape, &[1.25; 4], &[white; 4]);
        }
        let Some((x, y)) = self.corner() else { return };
        // A thick piece of the frame's own corner.
        let side = if self.left() { 1.0 } else { -1.0 };
        let arc = gsk::PathBuilder::new();
        let (r, long) = (RADIUS, RADIUS + 5.0);
        arc.move_to(x + side * long, y - 0.6);
        arc.line_to(x + side * r, y - 0.6);
        arc.quad_to(x + side * 0.6, y - 0.6, x + side * 0.6, y - r);
        arc.line_to(x + side * 0.6, y - long);
        let pen = gsk::Stroke::new(4.0);
        pen.set_line_cap(gsk::LineCap::Round);
        let white = gdk::RGBA::new(1.0, 1.0, 1.0, seen);
        snapshot.append_stroke(&arc.to_path(), &pen, &white);
    }
}

/// A stage that follows the saved settings of the app it is in.
pub fn follow(app: &super::App) -> Stage {
    let monitor = app
        .window
        .surface()
        .and_then(|s| gtk::prelude::WidgetExt::display(&app.window).monitor_at_surface(&s));
    let stage = Stage::new(&app.cfg(), monitor);
    let weak = stage.downgrade();
    app.on_change
        .borrow_mut()
        .push(Box::new(move |a: &Rc<super::AppInner>| {
            if let Some(stage) = weak.upgrade() {
                stage.show(&a.cfg());
            }
        }));
    stage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_options_come_from_the_side_that_leaves_more_to_see() {
        // A clock at the top, a login at the bottom, a clock in the middle.
        assert!(!from_above(40.0, 200.0, 300.0, 600.0));
        assert!(from_above(420.0, 560.0, 300.0, 600.0));
        assert!(!from_above(200.0, 380.0, 300.0, 600.0));
        assert_eq!(fit((1280.0, 800.0), (640.0, 1000.0)), (640.0, 400.0));
    }

    #[test]
    fn a_part_gives_way_past_the_edge_and_no_more() {
        assert_eq!(past(400.0, 200.0, 1280.0), 0.0);
        let out = past(-900.0, 200.0, 1280.0);
        assert!(out < 0.0 && out > -330.0, "{out}");
    }

    /// The most a moving thing jumps from one frame to the next.
    fn jump(sprite: &mut Sprite, frames: usize) -> f32 {
        let mut most = 0.0f32;
        for _ in 0..frames {
            let was = sprite.now().x;
            sprite.tick(1.0 / 60.0);
            most = most.max((sprite.now().x - was).abs());
        }
        most
    }

    #[test]
    fn a_new_place_is_reached_without_a_jump() {
        let mut s = Sprite::new([0.0, 0.0, 10.0, 10.0]);
        s.put([300.0, 0.0, 10.0, 10.0], Some(HOME));
        assert_eq!(s.now().x, 0.0);
        let first = jump(&mut s, 6);
        // Sent elsewhere on the way, it starts from there with its speed.
        let (x, v) = (s.now().x, s.off.v[0]);
        s.put([-200.0, 0.0, 10.0, 10.0], Some(HOME));
        assert!((s.now().x - x).abs() < 0.01 && s.off.v[0] == v && v > 0.0);
        assert!(jump(&mut s, 120).max(first) < 80.0);
        assert!((s.now().x + 200.0).abs() < 0.1);
    }

    #[test]
    fn the_corner_picks_the_format_and_any_size_of_it() {
        let stops: Stops = vec![
            (
                LockFormat::Line,
                vec![(0.5, [150.0, 80.0]), (1.5, [450.0, 240.0])],
            ),
            (
                LockFormat::Stacked,
                vec![(0.5, [80.0, 150.0]), (1.5, [240.0, 450.0])],
            ),
        ];
        let at = |now, w, h| nearest(&stops, now, [w, h]);
        assert_eq!(at(LockFormat::Line, 300.0, 160.0), (LockFormat::Line, 1.0));
        // Pushed in from the side it becomes the narrow one.
        assert_eq!(at(LockFormat::Line, 130.0, 260.0).0, LockFormat::Stacked);
        // Right between the two it stays what it is.
        assert_eq!(at(LockFormat::Line, 200.0, 200.0).0, LockFormat::Line);
        assert_eq!(at(LockFormat::Stacked, 200.0, 200.0).0, LockFormat::Stacked);
        // A little further out is a little larger.
        let grown = at(LockFormat::Line, 303.0, 161.0).1;
        assert!(grown > 1.0 && grown < 1.02);
    }

    #[test]
    fn the_nearest_line_in_reach_catches() {
        let lines = [(640.0, 640.0), (100.0, 300.0)];
        assert_eq!(catch(632.0, 10.0, &lines), Some((640.0, 640.0)));
        assert_eq!(catch(305.0, 10.0, &lines), Some((100.0, 300.0)));
        assert_eq!(catch(500.0, 10.0, &lines), None);
        assert_eq!(share(320.0, 1280.0), 0.25);
    }
}

// Switches and sliders that move like the ones in the motion preview. The GTK
// control stays below as it is, for the keyboard, screen readers and whoever
// listens to it. glaze-settings includes this file too.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glaze_motion::knob::{Inks, Kind, Knob, ROOM};
use gtk4::prelude::*;
use gtk4::{gdk, glib, graphene};

mod imp {
    use super::*;
    use gtk4::subclass::prelude::*;

    /// Called with the new size.
    type Resized = Box<dyn Fn(i32, i32)>;

    /// Shows a picture that reaches over its own edges by `ROOM`.
    #[derive(Default)]
    pub struct Face {
        pub picture: RefCell<Option<gdk::MemoryTexture>>,
        pub sized: RefCell<Option<Resized>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Face {
        const NAME: &'static str = "GlazeKnobFace";
        type Type = super::Face;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for Face {}

    impl WidgetImpl for Face {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            if let Some(picture) = &*self.picture.borrow() {
                let (w, h) = (self.obj().width() as f32, self.obj().height() as f32);
                let [x, y] = ROOM;
                let area = graphene::Rect::new(-x, -y, w + 2.0 * x, h + 2.0 * y);
                snapshot.append_texture(picture, &area);
            }
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            if let Some(sized) = &*self.sized.borrow() {
                sized(width, height);
            }
        }
    }
}

glib::wrapper! {
    pub struct Face(ObjectSubclass<imp::Face>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

struct Live {
    knob: RefCell<Knob>,
    face: Face,
    last: Cell<Option<i64>>,
    set: Box<dyn Fn(f32)>,
}

impl Live {
    fn paint(&self) {
        #[allow(deprecated)]
        let style = self.face.style_context();
        let ink = |name: &str, or: [u8; 4], alpha: f32| {
            #[allow(deprecated)]
            let c = style.lookup_color(name).map_or(or, |c| {
                [c.red(), c.green(), c.blue(), c.alpha()].map(|v| (v * 255.0).round() as u8)
            });
            [c[0], c[1], c[2], (f32::from(c[3]) * alpha).round() as u8]
        };
        let words = matches!(self.knob.borrow().kind, Kind::Words(..));
        let inks = Inks {
            off: ink("glaze_ink", [243, 239, 230, 255], 0.26),
            lit: ink("glaze_accent", [217, 119, 87, 255], 1.0),
            knob: if words {
                ink("glaze_ink", [243, 239, 230, 255], 0.20)
            } else {
                [250, 248, 243, 255]
            },
            shade: [0, 0, 0, if words { 0 } else { 70 }],
        };
        let k = self.face.scale_factor().max(1);
        let Some(pm) = self.knob.borrow().paint(&inks, k as f32) else {
            return;
        };
        let (w, h) = (pm.width() as i32, pm.height() as i32);
        let bytes = glib::Bytes::from_owned(pm.take());
        let format = gdk::MemoryFormat::R8g8b8a8Premultiplied;
        let picture = gdk::MemoryTexture::new(w, h, format, &bytes, w as usize * 4);
        self.face.imp_picture(picture);
    }

    fn run(self: &Rc<Self>) {
        if !self.face.is_mapped() {
            let mut k = self.knob.borrow_mut();
            while k.moving() && !k.held() {
                k.tick(0.05);
            }
            drop(k);
            self.paint();
            return;
        }
        if self.last.get().is_some() {
            return;
        }
        self.last.set(Some(0));
        let me = Rc::downgrade(self);
        self.face.add_tick_callback(move |_, clock| {
            let Some(me) = me.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let now = clock.frame_time();
            let dt = match me.last.replace(Some(now)) {
                Some(last) if last > 0 => ((now - last) as f32 / 1e6).min(0.05),
                _ => 1.0 / 120.0,
            };
            me.knob.borrow_mut().tick(dt);
            me.paint();
            if me.knob.borrow().moving() {
                glib::ControlFlow::Continue
            } else {
                me.last.set(None);
                glib::ControlFlow::Break
            }
        });
    }
}

impl Face {
    fn imp_picture(&self, picture: gdk::MemoryTexture) {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        *self.imp().picture.borrow_mut() = Some(picture);
        self.queue_draw();
    }

    fn on_size(&self, f: impl Fn(i32, i32) + 'static) {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        *self.imp().sized.borrow_mut() = Some(Box::new(f));
    }
}

/// Tell the springs what the settings say.
pub fn engine(speed: f64, reduced: bool) {
    glaze_motion::body::engine(&glaze_motion::motion::Params {
        speed: speed.clamp(0.25, 4.0),
        reduced,
        ..Default::default()
    });
}

fn live(kind: Kind, share: f32, set: impl Fn(f32) + 'static) -> Rc<Live> {
    let face: Face = glib::Object::new();
    let live = Rc::new(Live {
        knob: RefCell::new(Knob::new(kind, share)),
        face,
        last: Cell::new(None),
        set: Box::new(set),
    });
    let me = Rc::downgrade(&live);
    live.face.connect_map(move |_| {
        if let Some(me) = me.upgrade() {
            me.last.set(None);
            me.paint();
        }
    });
    live
}

/// Let the pointer take hold of it anywhere on `on`.
fn hold(on: &impl IsA<gtk4::Widget>, live: &Rc<Live>) {
    let drag = gtk4::GestureDrag::new();
    drag.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let (a, b, c) = (live.clone(), live.clone(), live.clone());
    drag.connect_drag_begin(move |g, x, _| {
        g.set_state(gtk4::EventSequenceState::Claimed);
        let set = a.knob.borrow_mut().press(x as f32);
        set.into_iter().for_each(&a.set);
        a.run();
    });
    drag.connect_drag_update(move |g, x, _| {
        let from = g.start_point().map_or(0.0, |p| p.0);
        let set = b.knob.borrow_mut().drag((from + x) as f32);
        set.into_iter().for_each(&b.set);
        b.run();
    });
    drag.connect_end(move |_, _| {
        let set = c.knob.borrow_mut().release();
        set.into_iter().for_each(&c.set);
        c.run();
    });
    on.add_controller(drag);
}

fn over(below: &impl IsA<gtk4::Widget>, face: &Face) -> gtk4::Widget {
    let root = gtk4::Overlay::new();
    root.add_css_class("glaze-knob");
    root.set_child(Some(below));
    root.add_overlay(face);
    root.set_valign(gtk4::Align::Center);
    follow(below, &root);
    root.upcast()
}

/// Only `root` is seen, in the state that `control` is in.
fn follow(control: &impl IsA<gtk4::Widget>, root: &gtk4::Overlay) {
    control.set_opacity(0.0);
    for name in ["visible", "sensitive", "tooltip-text"] {
        control
            .bind_property(name, root, name)
            .sync_create()
            .build();
    }
}

/// What to put in place of `switch`.
pub fn switch(switch: &gtk4::Switch) -> gtk4::Widget {
    let share = |s: &gtk4::Switch| f32::from(u8::from(s.is_active()));
    let weak = switch.downgrade();
    let live = live(Kind::Switch, share(switch), move |v| {
        if let Some(s) = weak.upgrade() {
            s.set_active(v > 0.5);
        }
    });
    let [w, h] = glaze_motion::knob::SWITCH;
    live.face.set_size_request(w as i32, h as i32);
    live.face.set_halign(gtk4::Align::Center);
    live.face.set_valign(gtk4::Align::Center);
    switch.set_size_request(w as i32, h as i32);
    let me = live.clone();
    switch.connect_active_notify(move |s| {
        me.knob.borrow_mut().set(share(s));
        me.run();
    });
    hold(&live.face, &live);
    over(switch, &live.face)
}

/// What to put in place of `scale`.
pub fn slider(scale: &gtk4::Scale) -> gtk4::Widget {
    let share = |s: &gtk4::Scale| {
        let a = s.adjustment();
        let wide = (a.upper() - a.lower()).max(f64::EPSILON);
        ((a.value() - a.lower()) / wide) as f32
    };
    let weak = scale.downgrade();
    let live = live(Kind::Rail(200.0), share(scale), move |v| {
        if let Some(s) = weak.upgrade() {
            let a = s.adjustment();
            s.set_value(a.lower() + (a.upper() - a.lower()) * f64::from(v));
        }
    });
    let [_, h] = glaze_motion::knob::SWITCH;
    scale.set_size_request(scale.width_request(), h as i32);
    live.face.set_size_request(scale.width_request(), h as i32);
    let (me, weak) = (Rc::downgrade(&live), scale.downgrade());
    live.face.on_size(move |w, _| {
        let (Some(me), Some(s)) = (me.upgrade(), weak.upgrade()) else {
            return;
        };
        let kind = Kind::Rail(w as f32);
        if me.knob.borrow().kind != kind {
            me.knob.borrow_mut().resize(kind, share(&s));
            me.paint();
        }
    });
    let me = live.clone();
    scale.connect_value_changed(move |s| {
        if !me.knob.borrow().held() {
            me.knob.borrow_mut().set(share(s));
            me.run();
        }
    });
    hold(&live.face, &live);
    // A theme can make the scale taller than this one is drawn, so the drawing
    // has the say about the size and the scale only takes the keyboard.
    let root = gtk4::Overlay::new();
    root.add_css_class("glaze-knob");
    root.set_child(Some(&live.face));
    root.add_overlay(scale);
    root.set_valign(gtk4::Align::Center);
    root.set_hexpand(scale.hexpands());
    scale.set_can_target(false);
    follow(scale, &root);
    root.upcast()
}

/// A row of toggle buttons with one pill that glides below them.
#[allow(dead_code)]
pub fn words(row: &gtk4::Box, buttons: &[gtk4::ToggleButton]) -> gtk4::Widget {
    let on = |b: &[gtk4::ToggleButton]| b.iter().position(|b| b.is_active()).unwrap_or(0) as f32;
    let own = buttons.to_vec();
    let live = live(Kind::Words(vec![[0.0, 1.0]], 26.0), 0.0, move |v| {
        if let Some(b) = own.get(v as usize) {
            b.set_active(true);
        }
    });
    let (me, own) = (Rc::downgrade(&live), buttons.to_vec());
    live.face.on_size(move |_, h| {
        let me = me.clone();
        let own = own.clone();
        // The buttons get their places after this.
        glib::idle_add_local_once(move || {
            let Some(me) = me.upgrade() else { return };
            let stops: Vec<[f32; 2]> = own
                .iter()
                .filter_map(|b| b.compute_bounds(&me.face))
                .map(|b| [b.x(), b.x() + b.width()])
                .collect();
            if stops.len() != own.len() || stops.iter().any(|[a, b]| b <= a) {
                return;
            }
            let kind = Kind::Words(stops, h as f32);
            if me.knob.borrow().kind != kind {
                me.knob.borrow_mut().resize(kind, on(&own));
                me.paint();
            }
        });
    });
    for b in buttons {
        let (me, own) = (Rc::downgrade(&live), buttons.to_vec());
        b.connect_toggled(move |b| {
            if let Some(me) = me.upgrade().filter(|_| b.is_active()) {
                me.knob.borrow_mut().set(on(&own));
                me.run();
            }
        });
    }
    hold(row, &live);
    let root = gtk4::Overlay::new();
    root.add_css_class("glaze-words");
    root.set_child(Some(&live.face));
    root.add_overlay(row);
    root.set_measure_overlay(row, true);
    root.set_valign(gtk4::Align::Center);
    root.set_halign(gtk4::Align::End);
    root.upcast()
}

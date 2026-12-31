//! Taskbar icons that come out of their neighbour and go back into it, or
//! under the taskbar when they have none.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use glaze_motion::morph::{self, Ink, Morph, BACK};
use glaze_motion::sysanim;
use gtk4::prelude::*;
use gtk4::{gdk, glib, graphene};

use crate::panel_ui::Slot;

/// Until an icon that came from under the taskbar is still.
const RISE: f64 = 0.6;

enum How {
    /// The shape, and where the icon goes to or comes from.
    Turn(Morph, Rc<Slot>),
    Under(gdk::Texture),
}

pub struct Trip {
    how: How,
    leaving: bool,
    time: Cell<f64>,
    last: Cell<i64>,
    picture: gtk4::Picture,
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn picture_of(slot: &Slot, scale: f32) -> Option<gdk::Texture> {
    let w = slot.content.width() as f32;
    let (bw, bh) = (slot.button.width() as f32, slot.button.height() as f32);
    if w < 1.0 || bw < 8.0 || bh < 8.0 {
        return None;
    }
    let at = slot
        .content
        .compute_point(&slot.button, &graphene::Point::zero())?;
    let snapshot = gtk4::Snapshot::new();
    snapshot.scale(scale, scale);
    snapshot.translate(&at);
    let (cw, ch) = (slot.content.width(), slot.content.height());
    gtk4::WidgetPaintable::new(Some(&slot.content)).snapshot(&snapshot, cw.into(), ch.into());
    let area = graphene::Rect::new(0.0, 0.0, bw * scale, bh * scale);
    let renderer = slot.button.native()?.renderer()?;
    Some(renderer.render_texture(snapshot.to_node()?, Some(&area)))
}

fn ink(slot: &Slot) -> Option<Ink> {
    let picture = picture_of(slot, 1.0)?;
    let mut loader = gdk::TextureDownloader::new(&picture);
    loader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
    let (bytes, stride) = loader.download_bytes();
    let wide = picture.width() as usize;
    Some(Ink::cut(&bytes, stride / 4, 0, wide.min(stride / 4)))
}

/// Send the icon of `slot` out of `with`, or into it. Without one it uses the
/// lower edge. `done` runs once, unless something else happens to it first.
pub fn start(
    slot: &Rc<Slot>,
    with: Option<Rc<Slot>>,
    leaving: bool,
    fixed: &gtk4::Fixed,
    done: impl Fn() + 'static,
) -> bool {
    // Closed while it is still coming out: it turns round there.
    let came = match slot.trip.borrow().as_deref() {
        Some(Trip {
            how: How::Turn(m, _),
            time,
            ..
        }) => m.way_at(time.get()),
        _ => 1.0,
    };
    stop(slot, fixed);
    let turn = with.and_then(|with| {
        let (own, other) = (ink(slot)?, ink(&with)?);
        let morph = if leaving {
            Morph::new(&own, &other)?.back().from(1.0 - came)
        } else {
            Morph::new(&other, &own)?
        };
        Some(How::Turn(morph, with))
    });
    let under = || {
        let scale = slot.button.scale_factor() as f32;
        picture_of(slot, scale).map(How::Under)
    };
    let Some(how) = turn.or_else(under) else {
        return false;
    };
    let picture = gtk4::Picture::new();
    picture.set_can_target(false);
    picture.set_can_shrink(true);
    picture.set_content_fit(gtk4::ContentFit::Fill);
    fixed.put(&picture, 0.0, 0.0);
    let time = match &how {
        How::Turn(m, _) => m.time,
        How::Under(_) => 0.0,
    };
    let trip = Rc::new(Trip {
        how,
        leaving,
        time: Cell::new(time),
        last: Cell::new(0),
        picture,
    });
    trip.place(slot, fixed);
    let mine = Rc::downgrade(&trip);
    slot.trip.replace(Some(trip));
    let (slot, own) = (Rc::downgrade(slot), fixed.clone());
    let done = RefCell::new(Some(done));
    fixed.add_tick_callback(move |_, clock| {
        let (Some(trip), Some(slot)) = (mine.upgrade(), slot.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        let now = clock.frame_time();
        let last = trip.last.replace(now);
        if last > 0 {
            let dt = ((now - last) as f64 / 1e6).min(0.05);
            trip.time
                .set(trip.time.get() + dt * f64::from(sysanim::speed()));
        }
        if trip.time.get() < trip.end() {
            trip.place(&slot, &own);
            return glib::ControlFlow::Continue;
        }
        stop(&slot, &own);
        if let Some(done) = done.take() {
            done();
        }
        glib::ControlFlow::Break
    });
    true
}

/// Put it in its place, wherever it is on its way.
pub fn stop(slot: &Slot, fixed: &gtk4::Fixed) {
    if let Some(trip) = slot.trip.take() {
        fixed.remove(&trip.picture);
        slot.content.set_opacity(1.0);
        slot.button.set_opacity(1.0);
    }
}

impl Trip {
    fn end(&self) -> f64 {
        match (&self.how, self.leaving) {
            (How::Turn(..), true) => BACK,
            (How::Turn(..), false) => morph::END,
            (How::Under(_), true) => morph::UNDER,
            (How::Under(_), false) => RISE,
        }
    }

    fn place(&self, slot: &Slot, fixed: &gtk4::Fixed) {
        let t = self.time.get();
        let (w, h) = (slot.w.get(), f64::from(slot.button.height().max(1)));
        let x = slot.x.get();
        let tile = if self.leaving {
            1.0 - smooth(t / 0.14)
        } else {
            smooth(t / 0.16)
        };
        slot.button.set_opacity(tile.max(0.004));
        slot.content.set_opacity(0.0);
        match &self.how {
            How::Turn(m, with) => {
                let (from, step) = if self.leaving {
                    (x, with.x.get() - x)
                } else {
                    (with.x.get(), x - with.x.get())
                };
                let mut m = m.clone();
                m.time = t;
                if !self.leaving {
                    slot.content.set_opacity((2.0 * m.real()).min(1.0));
                }
                let k = f64::from(slot.button.scale_factor());
                let Some(pm) = m.paint(step, (1.5 * w, 4.0 * w), k, morph::SHUTTER) else {
                    return;
                };
                let (pw, ph) = (pm.width() as i32, pm.height() as i32);
                let bytes = glib::Bytes::from_owned(pm.take());
                let format = gdk::MemoryFormat::R8g8b8a8Premultiplied;
                let texture = gdk::MemoryTexture::new(pw, ph, format, &bytes, pw as usize * 4);
                self.picture.set_paintable(Some(&texture));
                self.picture.set_opacity(m.ink());
                self.picture.set_size_request((4.0 * w) as i32, h as i32);
                fixed.move_(&self.picture, from - 1.5 * w, 0.0);
            }
            How::Under(texture) => {
                self.picture.set_paintable(Some(texture));
                self.picture.set_size_request(w as i32, h as i32);
                fixed.move_(&self.picture, x, morph::under(t, self.leaving, h));
            }
        }
    }
}

//! Blur behind the taskbar, menus and flyouts, with the shaders of the motion
//! preview. A pane lies right under its surface. What is below is copied from
//! the frame, blurred and drawn back, cut out by the surface's own alpha.
//!
//! The result is kept until something below changes. The pane then gets a new
//! commit, so the damage tracker draws all of what is under it afresh and the
//! copy never holds an older frame.

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use glaze_common::config::{BlurStyle, MotionConfig};
use glaze_motion::shaders::{DOWN, UP, VERT};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement};
use smithay::backend::renderer::gles::{ffi, GlesError, GlesFrame, GlesRenderer, GlesTexture};
use smithay::backend::renderer::utils::CommitCounter;
use smithay::backend::renderer::{Offscreen, Texture};
use smithay::utils::{Buffer, Physical, Point, Rectangle, Scale, Size};
use tracing::warn;

use crate::render::GlazeElement;
use crate::soft::{clip, link};

/// Most Kawase levels. Each doubles the reach.
const MOST: f64 = 6.0;
/// Dark clay over a blur turns grey without this.
pub const VIVID: f32 = 1.7;

/// The first step down, from the frame as it lies in memory.
const FIRST: &str = "uniform sampler2D tex;
uniform mat3 look; // from this target, y down, to the copy
uniform vec2 texel;
in vec2 uv;
out vec4 color;
vec4 at(vec2 p) { return texture(tex, (look * vec3(p, 1.0)).xy); }
void main() {
    vec4 s = at(uv) * 4.0;
    s += at(uv + texel) + at(uv - texel);
    s += at(uv + texel * vec2(1, -1)) + at(uv + texel * vec2(-1, 1));
    color = s / 8.0;
}";

const PANE_VERT: &str = "uniform vec4 rect; // in output pixels, y down
uniform mat3 turn; // to clip space
out vec2 uv;
void main() {
    uv = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    vec3 at = turn * vec3(rect.xy + uv * rect.zw, 1.0);
    gl_Position = vec4(at.xy, 0.0, 1.0);
}";

const PANE: &str = "uniform sampler2D back;
uniform sampler2D mask;
uniform vec4 cut; // the surface in this rectangle, and none at zero width
uniform vec4 src; // the part of its texture that is seen
uniform float opacity;
uniform float vivid;
uniform float fill; // opacity of the surface where it is glass
uniform vec2 unit;
uniform int style; // 0 smooth, 1 frosted, 2 liquid
in vec2 uv;
out vec4 color;
// How much of the surface is at p. Soft shadows stay clear, its fill does not.
float there(vec2 at) {
    vec2 p = (at - cut.xy) / cut.zw;
    vec2 in_it = step(vec2(0.0), p) * step(p, vec2(1.0));
    float much = texture(mask, src.xy + clamp(p, 0.0, 1.0) * src.zw).a;
    return smoothstep(0.68 * fill, 0.94 * fill, much) * in_it.x * in_it.y;
}
void main() {
    float a = opacity;
    vec2 from = uv;
    float rim = 0.0;
    if (cut.z > 0.0) {
        a *= there(uv);
    }
    if (style == 2 && a > 0.0) {
        // Where the surface is around here says which way its middle lies.
        vec2 inward = vec2(0.0);
        for (int ring = 1; ring <= 3; ring++) {
            for (int i = 0; i < 8; i++) {
                float turn = float(i) * 0.7853982;
                vec2 way = vec2(cos(turn), sin(turn));
                vec2 p = uv + way * unit * 7.0 * float(ring);
                // The edge of the screen is not an edge of the pane.
                bool off = any(lessThan(p, vec2(0.0))) || any(greaterThan(p, vec2(1.0)));
                inward += way * (off ? 1.0 : there(p));
            }
        }
        float near = clamp(length(inward) / 7.5, 0.0, 1.0);
        rim = near * near;
        from += normalize(inward + 1e-5) * unit * 46.0 * rim;
    }
    vec3 c = texture(back, vec2(from.x, 1.0 - from.y)).rgb;
    c = clamp(mix(vec3(dot(c, vec3(0.2126, 0.7152, 0.0722))), c, vivid), 0.0, 1.0);
    c += rim * 0.16;
    if (style == 1) {
        vec2 at = floor(uv / unit * 1.5);
        float grain = fract(52.9829189 * fract(dot(at, vec2(0.06711056, 0.00583715)))
            + fract(sin(dot(at, vec2(12.9898, 78.233))) * 43758.5453));
        c = c * 0.94 + 0.03 + (grain - 0.5) * 0.13;
    }
    color = vec4(clamp(c, 0.0, 1.0), 1.0) * a;
}";

/// The blur behind panels, as the settings have it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub style: BlurStyle,
    /// Kawase levels at one pixel to a unit.
    depth: f64,
    /// Opacity of the panels in front.
    fill: f32,
}

impl Look {
    pub fn new(c: &MotionConfig) -> Look {
        Look {
            style: c.blur_style,
            depth: 1.0 + 4.0 * c.blur_strength.clamp(0.0, 1.0),
            fill: 1.0 - c.blur_clarity.clamp(0.1, 0.6) as f32,
        }
    }

    fn key(&self) -> u64 {
        (u64::from(self.fill.to_bits()) << 2) | self.style as u64
    }

    /// How far around a pane its blur looks, in units.
    fn room(&self) -> f64 {
        5.0 * self.depth.exp2()
    }
}

impl Default for Look {
    fn default() -> Look {
        Look::new(&MotionConfig::default())
    }
}

#[derive(Clone, Copy)]
struct Programs {
    first: ffi::types::GLuint,
    down: ffi::types::GLuint,
    up: ffi::types::GLuint,
    pane: ffi::types::GLuint,
}

fn ready(renderer: &mut GlesRenderer) -> bool {
    if let Some(p) = renderer.egl_context().user_data().get::<Option<Programs>>() {
        return p.is_some();
    }
    let built = renderer
        .with_context(|gl| unsafe {
            Ok::<_, String>(Programs {
                first: link(gl, VERT, FIRST)?,
                down: link(gl, VERT, DOWN)?,
                up: link(gl, VERT, UP)?,
                pane: link(gl, PANE_VERT, PANE)?,
            })
        })
        .map_err(|e| e.to_string())
        .and_then(|p| p)
        .map_err(|e| warn!(e, "no shaders for blur, panels stay clear"))
        .ok();
    let ok = built.is_some();
    let data = renderer.egl_context().user_data();
    data.insert_if_missing(|| built);
    ok
}

/// The surface that cuts a pane out.
#[derive(Debug, Clone)]
pub struct Mask {
    pub texture: GlesTexture,
    /// The part of the texture that is seen, from 0 to 1.
    pub src: [f32; 4],
}

#[derive(Debug, Clone)]
pub struct Glass {
    /// What it lies behind, to find its blur again in the next frame.
    key: Id,
    id: Id,
    commit: CommitCounter,
    /// The pane with room around it, inside the output.
    area: Rectangle<i32, Physical>,
    /// The mask's place in `area`, from 0 to 1. No width means all of it.
    cut: [f32; 4],
    mask: Option<Mask>,
    opacity: f32,
    vivid: f32,
    /// How deep the blur goes, in Kawase levels.
    amount: f64,
    look: Look,
    /// One unit, as a part of `area`.
    unit: [f32; 2],
    /// From half the size down. Empty until `settle`.
    levels: Vec<GlesTexture>,
    /// Which commit the levels hold.
    held: Rc<Cell<Option<CommitCounter>>>,
}

impl Glass {
    /// A pane behind `mask`, which is drawn at `at` on an output of `screen`.
    pub fn behind(
        key: Id,
        mask: Mask,
        at: Rectangle<i32, Physical>,
        screen: Size<i32, Physical>,
        opacity: f32,
        scale: f64,
        look: Look,
    ) -> Option<Glass> {
        let room = (look.room() * scale).round() as i32;
        let start: Point<i32, Physical> = (at.loc.x - room, at.loc.y - room).into();
        let size: Size<i32, Physical> = (at.size.w + 2 * room, at.size.h + 2 * room).into();
        let area = Rectangle::new(start, size)
            .intersection(Rectangle::from_size(screen))
            .filter(|a| !a.is_empty())?;
        let (w, h) = (area.size.w as f32, area.size.h as f32);
        Some(Glass {
            cut: [
                (at.loc.x - area.loc.x) as f32 / w,
                (at.loc.y - area.loc.y) as f32 / h,
                at.size.w as f32 / w,
                at.size.h as f32 / h,
            ],
            mask: Some(mask),
            opacity,
            vivid: VIVID,
            look,
            unit: [scale as f32 / w, scale as f32 / h],
            ..Glass::over(key, area, look.depth + scale.log2())
        })
        .filter(|g| g.opacity > 0.001)
    }

    /// Blur all of `area`. Below one level it fades in, so it can be pulled
    /// into focus.
    pub fn over(key: Id, area: Rectangle<i32, Physical>, amount: f64) -> Glass {
        Glass {
            key,
            id: Id::new(),
            commit: CommitCounter::default(),
            area,
            cut: [0.0; 4],
            mask: None,
            opacity: amount.clamp(0.0, 1.0) as f32,
            vivid: if amount < 3.0 { 1.0 } else { VIVID },
            amount: amount.clamp(0.01, MOST),
            look: Look::default(),
            unit: [0.0; 2],
            levels: Vec::new(),
            held: Rc::default(),
        }
    }

    fn depth(&self) -> usize {
        self.amount.ceil() as usize
    }

    /// Copy what the frame holds in `area` and blur it into `levels[0]`.
    unsafe fn blur(&self, gl: &ffi::Gles2, p: &Programs, projection: &[f32; 9], view: [i32; 4]) {
        let mut frame = 0;
        gl.GetIntegerv(ffi::DRAW_FRAMEBUFFER_BINDING, &mut frame);
        let (x, y, w, h) = clip(projection, view, self.area);
        let (w, h) = (w.max(1), h.max(1));
        let (mut copy, mut fbo) = (0, 0);
        gl.GenTextures(1, &mut copy);
        gl.GenFramebuffers(1, &mut fbo);
        gl.Disable(ffi::SCISSOR_TEST);
        gl.Disable(ffi::BLEND);
        take(gl, 0, copy);
        gl.TexImage2D(
            ffi::TEXTURE_2D,
            0,
            ffi::RGBA8 as i32,
            w,
            h,
            0,
            ffi::RGBA,
            ffi::UNSIGNED_BYTE,
            std::ptr::null(),
        );
        let onto = |texture| {
            gl.FramebufferTexture2D(
                ffi::DRAW_FRAMEBUFFER,
                ffi::COLOR_ATTACHMENT0,
                ffi::TEXTURE_2D,
                texture,
                0,
            );
        };
        gl.BindFramebuffer(ffi::READ_FRAMEBUFFER, frame as u32);
        gl.BindFramebuffer(ffi::DRAW_FRAMEBUFFER, fbo);
        onto(copy);
        let (what, how) = (ffi::COLOR_BUFFER_BIT, ffi::NEAREST);
        gl.BlitFramebuffer(x, y, x + w, y + h, 0, 0, w, h, what, how);

        let look = look(projection, view, self.area, [x, y, w, h]);
        let run = |p, from: u32, to: &GlesTexture, texel: [f32; 2]| {
            let at = |name: &std::ffi::CStr| gl.GetUniformLocation(p, name.as_ptr());
            let size = to.size();
            onto(to.tex_id());
            gl.Viewport(0, 0, size.w, size.h);
            gl.UseProgram(p);
            take(gl, 0, from);
            let (w, h) = (size.w as f32, size.h as f32);
            gl.Uniform1i(at(c"tex"), 0);
            gl.Uniform2f(at(c"texel"), texel[0], texel[1]);
            gl.Uniform2f(at(c"size"), w, h);
            gl.Uniform4f(at(c"rect"), 0.0, 0.0, w, h);
            // Only the first step has it.
            gl.UniformMatrix3fv(at(c"look"), 1, ffi::FALSE, look.as_ptr());
            gl.DrawArrays(ffi::TRIANGLE_STRIP, 0, 4);
        };
        let depth = self.levels.len();
        // The deepest level spreads only as far as the fraction says.
        let texel = |(w, h): (i32, i32), level: usize| {
            let much = if level == depth {
                (self.amount - (depth - 1) as f64) as f32
            } else {
                1.0
            };
            [much / w as f32, much / h as f32]
        };
        let size = |i: usize| (self.levels[i].size().w, self.levels[i].size().h);
        let area = (self.area.size.w, self.area.size.h);
        run(p.first, copy, &self.levels[0], texel(area, 1));
        for i in 1..depth {
            let from = self.levels[i - 1].tex_id();
            run(p.down, from, &self.levels[i], texel(size(i - 1), i + 1));
        }
        for i in (1..depth).rev() {
            let from = self.levels[i].tex_id();
            run(p.up, from, &self.levels[i - 1], texel(size(i), i + 1));
        }
        gl.BindFramebuffer(ffi::FRAMEBUFFER, frame as u32);
        gl.DeleteFramebuffers(1, &fbo);
        gl.DeleteTextures(1, &copy);
        gl.Viewport(view[0], view[1], view[2], view[3]);
        gl.Enable(ffi::SCISSOR_TEST);
        gl.Enable(ffi::BLEND);
    }
}

/// From a place in `area`, 0 to 1 with y down, to one in the copy of its box
/// on the target, `[x, y, w, h]` with y up.
fn look(
    projection: &[f32; 9],
    view: [i32; 4],
    area: Rectangle<i32, Physical>,
    copy: [i32; 4],
) -> [f32; 9] {
    let at = |u: f32, v: f32| {
        let x = area.loc.x as f32 + u * area.size.w as f32;
        let y = area.loc.y as f32 + v * area.size.h as f32;
        [0, 1].map(|k| {
            let clip = projection[k] * x + projection[3 + k] * y + projection[6 + k];
            let pixel = (clip + 1.0) / 2.0 * view[2 + k] as f32 + view[k] as f32;
            (pixel - copy[k] as f32) / copy[2 + k] as f32
        })
    };
    let ([x0, y0], [xu, yu], [xv, yv]) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
    [xu - x0, yu - y0, 0.0, xv - x0, yv - y0, 0.0, x0, y0, 1.0]
}

unsafe fn take(gl: &ffi::Gles2, unit: u32, texture: ffi::types::GLuint) {
    gl.ActiveTexture(ffi::TEXTURE0 + unit);
    gl.BindTexture(ffi::TEXTURE_2D, texture);
    for (key, value) in [
        (ffi::TEXTURE_MIN_FILTER, ffi::LINEAR),
        (ffi::TEXTURE_MAG_FILTER, ffi::LINEAR),
        (ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE),
        (ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE),
    ] {
        gl.TexParameteri(ffi::TEXTURE_2D, key, value as i32);
    }
}

impl Element for Glass {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        self.commit
    }

    fn src(&self) -> Rectangle<f64, Buffer> {
        Rectangle::from_size((1.0, 1.0).into())
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.area
    }

    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.geometry(scale).loc
    }

    fn alpha(&self) -> f32 {
        self.opacity
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl RenderElement<GlesRenderer> for Glass {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        _src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let programs = frame.egl_context().user_data().get::<Option<Programs>>();
        let (Some(Some(programs)), Some(back)) = (programs.copied(), self.levels.first()) else {
            return Ok(());
        };
        let programs = &programs;
        let projection = *frame.projection();
        frame.with_context(|gl| unsafe {
            let mut view = [0; 4];
            gl.GetIntegerv(ffi::VIEWPORT, view.as_mut_ptr());
            if self.held.get() != Some(self.commit) {
                self.blur(gl, programs, &projection, view);
                self.held.set(Some(self.commit));
            }
            let p = programs.pane;
            let at = |name: &std::ffi::CStr| gl.GetUniformLocation(p, name.as_ptr());
            let four = |name, v: [f32; 4]| gl.Uniform4f(at(name), v[0], v[1], v[2], v[3]);
            gl.UseProgram(p);
            gl.UniformMatrix3fv(at(c"turn"), 1, ffi::FALSE, projection.as_ptr());
            four(
                c"rect",
                [dst.loc.x, dst.loc.y, dst.size.w, dst.size.h].map(|v| v as f32),
            );
            four(c"cut", self.cut);
            gl.Uniform1f(at(c"opacity"), self.opacity);
            gl.Uniform1f(at(c"vivid"), self.vivid);
            gl.Uniform1f(at(c"fill"), self.look.fill);
            gl.Uniform2f(at(c"unit"), self.unit[0], self.unit[1]);
            let style = if self.mask.is_some() {
                self.look.style as i32
            } else {
                0
            };
            gl.Uniform1i(at(c"style"), style);
            gl.Uniform1i(at(c"back"), 0);
            gl.Uniform1i(at(c"mask"), 1);
            if let Some(mask) = &self.mask {
                four(c"src", mask.src);
                take(gl, 1, mask.texture.tex_id());
            }
            take(gl, 0, back.tex_id());
            gl.Enable(ffi::BLEND);
            for d in damage {
                let r = Rectangle::new(dst.loc + d.loc, d.size);
                let (x, y, w, h) = clip(&projection, view, r);
                gl.Scissor(x, y, w, h);
                gl.DrawArrays(ffi::TRIANGLE_STRIP, 0, 4);
            }
            gl.Scissor(view[0], view[1], view[2], view[3]);
            gl.ActiveTexture(ffi::TEXTURE1);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.ActiveTexture(ffi::TEXTURE0);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
        })
    }
}

/// A pane as the last frame had it.
struct Pane {
    id: Id,
    commit: CommitCounter,
    seen: u64,
    levels: Vec<GlesTexture>,
    held: Rc<Cell<Option<CommitCounter>>>,
}

/// The panes of every output.
#[derive(Default)]
pub struct Panes(HashMap<(String, Id), Pane>);

impl Panes {
    /// Give the panes in `elements`, top first, their blur of the last frame,
    /// and a new commit where something below them is not as it was.
    pub fn settle(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &str,
        elements: &mut [GlazeElement],
        scale: f64,
    ) {
        let glass = |e: &GlazeElement| matches!(e, GlazeElement::Glass(_));
        if self.0.is_empty() && !elements.iter().any(glass) {
            return;
        }
        let ok = ready(renderer);
        let mut used = Vec::new();
        for i in (0..elements.len()).rev() {
            let (above, below) = elements.split_at_mut(i + 1);
            let GlazeElement::Glass(g) = &mut above[i] else {
                continue;
            };
            let depth = g.depth();
            let size = |level: usize| {
                let half = |v: i32| (v >> (level + 1)).max(1);
                Size::<i32, Buffer>::from((half(g.area.size.w), half(g.area.size.h)))
            };
            let key = (output.to_owned(), g.key.clone());
            let pane = self.0.entry(key.clone()).or_insert_with(|| Pane {
                id: Id::new(),
                commit: CommitCounter::default(),
                seen: 0,
                levels: Vec::new(),
                held: Rc::default(),
            });
            used.push(key);
            if pane.levels.len() != depth || pane.levels[0].size() != size(0) {
                pane.levels = (0..depth)
                    .map_while(|l| {
                        if !ok {
                            return None;
                        }
                        Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, size(l))
                            .map_err(|e| warn!(?e, "no texture for blur"))
                            .ok()
                    })
                    .collect();
                if pane.levels.len() < depth {
                    pane.levels.clear();
                }
                pane.held.set(None);
                pane.commit.increment();
            }
            let seen = beneath(below, g.area, g.amount, scale);
            let seen = seen ^ g.look.key();
            if pane.seen != seen {
                pane.seen = seen;
                pane.commit.increment();
            }
            g.id = pane.id.clone();
            g.commit = pane.commit;
            g.levels = pane.levels.clone();
            g.held = pane.held.clone();
        }
        self.0
            .retain(|key, _| key.0 != output || used.contains(key));
    }
}

/// A number that changes with anything that shows in `area`.
fn beneath<E: Element>(
    below: &[E],
    area: Rectangle<i32, Physical>,
    amount: f64,
    scale: f64,
) -> u64 {
    let mut h = DefaultHasher::new();
    [area.loc.x, area.loc.y, area.size.w, area.size.h].hash(&mut h);
    amount.to_bits().hash(&mut h);
    for e in below {
        let place = e.geometry(scale.into());
        if place.overlaps(area) {
            e.id().hash(&mut h);
            e.current_commit()
                .distance(Some(Default::default()))
                .hash(&mut h);
            e.alpha().to_bits().hash(&mut h);
            [place.loc.x, place.loc.y, place.size.w, place.size.h].hash(&mut h);
        }
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stronger_blur_goes_deeper_and_looks_further() {
        let look = |blur_strength| {
            Look::new(&MotionConfig {
                blur_strength,
                ..Default::default()
            })
        };
        let (weak, usual, strong) = (look(0.0), look(0.5), look(1.0));
        assert!(weak.depth < usual.depth && usual.depth < strong.depth);
        assert_eq!(usual.room(), 40.0);
        assert!(strong.room() > usual.room());
        assert_ne!(look(0.5).key(), Look { fill: 0.5, ..usual }.key());
    }
    use smithay::backend::renderer::element::solid::{SolidColorBuffer, SolidColorRenderElement};

    #[test]
    fn the_blur_is_kept_until_something_below_it_changes() {
        let area = Rectangle::new((100, 100).into(), (50, 50).into());
        let mut near = SolidColorBuffer::new((20, 20), [1.0; 4]);
        let mut far = SolidColorBuffer::new((20, 20), [1.0; 4]);
        let look = |near: &SolidColorBuffer, far: &SolidColorBuffer, x: i32| {
            let e = |b, x: i32| {
                SolidColorRenderElement::from_buffer(b, (x, 110), 1.0, 1.0, Kind::Unspecified)
            };
            beneath(&[e(near, x), e(far, 400)], area, 3.0, 1.0)
        };
        let first = look(&near, &far, 110);
        far.set_color([0.5; 4]);
        assert_eq!(look(&near, &far, 110), first);
        assert_ne!(look(&near, &far, 111), first);
        near.set_color([0.5; 4]);
        assert_ne!(look(&near, &far, 110), first);
    }

    #[test]
    fn the_copy_is_read_the_right_way_up() {
        let area = Rectangle::new((100, 50).into(), (200, 100).into());
        let view = [0, 0, 800, 600];
        let at = |m: [f32; 9], u: f32, v: f32| {
            [0, 1].map(|k| ((m[k] * u + m[3 + k] * v + m[6 + k]) * 100.0).round() as i32)
        };
        // Rows from the top, as a texture target has them.
        let down = [
            2.0 / 800.0,
            0.0,
            0.0,
            0.0,
            2.0 / 600.0,
            0.0,
            -1.0,
            -1.0,
            1.0,
        ];
        let (x, y, w, h) = clip(&down, view, area);
        assert_eq!(
            at(look(&down, view, area, [x, y, w, h]), 0.25, 0.1),
            [25, 10]
        );
        // Rows from the bottom, as a window has them.
        let up = [
            2.0 / 800.0,
            0.0,
            0.0,
            0.0,
            -2.0 / 600.0,
            0.0,
            -1.0,
            1.0,
            1.0,
        ];
        let (x, y, w, h) = clip(&up, view, area);
        assert_eq!(at(look(&up, view, area, [x, y, w, h]), 0.25, 0.1), [25, 90]);
    }
}

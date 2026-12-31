//! Windows that bend. While one moves it is painted into a texture of its own,
//! and that goes on screen as rows with the shaders of the motion preview. One
//! that lies still is drawn as before, sharp and with damage tracking.

use glaze_motion::body::Body;
use glaze_motion::shaders::{EMBEDDED, QUAD, ROWS_VERT, SHADE};
use glaze_motion::shape::{self, Rows, ROWS};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement};
use smithay::backend::renderer::gles::{ffi, GlesError, GlesFrame, GlesRenderer, GlesTexture};
use smithay::backend::renderer::utils::CommitCounter;
use smithay::backend::renderer::{Bind, ExportMem, Offscreen};
use smithay::utils::{Buffer, Physical, Point, Rectangle, Scale, Size, Transform};
use tracing::warn;

use crate::render::GlazeElement;

struct Programs {
    quad: ffi::types::GLuint,
    shade: ffi::types::GLuint,
}

/// Build the shaders on first use. `false` when the GPU has no GLES 3.
pub fn ready(renderer: &mut GlesRenderer) -> bool {
    if let Some(p) = renderer.egl_context().user_data().get::<Option<Programs>>() {
        return p.is_some();
    }
    let built = renderer
        .with_context(|gl| unsafe {
            Ok::<_, String>(Programs {
                quad: link(gl, ROWS_VERT, QUAD)?,
                shade: link(gl, ROWS_VERT, SHADE)?,
            })
        })
        .map_err(|e| e.to_string())
        .and_then(|p| p)
        .map_err(|e| warn!(e, "no shaders for bending windows, motion stays flat"))
        .ok();
    let ok = built.is_some();
    renderer
        .egl_context()
        .user_data()
        .insert_if_missing(|| built);
    ok
}

pub(crate) unsafe fn link(
    gl: &ffi::Gles2,
    vertex: &str,
    fragment: &str,
) -> Result<ffi::types::GLuint, String> {
    let log = |len: i32, read: &dyn Fn(i32, *mut i32, *mut ffi::types::GLchar)| {
        let mut text = vec![0u8; len.max(1) as usize];
        let mut n = 0;
        read(len, &mut n, text.as_mut_ptr().cast());
        String::from_utf8_lossy(&text[..n.max(0) as usize]).into_owned()
    };
    let p = gl.CreateProgram();
    for (kind, body) in [
        (ffi::VERTEX_SHADER, vertex),
        (ffi::FRAGMENT_SHADER, fragment),
    ] {
        let source = format!("{EMBEDDED}{body}");
        let shader = gl.CreateShader(kind);
        gl.ShaderSource(
            shader,
            1,
            &source.as_ptr().cast(),
            &(source.len() as ffi::types::GLint),
        );
        gl.CompileShader(shader);
        let (mut ok, mut len) = (0, 0);
        gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut ok);
        if ok == 0 {
            gl.GetShaderiv(shader, ffi::INFO_LOG_LENGTH, &mut len);
            let text = log(len, &|a, b, c| gl.GetShaderInfoLog(shader, a, b, c));
            gl.DeleteShader(shader);
            gl.DeleteProgram(p);
            return Err(text);
        }
        gl.AttachShader(p, shader);
        gl.DeleteShader(shader);
    }
    gl.LinkProgram(p);
    let (mut ok, mut len) = (0, 0);
    gl.GetProgramiv(p, ffi::LINK_STATUS, &mut ok);
    if ok == 0 {
        gl.GetProgramiv(p, ffi::INFO_LOG_LENGTH, &mut len);
        let text = log(len, &|a, b, c| gl.GetProgramInfoLog(p, a, b, c));
        gl.DeleteProgram(p);
        return Err(text);
    }
    Ok(p)
}

/// How much of each tenth of a surface has come in, how far it travels for
/// that, and the column it comes in over.
pub type Rise = ([f32; 10], f32, f32);
pub const RISEN: Rise = ([1.0; 10], 0.0, 0.0);

#[derive(Debug, Clone)]
enum Fill {
    /// A soft shadow over this many pixels.
    Shade(f32),
    Picture {
        texture: GlesTexture,
        sink: [f32; 4],
        /// Which columns, see the shader.
        part: [f32; 4],
        /// How much taller what is in it gets.
        stretch: f32,
        rise: Rise,
    },
}

/// Rows on their way to the screen. All places are in output pixels.
#[derive(Debug, Clone)]
pub struct Bent {
    id: Id,
    commit: CommitCounter,
    rows: Rows,
    past: Rows,
    opacity: f32,
    fill: Fill,
    /// Nothing is drawn below this.
    end: Option<i32>,
}

impl Bent {
    /// The whole pixels it can touch, with room for its motion blur.
    fn area(&self) -> Rectangle<i32, Physical> {
        let mut area = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (a, b) in self.rows.iter().zip(&self.past) {
            // The smear reaches half the way out on both sides.
            let far = |k: usize| (a[k] - b[k]).abs() / 2.0;
            let side = far(0).max(far(1));
            area[0] = area[0].min(a[0] - side);
            area[1] = area[1].min(a[2] - far(2));
            area[2] = area[2].max(a[1] + side);
            area[3] = area[3].max(a[2] + far(2));
        }
        let [x0, y0] = [area[0], area[1]].map(|v| v.floor() as i32 - 1);
        let [x1, y1] = [area[2], area[3]].map(|v| v.ceil() as i32 + 1);
        let y1 = y1.min(self.end.unwrap_or(i32::MAX));
        Rectangle::new((x0, y0).into(), ((x1 - x0).max(1), (y1 - y0).max(1)).into())
    }
}

impl Element for Bent {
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
        self.area()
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

/// `a` after `b`, both by columns.
fn after(a: &[f32; 9], b: &[f32; 9]) -> [f32; 9] {
    std::array::from_fn(|i| (0..3).map(|k| a[k * 3 + i % 3] * b[i / 3 * 3 + k]).sum())
}

/// The box around a pixel rectangle on a target that may be turned or flipped,
/// with y up as `glScissor` wants it.
pub(crate) fn clip(
    projection: &[f32; 9],
    view: [i32; 4],
    r: Rectangle<i32, Physical>,
) -> (i32, i32, i32, i32) {
    let at = |x: i32, y: i32| {
        let (x, y) = (x as f32, y as f32);
        let axis = |k: usize| projection[k] * x + projection[3 + k] * y + projection[6 + k];
        [0, 1].map(|k| ((axis(k) + 1.0) / 2.0 * view[2 + k] as f32).round() as i32 + view[k])
    };
    let (a, b) = (
        at(r.loc.x, r.loc.y),
        at(r.loc.x + r.size.w, r.loc.y + r.size.h),
    );
    let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
    (x, y, (a[0] - b[0]).abs(), (a[1] - b[1]).abs())
}

impl RenderElement<GlesRenderer> for Bent {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        _src: Rectangle<f64, Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let programs = frame.egl_context().user_data().get::<Option<Programs>>();
        let Some(Some(programs)) = programs else {
            return Ok(());
        };
        let p = match self.fill {
            Fill::Shade(_) => programs.shade,
            Fill::Picture { .. } => programs.quad,
        };
        let projection = *frame.projection();
        // The shader turns pixels into clip space for a plain target of `size`.
        // This undoes that and applies the frame's own projection.
        let size = [4096.0f32, 4096.0];
        let [w, h] = size.map(|v| v / 2.0);
        let turn = after(&projection, &[w, 0.0, 0.0, 0.0, -h, 0.0, w, h, 1.0]);
        frame.with_context(|gl| unsafe {
            let at = |name: &std::ffi::CStr| gl.GetUniformLocation(p, name.as_ptr());
            let rows = |name, rows: &Rows| {
                gl.Uniform4fv(at(name), rows.len() as i32, rows.as_ptr().cast());
            };
            gl.UseProgram(p);
            gl.UniformMatrix3fv(at(c"turn"), 1, ffi::FALSE, turn.as_ptr());
            gl.Uniform2f(at(c"size"), size[0], size[1]);
            gl.Uniform1f(at(c"opacity"), self.opacity);
            rows(c"rows", &self.rows);
            rows(c"past", &self.past);
            match &self.fill {
                Fill::Shade(reach) => gl.Uniform1f(at(c"reach"), *reach),
                Fill::Picture {
                    texture,
                    sink,
                    part,
                    stretch,
                    rise,
                } => {
                    gl.ActiveTexture(ffi::TEXTURE0);
                    gl.BindTexture(ffi::TEXTURE_2D, texture.tex_id());
                    for (key, value) in [
                        (ffi::TEXTURE_MIN_FILTER, ffi::LINEAR),
                        (ffi::TEXTURE_MAG_FILTER, ffi::LINEAR),
                        (ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE),
                        (ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE),
                    ] {
                        gl.TexParameteri(ffi::TEXTURE_2D, key, value as i32);
                    }
                    gl.Uniform1i(at(c"tex"), 0);
                    gl.Uniform1i(at(c"behind"), 0);
                    gl.Uniform1fv(at(c"rise"), 10, rise.0.as_ptr());
                    gl.Uniform1f(at(c"travel"), rise.1);
                    let mut taller = [[-9.0f32, 0.0, 0.0, 0.0]; 4];
                    if *stretch != 0.0 {
                        taller[0] = [0.5, 0.5, *stretch, 0.0];
                    }
                    gl.Uniform4fv(at(c"stretch"), 4, taller.as_ptr().cast());
                    let mut part = *part;
                    part[2] = part[2].max(rise.2);
                    gl.Uniform4fv(at(c"part"), 1, part.as_ptr());
                    gl.Uniform4fv(at(c"sink"), 1, sink.as_ptr());
                }
            }
            let mut view = [0; 4];
            gl.GetIntegerv(ffi::VIEWPORT, view.as_mut_ptr());
            gl.Enable(ffi::BLEND);
            for d in damage {
                let r = Rectangle::new(dst.loc + d.loc, d.size);
                let (x, y, w, h) = clip(&projection, view, r);
                gl.Scissor(x, y, w, h);
                gl.DrawArrays(ffi::TRIANGLE_STRIP, 0, 2 * (ROWS as i32 + 1));
            }
            gl.Scissor(view[0], view[1], view[2], view[3]);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
        })
    }
}

/// A stable name for something that is drawn in every frame.
struct Name {
    id: Id,
    commit: CommitCounter,
    last: Option<(Rows, f32, f32)>,
}

impl Default for Name {
    fn default() -> Self {
        Name {
            id: Id::new(),
            commit: CommitCounter::default(),
            last: None,
        }
    }
}

/// A texture that a window is painted into.
struct Sheet {
    texture: GlesTexture,
    size: Size<i32, Physical>,
    scale: f64,
    tracker: OutputDamageTracker,
    age: usize,
}

impl Sheet {
    fn paint(
        slot: &mut Option<Sheet>,
        renderer: &mut GlesRenderer,
        size: Size<i32, Physical>,
        scale: f64,
        elements: &[GlazeElement],
    ) -> Option<GlesTexture> {
        if !slot
            .as_ref()
            .is_some_and(|s| s.size == size && s.scale == scale)
        {
            let texture = Offscreen::<GlesTexture>::create_buffer(
                renderer,
                Fourcc::Abgr8888,
                (size.w, size.h).into(),
            )
            .map_err(|e| warn!(?e, "no texture for a moving window"))
            .ok()?;
            *slot = Some(Sheet {
                texture,
                size,
                scale,
                tracker: OutputDamageTracker::new(size, scale, Transform::Normal),
                age: 0,
            });
        }
        let s = slot.as_mut()?;
        let mut texture = s.texture.clone();
        let mut target = renderer
            .bind(&mut texture)
            .map_err(|e| warn!(?e, "binding a moving window's texture failed"))
            .ok()?;
        let done = s
            .tracker
            .render_output(renderer, &mut target, s.age, elements, [0.0; 4])
            .map(|_| ())
            .map_err(|e| warn!(?e, "painting a moving window failed"));
        // The one texture always holds the last frame.
        s.age = usize::from(done.is_ok());
        done.ok()?;
        Some(s.texture.clone())
    }
}

/// What `elements` look like, as rows of RGBA, and how wide that is.
pub fn pixels(
    renderer: &mut GlesRenderer,
    elements: &[GlazeElement],
    size: (f64, f64),
    scale: f64,
) -> Option<(Vec<u8>, usize)> {
    let px = |v: f64| (v * scale).round().max(1.0) as i32;
    let (w, h) = (px(size.0), px(size.1));
    let mut slot = None;
    let texture = Sheet::paint(&mut slot, renderer, (w, h).into(), scale, elements)?;
    let area = Rectangle::from_size((w, h).into());
    let read = renderer
        .copy_texture(&texture, area, Fourcc::Abgr8888)
        .and_then(|map| Ok(renderer.map_texture(&map)?.to_vec()));
    read.map_err(|e| warn!(?e, "reading a surface back failed"))
        .ok()
        .map(|rgba| (rgba, w as usize))
}

/// How a window is seen from the screen it is on.
#[derive(Clone, Copy)]
pub struct Eye {
    /// Corner of the output, on the desktop.
    pub off: (f64, f64),
    /// Middle of the output, on the desktop.
    pub mid: (f64, f64),
    pub scale: f64,
}

impl Eye {
    fn put(&self, rows: &Rows, near: f64) -> Rows {
        let rows = shape::place(rows, -self.mid.0, -self.mid.1, near);
        let (dx, dy) = (self.mid.0 - self.off.0, self.mid.1 - self.off.1);
        shape::place(&rows, dx, dy, self.scale)
    }
}

/// What a window needs to be drawn while it moves.
#[derive(Default)]
pub struct Soft {
    window: Name,
    shades: [Name; 2],
    icon: Name,
    sheet: Option<Sheet>,
    icon_sheet: Option<Sheet>,
    /// Its rows in this frame and in the one before, and the time between.
    now: Option<(Rows, f64)>,
    before: Option<(Rows, f64)>,
    step: f64,
}

impl Soft {
    /// `dt` seconds later.
    pub fn tick(&mut self, dt: f64) {
        if let Some(now) = self.now.take() {
            self.before = Some(now);
            self.step = 0.0;
        }
        self.step += dt;
    }

    /// It lies still, so what it was painted into can go.
    pub fn rest(&mut self) {
        self.sheet = None;
        self.icon_sheet = None;
        self.now = None;
        self.before = None;
    }

    /// Paint `elements`, which start at 0, 0, and put them on `rows`.
    #[allow(clippy::too_many_arguments)]
    pub fn window(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: &[GlazeElement],
        size: (f64, f64),
        (rows, near): (&Rows, f64),
        opacity: f64,
        sink: [f32; 4],
        eye: Eye,
    ) -> Option<GlazeElement> {
        let px = |v: f64| (v * eye.scale).round().max(1.0) as i32;
        let size = (px(size.0), px(size.1)).into();
        let texture = Sheet::paint(&mut self.sheet, renderer, size, eye.scale, elements)?;
        self.now = Some((*rows, near));
        let place = eye.put(rows, near);
        let past = self.before.as_ref().map_or(place, |(old, near)| {
            shape::trail(&place, &eye.put(old, *near), shape::shutter(self.step))
        });
        self.window.commit.increment();
        Some(GlazeElement::Bent(Bent {
            id: self.window.id.clone(),
            commit: self.window.commit,
            rows: place,
            past,
            opacity: opacity as f32,
            fill: Fill::Picture {
                texture,
                sink,
                part: [0.0, 1.0, 0.0, 0.0],
                stretch: 0.0,
                rise: RISEN,
            },
            end: None,
        }))
    }

    /// Its shadows, the tight one first as that is the upper one.
    pub fn shades(
        &mut self,
        body: &Body,
        (rows, near): (&Rows, f64),
        opacity: f64,
        eye: Eye,
        out: &mut Vec<GlazeElement>,
    ) {
        let layers = body.shades(&eye.put(rows, near), opacity, eye.scale);
        for (name, (rows, reach, opacity)) in self.shades.iter_mut().zip(layers).rev() {
            if opacity <= 0.001 {
                continue;
            }
            let look = (rows, reach as f32, opacity as f32);
            if name.last != Some(look) {
                name.last = Some(look);
                name.commit.increment();
            }
            let rows = shape::grow(&rows, reach);
            out.push(GlazeElement::Bent(Bent {
                id: name.id.clone(),
                commit: name.commit,
                rows,
                past: rows,
                opacity: opacity as f32,
                fill: Fill::Shade(reach as f32),
                end: None,
            }));
        }
    }

    /// Its taskbar icon once more, in front of the window that goes into it.
    /// `elements` are the taskbar, with the button `[x, y, w, h]` at 0, 0.
    pub fn icon(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: &[GlazeElement],
        button: shape::Rect,
        stretch: f32,
        eye: Eye,
    ) -> Option<GlazeElement> {
        // The sides of a button can have a highlight's round corners.
        const SIDE: f64 = 0.15;
        let px = |v: f64| (v * eye.scale).round().max(1.0) as i32;
        let size = (px(button[2]), px(button[3])).into();
        let texture = Sheet::paint(&mut self.icon_sheet, renderer, size, eye.scale, elements)?;
        let [x, y, w, h] = button;
        let rows = eye.put(
            &shape::flat([x + w * SIDE, y, w * (1.0 - 2.0 * SIDE), h]),
            1.0,
        );
        self.icon.commit.increment();
        Some(GlazeElement::Bent(Bent {
            id: self.icon.id.clone(),
            commit: self.icon.commit,
            rows,
            past: rows,
            opacity: 1.0,
            fill: Fill::Picture {
                texture,
                sink: [0.0; 4],
                part: [SIDE as f32, 1.0 - SIDE as f32, SIDE as f32, 1.0],
                stretch,
                rise: RISEN,
            },
            end: None,
        }))
    }
}

/// One flat surface on its way somewhere.
#[derive(Default)]
pub struct Leaf {
    name: Name,
    /// For `stack`.
    names: Vec<Name>,
    sheet: Option<Sheet>,
    now: Option<Rows>,
    before: Option<Rows>,
    step: f64,
}

impl Leaf {
    /// `dt` seconds later.
    pub fn tick(&mut self, dt: f64) {
        if let Some(now) = self.now.take() {
            self.before = Some(now);
            self.step = 0.0;
        }
        self.step += dt;
    }

    pub fn rest(&mut self) {
        (self.sheet, self.now, self.before) = (None, None, None);
    }

    /// Paint `elements` once and put them at all of `places`, the first on top.
    pub fn stack(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: &[GlazeElement],
        size: (f64, f64),
        places: &[shape::Rect],
        opacity: f32,
        scale: f64,
    ) -> Vec<GlazeElement> {
        let px = |v: f64| (v * scale).round().max(1.0) as i32;
        let size = (px(size.0), px(size.1)).into();
        let Some(texture) = Sheet::paint(&mut self.sheet, renderer, size, scale, elements) else {
            return Vec::new();
        };
        self.names.resize_with(places.len(), Name::default);
        let one = |(name, place): (&mut Name, &shape::Rect)| {
            let rows = shape::flat(place.map(|v| v * scale));
            name.commit.increment();
            GlazeElement::Bent(Bent {
                id: name.id.clone(),
                commit: name.commit,
                rows,
                past: rows,
                opacity,
                fill: Fill::Picture {
                    texture: texture.clone(),
                    sink: [0.0; 4],
                    part: [0.0, 1.0, 0.0, 0.0],
                    stretch: 0.0,
                    rise: RISEN,
                },
                end: None,
            })
        };
        self.names.iter_mut().zip(places).map(one).collect()
    }

    /// Paint `elements`, which start at 0, 0, and put them at `place` on the
    /// output, above `end`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: &[GlazeElement],
        size: (f64, f64),
        place: shape::Rect,
        opacity: f32,
        rise: Rise,
        end: Option<f64>,
        scale: f64,
    ) -> Option<GlazeElement> {
        let px = |v: f64| (v * scale).round().max(1.0) as i32;
        let size = (px(size.0), px(size.1)).into();
        let texture = Sheet::paint(&mut self.sheet, renderer, size, scale, elements)?;
        let rows = shape::flat(place.map(|v| v * scale));
        let past = self.before.as_ref().map_or(rows, |old| {
            shape::trail(&rows, old, shape::shutter(self.step))
        });
        self.now = Some(rows);
        self.name.commit.increment();
        Some(GlazeElement::Bent(Bent {
            id: self.name.id.clone(),
            commit: self.name.commit,
            rows,
            past,
            opacity,
            fill: Fill::Picture {
                texture,
                sink: [0.0; 4],
                part: [0.0, 1.0, 0.0, 0.0],
                stretch: 0.0,
                rise,
            },
            end: end.map(|v| (v * scale).round() as i32),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Smithay has it for a target of `w` by `h`.
    fn plain(w: f32, h: f32) -> [f32; 9] {
        [2.0 / w, 0.0, 0.0, 0.0, 2.0 / h, 0.0, -1.0, -1.0, 1.0]
    }

    #[test]
    fn only_the_damage_is_drawn_on() {
        let r = Rectangle::new((100, 50).into(), (200, 30).into());
        let view = [0, 0, 800, 600];
        assert_eq!(clip(&plain(800.0, 600.0), view, r), (100, 50, 200, 30));
        // Upside down, as in a window of another desktop.
        let mut turned = plain(800.0, 600.0);
        (turned[4], turned[7]) = (-turned[4], 1.0);
        assert_eq!(clip(&turned, view, r), (100, 520, 200, 30));
    }

    #[test]
    fn the_shader_ends_up_in_the_frames_own_place() {
        let (w, h) = (2048.0, 2048.0);
        let turn = after(
            &plain(800.0, 600.0),
            &[w, 0.0, 0.0, 0.0, -h, 0.0, w, h, 1.0],
        );
        // Pixel 200, 150 the way the shader has it.
        let p = [200.0 / 4096.0 * 2.0 - 1.0, 1.0 - 150.0 / 4096.0 * 2.0];
        let at = |k: usize| turn[k] * p[0] + turn[3 + k] * p[1] + turn[6 + k];
        assert!((at(0) + 0.5).abs() < 1e-4 && (at(1) + 0.5).abs() < 1e-4);
    }

    #[test]
    fn a_moving_window_has_room_for_its_blur() {
        let rows = shape::flat([100.0, 100.0, 50.0, 40.0]);
        let mut bent = Bent {
            id: Id::new(),
            commit: CommitCounter::default(),
            rows,
            past: rows,
            opacity: 1.0,
            fill: Fill::Shade(1.0),
            end: None,
        };
        assert_eq!(
            bent.area(),
            Rectangle::new((99, 99).into(), (52, 42).into())
        );
        bent.past = shape::flat([80.0, 100.0, 50.0, 40.0]);
        assert_eq!(
            bent.area(),
            Rectangle::new((89, 99).into(), (72, 42).into())
        );
    }
}

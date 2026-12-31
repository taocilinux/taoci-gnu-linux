//! Building the frame: layer surfaces, windows with Glaze paper frames,
//! animated transforms, closing-window ghosts and the client cursor.
//!
//! Elements are produced top-most first (Smithay's convention) and handed to
//! an `OutputDamageTracker`, so only what changed is redrawn. Running
//! animations change their elements every frame; everything else is static
//! and costs nothing once drawn.

use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::wayland::seat::WaylandFocus;
use std::time::Duration;

use smithay::backend::renderer::element::memory::MemoryRenderBufferRenderElement;
use smithay::backend::renderer::element::solid::{SolidColorBuffer, SolidColorRenderElement};
use smithay::backend::renderer::element::surface::{
    render_elements_from_surface_tree, WaylandSurfaceRenderElement,
};
use smithay::backend::renderer::element::texture::TextureRenderElement;
use smithay::backend::renderer::element::utils::{
    CropRenderElement, Relocate, RelocateRenderElement, RescaleRenderElement,
};
use smithay::backend::renderer::element::{AsRenderElements, Id, Kind};
use smithay::backend::renderer::gles::{GlesRenderer, GlesTexture};
use smithay::backend::renderer::utils::RendererSurfaceStateUserData;
use smithay::backend::renderer::{Renderer, Texture};
use smithay::desktop::utils::send_frames_surface_tree;
use smithay::desktop::{layer_map_for_output, Window};
use smithay::input::pointer::{CursorImageAttributes, CursorImageStatus};
use smithay::output::Output;
use smithay::reexports::wayland_server::{backend::ObjectId, Resource};
use smithay::utils::{Logical, Physical, Point, Scale, Size, Transform};
use smithay::wayland::compositor::{with_states, with_surface_tree_downward, TraversalAction};
use smithay::wayland::shell::wlr_layer::Layer;

use crate::anim::{RectF, Visual};
use crate::frame::{FrameGeometry, Insets, Rgba, TITLE_H};
use crate::pop::Pop;
use crate::state::{Ghost, GhostSurface, State, TitleBuffer};

#[path = "overview.rs"]
pub(crate) mod overview;
#[path = "snap_ui.rs"]
pub(crate) mod snap_ui;

smithay::backend::renderer::element::render_elements! {
    pub GlazeElement<=GlesRenderer>;
    Surface=WaylandSurfaceRenderElement<GlesRenderer>,
    Window=RelocateRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
    OverviewPreview=CropRenderElement<RelocateRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>>,
    SlideSurface=CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    SlideTitle=CropRenderElement<MemoryRenderBufferRenderElement<GlesRenderer>>,
    SlideSolid=CropRenderElement<SolidColorRenderElement>,
    Edge=RelocateRenderElement<RescaleRenderElement<CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>>,
    Cut=CropRenderElement<TextureRenderElement<GlesTexture>>,
    Solid=SolidColorRenderElement,
    Memory=MemoryRenderBufferRenderElement<GlesRenderer>,
    Texture=TextureRenderElement<GlesTexture>,
    Bent=crate::soft::Bent,
    Glass=crate::glass::Glass,
}

/// Solid-colour buffers for one frame: left, right, bottom hairlines and the
/// two shadow strips. Kept per window so damage tracking sees stable ids.
pub struct FrameParts {
    pub bufs: [SolidColorBuffer; 5],
}

impl Default for FrameParts {
    fn default() -> Self {
        Self {
            bufs: std::array::from_fn(|_| SolidColorBuffer::default()),
        }
    }
}

fn phys(p: (f64, f64), scale: f64) -> Point<i32, Physical> {
    Point::from(((p.0 * scale).round() as i32, (p.1 * scale).round() as i32))
}

/// Map an outer-frame-relative rect through the visual transform.
fn map_rect(rest: &RectF, vis: &RectF, r: glaze_wm::Rect) -> RectF {
    let (x0, y0) = vis.map_from(rest, f64::from(r.x), f64::from(r.y));
    let (x1, y1) = vis.map_from(rest, f64::from(r.x + r.w), f64::from(r.y + r.h));
    RectF {
        x: x0,
        y: y0,
        w: (x1 - x0).max(0.0),
        h: (y1 - y0).max(0.0),
    }
}

fn solid(
    buf: &mut SolidColorBuffer,
    r: RectF,
    color: Rgba,
    alpha: f32,
    scale: f64,
) -> Option<GlazeElement> {
    let x0 = r.x.round() as i32;
    let y0 = r.y.round() as i32;
    let w = ((r.x + r.w).round() as i32 - x0).max(0);
    let h = ((r.y + r.h).round() as i32 - y0).max(0);
    if w == 0 || h == 0 {
        return None;
    }
    buf.update((w, h), color.premultiplied());
    Some(GlazeElement::Solid(SolidColorRenderElement::from_buffer(
        buf,
        phys((f64::from(x0), f64::from(y0)), scale),
        scale,
        alpha,
        Kind::Unspecified,
    )))
}

/// Shift a global logical rect into output-local coordinates.
fn local(r: RectF, off: (f64, f64)) -> RectF {
    RectF {
        x: r.x - off.0,
        y: r.y - off.1,
        ..r
    }
}

/// Frame (title bar, hairlines, shadow) elements for one window, top first.
#[allow(clippy::too_many_arguments)]
fn frame_elements(
    renderer: &mut GlesRenderer,
    out: &mut Vec<GlazeElement>,
    parts: &mut FrameParts,
    title: Option<&crate::state::TitleBuffer>,
    prev_title: Option<(&crate::state::TitleBuffer, f32)>,
    rest: glaze_wm::Rect,
    visual: Visual,
    focused: bool,
    shadows: bool,
    palette: &crate::frame::Palette,
    scale: f64,
    off: (f64, f64),
) {
    let rest_f = RectF::from(rest);
    let vis = visual.rect;
    let g = FrameGeometry::for_outer(rest);
    // Focus change: the previous title bar fades out on top of the new one.
    // The title buffer is painted at the window's rest width; scale it as a
    // whole into the moving title rect (src = the full buffer; without an
    // explicit src Smithay crops the buffer to the destination size).
    let full = |t: &crate::state::TitleBuffer| {
        Some(smithay::utils::Rectangle::<f64, Logical>::from_size(
            (f64::from(t.size.0), f64::from(t.size.1)).into(),
        ))
    };
    if let Some((tb, a)) = prev_title {
        let tr = local(map_rect(&rest_f, &vis, g.title), off);
        let size: Size<i32, Logical> =
            (tr.w.round().max(1.0) as i32, tr.h.round().max(1.0) as i32).into();
        if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            Point::<f64, Physical>::from((tr.x * scale, tr.y * scale)),
            &tb.buffer,
            Some(visual.alpha * a),
            full(tb),
            Some(size),
            Kind::Unspecified,
        ) {
            out.push(GlazeElement::Memory(e));
        }
    }
    if let Some(tb) = title {
        let tr = local(map_rect(&rest_f, &vis, g.title), off);
        let size: Size<i32, Logical> =
            (tr.w.round().max(1.0) as i32, tr.h.round().max(1.0) as i32).into();
        if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            Point::<f64, Physical>::from((tr.x * scale, tr.y * scale)),
            &tb.buffer,
            Some(visual.alpha),
            full(tb),
            Some(size),
            Kind::Unspecified,
        ) {
            out.push(GlazeElement::Memory(e));
        }
    }
    let shadow = if focused {
        palette.shadow
    } else {
        palette.shadow_inactive
    };
    let [left, right, bottom, sr, sb] = &mut parts.bufs;
    // Low power (software GL): no shadow strips, two fewer blended
    // rectangles per window that also widen every damage region.
    let shadow_strips =
        shadows.then_some([(sr, g.shadow_right, shadow), (sb, g.shadow_bottom, shadow)]);
    for (buf, r, c) in [
        (left, g.left, palette.stroke),
        (right, g.right, palette.stroke),
        (bottom, g.bottom, palette.stroke),
    ]
    .into_iter()
    .chain(shadow_strips.into_iter().flatten())
    {
        if let Some(e) = solid(
            buf,
            local(map_rect(&rest_f, &vis, r), off),
            c,
            visual.alpha,
            scale,
        ) {
            out.push(e);
        }
    }
}

/// The snap preview: a translucent, accent-tinted paper sheet with a
/// terracotta hairline edge and a faint hard offset sheet (no blur).
fn preview_elements(
    out: &mut Vec<GlazeElement>,
    parts: &mut FrameParts,
    r: RectF,
    alpha: f32,
    palette: &crate::frame::Palette,
    scale: f64,
) {
    let [top, bottom, left, right, fill] = &mut parts.bufs;
    let edge = palette.accent;
    let edges = [
        (top, RectF { h: 1.0, ..r }),
        (
            bottom,
            RectF {
                y: r.y + r.h - 1.0,
                h: 1.0,
                ..r
            },
        ),
        (left, RectF { w: 1.0, ..r }),
        (
            right,
            RectF {
                x: r.x + r.w - 1.0,
                w: 1.0,
                ..r
            },
        ),
    ];
    for (buf, rr) in edges {
        if let Some(e) = solid(buf, rr, edge, 0.9 * alpha, scale) {
            out.push(e);
        }
    }
    let sheet = palette.title_bg.mix(palette.accent, 0.16);
    let inner = RectF {
        x: r.x + 1.0,
        y: r.y + 1.0,
        w: (r.w - 2.0).max(0.0),
        h: (r.h - 2.0).max(0.0),
    };
    if let Some(e) = solid(fill, inner, sheet, 0.42 * alpha, scale) {
        out.push(e);
    }
}

/// The geometry used for rendering and pointer hit testing.
pub(crate) struct WindowGeometry {
    rest: glaze_wm::Rect,
    visual: Visual,
    insets: Insets,
    frame_rect: Option<glaze_wm::Rect>,
    client: glaze_wm::Rect,
    from: RectF,
    to: RectF,
    moving: bool,
    /// The client has not drawn the size it was asked for yet.
    waiting: bool,
    /// The frame is where the pointer pulls it, ahead of the client.
    led: bool,
}

impl WindowGeometry {
    pub(crate) fn new(
        entry: &crate::state::WindowEntry,
        target: glaze_wm::Rect,
        wm: &crate::wm::WindowManager,
        resizing: Option<&(String, crate::frame::Edges)>,
        now: Duration,
        // Lay it out in here, and not where it is on the desktop.
        inside: Option<RectF>,
    ) -> Self {
        let running = entry.anim.filter(|a| !a.is_done(now));
        let body = entry.body.as_ref();
        let moving = body.is_some_and(|b| b.rect.iter().any(|s| !s.is_settled()));
        let insets = entry.insets(wm);
        let actual = entry.window.geometry().size;
        let want = insets.client(target);
        let mismatch = actual.w > 0 && actual.h > 0 && (actual.w, actual.h) != (want.w, want.h);
        // The easing clock and a client's configure/commit run independently.
        // At the end of a snap keep mapping the old buffer into the final
        // bounds until the client commits its answer. Interactive resizes
        // still track the actual buffer, including application size limits.
        let waiting = !moving
            && running.is_none()
            && mismatch
            && !resizing.is_some_and(|(id, _)| entry.id.as_ref() == Some(id))
            && entry
                .toplevel()
                .is_some_and(|t| t.current_state().size != Some((want.w, want.h).into()));
        let sizing = body.is_some_and(|b| b.rect[2..].iter().any(|s| !s.is_settled()));
        // A frame that waited for the client would trail behind the pointer.
        let led = mismatch
            && !moving
            && running.is_none()
            && inside.is_none()
            && resizing.is_some_and(|(id, _)| entry.id.as_ref() == Some(id));
        let gliding = waiting || sizing || led || inside.is_some();
        // Draw the frame around the buffer the client actually committed,
        // not the size we asked for: while a client catches up with a
        // resize (llvmpipe clients take 50-100 ms), frame and content stay
        // glued instead of showing gaps or clipped content. In an interactive
        // resize the frame goes ahead, and the content stays with the edge
        // opposite the dragged one.
        let rest = if mismatch && ((running.is_none() && !moving) || gliding) {
            let w = actual.w + insets.left + insets.right;
            let h = actual.h + insets.top + insets.bottom;
            let edges = resizing
                .filter(|(id, _)| entry.id.as_deref() == Some(id.as_str()))
                .map(|(_, e)| *e)
                .unwrap_or_default();
            let x = if edges.left {
                target.x + target.w - w
            } else {
                target.x
            };
            let y = if edges.top {
                target.y + target.h - h
            } else {
                target.y
            };
            glaze_wm::Rect::new(x, y, w, h)
        } else {
            target
        };
        let visual = match (inside, running) {
            (Some(rect), _) => Visual { rect, alpha: 1.0 },
            (_, Some(a)) => a.sample(now),
            _ => {
                let [x, y, w, h] = body.filter(|_| moving).map_or([0.0; 4], |b| b.now());
                let rect = if sizing {
                    RectF { x, y, w, h }
                } else if moving {
                    RectF {
                        x: x.round(),
                        y: y.round(),
                        ..RectF::from(rest)
                    }
                } else {
                    RectF::from(if waiting || led { target } else { rest })
                };
                Visual { rect, alpha: 1.0 }
            }
        };
        // Resize the client inside fixed frame insets for geometry glides.
        // The title and its controls are painted at the current frame width.
        let frame_rect = (gliding && insets != Insets::NONE).then(|| {
            let r = visual.rect;
            let x = r.x.round() as i32;
            let y = r.y.round() as i32;
            glaze_wm::Rect::new(
                x,
                y,
                (r.x + r.w).round() as i32 - x,
                (r.y + r.h).round() as i32 - y,
            )
        });
        let client = insets.client(rest);
        let (from, to) = match frame_rect {
            Some(frame) => (RectF::from(client), RectF::from(insets.client(frame))),
            None => (RectF::from(rest), visual.rect),
        };
        Self {
            rest,
            visual,
            insets,
            frame_rect,
            client,
            from,
            to,
            moving,
            waiting,
            led,
        }
    }

    /// As it is without a mesh: smaller or fainter, but always a rectangle.
    fn flatten(&mut self, visual: Visual) {
        self.visual = visual;
        if self.frame_rect.is_none() {
            self.to = visual.rect;
            return;
        }
        let r = visual.rect;
        let frame = glaze_wm::Rect::new(
            r.x.round() as i32,
            r.y.round() as i32,
            r.w.round() as i32,
            r.h.round() as i32,
        );
        self.frame_rect = Some(frame);
        self.to = RectF::from(self.insets.client(frame));
    }

    pub(crate) fn frame_hit(
        &self,
        pos: Point<f64, Logical>,
        resizable: bool,
    ) -> Option<crate::frame::FramePart> {
        if self.insets == Insets::NONE {
            return None;
        }
        let (frame, x, y) = if let Some(frame) = self.frame_rect {
            (frame, pos.x, pos.y)
        } else {
            let (x, y) = RectF::from(self.rest).map_from(&self.visual.rect, pos.x, pos.y);
            (self.rest, x, y)
        };
        crate::frame::hit_test(
            frame.w,
            frame.h,
            x.floor() as i32 - frame.x,
            y.floor() as i32 - frame.y,
            resizable,
        )
    }

    pub(crate) fn surface_point(
        &self,
        pos: Point<f64, Logical>,
        entry: &crate::state::WindowEntry,
    ) -> Point<f64, Logical> {
        let (x, y) = self.from.map_from(&self.to, pos.x, pos.y);
        let origin = entry.window.geometry().loc;
        (
            x - f64::from(self.client.x - origin.x),
            y - f64::from(self.client.y - origin.y),
        )
            .into()
    }
}

type PhysicalRect = smithay::utils::Rectangle<i32, Physical>;

/// What of `to` the content at `from` leaves open, each with the outermost
/// pixels of the content that are next to it, to be stretched over it.
fn edge_strips(from: PhysicalRect, to: PhysicalRect) -> Vec<(PhysicalRect, PhysicalRect)> {
    // Start and length of the edge, then of what it covers.
    let bands = |(f, fl): (i32, i32), (t, tl): (i32, i32)| {
        let (start, end) = (f.max(t), (f + fl).min(t + tl));
        [
            (f, 1, t, f - t),
            (start, end - start, start, end - start),
            (f + fl - 1, 1, f + fl, t + tl - (f + fl)),
        ]
    };
    let across = bands((from.loc.x, from.size.w), (to.loc.x, to.size.w));
    let down = bands((from.loc.y, from.size.h), (to.loc.y, to.size.h));
    let mut out = Vec::new();
    for (i, x) in across.iter().enumerate() {
        for (j, y) in down.iter().enumerate() {
            if (i, j) != (1, 1) && x.1 > 0 && x.3 > 0 && y.1 > 0 && y.3 > 0 {
                out.push((
                    PhysicalRect::new((x.0, y.0).into(), (x.1, y.1).into()),
                    PhysicalRect::new((x.2, y.2).into(), (x.3, y.3).into()),
                ));
            }
        }
    }
    out
}

/// The box and opacity of rows that do not bend.
fn flat_visual(rows: &glaze_motion::shape::Rows, opacity: f64) -> Visual {
    let [l, r, top, _] = rows[0].map(f64::from);
    let bottom = f64::from(rows[rows.len() - 1][2]);
    Visual {
        rect: RectF {
            x: l,
            y: top,
            w: r - l,
            h: bottom - top,
        },
        alpha: opacity as f32,
    }
}

/// The taskbar under `button`, with that at 0, 0.
fn bar_elements(
    renderer: &mut GlesRenderer,
    output: &Output,
    button: glaze_wm::Rect,
    scale: f64,
    off: (f64, f64),
) -> Vec<GlazeElement> {
    let map = layer_map_for_output(output);
    let (x, y) = (f64::from(button.x) - off.0, f64::from(button.y) - off.1);
    let middle = (x + f64::from(button.w) / 2.0, y + f64::from(button.h) / 2.0);
    let Some(bar) = map.layer_under(Layer::Top, middle) else {
        return Vec::new();
    };
    let Some(geo) = map.layer_geometry(bar) else {
        return Vec::new();
    };
    let loc = phys((f64::from(geo.loc.x) - x, f64::from(geo.loc.y) - y), scale);
    render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,
        bar.wl_surface(),
        loc,
        scale,
        1.0,
        Kind::Unspecified,
    )
    .into_iter()
    .map(GlazeElement::Surface)
    .collect()
}

fn ghost_surfaces(
    out: &mut Vec<GlazeElement>,
    ghost: &Ghost,
    visual: Visual,
    scale: f64,
    off: (f64, f64),
) {
    let rest_f = RectF::from(ghost.rest);
    let client = ghost.insets.client(ghost.rest);
    for s in &ghost.surfaces {
        let r = local(
            map_rect(
                &rest_f,
                &visual.rect,
                glaze_wm::Rect::new(
                    client.x + s.offset.x,
                    client.y + s.offset.y,
                    s.size.w,
                    s.size.h,
                ),
            ),
            off,
        );
        out.push(GlazeElement::Texture(
            TextureRenderElement::from_static_texture(
                s.id.clone(),
                s.context.clone(),
                Point::<f64, Physical>::from((r.x * scale, r.y * scale)),
                s.texture.clone(),
                s.scale,
                s.transform,
                Some(visual.alpha),
                Some(s.src),
                Some((r.w.round().max(1.0) as i32, r.h.round().max(1.0) as i32).into()),
                None,
                Kind::Unspecified,
            ),
        ));
    }
}

/// Build every element for `output`, top-most first.
pub fn output_elements(
    renderer: &mut GlesRenderer,
    state: &mut State,
    output: &Output,
) -> Vec<GlazeElement> {
    let mut out = compose(renderer, state, output);
    let scale = output.current_scale().fractional_scale();
    state
        .panes
        .settle(renderer, &output.name(), &mut out, scale);
    out
}

/// The blurred pane behind a surface at `at` on the output, cut off at `end`.
fn glass(
    key: Id,
    surfaces: &[GhostSurface],
    at: RectF,
    end: Option<f64>,
    opacity: f32,
    output: &Output,
    look: crate::glass::Look,
) -> Option<GlazeElement> {
    let s = surfaces.last()?;
    let scale = output.current_scale().fractional_scale();
    let screen = output.current_mode()?.size;
    let mut screen = output.current_transform().transform_size(screen);
    if let Some(end) = end {
        screen.h = screen.h.min((end * scale).round() as i32);
    }
    let tex = s.texture.size();
    let part = |v: f64, whole: i32| (v * f64::from(s.scale) / f64::from(whole.max(1))) as f32;
    let mask = crate::glass::Mask {
        texture: s.texture.clone(),
        src: [
            part(s.src.loc.x, tex.w),
            part(s.src.loc.y, tex.h),
            part(s.src.size.w, tex.w),
            part(s.src.size.h, tex.h),
        ],
    };
    let at = smithay::utils::Rectangle::new(
        phys((at.x, at.y), scale),
        (phys((at.x + at.w, at.y + at.h), scale) - phys((at.x, at.y), scale)).to_size(),
    );
    crate::glass::Glass::behind(key, mask, at, screen, opacity, scale, look)
        .map(GlazeElement::Glass)
}

/// A surface over a pane of glass must not hide what the pane shows.
const SEE_THROUGH: f32 = 0.9999;

/// What the shell's surfaces and popups need from the state.
struct Sheets<'a> {
    seen: &'a mut std::collections::HashMap<ObjectId, crate::anim::PopupMotion>,
    frames: &'a mut crate::state::PopupFrames,
    ghosts: &'a mut Vec<Ghost>,
    pops: &'a mut std::collections::HashMap<ObjectId, crate::pop::Pop>,
    style: &'a mut Option<String>,
    previews: &'a crate::pop::Previews,
    flight: &'a mut Option<crate::flight::Flight>,
    windows: &'a [crate::state::WindowEntry],
}

macro_rules! sheets {
    ($state:expr) => {
        &mut Sheets {
            seen: &mut $state.layer_seen,
            frames: &mut $state.popup_frames,
            ghosts: &mut $state.ghosts,
            pops: &mut $state.pops,
            style: &mut $state.next_popup,
            previews: &$state.previews,
            flight: &mut $state.flight,
            windows: &$state.windows,
        }
    };
}

/// A popup or notice that is gone, on its way out.
#[allow(clippy::too_many_arguments)]
fn closing_pop(
    renderer: &mut GlesRenderer,
    out: &mut Vec<GlazeElement>,
    ghost: &mut Ghost,
    end: Option<f64>,
    off: (f64, f64),
    frosted: bool,
    output: &Output,
    look: crate::glass::Look,
) {
    let scale = output.current_scale().fractional_scale();
    let Some((mut pop, inner)) = ghost.pop.take() else {
        return;
    };
    let rest = RectF::from(ghost.rest);
    let visual = Visual {
        rect: RectF {
            x: 0.0,
            y: 0.0,
            ..rest
        },
        alpha: 1.0,
    };
    let mut parts = Vec::new();
    ghost_surfaces(&mut parts, ghost, visual, scale, (0.0, 0.0));
    let (g, rest) = (local(RectF::from(inner), off), local(rest, off));
    let end = end.filter(|_| matches!(pop.way(), crate::pop::Way::Slide(_)));
    let (at, opacity) = pop.draw(renderer, &parts, rest, g, end, scale, out);
    if let (true, Some(s)) = (frosted, ghost.surfaces.last()) {
        out.extend(glass(
            s.id.clone(),
            &ghost.surfaces,
            at,
            end,
            opacity,
            output,
            look,
        ));
    }
    ghost.pop = Some((pop, inner));
}

fn compose(renderer: &mut GlesRenderer, state: &mut State, output: &Output) -> Vec<GlazeElement> {
    let scale = output.current_scale().fractional_scale();
    let now = state.now();
    let mut out: Vec<GlazeElement> = Vec::new();
    let output_geo = state.space.output_geometry(output).unwrap_or_default();
    let off = (f64::from(output_geo.loc.x), f64::from(output_geo.loc.y));
    if !state.motion.low_power && !crate::soft::ready(renderer) {
        state.motion.low_power = true;
    }
    let params = state.params();
    let pointer_here = output_geo.to_f64().contains(state.pointer_location);

    // Log-out fade to ink, above everything (including the pointer).
    if let Some(t0) = state.exit_fade {
        let d = state.motion.duration(crate::anim::durations::LOGOUT);
        let t = if d.is_zero() {
            1.0
        } else {
            (now.saturating_sub(t0).as_secs_f64() / d.as_secs_f64()).min(1.0)
        };
        let full = RectF {
            x: 0.0,
            y: 0.0,
            w: f64::from(output_geo.size.w),
            h: f64::from(output_geo.size.h),
        };
        if let Some(e) = solid(
            &mut state.fade_buf,
            full,
            Rgba::hex(0x2B2926),
            t as f32,
            scale,
        ) {
            out.push(e);
        }
    }

    // Pointer. On the DRM backend Glaze draws it (theme image for named
    // cursors and the frame/grab cursor); nested, the parent draws its own
    // pointer and only client cursor surfaces are composited.
    let named = state.frame_cursor.or(match &state.cursor_status {
        CursorImageStatus::Named(icon) => Some(*icon),
        _ => None,
    });
    let hidden =
        matches!(state.cursor_status, CursorImageStatus::Hidden) && state.frame_cursor.is_none();
    if state.software_cursor && pointer_here && !hidden {
        if let Some(icon) = named {
            let img = state
                .cursors
                .get_or_insert_with(crate::cursor::CursorCache::from_env)
                .get(icon);
            let p = state.pointer_location - img.hotspot.to_f64();
            if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<f64, Physical>::from(((p.x - off.0) * scale, (p.y - off.1) * scale)),
                &img.buffer,
                None,
                None,
                None,
                Kind::Cursor,
            ) {
                out.push(GlazeElement::Memory(e));
            }
        }
    }
    if let (CursorImageStatus::Surface(surface), None) = (&state.cursor_status, state.frame_cursor)
    {
        if surface.is_alive() && pointer_here {
            let hotspot = with_states(surface, |s| {
                s.data_map
                    .get::<std::sync::Mutex<CursorImageAttributes>>()
                    .map(|a| a.lock().unwrap().hotspot)
                    .unwrap_or_default()
            });
            let p = state.pointer_location - hotspot.to_f64();
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer,
                    surface,
                    phys((p.x - off.0, p.y - off.1), scale),
                    scale,
                    1.0,
                    Kind::Cursor,
                )
                .into_iter()
                .map(GlazeElement::Surface),
            );
        }
    }

    // Drag-and-drop icon, under the pointer's hotspot.
    if let Some(icon) = state.dnd_icon.as_ref().filter(|s| s.is_alive()) {
        if pointer_here {
            let p = state.pointer_location + state.dnd_icon_offset.to_f64();
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer,
                    icon,
                    phys((p.x - off.0, p.y - off.1), scale),
                    scale,
                    1.0,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(GlazeElement::Surface),
            );
        }
    }

    // Alt+Tab switcher: centred on the primary output, above everything.
    if let (Some((_, _, buf, (sw, sh))), Some(primary)) = (&state.switcher, state.output.as_ref()) {
        if primary == output {
            let d = state.motion.duration(crate::anim::durations::SWITCHER);
            let t = if d.is_zero() {
                1.0
            } else {
                (now.saturating_sub(state.switcher_since).as_secs_f64() / d.as_secs_f64()).min(1.0)
            };
            let t = crate::anim::Easing::OutCubic.apply(t);
            let k = 0.96 + 0.04 * t;
            let (w, h) = (f64::from(*sw) * k, f64::from(*sh) * k);
            let x = (f64::from(output_geo.size.w) - w) / 2.0;
            let y = (f64::from(output_geo.size.h) - h) / 2.0;
            if let Ok(e) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<f64, Physical>::from((x * scale, y * scale)),
                buf,
                Some(t as f32),
                None,
                Some((w.round() as i32, h.round() as i32).into()),
                Kind::Unspecified,
            ) {
                out.push(GlazeElement::Memory(e));
            }
        }
    }

    // Locked: the lock surface of this output and nothing else (the clear
    // colour is the paper background, also shown if the locker died). The
    // desktop is below it only until it has faded in.
    if state.locked {
        state.settle_lock();
        if let Some((_, lock)) = state
            .lock_surfaces
            .iter()
            .find(|(o, s)| o == output && s.alive())
        {
            let d = state.motion.duration(crate::anim::durations::LOCK);
            let a = match state.locked_since {
                _ if d.is_zero() => 1.0,
                Some(t) => (now.saturating_sub(t).as_secs_f64() / d.as_secs_f64()).min(1.0),
                None => 0.0,
            };
            out.extend(
                render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                    renderer,
                    lock.wl_surface(),
                    phys((0.0, 0.0), scale),
                    scale,
                    a as f32,
                    Kind::Unspecified,
                )
                .into_iter()
                .map(GlazeElement::Surface),
            );
            let shot = capture_surface(renderer, lock.wl_surface());
            if !shot.is_empty() {
                state.lock_shots.insert(output.name(), shot);
                state.locked_since.get_or_insert(now);
            }
        }
        if state.covered() {
            return out;
        }
    }
    let full = (f64::from(output_geo.size.w), f64::from(output_geo.size.h));
    if let Some(flight) = &mut state.flight {
        flight.lock(renderer, &output.name(), full, scale, &mut out);
    }

    let motion = state.motion;
    let popup_slide = crate::anim::popup_slide(&state.motion);
    let frosted = params.blur && !params.core && !motion.low_power;
    let look = state.pane_look;
    let solid_at = |alpha: f32| {
        if frosted {
            alpha.min(SEE_THROUGH)
        } else {
            alpha
        }
    };
    let bendy = !params.core && !params.reduced;
    let pointer = state.pointer_location;
    // Which elements are menus of the desktop.
    let menus = std::cell::Cell::new((0, 0));
    let layer_elements = |renderer: &mut GlesRenderer,
                          layers: &[Layer],
                          out: &mut Vec<GlazeElement>,
                          fade: bool,
                          sheets: &mut Sheets| {
        let map = layer_map_for_output(output);
        for layer in layers {
            for l in map.layers_on(*layer).rev() {
                let Some(geo) = map.layer_geometry(l) else {
                    continue;
                };
                let id = l.wl_surface().id();
                if l.namespace().ends_with("-click-catcher") {
                    continue;
                }
                let loc = geo.loc.to_f64().to_physical_precise_round(scale);
                // Smithay normally flattens the layer and all its popups into
                // one list. Apply the transform to each popup tree separately
                // so the desktop and taskbar stay put.
                if matches!(
                    l.namespace(),
                    "glaze-panel" | "glaze-desktop" | "glaze-nav-bar"
                ) {
                    let first = out.len();
                    // Start, which comes up from behind the taskbar.
                    let mut behind = Vec::new();
                    // Top edge of a taskbar at the bottom.
                    let bar = (l.namespace() == "glaze-panel" && geo.loc.y > output_geo.size.h / 2)
                        .then(|| f64::from(geo.loc.y));
                    for (popup, anchor) in
                        smithay::desktop::PopupManager::popups_for_surface(l.wl_surface())
                    {
                        let surface = popup.wl_surface();
                        let mark = out.len();
                        let offset = anchor - popup.geometry().loc;
                        let Some(size) = mapped_size(surface) else {
                            continue;
                        };
                        let start = geo.loc + offset;
                        let origin = output_geo.loc + start;
                        let rect = glaze_wm::Rect::new(origin.x, origin.y, size.w, size.h);
                        let inner = popup.geometry();
                        let inner = glaze_wm::Rect::new(
                            origin.x + inner.loc.x,
                            origin.y + inner.loc.y,
                            inner.size.w,
                            inner.size.h,
                        );
                        if !sheets.seen.contains_key(&surface.id()) {
                            // A rapid re-open can create a new Wayland object.
                            // Resume the matching snapshot instead of drawing both.
                            let old = sheets
                                .ghosts
                                .iter()
                                .position(|g| {
                                    g.popup_parent.as_ref() == Some(&id) && g.rest == rect
                                })
                                .map(|i| sheets.ghosts.remove(i));
                            let mut visible = old
                                .as_ref()
                                .map_or(0.0, |g| 1.0 - g.anim.progress.value(now));
                            if bendy {
                                let style = sheets.style.take();
                                let mut pop = old.and_then(|g| g.pop).map_or_else(
                                    || {
                                        let way = crate::pop::Way::new(
                                            style.as_deref(),
                                            inner.into(),
                                            (pointer.x, pointer.y),
                                            bar.map(|b| b + off.1),
                                        );
                                        crate::pop::Pop::new(&params, way)
                                    },
                                    |(pop, _)| pop,
                                );
                                pop.go(&params, true);
                                sheets.pops.insert(surface.id(), pop);
                                visible = 1.0;
                            }
                            let direction = if start.y + size.h / 2 < geo.loc.y + geo.size.h / 2 {
                                1.0
                            } else {
                                -1.0
                            };
                            let travel = if l.namespace() == "glaze-panel"
                                && size.h > output_geo.size.h / 2
                            {
                                popup_slide * 4.0
                            } else {
                                popup_slide
                            };
                            let travel = direction * travel;
                            sheets.seen.insert(
                                surface.id(),
                                crate::anim::PopupMotion::new(now, &motion, travel, visible),
                            );
                        }
                        let Some(at) = sheets.seen.get_mut(&surface.id()) else {
                            continue;
                        };
                        let (alpha, dy) = at.sample(now);
                        if at.running() {
                            tracing::trace!(target: "glaze_frames", visible = alpha, "popup");
                        }
                        let (previews, windows) = (sheets.previews, sheets.windows);
                        // The popup with its live windows, from `at` on.
                        let content = |renderer: &mut GlesRenderer,
                                       out: &mut Vec<GlazeElement>,
                                       at: (f64, f64),
                                       alpha: f32| {
                            if l.namespace() == "glaze-panel" && previews.size == (size.w, size.h) {
                                for (window, r) in &previews.items {
                                    let area =
                                        glaze_wm::Rect::new(r.loc.x, r.loc.y, r.size.w, r.size.h);
                                    let off = (-at.0, -at.1);
                                    overview::thumbnail(
                                        renderer, out, windows, window, area, scale, off, alpha,
                                    );
                                }
                            }
                            out.extend(
                                render_elements_from_surface_tree::<
                                    _,
                                    WaylandSurfaceRenderElement<GlesRenderer>,
                                >(
                                    renderer,
                                    surface,
                                    phys(at, scale),
                                    scale,
                                    solid_at(alpha),
                                    Kind::Unspecified,
                                )
                                .into_iter()
                                .map(GlazeElement::Surface),
                            );
                        };
                        let rest = local(rect.into(), off);
                        let mut end = None;
                        let moving = sheets.pops.get_mut(&surface.id()).filter(|p| p.moving());
                        let (place, alpha) = if let Some(pop) = moving {
                            end = bar.filter(|_| matches!(pop.way(), crate::pop::Way::Slide(_)));
                            let mut parts = Vec::new();
                            content(renderer, &mut parts, (0.0, 0.0), 1.0);
                            let g = local(inner.into(), off);
                            pop.draw(renderer, &parts, rest, g, end, scale, out)
                        } else {
                            let place = rest.shifted(0.0, dy);
                            content(renderer, out, (place.x, place.y), alpha);
                            (place, alpha)
                        };
                        // GTK can destroy a popup's role and detach its buffer
                        // in either order. Keep the imported texture after drawing.
                        if frosted || !motion.reduced {
                            let surfaces = capture_surface(renderer, surface);
                            if frosted {
                                let key = Id::from_wayland_resource(surface);
                                out.extend(glass(key, &surfaces, place, end, alpha, output, look));
                            }
                            if !surfaces.is_empty() {
                                sheets.frames.insert(
                                    surface.id(),
                                    crate::state::PopupFrame {
                                        parent: id.clone(),
                                        rest: rect,
                                        inner,
                                        surfaces,
                                    },
                                );
                            }
                        }
                        if sheets.pops.get(&surface.id()).is_some_and(Pop::from_behind) {
                            behind.extend(out.drain(mark..));
                        }
                    }
                    for ghost in sheets
                        .ghosts
                        .iter_mut()
                        .filter(|g| g.popup_parent.as_ref() == Some(&id))
                    {
                        if let Some((pop, _)) = &ghost.pop {
                            let to = if pop.from_behind() {
                                &mut behind
                            } else {
                                &mut *out
                            };
                            closing_pop(renderer, to, ghost, bar, off, frosted, output, look);
                            continue;
                        }
                        let visual = ghost.anim.sample(now);
                        ghost_surfaces(out, ghost, visual, scale, off);
                        if let (true, Some(s)) = (frosted, ghost.surfaces.last()) {
                            let at = local(visual.rect, off);
                            let key = s.id.clone();
                            out.extend(glass(
                                key,
                                &ghost.surfaces,
                                at,
                                None,
                                visual.alpha,
                                output,
                                look,
                            ));
                        }
                    }
                    if l.namespace() == "glaze-desktop" {
                        menus.set((first, out.len()));
                    }
                    let whole = |renderer: &mut GlesRenderer, loc, alpha| {
                        render_elements_from_surface_tree::<
                            _,
                            WaylandSurfaceRenderElement<GlesRenderer>,
                        >(
                            renderer,
                            l.wl_surface(),
                            loc,
                            scale,
                            alpha,
                            Kind::Unspecified,
                        )
                        .into_iter()
                        .map(GlazeElement::Surface)
                        .collect::<Vec<_>>()
                    };
                    let mut at = RectF::from(glaze_wm::Rect::new(
                        geo.loc.x, geo.loc.y, geo.size.w, geo.size.h,
                    ));
                    let taken = sheets.flight.as_mut().is_some_and(|flight| {
                        let parts = |r: &mut GlesRenderer, at| whole(r, phys(at, scale), 1.0);
                        flight.layer(
                            renderer,
                            &output.name(),
                            id.clone(),
                            [at.x, at.y, at.w, at.h],
                            l.namespace() != "glaze-desktop",
                            full,
                            scale,
                            &parts,
                            out,
                        )
                    });
                    if taken {
                        let sunk = sheets.flight.as_ref().map_or(0.0, |f| f.sunk(at.h));
                        at = at.shifted(0.0, sunk);
                    } else {
                        out.extend(whole(renderer, loc, solid_at(1.0)));
                    }
                    if frosted && l.namespace() != "glaze-desktop" {
                        let surfaces = capture_surface(renderer, l.wl_surface());
                        let key = Id::from_wayland_resource(l.wl_surface());
                        out.extend(glass(key, &surfaces, at, None, 1.0, output, look));
                    }
                    out.extend(behind);
                    continue;
                }
                let size = mapped_size(l.wl_surface());
                let toast = l.namespace() == "glaze-toast";
                if fade && layer_animates(l.namespace()) && size.is_some() {
                    sheets.seen.entry(id.clone()).or_insert_with(|| {
                        let visible = if toast && bendy { 1.0 } else { 0.0 };
                        if visible > 0.0 {
                            let way = crate::pop::Way::Slide(glaze_motion::shape::Slide::Side);
                            sheets
                                .pops
                                .insert(id.clone(), crate::pop::Pop::new(&params, way));
                        }
                        crate::anim::PopupMotion::new(now, &motion, popup_slide, visible)
                    });
                }
                let (mut alpha, dy) = match sheets.seen.get_mut(&id) {
                    Some(m) if fade => m.sample(now),
                    _ => (1.0, 0.0),
                };
                let size = size.unwrap_or(geo.size);
                let mut at = RectF::from(glaze_wm::Rect::new(geo.loc.x, geo.loc.y, size.w, size.h))
                    .shifted(0.0, dy);
                let moving = sheets.pops.get_mut(&id).filter(|p| p.moving());
                let mut parts = Vec::new();
                let loc = if moving.is_some() {
                    (0.0, 0.0)
                } else {
                    (at.x, at.y)
                };
                let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = l.render_elements(
                    renderer,
                    phys(loc, scale),
                    Scale::from(scale),
                    solid_at(alpha),
                );
                parts.extend(elems.into_iter().map(GlazeElement::Surface));
                if let Some(pop) = moving {
                    // From beyond the edge of the screen, gap and all.
                    let w = f64::from(output_geo.size.w) - at.x;
                    let g = RectF { w, ..at };
                    (at, alpha) = pop.draw(renderer, &parts, at, g, None, scale, out);
                } else {
                    out.extend(parts);
                }
                if frosted && toast {
                    let surfaces = capture_surface(renderer, l.wl_surface());
                    let key = Id::from_wayland_resource(l.wl_surface());
                    out.extend(glass(key, &surfaces, at, None, alpha, output, look));
                }
            }
        }
    };
    layer_elements(renderer, &[Layer::Overlay], &mut out, true, sheets!(state));
    // Windows on their way into the taskbar go in front of it, from here.
    let front = out.len();
    let mut in_front: Vec<GlazeElement> = Vec::new();
    layer_elements(renderer, &[Layer::Top], &mut out, true, sheets!(state));
    crate::core_shell::shell_elements(renderer, state, output, &mut out, scale);
    let above_windows = out.len();

    let soft = !params.core;
    let shadows = !state.motion.low_power && !(soft && params.blur);
    if !state.overview && state.workspace_slide.is_some() && state.output.as_ref() == Some(output) {
        workspace_slide_elements(renderer, state, output, &mut out, scale, off);
        crate::core_shell::wallpaper_element(renderer, state, output, &mut out, scale);
        return out;
    }

    if state.output.as_ref() == Some(output) && !state.locked && !state.overview {
        snap_ui::picker(renderer, state, &mut out, scale, off);
    }
    let overview_progress = overview::progress(state);
    if overview_progress > 0.0 && state.output.as_ref() == Some(output) {
        overview::elements(renderer, state, &mut out, scale, off);
        layer_elements(
            renderer,
            &[Layer::Bottom, Layer::Background],
            &mut out,
            false,
            sheets!(state),
        );
        crate::core_shell::wallpaper_element(renderer, state, output, &mut out, scale);
        return out;
    }

    // X11 override-redirect windows (menus, tooltips) above all windows.
    for x in state.x11_override_windows() {
        let Some(surface) = x.wl_surface() else {
            continue;
        };
        let g = x.geometry();
        out.extend(
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                &surface,
                phys(
                    (f64::from(g.loc.x) - off.0, f64::from(g.loc.y) - off.1),
                    scale,
                ),
                scale,
                1.0,
                Kind::Unspecified,
            )
            .into_iter()
            .map(GlazeElement::Surface),
        );
    }

    // Closing windows (ghosts) above the live ones.
    let palette = state.palette;
    let eye = crate::soft::Eye {
        off,
        mid: (
            off.0 + f64::from(output_geo.size.w) / 2.0,
            off.1 + f64::from(output_geo.size.h) / 2.0,
        ),
        scale,
    };
    let output_rect = state.wm.output();
    for ghost in state.ghosts.iter_mut().filter(|g| g.popup_parent.is_none()) {
        if let Some((_, g)) = &mut ghost.pop {
            g.w = output_rect.right() - g.x;
            closing_pop(renderer, &mut out, ghost, None, off, frosted, output, look);
            continue;
        }
        let Some((body, mut bend)) = ghost.body.take() else {
            ghost_surfaces(&mut out, ghost, ghost.anim.sample(now), scale, off);
            continue;
        };
        let button = crate::state::neck(crate::state::default_minimize_target(
            ghost.rest,
            output_rect,
        ));
        let (rows, opacity, near) = body.pose(&params, button);
        let [_, _, w, h] = body.now().map(f64::round);
        let (visual, off) = if soft {
            let rect = RectF {
                x: 0.0,
                y: 0.0,
                w,
                h,
            };
            (Visual { rect, alpha: 1.0 }, (0.0, 0.0))
        } else {
            (flat_visual(&rows, opacity), off)
        };
        let mut parts = Vec::new();
        ghost_surfaces(&mut parts, ghost, visual, scale, off);
        if ghost.insets != Insets::NONE {
            frame_elements(
                renderer,
                &mut parts,
                &mut ghost.parts,
                ghost.title_buffer.as_ref(),
                None,
                ghost.rest,
                visual,
                false,
                shadows && !soft,
                &palette,
                scale,
                off,
            );
        }
        if soft {
            let place = (&rows, near);
            let none = [0.0; 4];
            out.extend(bend.window(renderer, &parts, (w, h), place, opacity, none, eye));
            if params.blur {
                bend.shades(&body, place, opacity, eye, &mut out);
            }
        } else {
            out.extend(parts);
        }
        ghost.body = Some((body, bend));
    }

    let buttons: Vec<(glaze_wm::Rect, bool)> = state
        .windows
        .iter()
        .map(|e| state.task_button(e.id.as_deref(), e.rest.unwrap_or(output_rect)))
        .collect();
    // Windows, top-most first; the snap preview sits just under the window
    // being dragged.
    let focused = state.wm.focused().map(str::to_owned);
    let wm = &state.wm;
    let preview = state
        .snap_preview
        .as_ref()
        .map(|p| (p.window.clone(), p.sample(now)));
    let preview_parts = &mut state.preview_parts;
    let mut preview_done = preview.is_none();
    let resizing = state.resizing.clone();
    let motion = state.motion;
    // Top edge of a taskbar at the bottom.
    let bar = (wm.work_area().bottom() < output_rect.bottom())
        .then(|| f64::from(wm.work_area().bottom()));
    let screen = &mut out;
    let screen_off = off;
    let mut covered = false;
    for (entry, (button, known)) in state.windows.iter_mut().zip(buttons).rev() {
        let (Some(target), true) = (entry.rest, entry.shown) else {
            continue;
        };
        if covered {
            continue;
        }
        let flight = state.flight.as_ref().zip(entry.id.as_deref());
        covered = flight.is_some_and(|(f, id)| f.covers(id));
        let landing = flight.and_then(|(f, id)| f.window(id)).filter(|_| soft);
        let sliding = landing.is_none() && entry.anim.is_some_and(|a| !a.is_done(now));
        let panels = [&state.snap_panel, &state.snap_left];
        let on_card = entry
            .body
            .as_ref()
            .filter(|_| !sliding)
            .and_then(|b| snap_ui::place(panels, entry.id.as_deref(), b.now()));
        let bent = !sliding
            && (landing.is_some()
                || on_card.is_some()
                || entry.body.as_ref().is_some_and(|b| b.bent()));
        let pose = entry
            .body
            .as_ref()
            .filter(|_| !sliding)
            .map(|b| b.pose(&params, crate::state::neck(button)))
            .map(|(rows, opacity, near)| {
                let (size, there) = landing.unwrap_or((1.0, 1.0));
                let rows = match (&on_card, &entry.body) {
                    (Some((to, _)), Some(b)) => glaze_motion::shape::onto(&rows, b.now(), *to),
                    _ => rows,
                };
                (rows, opacity * there, near * size)
            });
        // One that bends is laid out at 0, 0 and painted into its own texture.
        let sheet = entry.body.as_ref().filter(|_| soft && bent).map(|b| {
            let [_, _, w, h] = b.now().map(|v| v.round().max(1.0));
            RectF {
                x: 0.0,
                y: 0.0,
                w,
                h,
            }
        });
        let mut parts = Vec::new();
        let out = if sheet.is_some() {
            &mut parts
        } else {
            &mut *screen
        };
        let off = if sheet.is_some() {
            (0.0, 0.0)
        } else {
            screen_off
        };
        let mut geometry = WindowGeometry::new(entry, target, wm, resizing.as_ref(), now, sheet);
        if let (false, true, Some((rows, opacity, _))) = (soft, bent, &pose) {
            geometry.flatten(flat_visual(rows, *opacity));
        }
        let WindowGeometry {
            rest,
            visual,
            insets,
            frame_rect,
            client,
            from,
            to,
            moving,
            waiting,
            led,
        } = geometry;
        // Bring the resized client in under the snapshot once the frame is
        // near its destination. Keep the snapshot opaque for late commits.
        let snapshot_alpha = if moving && entry.morph.is_some() {
            let ready = rest == target;
            if ready && !motion.low_power {
                let since = *entry.answered.get_or_insert(now);
                let time = now.saturating_sub(since).as_secs_f64() / (0.14 * motion.speed);
                // One that shrinks keeps its old picture until it is nearly there.
                let old = entry.morph.as_ref().map_or(target, |(old, _)| *old);
                let way = if old.w > target.w || old.h > target.h {
                    (entry.resized() - 0.45) / 0.35
                } else {
                    1.0
                };
                1.0 - time.min(way).clamp(0.0, 1.0) as f32
            } else {
                1.0
            }
        } else {
            0.0
        };
        let prev_title = entry.prev_title.as_ref().and_then(|(b, t0)| {
            let d = motion.duration(crate::anim::durations::FOCUS);
            let t = if d.is_zero() {
                1.0
            } else {
                now.saturating_sub(*t0).as_secs_f64() / d.as_secs_f64()
            };
            (t < 1.0).then(|| (b.clone(), (1.0 - t) as f32))
        });
        if visual.alpha <= 0.0 {
            continue;
        }
        let geo_loc = entry.window.geometry().loc;
        let surface_loc = phys(
            (
                f64::from(client.x - geo_loc.x) - off.0,
                f64::from(client.y - geo_loc.y) - off.1,
            ),
            scale,
        );
        // While the size changes, the content keeps its own and the frame
        // uncovers it. Only one that is too small for the frame is stretched.
        let led = led && insets != Insets::NONE;
        let own = led || (!motion.low_power && entry.morph.is_some() && (soft || !bent));
        let least = if own { 1.0 } else { 0.0 };
        let (sx, sy) = if led || from.w <= 0.0 || from.h <= 0.0 {
            (1.0, 1.0)
        } else {
            ((to.w / from.w).max(least), (to.h / from.h).max(least))
        };
        let cut = own.then(|| {
            let start = phys((to.x - off.0, to.y - off.1), scale);
            let end = phys((to.x + to.w - off.0, to.y + to.h - off.1), scale);
            smithay::utils::Rectangle::new(start, (end - start).to_size())
        });
        let origin = phys((from.x - off.0, from.y - off.1), scale);
        let offset = if led {
            Point::default()
        } else {
            phys((to.x - off.0, to.y - off.1), scale) - origin
        };
        if let Some((old, surfaces)) = entry.morph.as_ref().filter(|_| snapshot_alpha > 0.0) {
            let old_client = insets.client(*old);
            let old_f = RectF::from(if frame_rect.is_some() {
                old_client
            } else {
                *old
            });
            let onto = RectF {
                w: to.w.max(old_f.w * least),
                h: to.h.max(old_f.h * least),
                ..to
            };
            for sfc in surfaces {
                let r = local(
                    map_rect(
                        &old_f,
                        &onto,
                        glaze_wm::Rect::new(
                            old_client.x + sfc.offset.x,
                            old_client.y + sfc.offset.y,
                            sfc.size.w,
                            sfc.size.h,
                        ),
                    ),
                    off,
                );
                let e = TextureRenderElement::from_static_texture(
                    sfc.id.clone(),
                    sfc.context.clone(),
                    Point::<f64, Physical>::from((r.x * scale, r.y * scale)),
                    sfc.texture.clone(),
                    sfc.scale,
                    sfc.transform,
                    Some(visual.alpha * snapshot_alpha),
                    Some(sfc.src),
                    Some((r.w.round().max(1.0) as i32, r.h.round().max(1.0) as i32).into()),
                    None,
                    Kind::Unspecified,
                );
                out.extend(match cut {
                    Some(cut) => {
                        CropRenderElement::from_element(e, scale, cut).map(GlazeElement::Cut)
                    }
                    None => Some(GlazeElement::Texture(e)),
                });
            }
        }
        if snapshot_alpha < 1.0 {
            let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = entry
                .window
                .render_elements(renderer, surface_loc, Scale::from(scale), visual.alpha);
            out.extend(elems.into_iter().filter_map(|e| {
                let e = RelocateRenderElement::from_element(
                    RescaleRenderElement::from_element(e, origin, Scale { x: sx, y: sy }),
                    offset,
                    Relocate::Relative,
                );
                match cut {
                    Some(cut) => CropRenderElement::from_element(e, scale, cut)
                        .map(GlazeElement::OverviewPreview),
                    None => Some(GlazeElement::Window(e)),
                }
            }));
        }
        if led {
            let box_of = |r: &RectF| {
                let start = phys((r.x - off.0, r.y - off.1), scale);
                let end = phys((r.x + r.w - off.0, r.y + r.h - off.1), scale);
                smithay::utils::Rectangle::new(start, (end - start).to_size())
            };
            for (edge, gap) in edge_strips(box_of(&from), box_of(&to)) {
                let stretch = Scale {
                    x: f64::from(gap.size.w) / f64::from(edge.size.w),
                    y: f64::from(gap.size.h) / f64::from(edge.size.h),
                };
                let elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = entry
                    .window
                    .render_elements(renderer, surface_loc, Scale::from(scale), visual.alpha);
                out.extend(elems.into_iter().filter_map(|e| {
                    let e = CropRenderElement::from_element(e, scale, edge)?;
                    let e = RescaleRenderElement::from_element(e, edge.loc, stretch);
                    Some(GlazeElement::Edge(RelocateRenderElement::from_element(
                        e,
                        gap.loc - edge.loc,
                        Relocate::Relative,
                    )))
                }));
            }
        }
        if entry.ssd && insets != Insets::NONE {
            let is_focused = entry.id.as_deref() == focused.as_deref();
            let frame = frame_rect.unwrap_or(rest);
            let repaint = |title: &TitleBuffer| {
                (title.state.width != frame.w).then(|| {
                    let mut title_state = title.state.clone();
                    title_state.width = frame.w;
                    TitleBuffer::paint(title_state, &palette, state.title_font.as_ref())
                })
            };
            let title = entry.title_buffer.as_ref();
            let animated_title = title.and_then(repaint);
            let animated_prev = prev_title.as_ref().and_then(|(title, _)| repaint(title));
            let frame_visual = Visual {
                rect: frame_rect.map(RectF::from).unwrap_or(visual.rect),
                ..visual
            };
            frame_elements(
                renderer,
                &mut *out,
                &mut entry.parts,
                animated_title.as_ref().or(title),
                prev_title
                    .as_ref()
                    .map(|(b, a)| (animated_prev.as_ref().unwrap_or(b), *a)),
                frame,
                frame_visual,
                is_focused,
                shadows && sheet.is_none(),
                &palette,
                scale,
                off,
            );
        }
        if let (Some(body), Some((rows, opacity, near))) = (&entry.body, &pose) {
            let place = (rows, *near);
            let gone = body.gone();
            let floor = bar.unwrap_or(f64::from(output_rect.bottom()));
            let ahead = soft && body.in_front(floor);
            let layer = if ahead { &mut in_front } else { &mut *screen };
            if let Some(RectF { w, h, .. }) = sheet {
                if *opacity > 0.001 {
                    let sink = match bar.filter(|b| gone > 0.0 && f64::from(button.y) >= *b) {
                        Some(b) => body.sink((b - screen_off.1) * scale, scale),
                        None => [0.0; 4],
                    };
                    if ahead && known {
                        let place = crate::state::body_rect(button);
                        let bar = bar_elements(renderer, output, button, scale, screen_off);
                        let grow = body.icon.val();
                        layer.extend(entry.soft.icon(renderer, &bar, place, grow, eye));
                    }
                    let size = (w, h);
                    layer.extend(
                        entry
                            .soft
                            .window(renderer, &parts, size, place, *opacity, sink, eye),
                    );
                }
            }
            if let Some((place, hot)) = on_card {
                layer.extend(snap_ui::outline(
                    place,
                    hot,
                    palette.accent,
                    scale,
                    screen_off,
                ));
            }
            // A client that draws its own frame has its own shadow at rest.
            if soft && params.blur && (sheet.is_some() || insets != Insets::NONE) {
                let flat = glaze_motion::shape::flat(crate::state::body_rect(rest));
                let place = if sheet.is_some() { place } else { (&flat, 1.0) };
                entry.soft.shades(body, place, *opacity, eye, layer);
            }
        }
        // It lies where its client's size put it, and starts from there.
        if let Some(body) = entry.body.as_mut().filter(|b| !b.bent()) {
            if resizing.is_none() && !waiting && !sliding {
                body.put(crate::state::body_rect(rest));
            }
        }
        if let Some((pid, (r, alpha))) = &preview {
            if !preview_done && entry.id.as_deref() == Some(pid.as_str()) {
                preview_elements(
                    &mut *screen,
                    preview_parts,
                    local(*r, screen_off),
                    *alpha,
                    &palette,
                    scale,
                );
                preview_done = true;
            }
        }
    }
    if let (false, Some((_, (r, alpha)))) = (preview_done, &preview) {
        preview_elements(
            &mut out,
            preview_parts,
            local(*r, off),
            *alpha,
            &palette,
            scale,
        );
    }
    if state.output.as_ref() == Some(output) {
        snap_ui::backdrop(state, &mut out, frosted, scale, off);
    }
    menus.set((0, 0));
    layer_elements(
        renderer,
        &[Layer::Bottom, Layer::Background],
        &mut out,
        false,
        sheets!(state),
    );
    // The desktop is behind the windows, but its menus are not.
    let (first, end) = menus.get();
    let open: Vec<GlazeElement> = out.drain(first..end).collect();
    out.splice(above_windows..above_windows, open);
    out.splice(front..front, in_front);
    crate::core_shell::wallpaper_element(renderer, state, output, &mut out, scale);
    let _ = TITLE_H;
    out
}

fn workspace_slide_elements(
    renderer: &mut GlesRenderer,
    state: &mut State,
    output: &Output,
    out: &mut Vec<GlazeElement>,
    scale: f64,
    off: (f64, f64),
) {
    let Some(slide) = &state.workspace_slide else {
        return;
    };
    let area = state.wm.work_area();
    let width = area.w;
    let shift = slide.offset(state.now(), width).round() as i32;
    let direction = slide.direction as i32;
    let palette = state.palette;
    let map = layer_map_for_output(output);
    for (workspace, shift) in [(slide.from, shift), (slide.to, shift - direction * width)] {
        let moved = glaze_wm::Rect::new(area.x + shift, area.y, width, area.h);
        let Some(clip) = area.intersect(&moved) else {
            continue;
        };
        let crop_start = phys(
            (f64::from(clip.x) - off.0, f64::from(clip.y) - off.1),
            scale,
        );
        let crop_end = phys(
            (
                f64::from(clip.right()) - off.0,
                f64::from(clip.bottom()) - off.1,
            ),
            scale,
        );
        let crop = smithay::utils::Rectangle::new(crop_start, (crop_end - crop_start).to_size());
        for entry in state.windows.iter_mut().rev() {
            let Some(w) = entry.id.as_deref().and_then(|id| state.wm.get(id)) else {
                continue;
            };
            if w.minimized || w.workspace != workspace {
                continue;
            }
            let mut rest = if w.fullscreen || w.maximized {
                area
            } else {
                entry.rest.unwrap_or(w.stacking)
            };
            let insets = entry.insets(&state.wm);
            let geo = entry.window.geometry();
            if geo.size.w <= 0 || geo.size.h <= 0 {
                continue;
            }
            rest.x += shift;
            rest.w = geo.size.w + insets.left + insets.right;
            rest.h = geo.size.h + insets.top + insets.bottom;
            let client = insets.client(rest);
            let loc = phys(
                (
                    f64::from(client.x - geo.loc.x) - off.0,
                    f64::from(client.y - geo.loc.y) - off.1,
                ),
                scale,
            );
            let surfaces: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = entry
                .window
                .render_elements(renderer, loc, Scale::from(scale), 1.0);
            out.extend(surfaces.into_iter().filter_map(|e| {
                CropRenderElement::from_element(e, scale, crop).map(GlazeElement::SlideSurface)
            }));
            if insets != Insets::NONE {
                let mut frame = Vec::new();
                frame_elements(
                    renderer,
                    &mut frame,
                    &mut entry.parts,
                    entry.title_buffer.as_ref(),
                    None,
                    rest,
                    Visual {
                        rect: rest.into(),
                        alpha: 1.0,
                    },
                    state.wm.focused() == Some(w.id.as_str()),
                    false,
                    &palette,
                    scale,
                    off,
                );
                out.extend(frame.into_iter().filter_map(|e| {
                    match e {
                        GlazeElement::Memory(e) => CropRenderElement::from_element(e, scale, crop)
                            .map(GlazeElement::SlideTitle),
                        GlazeElement::Solid(e) => CropRenderElement::from_element(e, scale, crop)
                            .map(GlazeElement::SlideSolid),
                        _ => None,
                    }
                }));
            }
        }
        for layer in [Layer::Bottom, Layer::Background] {
            for surface in map.layers_on(layer).rev() {
                let Some(geo) = map.layer_geometry(surface) else {
                    continue;
                };
                let loc = phys((f64::from(geo.loc.x + shift), f64::from(geo.loc.y)), scale);
                let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                    surface.render_elements(renderer, loc, Scale::from(scale), 1.0);
                out.extend(elements.into_iter().filter_map(|e| {
                    CropRenderElement::from_element(e, scale, crop).map(GlazeElement::SlideSurface)
                }));
            }
        }
    }
}

/// Send frame callbacks to everything on screen.
pub fn send_frames(state: &State, output: &Output, time: Duration) {
    for entry in &state.windows {
        if entry.shown {
            entry
                .window
                .send_frame(output, time, Some(Duration::ZERO), |_, _| {
                    Some(output.clone())
                });
        }
    }
    for x in state.x11_override_windows() {
        if let Some(s) = x.wl_surface() {
            send_frames_surface_tree(&s, output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
    }
    if let Some(icon) = state.dnd_icon.as_ref().filter(|s| s.is_alive()) {
        send_frames_surface_tree(icon, output, time, Some(Duration::ZERO), |_, _| {
            Some(output.clone())
        });
    }
    for (o, lock) in &state.lock_surfaces {
        if o == output && lock.alive() {
            send_frames_surface_tree(
                lock.wl_surface(),
                output,
                time,
                Some(Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
    }
    let map = layer_map_for_output(output);
    for l in map.layers() {
        l.send_frame(output, time, Some(Duration::ZERO), |_, _| {
            Some(output.clone())
        });
    }
    if let CursorImageStatus::Surface(surface) = &state.cursor_status {
        if surface.is_alive() {
            send_frames_surface_tree(surface, output, time, Some(Duration::ZERO), |_, _| {
                Some(output.clone())
            });
        }
    }
}

/// Wait for a real buffer before starting the animation clock.
fn mapped_size(surface: &WlSurface) -> Option<Size<i32, Logical>> {
    with_states(surface, |states| {
        let data = states.data_map.get::<RendererSurfaceStateUserData>()?;
        let view = data.lock().unwrap().view()?;
        Some(view.dst)
    })
}

/// Whether a layer surface gets the open fade and the close ghost. Not the
/// bar or the desktop (always there), not the transparent full-work-area
/// click catcher (fading it blends the whole screen for nothing: on
/// llvmpipe that turned every Start menu open/close into full-output
/// frames) and not per-window control strips (they must track the window).
pub fn layer_animates(namespace: &str) -> bool {
    ![
        "-panel",
        "-desktop",
        "-click-catcher",
        "-window-controls",
        "-nav-bar",
    ]
    .iter()
    .any(|s| namespace.ends_with(s))
}

/// `GL_RENDERER` of the renderer's context (e.g. "llvmpipe (LLVM 19.1.7)").
pub fn gl_renderer_name(renderer: &mut GlesRenderer) -> String {
    use smithay::backend::renderer::gles::ffi;
    renderer
        .with_context(|gl| {
            // SAFETY: the context is current; GetString returns a static,
            // NUL-terminated string or null.
            let p = unsafe { gl.GetString(ffi::RENDERER) };
            if p.is_null() {
                String::new()
            } else {
                unsafe { std::ffi::CStr::from_ptr(p.cast()) }
                    .to_string_lossy()
                    .into_owned()
            }
        })
        .unwrap_or_default()
}

/// A CPU rasteriser (Mesa llvmpipe / softpipe / swrast).
pub fn is_software_renderer(gl_renderer: &str) -> bool {
    let n = gl_renderer.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swrast"]
        .iter()
        .any(|s| n.contains(s))
}

/// Low-power rendering: on for software renderers unless
/// `GLAZE_LOW_POWER=0`; `GLAZE_LOW_POWER=1` forces it on.
pub fn low_power_for(gl_renderer: &str) -> bool {
    match std::env::var("GLAZE_LOW_POWER")
        .ok()
        .as_deref()
        .map(str::trim)
    {
        Some("1" | "on" | "true") => true,
        Some("0" | "off" | "false") => false,
        _ => is_software_renderer(gl_renderer),
    }
}

/// Snapshot the textures of a window's surface tree (for its close
/// animation). Must run before the surfaces are destroyed.
pub fn capture_window(renderer: &mut GlesRenderer, window: &Window) -> Vec<GhostSurface> {
    let Some(root) = window.wl_surface() else {
        return Vec::new();
    };
    let geo_loc = window.geometry().loc;
    capture_tree(renderer, &root, geo_loc)
}

/// Snapshot any surface tree (layer surfaces: menus, the start menu), with
/// offsets relative to its origin.
pub fn capture_surface(renderer: &mut GlesRenderer, root: &WlSurface) -> Vec<GhostSurface> {
    capture_tree(renderer, root, Point::from((0, 0)))
}

fn capture_tree(
    renderer: &mut GlesRenderer,
    root: &WlSurface,
    geo_loc: Point<i32, Logical>,
) -> Vec<GhostSurface> {
    let context = renderer.context_id();
    let mut out = Vec::new();
    with_surface_tree_downward(
        root,
        Point::<i32, Logical>::from((0, 0)),
        // The tree walk already holds each surface's state lock: read it
        // through `states`, never `with_renderer_surface_state` (that locks
        // again and deadlocks the compositor).
        |_surface, states, loc| {
            let mut loc = *loc;
            let view = states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|d| d.lock().unwrap().view());
            match view.map(Some) {
                Some(Some(view)) => {
                    loc += view.offset;
                    TraversalAction::DoChildren(loc)
                }
                _ => TraversalAction::SkipChildren,
            }
        },
        |_surface, states, loc| {
            let captured = states
                .data_map
                .get::<RendererSurfaceStateUserData>()
                .and_then(|d| {
                    let s = d.lock().unwrap();
                    let view = s.view()?;
                    let texture = s.texture::<GlesTexture>(context.clone())?.clone();
                    Some((texture, view, s.buffer_scale(), s.buffer_transform()))
                });
            if let Some((texture, view, buffer_scale, transform)) = captured {
                out.push(GhostSurface {
                    id: Id::new(),
                    texture,
                    context: context.clone(),
                    offset: *loc + view.offset - geo_loc,
                    size: view.dst,
                    src: view.src,
                    scale: buffer_scale,
                    transform,
                });
            }
        },
        |_, _, _| true,
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::{edge_strips, PhysicalRect};
    use glaze_motion::body::Body;
    use glaze_motion::motion::Params;

    #[test]
    fn the_gap_beside_a_late_client_is_filled_from_its_edge() {
        let rect = |x: i32, y: i32, w: i32, h: i32| PhysicalRect::new((x, y).into(), (w, h).into());
        let from = rect(100, 50, 400, 300);
        // Pulled out by the bottom right corner, and by the top left one.
        for to in [rect(100, 50, 430, 320), rect(70, 30, 430, 320)] {
            let strips = edge_strips(from, to);
            assert_eq!(strips.len(), 3);
            let gaps: i32 = strips.iter().map(|(_, g)| g.size.w * g.size.h).sum();
            assert_eq!(gaps, 430 * 320 - 400 * 300);
            for (edge, gap) in &strips {
                assert!(from.contains_rect(*edge) && to.contains_rect(*gap));
                assert!(!from.overlaps(*gap));
            }
        }
        // Pushed in, the frame cuts and nothing is open. One way out and
        // the other in, only what is in the frame is filled.
        assert!(edge_strips(from, rect(100, 50, 380, 280)).is_empty());
        let mixed = edge_strips(from, rect(100, 50, 420, 280));
        assert_eq!(mixed.len(), 1);
        assert_eq!(mixed[0].1, rect(500, 50, 20, 280));
    }

    #[test]
    fn a_flat_window_shrinks_whole_on_its_way_to_the_taskbar() {
        let params = Params {
            core: true,
            ..Params::default()
        };
        let mut body = Body::new([137.0, 28.0, 960.0, 680.0]);
        body.minimize(&params, true);
        let button = (500.0, 780.0, 10.0);
        let mut last = 960.0;
        for _ in 0..60 {
            body.springs().for_each(|s| s.step(1.0 / 60.0));
            let (rows, opacity, _) = body.pose(&params, button);
            let v = flat_visual(&rows, opacity);
            assert!(v.rect.w <= last && (v.rect.w / v.rect.h - 960.0 / 680.0).abs() < 0.01);
            last = v.rect.w;
        }
        assert!(last < 120.0 && flat_visual(&body.pose(&params, button).0, 0.0).alpha == 0.0);
    }
}

//! Live state of the running Glaze compositor (Linux only).
//!
//! [`State`] owns every Smithay protocol state object plus the portable
//! [`WindowManager`] (the policy brain) and the per-window render data
//! (frames, animations). The `impl <Protocol>Handler for State` blocks live in
//! [`crate::handlers`], one file per protocol, following anvil's layout.
//!
//! The one rule that keeps this file manageable: **policy changes go through
//! `self.wm`, then [`State::apply_layout`] mirrors the result onto surfaces**
//! (map/unmap, configure sizes and states, keyboard focus, animations,
//! foreign-toplevel state). Nothing else moves windows.

use smithay::wayland::seat::WaylandFocus;
use std::ffi::OsString;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use calloop::{LoopHandle, LoopSignal};
use glaze_common::keyboard::{self, Keymap};
use glaze_wm::{LayoutScope, ModeRequest, Rect};
use smithay::backend::renderer::element::memory::MemoryRenderBuffer;
use smithay::backend::renderer::gles::GlesTexture;
use smithay::backend::renderer::ContextId;
use smithay::desktop::{
    layer_map_for_output, PopupGrab, PopupManager, Space, Window, WindowSurfaceType,
};
use smithay::input::keyboard::XkbConfig;
use smithay::input::pointer::{CursorImageStatus, PointerHandle};
use smithay::input::{Seat, SeatState};
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::utils::{Logical, Point, Rectangle, Serial, Size, SERIAL_COUNTER};
use smithay::wayland::compositor::{with_states, CompositorClientState, CompositorState};
use smithay::wayland::foreign_toplevel_list::{ForeignToplevelHandle, ForeignToplevelListState};
use smithay::wayland::fractional_scale::FractionalScaleManagerState;
use smithay::wayland::output::OutputManagerState;
use smithay::wayland::selection::data_device::DataDeviceState;
use smithay::wayland::selection::primary_selection::PrimarySelectionState;
use smithay::wayland::shell::wlr_layer::WlrLayerShellState;
use smithay::wayland::shell::xdg::decoration::XdgDecorationState;
use smithay::wayland::shell::xdg::{ToplevelSurface, XdgShellState, XdgToplevelSurfaceData};
use smithay::wayland::shm::ShmState;
use smithay::wayland::viewporter::ViewporterState;
use tracing::{debug, info, warn};

use glaze_motion::body::{self, Body, Held, NECK};
use glaze_motion::motion::Params;
use glaze_motion::sysanim::Speed;

use crate::anim::{AnimKind, FrameStats, MotionConfig, RectF, WindowAnim};
use crate::backend::BackendData;
use crate::foreign_toplevel::WlrForeignToplevelState;
use crate::frame::{Button, Insets, Palette, TitleState};
use crate::render::FrameParts;
use crate::soft::Soft;
use crate::wm::WindowManager;

/// Logical seat name.
pub const SEAT_NAME: &str = "seat0";
const KEY_REPEAT_DELAY_MS: i32 = 300;
const KEY_REPEAT_RATE_HZ: i32 = 30;

/// Per-client data Smithay requires.
#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, client_id: ClientId) {
        debug!(?client_id, "client initialised");
    }
    fn disconnected(&self, client_id: ClientId, reason: DisconnectReason) {
        match reason {
            DisconnectReason::ProtocolError(ref e) => {
                warn!(?client_id, error = %e, "client killed for a protocol error")
            }
            _ => debug!(?client_id, ?reason, "client disconnected"),
        }
    }
}

/// One toplevel and everything Glaze draws for it.
pub struct WindowEntry {
    /// `None` until the first buffer commit maps it into the window manager.
    pub id: Option<String>,
    pub window: Window,
    /// Glaze draws the frame (xdg-decoration negotiated server-side).
    pub ssd: bool,
    /// The outer rect last applied (what the window rests at).
    pub rest: Option<Rect>,
    /// How it moves and what shape it has, from the first time it is placed.
    pub body: Option<Body>,
    pub soft: Soft,
    /// Only for the slide to another workspace.
    pub anim: Option<WindowAnim>,
    /// In the render list. A minimising window stays shown until its
    /// animation ends.
    pub shown: bool,
    pub title_state: Option<TitleState>,
    pub title_buffer: Option<TitleBuffer>,
    pub hovered: Option<Button>,
    pub pressed: Option<Button>,
    pub ext_handle: Option<ForeignToplevelHandle>,
    pub parts: FrameParts,
    /// How often the client asked for client-side decorations.
    pub csd_requests: u8,
    /// Snapshot (old outer rect + textures) shown during a size morph.
    pub morph: Option<(Rect, Vec<GhostSurface>)>,
    /// Where the change of place it is in began.
    pub resize_from: [f64; 4],
    /// When the client drew the size of this change.
    pub answered: Option<Duration>,
    /// Previous title bar and when the crossfade to the new one started.
    pub prev_title: Option<(TitleBuffer, Duration)>,
}

impl WindowEntry {
    pub fn new(window: Window) -> Self {
        Self {
            id: None,
            window,
            ssd: false,
            rest: None,
            body: None,
            soft: Soft::default(),
            anim: None,
            shown: false,
            title_state: None,
            title_buffer: None,
            hovered: None,
            pressed: None,
            ext_handle: None,
            parts: FrameParts::default(),
            csd_requests: 0,
            morph: None,
            resize_from: [0.0; 4],
            answered: None,
            prev_title: None,
        }
    }

    /// Send it to `rect`. The pre-resize texture is kept while it shrinks: a
    /// fast client can commit the smaller layout on frame two, and stretching
    /// that back to the old bounds would enlarge its contents first.
    pub(crate) fn start_resize(
        &mut self,
        rect: Rect,
        insets: Insets,
        backend: Option<&mut crate::backend::BackendData>,
        go: impl FnOnce(&mut Body),
    ) {
        let Some(body) = &mut self.body else {
            return;
        };
        let from = body.now();
        let resting = body.rect.iter().all(|s| s.is_settled());
        go(body);
        if resting {
            self.morph = None;
        }
        self.resize_from = from;
        self.answered = None;
        let to = body_rect(rect);
        if self.morph.is_none() && (to[2] != from[2] || to[3] != from[3]) {
            let size = self.window.geometry().size;
            if let Some(backend) = backend.filter(|_| size.w > 0 && size.h > 0) {
                let surfaces = backend.capture_window(&self.window);
                if !surfaces.is_empty() {
                    let source = insets.outer(Rect::new(0, 0, size.w, size.h));
                    self.morph = Some((source, surfaces));
                }
            }
        }
        if body.rect.iter().all(|s| s.is_settled()) {
            self.morph = None;
        }
    }

    /// How far a change of place has come, from 0 to 1.
    pub(crate) fn resized(&self) -> f64 {
        let Some(body) = &self.body else {
            return 1.0;
        };
        let (now, to) = (body.now(), body.goal());
        let left = (0..4)
            .filter(|i| (to[*i] - self.resize_from[*i]).abs() > 1.0)
            .map(|i| ((to[i] - now[i]) / (to[i] - self.resize_from[i])).abs());
        1.0 - left.fold(0.0, f64::max).min(1.0)
    }

    /// The xdg toplevel (`None` for an X11 window).
    pub fn toplevel(&self) -> Option<&ToplevelSurface> {
        self.window.toplevel()
    }

    /// The X11 window (XWayland), if this is one.
    pub fn x11(&self) -> Option<&smithay::xwayland::X11Surface> {
        self.window.x11_surface()
    }

    /// The root wl_surface (an X11 window has none until XWayland
    /// associates it).
    pub fn wl_surface(&self) -> Option<WlSurface> {
        self.window.wl_surface().map(|s| s.into_owned())
    }

    pub fn insets(&self, wm: &WindowManager) -> Insets {
        let fullscreen = self
            .id
            .as_deref()
            .and_then(|id| wm.get(id))
            .is_some_and(|w| w.fullscreen);
        if self.ssd && !fullscreen {
            Insets::FRAMED
        } else {
            Insets::NONE
        }
    }
}

/// A textured snapshot of one surface of a closing window.
pub struct GhostSurface {
    pub id: smithay::backend::renderer::element::Id,
    pub texture: GlesTexture,
    pub context: ContextId<GlesTexture>,
    /// Offset of the surface from the client geometry origin.
    pub offset: Point<i32, Logical>,
    pub size: Size<i32, Logical>,
    pub src: Rectangle<f64, Logical>,
    pub scale: i32,
    pub transform: smithay::utils::Transform,
}

/// A painted title bar and its size in logical pixels (scale 1).
#[derive(Clone)]
pub struct TitleBuffer {
    pub buffer: MemoryRenderBuffer,
    pub size: (i32, i32),
    pub state: TitleState,
}

impl TitleBuffer {
    pub fn paint(state: TitleState, palette: &Palette, font: Option<&ab_glyph::FontVec>) -> Self {
        let canvas = crate::frame::paint_title_bar(&state, palette, font);
        let k = canvas.scale;
        // Opaque below the rounded corners: lets the damage tracker
        // skip what is underneath the title bar.
        let opaque = smithay::utils::Rectangle::new(
            (0, 5 * k).into(),
            (canvas.width, (canvas.height - 5 * k).max(0)).into(),
        );
        Self {
            buffer: MemoryRenderBuffer::from_slice(
                &canvas.data,
                smithay::backend::allocator::Fourcc::Argb8888,
                (canvas.width, canvas.height),
                k,
                smithay::utils::Transform::Normal,
                Some(vec![opaque]),
            ),
            size: (canvas.width / k, canvas.height / k),
            state,
        }
    }
}

/// Last presented shell popup. Texture handles share the renderer's storage.
pub struct PopupFrame {
    pub parent: smithay::reexports::wayland_server::backend::ObjectId,
    pub rest: Rect,
    /// Without the shadow.
    pub inner: Rect,
    pub surfaces: Vec<GhostSurface>,
}

pub type PopupFrames =
    std::collections::HashMap<smithay::reexports::wayland_server::backend::ObjectId, PopupFrame>;

/// A window that is gone but still animating out.
pub struct Ghost {
    /// Shell popups stay in their parent surface's layer while closing.
    pub popup_parent: Option<smithay::reexports::wayland_server::backend::ObjectId>,
    pub rest: Rect,
    pub insets: Insets,
    pub surfaces: Vec<GhostSurface>,
    pub title_buffer: Option<TitleBuffer>,
    pub parts: FrameParts,
    pub anim: WindowAnim,
    /// For a window, which keeps the shape it had.
    pub body: Option<(Body, Soft)>,
    /// For a popup or notice, with its part inside the shadow.
    pub pop: Option<(crate::pop::Pop, Rect)>,
}

impl Ghost {
    pub fn done(&self, now: Duration) -> bool {
        match (&self.body, &self.pop) {
            (Some((body, _)), _) => body.closed(),
            (_, Some((pop, _))) => pop.gone(),
            _ => self.anim.is_done(now),
        }
    }
}

pub fn body_rect(r: Rect) -> [f64; 4] {
    [r.x, r.y, r.w, r.h].map(f64::from)
}

/// Startup options.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub spawn: Vec<String>,
    pub motion: MotionConfig,
    /// `--anim-speed`, `--reduced-motion` or `GLAZE_ANIM_SPEED` given: the
    /// config's `[motion]` no longer applies.
    pub motion_override: bool,
    pub dark: bool,
    pub size: Option<(i32, i32)>,
}

/// Cached Alt+Tab switcher card: `(rows, selected_index, buffer, (width, height))`.
pub type SwitcherCard = (
    Vec<crate::frame::SwitcherRow>,
    usize,
    MemoryRenderBuffer,
    (i32, i32),
);

pub struct State {
    pub display_handle: DisplayHandle,
    pub loop_handle: LoopHandle<'static, State>,
    pub loop_signal: LoopSignal,
    pub socket_name: OsString,
    pub control_socket: Option<std::path::PathBuf>,
    spawned_clients: Vec<Child>,

    pub compositor_state: CompositorState,
    pub shm_state: ShmState,
    pub xdg_shell_state: XdgShellState,
    pub xdg_decoration_state: XdgDecorationState,
    pub kde_decoration_state: smithay::wayland::shell::kde::decoration::KdeDecorationState,
    /// Surfaces that agreed to server-side frames over the KDE protocol.
    pub kde_ssd: Vec<WlSurface>,
    pub layer_shell_state: WlrLayerShellState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub primary_selection_state: PrimarySelectionState,
    /// `zwlr_data_control_manager_v1` (wl-copy/wl-paste, cliphist).
    pub data_control_state: smithay::wayland::selection::wlr_data_control::DataControlState,
    pub output_manager_state: OutputManagerState,
    pub viewporter_state: ViewporterState,
    pub fractional_scale_state: FractionalScaleManagerState,
    pub foreign_toplevel_list_state: ForeignToplevelListState,
    pub wlr_foreign_toplevel: WlrForeignToplevelState,
    pub screencopy: crate::screencopy::ScreencopyState,
    pub cursor_shape_state: smithay::wayland::cursor_shape::CursorShapeManagerState,
    pub session_lock_state: smithay::wayland::session_lock::SessionLockManagerState,
    pub xwayland_shell_state: smithay::wayland::xwayland_shell::XWaylandShellState,
    /// The X11 window manager once XWayland is ready.
    pub xwm: Option<smithay::xwayland::X11Wm>,
    /// XWayland display number (`DISPLAY=:N`).
    pub xdisplay: Option<u32>,
    /// Glaze Core shell, drawn by the compositor (`GLAZE_PROFILE=core`).
    pub core: Option<crate::core_shell::Core>,
    /// Mapped override-redirect X11 windows (menus, tooltips).
    pub x11_override: Vec<smithay::xwayland::X11Surface>,
    /// ext-session-lock is active: only lock surfaces are drawn and get input.
    pub locked: bool,
    /// What each output's lock surface shows, for after it is gone.
    pub lock_shots: std::collections::HashMap<String, Vec<GhostSurface>>,
    /// The desktop on its way back after unlocking.
    pub flight: Option<crate::flight::Flight>,
    pub lock_surfaces: Vec<(Output, smithay::wayland::session_lock::LockSurface)>,
    pub last_locker_spawn: Option<Instant>,
    /// logind (DRM session only): lid inhibitor, sleep inhibitor, power calls.
    pub logind: Option<crate::logind::Logind>,
    /// The laptop lid is closed (libinput lid switch).
    pub lid_closed: bool,
    /// An external monitor was connected at the last lid check.
    pub lid_docked: bool,
    /// logind is waiting to sleep until the screen is locked.
    pub sleep_acks: Vec<std::sync::mpsc::Sender<()>>,
    pub popups: PopupManager,
    pub popup_grab: Option<PopupGrab<Self>>,

    pub seat: Seat<Self>,
    pub pointer: PointerHandle<Self>,
    pub cursor_status: CursorImageStatus,
    /// Icon of a client drag-and-drop in progress (drawn at the pointer).
    pub dnd_icon: Option<smithay::reexports::wayland_server::protocol::wl_surface::WlSurface>,
    /// The icon's hotspot: the sum of its surface offsets (`wl_surface.offset`).
    pub dnd_icon_offset: smithay::utils::Point<i32, smithay::utils::Logical>,
    /// The latest pointer button press, for drags started inside a popup.
    pub last_press: Option<Serial>,
    /// A drag started inside a grabbing popup: give the popup its grab back
    /// once the drag ends.
    pub dnd_from_popup: bool,
    pub pointer_location: Point<f64, Logical>,

    pub space: Space<Window>,
    /// The primary output: the window manager's work area lives here.
    pub output: Option<Output>,
    /// Every output, primary first (DRM backend: one per connector).
    pub outputs: Vec<Output>,
    pub backend: Option<BackendData>,
    /// Draw the pointer ourselves (DRM); nested, the parent draws it.
    pub software_cursor: bool,
    pub cursors: Option<crate::cursor::CursorCache>,
    /// Cursor the compositor wants over its own frames and grabs (resize
    /// edges, move); `None` = whatever the client under the pointer set.
    pub frame_cursor: Option<smithay::input::pointer::CursorIcon>,

    pub wm: WindowManager,
    pub windows: Vec<WindowEntry>,
    pub ghosts: Vec<Ghost>,
    pub popup_frames: PopupFrames,
    pub palette: Palette,
    pub title_font: Option<ab_glyph::FontVec>,
    pub motion: MotionConfig,

    pub start_time: Instant,
    pub needs_redraw: bool,
    pub frame_stats: FrameStats,
    pub last_stats_log: Instant,
    pub frames_total: u64,
    /// Event-loop wake-ups and renders that found nothing to draw, since the
    /// last frame-time log line (idle-redraw guard evidence).
    pub loop_wakeups: u64,
    pub empty_renders: u64,
    pub exit_requested: bool,
    /// Last left click on a title bar, for double-click maximise.
    pub last_title_click: Option<(String, Instant)>,
    /// Keys whose press triggered a shortcut; their release is swallowed.
    pub suppressed_keys: Vec<smithay::input::keyboard::Keycode>,
    /// A Super key went down with nothing else held and no other key or
    /// pointer button since: releasing it toggles the Start menu.
    pub lone_super: Option<smithay::input::keyboard::Keycode>,
    /// The lone Super was released: toggle Start after the key event.
    pub lone_super_fire: bool,

    /// Control-socket event subscribers (the Glaze shell's taskbar).
    pub subscribers: Vec<std::os::unix::net::UnixStream>,
    /// Window/workspace state may have changed since the last event.
    pub ipc_dirty: bool,
    /// What subscribers last saw (window infos, workspaces, layout).
    pub ipc_last: String,
    /// New window ids not announced yet.
    pub ipc_new: Vec<String>,
    /// mtimes of the config file and the colour-scheme file.
    pub config_stamp: Option<(Option<std::time::SystemTime>, Option<std::time::SystemTime>)>,
    theme_stamps: Vec<(std::path::PathBuf, Option<std::time::SystemTime>)>,
    system_keymap_stamp: [Option<std::time::SystemTime>; keyboard::SYSTEM_CONFIG_PATHS.len()],
    // Record failed requests too, so appearance changes do not keep retrying them.
    keyboard_keymaps: [Keymap; 2],
    applied_keymap: Keymap,
    /// (dark, accent) last derived from config, to apply only real changes.
    pub config_look: Option<Palette>,
    /// Motion from the command line / environment (wins over config).
    pub motion_override: bool,

    /// Smoothed render+queue time of recent frames (ms).
    pub frame_ema_ms: f64,
    /// Active workspace at the last layout (for slide direction).
    pub last_workspace: u32,
    /// When the bodies were moved last, or nothing after a pause.
    last_tick: Option<Duration>,
    /// The window held by its title bar, where it should be, and at which share
    /// of its width it is held.
    pub held: Option<(String, Rect, f64)>,
    /// Speed of the pointer that holds it.
    pub drag_speed: Speed,
    /// The last press on the taskbar or a menu. An app that starts right after
    /// comes out of there.
    pub shell_press: Option<(Duration, (f64, f64))>,
    /// When the Alt+Tab card appeared (fade/scale in).
    pub switcher_since: Duration,
    /// When the first lock surface came up, which fades in from there.
    pub locked_since: Option<Duration>,
    /// Told once nothing but the lock screen is visible. Until then the
    /// desktop is still drawn below it.
    pub locking: Option<smithay::wayland::session_lock::SessionLocker>,
    /// Log-out fade: when it started (the compositor exits at its end).
    pub exit_fade: Option<Duration>,
    pub fade_buf: smithay::backend::renderer::element::solid::SolidColorBuffer,
    /// Mapped layer sheets and their independently animated popup surfaces.
    pub layer_seen: std::collections::HashMap<
        smithay::reexports::wayland_server::backend::ObjectId,
        crate::anim::PopupMotion,
    >,
    /// Window being resized interactively and the dragged edges.
    pub resizing: Option<(String, crate::frame::Edges)>,
    /// Drag-to-edge snap target shown while moving a window.
    pub(crate) snap_panel: Option<crate::render::snap_ui::Panel>,
    /// The one before, on its way out.
    pub(crate) snap_left: Option<crate::render::snap_ui::Panel>,
    pub(crate) snap_release: Option<u32>,
    pub snap_preview: Option<SnapPreview>,
    pub preview_parts: FrameParts,
    /// Shell popups on their way in, by surface.
    pub pops: std::collections::HashMap<
        smithay::reexports::wayland_server::backend::ObjectId,
        crate::pop::Pop,
    >,
    /// What the shell asked for its next popup.
    pub next_popup: Option<String>,
    pub previews: crate::pop::Previews,
    /// Blur behind the taskbar and menus.
    pub panes: crate::glass::Panes,
    pub pane_look: crate::glass::Look,
    /// Task-button rectangles (global) reported by the shell: minimise and
    /// restore animate to/from them.
    pub minimize_rects: std::collections::HashMap<String, Rect>,
    /// Alt+Tab switcher card (painted when its content changes).
    pub switcher: Option<SwitcherCard>,
    pub(crate) overview: bool,
    pub(crate) overview_labels: crate::render::overview::Labels,
    pub(crate) overview_anim: Option<crate::anim::Tween>,
    pub(crate) overview_swipe: Option<Point<f64, Logical>>,
    pub(crate) workspace_slide: Option<crate::workspace_slide::Slide>,
    pub(crate) overview_press: Option<(crate::render::overview::Hit, Point<f64, Logical>)>,
    pub(crate) overview_drag: Option<(bool, f64)>,
}

/// The paper sheet that shows where a dragged window will snap.
#[derive(Debug, Clone)]
pub struct SnapPreview {
    pub window: String,
    pub zone: glaze_wm::SnapZone,
    pub target: Rect,
    pub from: RectF,
    pub start: Duration,
    pub duration: Duration,
}

impl SnapPreview {
    /// Current rect and opacity (grows out of the pointer's window).
    pub fn sample(&self, now: Duration) -> (RectF, f32) {
        let t = if self.duration.is_zero() {
            1.0
        } else {
            (now.saturating_sub(self.start).as_secs_f64() / self.duration.as_secs_f64())
                .clamp(0.0, 1.0)
        };
        let e = crate::anim::Easing::OutCubic.apply(t);
        (
            RectF::lerp(self.from, RectF::from(self.target), e),
            (0.35 + 0.65 * e) as f32,
        )
    }

    pub fn is_settling(&self, now: Duration) -> bool {
        now.saturating_sub(self.start) < self.duration
    }
}

impl State {
    pub fn new(
        display_handle: DisplayHandle,
        loop_handle: LoopHandle<'static, State>,
        loop_signal: LoopSignal,
        socket_name: OsString,
        options: &Options,
    ) -> std::io::Result<Self> {
        let dh = &display_handle;
        let compositor_state = CompositorState::new::<Self>(dh);
        let shm_state = ShmState::new::<Self>(dh, vec![]);
        let xdg_shell_state = XdgShellState::new::<Self>(dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(dh);
        let kde_decoration_state =
            smithay::wayland::shell::kde::decoration::KdeDecorationState::new::<Self>(
                dh,
                smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode::Server,
            );
        let layer_shell_state = WlrLayerShellState::new::<Self>(dh);
        let data_device_state = DataDeviceState::new::<Self>(dh);
        let primary_selection_state = PrimarySelectionState::new::<Self>(dh);
        let data_control_state =
            smithay::wayland::selection::wlr_data_control::DataControlState::new::<Self, _>(
                dh,
                Some(&primary_selection_state),
                |_| true,
            );
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(dh);
        let viewporter_state = ViewporterState::new::<Self>(dh);
        let fractional_scale_state = FractionalScaleManagerState::new::<Self>(dh);
        let foreign_toplevel_list_state = ForeignToplevelListState::new::<Self>(dh);
        let wlr_foreign_toplevel = WlrForeignToplevelState::new(dh);
        let screencopy = crate::screencopy::ScreencopyState::new(dh);
        let cursor_shape_state =
            smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Self>(dh);
        let xwayland_shell_state =
            smithay::wayland::xwayland_shell::XWaylandShellState::new::<Self>(dh);
        let session_lock_state =
            smithay::wayland::session_lock::SessionLockManagerState::new::<Self, _>(dh, |_| true);

        let mut seat_state = SeatState::new();
        let mut seat = seat_state.new_wl_seat(dh, SEAT_NAME);
        let pointer = seat.add_pointer();
        let config_path = glaze_common::paths::glaze_config_dir().join("config.toml");
        let keyboard = glaze_common::GlazeConfig::load_from(&config_path)
            .map(|config| config.keyboard)
            .unwrap_or_default();
        let system = Keymap::system();
        let keyboard_keymaps = [system.with_preference(&keyboard), system];
        let applied_keymap = configure_keyboard(&keyboard_keymaps, None, |keymap| {
            seat.add_keyboard(keymap, KEY_REPEAT_DELAY_MS, KEY_REPEAT_RATE_HZ)
                .map(|_| ())
        })?;

        let title_font = match crate::frame::load_title_font() {
            Some((font, path)) => {
                info!(font = %path, "title font loaded");
                Some(font)
            }
            None => {
                warn!("no title font found: frames are drawn without title text");
                None
            }
        };

        info!(
            "bound globals: wl_compositor, wl_subcompositor, wl_shm, wl_seat, wl_data_device_manager, \
             zwp_primary_selection_device_manager_v1, wl_output, zxdg_output_manager_v1, xdg_wm_base, \
             zxdg_decoration_manager_v1, zwlr_layer_shell_v1, wp_viewporter, \
             wp_fractional_scale_manager_v1, ext_foreign_toplevel_list_v1, \
             zwlr_foreign_toplevel_manager_v1, wp_cursor_shape_manager_v1, ext_session_lock_manager_v1, \
             org_kde_kwin_server_decoration_manager, zwlr_data_control_manager_v1, zwlr_screencopy_manager_v1"
        );

        Ok(Self {
            display_handle,
            loop_handle,
            loop_signal,
            socket_name,
            control_socket: None,
            spawned_clients: Vec::new(),
            compositor_state,
            shm_state,
            xdg_shell_state,
            xdg_decoration_state,
            kde_decoration_state,
            kde_ssd: Vec::new(),
            layer_shell_state,
            seat_state,
            data_device_state,
            primary_selection_state,
            data_control_state,
            output_manager_state,
            viewporter_state,
            fractional_scale_state,
            foreign_toplevel_list_state,
            wlr_foreign_toplevel,
            screencopy,
            cursor_shape_state,
            session_lock_state,
            xwayland_shell_state,
            xwm: None,
            xdisplay: None,
            core: None,
            x11_override: Vec::new(),
            locked: false,
            lock_shots: Default::default(),
            flight: None,
            lock_surfaces: Vec::new(),
            last_locker_spawn: None,
            logind: None,
            lid_closed: false,
            lid_docked: false,
            sleep_acks: Vec::new(),
            popups: PopupManager::default(),
            popup_grab: None,
            seat,
            pointer,
            cursor_status: CursorImageStatus::default_named(),
            dnd_icon: None,
            dnd_icon_offset: (0, 0).into(),
            last_press: None,
            dnd_from_popup: false,
            pointer_location: Point::from((0.0, 0.0)),
            space: Space::default(),
            output: None,
            outputs: Vec::new(),
            backend: None,
            software_cursor: false,
            cursors: None,
            frame_cursor: None,
            wm: WindowManager::new(Rect::new(0, 0, 1280, 800)),
            windows: Vec::new(),
            ghosts: Vec::new(),
            popup_frames: Default::default(),
            palette: if options.dark {
                Palette::clay_dark()
            } else {
                Palette::clay_light()
            },
            title_font,
            motion: options.motion,
            start_time: Instant::now(),
            needs_redraw: true,
            frame_stats: FrameStats::default(),
            last_stats_log: Instant::now(),
            frames_total: 0,
            loop_wakeups: 0,
            empty_renders: 0,
            exit_requested: false,
            last_title_click: None,
            suppressed_keys: Vec::new(),
            lone_super: None,
            lone_super_fire: false,
            subscribers: Vec::new(),
            ipc_dirty: true,
            ipc_last: String::new(),
            ipc_new: Vec::new(),
            config_stamp: None,
            theme_stamps: Vec::new(),
            system_keymap_stamp: [None; keyboard::SYSTEM_CONFIG_PATHS.len()],
            keyboard_keymaps,
            applied_keymap,
            config_look: None,
            motion_override: options.motion_override,
            snap_panel: None,
            snap_left: None,
            snap_release: None,
            snap_preview: None,
            resizing: None,
            frame_ema_ms: 0.0,
            last_workspace: 0,
            last_tick: None,
            held: None,
            drag_speed: Speed::default(),
            shell_press: None,
            switcher_since: Duration::ZERO,
            locked_since: None,
            locking: None,
            exit_fade: None,
            fade_buf: Default::default(),
            layer_seen: Default::default(),
            preview_parts: FrameParts::default(),
            switcher: None,
            overview: false,
            overview_labels: Default::default(),
            overview_anim: None,
            overview_swipe: None,
            workspace_slide: None,
            overview_press: None,
            overview_drag: None,
            pops: Default::default(),
            next_popup: None,
            previews: Default::default(),
            panes: Default::default(),
            pane_look: Default::default(),
            minimize_rects: Default::default(),
        })
    }

    /// Global position of the layer surface with `namespace` (any output).
    pub fn layer_origin(&self, namespace: &str) -> Option<(i32, i32)> {
        for output in &self.outputs {
            let out_loc = self.space.output_geometry(output)?.loc;
            let found = {
                let map = layer_map_for_output(output);
                let layer = map.layers().find(|l| l.namespace() == namespace).cloned();
                layer.and_then(|l| map.layer_geometry(&l))
            };
            if let Some(g) = found {
                return Some((out_loc.x + g.loc.x, out_loc.y + g.loc.y));
            }
        }
        None
    }

    /// Replace the frame palette and repaint every title bar.
    pub fn set_palette(&mut self, palette: Palette) {
        if self.palette == palette {
            return;
        }
        self.palette = palette;
        for entry in &mut self.windows {
            entry.title_state = None;
        }
        self.refresh_titles();
        self.needs_redraw = true;
    }

    /// Reload the keyboard layout, frame palette and motion when their files change.
    pub fn reload_config(&mut self, force: bool) {
        let dir = glaze_common::paths::glaze_config_dir();
        let cfg_path = dir.join("config.toml");
        let scheme_path = dir.join("colour-scheme");
        let mtime = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let stamp = (mtime(&cfg_path), mtime(&scheme_path));
        let system_keymap_stamp =
            keyboard::SYSTEM_CONFIG_PATHS.map(|path| mtime(std::path::Path::new(path)));
        if !force
            && self.config_stamp == Some(stamp)
            && self.system_keymap_stamp == system_keymap_stamp
            && self
                .theme_stamps
                .iter()
                .all(|(path, stamp)| mtime(path) == *stamp)
        {
            return;
        }
        self.config_stamp = Some(stamp);
        self.system_keymap_stamp = system_keymap_stamp;
        let cfg = glaze_common::config::GlazeConfig::load_from(&cfg_path).ok();
        if cfg.is_some() || stamp.0.is_none() {
            let keyboard = cfg
                .as_ref()
                .map(|cfg| cfg.keyboard.clone())
                .unwrap_or_default();
            let system = Keymap::system();
            let next = [system.with_preference(&keyboard), system];
            if next != self.keyboard_keymaps {
                if let Some(keyboard) = self.seat.get_keyboard() {
                    let previous = self.applied_keymap.clone();
                    match configure_keyboard(&next, Some(&previous), |keymap| {
                        keyboard.set_xkb_config(self, keymap)
                    }) {
                        Ok(applied) => self.applied_keymap = applied,
                        Err(error) => warn!(%error, "keeping the current keyboard layout"),
                    }
                }
                self.keyboard_keymaps = next;
            }
        }
        self.theme_stamps = cfg
            .as_ref()
            .and_then(|c| c.appearance.theme_file.as_deref())
            .map(|spec| {
                let dirs = glaze_common::config_check::theme_dirs();
                glaze_common::config_check::theme_file_candidates(spec, &dirs)
                    .into_iter()
                    .map(|path| {
                        let stamp = mtime(&path);
                        (path, stamp)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let file_scheme = std::fs::read_to_string(&scheme_path)
            .ok()
            .map(|s| s.trim().to_owned());
        let dark = match file_scheme.as_deref() {
            Some("dark") => true,
            Some("light") => false,
            _ => cfg.as_ref().is_some_and(config_is_dark),
        };
        let palette = Palette::for_config(cfg.as_ref().unwrap_or(&Default::default()), dark);
        if force || self.config_look != Some(palette) {
            info!(dark, "frame colours from config");
            self.config_look = Some(palette);
            self.set_palette(palette);
        }
        if let (Some(c), false) = (&cfg, self.motion_override) {
            use glaze_common::config::MotionStyle;
            let base = 1.0 / c.motion.speed.clamp(0.25, 4.0);
            let motion = MotionConfig {
                speed: match c.motion.style {
                    MotionStyle::Snappy => base * 0.65,
                    _ => base,
                },
                reduced: c.appearance.reduced_motion || c.motion.style == MotionStyle::Off,
                intensity: crate::anim::Intensity::parse(&c.motion.intensity).unwrap_or_default(),
                low_power: self.motion.low_power,
                bounce: c.motion.bounce,
                blur: c.motion.blur,
            };
            let look = crate::glass::Look::new(&c.motion);
            self.needs_redraw |= look != self.pane_look;
            self.pane_look = look;
            if motion != self.motion {
                info!(speed = motion.speed, reduced = motion.reduced, intensity = ?motion.intensity, "motion from config");
                self.motion = motion;
            }
        }
    }

    /// Tell control-socket subscribers about changes (once per dispatch).
    pub fn flush_ipc_events(&mut self) {
        if self.subscribers.is_empty() {
            self.ipc_new.clear();
            return;
        }
        let mut lines: Vec<String> = self
            .ipc_new
            .drain(..)
            .map(|id| {
                serde_json::json!({"kind":"event","scope":"window","change":"new","id":id})
                    .to_string()
            })
            .collect();
        if self.ipc_dirty {
            self.ipc_dirty = false;
            let sig = serde_json::json!([
                self.wm.window_infos(),
                self.wm.workspace_infos(),
                self.wm.active_mode().as_str()
            ])
            .to_string();
            if sig != self.ipc_last {
                self.ipc_last = sig;
                lines.push(
                    serde_json::json!({"kind":"event","scope":"window","change":"change"})
                        .to_string(),
                );
            }
        }
        if lines.is_empty() {
            return;
        }
        let mut payload = lines.join("\n");
        payload.push('\n');
        self.subscribers.retain(|s| {
            use std::io::Write;
            let _ = s.set_nonblocking(true);
            match (&*s).write(payload.as_bytes()) {
                Ok(n) if n == payload.len() => true,
                Ok(_) => true, // short write: the next event resyncs anyway
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => true,
                Err(_) => {
                    info!("control: event subscriber gone");
                    false
                }
            }
        });
    }

    /// Housekeeping after a frame was rendered for `output`.
    pub fn after_render(&mut self, output: &Output) {
        self.space.refresh();
        self.popups.cleanup();
        layer_map_for_output(output).cleanup();
        let _ = self.display_handle.flush_clients();
    }

    /// Monotonic animation clock.
    pub fn now(&self) -> Duration {
        self.start_time.elapsed()
    }

    /// Log out with a short fade to ink; the loop stops when it ends.
    pub fn request_exit_animated(&mut self) {
        if self
            .motion
            .duration(crate::anim::durations::LOGOUT)
            .is_zero()
        {
            self.request_exit();
            return;
        }
        if self.exit_fade.is_none() {
            self.exit_fade = Some(self.now());
            self.needs_redraw = true;
        }
    }

    /// Stop the loop once the log-out fade has run.
    pub fn check_exit_fade(&mut self) {
        if let Some(t) = self.exit_fade {
            if self.now().saturating_sub(t) >= self.motion.duration(crate::anim::durations::LOGOUT)
            {
                self.request_exit();
            }
        }
    }

    /// Software GL (llvmpipe): drop the effects that cost the most per
    /// pixel there (frame shadows, snapshot morphs, title crossfades, the
    /// High intensity open scale). `GLAZE_LOW_POWER=0|1` overrides.
    pub fn set_renderer(&mut self, gl_renderer: &str) {
        let low_power = crate::render::low_power_for(gl_renderer);
        info!(gl_renderer, low_power, "renderer");
        self.motion.low_power = low_power;
    }

    pub fn request_exit(&mut self) {
        self.exit_requested = true;
        self.loop_signal.stop();
    }

    /// The event loop must wake on its own soon: an animation is running or
    /// a redraw is still owed (otherwise it sleeps until an event).
    pub fn wants_tick(&self) -> bool {
        self.needs_redraw || self.animating()
    }

    /// Anything animating right now (forces a redraw every frame).
    pub fn animating(&self) -> bool {
        let now = self.now();
        self.windows
            .iter()
            .any(|w| {
                w.anim.is_some_and(|a| !a.is_done(now))
                    || w.body.as_ref().is_some_and(|b| w.shown && b.moving())
            })
            // A drag needs the clock even while the pointer rests.
            || self.held.is_some()
            || self.overview_anim.is_some_and(|a| !a.is_done(now))
            || self
                .workspace_slide
                .as_ref()
                .is_some_and(|slide| slide.settling())
            || !self.ghosts.is_empty()
            || self.flight.is_some()
            || self.snap_left.is_some()
            || self.snap_panel.as_ref().is_some_and(|p| p.moving())
            || self.pops.values().any(crate::pop::Pop::moving)
            || self
                .snap_preview
                .as_ref()
                .is_some_and(|p| p.is_settling(now))
            || self.windows.iter().any(|w| {
                w.prev_title.as_ref().is_some_and(|(_, t)| {
                    now.saturating_sub(*t) < self.motion.duration(crate::anim::durations::FOCUS)
                })
            })
            || (self.switcher.is_some()
                && now.saturating_sub(self.switcher_since)
                    < self.motion.duration(crate::anim::durations::SWITCHER))
            || (self.locked
                && (self.locking.is_some()
                    || self.locked_since.is_some_and(|t| {
                        now.saturating_sub(t) < self.motion.duration(crate::anim::durations::LOCK)
                    })))
            || self.exit_fade.is_some()
            || crate::core_shell::animating(self)
            || self
                .layer_seen
                .values()
                .any(crate::anim::PopupMotion::running)
    }

    // --- lookup ---------------------------------------------------------------

    pub fn entry_for_surface(&self, surface: &WlSurface) -> Option<usize> {
        self.windows
            .iter()
            .position(|w| w.window.wl_surface().is_some_and(|s| *s == *surface))
    }

    pub fn entry_for_id(&self, id: &str) -> Option<usize> {
        self.windows
            .iter()
            .position(|w| w.id.as_deref() == Some(id))
    }

    // --- output -----------------------------------------------------------------

    /// Output size or layer exclusive zones changed: recompute the work area
    /// and re-apply the layout.
    pub fn update_work_area(&mut self) {
        let Some(output) = self.output.clone() else {
            return;
        };
        let Some(geo) = self.space.output_geometry(&output) else {
            return;
        };
        let zone = {
            let mut map = layer_map_for_output(&output);
            map.arrange();
            map.non_exclusive_zone()
        };
        let out = Rect::new(geo.loc.x, geo.loc.y, geo.size.w, geo.size.h);
        let mut area = Rect::new(
            geo.loc.x + zone.loc.x,
            geo.loc.y + zone.loc.y,
            zone.size.w,
            zone.size.h,
        );
        if self.core.is_some() {
            // The Core taskbar is drawn by us, not a layer surface.
            let bottom = geo.loc.y + geo.size.h - glaze_core_shell::BAR_H;
            area.h = area.h.min(bottom - area.y);
        }
        if out != self.wm.output() || area != self.wm.work_area() {
            info!(?out, ?area, "work area");
            self.wm.set_output(out, area);
            self.apply_layout(true);
        }
    }

    // --- windows ----------------------------------------------------------------

    /// A client committed its first buffer: hand the window to the manager.
    pub fn manage_window(&mut self, index: usize) {
        let (title, app_id) = window_metadata(&self.windows[index]);
        let insets = self.windows[index].insets(&self.wm);
        let geo = self.windows[index].window.geometry();
        let outer = insets.outer(Rect::new(0, 0, geo.size.w.max(1), geo.size.h.max(1)));
        let pinned = match (self.windows[index].toplevel(), self.windows[index].x11()) {
            (Some(t), _) => t.parent().is_some(),
            (None, Some(x)) => x.is_transient_for().is_some() || x.is_popup(),
            _ => false,
        };
        let id = self.wm.add_window(
            app_id.clone(),
            title.clone().unwrap_or_default(),
            (outer.w, outer.h),
            pinned,
        );
        info!(id = %id, title = ?title, app_id = ?app_id, ssd = self.windows[index].ssd, "toplevel mapped");
        let handle = self.foreign_toplevel_list_state.new_toplevel::<Self>(
            title.clone().unwrap_or_default(),
            app_id.clone().unwrap_or_default(),
        );
        handle.send_done();
        let entry = &mut self.windows[index];
        entry.id = Some(id.clone());
        entry.ext_handle = Some(handle);
        self.update_snap_minimum(index, &id);
        self.ipc_new.push(id.clone());
        self.wlr_foreign_toplevel_new(&id);
        self.apply_layout(true);
        self.restore_window_keyboard_focus();
    }

    pub(crate) fn update_snap_minimum(&mut self, index: usize, id: &str) {
        self.wm.set_min_outer(id, self.limits(index).0);
    }

    /// The least and most a window can be, with its frame.
    fn limits(&self, index: usize) -> ((i32, i32), (i32, i32)) {
        use smithay::wayland::{compositor::with_states, shell::xdg::SurfaceCachedState};
        let entry = &self.windows[index];
        let (min, max) = if let Some(top) = entry.toplevel() {
            with_states(top.wl_surface(), |states| {
                let mut cached = states.cached_state.get::<SurfaceCachedState>();
                (cached.current().min_size, cached.current().max_size)
            })
        } else {
            let x11 = entry.x11();
            (
                x11.and_then(|x| x.min_size()).unwrap_or_default(),
                x11.and_then(|x| x.max_size()).unwrap_or_default(),
            )
        };
        let insets = if entry.ssd {
            Insets::FRAMED
        } else {
            Insets::NONE
        };
        let (w, h) = (insets.left + insets.right, insets.top + insets.bottom);
        // 0 is no limit.
        let most = |v: i32, frame| {
            if v > 0 {
                v.saturating_add(frame)
            } else {
                i32::MAX
            }
        };
        (
            (min.w.saturating_add(w), min.h.saturating_add(h)),
            (most(max.w, w), most(max.h, h)),
        )
    }

    pub(crate) fn size_limits(&self, id: &str) -> ((i32, i32), (i32, i32)) {
        self.entry_for_id(id)
            .map_or(((0, 0), (i32::MAX, i32::MAX)), |i| self.limits(i))
    }

    /// Let go after a resize: a window whose app took another size than it was
    /// pulled to, as terminals do, gets that, and keeps its opposite edges.
    pub(crate) fn settle_size(&mut self, id: &str, edges: crate::frame::Edges) {
        let Some(i) = self.entry_for_id(id) else {
            return;
        };
        let entry = &self.windows[i];
        let (Some(rest), Some(toplevel)) = (entry.rest, entry.toplevel()) else {
            return;
        };
        let answered =
            toplevel.current_state().size == toplevel.with_pending_state(|state| state.size);
        let size = entry.window.geometry().size;
        let own = entry
            .insets(&self.wm)
            .outer(Rect::new(0, 0, size.w, size.h));
        if !answered || size.w <= 0 || size.h <= 0 || (own.w, own.h) == (rest.w, rest.h) {
            return;
        }
        let x = if edges.left {
            rest.right() - own.w
        } else {
            rest.x
        };
        let y = if edges.top {
            rest.bottom() - own.h
        } else {
            rest.y
        };
        self.wm.drag_geometry(id, Rect::new(x, y, own.w, own.h));
        self.apply_layout(false);
    }

    /// The motion settings as the springs take them.
    pub fn params(&self) -> Params {
        use crate::anim::Intensity;
        let m = &self.motion;
        let time = match m.intensity {
            Intensity::Off => 1.0,
            other => other.time(),
        };
        Params {
            bounce: match m.intensity {
                Intensity::Low => m.bounce * 0.5,
                _ => m.bounce,
            },
            speed: 1.0 / (m.speed.clamp(0.1, 5.0) * time),
            blur: m.blur,
            // Glaze Core stays flat, and so does a software renderer.
            core: m.low_power || self.core.is_some(),
            reduced: m.reduced || m.intensity == Intensity::Off,
        }
    }

    /// A window's button on the taskbar, or a place at the bottom edge.
    pub fn task_button(&self, id: Option<&str>, rest: Rect) -> (Rect, bool) {
        let known = id.and_then(|id| {
            let set = self.minimize_rects.get(id).copied();
            set.or_else(|| self.wlr_foreign_toplevel.rectangle(id))
        });
        let rect = known.unwrap_or_else(|| default_minimize_target(rest, self.wm.output()));
        (rect, known.is_some())
    }

    /// Move every window on to the time of this frame. Call it once for each
    /// frame that is drawn.
    pub fn tick_bodies(&mut self) {
        let now = self.now();
        let dt = match self.last_tick {
            // After a pause the first frame starts the clock.
            None => 0.0,
            Some(last) => now.saturating_sub(last).as_secs_f64().min(0.1),
        };
        // Two screens can ask within the same moment.
        if self.last_tick.is_some() && dt < 0.001 {
            return;
        }
        let p = self.params();
        body::engine(&p);
        let v = self.drag_speed.get(now.as_secs_f32());
        let focused = self.wm.focused().map(str::to_owned);
        let buttons: Vec<body::Button> = self
            .windows
            .iter()
            .map(|e| {
                neck(
                    self.task_button(e.id.as_deref(), e.rest.unwrap_or(self.wm.output()))
                        .0,
                )
            })
            .collect();
        for (entry, button) in self.windows.iter_mut().zip(buttons) {
            let Some(body) = &mut entry.body else {
                continue;
            };
            let held = self.held.as_ref();
            let held = held.filter(|(id, ..)| entry.id.as_ref() == Some(id));
            let held = held.map(|(_, to, share)| Held {
                to: body_rect(*to),
                share: *share,
                speed: v,
            });
            let front = focused.is_some() && focused == entry.id;
            body.advance(dt, &p, button, held, front);
            entry.soft.tick(dt);
        }
        for ghost in &mut self.ghosts {
            if let Some((body, soft)) = &mut ghost.body {
                let button = neck(default_minimize_target(ghost.rest, self.wm.output()));
                body.advance(dt, &p, button, None, false);
                soft.tick(dt);
            }
            if let Some((pop, _)) = &mut ghost.pop {
                pop.tick(dt);
            }
        }
        for pop in self.pops.values_mut() {
            pop.tick(dt);
        }
        let pointer = (self.pointer_location.x, self.pointer_location.y);
        if let Some(panel) = &mut self.snap_panel {
            panel.tick(dt, Some(pointer));
        }
        if let Some(panel) = &mut self.snap_left {
            panel.tick(dt, None);
            if !panel.moving() {
                self.snap_left = None;
                self.needs_redraw = true;
            }
        }
        if let Some(flight) = &mut self.flight {
            flight.tick(dt);
            if flight.done() {
                self.flight = None;
                self.needs_redraw = true;
            }
        }
        self.last_tick = self.animating().then_some(now);
    }

    /// Push the windows around `id` away from it.
    fn ripple(&mut self, id: &str) {
        let Some(from) = self
            .entry_for_id(id)
            .and_then(|i| self.windows[i].body.as_ref())
            .map(Body::middle)
        else {
            return;
        };
        for entry in &mut self.windows {
            if entry.id.as_deref() == Some(id) || !entry.shown {
                continue;
            }
            if let Some(body) = &mut entry.body {
                if !body.is_minimized && !body.docked {
                    body.nudge(from);
                }
            }
        }
    }

    /// What is left of a window that is going away, or `None` when it is not on
    /// screen or motion is off. It closes from wherever it is, at the speed it
    /// has.
    pub fn close_anim(&self, entry: &mut WindowEntry) -> Option<(Rect, WindowAnim, (Body, Soft))> {
        let (Some(rest), true) = (entry.rest, entry.shown) else {
            return None;
        };
        let now = self.now();
        if entry
            .anim
            .is_some_and(|a| a.kind == AnimKind::SlideOut && !a.is_done(now))
        {
            return None;
        }
        let mut body = entry.body.take()?;
        body.close(&self.params());
        let anim = WindowAnim::close(rest, now, &self.motion);
        (!body.closed()).then(|| (rest, anim, (body, std::mem::take(&mut entry.soft))))
    }

    /// The toplevel role was destroyed: animate it out and forget it.
    pub fn unmanage_window(&mut self, surface: &ToplevelSurface) {
        let Some(index) = self.entry_for_surface(surface.wl_surface()) else {
            return;
        };
        let mut entry = self.windows.remove(index);
        self.space.unmap_elem(&entry.window);
        if let Some(handle) = &entry.ext_handle {
            self.foreign_toplevel_list_state.remove_toplevel(handle);
        }
        let left = entry
            .id
            .is_some()
            .then(|| self.close_anim(&mut entry))
            .flatten();
        if let Some(id) = entry.id.as_deref() {
            info!(id = %id, "toplevel unmapped");
            self.wlr_foreign_toplevel_closed(id);
            if let Some((rest, anim, body)) = left {
                let surfaces = self.capture_surfaces(&entry.window);
                if !surfaces.is_empty() {
                    self.ghosts.push(Ghost {
                        popup_parent: None,
                        rest,
                        insets: entry.insets(&self.wm),
                        surfaces,
                        title_buffer: entry.title_buffer.clone(),
                        parts: std::mem::take(&mut entry.parts),
                        anim,
                        body: Some(body),
                        pop: None,
                    });
                }
            }
            self.wm.remove_window(id);
        }
        self.apply_layout(true);
    }

    fn capture_surfaces(&mut self, window: &Window) -> Vec<GhostSurface> {
        match self.backend.as_mut() {
            Some(backend) => backend.capture_window(window),
            None => Vec::new(),
        }
    }

    /// Mirror the window manager onto surfaces. `animate` = play transitions.
    pub fn apply_layout(&mut self, animate: bool) {
        // A client acknowledging its new size triggers another layout pass.
        if self.snap_panel.as_ref().is_some_and(|p| !p.valid(self)) {
            crate::render::snap_ui::dismiss(self);
        }
        let ws_now = self.wm.active_workspace();
        let ws_dir: i32 = match ws_now.cmp(&self.last_workspace) {
            std::cmp::Ordering::Greater => 1,
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
        };
        self.last_workspace = ws_now;
        let now = self.now();
        let targets = self.wm.targets();
        let focused = self.wm.focused().map(str::to_owned);
        let motion = self.motion;
        let in_overview = crate::render::overview::progress(self) > 0.0;
        let params = self.params();
        let output_rect = self.wm.output();
        let pulled = self.resizing.as_ref().map(|(id, _)| id.clone());
        // Windows that others make room for.
        let mut pushing = Vec::new();

        for i in 0..self.windows.len() {
            let Some(id) = self.windows[i].id.clone() else {
                continue;
            };
            let target = targets.iter().find(|(t, _)| *t == id).map(|(_, r)| *r);
            let insets = self.windows[i].insets(&self.wm);
            let managed = self.wm.get(&id).cloned();
            let minimized = managed.as_ref().is_some_and(|w| w.minimized);
            let tiled =
                self.wm.is_tiled(&id) || managed.as_ref().is_some_and(|w| w.snapped.is_some());
            let origin = self
                .shell_press
                .filter(|(t, _)| now.saturating_sub(*t) < Duration::from_secs(4))
                .map(|(_, p)| p);
            let is_held = self.held.as_ref().is_some_and(|(held, ..)| *held == id);
            let entry = &mut self.windows[i];
            match target {
                Some(rect) => {
                    let client = insets.client(rect);
                    let maximized = managed.as_ref().is_some_and(|w| w.maximized);
                    let fullscreen = managed.as_ref().is_some_and(|w| w.fullscreen);
                    let activated = focused.as_deref() == Some(id.as_str());
                    if let Some(toplevel) = entry.toplevel() {
                        toplevel.with_pending_state(|s| {
                            s.size = Some((client.w, client.h).into());
                            set_state(s, xdg_toplevel::State::Maximized, maximized);
                            set_state(s, xdg_toplevel::State::Fullscreen, fullscreen);
                            set_state(s, xdg_toplevel::State::Activated, activated);
                            for t in [
                                xdg_toplevel::State::TiledLeft,
                                xdg_toplevel::State::TiledRight,
                                xdg_toplevel::State::TiledTop,
                                xdg_toplevel::State::TiledBottom,
                            ] {
                                set_state(s, t, tiled || maximized);
                            }
                        });
                        toplevel.send_pending_configure();
                    } else if let Some(x) = entry.x11() {
                        // X11: the WM places the window (global logical coords).
                        let _ = x.configure(smithay::utils::Rectangle::new(
                            (client.x, client.y).into(),
                            (client.w, client.h).into(),
                        ));
                        let _ = x.set_maximized(maximized);
                        let _ = x.set_fullscreen(fullscreen);
                        let _ = x.set_activated(activated);
                    }
                    entry.window.set_activated(activated);

                    let docked = maximized || fullscreen || tiled;
                    let place = body_rect(rect);
                    let slide = animate && !entry.shown && ws_dir != 0 && entry.rest.is_some();
                    if !animate && !is_held {
                        let body = entry.body.get_or_insert_with(|| Body::new(place));
                        if pulled.as_deref() == Some(id.as_str()) {
                            body.put(place);
                            body.docked = docked;
                        } else {
                            // The client only caught up with its new size.
                            body.settle(&params, place, docked);
                        }
                    } else if slide {
                        // Workspace switch: slide in from the side.
                        let from =
                            RectF::from(rect).shifted(f64::from(ws_dir * output_rect.w), 0.0);
                        entry.anim = Some(WindowAnim::slide_in(from, rect, now, &motion));
                        let mut body = Body::new(place);
                        body.docked = docked;
                        entry.body = Some(body);
                    } else if let Some(body) = entry.body.as_mut().filter(|b| b.is_minimized) {
                        if entry.rest != Some(rect) || !entry.shown {
                            body.put(place);
                        }
                        if in_overview {
                            // Its card already flies to its place.
                            *body = Body::new(place);
                        } else {
                            info!(id = %id, "restore animation");
                            body.minimize(&params, false);
                            pushing.push(id.clone());
                        }
                        body.docked = docked;
                    } else if entry.body.is_none() {
                        let mut body = Body::open(&params, place, origin);
                        body.docked = docked;
                        entry.body = Some(body);
                        self.shell_press = None;
                        pushing.push(id.clone());
                    } else if !is_held && entry.rest != Some(rect) {
                        entry.start_resize(rect, insets, self.backend.as_mut(), |body| {
                            body.go(&params, place, docked);
                        });
                        pushing.push(id.clone());
                    }
                    entry.rest = Some(rect);
                    entry.shown = true;
                    let geo_loc = entry.window.geometry().loc;
                    let loc = Point::from((client.x - geo_loc.x, client.y - geo_loc.y));
                    self.space.map_element(entry.window.clone(), loc, activated);
                }
                None => {
                    if entry.shown {
                        self.space.unmap_elem(&entry.window);
                        let sliding = entry
                            .anim
                            .is_some_and(|a| a.kind == AnimKind::SlideOut && !a.is_done(now));
                        if !minimized && animate && ws_dir != 0 {
                            // Workspace switch: slide out to the other side.
                            if let Some(rest) = entry.rest {
                                let to = RectF::from(rest)
                                    .shifted(f64::from(-ws_dir * output_rect.w), 0.0);
                                entry.anim = Some(WindowAnim::slide_out(rest, to, now, &motion));
                                continue;
                            }
                        }
                        if let (true, Some(body)) = (minimized, &mut entry.body) {
                            if animate && !body.is_minimized {
                                info!(id = %id, "minimise animation");
                                body.minimize(&params, true);
                            }
                            if body.is_minimized && body.bent() {
                                // Stay shown until it is in the taskbar.
                                continue;
                            }
                        }
                        if !sliding {
                            entry.shown = false;
                            entry.anim = None;
                        }
                    }
                }
            }
        }

        for id in pushing {
            self.ripple(&id);
        }

        // Stacking order: raise in WM order (bottom first) and keep
        // `self.windows` in the same order for rendering and hit-testing.
        let order: Vec<String> = self.wm.windows().iter().map(|w| w.id.clone()).collect();
        self.windows.sort_by_key(|e| {
            e.id.as_deref()
                .and_then(|id| order.iter().position(|o| o == id))
                .unwrap_or(usize::MAX)
        });
        let mapped: Vec<Window> = self.space.elements().cloned().collect();
        for entry in &self.windows {
            if mapped.contains(&entry.window) {
                self.space.raise_element(&entry.window, false);
            }
        }

        // Keyboard focus follows the manager (unless a layer surface holds it,
        // or the session is locked).
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        let layer_focus = keyboard
            .current_focus()
            .is_some_and(|s| self.is_layer_surface(&s));
        if !layer_focus && !self.locked {
            let surface = focused
                .as_deref()
                .and_then(|id| self.entry_for_id(id))
                .and_then(|i| self.windows[i].wl_surface());
            if keyboard.current_focus() != surface {
                keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
            }
        }

        self.refresh_titles();
        self.refresh_switcher();
        self.wlr_foreign_toplevel_refresh_all();
        self.needs_redraw = true;
        self.ipc_dirty = true;
    }

    /// Show, update or hide the Alt+Tab card to match the window manager.
    pub fn refresh_switcher(&mut self) {
        if !self.wm.is_cycling() {
            if self.switcher.take().is_some() {
                self.needs_redraw = true;
            }
            return;
        }
        let (order, candidate) = self.wm.cycle_list();
        let rows: Vec<crate::frame::SwitcherRow> = order
            .iter()
            .filter_map(|id| self.wm.get(id))
            .map(|w| crate::frame::SwitcherRow {
                title: if w.title.is_empty() {
                    w.app_id.clone().unwrap_or_default()
                } else {
                    w.title.clone()
                },
                app: w.app_id.clone().unwrap_or_default(),
                minimized: w.minimized,
            })
            .collect();
        let selected = candidate
            .and_then(|c| order.iter().position(|o| *o == c))
            .unwrap_or(0);
        if self
            .switcher
            .as_ref()
            .is_some_and(|(r, s, _, _)| *r == rows && *s == selected)
        {
            return;
        }
        let k = self.pixel_scale();
        let font = self.title_font.as_ref();
        let canvas = crate::frame::paint_switcher(&rows, selected, &self.palette, font, k);
        let buf = MemoryRenderBuffer::from_slice(
            &canvas.data,
            smithay::backend::allocator::Fourcc::Argb8888,
            (canvas.width, canvas.height),
            k,
            smithay::utils::Transform::Normal,
            None,
        );
        if self.switcher.is_none() {
            self.switcher_since = self.now();
        }
        self.switcher = Some((rows, selected, buf, (canvas.width / k, canvas.height / k)));
        self.needs_redraw = true;
    }

    /// Pixels to a unit for what is painted here, enough for the sharpest
    /// screen.
    pub fn pixel_scale(&self) -> i32 {
        let scales = self.outputs.iter().map(|o| o.current_scale());
        let most = scales.map(|s| s.fractional_scale()).fold(1.0, f64::max);
        (most.ceil() as i32).clamp(1, 4)
    }

    /// Finish animations that ended: minimised windows stop being drawn.
    pub fn retire_animations(&mut self) {
        let now = self.now();
        crate::workspace_slide::retire(self, now);
        // Stop scheduling frames even if a popup's output is no longer drawn.
        for motion in self.layer_seen.values_mut() {
            if motion.finish_if_due(now) {
                self.needs_redraw = true;
            }
        }
        if self.overview_anim.is_some_and(|a| a.is_done(now)) {
            self.overview_anim = None;
            self.needs_redraw = true;
        }
        for entry in &mut self.windows {
            if let Some(a) = entry.anim {
                if a.is_done(now) {
                    if a.kind == AnimKind::SlideOut {
                        entry.shown = false;
                    }
                    entry.anim = None;
                    self.needs_redraw = true;
                }
            }
            let Some(body) = entry.body.as_ref().filter(|b| !b.bent()) else {
                continue;
            };
            if body.is_minimized && entry.shown {
                entry.shown = false;
                self.needs_redraw = true;
            }
            if entry.morph.take().is_some() {
                self.needs_redraw = true;
            }
            let flying = |f: &crate::flight::Flight| {
                entry.id.as_deref().is_some_and(|id| f.window(id).is_some())
            };
            let panels = [&self.snap_panel, &self.snap_left];
            let id = entry.id.as_deref();
            let on_card = crate::render::snap_ui::place(panels, id, body.now()).is_some();
            if !on_card && !self.flight.as_ref().is_some_and(flying) {
                entry.soft.rest();
            }
        }
        let focus = self.motion.duration(crate::anim::durations::FOCUS);
        for entry in &mut self.windows {
            if entry
                .prev_title
                .as_ref()
                .is_some_and(|(_, t)| now.saturating_sub(*t) >= focus)
            {
                entry.prev_title = None;
                self.needs_redraw = true;
            }
        }
        let before = self.ghosts.len();
        self.ghosts.retain(|g| !g.done(now));
        if self.ghosts.len() != before {
            self.needs_redraw = true;
        }
    }

    /// Repaint title bars whose state changed (title, focus, hover, width).
    pub fn refresh_titles(&mut self) {
        let scale = self.pixel_scale();
        let focused = self.wm.focused().map(str::to_owned);
        for entry in &mut self.windows {
            if !entry.ssd {
                continue;
            }
            let (Some(id), Some(rest)) = (entry.id.clone(), entry.rest) else {
                continue;
            };
            let managed = self.wm.get(&id);
            // Paint at the width the frame is drawn at: around the buffer the
            // client actually committed (see `render`), else the rest rect.
            let ins = entry.insets(&self.wm);
            let actual = entry.window.geometry().size;
            let width = if actual.w > 0 {
                actual.w + ins.left + ins.right
            } else {
                rest.w
            };
            let state = TitleState {
                width,
                title: managed.map(|w| w.title.clone()).unwrap_or_default(),
                focused: focused.as_deref() == Some(id.as_str()),
                hovered: entry.hovered,
                pressed: entry.pressed,
                maximized: managed.is_some_and(|w| w.maximized),
                scale,
            };
            if entry.title_state.as_ref() != Some(&state) {
                // Focus changes crossfade the old title bar into the new.
                let focus_changed = entry
                    .title_state
                    .as_ref()
                    .is_some_and(|old| old.focused != state.focused && old.width == state.width);
                if focus_changed && !self.motion.low_power {
                    if let Some(old) = entry.title_buffer.clone() {
                        entry.prev_title = Some((old, self.start_time.elapsed()));
                    }
                }
                entry.title_buffer = Some(TitleBuffer::paint(
                    state.clone(),
                    &self.palette,
                    self.title_font.as_ref(),
                ));
                entry.title_state = Some(state);
                self.needs_redraw = true;
            }
        }
    }

    /// Client changed title or app_id.
    pub fn refresh_metadata(&mut self, surface: &ToplevelSurface) {
        let Some(index) = self.entry_for_surface(surface.wl_surface()) else {
            return;
        };
        let Some(id) = self.windows[index].id.clone() else {
            return;
        };
        let (title, app_id) = toplevel_metadata(surface);
        let title = title.unwrap_or_default();
        self.wm.set_title(&id, title.clone());
        self.wm.set_app_id(&id, app_id.clone());
        if let Some(handle) = &self.windows[index].ext_handle {
            handle.send_title(&title);
            handle.send_app_id(app_id.as_deref().unwrap_or_default());
            handle.send_done();
        }
        self.wlr_foreign_toplevel_refresh(&id);
        self.refresh_titles();
        self.ipc_dirty = true;
    }

    // --- actions used by input, the control socket and foreign-toplevel -------

    pub fn activate_window(&mut self, id: &str) -> bool {
        if !self.wm.focus(id) {
            return false;
        }
        self.apply_layout(true);
        self.restore_window_keyboard_focus();
        true
    }

    pub(crate) fn restore_window_keyboard_focus(&mut self) {
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        let current = keyboard.current_focus();
        let exclusive = current.as_ref().is_some_and(|surface| {
            self.outputs.iter().any(|output| {
                layer_map_for_output(output)
                    .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                    .is_some_and(|layer| {
                        layer.cached_state().keyboard_interactivity
                            == smithay::wayland::shell::wlr_layer::KeyboardInteractivity::Exclusive
                    })
            })
        });
        if self.locked || exclusive {
            return;
        }
        let surface = self
            .wm
            .focused()
            .and_then(|id| self.entry_for_id(id))
            .and_then(|index| self.windows[index].wl_surface());
        if current != surface {
            keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        }
    }

    pub fn minimize_window(&mut self, id: &str) -> bool {
        if !self.wm.minimize(id) {
            return false;
        }
        info!(id = %id, "minimised");
        self.apply_layout(true);
        true
    }

    pub fn close_window(&mut self, id: &str) -> bool {
        match self.entry_for_id(id) {
            Some(i) => {
                if let Some(t) = self.windows[i].toplevel() {
                    t.send_close();
                } else if let Some(x) = self.windows[i].x11() {
                    let _ = x.close();
                }
                true
            }
            None => false,
        }
    }

    pub fn set_maximized(&mut self, id: &str, maximized: bool) {
        if self.wm.set_maximized(id, maximized) {
            self.apply_layout(true);
        }
    }

    pub fn set_fullscreen(&mut self, id: &str, fullscreen: bool) {
        if self.wm.set_fullscreen(id, fullscreen) {
            self.apply_layout(true);
        }
    }

    pub fn set_layout(&mut self, scope: LayoutScope, request: ModeRequest) {
        let changed = self.wm.set_layout(scope, request);
        info!(
            ?scope,
            ?request,
            ?changed,
            active_mode = self.wm.active_mode().as_str(),
            "layout"
        );
        self.apply_layout(true);
        for (id, r) in self.wm.targets() {
            info!(id = %id, x = r.x, y = r.y, w = r.w, h = r.h, tiled = self.wm.is_tiled(&id), "layout target");
        }
    }

    pub fn apply_action(&mut self, action: glaze_wm::WmAction) {
        match self.wm.apply(action) {
            crate::wm::Applied::Relayout => {
                info!(?action, "wm action");
                self.apply_layout(true);
            }
            crate::wm::Applied::Close(id) => {
                self.close_window(&id);
            }
            crate::wm::Applied::Launcher => {
                info!("launcher requested (the shell owns the launcher)");
            }
            crate::wm::Applied::Ignored(reason) => debug!(?action, reason, "action ignored"),
        }
    }

    pub fn is_layer_surface(&self, surface: &WlSurface) -> bool {
        self.outputs.iter().any(|o| {
            layer_map_for_output(o)
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .is_some()
        })
    }

    /// Spawn a client inside this compositor.
    pub fn spawn(&mut self, command: &str) {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(command);
        cmd.env("WAYLAND_DISPLAY", &self.socket_name);
        match self.xdisplay {
            Some(n) => {
                cmd.env("DISPLAY", format!(":{n}"));
            }
            None => {
                cmd.env_remove("DISPLAY");
            }
        }
        cmd.env_remove("SWAYSOCK");
        cmd.env("XDG_SESSION_TYPE", "wayland");
        cmd.env("XDG_CURRENT_DESKTOP", "Glaze");
        if let Some(path) = &self.control_socket {
            cmd.env(crate::control::SOCKET_ENV, path);
        }
        match cmd.spawn() {
            Ok(child) => {
                info!(command, pid = child.id(), "spawned client");
                self.spawned_clients.push(child);
            }
            Err(e) => warn!(command, %e, "failed to spawn client"),
        }
    }

    pub(crate) fn reap_spawned_clients(&mut self) {
        reap_clients(&mut self.spawned_clients);
    }
}

fn reap_clients(clients: &mut Vec<Child>) {
    clients.retain_mut(|child| match child.try_wait() {
        Ok(None) => true,
        Ok(Some(status)) => {
            debug!(pid = child.id(), %status, "spawned client exited");
            false
        }
        Err(e) => {
            warn!(pid = child.id(), %e, "failed to wait for spawned client");
            false
        }
    });
}

#[cfg(test)]
mod child_tests {
    use super::*;
    use std::process::Stdio;

    #[test]
    fn reaps_exited_clients_without_waiting_for_live_or_untracked_children() {
        let live = Command::new("sh")
            .args(["-c", "read -r line"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let live_pid = live.id();
        let exited = Command::new("sh").args(["-c", "exit 3"]).spawn().unwrap();
        let exited_pid = libc::pid_t::try_from(exited.id()).unwrap();
        let mut unrelated = Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap();
        let mut clients = vec![live, exited];
        let deadline = Instant::now() + Duration::from_secs(5);
        while clients.len() == 2 && Instant::now() < deadline {
            reap_clients(&mut clients);
            if clients.len() == 2 {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        let remaining: Vec<_> = clients.iter().map(Child::id).collect();
        // SAFETY: Wait for this specific PID and discard its status.
        let waited = unsafe { libc::waitpid(exited_pid, std::ptr::null_mut(), libc::WNOHANG) };
        let wait_error = std::io::Error::last_os_error();
        for mut client in clients {
            drop(client.stdin.take());
            client.wait().unwrap();
        }
        assert_eq!(remaining, [live_pid]);
        assert_eq!(waited, -1);
        assert_eq!(wait_error.raw_os_error(), Some(libc::ECHILD));
        assert_eq!(unrelated.wait().unwrap().code(), Some(7));
    }
}

fn set_state(
    s: &mut smithay::wayland::shell::xdg::ToplevelState,
    state: xdg_toplevel::State,
    on: bool,
) {
    if on {
        s.states.set(state);
    } else {
        s.states.unset(state);
    }
}

fn configure_keyboard(
    keymaps: &[Keymap; 2],
    applied: Option<&Keymap>,
    mut apply: impl FnMut(XkbConfig<'_>) -> Result<(), smithay::input::keyboard::Error>,
) -> std::io::Result<Keymap> {
    let [requested, system] = keymaps;
    let english = Keymap::english_us();
    let candidates = [
        Some(requested),
        (system != requested).then_some(system),
        (&english != system && &english != requested).then_some(&english),
    ];
    for keymap in candidates.into_iter().flatten() {
        if applied == Some(keymap) {
            return Ok(keymap.clone());
        }
        if keymap.names_are_valid() {
            match apply(xkb_config(keymap)) {
                Ok(()) => {
                    info!(layout = %keymap.layout, variant = %keymap.variant, "keyboard layout applied");
                    return Ok(keymap.clone());
                }
                Err(error) => warn!(layout = %keymap.layout, %error, "keyboard layout rejected"),
            }
        } else {
            warn!("keyboard layout contains an invalid character");
        }
    }
    Err(std::io::Error::other("no usable keyboard layout"))
}

fn xkb_config(keymap: &Keymap) -> XkbConfig<'_> {
    XkbConfig {
        rules: &keymap.rules,
        model: &keymap.model,
        layout: &keymap.layout,
        variant: &keymap.variant,
        options: Some(keymap.options.clone()),
    }
}

/// Effective scheme from `[appearance]`: `scheme_mode = "auto"` is light
/// from 07:00 to 19:00 local time (the shell's rule), else `scheme`.
fn config_is_dark(c: &glaze_common::config::GlazeConfig) -> bool {
    use glaze_common::config::ColorScheme;
    let hour = local_hour().clamp(0, 23) as u32;
    matches!(
        c.appearance.scheme_mode.resolve(c.appearance.scheme, hour),
        ColorScheme::Dark
    )
}

fn local_hour() -> i32 {
    // SAFETY: localtime_r writes into the provided struct only.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm.tm_hour
    }
}

/// Without a taskbar rectangle, minimise towards the bottom centre.
pub fn default_minimize_target(rest: Rect, output: Rect) -> Rect {
    let w = (rest.w / 5).max(64);
    let h = (rest.h / 5).max(24);
    Rect::new(rest.x + (rest.w - w) / 2, output.bottom() - h, w, h)
}

/// Middle of a taskbar button, as a window is poured into it.
pub fn neck(r: Rect) -> body::Button {
    let mid = |at: i32, size: i32| f64::from(at) + f64::from(size) / 2.0;
    (mid(r.x, r.w), mid(r.y, r.h), NECK)
}

/// Title and app id of any window (X11: title and WM_CLASS class).
pub fn window_metadata(entry: &WindowEntry) -> (Option<String>, Option<String>) {
    if let Some(t) = entry.toplevel() {
        return toplevel_metadata(t);
    }
    match entry.x11() {
        Some(x) => {
            let class = x.class();
            (
                Some(x.title()).filter(|t| !t.is_empty()),
                Some(if class.is_empty() {
                    x.instance()
                } else {
                    class
                })
                .filter(|c| !c.is_empty()),
            )
        }
        None => (None, None),
    }
}

/// Title and app_id the client reported.
pub fn toplevel_metadata(surface: &ToplevelSurface) -> (Option<String>, Option<String>) {
    with_states(surface.wl_surface(), |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .map(|data| {
                let data = data.lock().unwrap();
                (data.title.clone(), data.app_id.clone())
            })
            .unwrap_or((None, None))
    })
}

// Delegates.
smithay::delegate_compositor!(State);
smithay::delegate_shm!(State);
smithay::delegate_output!(State);
smithay::delegate_seat!(State);
// `delegate_data_device!` minus `wl_data_device`, which goes through
// `handlers::seat` first (drags from inside a grabbing popup).
smithay::reexports::wayland_server::delegate_global_dispatch!(State: [
    smithay::reexports::wayland_server::protocol::wl_data_device_manager::WlDataDeviceManager: ()
] => smithay::wayland::selection::data_device::DataDeviceState);
smithay::reexports::wayland_server::delegate_dispatch!(State: [
    smithay::reexports::wayland_server::protocol::wl_data_device_manager::WlDataDeviceManager: ()
] => smithay::wayland::selection::data_device::DataDeviceState);
smithay::reexports::wayland_server::delegate_dispatch!(State: [
    smithay::reexports::wayland_server::protocol::wl_data_source::WlDataSource: smithay::wayland::selection::data_device::DataSourceUserData
] => smithay::wayland::selection::data_device::DataDeviceState);
smithay::delegate_primary_selection!(State);
smithay::delegate_xdg_shell!(State);
smithay::delegate_xdg_decoration!(State);
smithay::delegate_layer_shell!(State);
smithay::delegate_viewporter!(State);
smithay::delegate_fractional_scale!(State);
smithay::delegate_foreign_toplevel_list!(State);
smithay::delegate_cursor_shape!(State);

impl smithay::wayland::tablet_manager::TabletSeatHandler for State {}

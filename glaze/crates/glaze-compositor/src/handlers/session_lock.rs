//! `ext_session_lock_v1`: the screen locker (`glaze-lock-ui`, or swaylock)
//! locks the session. While locked Glaze draws only the
//! lock surfaces over a flat paper background (the desktop is still below
//! them while they fade in, for a second at most), sends input only to them and
//! ignores every shortcut except VT switching, so no client and no shortcut
//! can bypass it. If the locker dies the session stays locked (paper
//! background only) until a new locker unlocks it (Super+L starts one).

use smithay::backend::renderer::utils::with_renderer_surface_state;
use smithay::desktop::{layer_map_for_output, PopupKind, PopupManager};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Resource;
use smithay::utils::SERIAL_COUNTER;
use smithay::wayland::session_lock::{
    LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker,
};
use tracing::{info, warn};

use crate::state::State;

/// The desktop is gone this long after the lock, whatever the locker does.
const LOCK_LIMIT: std::time::Duration = std::time::Duration::from_secs(1);

impl State {
    /// Nothing of the desktop may be seen any more.
    pub fn covered(&self) -> bool {
        self.locked && self.locking.is_none()
    }

    /// Confirm the lock once every screen shows it.
    pub fn settle_lock(&mut self) {
        if self.locking.is_none() {
            return;
        }
        let up = self.outputs.iter().all(|o| {
            self.lock_surfaces.iter().any(|(of, s)| {
                let drawn = |s: &WlSurface| {
                    with_renderer_surface_state(s, |s| s.buffer().is_some()).unwrap_or(false)
                };
                of == o && s.alive() && drawn(s.wl_surface())
            })
        });
        let fade = self.motion.duration(crate::anim::durations::LOCK);
        let now = self.now();
        if up
            && self
                .locked_since
                .is_some_and(|t| now.saturating_sub(t) >= fade)
        {
            self.confirm_lock();
        }
    }

    fn confirm_lock(&mut self) {
        if let Some(confirmation) = self.locking.take() {
            confirmation.lock();
            self.release_sleep();
            self.needs_redraw = true;
        }
    }

    /// Close Start and every open menu, the shell's and the apps', submenus
    /// first. Otherwise they are still open after the unlock.
    fn dismiss_popups(&self) {
        let dismiss = |root: &WlSurface| {
            for (popup, _) in PopupManager::popups_for_surface(root) {
                if let PopupKind::Xdg(popup) = popup {
                    popup.send_popup_done();
                }
            }
        };
        for output in &self.outputs {
            for layer in layer_map_for_output(output).layers() {
                dismiss(layer.wl_surface());
            }
        }
        for toplevel in self.xdg_shell_state.toplevel_surfaces() {
            dismiss(toplevel.wl_surface());
        }
    }
}

impl SessionLockHandler for State {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.session_lock_state
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // One locker at a time: a second one could unlock the session without
        // the password. Dropping `confirmation` tells it that it was refused.
        if self.locker_alive() {
            warn!("the session is already locked; refusing another locker");
            return;
        }
        info!("session locked");
        self.snap_panel = None;
        self.dismiss_popups();
        // A locker that takes over from one that died finds the screen blank,
        // and it stays so.
        let covered = self.covered();
        self.locked = true;
        self.flight = None;
        self.workspace_slide = None;
        self.overview_swipe = None;
        crate::render::overview::close(self);
        self.locked_since = None;
        self.lock_surfaces.retain(|(_, s)| s.alive());
        // Keyboard focus leaves every client at once. They are still drawn
        // while the lock screen fades in over them.
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        keyboard.set_focus(self, None, SERIAL_COUNTER.next_serial());
        self.needs_redraw = true;
        let waited = self.locking.replace(confirmation).is_some();
        if covered {
            self.confirm_lock();
        } else if !waited {
            // Also when no frame is drawn, as on a screen that is off.
            let limit = Timer::from_duration(LOCK_LIMIT);
            let armed = self.loop_handle.insert_source(limit, |_, _, state| {
                state.confirm_lock();
                TimeoutAction::Drop
            });
            if let Err(e) = armed {
                warn!(%e, "lock timer; covering the desktop at once");
                self.confirm_lock();
            }
        }
    }

    fn unlock(&mut self) {
        info!("session unlocked");
        self.locked = false;
        self.locking = None;
        self.lock_surfaces.clear();
        self.take_off();
        self.needs_redraw = true;
        self.apply_layout(false);
    }

    fn new_surface(&mut self, surface: LockSurface, wl_output: WlOutput) {
        // A refused locker may have asked for its surface already.
        let client = surface.wl_surface().client();
        if self
            .lock_surfaces
            .iter()
            .any(|(_, s)| s.alive() && s.wl_surface().client() != client)
        {
            return;
        }
        let Some(output) = smithay::output::Output::from_resource(&wl_output) else {
            warn!("lock surface for an unknown output");
            return;
        };
        let size = self
            .space
            .output_geometry(&output)
            .map(|g| g.size)
            .unwrap_or_else(|| (1280, 800).into());
        surface.with_pending_state(|s| {
            s.size = Some((size.w as u32, size.h as u32).into());
        });
        surface.send_configure();
        let keyboard = self.seat.get_keyboard().expect("keyboard");
        keyboard.set_focus(
            self,
            Some(surface.wl_surface().clone()),
            SERIAL_COUNTER.next_serial(),
        );
        self.lock_surfaces.push((output, surface));
        self.needs_redraw = true;
    }
}

impl State {
    /// The desktop comes in as the lock screen goes.
    fn take_off(&mut self) {
        let lock = std::mem::take(&mut self.lock_shots);
        if self.motion.low_power {
            return;
        }
        let (screen, area) = (self.wm.output(), self.wm.work_area());
        let (ids, places): (Vec<String>, Vec<_>) = self
            .windows
            .iter()
            .filter(|e| e.shown)
            .filter_map(|e| Some((e.id.clone()?, e.rest?)))
            .unzip();
        let ways = crate::flight::ways(&places, (screen.w, area.h));
        let windows: Vec<_> = ids.into_iter().zip(ways).collect();
        self.flight = crate::flight::Flight::new(&self.params(), lock, &windows);
    }

    /// Locked, with a locker that still shows its lock surfaces.
    pub fn locker_alive(&self) -> bool {
        self.locked && self.lock_surfaces.iter().any(|(_, s)| s.alive())
    }

    /// Locked but the locker died: start a new one (at most every 5 s). The
    /// screen meanwhile shows only the paper background.
    pub fn check_locker(&mut self) {
        if !self.covered() || self.locker_alive() {
            return;
        }
        if self
            .last_locker_spawn
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(5))
        {
            return;
        }
        warn!("the screen locker is gone while locked; starting a new one");
        let _ = self.start_locker();
    }

    /// Super+L / the shell's Lock: start the configured screen locker.
    /// `GLAZE_LOCKER` (a shell command) wins; else `taoci-lock-ui` when
    /// installed (the shared Taoci lock service, future); else Glaze's own
    /// `glaze-lock-ui`, with swaylock in Glaze paper colours for when that is
    /// missing or can't lock. False when there is no locker to start.
    pub fn start_locker(&mut self) -> bool {
        if self.locker_alive() || self.locking.is_some() {
            return true;
        }
        let cmd = std::env::var("GLAZE_LOCKER")
            .ok()
            .filter(|c| !c.trim().is_empty())
            .or_else(|| program_on_path("taoci-lock-ui").then(|| "taoci-lock-ui".to_owned()))
            .or_else(|| {
                let own = program_on_path("glaze-lock-ui").then(|| "glaze-lock-ui".to_owned());
                let swaylock = program_on_path("swaylock").then(|| {
                    let dark = self.palette.title_bg.luma() < 0.4;
                    let (bg, ring, text) = if dark {
                        ("2B2926", "D97757", "F3EFE6")
                    } else {
                        ("F5F2EA", "D97757", "2B2926")
                    };
                    format!(
                        "swaylock -c {bg} --inside-color {bg} --ring-color {ring} \
                         --key-hl-color {text} --text-color {text} --line-color {bg} \
                         --separator-color {bg} --indicator-radius 72 --indicator-thickness 6"
                    )
                });
                match (own, swaylock) {
                    (Some(own), Some(swaylock)) => Some(format!("{own} || {swaylock}")),
                    (own, swaylock) => own.or(swaylock),
                }
            });
        match cmd {
            Some(cmd) => {
                info!(cmd = %cmd, "starting the screen locker");
                self.last_locker_spawn = Some(std::time::Instant::now());
                self.spawn(&cmd);
                true
            }
            None => {
                warn!("no screen locker (install glaze-lock-ui or swaylock, or set GLAZE_LOCKER); not locking");
                false
            }
        }
    }
}

fn program_on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

smithay::delegate_session_lock!(State);

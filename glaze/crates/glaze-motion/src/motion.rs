//! Which spring each kind of movement gets.

use glaze_design::motion::MotionSettings;
pub use glaze_design::motion::Spring;

/// Progress runs from 0 to this, so a spring counts as settled within a
/// hundred-thousandth of the way and not within a hundredth.
pub const DONE: f64 = 1000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Params {
    pub bounce: f64,
    pub speed: f64,
    pub blur: bool,
    /// Glaze Core: no blur, bounce or scale.
    pub core: bool,
    pub reduced: bool,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            bounce: 0.9,
            speed: 1.0,
            blur: true,
            core: false,
            reduced: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    StartOpen,
    PopupOpen,
    PopupClose,
    /// A panel sliding out of the taskbar or the side of the screen.
    SlideIn,
    SlideOut,
    WindowOpen,
    WindowClose,
    Minimize,
    Restore,
    /// Sent back while still on its way.
    Turn,
    /// A window moving to a free position.
    Move,
    /// A window moving against a screen edge.
    Edge,
    /// Either of them, asked for while the window is still on its way.
    Back,
    /// The outline of where a dragged window will go.
    Snap,
    Lock,
    Unlock,
}

impl Params {
    /// Settle time in ms at Full and at Core, and the share of the bounce.
    fn spec(kind: Kind) -> (f64, f64, f64) {
        match kind {
            Kind::StartOpen => (380.0, 200.0, 1.0),
            Kind::PopupOpen => (300.0, 140.0, 1.0),
            Kind::PopupClose => (180.0, 120.0, 0.0),
            Kind::SlideIn => (460.0, 160.0, 0.35),
            Kind::SlideOut => (300.0, 120.0, 0.0),
            Kind::WindowOpen => (380.0, 180.0, 0.5),
            Kind::WindowClose => (240.0, 180.0, 0.0),
            Kind::Minimize => (1060.0, 260.0, 0.0),
            Kind::Restore => (960.0, 250.0, 0.0),
            Kind::Turn => (780.0, 220.0, 0.0),
            Kind::Move => (400.0, 220.0, 0.5),
            Kind::Edge => (400.0, 220.0, 0.0),
            Kind::Back => (560.0, 220.0, 0.0),
            Kind::Snap => (340.0, 160.0, 0.0),
            Kind::Lock => (300.0, 220.0, 0.0),
            Kind::Unlock => (900.0, 220.0, 0.0),
        }
    }

    /// Send `s` to `target`, keeping its position and speed.
    pub fn aim(&self, s: &mut Spring, kind: Kind, target: f64) {
        let (full, core, share) = Self::spec(kind);
        let settings = MotionSettings::new(self.speed, false, false, self.reduced);
        let (ms, bounce) = if self.core {
            (core, 0.0)
        } else {
            (full, self.bounce * share)
        };
        let mut next = settings.spring(ms, s.value).with_bounce(bounce);
        next.velocity = s.velocity;
        next.retarget(target);
        *s = next;
    }
}

/// How much of a throw at `speed` goes into the way that is `left`. Never so
/// much that it would shoot past.
pub fn carry(speed: f64, left: f64) -> f64 {
    if speed * left <= 0.0 {
        0.0
    } else {
        speed.signum() * speed.abs().min(8.0 * left.abs())
    }
}

pub fn rest(value: f64) -> Spring {
    Spring::new(value, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KINDS: [Kind; 16] = [
        Kind::StartOpen,
        Kind::PopupOpen,
        Kind::PopupClose,
        Kind::SlideIn,
        Kind::SlideOut,
        Kind::WindowOpen,
        Kind::WindowClose,
        Kind::Minimize,
        Kind::Restore,
        Kind::Turn,
        Kind::Move,
        Kind::Edge,
        Kind::Back,
        Kind::Snap,
        Kind::Lock,
        Kind::Unlock,
    ];

    #[test]
    fn a_thrown_window_stops_at_the_edge() {
        let p = Params::default();
        for speed in [0.0, 500.0, 4000.0, 90_000.0] {
            let mut s = rest(300.0);
            s.velocity = carry(-speed, -300.0);
            p.aim(&mut s, Kind::Edge, 0.0);
            for _ in 0..2000 {
                s.step(0.001);
                assert!(s.value > -0.5, "{} at {speed}", s.value);
            }
        }
        assert_eq!(carry(900.0, -300.0), 0.0);
    }

    fn peak(p: &Params, kind: Kind) -> f64 {
        let mut s = rest(0.0);
        p.aim(&mut s, kind, DONE);
        (0..2000).fold(0.0, |max, _| {
            s.step(0.0005);
            s.value.max(max)
        })
    }

    #[test]
    fn closing_and_screen_edges_never_overshoot() {
        let p = Params {
            bounce: 1.0,
            ..Params::default()
        };
        for kind in KINDS {
            let bouncy = matches!(
                kind,
                Kind::StartOpen | Kind::PopupOpen | Kind::SlideIn | Kind::WindowOpen | Kind::Move
            );
            assert_eq!(peak(&p, kind) > DONE + 0.01, bouncy, "{kind:?}");
        }
    }

    #[test]
    fn core_never_overshoots_and_reduced_motion_is_instant() {
        for kind in KINDS {
            let core = Params {
                bounce: 1.0,
                core: true,
                ..Params::default()
            };
            assert!(peak(&core, kind) <= DONE, "{kind:?}");
            let reduced = Params {
                reduced: true,
                ..Params::default()
            };
            let mut s = rest(0.0);
            reduced.aim(&mut s, kind, DONE);
            assert_eq!((s.value, s.velocity), (DONE, 0.0), "{kind:?}");
        }
    }

    #[test]
    fn turning_round_halfway_keeps_position_and_speed() {
        let p = Params::default();
        let mut s = rest(0.0);
        p.aim(&mut s, Kind::StartOpen, DONE);
        s.step(0.05);
        let before = (s.value, s.velocity);
        assert!(before.1 > 0.0);
        p.aim(&mut s, Kind::PopupClose, 0.0);
        assert_eq!((s.value, s.velocity), before);
    }
}

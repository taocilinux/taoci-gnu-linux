//! Outlines that bend. A surface is cut into rows, and each row has its own
//! left, right and height, so a window can lean, stretch or be poured into its
//! taskbar button.

pub const ROWS: usize = 32;

/// Left, right, y and nothing, from top to bottom.
pub type Rows = [[f32; 4]; ROWS + 1];

/// x, y, width, height.
pub type Rect = [f64; 4];

fn build(f: impl Fn(f64) -> (f64, f64, f64)) -> Rows {
    std::array::from_fn(|i| {
        let (left, right, y) = f(i as f64 / ROWS as f64);
        [left as f32, right as f32, y as f32, 0.0]
    })
}

pub fn flat([x, y, w, h]: Rect) -> Rows {
    build(|v| (x, x + w, y + v * h))
}

/// Held at the top edge, with the bottom trailing by `dx` and `dy`.
pub fn lean([x, y, w, h]: Rect, dx: f64, dy: f64) -> Rows {
    build(|v| {
        let bend = dx * v * v;
        (x + bend, x + w + bend, y + v * (h + dy))
    })
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Poured into a button `half` to each side of `tx`, at height `ty`. `p` goes
/// from 0, the plain window, to 1, gone. First the bottom is drawn out to the
/// button and the sides bend into a funnel, while the top stays. Then the
/// window slides down that funnel, and what gets to the button is gone.
pub fn pour([x, y, w, h]: Rect, (tx, ty, half): (f64, f64, f64), p: f64) -> Rows {
    let p = p.clamp(0.0, 1.0);
    let reach = smooth(p / 0.45);
    let slide = smooth((p - 0.3) / 0.7);
    let long = (ty - y).max(1.0);
    let top = y + long * slide;
    let high = h + (long - h) * reach;
    build(|v| {
        let at = (top + high * v).min(ty);
        let near = smooth((at - y) / long) * reach;
        (
            x + (tx - half - x) * near,
            x + w + (tx + half - x - w) * near,
            at,
        )
    })
}

/// The way into a button above or below the window, whichever it is.
pub fn way(rect: Rect, button: (f64, f64, f64), p: f64) -> Rows {
    let [x, y, w, h] = rect;
    let (tx, ty, half) = button;
    if ty >= y + h / 2.0 {
        return pour(rect, button, p);
    }
    let mut rows = pour([x, -y - h, w, h], (tx, -ty, half), p);
    rows.reverse();
    rows.map(|[l, r, y, _]| [l, r, -y, 0.0])
}

/// How long the shutter stays open for motion blur, in seconds.
pub const SHUTTER: f64 = 1.0 / 70.0;

/// The share of a frame of `step` seconds that the shutter covers. The blur
/// depends on speed alone, so it is the same at 60 and 120 Hz.
pub fn shutter(step: f64) -> f32 {
    if step > 0.0 && step < 0.1 {
        (SHUTTER / step) as f32
    } else {
        0.0
    }
}

/// Where something was when the shutter opened. It was at `old` a frame ago.
pub fn trail(rows: &Rows, old: &Rows, open: f32) -> Rows {
    std::array::from_fn(|i| std::array::from_fn(|k| rows[i][k] - (rows[i][k] - old[i][k]) * open))
}

/// Larger by `m` on every side.
pub fn grow(rows: &Rows, m: f64) -> Rows {
    let (top, bottom) = (f64::from(rows[0][2]), f64::from(rows[ROWS][2]));
    let k = (bottom - top + 2.0 * m) / (bottom - top).max(1.0);
    rows.map(|[l, r, y, _]| {
        let y = top - m + (f64::from(y) - top) * k;
        [l - m as f32, r + m as f32, y as f32, 0.0]
    })
}

/// Every point moved and scaled by the same amount.
pub fn place(rows: &Rows, dx: f64, dy: f64, k: f64) -> Rows {
    rows.map(|[l, r, y, _]| {
        [
            ((f64::from(l) + dx) * k) as f32,
            ((f64::from(r) + dx) * k) as f32,
            ((f64::from(y) + dy) * k) as f32,
            0.0,
        ]
    })
}

/// `rows`, drawn for a window at `from`, on that window at `to`.
pub fn onto(rows: &Rows, from: Rect, to: Rect) -> Rows {
    let (kx, ky) = (to[2] / from[2].max(1.0), to[3] / from[3].max(1.0));
    let x = |v: f32| (to[0] + (f64::from(v) - from[0]) * kx) as f32;
    let y = |v: f32| (to[1] + (f64::from(v) - from[1]) * ky) as f32;
    rows.map(|[l, r, at, _]| [x(l), x(r), y(at), 0.0])
}

/// How a panel comes out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Slide {
    /// Up from behind the taskbar.
    Up,
    /// In from the right edge of the screen.
    Side,
}

/// A panel on its way in or out. When it springs too far it gets longer, so
/// no gap opens at the edge it comes from.
pub fn slid([x, y, w, h]: Rect, shown: f64, way: Slide) -> Rect {
    let (back, over) = ((1.0 - shown).max(0.0), (shown - 1.0).max(0.0));
    match way {
        Slide::Up => [x, y + h * (back - over), w, h * (1.0 + over)],
        Slide::Side => [x + w * (back - over), y, w * (1.0 + over), h],
    }
}

/// Size and opacity of something being put down after unlocking. `land` goes
/// from 0, close to the eye, to 1, in place. What lies against a screen edge
/// never gets smaller than its place, or a gap would open.
pub fn landing(land: f64, edge: bool) -> (f64, f64) {
    let near = 1.0 - land;
    let near = if edge { near.max(0.0) } else { near };
    (1.0 + 1.3 * near, (land * 4.0).clamp(0.0, 1.0))
}

/// The same for a window against the edges of the screen. It would only be a
/// wall that close to the eye, so it comes forward from behind, whole, and
/// swings a little past the edges.
pub fn docking(land: f64) -> (f64, f64) {
    (1.0 - 0.24 * (1.0 - land), (land * 3.0).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landing_goes_from_big_and_clear_to_its_place() {
        assert_eq!(landing(0.0, false), (2.3, 0.0));
        assert_eq!(landing(1.0, false), (1.0, 1.0));
        assert!(landing(1.05, false).0 < 1.0);
        assert_eq!(landing(1.05, true).0, 1.0);
    }

    #[test]
    fn an_outline_goes_onto_another_place_with_its_bend() {
        let (from, to) = ([100.0, 100.0, 200.0, 100.0], [10.0, 20.0, 100.0, 50.0]);
        assert_eq!(onto(&flat(from), from, to), flat(to));
        let bent = onto(&lean(from, 8.0, 0.0), from, to);
        assert_eq!(bent[0], [10.0, 110.0, 20.0, 0.0]);
        assert_eq!(bent[ROWS], [14.0, 114.0, 70.0, 0.0]);
    }

    #[test]
    fn docking_comes_forward_and_leaves_no_gap_when_it_swings() {
        assert_eq!(docking(0.0), (0.76, 0.0));
        assert_eq!(docking(1.0), (1.0, 1.0));
        assert!(docking(1.05).0 > 1.0);
    }

    #[test]
    fn a_panel_slides_whole_and_leaves_no_gap() {
        const PANEL: Rect = [900.0, 640.0, 360.0, 120.0];
        assert_eq!(slid(PANEL, 1.0, Slide::Up), PANEL);
        assert_eq!(slid(PANEL, 0.5, Slide::Up), [900.0, 700.0, 360.0, 120.0]);
        assert_eq!(slid(PANEL, 0.5, Slide::Side), [1080.0, 640.0, 360.0, 120.0]);
        let [x, y, w, h] = slid(PANEL, 1.04, Slide::Up);
        assert!(y < 640.0 && (y + h - 760.0).abs() < 1e-9);
        assert_eq!((x, w), (900.0, 360.0));
        let [x, _, w, _] = slid(PANEL, 1.04, Slide::Side);
        assert!(x < 900.0 && (x + w - 1260.0).abs() < 1e-9);
    }

    const WINDOW: Rect = [520.0, 210.0, 560.0, 400.0];
    const BUTTON: (f64, f64, f64) = (468.0, 780.0, 20.0);

    #[test]
    fn pouring_starts_as_the_window_and_ends_in_the_button() {
        assert_eq!(pour(WINDOW, BUTTON, 0.0), flat(WINDOW));
        for [l, r, y, _] in pour(WINDOW, BUTTON, 1.0) {
            assert!((l - 448.0).abs() < 0.01 && (r - 488.0).abs() < 0.01);
            assert!((y - 780.0).abs() < 0.01);
        }
    }

    #[test]
    fn the_funnel_reaches_the_button_before_the_window_moves() {
        let rows = pour(WINDOW, BUTTON, 0.35);
        assert!(rows[0][2] - 210.0 < 12.0, "top at {}", rows[0][2]);
        assert!(rows[ROWS][2] > 750.0, "bottom at {}", rows[ROWS][2]);
    }

    #[test]
    fn what_slides_down_the_funnel_is_not_squashed() {
        for p in [0.5, 0.6, 0.7, 0.8] {
            let rows = pour(WINDOW, BUTTON, p);
            let gap = rows[1][2] - rows[0][2];
            assert!(gap >= 400.0 / ROWS as f32, "{gap} px at {p}");
            assert!(rows[ROWS][2] == rows[ROWS - 1][2], "still whole at {p}");
        }
    }

    #[test]
    fn pouring_never_folds_or_passes_the_button() {
        for step in 0..=200 {
            let rows = pour(WINDOW, BUTTON, f64::from(step) / 200.0);
            for pair in rows.windows(2) {
                assert!(pair[1][2] >= pair[0][2] - 0.01, "folded at {step}");
            }
            for [l, r, y, _] in rows {
                assert!(r - l >= 39.9 && y <= 780.01, "step {step}");
            }
        }
    }

    #[test]
    fn pouring_moves_without_jumps() {
        let mut last = pour(WINDOW, BUTTON, 0.0);
        for step in 1..=500 {
            let rows = pour(WINDOW, BUTTON, f64::from(step) / 500.0);
            for (a, b) in last.iter().zip(&rows) {
                assert!((0..3).all(|i| (a[i] - b[i]).abs() < 8.0), "step {step}");
            }
            last = rows;
        }
    }

    /// Nothing on the way may stop or start at once, or it looks abrupt.
    #[test]
    fn pouring_has_no_kinks() {
        let step = 1.0 / 500.0;
        let at = |i: i32| pour(WINDOW, BUTTON, f64::from(i) * step);
        for i in 1..500 {
            let (a, b, c) = (at(i - 1), at(i), at(i + 1));
            for row in 0..=ROWS {
                // Behind the icon, where it is taken in and nobody sees it.
                if c[row][2] > 779.0 {
                    continue;
                }
                for k in 0..3 {
                    let turn = (c[row][k] - 2.0 * b[row][k] + a[row][k]).abs();
                    assert!(turn < 0.6, "row {row} turns by {turn} px at {i}");
                }
            }
        }
    }

    #[test]
    fn a_button_above_gets_the_same_way_upside_down() {
        assert_eq!(way(WINDOW, BUTTON, 0.5), pour(WINDOW, BUTTON, 0.5));
        // As far above the window as the other one is below it.
        let above = (BUTTON.0, 40.0, BUTTON.2);
        let (up, down) = (way(WINDOW, above, 0.5), pour(WINDOW, BUTTON, 0.5));
        for (a, b) in up.iter().zip(down.iter().rev()) {
            assert!((a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01);
            assert!((a[2] + b[2] - 820.0).abs() < 0.01);
        }
    }

    #[test]
    fn the_blur_is_as_long_at_any_rate() {
        let at = |hz: f64| {
            let (old, new) = (
                flat([0.0, 0.0, 10.0, 10.0]),
                flat([840.0 / hz, 0.0, 10.0, 10.0]),
            );
            new[0][0] - trail(&new, &old, shutter(1.0 / hz))[0][0]
        };
        assert!((at(60.0) - 12.0).abs() < 0.01 && (at(144.0) - 12.0).abs() < 0.01);
        assert_eq!(shutter(0.0), 0.0);
    }

    #[test]
    fn a_leaning_window_stays_under_the_pointer() {
        let rows = lean(WINDOW, -40.0, 12.0);
        assert_eq!(rows[0], flat(WINDOW)[0]);
        assert_eq!(rows[ROWS][0], 480.0);
        assert_eq!(rows[ROWS][2], 622.0);
    }
}

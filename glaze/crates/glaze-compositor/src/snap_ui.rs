//! What comes up when a window is snapped. The layout picker is a small panel at
//! the top. The chooser fills the other half: the windows that could go there
//! shrink into cards, and the one picked grows from its card into that half.
//! Input and drawing use the same logical coordinates, including on
//! fractional-scale outputs.
use super::*;
use glaze_motion::shape;
use glaze_motion::sysanim::{Anim, Spring};
use glaze_wm::{snap_zone, Rect, SnapZone};

const FLY: Spring = Spring::new(0.44, 0.84);
/// Seconds between one card and the next.
const NEXT: f32 = 0.024;
/// How much larger the card under the pointer is.
const LARGER: f64 = 0.04;

struct Choice {
    place: Rect,
    id: String,
    zone: SnapZone,
    /// From 0, where the window is, to 1, on its card.
    near: Anim,
    /// 1 under the pointer.
    hot: Anim,
}

impl Choice {
    fn new(place: Rect, id: String, zone: SnapZone) -> Choice {
        let (near, hot) = (Anim::at(0.0).with(FLY), Anim::at(0.0).with(Spring::QUICK));
        Choice {
            place,
            id,
            zone,
            near,
            hot,
        }
    }
}

pub(crate) struct Panel {
    work: Rect,
    owner: String,
    area: Rect,
    choices: Vec<Choice>,
    /// Of what is behind the cards.
    shown: Anim,
    /// How the layout picker comes and goes. The chooser has none.
    pop: Option<Pop>,
    picked: Option<String>,
    veil: Id,
}

impl Panel {
    fn new(state: &State, owner: String, area: Rect, choices: Vec<Choice>) -> Panel {
        Panel {
            work: state.wm.work_area(),
            owner,
            area,
            choices,
            shown: Anim::at(0.0).with(Spring::SMOOTH),
            pop: None,
            picked: None,
            veil: Id::new(),
        }
    }

    pub(crate) fn valid(&self, state: &State) -> bool {
        self.work == state.wm.work_area()
            && state.wm.focused() == Some(&self.owner)
            && self.choices.iter().all(|c| {
                state
                    .wm
                    .get(&c.id)
                    .is_some_and(|w| !w.minimized && w.workspace == state.wm.active_workspace())
            })
    }

    fn anims(&mut self) -> impl Iterator<Item = &mut Anim> {
        let cards = self
            .choices
            .iter_mut()
            .flat_map(|c| [&mut c.near, &mut c.hot]);
        cards.chain([&mut self.shown])
    }

    /// `pointer` is where that is, while something can be picked.
    pub(crate) fn tick(&mut self, dt: f64, pointer: Option<(f64, f64)>) {
        for c in &mut self.choices {
            c.hot
                .set(f32::from(pointer.is_some_and(|p| inside(c.place, p))));
        }
        for anim in self.anims() {
            anim.tick(dt as f32);
        }
        if let Some(pop) = &mut self.pop {
            pop.tick(dt);
        }
    }

    pub(crate) fn moving(&self) -> bool {
        self.shown.moving
            || self.choices.iter().any(|c| c.near.moving || c.hot.moving)
            || self.pop.as_ref().is_some_and(Pop::moving)
    }

    /// Where the window `id` is drawn, which is at `now` on the desktop, and how
    /// much the pointer is on it.
    fn place(&self, id: &str, now: shape::Rect) -> Option<(shape::Rect, f32)> {
        let card = self.choices.iter().find(|c| c.id == id)?;
        if self.pop.is_some() {
            return None;
        }
        let near = f64::from(card.near.val());
        // Against the edges of the screen it would open a gap there.
        let picked = self.picked.as_deref() == Some(id);
        let near = if picked { near.max(0.0) } else { near };
        let to = crate::state::body_rect(card.place);
        let [x, y, w, h]: shape::Rect = std::array::from_fn(|i| now[i] + (to[i] - now[i]) * near);
        let more = LARGER * f64::from(card.hot.val());
        let place = [
            x - w * more / 2.0,
            y - h * more / 2.0,
            w * (1.0 + more),
            h * (1.0 + more),
        ];
        (card.near.moving || near != 0.0).then_some((place, card.hot.val()))
    }
}

/// Where a window is drawn that is on a card, or on its way there or back.
pub(crate) fn place(
    panels: [&Option<Panel>; 2],
    id: Option<&str>,
    now: shape::Rect,
) -> Option<(shape::Rect, f32)> {
    panels.into_iter().flatten().find_map(|p| p.place(id?, now))
}

fn layouts(area: Rect) -> Vec<(Rect, SnapZone)> {
    use SnapZone::*;
    let groups: &[&[_]] = &[
        &[LeftHalf, RightHalf],
        &[TopHalf, BottomHalf],
        &[TopLeft, TopRight, BottomLeft, BottomRight],
    ];
    let width = (area.w - 16) / 3;
    groups
        .iter()
        .enumerate()
        .flat_map(|(i, zones)| {
            let r = Rect::new(
                area.x + 4 + i as i32 * (width + 4),
                area.y + 6,
                width,
                area.h - 12,
            );
            zones.iter().map(move |&zone| (snap_zone(zone, r, 3), zone))
        })
        .collect()
}

/// Places in `area` for windows of these sizes, as large as they get there.
fn cards(area: Rect, sizes: &[(i32, i32)]) -> Vec<Rect> {
    const GAP: f64 = 28.0;
    const MOST: f64 = 0.7;
    let (wide, high) = (f64::from(area.w) - 2.0 * GAP, f64::from(area.h) - 2.0 * GAP);
    let size = |&(w, h): &(i32, i32)| (f64::from(w.max(1)), f64::from(h.max(1)));
    let sized = |cols: usize| -> Vec<(f64, f64)> {
        let rows = sizes.len().div_ceil(cols);
        let part = |all: f64, n: usize| (all - GAP * (n - 1) as f64) / n as f64;
        let (cw, ch) = (part(wide, cols), part(high, rows));
        let fit = |(w, h): (f64, f64)| {
            let k = (cw / w).min(ch / h).min(MOST);
            (w * k, h * k)
        };
        sizes.iter().map(size).map(fit).collect()
    };
    let covers = |cards: &[(f64, f64)]| -> f64 { cards.iter().map(|(w, h)| w * h).sum() };
    let best = (1..=sizes.len())
        .map(|cols| (cols, sized(cols)))
        .filter(|(_, cards)| cards.iter().all(|&(w, h)| w >= 48.0 && h >= 32.0))
        .max_by(|(_, a), (_, b)| covers(a).total_cmp(&covers(b)));
    let Some((cols, cards)) = best else {
        return Vec::new();
    };
    let tall = |row: &[(f64, f64)]| row.iter().fold(0.0, |t: f64, c| t.max(c.1));
    let rows = cards.chunks(cols);
    let total: f64 = rows.clone().map(tall).sum::<f64>() + GAP * (rows.len() - 1) as f64;
    let mut y = f64::from(area.y) + (f64::from(area.h) - total) / 2.0;
    let mut out = Vec::new();
    for row in rows {
        let long: f64 = row.iter().map(|c| c.0).sum::<f64>() + GAP * (row.len() - 1) as f64;
        let mut x = f64::from(area.x) + (f64::from(area.w) - long) / 2.0;
        for &(w, h) in row {
            let at = [x, y + (tall(row) - h) / 2.0, w, h].map(|v| v.round() as i32);
            out.push(Rect::new(at[0], at[1], at[2], at[3]));
            x += w + GAP;
        }
        y += tall(row) + GAP;
    }
    out
}

pub(crate) fn open(state: &mut State, id: String) {
    if state.locked
        || state.overview
        || state.pointer.is_grabbed()
        || state.workspace_slide.is_some()
    {
        return;
    }
    let work = state.wm.work_area();
    if work.w < 180 || work.h < 80 {
        return;
    }
    let width = work.w.min(352);
    let area = Rect::new(work.x + (work.w - width) / 2, work.y + 6, width, 74);
    let choices = layouts(area)
        .into_iter()
        .map(|(r, z)| Choice::new(r, id.clone(), z))
        .collect();
    let mut panel = Panel::new(state, id, area, choices);
    panel.pop = Some(Pop::new(&state.params(), crate::pop::Way::Grow(0.5, 0.0)));
    state.snap_panel = Some(panel);
    state.needs_redraw = true;
}

pub(crate) fn assist(state: &mut State, id: &str, zone: SnapZone) {
    use SnapZone::*;
    let other = match zone {
        LeftHalf => RightHalf,
        RightHalf => LeftHalf,
        TopHalf => BottomHalf,
        BottomHalf => TopHalf,
        _ => return,
    };
    let area = snap_zone(other, state.wm.work_area(), 0);
    let windows: Vec<_> = state
        .wm
        .windows()
        .iter()
        .rev()
        .filter(|w| {
            w.id != id
                && w.workspace == state.wm.active_workspace()
                && !w.minimized
                && !w.fullscreen
        })
        .collect();
    if windows.is_empty() || windows.iter().any(|w| w.snapped == Some(other)) {
        return;
    }
    let size = |id: &str| {
        let rest = state.entry_for_id(id).and_then(|i| state.windows[i].rest);
        rest.map_or((area.w, area.h), |r| (r.w, r.h))
    };
    let sizes: Vec<_> = windows.iter().map(|w| size(&w.id)).collect();
    let places = cards(area, &sizes);
    if places.is_empty() {
        return;
    }
    let choices = windows
        .iter()
        .zip(places)
        .map(|(w, r)| Choice::new(r, w.id.clone(), other))
        .collect();
    let mut panel = Panel::new(state, id.into(), area, choices);
    // Those still on their way back turn round where they are.
    if let Some(old) = &mut state.snap_left {
        for c in &mut panel.choices {
            if let Some(i) = old.choices.iter().position(|o| o.id == c.id) {
                c.near.snap(old.choices.remove(i).near.val());
            }
        }
    }
    let reduced = state.params().reduced;
    for (i, c) in panel.choices.iter_mut().enumerate() {
        c.near.later([1.0], NEXT * i as f32);
        if reduced {
            c.near.snap(1.0);
        }
    }
    panel.shown.set(1.0);
    state.snap_panel = Some(panel);
    state.needs_redraw = true;
}

/// Put it away, with every window going back to where it belongs.
pub(crate) fn dismiss(state: &mut State) -> bool {
    leave(state, None)
}

fn leave(state: &mut State, picked: Option<String>) -> bool {
    let Some(mut panel) = state.snap_panel.take() else {
        return false;
    };
    let params = state.params();
    state.needs_redraw = true;
    if params.reduced {
        return true;
    }
    for anim in panel.anims() {
        anim.later([0.0], 0.0);
    }
    if let Some(pop) = &mut panel.pop {
        pop.go(&params, false);
    }
    panel.picked = picked;
    state.snap_left = Some(panel);
    true
}

fn inside(r: Rect, (x, y): (f64, f64)) -> bool {
    r.contains_point(x.floor() as i32, y.floor() as i32)
}

pub(crate) fn click(state: &mut State, left: bool) {
    let at = (state.pointer_location.x, state.pointer_location.y);
    let Some(panel) = &state.snap_panel else {
        return;
    };
    let hit = panel.choices.iter().find(|c| left && inside(c.place, at));
    let hit = hit.map(|c| (c.id.clone(), c.zone, panel.owner == c.id));
    leave(state, hit.as_ref().map(|(id, ..)| id.clone()));
    if let Some((id, zone, own)) = hit {
        if state
            .wm
            .get(&id)
            .is_some_and(|w| w.workspace == state.wm.active_workspace())
            && state.wm.snap(&id, zone)
        {
            state.activate_window(&id);
            if own {
                assist(state, &id, zone)
            }
        }
    }
}

/// The layout picker, above the windows.
pub(crate) fn picker(
    renderer: &mut GlesRenderer,
    state: &mut State,
    out: &mut Vec<GlazeElement>,
    scale: f64,
    off: (f64, f64),
) {
    let p = state.palette;
    for panel in [&mut state.snap_panel, &mut state.snap_left] {
        let Some(panel) = panel else { continue };
        let Some(pop) = &mut panel.pop else { continue };
        let moving = pop.moving();
        let corner = (f64::from(panel.area.x), f64::from(panel.area.y));
        let from = if moving { corner } else { off };
        let block = |r: Rect, c: Rgba| {
            let buffer = &mut SolidColorBuffer::default();
            solid(buffer, local(r.into(), from), c, 1.0, scale)
        };
        let cell = |c: &Choice| block(c.place, p.stroke.mix(p.accent, c.hot.val()));
        let mut parts: Vec<_> = panel.choices.iter().filter_map(cell).collect();
        parts.extend(block(panel.area.shrink(1), p.title_bg));
        parts.extend(block(panel.area, p.stroke));
        if moving {
            let at = local(panel.area.into(), off);
            pop.draw(renderer, &parts, at, at, None, scale, out);
        } else {
            out.extend(parts);
        }
    }
}

/// The line around the card under the pointer, which is at `place`.
pub(crate) fn outline(
    [x, y, w, h]: shape::Rect,
    hot: f32,
    color: Rgba,
    scale: f64,
    off: (f64, f64),
) -> Option<GlazeElement> {
    let m = 3.0;
    // In pixels, or it would tremble around a card that grows.
    let r = RectF {
        x: (x - m - off.0) * scale,
        y: (y - m - off.1) * scale,
        w: (w + 2.0 * m) * scale,
        h: (h + 2.0 * m) * scale,
    };
    let hot = hot.clamp(0.0, 1.0);
    let buffer = &mut SolidColorBuffer::default();
    (hot > 0.01).then(|| solid(buffer, r, color, hot, 1.0))?
}

/// What the cards lie on, under all windows.
pub(crate) fn backdrop(
    state: &State,
    out: &mut Vec<GlazeElement>,
    frosted: bool,
    scale: f64,
    off: (f64, f64),
) {
    let tint = state.palette.desktop.mix(state.palette.title_bg, 0.82);
    for panel in [&state.snap_panel, &state.snap_left].into_iter().flatten() {
        let shown = panel.shown.val().clamp(0.0, 1.0);
        if panel.pop.is_some() || shown < 0.004 {
            continue;
        }
        let area = local(panel.area.into(), off);
        let most = if frosted { 0.5 } else { 0.85 };
        let buffer = &mut SolidColorBuffer::default();
        out.extend(solid(buffer, area, tint, most * shown, scale));
        if frosted {
            let start = phys((area.x, area.y), scale);
            let end = phys((area.x + area.w, area.y + area.h), scale);
            let area = smithay::utils::Rectangle::new(start, (end - start).to_size());
            let amount = (4.0 + scale.log2()) * f64::from(shown);
            let glass = crate::glass::Glass::over(panel.veil.clone(), area, amount);
            out.push(GlazeElement::Glass(glass));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chooser(place: Rect) -> Panel {
        let mut card = Choice::new(place, "a".into(), SnapZone::RightHalf);
        card.near.set(1.0);
        Panel {
            work: Rect::new(0, 0, 1280, 760),
            owner: "o".into(),
            area: Rect::new(640, 0, 640, 760),
            choices: vec![card],
            shown: Anim::at(0.0),
            pop: None,
            picked: None,
            veil: Id::new(),
        }
    }

    #[test]
    fn cards_keep_the_shape_of_their_windows_and_fit() {
        let area = Rect::new(640, 0, 640, 760);
        for n in 1..=9 {
            let sizes: Vec<_> = (0..n).map(|i| (300 + 90 * i, 500 - 30 * i)).collect();
            let got = cards(area, &sizes);
            assert_eq!(got.len(), sizes.len());
            for (i, (r, (w, h))) in got.iter().zip(&sizes).enumerate() {
                assert!(area.contains(r), "{n}: {r:?}");
                let (is, was) = (r.w as f64 / r.h as f64, *w as f64 / *h as f64);
                assert!((is / was - 1.0).abs() < 0.03, "{n}: {r:?}");
                assert!(got[i + 1..].iter().all(|o| r.intersect(o).is_none()));
            }
        }
        // No room for any of them.
        assert!(cards(Rect::new(0, 0, 90, 60), &[(800, 600); 4]).is_empty());
    }

    #[test]
    fn a_window_goes_to_its_card_and_from_there_to_its_new_place() {
        let card = Rect::new(800, 300, 200, 150);
        let (from, half) = ([10.0, 10.0, 800.0, 600.0], [640.0, 0.0, 640.0, 760.0]);
        let mut p = chooser(card);
        assert_eq!(p.place("a", from).unwrap().0, from);
        assert!(p.place("o", from).is_none());
        for _ in 0..240 {
            p.tick(1.0 / 120.0, None);
        }
        assert!(!p.moving());
        assert_eq!(p.place("a", from).unwrap().0, [800.0, 300.0, 200.0, 150.0]);
        // Larger under the pointer, around its middle.
        for _ in 0..240 {
            p.tick(1.0 / 120.0, Some((900.0, 350.0)));
        }
        let ([x, _, w, _], hot) = p.place("a", from).unwrap();
        assert!(w > 200.0 && (x + w / 2.0 - 900.0).abs() < 1e-6 && hot == 1.0);
        // Picked, so its place on the desktop is the half now.
        p.picked = Some("a".into());
        p.anims().for_each(|a| a.later([0.0], 0.0));
        let mut last = p.place("a", half).unwrap().0;
        assert!((last[2] - w).abs() < 1e-6, "it starts from the card");
        while p.moving() {
            p.tick(1.0 / 120.0, None);
            let Some((now, _)) = p.place("a", half) else {
                break;
            };
            assert!((now[2] - last[2]).abs() < 60.0 && now[0] > 639.9);
            last = now;
        }
        assert!(p.place("a", half).is_none());
    }

    #[test]
    fn picker_has_eight_distinct_targets() {
        for width in [180, 351, 352] {
            let area = Rect::new(32, 6, width, 74);
            let cells = layouts(area);
            assert_eq!(cells.len(), 8);
            for (r, zone) in &cells {
                assert!(area.contains(r));
                assert_eq!(
                    cells
                        .iter()
                        .filter(|(s, _)| s.contains_point(r.x + r.w / 2, r.y + r.h / 2))
                        .count(),
                    1
                );
                assert_eq!(cells.iter().filter(|(_, z)| z == zone).count(), 1);
            }
        }
    }
}

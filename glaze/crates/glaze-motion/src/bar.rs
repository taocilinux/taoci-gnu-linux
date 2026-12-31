//! The taskbar in pieces, so each can move by itself.

use std::collections::HashMap;

/// Left and right edge of a piece, in taskbar pixels.
pub type Part = [f64; 2];

/// Start, search, task view and the open apps have known places. What is right
/// of them is found by looking for empty columns. `rgba` is `width` wide, and
/// `empty` is a column with nothing in it.
pub fn parts(rgba: &[u8], width: usize, tasks: usize, empty: usize) -> Vec<Part> {
    let mut found = vec![[0.0, 48.0], [48.0, 348.0], [348.0, 396.0]];
    found.extend((0..tasks).map(|i| {
        let x = 396.0 + 48.0 * i as f64;
        [x, x + 48.0]
    }));
    let used = |x: usize| {
        rgba.chunks_exact(width * 4).any(|row| {
            let at = |x: usize| &row[x * 4..x * 4 + 4];
            at(x).iter().zip(at(empty)).any(|(a, b)| a.abs_diff(*b) > 2)
        })
    };
    let mut run: Option<(usize, usize)> = None;
    for x in 396 + 48 * tasks..width {
        if !used(x) {
            continue;
        }
        match &mut run {
            // Letters of one word stay together.
            Some((_, end)) if x - *end <= 8 => *end = x,
            _ => {
                found.extend(run.map(|(a, b)| [a as f64, b as f64 + 1.0]));
                run = Some((x, x));
            }
        }
    }
    found.extend(run.map(|(a, b)| [a as f64, b as f64 + 1.0]));
    found
}

/// The things on a picture whose background is the same in every column, as
/// boxes `[x, y, w, h]`, and a column with nothing in it. What is less than
/// about `near` pixels apart belongs together.
pub fn islands(rgba: &[u8], width: usize, near: usize) -> (usize, Vec<[usize; 4]>) {
    let (width, near) = (width.max(1), near.max(1));
    let mut sums = vec![0xcbf2_9ce4_8422_2325_u64; width];
    for row in rgba.chunks_exact(width * 4) {
        for (sum, px) in sums.iter_mut().zip(row.as_chunks::<4>().0) {
            let px = u64::from(u32::from_le_bytes(*px));
            *sum = (*sum ^ px).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    // Most columns are empty, and all of those are alike.
    let mut alike: HashMap<u64, (usize, usize)> = HashMap::new();
    for (x, sum) in sums.iter().enumerate() {
        alike.entry(*sum).or_insert((0, x)).0 += 1;
    }
    let most = alike.values().max_by_key(|(n, x)| (*n, usize::MAX - x));
    let blank = most.map_or(0, |(_, x)| *x);

    // The box of what is in each cell.
    let across = width.div_ceil(near);
    let mut cells: HashMap<(usize, usize), [usize; 4]> = HashMap::new();
    for (y, row) in rgba.chunks_exact(width * 4).enumerate() {
        let row = row.as_chunks::<4>().0;
        for (x, px) in row.iter().enumerate() {
            if px.iter().zip(&row[blank]).all(|(a, b)| a.abs_diff(*b) <= 2) {
                continue;
            }
            let b = cells.entry((x / near, y / near)).or_insert([x, y, x, y]);
            *b = [b[0].min(x), b[1], b[2].max(x), y];
        }
    }
    let join = |a: [usize; 4], b: [usize; 4]| {
        let ([x0, y0], [x1, y1]) = (
            [a[0].min(b[0]), a[1].min(b[1])],
            [a[2].max(b[2]), a[3].max(b[3])],
        );
        [x0, y0, x1, y1]
    };
    let mut starts: Vec<_> = cells.keys().copied().collect();
    starts.sort_unstable();
    let mut found: Vec<[usize; 4]> = Vec::new();
    for start in starts {
        let Some(mut whole) = cells.remove(&start) else {
            continue;
        };
        let mut next = vec![start];
        while let Some((x, y)) = next.pop() {
            for cell in (x.saturating_sub(1)..=(x + 1).min(across))
                .flat_map(|x| (y.saturating_sub(1)..=y + 1).map(move |y| (x, y)))
            {
                if let Some(b) = cells.remove(&cell) {
                    whole = join(whole, b);
                    next.push(cell);
                }
            }
        }
        // One that reaches into another's box would be drawn twice.
        while let Some(i) = found.iter().position(|b| {
            b[0] <= whole[2] && whole[0] <= b[2] && b[1] <= whole[3] && whole[1] <= b[3]
        }) {
            whole = join(whole, found.swap_remove(i));
        }
        found.push(whole);
    }
    found.sort_unstable();
    let size = |[x0, y0, x1, y1]: [usize; 4]| [x0, y0, x1 - x0 + 1, y1 - y0 + 1];
    (blank, found.into_iter().map(size).collect())
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Left,
    /// With the app that is there.
    Right(usize),
}

/// What happens to a button when the open apps change.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    /// It was at place `at`. It goes into the app to its left, or else the one
    /// to its right. The last one has neither and goes under the taskbar.
    Gone {
        app: usize,
        at: usize,
        into: Option<Side>,
    },
    /// It is now `by` places further left than it was.
    Moved { app: usize, by: isize },
}

pub fn changes(old: &[usize], new: &[usize]) -> Vec<Change> {
    old.iter()
        .enumerate()
        .filter_map(|(at, &app)| match new.iter().position(|a| *a == app) {
            None => Some(Change::Gone {
                app,
                at,
                into: if at > 0 && new.contains(&old[at - 1]) {
                    Some(Side::Left)
                } else {
                    old.get(at + 1)
                        .filter(|a| new.contains(a))
                        .map(|a| Side::Right(*a))
                },
            }),
            Some(now) if now != at => Some(Change::Moved {
                app,
                by: at as isize - now as isize,
            }),
            Some(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_island_is_found_whole_and_once() {
        // A line along the top, as a taskbar has.
        const W: usize = 200;
        let mut px = vec![0; W * 60 * 4];
        px[..W * 4].fill(90);
        let mut fill = |x0: usize, y0: usize, w: usize, h: usize| {
            for y in y0..y0 + h {
                px[(y * W + x0) * 4..(y * W + x0 + w) * 4].fill(255);
            }
        };
        fill(10, 10, 20, 20);
        // Its name, just below it.
        fill(6, 34, 28, 6);
        fill(120, 5, 10, 50);
        let (blank, found) = islands(&px, W, 8);
        assert_eq!(found, [[6, 10, 28, 30], [120, 5, 10, 50]]);
        assert!(!(6..34).contains(&blank) && !(120..130).contains(&blank));
        assert!(islands(&vec![7; W * 40], W, 8).1.is_empty());
    }

    #[test]
    fn a_closed_app_goes_left_then_right_then_under() {
        let gone = |app, at, into| Change::Gone { app, at, into };
        let left = Some(Side::Left);
        let moved = |app| Change::Moved { app, by: 1 };
        assert_eq!(changes(&[0, 1, 4], &[0, 1]), [gone(4, 2, left)]);
        assert_eq!(changes(&[0, 1, 4], &[0, 4]), [gone(1, 1, left), moved(4)]);
        assert_eq!(
            changes(&[0, 1], &[1]),
            [gone(0, 0, Some(Side::Right(1))), moved(1)]
        );
        assert_eq!(changes(&[3], &[]), [gone(3, 0, None)]);
        assert_eq!(changes(&[0], &[0, 1]), []);
    }

    #[test]
    fn the_right_side_is_cut_at_its_gaps() {
        let mut row = vec![10_u8; 600 * 4];
        for x in (500..510).chain(515..520).chain(550..560) {
            row[x * 4] = 200;
        }
        let found = parts(&row, 600, 1, 460);
        assert_eq!(found.len(), 6);
        assert_eq!(found[3], [396.0, 444.0]);
        assert_eq!(found[4..], [[500.0, 520.0], [550.0, 560.0]]);
    }
}

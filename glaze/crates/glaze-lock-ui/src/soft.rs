//! The picture out of focus, for behind the login.

use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

/// Wide enough for something blurred. It is stretched over the screen.
const WIDTH: u32 = 320;
/// Reach of one of the three passes at full blur, in pixels of that.
const REACH: f32 = 7.0;
/// Light taken away at full blur, so the name reads on any picture.
const DIM: f32 = 0.22;

/// A small copy of the picture, to be blurred by any amount.
pub struct Soft(Pixmap);

impl Soft {
    pub fn new(picture: &Pixmap) -> Soft {
        let mut small = picture.clone();
        // Halves, so no pixel is left out of the average.
        while small.width() >= WIDTH * 2 {
            small = scaled(&small, small.width() / 2, small.height() / 2);
        }
        let h = (small.height() * WIDTH).div_ceil(small.width().max(1));
        Soft(scaled(&small, WIDTH, h.max(1)))
    }

    /// Blurred by a share of the most.
    pub fn at(&self, amount: f32) -> Pixmap {
        let amount = amount.clamp(0.0, 1.0);
        let mut out = self.0.clone();
        let (w, h) = (out.width() as usize, out.height() as usize);
        let mut other = vec![0u8; w * h * 4];
        for _ in 0..3 {
            pass(out.data(), &mut other, w, h, 4, w * 4, REACH * amount);
            pass(&other, out.data_mut(), h, w, w * 4, 4, REACH * amount);
        }
        let keep = 1.0 - DIM * amount;
        for px in out.data_mut().as_chunks_mut::<4>().0 {
            for v in &mut px[..3] {
                *v = (f32::from(*v) * keep) as u8;
            }
        }
        out
    }
}

fn scaled(from: &Pixmap, w: u32, h: u32) -> Pixmap {
    let mut out = Pixmap::new(w.max(1), h.max(1)).expect("a size above 0");
    let paint = PixmapPaint {
        quality: FilterQuality::Bilinear,
        ..Default::default()
    };
    let k = (
        out.width() as f32 / from.width() as f32,
        out.height() as f32 / from.height() as f32,
    );
    let turn = Transform::from_scale(k.0, k.1);
    out.draw_pixmap(0, 0, from.as_ref(), &paint, turn, None);
    // The edge of a scaled picture is see-through.
    for px in out.data_mut().as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]).max(1);
        for v in &mut px[..3] {
            *v = (u32::from(*v) * 255 / a).min(255) as u8;
        }
        px[3] = 255;
    }
    out
}

/// Average along lines of `n` pixels, `step` bytes apart, over `reach` pixels
/// to both sides. A part of a pixel counts as that part.
fn pass(from: &[u8], to: &mut [u8], n: usize, lines: usize, step: usize, next: usize, reach: f32) {
    let whole = reach as usize;
    let part = reach - whole as f32;
    let all = 2.0 * reach + 1.0;
    for line in 0..lines {
        for c in 0..4 {
            let at = |i: isize| {
                let i = i.clamp(0, n as isize - 1) as usize;
                f32::from(from[line * next + i * step + c])
            };
            let r = whole as isize;
            let mut sum: f32 = (-r..=r).map(at).sum();
            for i in 0..n as isize {
                let ends = at(i - r - 1) + at(i + r + 1);
                to[line * next + i as usize * step + c] = ((sum + ends * part) / all + 0.5) as u8;
                sum += at(i + r + 1) - at(i - r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_core_shell::draw::{self, Rgba};

    #[test]
    fn blur_spreads_an_edge_and_keeps_the_picture_whole() {
        let mut pm = draw::new_pixmap(1280, 800);
        draw::fill(&mut pm, 0.0, 0.0, 1280.0, 800.0, Rgba(0, 0, 0, 255));
        draw::fill(&mut pm, 640.0, 0.0, 640.0, 800.0, Rgba(200, 200, 200, 255));
        let soft = Soft::new(&pm);
        let (sharp, full) = (soft.at(0.0), soft.at(1.0));
        assert_eq!((full.width(), full.height()), (320, 200));
        let red = |pm: &Pixmap, x| pm.pixel(x, 100).unwrap().red();
        assert!(red(&sharp, 155) < 8 && red(&sharp, 165) > 190);
        assert!(red(&full, 155) > 30 && red(&full, 165) < 140);
        assert!(full.pixels().iter().all(|p| p.alpha() == 255));
    }
}

//! Colours of the login, taken from the picture behind it.

use glaze_core_shell::draw::Rgba;
use tiny_skia::Pixmap;

/// What a picture is coloured like: a hue in OKLab and how strongly the
/// picture has it, 0 for a grey one.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tint {
    hue: f32,
    strength: f32,
}

const HUES: usize = 24;

fn linear(v: u8) -> f32 {
    let v = f32::from(v) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn oklab(r: u8, g: u8, b: u8) -> [f32; 3] {
    let (r, g, b) = (linear(r), linear(g), linear(b));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// The colour of this lightness, chroma and hue, or the nearest paler one a
/// screen can show.
fn colour(lightness: f32, chroma: f32, hue: f32) -> Rgba {
    let mut chroma = chroma;
    loop {
        let (a, b) = (chroma * hue.cos(), chroma * hue.sin());
        let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        let rgb = [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ];
        if chroma < 0.002 || rgb.iter().all(|v| (-0.001..=1.001).contains(v)) {
            let [r, g, b] = rgb.map(|v| {
                let v = v.clamp(0.0, 1.0);
                let v = if v <= 0.003_130_8 {
                    v * 12.92
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                };
                (v * 255.0).round() as u8
            });
            return Rgba(r, g, b, 255);
        }
        chroma -= 0.004;
    }
}

impl Tint {
    /// The hue most of the colour of `picture` is in.
    pub fn of(picture: &Pixmap) -> Tint {
        let pixels = picture.pixels();
        let mut bins = [[0.0f32; 2]; HUES];
        let mut light = 0.0;
        // Some four thousand points say enough.
        for p in pixels.iter().step_by((pixels.len() / 4093).max(1)) {
            let [l, a, b] = oklab(p.red(), p.green(), p.blue());
            light += l;
            let turn = b.atan2(a) / std::f32::consts::TAU + 1.0;
            let bin = &mut bins[(turn * HUES as f32) as usize % HUES];
            bin[0] += a;
            bin[1] += b;
        }
        // Three neighbours together, or a hue on the edge of two would lose.
        let near = |i: usize| {
            [HUES - 1, 0, 1].iter().fold([0.0, 0.0], |sum, d| {
                let bin = bins[(i + d) % HUES];
                [sum[0] + bin[0], sum[1] + bin[1]]
            })
        };
        let [a, b] = (0..HUES)
            .map(near)
            .max_by(|x, y| x[0].hypot(x[1]).total_cmp(&y[0].hypot(y[1])))
            .unwrap_or_default();
        // Against the light in it: a dimmed picture is as colourful as before.
        let colourful = a.hypot(b) / light.max(0.001);
        Tint {
            hue: b.atan2(a),
            strength: ((colourful - 0.008) / 0.07).clamp(0.0, 1.0),
        }
    }

    /// `lightness` in the picture's hue, at most `chroma` strong.
    pub fn shade(self, lightness: f32, chroma: f32) -> Rgba {
        colour(lightness, chroma * self.strength.sqrt(), self.hue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glaze_core_shell::draw;

    fn plain(c: Rgba) -> Tint {
        let mut pm = draw::new_pixmap(64, 40);
        draw::fill(&mut pm, 0.0, 0.0, 64.0, 40.0, c);
        Tint::of(&pm)
    }

    #[test]
    fn the_hue_of_the_picture_comes_back() {
        let blue = plain(Rgba::hex(0x3355CC, 255)).shade(0.75, 0.12);
        assert!(blue.2 > blue.0 && blue.2 > blue.1, "{blue:?}");
        let clay = plain(Rgba::hex(0x8A4A30, 255)).shade(0.75, 0.12);
        assert!(clay.0 > clay.2, "{clay:?}");
        let grey = plain(Rgba::hex(0x303030, 255)).shade(0.75, 0.12);
        assert!(grey.0.abs_diff(grey.2) < 4, "{grey:?}");
    }

    #[test]
    fn a_dimmed_picture_keeps_its_colour() {
        let (full, dim) = (0x4C6FBF, 0x1B2844);
        let [a, b] = [full, dim].map(|c| plain(Rgba::hex(c, 255)));
        assert!((a.hue - b.hue).abs() < 0.12, "{a:?} {b:?}");
        assert!((a.strength - b.strength).abs() < 0.25, "{a:?} {b:?}");
    }
}

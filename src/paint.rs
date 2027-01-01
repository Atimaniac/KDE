//! The wallpapers of Delfin's own themes: drawn here, in the size of the
//! screen, so they take no room in the program and nobody else's pictures are
//! needed. Clouds of light between stars, or hills behind hills.

use crate::palette::mix;
use image::{imageops, Rgb, RgbImage};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Motif {
    /// A nebula: dark, two colours of light, and the stars.
    Sky,
    /// Hills that get darker (or lighter) towards the front.
    Hills,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Paint {
    pub motif: Motif,
    /// From the back to the front (0xRRGGBB).
    pub colours: [u32; 4],
    pub seed: u32,
}

/// A number from 0 to 1 that belongs to this place.
fn dice(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1) ^ (y as u32).wrapping_mul(0x85eb_ca77) ^ seed.wrapping_mul(0xc2b2_ae3d);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    ((h ^ (h >> 15)) & 0xff_ffff) as f32 / 16_777_215.0
}

/// Soft noise: 0 to 1.
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let soft = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (soft(x - ix), soft(y - iy));
    let at = |dx: i32, dy: i32| dice(ix as i32 + dx, iy as i32 + dy, seed);
    let (a, b) = (at(0, 0) + (at(1, 0) - at(0, 0)) * u, at(0, 1) + (at(1, 1) - at(0, 1)) * u);
    a + (b - a) * v
}

/// Several of them, each finer and weaker.
fn clouds(x: f32, y: f32, seed: u32, fine: u32) -> f32 {
    let (mut sum, mut part, mut k) = (0.0, 0.5, 1.0);
    for i in 0..fine {
        sum += part * noise(x * k, y * k, seed.wrapping_add(i * 101));
        part *= 0.5;
        k *= 2.03;
    }
    sum / (1.0 - part * 2.0)
}

fn step(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `x` and `y` from 0 to 1 over the height of the picture.
fn sky(p: &Paint, x: f32, y: f32, wide: f32) -> [f32; 3] {
    let s = p.seed;
    let (wx, wy) = (clouds(x * 1.6, y * 1.6, s, 4), clouds(x * 1.6 + 7.3, y * 1.6 + 2.1, s + 1, 4));
    let band = clouds(x * 1.5 + wx * 1.7, y * 1.5 + wy * 1.7, s + 2, 6);
    let veil = clouds(x * 2.6 + wy * 2.2, y * 2.6 + wx * 2.2, s + 3, 6);
    // The light runs from one corner to the other.
    let along = 1.0 - ((y - 0.15) - (x / wide) * 0.7).abs() * 1.35;
    let glow = step(0.30, 0.78, band) * along.clamp(0.0, 1.0);
    let heart = step(0.52, 0.86, veil) * glow;
    let c = mix(p.colours[0], p.colours[1], glow.powf(0.9));
    let c = mix(c, p.colours[2], (glow * step(0.35, 0.7, wy) * 0.85).min(1.0));
    let c = mix(c, p.colours[3], (heart * 0.75).min(1.0));
    let dark = 1.0 - 0.55 * step(0.45, 0.75, clouds(x * 3.2 + wy, y * 3.2 - wx, s + 4, 5)) * glow;
    [16, 8, 0].map(|k| (c >> k & 255) as f32 * dark)
}

/// How high the hills are there (of the `i`th row), from the top: 0 to 1.
fn hill(x: f32, i: u32, seed: u32) -> f32 {
    let base = 0.46 + 0.11 * i as f32;
    let k = 1.5 + 0.35 * i as f32;
    base - (clouds(x * k + i as f32 * 3.7, 0.5, seed + i * 17, 4) - 0.5) * (0.34 - 0.03 * i as f32)
}

const ROWS: u32 = 5;

fn hills(p: &Paint, y: f32, edges: &[f32; ROWS as usize], grain: f32) -> [f32; 3] {
    let edge = 1.0 / 900.0;
    // The sky: two colours, and mist over the hills.
    let mut c = mix(p.colours[0], p.colours[1], step(0.0, 0.62, y));
    for (i, e) in edges.iter().enumerate() {
        let t = i as f32 / (ROWS - 1) as f32;
        let own = mix(p.colours[2], p.colours[3], t);
        // Lighter at its top, and lost in the mist further down.
        let deep = ((y - e) * 2.4).clamp(0.0, 1.0);
        let own = mix(own, p.colours[1], (0.30 - 0.24 * t) * deep);
        c = mix(c, own, step(-edge, edge, y - e));
    }
    [16, 8, 0].map(|k| (c >> k & 255) as f32 + grain)
}

/// The picture, `w` times `h` pixels.
pub fn paint(p: &Paint, w: u32, h: u32) -> RgbImage {
    let (w, h) = (w.clamp(16, 7680), h.clamp(16, 4320));
    // Clouds are soft: they are painted smaller and enlarged. Hills have edges.
    let small = if p.motif == Motif::Sky { (h as f32 / 720.0).max(1.0) } else { 1.0 };
    let (pw, ph) = ((w as f32 / small).round() as u32, (h as f32 / small).round() as u32);
    let wide = pw as f32 / ph as f32;
    let mut px = vec![0u8; (pw * ph * 3) as usize];
    let edges: Vec<[f32; ROWS as usize]> = (0..pw).map(|x| std::array::from_fn(|i| hill(x as f32 / ph as f32, i as u32, p.seed))).collect();
    let cores = std::thread::available_parallelism().map_or(2, |n| n.get()).min(16) as u32;
    let rows = ph.div_ceil(cores).max(1);
    std::thread::scope(|s| {
        for (k, part) in px.chunks_mut((rows * pw * 3) as usize).enumerate() {
            let edges = &edges;
            s.spawn(move || {
                for (i, out) in part.chunks_exact_mut(3).enumerate() {
                    let (x, y) = (i as u32 % pw, k as u32 * rows + i as u32 / pw);
                    // A little grain: no steps between the colours.
                    let grain = (dice(x as i32, y as i32, 77) - 0.5) * 2.2;
                    let c = match p.motif {
                        Motif::Sky => sky(p, x as f32 / ph as f32, y as f32 / ph as f32, wide).map(|c| c + grain),
                        Motif::Hills => hills(p, y as f32 / ph as f32, &edges[x as usize], grain),
                    };
                    for (o, c) in out.iter_mut().zip(c) {
                        *o = c.round().clamp(0.0, 255.0) as u8;
                    }
                }
            });
        }
    });
    let mut out = RgbImage::from_raw(pw, ph, px).unwrap_or_else(|| RgbImage::new(pw, ph));
    if (pw, ph) != (w, h) {
        out = imageops::resize(&out, w, h, imageops::FilterType::CatmullRom);
    }
    if p.motif == Motif::Sky {
        stars(&mut out, p.seed);
    }
    out
}

fn stars(img: &mut RgbImage, seed: u32) {
    let (w, h) = img.dimensions();
    let unit = h as f32 / 1080.0;
    let many = (420.0 * w as f32 / h as f32) as i32;
    for i in 0..many {
        let (x, y) = (dice(i, 1, seed) * w as f32, dice(i, 2, seed) * h as f32);
        let size = (0.45 + 1.5 * dice(i, 3, seed).powi(7)) * unit.max(0.6);
        let light = 0.25 + 0.75 * dice(i, 4, seed).powi(2);
        let reach = (size * 3.0).ceil() as i32;
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let (px, py) = (x as i32 + dx, y as i32 + dy);
                if px < 0 || py < 0 || px >= w as i32 || py >= h as i32 {
                    continue;
                }
                let d = ((px as f32 + 0.5 - x).powi(2) + (py as f32 + 0.5 - y).powi(2)) / (size * size);
                let a = light * (-d).exp();
                let p = img.get_pixel_mut(px as u32, py as u32);
                *p = Rgb(p.0.map(|c| (c as f32 + (255.0 - c as f32) * a) as u8));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_every_time_and_in_its_colours() {
        for motif in [Motif::Sky, Motif::Hills] {
            let p = Paint { motif, colours: [0x0b0e1f, 0x2a3f8f, 0x8a3fb0, 0xffb0d0], seed: 5 };
            let (a, b) = (paint(&p, 160, 90), paint(&p, 160, 90));
            assert_eq!(a, b);
            assert_eq!(a.dimensions(), (160, 90));
            let light: u64 = a.pixels().map(|p| p.0.iter().map(|c| *c as u64).sum::<u64>()).sum::<u64>() / (160 * 90 * 3);
            assert!((8..170).contains(&light), "{motif:?}: {light}");
        }
    }

    /// `DELFIN_PAINT=folder cargo test paint_all`: to look at them.
    #[test]
    fn paint_all() {
        let Some(to) = std::env::var_os("DELFIN_PAINT").map(std::path::PathBuf::from) else { return };
        for b in crate::themes::built_in() {
            if let Some(p) = b.paint {
                paint(&p, 960, 540).save(to.join(format!("{}.png", b.name))).unwrap();
            }
        }
    }
}

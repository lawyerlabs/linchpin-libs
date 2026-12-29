//! Grey page images and the few raster operations the models need.
//!
//! The models expect the resampling of OpenCV, so `resize` and `warp` follow
//! its rules (pixel centres, weights and rounding).

use image::DynamicImage;

/// An 8-bit grey image, row by row. 0 is black.
#[derive(Clone)]
pub(super) struct Gray {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Filter {
    Linear,
    Area,
}

/// What a rotated image shows outside the source.
#[derive(Clone, Copy)]
pub(super) enum Border {
    Zero,
    Replicate,
}

/// Python's `round`: a half goes to the even number.
pub(super) fn round_even(v: f64) -> i64 {
    v.round_ties_even() as i64
}

impl Gray {
    pub fn filled(w: usize, h: usize, value: u8) -> Self {
        Self {
            w,
            h,
            data: vec![value; w * h],
        }
    }

    /// A transparent pixel shows white paper.
    pub fn from_image(image: &DynamicImage) -> Self {
        if let DynamicImage::ImageLuma8(luma) = image {
            return Self {
                w: luma.width() as usize,
                h: luma.height() as usize,
                data: luma.as_raw().clone(),
            };
        }
        let rgba = image.to_rgba8();
        let data = rgba
            .pixels()
            .map(|p| {
                let [r, g, b, a] = p.0.map(u32::from);
                let grey = (r * 4899 + g * 9617 + b * 1868 + 8192) >> 14;
                ((grey * a + 255 * (255 - a) + 127) / 255) as u8
            })
            .collect();
        Self {
            w: rgba.width() as usize,
            h: rgba.height() as usize,
            data,
        }
    }

    pub fn row(&self, y: usize) -> &[u8] {
        &self.data[y * self.w..(y + 1) * self.w]
    }

    /// The part `x0..x1`, `y0..y1`, which must be inside the image.
    pub fn crop(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> Self {
        let mut data = Vec::with_capacity((x1 - x0) * (y1 - y0));
        for y in y0..y1 {
            data.extend_from_slice(&self.row(y)[x0..x1]);
        }
        Self {
            w: x1 - x0,
            h: y1 - y0,
            data,
        }
    }

    pub fn inverted(mut self) -> Self {
        for v in &mut self.data {
            *v = 255 - *v;
        }
        self
    }

    /// Turned by `quarters` quarter turns, counter-clockwise.
    pub fn turned(&self, quarters: usize) -> Self {
        let (w, h) = (self.w, self.h);
        match quarters % 4 {
            0 => self.clone(),
            2 => Self {
                w,
                h,
                data: self.data.iter().rev().copied().collect(),
            },
            q => {
                let mut data = Vec::with_capacity(w * h);
                for y in 0..w {
                    for x in 0..h {
                        let (sx, sy) = if q == 1 {
                            (w - 1 - y, x)
                        } else {
                            (y, h - 1 - x)
                        };
                        data.push(self.data[sy * w + sx]);
                    }
                }
                Self { w: h, h: w, data }
            }
        }
    }

    pub fn resize(&self, w: usize, h: usize, filter: Filter) -> Self {
        if (w, h) == (self.w, self.h) {
            return self.clone();
        }
        let (sx, sy) = (self.w as f64 / w as f64, self.h as f64 / h as f64);
        let whole = |s: f64| (s - s.round_ties_even()).abs() < f64::EPSILON;
        let halved = sx == 2.0 && sy == 2.0;
        if halved || (filter == Filter::Area && sx >= 1.0 && sy >= 1.0) {
            if whole(sx) && whole(sy) {
                return self.box_average(w, h, sx as usize, sy as usize);
            }
            return self.area(w, h);
        }
        self.linear(w, h, filter == Filter::Area)
    }

    fn box_average(&self, w: usize, h: usize, kx: usize, ky: usize) -> Self {
        let scale = 1.0 / (kx * ky) as f32;
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let sum: u32 = (y * ky..(y + 1) * ky)
                    .flat_map(|sy| &self.row(sy)[x * kx..(x + 1) * kx])
                    .map(|&v| u32::from(v))
                    .sum();
                data.push(if kx == 2 && ky == 2 {
                    ((sum + 2) >> 2) as u8
                } else {
                    (sum as f32 * scale).round_ties_even() as u8
                });
            }
        }
        Self { w, h, data }
    }

    fn area(&self, w: usize, h: usize) -> Self {
        let columns = area_weights(self.w, w);
        let rows = area_weights(self.h, h);
        let mut data = Vec::with_capacity(w * h);
        let mut line = vec![0f32; w];
        let mut cached = usize::MAX;
        for weights in &rows {
            let mut total = vec![0f32; w];
            for &(sy, beta) in weights {
                if sy != cached {
                    let row = self.row(sy);
                    for (out, weights) in line.iter_mut().zip(&columns) {
                        *out = weights.iter().map(|&(sx, a)| f32::from(row[sx]) * a).sum();
                    }
                    cached = sy;
                }
                for (t, v) in total.iter_mut().zip(&line) {
                    *t += v * beta;
                }
            }
            data.extend(total.iter().map(|v| v.round_ties_even() as u8));
        }
        Self { w, h, data }
    }

    fn linear(&self, w: usize, h: usize, area_centres: bool) -> Self {
        let columns = linear_weights(self.w, w, area_centres);
        let rows = linear_weights(self.h, h, area_centres);
        let across = |y: usize| -> Vec<i32> {
            let row = self.row(y);
            columns
                .iter()
                .map(|&(i, a, b)| {
                    i32::from(row[i]) * a + i32::from(row[(i + 1).min(self.w - 1)]) * b
                })
                .collect()
        };
        let mut data = Vec::with_capacity(w * h);
        let mut lines: Option<(usize, Vec<i32>, Vec<i32>)> = None;
        for &(i, a, b) in &rows {
            let next = (i + 1).min(self.h - 1);
            let (_, upper, lower) = match lines.take() {
                Some(kept) if kept.0 == i => lines.insert(kept),
                Some((j, _, lower)) if j + 1 == i => lines.insert((i, lower, across(next))),
                _ => lines.insert((i, across(i), across(next))),
            };
            data.extend(upper.iter().zip(lower.iter()).map(|(&p, &q)| {
                let v = ((a * (p >> 4)) >> 16) + ((b * (q >> 4)) >> 16);
                ((v + 2) >> 2).clamp(0, 255) as u8
            }));
        }
        Self { w, h, data }
    }

    /// The image turned by `degrees` counter-clockwise about its centre, at
    /// the same size.
    pub fn rotated(&self, degrees: f64, border: Border) -> Self {
        let (w, h) = (self.w, self.h);
        // The inverse map: from a result pixel to a source position.
        let m = rotation(w as f64 / 2.0, h as f64 / 2.0, -degrees).map(|v| v as f32);
        let mut data = Vec::with_capacity(w * h);
        let pixel = |x: i32, y: i32| -> f32 {
            let inside = x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h;
            match border {
                Border::Zero if !inside => 0.0,
                _ => {
                    let x = x.clamp(0, w as i32 - 1) as usize;
                    let y = y.clamp(0, h as i32 - 1) as usize;
                    f32::from(self.data[y * w + x])
                }
            }
        };
        for y in 0..h {
            let (bx, by) = (m[1] * y as f32 + m[2], m[4] * y as f32 + m[5]);
            for x in 0..w {
                let sx = m[0] * x as f32 + bx;
                let sy = m[3] * x as f32 + by;
                let (fx, fy) = (sx.floor(), sy.floor());
                let (ax, ay) = (sx - fx, sy - fy);
                let (ix, iy) = (fx as i32, fy as i32);
                let (p00, p01, p10, p11) =
                    if ix >= 0 && iy >= 0 && (ix as usize) + 1 < w && (iy as usize) + 1 < h {
                        let at = iy as usize * w + ix as usize;
                        (
                            f32::from(self.data[at]),
                            f32::from(self.data[at + 1]),
                            f32::from(self.data[at + w]),
                            f32::from(self.data[at + w + 1]),
                        )
                    } else {
                        (
                            pixel(ix, iy),
                            pixel(ix + 1, iy),
                            pixel(ix, iy + 1),
                            pixel(ix + 1, iy + 1),
                        )
                    };
                let left = p00 + ay * (p10 - p00);
                let right = p01 + ay * (p11 - p01);
                data.push((left + ax * (right - left)).round_ties_even() as u8);
            }
        }
        Self { w, h, data }
    }
}

/// Affine matrix that turns by `degrees` counter-clockwise (as seen, with `y`
/// down) about `(cx, cy)`.
pub(super) fn rotation(cx: f64, cy: f64, degrees: f64) -> [f64; 6] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [
        cos,
        sin,
        (1.0 - cos) * cx - sin * cy,
        -sin,
        cos,
        sin * cx + (1.0 - cos) * cy,
    ]
}

fn area_weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
    let scale = from as f64 / to as f64;
    (0..to)
        .map(|d| {
            let start = d as f64 * scale;
            let end = start + scale;
            let cell = scale.min(from as f64 - start);
            let last = (end.floor() as usize).min(from - 1);
            let first = (start.ceil() as usize).min(last);
            let mut out = Vec::with_capacity(last - first + 2);
            if first as f64 - start > 1e-3 {
                out.push((first - 1, ((first as f64 - start) / cell) as f32));
            }
            out.extend((first..last).map(|s| (s, (1.0 / cell) as f32)));
            if end - last as f64 > 1e-3 {
                let part = (end - last as f64).min(1.0).min(cell);
                out.push((last, (part / cell) as f32));
            }
            out
        })
        .collect()
}

/// For each result pixel: the first source pixel, and the weights of it and of
/// the next one in 1/2048.
fn linear_weights(from: usize, to: usize, area_centres: bool) -> Vec<(usize, i32, i32)> {
    let scale = from as f64 / to as f64;
    let inverse = to as f64 / from as f64;
    (0..to)
        .map(|d| {
            let (mut s, mut f) = if area_centres {
                let s = (d as f64 * scale).floor();
                let f = (d as f64 + 1.0) - (s + 1.0) * inverse;
                (s, if f <= 0.0 { 0.0 } else { f - f.floor() })
            } else {
                let centre = (d as f64 + 0.5) * scale - 0.5;
                (centre.floor(), centre - centre.floor())
            };
            if s < 0.0 {
                (s, f) = (0.0, 0.0);
            }
            if s >= (from - 1) as f64 {
                (s, f) = ((from - 1) as f64, 0.0);
            }
            let f = f as f32;
            let fixed = |v: f32| (v * 2048.0).round_ties_even() as i32;
            (s as usize, fixed(1.0 - f), fixed(f))
        })
        .collect()
}

/// The labels of the connected regions of `mask` (joined at the sides, not at
/// the corners): 0 is background, and regions count from 1 in the order of
/// their first pixel. Also gives the number of regions.
pub(super) fn regions(mask: &[bool], w: usize) -> (Vec<u32>, usize) {
    let mut labels = vec![0u32; mask.len()];
    let mut count = 0;
    let mut open = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || labels[start] != 0 {
            continue;
        }
        count += 1;
        labels[start] = count;
        open.push(start);
        while let Some(at) = open.pop() {
            let x = at % w;
            let near = [
                (x > 0).then(|| at - 1),
                (x + 1 < w).then_some(at + 1),
                at.checked_sub(w),
                (at + w < mask.len()).then_some(at + w),
            ];
            for next in near.into_iter().flatten() {
                if mask[next] && labels[next] == 0 {
                    labels[next] = count;
                    open.push(next);
                }
            }
        }
    }
    (labels, count as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(w: usize, h: usize) -> Gray {
        Gray {
            w,
            h,
            data: (0..w * h).map(|i| (i * 7 % 251) as u8).collect(),
        }
    }

    #[test]
    fn four_quarter_turns_give_the_same_image() {
        let page = ramp(5, 3);
        let turned = page.turned(1);
        assert_eq!((turned.w, turned.h), (3, 5));
        // The top right pixel goes to the top left.
        assert_eq!(turned.data[0], page.data[4]);
        assert_eq!(turned.turned(3).data, page.data);
        assert_eq!(page.turned(2).turned(2).data, page.data);
    }

    #[test]
    fn a_resize_keeps_a_flat_image_flat() {
        let page = Gray::filled(103, 57, 200);
        for (w, h) in [(40, 20), (103, 20), (200, 120), (51, 90)] {
            for filter in [Filter::Area, Filter::Linear] {
                let out = page.resize(w, h, filter);
                assert_eq!((out.w, out.h, out.data.len()), (w, h, w * h));
                assert!(out.data.iter().all(|v| v.abs_diff(200) <= 1), "{w}x{h}");
            }
        }
    }

    #[test]
    fn a_small_turn_moves_the_right_side_up() {
        // Counter-clockwise as seen: a point right of the centre goes up.
        let mut page = Gray::filled(101, 101, 0);
        for y in 49..52 {
            for x in 88..92 {
                page.data[y * 101 + x] = 255;
            }
        }
        let out = page.rotated(10.0, Border::Zero);
        let brightest = (0..out.data.len()).max_by_key(|&i| out.data[i]);
        assert!(brightest.is_some_and(|i| i / 101 < 46));
    }

    #[test]
    fn regions_join_at_sides_only() {
        let mask = [true, true, false, false, false, true];
        let (labels, count) = regions(&mask, 3);
        assert_eq!(count, 2);
        assert_eq!(labels, [1, 1, 0, 0, 0, 2]);
    }
}

//! Find the lines of text on a page, and the tilt and turn of the page.

use ort::session::Session;

use super::geometry::{Rect, median, sigmoid};
use super::model::{Output, input, run_one};
use super::raster::{Border, Filter, Gray, regions, round_even};
use crate::ConvertError;

/// The detector gives one value for each 2 x 2 input pixels.
const STRIDE: usize = 2;
/// Both sides of the detector input are a multiple of this.
const INPUT_MULTIPLE: usize = 32;
/// The detected core of a line is shorter than the line, at each end, by this
/// part of the line height.
const CORE_SHRINK: f32 = 0.15;
/// Lines lower than this (in input pixels) start a second pass at a larger
/// scale that brings them to `TARGET_HEIGHT`.
const SMALL_LINE: f32 = 9.0;
const TARGET_HEIGHT: f32 = 12.0;
const SECOND_PASS_SIDE: f32 = 2048.0;
/// A page with a longer side than this, whose lines stay too small, is read in
/// overlapping tiles.
const TILED_PAGE_SIDE: usize = 4096;
const TILE_SCALE: f32 = 0.75;
const TILE: usize = 1024;
const TILE_OVERLAP: usize = 128;
const TILE_TEXT: f32 = 0.15;
/// The order model compares all pairs of lines, so its cost grows with the
/// square of this. A dense page has about 100 lines.
const MAX_LINES: usize = 2000;

/// The page as ink (0 paper, 1 ink) at `scale`, on a canvas of `canvas` pixels.
fn ink(page: &Gray, canvas: (usize, usize)) -> Vec<f32> {
    let mut out = vec![0f32; canvas.0 * canvas.1];
    for (y, row) in out.chunks_exact_mut(canvas.0).take(page.h).enumerate() {
        for (o, &v) in row.iter_mut().zip(page.row(y)) {
            *o = 1.0 - f32::from(v) / 255.0;
        }
    }
    out
}

fn scaled(page: &Gray, long_side: usize) -> (Gray, f64) {
    let scale = long_side as f64 / page.w.max(page.h) as f64;
    let side = |n: usize| round_even(n as f64 * scale).max(1) as usize;
    let filter = if scale < 1.0 {
        Filter::Area
    } else {
        Filter::Linear
    };
    (page.resize(side(page.w), side(page.h), filter), scale)
}

/// A detector pass: the lines in input pixels, the scale of the input, and the
/// map of the text.
struct Pass {
    lines: Vec<Rect>,
    scale: f32,
    map: Output<f32>,
}

fn pass(model: &mut Session, page: &Gray, long_side: usize) -> Result<Pass, ConvertError> {
    let (small, scale) = scaled(page, long_side);
    let canvas = (
        small.w.next_multiple_of(INPUT_MULTIPLE),
        small.h.next_multiple_of(INPUT_MULTIPLE),
    );
    let x = input("x", &[1, 1, canvas.1, canvas.0], ink(&small, canvas))?;
    let map = run_one(model, vec![x], "out")?;
    let lines = decode(&map)?;
    if lines.len() > MAX_LINES {
        return Err(ConvertError::LimitExceeded {
            what: format!("a page has more than {MAX_LINES} lines of text"),
        });
    }
    Ok(Pass {
        lines,
        scale: scale as f32,
        map,
    })
}

/// The line boxes from the maps of the detector: the logit that a pixel is in
/// the core of a line, and the distances from there to its top and bottom.
fn decode(map: &Output<f32>) -> Result<Vec<Rect>, ConvertError> {
    let [channels, h, w] = map.sizes()?;
    if channels < 3 || w == 0 || h == 0 {
        return Err(super::model::engine_err("the detector gave no line map"));
    }
    let (core, rest) = map.data.split_at(w * h);
    let mask: Vec<bool> = core.iter().map(|&v| sigmoid(v) > 0.5).collect();
    let (labels, count) = regions(&mask, w);
    struct Sum {
        n: usize,
        top: f64,
        bottom: f64,
        x0: usize,
        x1: usize,
    }
    let mut sums: Vec<Sum> = (0..count)
        .map(|_| Sum {
            n: 0,
            top: 0.0,
            bottom: 0.0,
            x0: usize::MAX,
            x1: 0,
        })
        .collect();
    for (at, &label) in labels.iter().enumerate() {
        let Some(sum) = (label as usize).checked_sub(1).map(|i| &mut sums[i]) else {
            continue;
        };
        let y = ((at / w) as f32 + 0.5) * STRIDE as f32;
        sum.n += 1;
        sum.top += f64::from(y - rest[at]);
        sum.bottom += f64::from(y + rest[w * h + at]);
        sum.x0 = sum.x0.min(at % w);
        sum.x1 = sum.x1.max(at % w + 1);
    }
    Ok(sums
        .iter()
        .filter(|sum| sum.n >= 2)
        .map(|sum| {
            let y0 = (sum.top / sum.n as f64) as f32;
            let y1 = (sum.bottom / sum.n as f64) as f32;
            let shrink = CORE_SHRINK * (y1 - y0).max(1.0);
            Rect {
                x0: (sum.x0 * STRIDE) as f32 - shrink,
                y0,
                x1: (sum.x1 * STRIDE) as f32 + shrink,
                y1,
            }
        })
        .collect())
}

/// The lines of the page, in page pixels.
pub(super) fn lines(
    model: &mut Session,
    page: &Gray,
    long_side: usize,
) -> Result<Vec<Rect>, ConvertError> {
    let mut found = pass(model, page, long_side)?;
    let small = |lines: &[Rect]| {
        let height = median(lines.iter().map(Rect::height));
        (lines.len() >= 8 && height < SMALL_LINE).then_some(height)
    };
    if let Some(height) = small(&found.lines) {
        let side = SECOND_PASS_SIDE.min(long_side as f32 * TARGET_HEIGHT / height.max(1.0));
        let side = side as usize / INPUT_MULTIPLE * INPUT_MULTIPLE;
        if side > long_side {
            found = pass(model, page, side)?;
        }
    }
    if page.w.max(page.h) > TILED_PAGE_SIDE && small(&found.lines).is_some() {
        return tiled(model, page, &found);
    }
    Ok(found
        .lines
        .iter()
        .map(|b| {
            clipped(
                Rect {
                    x0: b.x0 / found.scale,
                    y0: b.y0 / found.scale,
                    x1: b.x1 / found.scale,
                    y1: b.y1 / found.scale,
                },
                page,
            )
        })
        .collect())
}

fn clipped(b: Rect, page: &Gray) -> Rect {
    let (w, h) = (page.w as f32, page.h as f32);
    Rect {
        x0: b.x0.clamp(0.0, w),
        y0: b.y0.clamp(0.0, h),
        x1: b.x1.clamp(0.0, w),
        y1: b.y1.clamp(0.0, h),
    }
}

/// Read a large page, such as a plan, in overlapping tiles. Each tile keeps the
/// lines whose centre is in its core; a line cut by the edge of a core comes
/// back in pieces, which are joined.
fn tiled(model: &mut Session, page: &Gray, whole: &Pass) -> Result<Vec<Rect>, ConvertError> {
    let [_, map_h, map_w] = whole.map.sizes()?;
    let limit = (TILE_TEXT / (1.0 - TILE_TEXT)).ln();
    let text = |x: usize, y: usize| whole.map.data[y * map_w + x] > limit;
    let to_map = |v: f32| v * whole.scale / STRIDE as f32;
    // Two more map pixels on each side, for text at the edge of a tile.
    let has_text = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let from = |v: f32| (to_map(v) as usize).saturating_sub(2);
        let to = |v: f32, n: usize| (to_map(v).ceil() as usize + 3).min(n);
        (from(y0)..to(y1, map_h)).any(|y| (from(x0)..to(x1, map_w)).any(|x| text(x, y)))
    };

    let step = TILE - TILE_OVERLAP;
    let starts = |n: usize| {
        let scaled = (n as f32 * TILE_SCALE).ceil() as usize;
        let end = scaled.saturating_sub(TILE_OVERLAP).max(1);
        (0..end)
            .step_by(step)
            .map(move |at| (at, at + step < scaled.saturating_sub(TILE_OVERLAP)))
    };
    let span = TILE as f32 / TILE_SCALE;
    let margin = TILE_OVERLAP as f32 / 2.0 / TILE_SCALE;

    let mut boxes: Vec<Rect> = Vec::new();
    // For each box: its tile, and if it can continue in the next tile.
    let mut origin: Vec<((usize, usize), bool)> = Vec::new();
    for (ty, more_y) in starts(page.h) {
        for (tx, more_x) in starts(page.w) {
            let (px, py) = (tx as f32 / TILE_SCALE, ty as f32 / TILE_SCALE);
            let (ex, ey) = (
                (px + span).min(page.w as f32),
                (py + span).min(page.h as f32),
            );
            if !has_text(px, py, ex, ey) {
                continue;
            }
            let (left, top) = (px as usize, py as usize);
            let tile = page.crop(left, top, ex.ceil() as usize, ey.ceil() as usize);
            let side = round_even(tile.w.max(tile.h) as f64 * f64::from(TILE_SCALE)) as usize;
            let found = pass(model, &tile, side.max(1))?;
            let edge = |more: bool, at: f32, open: f32| if more { at } else { open };
            let core = Rect {
                x0: edge(tx > 0, px + margin, f32::NEG_INFINITY),
                y0: edge(ty > 0, py + margin, f32::NEG_INFINITY),
                x1: edge(more_x, ex - margin, f32::INFINITY),
                y1: edge(more_y, ey - margin, f32::INFINITY),
            };
            for b in &found.lines {
                let b = Rect {
                    x0: b.x0 / found.scale + px,
                    y0: b.y0 / found.scale + py,
                    x1: b.x1 / found.scale + px,
                    y1: b.y1 / found.scale + py,
                };
                let (cx, cy) = ((b.x0 + b.x1) / 2.0, b.centre_y());
                if cx < core.x0 || cx >= core.x1 || cy < core.y0 || cy >= core.y1 {
                    continue;
                }
                let h = b.height();
                let cut = b.x0 < core.x0 + h
                    || b.x1 > core.x1 - h
                    || b.y0 < core.y0 + h
                    || b.y1 > core.y1 - h;
                boxes.push(b);
                origin.push(((ty, tx), cut));
            }
        }
    }
    let mut gone = vec![false; boxes.len()];
    let cut: Vec<usize> = (0..boxes.len()).filter(|&i| origin[i].1).collect();
    for &a in &cut {
        if gone[a] {
            continue;
        }
        for &b in &cut {
            if b == a || gone[b] || origin[a].0 == origin[b].0 {
                continue;
            }
            let (p, q) = (boxes[a], boxes[b]);
            let height = p.height().min(q.height());
            let shared = p.y1.min(q.y1) - p.y0.max(q.y0);
            let gap = p.x0.max(q.x0) - p.x1.min(q.x1);
            if height > 0.0 && shared > 0.5 * height && gap < height {
                boxes[a] = p.union(q);
                gone[b] = true;
            }
        }
    }
    let lines: Vec<Rect> = boxes
        .iter()
        .zip(&gone)
        .filter(|(_, gone)| !**gone)
        .map(|(b, _)| clipped(*b, page))
        .collect();
    if lines.len() > MAX_LINES {
        return Err(ConvertError::LimitExceeded {
            what: format!("a page has more than {MAX_LINES} lines of text"),
        });
    }
    Ok(lines)
}

const TILT_MAX: f64 = 45.0;
/// A smaller tilt stays.
pub(super) const TILT_MIN: f64 = 0.3;
/// The tilt and the turn are measured on a page of at most this side.
const PREVIEW_SIDE: usize = 1600;
const TILT_SIDE: usize = 800;
const TURN_SIDE: usize = 768;

pub(super) fn preview(page: &Gray) -> Gray {
    if page.w.max(page.h) <= PREVIEW_SIDE {
        page.clone()
    } else {
        scaled(page, PREVIEW_SIDE).0
    }
}

/// How sharply the ink changes from row to row, with the page turned by
/// `degrees`. It is highest when the lines of text are level.
fn sharpness(ink: &Gray, degrees: f64) -> f64 {
    let turned = ink.rotated(degrees, Border::Zero);
    let sums: Vec<f64> = (0..turned.h)
        .map(|y| turned.row(y).iter().map(|&v| f64::from(v)).sum())
        .collect();
    sums.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum()
}

/// The angle in degrees, counter-clockwise, that makes the lines level.
pub(super) fn tilt(preview: &Gray) -> f64 {
    let thumbnail = |side: usize| {
        let scale = side as f64 / preview.w.max(preview.h) as f64;
        let size = |n: usize| round_even(n as f64 * scale).max(1) as usize;
        preview
            .resize(size(preview.w), size(preview.h), Filter::Area)
            .inverted()
    };
    let fine = thumbnail(TILT_SIDE);
    let ink: f64 = fine.data.iter().map(|&v| f64::from(v)).sum();
    if ink / (fine.data.len() as f64) < 0.003 * 255.0 {
        return 0.0;
    }
    let steps = |from: f64, to: f64, step: f64| {
        let n = ((to - from) / step).round() as usize;
        (0..=n).map(move |i| from + i as f64 * step)
    };
    let best = |angles: Vec<f64>, image: &Gray| {
        let mut scored = scores(image, &angles);
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        scored
    };
    let coarse = best(
        steps(-TILT_MAX, TILT_MAX, 2.0).collect(),
        &thumbnail(TILT_SIDE * 3 / 16),
    );
    let mut near: Vec<f64> = coarse
        .iter()
        .take(2)
        .map(|s| s.0)
        .chain([0.0])
        .flat_map(|a| steps(a - 2.0, a + 2.0, 0.5))
        .collect();
    near.sort_by(f64::total_cmp);
    near.dedup();
    let middle = best(near, &fine)[0].0;
    best(steps(middle - 0.5, middle + 0.5, 0.1).collect(), &fine)[0].0
}

/// The sharpness at each angle. The angles do not depend on each other, so
/// they are shared between the processors.
fn scores(image: &Gray, angles: &[f64]) -> Vec<(f64, f64)> {
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let share = angles.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| {
        let running: Vec<_> = angles
            .chunks(share)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|&a| (a, sharpness(image, a)))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|worker| worker.join().unwrap_or_default())
            .collect()
    })
}

/// The probability that the page is turned counter-clockwise by 0, 1, 2 or 3
/// quarter turns, or that it has vertical columns of text.
pub(super) fn turn_probabilities(
    model: &mut Session,
    page: &Gray,
) -> Result<[f32; 5], ConvertError> {
    let scale = TURN_SIDE as f64 / page.w.max(page.h) as f64;
    let size = |n: usize| round_even(n as f64 * scale).max(1) as usize;
    let small = page.resize(size(page.w), size(page.h), Filter::Area);
    let x = input(
        "x",
        &[1, 1, TURN_SIDE, TURN_SIDE],
        ink(&small, (TURN_SIDE, TURN_SIDE)),
    )?;
    let p = run_one(model, vec![x], "p")?;
    p.data
        .try_into()
        .map_err(|_| super::model::engine_err("the orientation model gave an unexpected output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dark bars on white paper, like lines of text.
    fn striped() -> Gray {
        let mut page = Gray::filled(600, 800, 255);
        for y in (100..700).step_by(24) {
            for x in 80..520 {
                for row in y..y + 9 {
                    if x % 11 < 8 {
                        page.data[row * 600 + x] = 0;
                    }
                }
            }
        }
        page
    }

    #[test]
    fn tilt_is_found_and_undone() {
        let page = striped();
        assert!(tilt(&page).abs() < 0.15);
        for degrees in [-3.0, -1.0, 0.6, 2.0, 12.0] {
            let tilted = page.rotated(degrees, Border::Replicate);
            let found = tilt(&tilted);
            assert!((found + degrees).abs() < 0.25, "{degrees}: {found}");
        }
    }

    #[test]
    fn a_blank_page_has_no_tilt() {
        assert_eq!(tilt(&Gray::filled(400, 500, 255)), 0.0);
    }

    #[test]
    fn a_line_box_comes_from_its_core_and_distances() -> Result<(), ConvertError> {
        // One core of 10 x 2 map pixels at (4, 6), 5 px from the top and 7 px
        // from the bottom of the line.
        let (w, h) = (32, 16);
        let mut data = vec![-9.0f32; w * h];
        for y in 6..8 {
            for x in 4..14 {
                data[y * w + x] = 9.0;
            }
        }
        data.extend(vec![5.0; w * h]);
        data.extend(vec![7.0; w * h]);
        let lines = decode(&Output {
            shape: vec![1, 3, h, w],
            data,
        })?;
        assert_eq!(lines.len(), 1);
        assert!((lines[0].y0 - 9.0).abs() < 0.01 && (lines[0].y1 - 21.0).abs() < 0.01);
        assert!(lines[0].x0 < 8.0 && lines[0].x1 > 28.0);
        Ok(())
    }
}

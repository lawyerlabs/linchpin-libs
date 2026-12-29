//! Find blocks that the order model calls a table by mistake. A small logistic
//! model (`table_verify.json`) looks at the block and at the table built from
//! it.

use std::collections::HashMap;

use serde_json::Value;

use super::Label;
use super::geometry::{Rect, hull, median};
use super::model::engine_err;
use super::order::Group;
use super::raster::Gray;
use super::table::Table;
use super::text::{Line, quantile};
use crate::ConvertError;

pub(super) struct Verifier {
    names: Vec<String>,
    mean: Vec<f64>,
    scale: Vec<f64>,
    weights: Vec<f64>,
    bias: f64,
    threshold: f64,
}

impl Verifier {
    pub fn load(json: &[u8]) -> Result<Self, ConvertError> {
        let json: Value = serde_json::from_slice(json).map_err(engine_err)?;
        let bad = || engine_err("table_verify.json does not have the expected fields");
        let list = |key: &str| -> Result<Vec<f64>, ConvertError> {
            json[key]
                .as_array()
                .and_then(|a| a.iter().map(Value::as_f64).collect())
                .ok_or_else(bad)
        };
        let names: Vec<String> = json["features"]
            .as_array()
            .and_then(|a| a.iter().map(|v| v.as_str().map(str::to_owned)).collect())
            .ok_or_else(bad)?;
        let out = Self {
            mean: list("mean")?,
            scale: list("scale")?,
            weights: list("weights")?,
            bias: json["bias"].as_f64().ok_or_else(bad)?,
            threshold: json["threshold"].as_f64().ok_or_else(bad)?,
            names,
        };
        let n = out.names.len();
        if [out.mean.len(), out.scale.len(), out.weights.len()] != [n; 3] {
            return Err(bad());
        }
        Ok(out)
    }

    /// Is this block of lines not a table?
    pub fn is_false(&self, features: &HashMap<String, f64>) -> Result<bool, ConvertError> {
        let mut sum = self.bias;
        for (i, name) in self.names.iter().enumerate() {
            let value = features
                .get(name)
                .copied()
                .ok_or_else(|| engine_err(format!("the table check needs {name}")))?;
            let value = if value.is_finite() { value } else { 0.0 };
            sum += (value - self.mean[i]) / self.scale[i] * self.weights[i];
        }
        Ok(1.0 / (1.0 + (-sum.clamp(-50.0, 50.0)).exp()) >= self.threshold)
    }
}

fn mean(values: impl IntoIterator<Item = f64>) -> f64 {
    let (n, sum) = values
        .into_iter()
        .fold((0u32, 0.0), |(n, sum), v| (n + 1, sum + v));
    if n == 0 { 0.0 } else { sum / f64::from(n) }
}

fn deviation(values: &[f64]) -> f64 {
    let middle = mean(values.iter().copied());
    mean(values.iter().map(|v| (v - middle).powi(2))).sqrt()
}

fn is_number(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_whitespace() || c.is_ascii_digit() || "$€£¥%()+-–.,:/".contains(c))
}

/// The number of mathematical signs and commands in the text.
fn count_math(text: &str) -> usize {
    let signs = text
        .chars()
        .filter(|&c| "$=+×÷±∑∫√∞≤≥≠≈^_{}".contains(c))
        .count();
    let commands = text
        .split('\\')
        .skip(1)
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic()))
        .count();
    signs + commands
}

/// The features of a block. `modelled`: the table models built `table`.
pub(super) fn features(
    page: &Gray,
    lines: &[Line],
    block: &Group,
    table: Option<&Table>,
    modelled: bool,
    tables_on_page: usize,
) -> HashMap<String, f64> {
    let all: Vec<Rect> = lines.iter().map(|l| l.bbox).collect();
    let boxes: Vec<Rect> = block.lines.iter().map(|&i| all[i]).collect();
    let extent = hull(&all, &block.lines);
    let flag = |v: bool| f64::from(u8::from(v));
    let share = |n: usize, of: usize| n as f64 / of.max(1) as f64;

    // A wide cell counts as one cell with text and empty cells after it.
    let rows: Vec<Vec<&str>> = table
        .map(|t| {
            t.rows
                .iter()
                .map(|row| {
                    row.iter()
                        .flat_map(|c| {
                            std::iter::once(c.text.trim())
                                .chain(std::iter::repeat_n("", c.columns.saturating_sub(1)))
                        })
                        .collect()
                })
                .collect()
        })
        .unwrap_or_default();
    let widths: Vec<usize> = rows.iter().map(Vec::len).collect();
    let widest = widths.iter().copied().max().unwrap_or(0);
    let cells: usize = widths.iter().sum();
    let full: Vec<&str> = rows
        .iter()
        .flatten()
        .copied()
        .filter(|c| !c.is_empty())
        .collect();
    let key_value = |row: &&Vec<&str>| {
        matches!(row[..], [key, value] if !key.is_empty() && !value.is_empty()
            && (key.ends_with(':') || (key.chars().count() <= 40 && !is_number(key))))
    };
    let pairs = if widest == 2 {
        share(rows.iter().filter(key_value).count(), rows.len())
    } else {
        0.0
    };

    let texts: Vec<&str> = block.lines.iter().map(|&i| lines[i].text.trim()).collect();
    let words: usize = texts.iter().map(|t| t.split_whitespace().count()).sum();
    let math: usize = texts.iter().map(|t| count_math(t)).sum();
    let formula = |t: &&&str| {
        t.strip_prefix('$')
            .and_then(|t| t.strip_suffix('$'))
            .is_some_and(|t| !t.is_empty() && !t.contains('$'))
    };
    let heights: Vec<f64> = boxes.iter().map(|b| f64::from(b.height())).collect();
    let page_height = f64::from(median(all.iter().map(Rect::height)));
    let height = f64::from(median(boxes.iter().map(Rect::height)));
    let (w, h) = (page.w as f64, page.h as f64);
    let (rule_h, rule_v) = rules(page, &extent);

    let mut out: HashMap<String, f64> = [
        ("lines", (texts.len() as f64).ln_1p()),
        ("rows", (rows.len() as f64).ln_1p()),
        (
            "cols",
            f64::from(median(widths.iter().map(|&n| n as f32))).ln_1p(),
        ),
        ("maxcols", (widest as f64).ln_1p()),
        ("cells", (cells as f64).ln_1p()),
        ("rows_le3", flag(rows.len() <= 3)),
        ("cols_2", flag(widest == 2)),
        ("fill", share(full.len(), rows.len() * widest)),
        (
            "words_cell",
            mean(full.iter().map(|c| c.split_whitespace().count() as f64)).ln_1p(),
        ),
        (
            "num_cells",
            share(full.iter().filter(|c| is_number(c)).count(), full.len()),
        ),
        ("kv2", pairs),
        ("math_tok", share(math, words)),
        (
            "whole_math",
            share(texts.iter().filter(formula).count(), texts.len()),
        ),
        (
            "sent_end",
            share(
                texts
                    .iter()
                    .filter(|t| t.ends_with(['.', '!', '?']))
                    .count(),
                texts.len(),
            ),
        ),
        (
            "chars_line",
            mean(texts.iter().map(|t| t.chars().count() as f64)).ln_1p(),
        ),
        (
            "lh_cv",
            deviation(&heights) / mean(heights.iter().copied()).max(1e-6),
        ),
        (
            "lh_rel",
            height / if page_height == 0.0 { 1.0 } else { page_height },
        ),
        (
            "area",
            f64::from(extent.width() * extent.height()) / (w * h).max(1.0),
        ),
        ("width", f64::from(extent.width()) / w.max(1.0)),
        ("tables_page", (tables_on_page as f64).ln_1p()),
        ("rule_h", rule_h),
        ("rule_v", rule_v),
        // The table heads of the order model are not used.
        ("heads_ok", 0.0),
        ("tsr", flag(modelled)),
    ]
    .map(|(name, value)| (name.to_owned(), value))
    .into();

    let top = block.scores.iter().copied().fold(f32::MIN, f32::max);
    let shares: Vec<f64> = block
        .scores
        .iter()
        .map(|&v| f64::from(v - top).exp())
        .collect();
    let total: f64 = shares.iter().sum();
    out.extend(
        shares
            .iter()
            .enumerate()
            .map(|(k, v)| (format!("cls_{k}"), v / total)),
    );
    out.extend(
        alignment(&boxes)
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value)),
    );
    out
}

/// How the lines of a block line up in rows and at their edges.
fn alignment(boxes: &[Rect]) -> [(&'static str, f64); 9] {
    let n = boxes.len();
    let height = match median(boxes.iter().map(Rect::height)) {
        0.0 => 1.0,
        h => h,
    };
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| boxes[a].centre_y().total_cmp(&boxes[b].centre_y()));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in order {
        let near = rows.last().is_some_and(|row| {
            let middle = mean(row.iter().map(|&j| f64::from(boxes[j].centre_y())));
            (f64::from(boxes[i].centre_y()) - middle).abs() < 0.5 * f64::from(height)
        });
        match rows.last_mut() {
            Some(row) if near => row.push(i),
            _ => rows.push(vec![i]),
        }
    }
    let mut gaps: Vec<f64> = Vec::new();
    for row in &mut rows {
        row.sort_by(|&a, &b| boxes[a].x0.total_cmp(&boxes[b].x0));
        gaps.extend(
            row.windows(2)
                .map(|w| f64::from((boxes[w[1]].x0 - boxes[w[0]].x1) / height)),
        );
    }
    let edges = |side: fn(&Rect) -> f32| {
        let mut values: Vec<f32> = boxes.iter().map(side).collect();
        values.sort_by(f32::total_cmp);
        let steps = values
            .windows(2)
            .filter(|w| w[1] - w[0] > 0.5 * height)
            .count();
        (1 + steps) as f64 / n.max(1) as f64
    };
    let widths: Vec<f64> = boxes.iter().map(|b| f64::from(b.width())).collect();
    let x0 = boxes.iter().map(|b| b.x0).fold(f32::INFINITY, f32::min);
    let x1 = boxes.iter().map(|b| b.x1).fold(f32::NEG_INFINITY, f32::max);
    let wide = f64::from(x1 - x0) * 0.6;
    let count = rows.len().max(1) as f64;
    [
        ("g_rows", (rows.len() as f64).ln_1p()),
        ("g_lines_row", n as f64 / count),
        (
            "g_multi_rows",
            rows.iter().filter(|r| r.len() >= 2).count() as f64 / count,
        ),
        (
            "g_gap",
            f64::from(median(gaps.iter().map(|&g| g as f32)))
                .max(0.0)
                .ln_1p(),
        ),
        (
            "g_gap_cv",
            if gaps.len() > 1 {
                deviation(&gaps) / mean(gaps.iter().map(|g| g.abs())).max(1e-6)
            } else {
                0.0
            },
        ),
        ("g_left_edges", edges(|b| b.x0)),
        ("g_right_edges", edges(|b| b.x1)),
        (
            "g_width_cv",
            deviation(&widths) / mean(widths.iter().copied()).max(1e-6),
        ),
        (
            "g_wide_lines",
            mean(widths.iter().map(|&w| f64::from(u8::from(w > wide)))),
        ),
    ]
}

/// The share of the rows and of the columns of the block that hold a long dark
/// stroke.
fn rules(page: &Gray, b: &Rect) -> (f64, f64) {
    let from = |v: f32| (v - 4.0).max(0.0) as usize;
    let to = |v: f32, n: usize| ((v + 4.0).max(0.0) as usize).min(n);
    let (x0, y0) = (from(b.x0), from(b.y0));
    let (x1, y1) = (to(b.x1, page.w), to(b.y1, page.h));
    if x1 < x0 + 4 || y1 < y0 + 4 {
        return (0.0, 0.0);
    }
    let crop = page.crop(x0, y0, x1, y1);
    let mut counts = [0usize; 256];
    for &v in &crop.data {
        counts[usize::from(v)] += 1;
    }
    let middle = quantile(&counts, crop.data.len(), 0.5) as i64;
    let limit = (middle - 30).clamp(0, 160);
    let dark = |x: usize, y: usize| i64::from(crop.data[y * crop.w + x]) < limit;
    let across = (0..crop.h)
        .filter(|&y| has_stroke(crop.w, |x| dark(x, y)))
        .count();
    let down = (0..crop.w)
        .filter(|&x| has_stroke(crop.h, |y| dark(x, y)))
        .count();
    (across as f64 / crop.h as f64, down as f64 / crop.w as f64)
}

/// Is there a dark run of a third of the length? A run at an end needs only
/// half of that, because the paper continues outside the crop.
fn has_stroke(n: usize, dark: impl Fn(usize) -> bool) -> bool {
    let length = (n / 3).max(8);
    let before = length / 2;
    let after = length - 1 - before;
    let mut run = 0;
    let mut start = 0;
    for i in 0..n {
        if dark(i) {
            run += 1;
            if run == i + 1 {
                start = run;
            }
            if run >= length {
                return true;
            }
        } else {
            run = 0;
        }
    }
    start == n || start > after || run > before
}

/// The best label of a block that is not a table.
pub(super) fn second_label(block: &Group) -> Label {
    let mut best = (Label::Text, f32::NEG_INFINITY);
    for (label, &score) in Label::ALL.into_iter().zip(&block.scores) {
        if label != Label::Table && score > best.1 {
            best = (label, score);
        }
    }
    best.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_are_long_dark_runs() {
        // The needed length is 10; at an end, 5 or 6 are enough.
        let run = |from: usize, to: usize| has_stroke(30, |i| (from..to).contains(&i));
        assert!(run(10, 20) && !run(10, 19));
        assert!(run(0, 5) && !run(0, 4));
        assert!(run(24, 30) && !run(25, 30));
        assert!(!run(0, 0));
    }

    #[test]
    fn numbers_and_signs_are_counted() {
        assert!(is_number("$1,200.50") && is_number("(12%)"));
        assert!(!is_number("") && !is_number("12 days"));
        assert_eq!(count_math("$5 + \\pi = x"), 4);
    }

    #[test]
    fn a_file_without_the_fields_is_refused() {
        assert!(Verifier::load(b"{}").is_err());
        assert!(Verifier::load(b"not json").is_err());
    }
}

//! The lines of a page before and after the order model: cut joined lines,
//! find the reading order, and put lines into blocks.

use ort::session::Session;
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use super::Label;
use super::geometry::{Matrix, Rect, argmax, cluster, median};
use super::model::{engine_err, input, output};
use super::raster::{Filter, Gray, round_even};
use super::text::{Line, Token, Vocabulary, is_digit, is_letter};
use crate::ConvertError;

/// A line is cut at a gap between characters that is wider than this, in line
/// heights.
const COLUMN_GAP: f32 = 3.0;
/// Inside a table, a line is cut into cells at a smaller gap.
const CELL_GAP: f32 = 1.8;
/// A line is also cut at a gap of this size where at least `GUTTER_EDGES`
/// other lines start or end.
const GUTTER_GAP: f32 = 1.6;
const GUTTER_EDGES: usize = 3;
/// From the centre of a character to its edge, in line heights.
pub(super) const HALF_CHARACTER: f32 = 0.35;
/// The largest gap between a list marker and its text, in line heights.
const MARKER_GAP: f32 = 2.5;

/// Cut `line` at every gap wider than `gap` line heights and at the positions
/// `at`.
fn cut(vocabulary: &Vocabulary, line: &Line, gap: f32, at: &[f32]) -> Vec<Line> {
    let b = line.bbox;
    let h = b.height().max(1.0);
    let mut parts: Vec<Vec<Token>> = vec![Vec::new()];
    let mut previous: Option<f32> = None;
    for &token in &line.tokens {
        if !vocabulary.is_space(&token) {
            let wide = previous
                .is_some_and(|p| token.x - p > gap * h || at.iter().any(|&c| p < c && c < token.x));
            if wide {
                parts.push(Vec::new());
            }
            previous = Some(token.x);
        }
        if let Some(part) = parts.last_mut() {
            part.push(token);
        }
    }
    if parts.len() == 1 {
        return vec![line.clone()];
    }
    parts
        .into_iter()
        .filter_map(|tokens| {
            let text = vocabulary.text(&tokens).trim().to_owned();
            let (x0, x1) = extent(vocabulary, &tokens)?;
            (!text.is_empty()).then(|| Line {
                bbox: Rect {
                    x0: b.x0.max(x0 - HALF_CHARACTER * h),
                    x1: b.x1.min(x1 + HALF_CHARACTER * h),
                    ..b
                },
                text,
                confidence: line.confidence,
                tokens,
            })
        })
        .collect()
}

/// The first and the last position of the characters that are not spaces.
fn extent(vocabulary: &Vocabulary, tokens: &[Token]) -> Option<(f32, f32)> {
    tokens
        .iter()
        .filter(|t| !vocabulary.is_space(t))
        .fold(None, |all, t| {
            let (low, high) = all.unwrap_or((t.x, t.x));
            Some((low.min(t.x), high.max(t.x)))
        })
}

/// The cells of a line of a table.
pub(super) fn cells(vocabulary: &Vocabulary, line: &Line) -> Vec<Line> {
    cut(vocabulary, line, CELL_GAP, &[])
}

/// Cut the lines that the detector joined across columns, drop dotted rules,
/// and join each list marker to its text.
pub(super) fn tidy(vocabulary: &Vocabulary, lines: &[Line]) -> Vec<Line> {
    let mut out = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        out.extend(cut(
            vocabulary,
            line,
            COLUMN_GAP,
            &gutters(vocabulary, lines, i),
        ));
    }
    out.retain(|line| !is_leader(line));
    join_markers(vocabulary, out)
}

/// The gaps of line `i` that lie on the gutter between two columns.
fn gutters(vocabulary: &Vocabulary, lines: &[Line], i: usize) -> Vec<f32> {
    let h = lines[i].bbox.height().max(1.0);
    let xs: Vec<f32> = lines[i]
        .tokens
        .iter()
        .filter(|t| !vocabulary.is_space(t))
        .map(|t| t.x)
        .collect();
    xs.windows(2)
        .filter(|gap| gap[1] - gap[0] > GUTTER_GAP * h)
        .filter(|gap| {
            let left = gap[0] + HALF_CHARACTER * h;
            let right = gap[1] - HALF_CHARACTER * h;
            let edges = lines.iter().enumerate().filter(|(j, other)| {
                *j != i
                    && ((other.bbox.x1 - left).abs() < 0.5 * h
                        || (other.bbox.x0 - right).abs() < 0.5 * h)
            });
            edges.count() >= GUTTER_EDGES
        })
        .map(|gap| (gap[0] + gap[1]) / 2.0)
        .collect()
}

/// A line of leader characters only, such as the dots of a form. A short dash
/// alone stays, because it can be an empty table cell.
fn is_leader(line: &Line) -> bool {
    let is_dash = |c: char| matches!(c, '-' | '–' | '—');
    let core: Vec<char> = line.text.chars().filter(|&c| c != ' ').collect();
    !core.is_empty()
        && core
            .iter()
            .all(|&c| is_dash(c) || matches!(c, '.' | '·' | '…' | '‥' | '_' | '='))
        && (core.len() >= 3
            || line.bbox.width() >= 3.0 * line.bbox.height()
            || !core.iter().any(|&c| is_dash(c)))
}

/// A bullet, "1.", "12)", "a.", "(3)" or "(iv)", alone.
fn is_marker(text: &str) -> bool {
    const BULLETS: &str = "•◦▪▫●○■□‣⁃∙*";
    let mut chars = text.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return BULLETS.contains(c);
    }
    let number = |s: &str| (1..=3).contains(&s.chars().count()) && s.chars().all(is_digit);
    let letter = |s: &str| s.len() == 1 && s.bytes().all(|b| b.is_ascii_alphabetic());
    let roman = |s: &str| (1..=5).contains(&s.len()) && s.chars().all(|c| "ivxlcIVXLC".contains(c));
    if let Some(inner) = text.strip_prefix('(') {
        return inner
            .strip_suffix(')')
            .is_some_and(|s| number(s) || letter(s) || roman(s));
    }
    text.strip_suffix(['.', ')'])
        .is_some_and(|s| number(s) || letter(s))
}

fn join_markers(vocabulary: &Vocabulary, mut lines: Vec<Line>) -> Vec<Line> {
    let mut gone = vec![false; lines.len()];
    for i in 0..lines.len() {
        let marker = lines[i].text.trim().to_owned();
        if !is_marker(&marker) {
            continue;
        }
        let a = lines[i].bbox;
        let mut best: Option<(usize, f32)> = None;
        for (j, other) in lines.iter().enumerate() {
            if j == i || gone[j] || other.text.trim().is_empty() {
                continue;
            }
            let b = other.bbox;
            let shared = a.y1.min(b.y1) - a.y0.max(b.y0);
            let gap = b.x0 - a.x1;
            if shared >= 0.5 * a.height().min(b.height())
                && gap >= -0.3 * a.height()
                && gap <= MARKER_GAP * a.height().max(b.height())
                && best.is_none_or(|(_, g)| gap < g)
            {
                best = Some((j, gap));
            }
        }
        let Some((j, _)) = best else { continue };
        let mut tokens = std::mem::take(&mut lines[i].tokens);
        let item = &mut lines[j];
        if !tokens.is_empty() && !item.tokens.is_empty() {
            tokens.push(Token {
                id: vocabulary.space(),
                x: (a.x1 + item.bbox.x0) / 2.0,
            });
            tokens.append(&mut item.tokens);
            item.tokens = tokens;
        }
        item.text = format!("{marker} {}", item.text.trim());
        item.bbox = item.bbox.union(a);
        gone[i] = true;
    }
    lines
        .into_iter()
        .zip(gone)
        .filter(|(_, gone)| !gone)
        .map(|(line, _)| line)
        .collect()
}

/// A block of lines, in reading order.
#[derive(Clone)]
pub(super) struct Group {
    pub label: Label,
    pub lines: Vec<usize>,
    /// The logit of each [`Label`], summed over the lines.
    pub scores: Vec<f32>,
}

/// Rows from top to bottom, and each row from left to right.
fn row_by_row(boxes: &[Rect], ids: &[usize]) -> Vec<usize> {
    let half = f64::from(median(ids.iter().map(|&i| boxes[i].height())) * 0.5).max(1e-3);
    let mut out = ids.to_vec();
    out.sort_by(|&a, &b| {
        let row = |i: usize| round_even(f64::from(boxes[i].centre_y()) / half);
        row(a)
            .cmp(&row(b))
            .then(boxes[a].x0.total_cmp(&boxes[b].x0))
    });
    out
}

/// Cut at the widest white gap, across or down, again and again.
fn by_gaps(boxes: &[Rect], ids: &[usize]) -> Vec<usize> {
    let widest = |low: fn(&Rect) -> f32, high: fn(&Rect) -> f32| {
        let mut sorted = ids.to_vec();
        sorted.sort_by(|&a, &b| low(&boxes[a]).total_cmp(&low(&boxes[b])));
        let mut best = (0.0, 0);
        let mut end = f32::NEG_INFINITY;
        for (k, &i) in sorted.iter().enumerate() {
            let gap = low(&boxes[i]) - end;
            if k > 0 && gap > best.0 {
                best = (gap, k);
            }
            end = end.max(high(&boxes[i]));
        }
        (best.0, best.1, sorted)
    };
    if ids.len() <= 1 {
        return ids.to_vec();
    }
    let rows = widest(|b| b.y0, |b| b.y1);
    let columns = widest(|b| b.x0, |b| b.x1);
    let (_, at, sorted) = if rows.0 >= columns.0 { rows } else { columns };
    if at == 0 {
        return row_by_row(boxes, ids);
    }
    let mut out = by_gaps(boxes, &sorted[..at]);
    out.extend(by_gaps(boxes, &sorted[at..]));
    out
}

/// The features of each line that the order model expects.
fn features(page: &Gray, lines: &[Line]) -> Vec<f32> {
    let (w, h) = (page.w as f32, page.h as f32);
    let middle = median(lines.iter().map(|l| l.bbox.height().max(1e-3)));
    let mut out = Vec::with_capacity(lines.len() * 16);
    for line in lines {
        let b = line.bbox;
        let (bw, bh) = (b.width().max(1e-3), b.height().max(1e-3));
        out.extend([
            b.x0 / w,
            b.y0 / h,
            b.x1 / w,
            b.y1 / h,
            (b.x0 + b.x1) / (2.0 * w),
            (b.y0 + b.y1) / (2.0 * h),
            bw / w,
            (bh / middle).ln(),
            (bw / bh).ln() / 4.0,
            middle / h * 20.0,
        ]);
        let text: Vec<char> = line.text.trim().chars().collect();
        let (Some(&first), Some(&last)) = (text.first(), text.last()) else {
            out.extend([0.0; 6]);
            continue;
        };
        let start: String = text.iter().take(3).collect();
        let start = start.trim_end_matches(['.', ')']);
        let numbered = text.len() > 3 && !start.is_empty() && start.chars().all(is_digit);
        let n = text.len() as f32;
        let flag = |v: bool| f32::from(u8::from(v));
        out.extend([
            n.ln_1p() / 5.0,
            text.iter().filter(|&&c| is_digit(c)).count() as f32 / n,
            flag("•-–▪◦*·→".contains(first) || numbered),
            flag(last == '-'),
            flag(".!?:;".contains(last)),
            flag(first.is_uppercase()),
        ]);
    }
    out
}

const THUMB_W: usize = 48;
const THUMB_H: usize = 12;

/// A small ink image of each line.
fn thumbnails(page: &Gray, lines: &[Line]) -> Vec<f32> {
    let mut out = vec![0f32; lines.len() * THUMB_W * THUMB_H];
    for (line, target) in lines
        .iter()
        .zip(out.as_chunks_mut::<{ THUMB_W * THUMB_H }>().0)
    {
        let b = line.bbox;
        let margin = 0.25 * b.height().max(2.0);
        let y0 = (b.y0 - margin).max(0.0) as usize;
        let y1 = ((b.y1 + margin).max(0.0) as usize).min(page.h);
        let x0 = b.x0.max(0.0) as usize;
        let x1 = (b.x1.max(0.0) as usize).min(page.w);
        if y1 < y0 + 2 || x1 <= x0 {
            continue;
        }
        let crop = page.crop(x0, y0, x1, y1);
        let width = round_even((crop.w * THUMB_H) as f64 / crop.h as f64);
        let small = crop.resize(
            width.clamp(1, THUMB_W as i64) as usize,
            THUMB_H,
            Filter::Linear,
        );
        for (row, y) in target.as_chunks_mut::<THUMB_W>().0.iter_mut().zip(0..) {
            for (o, &v) in row.iter_mut().zip(small.row(y)) {
                *o = (255.0 - f32::from(v)) / 255.0;
            }
        }
    }
    out
}

/// The blocks of the page in reading order.
pub(super) fn blocks(
    model: &mut Session,
    page: &Gray,
    lines: &[Line],
) -> Result<Vec<Group>, ConvertError> {
    let n = lines.len();
    if n < 2 {
        // The model compares lines, so it needs two of them.
        return Ok((0..n)
            .map(|i| Group {
                label: Label::Text,
                lines: vec![i],
                scores: vec![0.0; Label::ALL.len()],
            })
            .collect());
    }
    let outputs = model
        .run(vec![
            input("feats", &[1, n, 16], features(page, lines))?,
            input("mask", &[1, n], vec![true; n])?,
            input(
                "thumbs",
                &[1, n, 1, THUMB_H, THUMB_W],
                thumbnails(page, lines),
            )?,
            input("has_img", &[1, n], vec![1f32; n])?,
        ])
        .map_err(engine_err)?;
    let matrix = |name: &str, columns: usize| {
        let data = output::<f32>(&outputs, name)?.data;
        if data.len() != n * columns {
            return Err(engine_err("the order model gave an unexpected output"));
        }
        Ok(Matrix { columns, data })
    };
    let before = matrix("a", n)?;
    let labels = matrix("cls", Label::ALL.len())?;
    let same = matrix("same", n)?;
    let boxes: Vec<Rect> = lines.iter().map(|l| l.bbox).collect();

    let inner: Vec<Vec<usize>> = cluster(&same)
        .iter()
        .map(|ids| match label_of(&labels, ids).0 {
            Label::Table | Label::Form | Label::TableOfContents => row_by_row(&boxes, ids),
            _ => by_gaps(&boxes, ids),
        })
        .collect();
    let sorted: Vec<usize> = sorted_blocks(&before, &inner)
        .into_iter()
        .flat_map(|k| inner[k].iter().copied())
        .collect();
    let order = down_each_column(&boxes, &sorted);

    // Lines that follow each other make one block if the model says "same".
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for i in order {
        match runs.last_mut() {
            Some(run) if run.last().is_some_and(|&last| same.at(last, i) > 0.0) => run.push(i),
            _ => runs.push(vec![i]),
        }
    }
    Ok(runs
        .into_iter()
        .map(|lines| {
            let (label, scores) = label_of(&labels, &lines);
            Group {
                label,
                lines,
                scores,
            }
        })
        .collect())
}

fn label_of(labels: &Matrix, ids: &[usize]) -> (Label, Vec<f32>) {
    let scores: Vec<f32> = (0..labels.columns)
        .map(|c| ids.iter().map(|&i| labels.at(i, c)).sum())
        .collect();
    (Label::ALL[argmax(scores.iter().copied())], scores)
}

/// The order of the blocks: rank them by the mean "before" logit, then move
/// one block at a time to its best place.
fn sorted_blocks(before: &Matrix, blocks: &[Vec<usize>]) -> Vec<usize> {
    let m = blocks.len();
    // The log probability that block p comes before block q.
    let mut first = vec![0f64; m * m];
    for p in 0..m {
        for q in p + 1..m {
            let sum: f64 = blocks[p]
                .iter()
                .flat_map(|&i| blocks[q].iter().map(move |&j| f64::from(before.at(i, j))))
                .sum();
            let mean = sum / (blocks[p].len() * blocks[q].len()) as f64;
            first[p * m + q] = -(-mean).exp().ln_1p();
            first[q * m + p] = -mean.exp().ln_1p();
        }
    }
    // For a large value, exp overflows; the logarithm is then the value.
    for v in &mut first {
        *v = v.max(-700.0);
    }
    let rank = |p: usize| -> f64 {
        (0..m)
            .map(|q| first[p * m + q] - first[q * m + p])
            .sum::<f64>()
    };
    let mut order: Vec<usize> = (0..m).collect();
    order.sort_by(|&a, &b| rank(b).total_cmp(&rank(a)));
    for _ in 0..4 {
        let mut improved = false;
        for x in order.clone() {
            let Some(current) = order.iter().position(|&v| v == x) else {
                continue;
            };
            let mut rest = order.clone();
            rest.remove(current);
            let mut gain: f64 = rest.iter().map(|&v| first[x * m + v]).sum();
            let mut gains = vec![gain];
            for &v in &rest {
                gain += first[v * m + x] - first[x * m + v];
                gains.push(gain);
            }
            let best = gains
                .iter()
                .enumerate()
                .fold(0, |best, (k, &g)| if g > gains[best] { k } else { best });
            if gains[best] > gains[current] + 1e-6 {
                rest.insert(best, x);
                order = rest;
                improved = true;
            }
        }
        if !improved {
            break;
        }
    }
    order
}

/// Is line `a` above line `b` in the same column? The centres make this an
/// order, so a chain of lines never comes back to its start.
fn is_above(a: &Rect, b: &Rect) -> bool {
    let shared_x = a.x1.min(b.x1) - a.x0.max(b.x0);
    let shared_y = a.y1.min(b.y1) - a.y0.max(b.y0);
    a.centre_y() < b.centre_y()
        && shared_x > 0.5 * a.width().min(b.width())
        && shared_y < 0.3 * a.height().min(b.height())
}

/// Change `order` only where it puts a line before one that is above it in the
/// same column. The order model can put a numbered paragraph in a block of its
/// own inside the block of its neighbours, even on a clean page with one
/// column. The paragraph then comes before the paragraphs above it.
fn down_each_column(boxes: &[Rect], order: &[usize]) -> Vec<usize> {
    let mut waits: Vec<usize> = order
        .iter()
        .map(|&b| {
            order
                .iter()
                .filter(|&&a| is_above(&boxes[a], &boxes[b]))
                .count()
        })
        .collect();
    let mut placed = vec![false; order.len()];
    let mut out = Vec::with_capacity(order.len());
    while let Some(next) = (0..order.len()).find(|&k| !placed[k] && waits[k] == 0) {
        placed[next] = true;
        out.push(order[next]);
        for (k, wait) in waits.iter_mut().enumerate() {
            if is_above(&boxes[order[next]], &boxes[order[k]]) {
                *wait -= 1;
            }
        }
    }
    out
}

/// Join the lines of a paragraph. A word that a hyphen splits at the end of a
/// line becomes one word.
pub(super) fn paragraph<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for line in lines {
        let line = line.trim();
        let Some(first) = line.chars().next() else {
            continue;
        };
        let split = out
            .strip_suffix('-')
            .is_some_and(|word| word.chars().next_back().is_some_and(is_letter));
        if split && is_letter(first) && first.is_lowercase() {
            out.pop();
        } else if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(line);
    }
    out
}

/// Does the line start with a list marker?
pub(super) fn starts_item(text: &str) -> bool {
    let text = text.trim_start();
    let after = |rest: &str| rest.chars().next().is_none_or(char::is_whitespace);
    let mut chars = text.chars();
    if chars.next().is_some_and(|c| "•-–▪◦*·→".contains(c)) && after(chars.as_str()) {
        return true;
    }
    let inner = text.strip_prefix('(').unwrap_or(text);
    inner.find(['.', ')']).is_some_and(|end| {
        let (marker, rest) = (&inner[..end], &inner[end + 1..]);
        let number = (1..=3).contains(&marker.len()) && marker.bytes().all(|b| b.is_ascii_digit());
        let letter = marker.len() == 1 && marker.bytes().all(|b| b.is_ascii_alphabetic());
        (number || letter) && after(rest)
    })
}

pub(super) fn is_punctuation(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Punctuation
}

pub(super) fn is_symbol(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Symbol
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x0: f32, y0: f32, x1: f32) -> Rect {
        Rect {
            x0,
            y0,
            x1,
            y1: y0 + 10.0,
        }
    }

    fn vocabulary() -> Result<Vocabulary, ConvertError> {
        Vocabulary::new([" ", "a", "1", "."].map(str::to_owned).to_vec())
    }

    fn line(vocabulary: &Vocabulary, y: f32, tokens: &[(usize, f32)]) -> Line {
        let tokens: Vec<Token> = tokens.iter().map(|&(id, x)| Token { id, x }).collect();
        let (x0, x1) = extent(vocabulary, &tokens).unwrap_or_default();
        Line {
            bbox: at(x0 - 3.0, y, x1 + 3.0),
            text: vocabulary.text(&tokens),
            confidence: 1.0,
            tokens,
        }
    }

    #[test]
    fn two_columns_are_read_one_after_the_other() {
        let boxes = [
            at(0.0, 0.0, 90.0),
            at(110.0, 0.0, 200.0),
            at(0.0, 12.0, 90.0),
            at(110.0, 12.0, 200.0),
        ];
        assert_eq!(by_gaps(&boxes, &[0, 1, 2, 3]), [0, 2, 1, 3]);
        assert_eq!(row_by_row(&boxes, &[3, 2, 1, 0]), [0, 1, 2, 3]);
    }

    #[test]
    fn a_joined_line_is_cut_at_a_wide_gap() -> Result<(), ConvertError> {
        let v = vocabulary()?;
        let joined = line(&v, 0.0, &[(2, 0.0), (2, 6.0), (1, 20.0), (2, 60.0)]);
        let parts = tidy(&v, &[joined]);
        let texts: Vec<&str> = parts.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["aa", "a"]);
        assert!(parts[0].bbox.x1 < parts[1].bbox.x0);
        Ok(())
    }

    #[test]
    fn a_marker_joins_its_text_and_dots_go() -> Result<(), ConvertError> {
        let v = vocabulary()?;
        let marker = line(&v, 0.0, &[(3, 0.0), (4, 4.0)]);
        let item = line(&v, 0.0, &[(2, 24.0), (2, 30.0)]);
        let dots = line(&v, 40.0, &[(4, 0.0), (4, 5.0), (4, 10.0)]);
        let out = tidy(&v, &[marker, item, dots]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].text, "1. aa");
        assert_eq!(v.text(&out[0].tokens), "1. aa");
        Ok(())
    }

    #[test]
    fn markers_are_told_from_text() {
        for text in ["•", "1.", "12)", "a.", "(3)", "(b)", "(iv)"] {
            assert!(is_marker(text), "{text}");
        }
        for text in ["", "1", "1234.", "ab.", "(", "()", "(ab)", "x"] {
            assert!(!is_marker(text), "{text}");
        }
        assert!(starts_item("1. Rent") && starts_item("- Rent") && starts_item("(a) Rent"));
        assert!(!starts_item("1.5 months") && !starts_item("Rent. The") && !starts_item("$1"));
    }

    #[test]
    fn a_hyphen_at_a_line_end_joins_only_a_split_word() {
        assert_eq!(paragraph(["the ten-", "ant pays"]), "the tenant pays");
        assert_eq!(paragraph(["Smith-", "Jones"]), "Smith- Jones");
        assert_eq!(paragraph(["2025-", "ant", "", "x"]), "2025- ant x");
    }

    #[test]
    fn blocks_follow_the_pairwise_order() {
        // The model says 2 before 0 before 1.
        let mut before = Matrix::square(3);
        for (a, b) in [(2, 0), (2, 1), (0, 1)] {
            before.set(a, b, 4.0);
            before.set(b, a, -4.0);
        }
        let blocks = [vec![0], vec![1], vec![2]];
        assert_eq!(sorted_blocks(&before, &blocks), [2, 0, 1]);
    }

    #[test]
    fn a_line_never_comes_before_the_one_above_it() {
        // One column: the model put the middle lines in a block of their own.
        let one: Vec<Rect> = (0..5u8)
            .map(|i| at(0.0, f32::from(i) * 12.0, 90.0))
            .collect();
        assert_eq!(down_each_column(&one, &[2, 0, 1, 3, 4]), [0, 1, 2, 3, 4]);
        // Two columns: the order between the columns stays.
        let two = [
            at(0.0, 0.0, 90.0),
            at(110.0, 0.0, 200.0),
            at(0.0, 12.0, 90.0),
            at(110.0, 12.0, 200.0),
        ];
        for order in [[0, 2, 1, 3], [1, 3, 0, 2], [0, 1, 2, 3]] {
            assert_eq!(down_each_column(&two, &order), order);
        }
        assert_eq!(down_each_column(&two, &[2, 0, 1, 3]), [0, 2, 1, 3]);
    }
}

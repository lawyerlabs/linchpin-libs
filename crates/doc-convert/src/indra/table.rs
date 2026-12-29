//! Build a table from its lines: with the table models, or from the positions
//! of the lines when the models cannot read it.

use std::collections::BTreeMap;

use ort::session::Session;
use unicode_normalization::UnicodeNormalization;

use super::geometry::{Matrix, Rect, argmax, cluster, hull, median, sigmoid};
use super::model::{engine_err, input, output, run_one};
use super::order::{HALF_CHARACTER, is_punctuation, is_symbol};
use super::raster::{Filter, Gray, round_even};
use super::text::{Line, Vocabulary, is_digit, is_letter};
use crate::ConvertError;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cell {
    pub text: String,
    pub columns: usize,
    pub rows: usize,
}

/// A table, and the text that the models found outside it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Table {
    pub before: String,
    /// The cells of each row. A cell that starts in an earlier row, or covers
    /// more columns, is not repeated.
    pub rows: Vec<Vec<Cell>>,
    /// The number of rows at the top that are headings.
    pub headings: usize,
}

impl Table {
    pub fn html(&self) -> String {
        let mut out = String::new();
        if !self.before.is_empty() {
            out.push_str(&self.before);
            out.push_str("\n\n");
        }
        out.push_str("<table>\n");
        for (r, row) in self.rows.iter().enumerate() {
            let tag = if r < self.headings { "th" } else { "td" };
            out.push_str("<tr>");
            for cell in row {
                out.push_str(&format!("<{tag}"));
                for (name, n) in [("rowspan", cell.rows), ("colspan", cell.columns)] {
                    if n > 1 {
                        out.push_str(&format!(" {name}=\"{n}\""));
                    }
                }
                out.push('>');
                for c in cell.text.chars() {
                    match c {
                        '&' => out.push_str("&amp;"),
                        '<' => out.push_str("&lt;"),
                        '>' => out.push_str("&gt;"),
                        c => out.push(c),
                    }
                }
                out.push_str(&format!("</{tag}>"));
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</table>");
        out
    }
}

struct Word {
    bbox: Rect,
    text: String,
    line: usize,
    /// The place of the word in its line, and the number of words there.
    place: usize,
    of: usize,
}

fn words(vocabulary: &Vocabulary, lines: &[&Line]) -> Vec<Word> {
    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let b = line.bbox;
        let h = b.height().max(1.0);
        let start = out.len();
        for tokens in line.tokens.split(|t| vocabulary.is_space(t)) {
            let text = vocabulary.text(tokens).trim().to_owned();
            let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            let mut x0 = b.x0.max(first.x - HALF_CHARACTER * h);
            let mut x1 = b.x1.min(last.x + HALF_CHARACTER * h);
            if x1 <= x0 {
                (x0, x1) = (first.x - 0.3 * h, last.x + 0.3 * h);
            }
            out.push(Word {
                bbox: Rect { x0, x1, ..b },
                text,
                line: index,
                place: out.len() - start,
                of: 0,
            });
        }
        let of = out.len() - start;
        for word in &mut out[start..] {
            word.of = of;
        }
    }
    out
}

/// The features of a word, without and with the separator maps.
const WORD_FEATURES: usize = 33;
const MAP_FEATURES: usize = 8;
/// The number of hashed words that `tsr_rel.onnx` knows.
const WORD_IDS: u32 = 4096;

/// Counts the ink in any rectangle of a part of the page.
struct Ink {
    x: i64,
    y: i64,
    w: usize,
    h: usize,
    dark: Vec<bool>,
    sums: Vec<u32>,
}

impl Ink {
    fn around(page: &Gray, b: &Rect, margin: f32) -> Option<Self> {
        let x0 = (b.x0 - margin).max(0.0) as usize;
        let y0 = (b.y0 - margin).max(0.0) as usize;
        let x1 = ((b.x1 + margin).ceil().max(0.0) as usize).min(page.w);
        let y1 = ((b.y1 + margin).ceil().max(0.0) as usize).min(page.h);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let part = page.crop(x0, y0, x1, y1);
        let dark: Vec<bool> = part.data.iter().map(|&v| v < 128).collect();
        let side = part.w + 1;
        let mut sums = vec![0u32; side * (part.h + 1)];
        for y in 0..part.h {
            let mut row = 0;
            for x in 0..part.w {
                row += u32::from(dark[y * part.w + x]);
                sums[(y + 1) * side + x + 1] = sums[y * side + x + 1] + row;
            }
        }
        Some(Self {
            x: x0 as i64,
            y: y0 as i64,
            w: part.w,
            h: part.h,
            dark,
            sums,
        })
    }

    /// The share of dark pixels in a rectangle of the page.
    fn share(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
        let clip = |v: f32, from: i64, n: usize| (v as i64 - from).clamp(0, n as i64) as usize;
        let (c0, c1) = (
            clip(x0.floor(), self.x, self.w),
            clip(x1.ceil(), self.x, self.w),
        );
        let (r0, r1) = (
            clip(y0.floor(), self.y, self.h),
            clip(y1.ceil(), self.y, self.h),
        );
        if c1 <= c0 || r1 <= r0 {
            return 0.0;
        }
        let at = |r: usize, c: usize| self.sums[r * (self.w + 1) + c];
        let dark = at(r1, c1) + at(r0, c0) - at(r0, c1) - at(r1, c0);
        dark as f32 / ((c1 - c0) * (r1 - r0)) as f32
    }

    /// The left and right end of a horizontal rule between `y0` and `y1` that
    /// covers most of `x0..x1`.
    fn rule(&self, x0: f32, x1: f32, y0: f32, y1: f32) -> Option<(f32, f32)> {
        let clip = |v: i64, n: usize| v.clamp(0, n as i64) as usize;
        let (r0, r1) = (
            clip(y0 as i64 - self.y, self.h),
            clip(y1.ceil() as i64 - self.y, self.h),
        );
        let (c0, c1) = (
            clip(x0 as i64 - self.x, self.w),
            clip(x1.ceil() as i64 - self.x, self.w),
        );
        if r1 <= r0 || c1 < c0 + 2 {
            return None;
        }
        let row = |r: usize| &self.dark[r * self.w..(r + 1) * self.w];
        let cover: Vec<usize> = (r0..r1)
            .map(|r| row(r)[c0..c1].iter().filter(|&&v| v).count())
            .collect();
        let best = argmax(cover.iter().map(|&n| n as f32));
        if (cover[best] as f32) < 0.7 * (c1 - c0) as f32 {
            return None;
        }
        // A rule can be thin or not quite level, so three rows count as one.
        let band = (r0 + best).saturating_sub(1)..(r0 + best + 2).min(self.h);
        let dark = |c: usize| band.clone().any(|r| row(r)[c]);
        let middle = (c0 + c1) / 2;
        if !dark(middle) {
            return None;
        }
        let left = (0..middle).rev().find(|&c| !dark(c)).map_or(0, |c| c + 1);
        let right = (middle + 1..self.w).find(|&c| !dark(c)).unwrap_or(self.w);
        Some((
            (left as i64 + self.x) as f32,
            (right as i64 + self.x) as f32,
        ))
    }
}

fn word_features(page: &Gray, words: &[Word], table: &Rect) -> Vec<[f32; WORD_FEATURES]> {
    let height = median(words.iter().map(|w| w.bbox.height())).max(f32::MIN_POSITIVE);
    let (tw, th) = (table.width().max(1.0), table.height().max(1.0));
    let tallest = words
        .iter()
        .map(|w| w.bbox.height().max(1.0))
        .fold(1.0, f32::max);
    let ink = Ink::around(page, table, tallest);
    let flag = |v: bool| f32::from(u8::from(v));
    let mut out = Vec::with_capacity(words.len());
    for (i, word) in words.iter().enumerate() {
        let b = word.bbox;
        let h = b.height().max(1.0);
        let mut f = [0f32; WORD_FEATURES];
        f[0] = (b.x0 - table.x0) / tw;
        f[1] = (b.y0 - table.y0) / th;
        f[2] = (b.x1 - table.x0) / tw;
        f[3] = (b.y1 - table.y0) / th;
        f[4] = (b.x0 - table.x0) / height / 50.0;
        f[5] = (b.y0 - table.y0) / height / 50.0;
        f[6] = b.width() / height / 20.0;
        f[7] = h / height;
        let n = word.text.chars().count() as f32;
        f[8] = n.ln_1p() / 4.0;
        let share = |of: fn(char) -> bool| word.text.chars().filter(|&c| of(c)).count() as f32 / n;
        f[9] = share(is_digit);
        f[10] = share(is_letter);
        f[11] = share(char::is_uppercase);
        f[12] = share(is_punctuation);
        f[13] = share(is_symbol);
        f[14] = flag(word.text.chars().next().is_some_and(is_digit));
        f[15] = flag(word.text.ends_with(':'));
        f[16] = word.place as f32 / word.of.saturating_sub(1).max(1) as f32;
        f[17] = flag(word.place == 0);
        f[18] = flag(word.place + 1 == word.of);
        let gap = |left: &Word, right: &Word| ((right.bbox.x0 - left.bbox.x1) / h).min(10.0) / 10.0;
        f[19] = if word.place > 0 {
            gap(&words[i - 1], word)
        } else {
            1.0
        };
        f[20] = if word.place + 1 < word.of {
            gap(word, &words[i + 1])
        } else {
            1.0
        };
        f[25] = flag(word.text.chars().any(|c| u32::from(c) > 0x2E7F));
        if let Some(ink) = &ink {
            f[21] = ink.share(b.x0, b.y0 - 0.45 * h, b.x1, b.y0 - 0.1 * h);
            f[22] = ink.share(b.x0, b.y1 + 0.1 * h, b.x1, b.y1 + 0.45 * h);
            f[23] = ink.share(b.x0 - 0.5 * h, b.y0, b.x0 - 0.1 * h, b.y1);
            f[24] = ink.share(b.x1 + 0.1 * h, b.y0, b.x1 + 0.5 * h, b.y1);
            let below = ink.rule(b.x0, b.x1, b.y1 + 0.05 * h, b.y1 + 0.8 * h);
            let above = ink.rule(b.x0, b.x1, b.y0 - 0.8 * h, b.y0 - 0.05 * h);
            for (rule, at) in [(below, 26), (above, 29)] {
                if let Some((left, right)) = rule {
                    f[at] = 1.0;
                    f[at + 1] = ((b.x0 - left) / tw).min(1.0);
                    f[at + 2] = ((right - b.x1) / tw).min(1.0);
                }
            }
            f[32] = 1.0;
        }
        out.push(f);
    }
    out
}

/// The maps of `tsr_split.onnx`: row separators, column separators, headings.
struct Maps {
    rows: Matrix,
    columns: Matrix,
    headings: Matrix,
    /// Map pixels for each page pixel, and the page position of the map.
    scale: f32,
    x: f32,
    y: f32,
}

fn maps(model: &mut Session, page: &Gray, words: &[Word]) -> Result<Option<Maps>, ConvertError> {
    const TEXT_HEIGHT: f64 = 12.0;
    const LONG_SIDE: f64 = 1024.0;
    const MULTIPLE: usize = 32;
    let table = words
        .iter()
        .map(|w| w.bbox)
        .reduce(Rect::union)
        .ok_or_else(|| engine_err("a table has no words"))?;
    let height = median(words.iter().map(|w| w.bbox.height()));
    let margin = 1.5 * height;
    let x0 = ((table.x0 - margin).max(0.0) as usize).min(page.w);
    let y0 = ((table.y0 - margin).max(0.0) as usize).min(page.h);
    let x1 = ((table.x1 + margin).ceil().max(0.0) as usize).min(page.w);
    let y1 = ((table.y1 + margin).ceil().max(0.0) as usize).min(page.h);
    if x1 <= x0 || y1 <= y0 {
        return Ok(None);
    }
    let crop = page.crop(x0, y0, x1, y1);
    let long = crop.w.max(crop.h) as f64;
    let mut scale = TEXT_HEIGHT / f64::from(height).max(1.0);
    if long * scale > LONG_SIDE {
        scale = LONG_SIDE / long;
    }
    let side = |n: usize| round_even(n as f64 * scale).max(1) as usize;
    let (w, h) = (side(crop.w), side(crop.h));
    if w.min(h) < 16 {
        return Ok(None);
    }
    let filter = if scale < 1.0 {
        Filter::Area
    } else {
        Filter::Linear
    };
    let small = crop.resize(w, h, filter);
    let (pw, ph) = (w.next_multiple_of(MULTIPLE), h.next_multiple_of(MULTIPLE));
    let mut x = vec![0f32; pw * ph];
    for (y, row) in x.chunks_exact_mut(pw).take(h).enumerate() {
        for (o, &v) in row.iter_mut().zip(small.row(y)) {
            *o = 1.0 - f32::from(v) / 255.0;
        }
    }
    let logits = run_one(model, vec![input("x", &[1, 1, ph, pw], x)?], "logits")?;
    let [channels, mh, mw] = logits.sizes()?;
    let (vw, vh) = (w.div_ceil(2), h.div_ceil(2));
    if channels != 3 || vw > mw || vh > mh {
        return Err(engine_err(
            "the table separator model gave an unexpected output",
        ));
    }
    let channel = |c: usize| Matrix {
        columns: vw,
        data: (0..vh)
            .flat_map(|y| &logits.data[(c * mh + y) * mw..][..vw])
            .map(|&v| sigmoid(v))
            .collect(),
    };
    let across = channel(1);
    let columns = Matrix {
        columns: vh,
        data: (0..vw)
            .flat_map(|c| (0..vh).map(move |r| (r, c)))
            .map(|(r, c)| across.at(r, c))
            .collect(),
    };
    Ok(Some(Maps {
        rows: running(&channel(0)),
        columns: running(&columns),
        headings: running(&channel(2)),
        scale: (scale / 2.0) as f32,
        x: x0 as f32,
        y: y0 as f32,
    }))
}

/// The running sum of each row, which starts at 0.
fn running(map: &Matrix) -> Matrix {
    let mut data = Vec::with_capacity(map.data.len() + map.rows());
    for r in 0..map.rows() {
        let mut sum = 0.0;
        data.push(sum);
        for v in map.row(r) {
            sum += v;
            data.push(sum);
        }
    }
    Matrix {
        columns: map.columns + 1,
        data,
    }
}

/// The highest mean of a map between the columns `low` and `high`, on one of
/// eight rows between `from` and `to`. `sums` is from [`running`].
fn band(sums: &Matrix, (from, to): (f32, f32), (low, high): (f32, f32)) -> f32 {
    let (w, h) = (sums.columns - 1, sums.rows());
    let c0 = (low.floor().max(0.0) as usize).min(w);
    let c1 = (high.ceil().max(0.0) as usize).min(w).max((c0 + 1).min(w));
    if c1 <= c0 {
        return 0.0;
    }
    (0..8)
        .map(|k| (from + (to - from) * (k as f32 + 0.5) / 8.0).floor())
        .filter(|&r| r >= 0.0 && r < h as f32)
        .map(|r| (sums.at(r as usize, c1) - sums.at(r as usize, c0)) / (c1 - c0) as f32)
        .fold(0.0, f32::max)
}

fn map_features(maps: &Maps, b: &Rect) -> [f32; MAP_FEATURES] {
    let (x0, x1) = ((b.x0 - maps.x) * maps.scale, (b.x1 - maps.x) * maps.scale);
    let (y0, y1) = ((b.y0 - maps.y) * maps.scale, (b.y1 - maps.y) * maps.scale);
    let h = (y1 - y0).max(1.0);
    let (across, down) = ((x0, x1), (y0, y1));
    [
        band(&maps.rows, (y1 - 0.1 * h, y1 + 0.8 * h), across),
        band(&maps.rows, (y0 - 0.8 * h, y0 + 0.1 * h), across),
        band(&maps.columns, (x0 - 2.0 * h, x0 + 0.1 * h), down),
        band(&maps.columns, (x1 - 0.1 * h, x1 + 2.0 * h), down),
        band(&maps.rows, (y0 + 0.3 * h, y1 - 0.3 * h), across),
        band(&maps.columns, (x0 + 0.2 * h, x1 - 0.2 * h), down),
        band(&maps.headings, down, across),
        1.0,
    ]
}

/// The number of a word for the model: a hash of its lower-case text with each
/// digit as 0. A word with a letter that is not Latin has the number 0.
fn word_id(text: &str) -> i64 {
    let plain: String = text.nfkc().collect::<String>().to_lowercase();
    let plain: String = plain
        .chars()
        .map(|c| {
            if is_digit(c) && c.nfkc().eq([c]) {
                '0'
            } else {
                c
            }
        })
        .collect();
    if plain.chars().any(|c| is_letter(c) && !is_latin(c)) {
        return 0;
    }
    i64::from(crc32(plain.as_bytes()) % (WORD_IDS - 1) + 1)
}

fn is_latin(c: char) -> bool {
    matches!(c,
        'A'..='Z' | 'a'..='z' | '\u{C0}'..='\u{2AF}' | '\u{1E00}'..='\u{1EFF}'
        | '\u{2C60}'..='\u{2C7F}' | '\u{A722}'..='\u{A7FF}' | '\u{FB00}'..='\u{FB06}')
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |c, _| {
            (c >> 1) ^ if c & 1 == 1 { 0xEDB8_8320 } else { 0 }
        })
    })
}

/// Read a table with the models. Gives none if they do not find at least two
/// rows or two columns.
pub(super) fn read(
    relations: &mut Session,
    separators: &mut Session,
    vocabulary: &Vocabulary,
    page: &Gray,
    lines: &[&Line],
) -> Result<Option<Table>, ConvertError> {
    let words = words(vocabulary, lines);
    let n = words.len();
    if n < 2 {
        return Ok(None);
    }
    if n > 4000 {
        // The model compares all pairs of words.
        return Ok(None);
    }
    let boxes: Vec<Rect> = words.iter().map(|w| w.bbox).collect();
    let all: Vec<usize> = (0..n).collect();
    let table = hull(&boxes, &all);
    let maps = maps(separators, page, &words)?;
    let mut features = Vec::with_capacity(n * (WORD_FEATURES + MAP_FEATURES));
    for (f, b) in word_features(page, &words, &table).iter().zip(&boxes) {
        features.extend(f);
        features.extend(
            maps.as_ref()
                .map_or([0.0; MAP_FEATURES], |m| map_features(m, b)),
        );
    }
    let height = median(boxes.iter().map(Rect::height)).max(1.0);
    let positions = boxes
        .iter()
        .flat_map(|b| {
            [
                (b.x0 - table.x0) / height,
                (b.y0 - table.y0) / height,
                (b.x1 - table.x0) / height,
                (b.y1 - table.y0) / height,
            ]
        })
        .collect();
    let ids = words.iter().map(|w| word_id(&w.text)).collect();
    let outputs = relations
        .run(vec![
            input("feat", &[1, n, WORD_FEATURES + MAP_FEATURES], features)?,
            input("box", &[1, n, 4], positions)?,
            input("wid", &[1, n], ids)?,
        ])
        .map_err(engine_err)?;
    let pair = output::<f32>(&outputs, "pair")?.data;
    let tags = output::<f32>(&outputs, "tag")?.data;
    if pair.len() != 3 * n * n || tags.len() != 2 * n {
        return Err(engine_err("the table model gave an unexpected output"));
    }
    let relation = |k: usize| Matrix {
        columns: n,
        data: pair[k * n * n..(k + 1) * n * n].to_vec(),
    };
    Ok(structure(
        &words,
        &boxes,
        &Relations {
            cell: relation(0),
            row: relation(1),
            column: relation(2),
            tags: Matrix {
                columns: 2,
                data: tags,
            },
        },
    ))
}

/// The logits of the table model for each pair of words, and for each word that
/// it is a heading and that it is outside the table.
struct Relations {
    cell: Matrix,
    row: Matrix,
    column: Matrix,
    tags: Matrix,
}

/// The mean logit between each two groups of words.
fn means(logits: &Matrix, groups: &[Vec<usize>]) -> Matrix {
    let mut out = Matrix::square(groups.len());
    for (a, first) in groups.iter().enumerate() {
        for (b, second) in groups.iter().enumerate() {
            if a != b {
                let sum: f64 = first
                    .iter()
                    .flat_map(|&i| second.iter().map(move |&j| f64::from(logits.at(i, j))))
                    .sum();
                out.set(a, b, (sum / (first.len() * second.len()) as f64) as f32);
            }
        }
    }
    out
}

/// A cell while the table is built: first and last row, first and last column,
/// and the words.
struct Placed {
    rows: (usize, usize),
    columns: (usize, usize),
    words: Vec<usize>,
}

fn structure(words: &[Word], boxes: &[Rect], relations: &Relations) -> Option<Table> {
    let (outside, inside): (Vec<usize>, Vec<usize>) =
        (0..words.len()).partition(|&i| relations.tags.at(i, 1) > 0.0);
    if inside.len() < 2 {
        return None;
    }
    let cells: Vec<Vec<usize>> = cluster(&relations.cell.select(&inside))
        .into_iter()
        .map(|cell| cell.into_iter().map(|k| inside[k]).collect())
        .collect();
    let extents: Vec<Rect> = cells.iter().map(|cell| hull(boxes, cell)).collect();
    let groups = |means: &Matrix, centre: fn(&Rect) -> f32| {
        let mut groups = cluster(means);
        groups.sort_by(|a, b| {
            let middle = |g: &[usize]| median(g.iter().map(|&c| centre(&extents[c])));
            middle(a).total_cmp(&middle(b))
        });
        groups
    };
    let row_means = means(&relations.row, &cells);
    let column_means = means(&relations.column, &cells);
    let rows = groups(&row_means, Rect::centre_y);
    let columns = groups(&column_means, |b| (b.x0 + b.x1) / 2.0);
    if rows.len() < 2 && columns.len() < 2 {
        return None;
    }

    // A cell covers its own row and the rows next to it that the model also
    // gives to it; the same for columns.
    let span = |cell: usize, means: &Matrix, groups: &[Vec<usize>]| {
        let covers: Vec<bool> = groups
            .iter()
            .map(|g| g.contains(&cell) || g.iter().map(|&c| means.at(cell, c)).sum::<f32>() > 0.0)
            .collect();
        let own = groups.iter().position(|g| g.contains(&cell)).unwrap_or(0);
        let first = own - covers[..own].iter().rev().take_while(|&&c| c).count();
        let last = own + covers[own + 1..].iter().take_while(|&&c| c).count();
        (first, last)
    };
    let mut placed: Vec<Placed> = cells
        .iter()
        .enumerate()
        .map(|(c, words)| Placed {
            rows: span(c, &row_means, &rows),
            columns: span(c, &column_means, &columns),
            words: words.clone(),
        })
        .collect();

    let mut heading = vec![0f32; rows.len()];
    for cell in &placed {
        let mean = cell
            .words
            .iter()
            .map(|&w| relations.tags.at(w, 0))
            .sum::<f32>()
            / cell.words.len() as f32;
        heading[cell.rows.0] = heading[cell.rows.0].max(mean);
    }
    let headings = heading[..rows.len() - 1]
        .iter()
        .take_while(|&&v| v > 0.0)
        .count();

    // A row below the headings with one cell of words, away from the first
    // column, is a title across the table, such as "(in dollars)".
    for r in headings..rows.len() {
        let mut in_row =
            (0..placed.len()).filter(|&k| (placed[k].rows.0..=placed[k].rows.1).contains(&r));
        let (Some(k), None) = (in_row.next(), in_row.next()) else {
            continue;
        };
        let cell = &mut placed[k];
        let has_letter = cell
            .words
            .iter()
            .any(|&w| words[w].text.chars().any(is_letter));
        if columns.len() >= 3 && cell.rows.0 == cell.rows.1 && cell.columns.0 > 0 && has_letter {
            cell.columns = (0, columns.len() - 1);
        }
    }

    // Which cell covers each place. Where two cells overlap, the later one
    // keeps only its first place.
    let width = columns.len();
    let mut owner: Vec<Option<usize>> = vec![None; rows.len() * width];
    for k in 0..placed.len() {
        let covered = |cell: &Placed| -> Vec<usize> {
            (cell.rows.0..=cell.rows.1)
                .flat_map(|r| (cell.columns.0..=cell.columns.1).map(move |c| r * width + c))
                .collect()
        };
        if covered(&placed[k]).iter().any(|&at| owner[at].is_some()) {
            placed[k].rows.1 = placed[k].rows.0;
            placed[k].columns.1 = placed[k].columns.0;
            if let Some(other) = owner[placed[k].rows.0 * width + placed[k].columns.0] {
                let moved = std::mem::take(&mut placed[k].words);
                placed[other].words.extend(moved);
                continue;
            }
        }
        for at in covered(&placed[k]) {
            owner[at] = Some(k);
        }
    }
    let text = |ids: &[usize]| {
        let mut ids = ids.to_vec();
        ids.sort_by(|&a, &b| {
            words[a]
                .line
                .cmp(&words[b].line)
                .then(boxes[a].x0.total_cmp(&boxes[b].x0))
        });
        let text: Vec<&str> = ids.iter().map(|&i| words[i].text.as_str()).collect();
        without_leaders(&text.join(" ")).to_owned()
    };
    let rows = (0..rows.len())
        .map(|r| {
            (0..width)
                .filter_map(|c| match owner[r * width + c] {
                    None => Some(Cell {
                        text: String::new(),
                        columns: 1,
                        rows: 1,
                    }),
                    Some(k) if (placed[k].rows.0, placed[k].columns.0) == (r, c) => Some(Cell {
                        text: text(&placed[k].words),
                        columns: placed[k].columns.1 - c + 1,
                        rows: placed[k].rows.1 - r + 1,
                    }),
                    Some(_) => None,
                })
                .collect()
        })
        .collect();
    Some(Table {
        before: text(&outside),
        rows,
        headings,
    })
}

/// The text without the dots that lead from a label to its number.
fn without_leaders(text: &str) -> &str {
    let mut kept = text;
    loop {
        let shorter = kept.trim_end_matches(['.', '·', '…']);
        let end = shorter.trim_end();
        if shorter.len() == kept.len() || end.len() == shorter.len() {
            break;
        }
        kept = end;
    }
    if kept.is_empty() { text } else { kept }
}

/// Build a table from the positions of its cells.
pub(super) fn from_positions(cells: &[(Rect, String)]) -> Table {
    let boxes: Vec<Rect> = cells.iter().map(|c| c.0).collect();
    let height = median(boxes.iter().map(Rect::height));
    let mut order: Vec<usize> = (0..cells.len()).collect();
    order.sort_by(|&a, &b| boxes[a].centre_y().total_cmp(&boxes[b].centre_y()));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in order {
        match rows.last_mut() {
            Some(row)
                if (boxes[i].centre_y()
                    - row.iter().map(|&j| boxes[j].centre_y()).sum::<f32>() / row.len() as f32)
                    .abs()
                    < 0.5 * height =>
            {
                row.push(i);
            }
            _ => rows.push(vec![i]),
        }
    }
    for row in &mut rows {
        row.sort_by(|&a, &b| boxes[a].x0.total_cmp(&boxes[b].x0));
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return Table::default();
    }
    let all: Vec<usize> = (0..cells.len()).collect();
    let title = rows[0][0];
    if rows.len() > 2
        && rows[0].len() == 1
        && width > 1
        && boxes[title].width() > 0.6 * hull(&boxes, &all).width()
    {
        let rest: Vec<(Rect, String)> = cells
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != title)
            .map(|(_, c)| c.clone())
            .collect();
        let mut table = from_positions(&rest);
        table.before = if table.before.is_empty() {
            cells[title].1.clone()
        } else {
            format!("{}\n\n{}", cells[title].1, table.before)
        };
        return table;
    }
    // The rows with the most cells show where the columns are.
    let full: Vec<&Vec<usize>> = rows.iter().filter(|r| r.len() == width).collect();
    let bands: Vec<(f32, f32)> = (0..width)
        .map(|c| {
            (
                median(full.iter().map(|r| boxes[r[c]].x0)),
                median(full.iter().map(|r| boxes[r[c]].x1)),
            )
        })
        .collect();
    let column = |x: f32| {
        bands
            .windows(2)
            .take_while(|b| (b[0].1 + b[1].0) / 2.0 <= x)
            .count()
    };
    let rows = join_wrapped(rows, &boxes, height);
    let headings = usize::from(rows.len() > 1);
    let rows = rows
        .into_iter()
        .map(|mut row| {
            row.sort_by(|&a, &b| {
                boxes[a]
                    .y0
                    .total_cmp(&boxes[b].y0)
                    .then(boxes[a].x0.total_cmp(&boxes[b].x0))
            });
            let mut found: BTreeMap<usize, (usize, String)> = BTreeMap::new();
            for i in row {
                let b = boxes[i];
                let (first, last) = (column(b.x0), column(b.x1));
                let covered: Vec<usize> = (first..=last)
                    .filter(|&c| {
                        let (x0, x1) = bands[c];
                        b.x1.min(x1) - b.x0.max(x0) > 0.5 * (x1 - x0)
                    })
                    .collect();
                let start = covered.first().copied().unwrap_or(first);
                let cell = found.entry(start).or_default();
                cell.0 = cell.0.max(covered.len().max(1));
                if !cell.1.is_empty() {
                    cell.1.push(' ');
                }
                cell.1.push_str(&cells[i].1);
            }
            placed_row(found, width)
        })
        .collect();
    Table {
        before: String::new(),
        rows,
        headings,
    }
}

/// The cells of one row. A wide cell stops before the next cell with text, so
/// that no text is lost.
fn placed_row(mut found: BTreeMap<usize, (usize, String)>, width: usize) -> Vec<Cell> {
    let mut out = Vec::new();
    let mut c = 0;
    while c < width {
        let (columns, text) = match found.remove(&c) {
            Some((n, text)) => {
                let next = found.keys().next().copied().unwrap_or(width);
                (n.min(next - c), text)
            }
            None => (1, String::new()),
        };
        out.push(Cell {
            text,
            columns,
            rows: 1,
        });
        c += columns;
    }
    out
}

/// Join a row to the row above it when it is only the next line of some cells:
/// it is close to that row and has fewer cells.
fn join_wrapped(rows: Vec<Vec<usize>>, boxes: &[Rect], height: f32) -> Vec<Vec<usize>> {
    if rows.len() < 3 {
        return rows;
    }
    let gaps: Vec<f32> = rows
        .windows(2)
        .map(|w| hull(boxes, &w[1]).y0 - hull(boxes, &w[0]).y1)
        .collect();
    let middle = median(gaps.iter().copied());
    let mut out: Vec<Vec<usize>> = Vec::with_capacity(rows.len());
    let mut above = usize::MAX;
    for (k, row) in rows.into_iter().enumerate() {
        let count = row.len();
        let near = k > 0 && gaps[k - 1] < 0.5 * middle && gaps[k - 1] < 0.6 * height;
        match out.last_mut() {
            Some(last) if near && count < above => last.extend(row),
            _ => out.push(row),
        }
        above = count;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(x: f32, y: f32, w: f32, text: &str) -> (Rect, String) {
        let bbox = Rect {
            x0: x,
            y0: y,
            x1: x + w,
            y1: y + 10.0,
        };
        (bbox, text.to_owned())
    }

    fn texts(table: &Table) -> Vec<Vec<&str>> {
        table
            .rows
            .iter()
            .map(|row| row.iter().map(|c| c.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn positions_give_rows_columns_and_empty_cells() {
        let table = from_positions(&[
            cell(0.0, 0.0, 40.0, "Item"),
            cell(100.0, 0.0, 40.0, "Due"),
            cell(200.0, 0.0, 40.0, "Amount"),
            cell(0.0, 30.0, 40.0, "Rent"),
            cell(200.0, 30.0, 40.0, "$1 & 2"),
        ]);
        assert_eq!(
            texts(&table),
            [vec!["Item", "Due", "Amount"], vec!["Rent", "", "$1 & 2"]]
        );
        let html = table.html();
        assert!(html.contains("<th>Item</th>") && html.contains("<td>$1 &amp; 2</td>"));
    }

    #[test]
    fn a_wide_cell_does_not_hide_the_next_one() {
        let row = [(0, (3, "Total".to_owned())), (2, (1, "$50.00".to_owned()))];
        let cells = placed_row(row.into(), 3);
        let shown: Vec<(&str, usize)> =
            cells.iter().map(|c| (c.text.as_str(), c.columns)).collect();
        assert_eq!(shown, [("Total", 2), ("$50.00", 1)]);
    }

    #[test]
    fn the_second_line_of_a_cell_joins_its_row() {
        let table = from_positions(&[
            cell(0.0, 0.0, 40.0, "Item"),
            cell(100.0, 0.0, 40.0, "Note"),
            cell(0.0, 30.0, 40.0, "Rent"),
            cell(100.0, 30.0, 40.0, "due on"),
            cell(100.0, 41.0, 40.0, "the first"),
            cell(0.0, 70.0, 40.0, "Fee"),
            cell(100.0, 70.0, 40.0, "none"),
        ]);
        assert_eq!(table.rows.len(), 3);
        assert_eq!(table.rows[1][1].text, "due on the first");
    }

    #[test]
    fn relations_give_a_table_with_a_wide_heading() {
        // A heading across two columns, and two cells below it.
        let lines = [
            cell(20.0, 0.0, 100.0, "Payments"),
            cell(0.0, 20.0, 40.0, "Rent"),
            cell(100.0, 20.0, 40.0, "$5"),
        ];
        let words: Vec<Word> = lines
            .iter()
            .enumerate()
            .map(|(line, (bbox, text))| Word {
                bbox: *bbox,
                text: text.clone(),
                line,
                place: 0,
                of: 1,
            })
            .collect();
        let boxes: Vec<Rect> = words.iter().map(|w| w.bbox).collect();
        let relation = |same: &[(usize, usize)]| {
            let mut m = Matrix::square(3);
            m.data.fill(-3.0);
            for &(a, b) in same {
                m.set(a, b, 3.0);
                m.set(b, a, 3.0);
            }
            m
        };
        let mut column = relation(&[(0, 1)]);
        column.set(0, 2, 1.0);
        column.set(2, 0, 1.0);
        let table = structure(
            &words,
            &boxes,
            &Relations {
                cell: relation(&[]),
                row: relation(&[(1, 2)]),
                column,
                tags: Matrix {
                    columns: 2,
                    data: vec![2.0, -2.0, -2.0, -2.0, -2.0, -2.0],
                },
            },
        );
        let Some(table) = table else {
            panic!("the words make a table")
        };
        assert_eq!(texts(&table), [vec!["Payments"], vec!["Rent", "$5"]]);
        assert_eq!((table.rows[0][0].columns, table.headings), (2, 1));
    }

    #[test]
    fn leader_dots_go_but_a_full_stop_stays() {
        assert_eq!(without_leaders("Rent . . . ..."), "Rent");
        assert_eq!(without_leaders("Paid."), "Paid.");
        assert_eq!(without_leaders("..."), "...");
    }

    #[test]
    fn word_numbers_ignore_case_and_digits() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(word_id("Rent12"), word_id("rent99"));
        assert_ne!(word_id("rent"), word_id("fee"));
        assert_eq!(word_id("π"), 0);
    }
}

//! Read the characters of the detected lines.

use ort::session::Session;
use unicode_properties::{GeneralCategory, GeneralCategoryGroup, UnicodeGeneralCategory};

use super::geometry::{Rect, argmax};
use super::model::{engine_err, input, output};
use super::raster::{Filter, Gray, round_even};
use crate::ConvertError;

/// The height of the text band that the recognizer reads. The model also gets
/// a band of the same height above and below it.
const BAND: usize = 32;
const BANDS: usize = 3;
/// The margins around a line, in line heights.
const PAD_Y: f64 = 0.2;
const PAD_X: f64 = 0.3;
const MAX_WIDTH: usize = 4096;
/// The width of a batch is a multiple of this.
const WIDTH_MULTIPLE: usize = 8;
const MIN_WIDTH: usize = 32;
const MAX_BATCH: usize = 64;
const MAX_BATCH_AREA: usize = 64 * 640;
/// A line with a lower confidence gets no text: the recognizer reads "-" or
/// "I" on empty form fields and rules.
const MIN_CONFIDENCE: f32 = 0.5;

/// A character that was read: its number in the [`Vocabulary`] and its
/// horizontal position on the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Token {
    pub id: usize,
    pub x: f32,
}

/// One line of a page. Its text is empty if the line could not be read.
#[derive(Debug, Clone)]
pub(super) struct Line {
    pub bbox: Rect,
    pub text: String,
    pub confidence: f32,
    pub tokens: Vec<Token>,
}

pub(super) struct Vocabulary {
    characters: Vec<String>,
    space: usize,
}

impl Vocabulary {
    /// `characters[0]` has the number 1; 0 is "no character".
    pub fn new(characters: Vec<String>) -> Result<Self, ConvertError> {
        let space = characters
            .iter()
            .position(|c| c == " ")
            .ok_or_else(|| engine_err("the model vocabulary has no space"))?;
        Ok(Self {
            characters,
            space: space + 1,
        })
    }

    pub fn is_space(&self, token: &Token) -> bool {
        token.id == self.space
    }

    pub fn space(&self) -> usize {
        self.space
    }

    pub fn text(&self, tokens: &[Token]) -> String {
        let of = |t: &Token| {
            t.id.checked_sub(1)
                .and_then(|i| self.characters.get(i))
                .map_or("", String::as_str)
        };
        let mut out = String::new();
        for (k, token) in tokens.iter().enumerate() {
            let text = of(token);
            out.push_str(text);
            // The vocabulary has commands such as `\alpha`, which must not run
            // into the next word.
            let command = text.len() > 2
                && text
                    .strip_prefix('\\')
                    .is_some_and(|name| name.chars().all(is_letter));
            let next = tokens.get(k + 1).and_then(|t| of(t).chars().next());
            if command && next.is_some_and(is_letter) {
                out.push(' ');
            }
        }
        out
    }
}

pub(super) fn is_letter(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Letter
}

pub(super) fn is_digit(c: char) -> bool {
    c.general_category() == GeneralCategory::DecimalNumber
        || matches!(c, '²' | '³' | '¹' | '⁰' | '⁴'..='⁹' | '₀'..='₉')
}

/// Light text on dark ground: the dark end of the values is nearer to the
/// ground than the light end is.
fn is_dark(page: &Gray, b: &Rect) -> bool {
    let from = |v: f32, n: usize| (v.max(0.0) as usize).min(n);
    let to = |v: f32, n: usize| ((v + 1.0).max(0.0) as usize).min(n);
    let (x0, x1) = (from(b.x0, page.w), to(b.x1, page.w));
    let (y0, y1) = (from(b.y0, page.h), to(b.y1, page.h));
    if x1 <= x0 || y1 <= y0 {
        return false;
    }
    let mut counts = [0usize; 256];
    for y in y0..y1 {
        for &v in &page.row(y)[x0..x1] {
            counts[usize::from(v)] += 1;
        }
    }
    let n = (x1 - x0) * (y1 - y0);
    let [low, middle, high] = [0.02, 0.5, 0.98].map(|q| quantile(&counts, n, q));
    high - middle > 2.0 * (middle - low) + 8.0
}

/// The quantile of `n` values from their histogram, with linear interpolation.
pub(super) fn quantile(counts: &[usize; 256], n: usize, q: f64) -> f64 {
    let at = q * (n - 1) as f64;
    let value = |i: usize| {
        let mut seen = 0;
        counts
            .iter()
            .position(|&c| {
                seen += c;
                seen > i
            })
            .unwrap_or(255) as f64
    };
    let low = value(at as usize);
    let high = value((at as usize + 1).min(n - 1));
    low + (high - low) * at.fract()
}

/// The region of a line with its margins, in page pixels: left, top, width,
/// height.
fn region(b: &Rect, pad_y: f64) -> (i64, i64, usize, usize) {
    let (x0, y0) = (f64::from(b.x0), f64::from(b.y0));
    let (x1, y1) = (f64::from(b.x1), f64::from(b.y1));
    let h = (y1 - y0).max(1.0);
    let left = (x0 - PAD_X * h).floor() as i64;
    let top = (y0 - pad_y * h).floor() as i64;
    let right = (x1 + PAD_X * h).ceil() as i64;
    let bottom = (y1 + pad_y * h).ceil() as i64;
    (
        left,
        top,
        (right - left).max(1) as usize,
        (bottom - top).max(1) as usize,
    )
}

fn width_at(height: usize, w: usize, h: usize) -> usize {
    let width = round_even((w * height) as f64 / h as f64) as usize;
    width.clamp(WIDTH_MULTIPLE, MAX_WIDTH)
}

/// The image of a line and the page around it, as the recognizer reads it.
fn window(page: &Gray, b: &Rect) -> Gray {
    let bands = BANDS as f64;
    let (left, top, w, h) = region(b, (bands * (1.0 + 2.0 * PAD_Y) - 1.0) / 2.0);
    let dark = is_dark(page, b);
    let mut crop = Gray::filled(w, h, if dark { 0 } else { 255 });
    let x0 = left.clamp(0, page.w as i64);
    let x1 = (left + w as i64).clamp(0, page.w as i64);
    for y in 0..h {
        let Ok(from) = usize::try_from(top + y as i64) else {
            continue;
        };
        if from >= page.h || x1 <= x0 {
            continue;
        }
        let at = y * w + (x0 - left) as usize;
        let source = &page.row(from)[x0 as usize..x1 as usize];
        crop.data[at..at + source.len()].copy_from_slice(source);
    }
    let height = BAND * BANDS;
    let filter = if h > height {
        Filter::Area
    } else {
        Filter::Linear
    };
    let image = crop.resize(width_at(height, w, h), height, filter);
    if dark { image } else { image.inverted() }
}

/// Lines of similar width together, so that little work goes to padding.
fn batches(widths: &[usize]) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..widths.len()).collect();
    order.sort_by_key(|&i| widths[i]);
    let mut out: Vec<Vec<usize>> = Vec::new();
    for i in order {
        let width = widths[i].max(2 * MIN_WIDTH);
        match out.last_mut() {
            Some(batch)
                if batch.len() < MAX_BATCH
                    && width as f64 <= 1.3 * widths[batch[0]].max(2 * MIN_WIDTH) as f64
                    && (batch.len() + 1) * width <= MAX_BATCH_AREA =>
            {
                batch.push(i);
            }
            _ => out.push(vec![i]),
        }
    }
    out
}

/// Read the lines at `boxes`.
pub(super) fn read(
    model: &mut Session,
    vocabulary: &Vocabulary,
    page: &Gray,
    boxes: &[Rect],
) -> Result<Vec<Line>, ConvertError> {
    let mut lines: Vec<Line> = boxes
        .iter()
        .map(|&bbox| Line {
            bbox,
            text: String::new(),
            confidence: 0.0,
            tokens: Vec::new(),
        })
        .collect();
    let widths: Vec<usize> = boxes
        .iter()
        .map(|b| {
            let (_, _, w, h) = region(b, PAD_Y);
            width_at(BAND, w, h)
        })
        .collect();
    let height = BAND * BANDS;
    for batch in batches(&widths) {
        let images: Vec<Gray> = batch.iter().map(|&i| window(page, &boxes[i])).collect();
        let width = images
            .iter()
            .map(|image| image.w)
            .fold(MIN_WIDTH, usize::max)
            .next_multiple_of(WIDTH_MULTIPLE);
        let mut x = vec![0f32; images.len() * height * width];
        for (image, target) in images.iter().zip(x.chunks_exact_mut(height * width)) {
            for (y, row) in target.chunks_exact_mut(width).enumerate() {
                for (o, &v) in row.iter_mut().zip(image.row(y)) {
                    *o = f32::from(v) / 255.0;
                }
            }
        }
        let sizes: Vec<i64> = images.iter().map(|image| image.w as i64).collect();
        let outputs = model
            .run(vec![
                input("x", &[images.len(), 1, height, width], x)?,
                input("widths", &[images.len()], sizes)?,
            ])
            .map_err(engine_err)?;
        let lengths = output::<i64>(&outputs, "lengths")?;
        let logits = output::<f32>(&outputs, "logits")?;
        let [count, steps, classes] = logits.sizes()?;
        if count != batch.len() || lengths.data.len() != count || steps == 0 || classes == 0 {
            return Err(engine_err("the recognizer gave an unexpected output"));
        }
        let stride = width as f64 / steps as f64;
        for (k, &i) in batch.iter().enumerate() {
            let length = usize::try_from(lengths.data[k]).unwrap_or(0).min(steps);
            let frames = &logits.data[k * steps * classes..][..length * classes];
            let (left, _, w, _) = region(&boxes[i], PAD_Y);
            let scale = w as f64 / widths[i] as f64;
            let position =
                |step: usize| (left as f64 + (step as f64 + 0.5) * stride * scale) as f32;
            let (tokens, confidence) = collapse(frames, classes, position);
            lines[i].confidence = confidence;
            if confidence >= MIN_CONFIDENCE {
                lines[i].text = vocabulary.text(&tokens);
                lines[i].tokens = tokens;
            }
        }
    }
    Ok(lines)
}

/// The characters from the best class of each frame: a class that repeats is
/// one character, and class 0 is none. Also gives their mean probability.
fn collapse(frames: &[f32], classes: usize, x: impl Fn(usize) -> f32) -> (Vec<Token>, f32) {
    let mut tokens = Vec::new();
    let mut total = 0.0;
    let mut previous = 0;
    for (step, frame) in frames.chunks_exact(classes).enumerate() {
        let id = argmax(frame.iter().copied());
        if id != 0 && id != previous {
            let best = frame[id];
            total += 1.0 / frame.iter().map(|v| (v - best).exp()).sum::<f32>();
            tokens.push(Token { id, x: x(step) });
        }
        previous = id;
    }
    let mean = if tokens.is_empty() {
        0.0
    } else {
        total / tokens.len() as f32
    };
    (tokens, mean)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vocabulary() -> Result<Vocabulary, ConvertError> {
        Vocabulary::new([" ", "a", "b", "\\pi"].map(str::to_owned).to_vec())
    }

    #[test]
    fn a_repeated_class_is_one_character() -> Result<(), ConvertError> {
        // Frames: a a - a b; class 0 is "no character".
        let mut frames = Vec::new();
        for best in [2, 2, 0, 2, 3] {
            frames.extend((0..5).map(|c| if c == best { 9.0 } else { 0.0 }));
        }
        let (tokens, confidence) = collapse(&frames, 5, |step| step as f32);
        assert_eq!(vocabulary()?.text(&tokens), "aab");
        assert!(tokens.windows(2).all(|t| t[0].x < t[1].x));
        assert!(confidence > 0.99);
        assert_eq!(collapse(&[], 5, |_| 0.0).1, 0.0);
        Ok(())
    }

    #[test]
    fn a_command_does_not_run_into_the_next_letter() -> Result<(), ConvertError> {
        let token = |id| Token { id, x: 0.0 };
        assert_eq!(vocabulary()?.text(&[token(4), token(2)]), "\\pi a");
        // A number outside the vocabulary has no text.
        assert_eq!(vocabulary()?.text(&[token(0), token(99)]), "");
        Ok(())
    }

    #[test]
    fn light_text_on_dark_ground_is_found() {
        let mut page = Gray::filled(200, 40, 30);
        for y in 15..25 {
            for x in (20..180).step_by(6) {
                page.data[y * 200 + x] = 240;
            }
        }
        let line = Rect {
            x0: 10.0,
            y0: 10.0,
            x1: 190.0,
            y1: 30.0,
        };
        assert!(is_dark(&page, &line));
        assert!(!is_dark(&page.inverted(), &line));
    }

    #[test]
    fn a_line_at_the_page_edge_has_a_full_window() {
        let page = Gray::filled(100, 30, 255);
        let line = Rect {
            x0: 0.0,
            y0: 0.0,
            x1: 100.0,
            y1: 20.0,
        };
        let image = window(&page, &line);
        assert_eq!(image.h, BAND * BANDS);
        assert!(image.data.iter().all(|&v| v == 0), "paper has no ink");
    }

    #[test]
    fn batches_hold_every_line_once() {
        let widths: Vec<usize> = (0..500).map(|i| 10 + i * 37 % 4000).collect();
        let mut all: Vec<usize> = batches(&widths).concat();
        all.sort_unstable();
        assert_eq!(all, (0..500).collect::<Vec<_>>());
    }
}

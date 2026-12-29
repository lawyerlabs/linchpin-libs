//! The Indra Tiny engine: it reads one page image and gives its lines, blocks,
//! tables and confidence (feature `ocr-indra`).
//!
//! This is a Rust port of the page pipeline of `indra-ocr` 1.3.1
//! (Apache-2.0); see `ATTRIBUTION.md`. The models run on ONNX Runtime. The
//! caller supplies the ONNX Runtime library and the model files as paths, and
//! this crate downloads nothing. Only the exact model files that this crate
//! knows are loaded, and only pixels go to them.
//!
//! Indra Tiny reads printed Latin text. It does not read handwriting.
//!
//! Differences from the original:
//! - page headers and footers stay in the Markdown;
//! - a line such as `$5$` does not become a formula;
//! - a line never comes before a line that is above it in the same column;
//! - when the turn of a page is not sure, it is read in all four directions;
//! - a wide table cell cannot hide the text of the next cell;
//! - text in vertical columns is not read as such, because the models have no
//!   Chinese or Japanese characters;
//! - boxes are on the image as the caller gave it.

mod detect;
mod geometry;
mod model;
mod order;
mod raster;
mod table;
mod text;
mod verify;

use std::path::PathBuf;

use image::DynamicImage;
use ort::session::Session;
use serde_json::Value;

use self::geometry::{Rect, argmax};
use self::model::{ModelFiles, engine_err};
use self::order::Group;
use self::raster::{Border, Gray, rotation};
use self::table::Table;
use self::text::{Line, Vocabulary};
use self::verify::Verifier;
use crate::{Bbox, ConvertError};

/// The largest page image, in pixels: A3 at 600 dpi is 70 million.
const MAX_PIXELS: usize = 100_000_000;
/// Below this probability, the page is read in each direction to find its turn.
const SURE_TURN: f32 = 0.95;
/// The number of lines that are read to check a turn.
const TURN_LINES: usize = 8;

/// Where the engine finds its files. Nothing is downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndraConfig {
    /// The ONNX Runtime shared library, version 1.19 or later. A process can
    /// load one library only.
    pub runtime_library: PathBuf,
    /// The directory with the files of `datalab-to/indra-tiny`.
    pub model_dir: PathBuf,
    /// The number of processor threads for the models.
    pub threads: usize,
}

/// What a block of a page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    Text,
    SectionHeader,
    PageHeader,
    PageFooter,
    List,
    Table,
    Caption,
    Footnote,
    TableOfContents,
    Form,
}

impl Label {
    /// In the order of the outputs of the model.
    const ALL: [Self; 10] = [
        Self::Text,
        Self::SectionHeader,
        Self::PageHeader,
        Self::PageFooter,
        Self::List,
        Self::Table,
        Self::Caption,
        Self::Footnote,
        Self::TableOfContents,
        Self::Form,
    ];
}

/// One line of text.
#[derive(Debug, Clone, PartialEq)]
pub struct IndraLine {
    /// Empty if the engine found a line here but could not read it.
    pub text: String,
    /// In image pixels, with the origin at the top left.
    pub bbox: Bbox,
    pub confidence: f32,
}

/// Lines that belong together.
#[derive(Debug, Clone, PartialEq)]
pub struct IndraBlock {
    pub label: Label,
    pub lines: Vec<IndraLine>,
    /// Empty if no line of the block could be read. A table is HTML.
    pub markdown: String,
}

/// What the engine read on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct IndraPage {
    /// In reading order.
    pub blocks: Vec<IndraBlock>,
    /// How far the content of the image is turned counter-clockwise: 0, 90,
    /// 180 or 270 degrees.
    pub rotation: u16,
    /// The angle in degrees, counter-clockwise, that made the lines level.
    pub skew: f32,
}

impl IndraPage {
    pub fn markdown(&self) -> String {
        let parts: Vec<&str> = self
            .blocks
            .iter()
            .map(|b| b.markdown.as_str())
            .filter(|m| !m.is_empty())
            .collect();
        parts.join("\n\n")
    }

    /// The number of lines that were found but not read.
    pub fn unread_lines(&self) -> usize {
        let lines = self.blocks.iter().flat_map(|b| &b.lines);
        lines.filter(|line| line.text.trim().is_empty()).count()
    }
}

/// The loaded models.
pub struct IndraEngine {
    detector: Session,
    recognizer: Session,
    orientation: Session,
    order: Session,
    table_relations: Session,
    table_separators: Session,
    verifier: Verifier,
    vocabulary: Vocabulary,
    detector_side: usize,
}

impl IndraEngine {
    /// Load the ONNX Runtime library and the models.
    pub fn load(config: &IndraConfig) -> Result<Self, ConvertError> {
        let files = ModelFiles::open(&config.runtime_library, &config.model_dir, config.threads)?;
        let meta: Value = serde_json::from_slice(&files.bytes("meta.json")?).map_err(engine_err)?;
        let bad = || engine_err("meta.json does not have the expected fields");
        let detector_side = meta["det_long_side"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(bad)?;
        let vocabulary: Value =
            serde_json::from_str(meta["vocab"].as_str().ok_or_else(bad)?).map_err(engine_err)?;
        let characters = vocabulary["chars"]
            .as_array()
            .and_then(|a| a.iter().map(|c| c.as_str().map(str::to_owned)).collect())
            .ok_or_else(bad)?;
        Ok(Self {
            detector: files.session("det.onnx")?,
            recognizer: files.session("rec.onnx")?,
            orientation: files.session("orient.onnx")?,
            order: files.session("order.onnx")?,
            table_relations: files.session("tsr_rel.onnx")?,
            table_separators: files.session("tsr_split.onnx")?,
            verifier: Verifier::load(&files.bytes("table_verify.json")?)?,
            vocabulary: Vocabulary::new(characters)?,
            detector_side,
        })
    }

    /// Read one page image.
    pub fn read(&mut self, image: &DynamicImage) -> Result<IndraPage, ConvertError> {
        let (w, h) = (image.width() as usize, image.height() as usize);
        if w == 0 || h == 0 {
            return Err(ConvertError::Malformed(
                "the image has no pixels".to_owned(),
            ));
        }
        if w.saturating_mul(h) > MAX_PIXELS {
            return Err(ConvertError::LimitExceeded {
                what: format!("an image of {w} x {h} pixels is above the limit of {MAX_PIXELS}"),
            });
        }
        let page = Gray::from_image(image);
        let preview = detect::preview(&page);
        let tilt = detect::tilt(&preview);
        let turn = self.turn(&page, &preview, tilt)?;
        let upright = Upright::new(&page, &preview, turn, tilt);
        drop(page);
        let boxes = detect::lines(&mut self.detector, &upright.page, self.detector_side)?;
        let lines = text::read(
            &mut self.recognizer,
            &self.vocabulary,
            &upright.page,
            &boxes,
        )?;
        let lines = order::tidy(&self.vocabulary, &lines);
        let groups = order::blocks(&mut self.order, &upright.page, &lines)?;
        let blocks = self.blocks(&upright.page, &lines, groups)?;
        Ok(IndraPage {
            blocks: blocks
                .into_iter()
                .map(|(group, markdown)| IndraBlock {
                    label: group.label,
                    markdown,
                    lines: group
                        .lines
                        .iter()
                        .map(|&i| IndraLine {
                            text: lines[i].text.clone(),
                            bbox: upright.on_image(&lines[i].bbox),
                            confidence: lines[i].confidence,
                        })
                        .collect(),
                })
                .collect(),
            rotation: turn as u16 * 90,
            skew: upright.tilt as f32,
        })
    }

    /// The number of quarter turns, counter-clockwise, of the content.
    fn turn(&mut self, page: &Gray, preview: &Gray, tilt: f64) -> Result<usize, ConvertError> {
        let level = if tilt.abs() >= detect::TILT_MIN {
            preview.rotated(tilt, Border::Replicate)
        } else {
            preview.clone()
        };
        let p = detect::turn_probabilities(&mut self.orientation, &level)?;
        let best = argmax(p);
        let candidates: &[usize] = match best {
            // A half turn looks much like an upright page, so it is checked.
            2 if p[best] > SURE_TURN => &[0, 2],
            0 | 1 | 3 if p[best] > SURE_TURN => return Ok(best),
            // Class 4 is a page of vertical columns, which looks like a side
            // turn.
            _ => &[0, 1, 2, 3],
        };
        let mut chosen = (0, 0.0);
        for &turn in candidates {
            let upright = Upright::new(page, preview, turn, tilt);
            let confidence = self.sample(&upright.page)?;
            if confidence > chosen.1 {
                chosen = (turn, confidence);
            }
        }
        Ok(chosen.0)
    }

    /// The mean confidence of the longest lines.
    fn sample(&mut self, page: &Gray) -> Result<f32, ConvertError> {
        let mut boxes = detect::lines(&mut self.detector, page, self.detector_side)?;
        boxes.sort_by(|a, b| b.width().total_cmp(&a.width()));
        boxes.truncate(TURN_LINES);
        let lines = text::read(&mut self.recognizer, &self.vocabulary, page, &boxes)?;
        let sum: f32 = lines.iter().map(|line| line.confidence).sum();
        Ok(sum / lines.len().max(1) as f32)
    }

    /// The Markdown of each block. A block that only looks like a table gets
    /// a different label.
    fn blocks(
        &mut self,
        page: &Gray,
        lines: &[Line],
        groups: Vec<Group>,
    ) -> Result<Vec<(Group, String)>, ConvertError> {
        let tables = groups.iter().filter(|g| g.label == Label::Table).count();
        let mut out = Vec::with_capacity(groups.len());
        for mut group in groups {
            if group.label == Label::Table {
                let (table, modelled) = self.table(page, lines, &group)?;
                let features =
                    verify::features(page, lines, &group, table.as_ref(), modelled, tables);
                if self.verifier.is_false(&features)? {
                    group.label = verify::second_label(&group);
                } else if let Some(table) = table {
                    out.push((group, table.html()));
                    continue;
                }
            }
            let markdown = markdown(lines, &group);
            out.push((group, markdown));
        }
        Ok(out)
    }

    /// The table of a block, and whether the table models built it. A block of
    /// one line has no table unless the models find one.
    fn table(
        &mut self,
        page: &Gray,
        lines: &[Line],
        group: &Group,
    ) -> Result<(Option<Table>, bool), ConvertError> {
        if group.lines.len() < 2 {
            return Ok((None, false));
        }
        let own: Vec<&Line> = group.lines.iter().map(|&i| &lines[i]).collect();
        let modelled = table::read(
            &mut self.table_relations,
            &mut self.table_separators,
            &self.vocabulary,
            page,
            &own,
        )?;
        if modelled.is_some() {
            return Ok((modelled, true));
        }
        let cells: Vec<(Rect, String)> = own
            .iter()
            .flat_map(|line| order::cells(&self.vocabulary, line))
            .map(|cell| (cell.bbox, cell.text))
            .collect();
        Ok((Some(table::from_positions(&cells)), false))
    }
}

fn markdown(lines: &[Line], group: &Group) -> String {
    let texts = group.lines.iter().map(|&i| lines[i].text.as_str());
    match group.label {
        Label::SectionHeader => {
            let text = order::paragraph(texts);
            if text.is_empty() {
                text
            } else {
                format!("## {text}")
            }
        }
        Label::List => {
            let mut items: Vec<Vec<&str>> = Vec::new();
            for text in texts {
                match items.last_mut() {
                    Some(item) if !order::starts_item(text) => item.push(text),
                    _ => items.push(vec![text]),
                }
            }
            let items: Vec<String> = items.into_iter().map(order::paragraph).collect();
            items.join("\n")
        }
        _ => order::paragraph(texts),
    }
}

/// A page with its content upright and level.
struct Upright {
    page: Gray,
    turn: usize,
    tilt: f64,
}

impl Upright {
    /// `tilt` was measured on `preview`, before the turn.
    fn new(page: &Gray, preview: &Gray, turn: usize, tilt: f64) -> Self {
        // A half turn keeps the rows level, but after a quarter turn the
        // tilt of the rows is a new one.
        let tilt = if turn % 2 == 1 {
            detect::tilt(&preview.turned(4 - turn))
        } else {
            tilt
        };
        let tilt = if tilt.abs() >= detect::TILT_MIN {
            tilt
        } else {
            0.0
        };
        let mut page = page.turned((4 - turn) % 4);
        if tilt != 0.0 {
            page = page.rotated(tilt, Border::Replicate);
        }
        Self { page, turn, tilt }
    }

    /// A box of the upright page on the image that the caller gave.
    fn on_image(&self, b: &Rect) -> Bbox {
        let (w, h) = (self.page.w as f64, self.page.h as f64);
        let m = rotation(w / 2.0, h / 2.0, -self.tilt);
        let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)].map(|(x, y)| {
            let (x, y) = (f64::from(x), f64::from(y));
            let (x, y) = if self.tilt == 0.0 {
                (x, y)
            } else {
                (m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5])
            };
            let (x, y) = (x.clamp(0.0, w), y.clamp(0.0, h));
            match self.turn {
                0 => (x, y),
                1 => (y, w - x),
                2 => (w - x, h - y),
                _ => (h - y, x),
            }
        });
        let low = |of: fn(&(f64, f64)) -> f64| corners.iter().map(of).fold(f64::INFINITY, f64::min);
        let high =
            |of: fn(&(f64, f64)) -> f64| corners.iter().map(of).fold(f64::NEG_INFINITY, f64::max);
        let (x, y) = (low(|c| c.0), low(|c| c.1));
        Bbox {
            x: x as f32,
            y: y as f32,
            width: (high(|c| c.0) - x) as f32,
            height: (high(|c| c.1) - y) as f32,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_goes_back_to_its_place_on_the_image() {
        // A dark mark near the top left of an image that is not square.
        let mut image = Gray::filled(400, 300, 255);
        for y in 40..50 {
            for x in 30..70 {
                image.data[y * 400 + x] = 0;
            }
        }
        for turn in 0..4 {
            let page = image.turned((4 - turn) % 4);
            for tilt in [0.0, 5.0] {
                let page = page.rotated(tilt, Border::Replicate);
                let dark = |i: &usize| page.data[*i] < 128;
                let mut found: Option<Rect> = None;
                for i in (0..page.data.len()).filter(dark) {
                    let (x, y) = ((i % page.w) as f32, (i / page.w) as f32);
                    let pixel = Rect {
                        x0: x,
                        y0: y,
                        x1: x + 1.0,
                        y1: y + 1.0,
                    };
                    found = Some(found.map_or(pixel, |b| b.union(pixel)));
                }
                let Some(found) = found else {
                    panic!("the mark is on the page")
                };
                let upright = Upright { page, turn, tilt };
                let b = upright.on_image(&found);
                let (cx, cy) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
                assert!(
                    (cx - 50.0).abs() < 2.0 && (cy - 45.0).abs() < 2.0,
                    "turn {turn}, tilt {tilt}: {b:?}"
                );
            }
        }
    }

    #[test]
    fn a_page_without_text_has_no_markdown() {
        let page = IndraPage {
            blocks: vec![IndraBlock {
                label: Label::Text,
                lines: vec![IndraLine {
                    text: String::new(),
                    bbox: Bbox {
                        x: 0.0,
                        y: 0.0,
                        width: 9.0,
                        height: 9.0,
                    },
                    confidence: 0.2,
                }],
                markdown: String::new(),
            }],
            rotation: 0,
            skew: 0.0,
        };
        assert_eq!(page.markdown(), "");
        assert_eq!(page.unread_lines(), 1);
    }
}

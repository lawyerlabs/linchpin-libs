//! The reasons to check a page that was read. Confidence alone does not find
//! a wrong order, so the layout is examined too.
//!
//! The limits come from 97 real scans and 19 synthetic pages. The comment at
//! each limit gives the values of the pages nearest to it.

use super::Label;
use super::geometry::Rect;
use super::order::Group;
use super::text::Line;
use crate::ocr::Doubts;

/// A line below this confidence is probably wrong.
const LOW_CONFIDENCE: f32 = 0.8;
/// The part of the characters in such lines. Printed single pages: 0.09 at
/// most. Handwritten pages: 0.36 at least.
const UNCLEAR_PART: f32 = 0.25;
/// Two pages side by side are wider than high. The lowest value was 1.23.
const WIDE: f32 = 1.15;
/// The lines on each side of the middle of two pages.
const PAGE_LINES: usize = 5;
/// The characters of a long line. A cell of a ledger is shorter.
const LONG_LINE: usize = 25;
/// The long lines that have another long line beside them. Pages with narrow
/// columns: 14 lines and 0.20 at least. Other single pages: 5 lines at most.
const COLUMN_LINES: usize = 10;
const COLUMN_PART: f32 = 0.2;

/// Examine an upright page of `w` x `h` pixels.
pub(super) fn doubts(w: usize, h: usize, lines: &[Line], groups: &[&Group]) -> Doubts {
    let read = |line: &&Line| !line.text.trim().is_empty();
    let two_pages = two_pages(w as f32, h as f32, lines, groups);
    Doubts {
        unread: lines.len() - lines.iter().filter(read).count(),
        unclear: unclear(lines),
        two_pages,
        // The columns of two pages are the pages.
        columns: !two_pages && columns(lines),
    }
}

fn characters(line: &Line) -> usize {
    line.text.trim().chars().count()
}

fn unclear(lines: &[Line]) -> bool {
    let (mut low, mut all) = (0, 0);
    for line in lines {
        all += characters(line);
        if line.confidence < LOW_CONFIDENCE {
            low += characters(line);
        }
    }
    all > 0 && low as f32 >= UNCLEAR_PART * all as f32
}

/// Is there a gap between two pages near the middle of a wide image? A table
/// across the middle belongs to one page.
fn two_pages(w: f32, h: f32, lines: &[Line], groups: &[&Group]) -> bool {
    if w < WIDE * h {
        return false;
    }
    let areas: Vec<Rect> = groups
        .iter()
        .filter(|group| group.label == Label::Table)
        .filter_map(|group| {
            let boxes = group.lines.iter().map(|&i| lines[i].bbox);
            boxes.reduce(|all, b| all.union(b))
        })
        .collect();
    let boxes: Vec<Rect> = lines
        .iter()
        .filter(|line| characters(line) > 0)
        .map(|line| line.bbox)
        .collect();
    (40..=60u8).any(|percent| {
        let x = w * f32::from(percent) / 100.0;
        let crosses = |b: &&Rect| b.x0 < x && x < b.x1;
        areas.iter().filter(crosses).count() == 0
            && boxes.iter().filter(crosses).count() * 50 <= boxes.len()
            && boxes.iter().filter(|b| b.x1 <= x).count() >= PAGE_LINES
            && boxes.iter().filter(|b| b.x0 >= x).count() >= PAGE_LINES
    })
}

/// Do many long lines have another long line beside them? Tables count too,
/// because the engine can take narrow columns for a table.
fn columns(lines: &[Line]) -> bool {
    let long: Vec<Rect> = lines
        .iter()
        .filter(|line| characters(line) >= LONG_LINE)
        .map(|line| line.bbox)
        .collect();
    let beside = long
        .iter()
        .filter(|a| {
            let y = a.centre_y();
            long.iter()
                .any(|b| b.y0 < y && y < b.y1 && (b.x0 >= a.x1 || b.x1 <= a.x0))
        })
        .count();
    beside >= COLUMN_LINES && beside as f32 >= COLUMN_PART * long.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(x0: f32, x1: f32, row: u8, characters: usize, confidence: f32) -> Line {
        let y0 = f32::from(row) * 20.0;
        Line {
            bbox: Rect {
                x0,
                y0,
                x1,
                y1: y0 + 12.0,
            },
            text: "x".repeat(characters),
            confidence,
            tokens: Vec::new(),
        }
    }

    fn group(label: Label, lines: std::ops::Range<usize>) -> Group {
        Group {
            label,
            lines: lines.collect(),
            scores: Vec::new(),
        }
    }

    /// Two columns of 12 lines with `characters` each.
    fn side_by_side(characters: usize) -> Vec<Line> {
        (0..12)
            .flat_map(|row| {
                [
                    line(50.0, 450.0, row, characters, 0.95),
                    line(550.0, 950.0, row, characters, 0.95),
                ]
            })
            .collect()
    }

    #[test]
    fn a_plain_page_has_no_doubts() {
        let lines: Vec<Line> = (0..30)
            .map(|row| line(50.0, 950.0, row, 80, 0.95))
            .collect();
        let groups = [&group(Label::Text, 0..30)];
        assert_eq!(doubts(1000, 1400, &lines, &groups), Doubts::default());
        assert_eq!(doubts(1400, 1000, &lines, &groups), Doubts::default());
        assert_eq!(doubts(1000, 1400, &[], &[]), Doubts::default());
    }

    #[test]
    fn low_confidence_and_empty_lines_are_found() {
        let mut lines: Vec<Line> = (0..10).map(|row| line(50.0, 950.0, row, 40, 0.9)).collect();
        lines[0].confidence = 0.6;
        assert!(!doubts(1000, 1400, &lines, &[]).unclear);
        lines[1].confidence = 0.6;
        lines[2].confidence = 0.6;
        lines[9].text.clear();
        let found = doubts(1000, 1400, &lines, &[]);
        assert!(found.unclear);
        assert_eq!(found.unread, 1);
    }

    #[test]
    fn two_pages_are_found_only_in_a_wide_image() {
        let lines = side_by_side(40);
        let groups = [&group(Label::Text, 0..24)];
        let wide = doubts(1000, 700, &lines, &groups);
        assert!(wide.two_pages && !wide.columns);
        let high = doubts(1000, 1400, &lines, &groups);
        assert!(!high.two_pages && high.columns);
    }

    #[test]
    fn a_wide_ledger_is_one_page() {
        let lines = side_by_side(10);
        let ledger = [&group(Label::Table, 0..24)];
        assert_eq!(doubts(1000, 700, &lines, &ledger), Doubts::default());
    }
}

//! The Indra Tiny engine with its real models. The models and ONNX Runtime are
//! not in Git, so these tests are ignored by default. To run them:
//!
//! ```text
//! DOC_CONVERT_ORT_LIBRARY=<ONNX Runtime library> \
//! DOC_CONVERT_INDRA_MODELS=<directory of datalab-to/indra-tiny> \
//!     cargo test --release -p doc-convert --features ocr-indra -- --ignored indra
//! ```

use doc_convert::{IndraConfig, IndraEngine, IndraPage};
use image::{DynamicImage, GrayImage, Luma};

const LEDGER: [&str; 6] = [
    "<th>Date</th><th>Description</th><th>Charge</th><th>Payment</th><th>Balance</th>",
    "<td>2025-01-01</td><td>Rent</td><td>2,184.08</td><td></td><td>2,184.08</td>",
    "<td>2025-01-10</td><td>Payment by e-transfer</td><td></td><td>1,090.76</td><td>1,093.32</td>",
    "<td>2025-01-19</td><td>Late fee</td><td>405.57</td><td></td><td>1,498.89</td>",
    "<td>2025-01-28</td><td>Key deposit</td><td>75.83</td><td></td><td>1,574.72</td>",
    "<td>2025-02-06</td><td>Repair credit</td><td></td><td>392.99</td><td>1,181.73</td>",
];

fn engine() -> IndraEngine {
    let path = |name: &str| {
        std::env::var_os(name)
            .unwrap_or_else(|| panic!("set {name}"))
            .into()
    };
    IndraEngine::load(&IndraConfig {
        runtime_library: path("DOC_CONVERT_ORT_LIBRARY"),
        model_dir: path("DOC_CONVERT_INDRA_MODELS"),
        threads: 4,
    })
    .expect("the engine loads")
}

fn page(name: &str) -> GrayImage {
    image::load_from_memory(&crate::fixture(name))
        .expect("a page image")
        .into_luma8()
}

/// The page as a scanner sees it when the paper lies at an angle.
fn tilted(page: &GrayImage, degrees: f32) -> GrayImage {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (cx, cy) = (page.width() as f32 / 2.0, page.height() as f32 / 2.0);
    GrayImage::from_fn(page.width(), page.height(), |x, y| {
        let (dx, dy) = (x as f32 - cx, y as f32 - cy);
        let at = (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos);
        image::imageops::interpolate_bilinear(page, at.0, at.1).unwrap_or(Luma([255]))
    })
}

fn read(engine: &mut IndraEngine, page: GrayImage) -> IndraPage {
    let page = engine
        .read(&DynamicImage::ImageLuma8(page))
        .expect("the page is read");
    assert_eq!(page.unread_lines(), 0);
    page
}

#[test]
#[ignore = "needs the ONNX Runtime library and the Indra Tiny models"]
fn indra_reads_a_page_the_same_at_every_tilt_and_turn() {
    let mut engine = engine();
    let image = page("page_paragraphs.png");
    let words = |page: &IndraPage| -> Vec<String> {
        page.markdown()
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    };
    let level = words(&read(&mut engine, image.clone()));
    let numbers: Vec<&str> = level
        .windows(2)
        .filter(|w| w[1] == "On")
        .map(|w| w[0].as_str())
        .collect();
    assert_eq!(
        numbers,
        ["1.", "2.", "3.", "4.", "5.", "6.", "7.", "8.", "9."]
    );
    assert!(level.windows(2).any(|w| w == ["Benoît", "Côté,"]));
    for degrees in [-3.0, -2.0, -1.0, -0.5, 0.3, 0.6, 1.0, 1.3, 2.0, 3.0] {
        let page = read(&mut engine, tilted(&image, degrees));
        assert_eq!(words(&page), level, "tilt of {degrees} degrees");
    }
    for (turn, turned) in [
        (90, image::imageops::rotate90(&image)),
        (180, image::imageops::rotate180(&image)),
        (270, image::imageops::rotate270(&image)),
    ] {
        assert_eq!(
            words(&read(&mut engine, turned)),
            level,
            "turn of {turn} degrees"
        );
    }
}

#[test]
#[ignore = "needs the ONNX Runtime library and the Indra Tiny models"]
fn indra_keeps_every_cell_of_a_tilted_ledger() {
    let mut engine = engine();
    let image = page("page_ledger.png");
    for degrees in [-3.0, -1.0, 0.0, 0.6, 1.3, 3.0] {
        let text = read(&mut engine, tilted(&image, degrees)).markdown();
        let rows: Vec<&str> = text
            .lines()
            .filter_map(|l| l.strip_prefix("<tr>")?.strip_suffix("</tr>"))
            .collect();
        assert_eq!(rows, LEDGER, "tilt of {degrees} degrees");
    }
}

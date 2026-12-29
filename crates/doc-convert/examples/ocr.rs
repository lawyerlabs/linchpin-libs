//! Convert files with OCR and write one Markdown file for each. Used to
//! compare and measure the engine.
//!
//! ```text
//! cargo run --release -p doc-convert --features ocr --example ocr -- \
//!     <ONNX Runtime library> <model directory> <output directory> <file>...
//! ```

use std::path::PathBuf;
use std::time::Instant;

use doc_convert::{OcrConfig, Options, convert_with_ocr};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(library), Some(models), Some(out)) = (args.next(), args.next(), args.next()) else {
        return Err("usage: ocr <library> <models> <output directory> <file>...".into());
    };
    let config = OcrConfig {
        runtime_library: Some(library),
        model_dir: Some(models),
        threads: std::thread::available_parallelism()?.get(),
    };
    std::fs::create_dir_all(&out)?;
    let mut refused = 0;
    for path in args {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let input = std::fs::read(&path)?;
        let start = Instant::now();
        match convert_with_ocr(&input, None, &Options::default(), &config) {
            Ok(result) => {
                println!("{name}: {} ms", start.elapsed().as_millis());
                for note in &result.dropped {
                    println!("{name}: note: {}", note.message);
                }
                std::fs::write(out.join(format!("{name}.md")), result.markdown)?;
            }
            Err(error) => {
                eprintln!("{name}: {error}");
                refused += 1;
            }
        }
    }
    if refused > 0 {
        return Err(format!("{refused} files were not converted").into());
    }
    Ok(())
}

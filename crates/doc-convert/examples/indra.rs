//! Read page images with the Indra Tiny engine and write one Markdown file for
//! each. Used to compare this engine with the original Python package.
//!
//! ```text
//! cargo run --release -p doc-convert --features ocr-indra --example indra -- \
//!     <ONNX Runtime library> <model directory> <output directory> <image>...
//! ```

use std::path::PathBuf;
use std::time::Instant;

use doc_convert::{IndraConfig, IndraEngine};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(runtime_library), Some(model_dir), Some(out)) =
        (args.next(), args.next(), args.next())
    else {
        return Err("usage: indra <library> <models> <output directory> <image>...".into());
    };
    let threads = std::thread::available_parallelism()?.get();
    let mut engine = IndraEngine::load(&IndraConfig {
        runtime_library,
        model_dir,
        threads,
    })?;
    std::fs::create_dir_all(&out)?;
    let mut refused = 0;
    for path in args {
        let image = image::open(&path)?;
        let start = Instant::now();
        let name = path.file_stem().unwrap_or_default();
        let page = match engine.read(&image) {
            Ok(page) => page,
            Err(error) => {
                eprintln!("{}: {error}", name.display());
                refused += 1;
                continue;
            }
        };
        println!(
            "{}: {} ms, {} blocks, {} unread, turn {}, skew {:.1}",
            name.display(),
            start.elapsed().as_millis(),
            page.blocks.len(),
            page.unread_lines(),
            page.rotation,
            page.skew,
        );
        let file = format!("{}.md", name.to_string_lossy());
        std::fs::write(out.join(file), page.markdown())?;
    }
    if refused > 0 {
        return Err(format!("{refused} images were not read").into());
    }
    Ok(())
}

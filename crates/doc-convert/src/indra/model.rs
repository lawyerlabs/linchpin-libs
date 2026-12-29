//! The ONNX Runtime library, the model files and their sessions.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionInputValue};
use sha2::{Digest, Sha256};

use crate::ConvertError;

/// The files of `datalab-to/indra-tiny` at revision
/// `3ad0f39b22b21028792139f257a80986b51ea51b`, with their SHA-256. No other
/// file gets to ONNX Runtime.
const FILES: [(&str, &str); 8] = [
    (
        "det.onnx",
        "3b7af3238a3fdc7edb042a169b977bcc9fa24675ba89d580e0603c4ba4132c82",
    ),
    (
        "order.onnx",
        "bed19d0e6d1fdc4b536d920765efdcd68362c9a81033c1e793b39720d88b064c",
    ),
    (
        "orient.onnx",
        "1d3b50d64ac37774475db48511ae2c0e8819e0728df3af43bde4dd5138773592",
    ),
    (
        "rec.onnx",
        "b8606c991c411b4f7c95dbe0b87d4de952bcb1fe418190ddfbc53a5080d17019",
    ),
    (
        "tsr_rel.onnx",
        "587225948bd8dd39be9cdb41d932084dd35a33f16258cba2cc2609059899a0a1",
    ),
    (
        "tsr_split.onnx",
        "644528ba4c613967dad4ad2b3d7c71e59b7a193b7f785b23858d14bff9425371",
    ),
    (
        "meta.json",
        "269982c8d877324427ab90c2a99b3d07995a168e8f3873e5ef8cedcb6886e3bd",
    ),
    (
        "table_verify.json",
        "3aa1e21044109c17d46842f8306b68c4919e506840fa3a76ba071ca2c850edd9",
    ),
];

/// `ort` permits one environment in a process, for one library.
static RUNTIME: Mutex<Option<(PathBuf, Environment)>> = Mutex::new(None);

pub(super) fn engine_err(e: impl std::fmt::Display) -> ConvertError {
    ConvertError::Engine(e.to_string())
}

fn runtime(library: &Path) -> Result<Environment, ConvertError> {
    let mut runtime = RUNTIME.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((loaded, environment)) = runtime.as_ref() {
        return if loaded == library {
            Ok(environment.clone())
        } else {
            Err(engine_err(
                "a different ONNX Runtime library is already loaded in this process",
            ))
        };
    }
    let environment = ort::init_from(library)
        .map_err(engine_err)?
        .with_name("doc-convert")
        // `ort` turns this on by default. This crate sends nothing.
        .with_telemetry(false)
        .build()
        .map_err(engine_err)?;
    *runtime = Some((library.to_owned(), environment.clone()));
    Ok(environment)
}

/// The directory of the models.
pub(super) struct ModelFiles {
    dir: PathBuf,
    environment: Environment,
    threads: usize,
}

impl ModelFiles {
    pub fn open(library: &Path, dir: &Path, threads: usize) -> Result<Self, ConvertError> {
        Ok(Self {
            dir: dir.to_owned(),
            environment: runtime(library)?,
            threads: threads.max(1),
        })
    }

    /// The bytes of a model file, if they are the bytes this crate knows.
    pub fn bytes(&self, name: &str) -> Result<Vec<u8>, ConvertError> {
        checked_bytes(&self.dir, name)
    }

    pub fn session(&self, name: &str) -> Result<Session, ConvertError> {
        let bytes = self.bytes(name)?;
        let failed = |e: String| engine_err(format!("{name} did not load: {e}"));
        // The arena grows with each new batch shape, so it stays off.
        let cpu = ort::ep::CPU::default().with_arena_allocator(false).build();
        Session::builder(&self.environment)
            .map_err(|e| failed(e.to_string()))?
            .with_execution_providers([cpu])
            .map_err(|e| failed(e.to_string()))?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| failed(e.to_string()))?
            .with_intra_threads(self.threads)
            .map_err(|e| failed(e.to_string()))?
            .with_inter_threads(1)
            .map_err(|e| failed(e.to_string()))?
            .commit_from_memory(&bytes)
            .map_err(|e| failed(e.to_string()))
    }
}

fn checked_bytes(dir: &Path, name: &str) -> Result<Vec<u8>, ConvertError> {
    let expected = FILES
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, hash)| *hash)
        .ok_or_else(|| engine_err(format!("{name} is not an Indra Tiny file")))?;
    let bytes = std::fs::read(dir.join(name))
        .map_err(|e| engine_err(format!("{name} could not be read: {e}")))?;
    let actual: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if actual != expected {
        return Err(engine_err(format!(
            "{name} is not the expected version of the model file"
        )));
    }
    Ok(bytes)
}

/// An output of a model: its shape and its values.
pub(super) struct Output<T> {
    pub shape: Vec<usize>,
    pub data: Vec<T>,
}

impl<T: Copy> Output<T> {
    /// The last `N` sizes of the shape.
    pub fn sizes<const N: usize>(&self) -> Result<[usize; N], ConvertError> {
        self.shape
            .len()
            .checked_sub(N)
            .and_then(|skip| self.shape[skip..].try_into().ok())
            .ok_or_else(|| engine_err("a model gave an output with an unexpected shape"))
    }
}

pub(super) type Input = (&'static str, SessionInputValue<'static>);

pub(super) fn input<T>(
    name: &'static str,
    shape: &[usize],
    data: Vec<T>,
) -> Result<Input, ConvertError>
where
    T: ort::value::PrimitiveTensorElementType + std::fmt::Debug + Clone + 'static,
{
    let tensor = ort::value::Tensor::from_array((shape.to_vec(), data)).map_err(engine_err)?;
    Ok((name, tensor.into()))
}

pub(super) fn output<T>(
    outputs: &ort::session::SessionOutputs<'_>,
    name: &str,
) -> Result<Output<T>, ConvertError>
where
    T: ort::value::PrimitiveTensorElementType + Copy,
{
    let value = outputs
        .get(name)
        .ok_or_else(|| engine_err(format!("a model has no output {name}")))?;
    let (shape, data) = value.try_extract_tensor::<T>().map_err(engine_err)?;
    Ok(Output {
        shape: shape
            .iter()
            .map(|&n| usize::try_from(n).unwrap_or(0))
            .collect(),
        data: data.to_vec(),
    })
}

/// Run a model that has one output of interest.
pub(super) fn run_one(
    session: &mut Session,
    inputs: Vec<Input>,
    name: &str,
) -> Result<Output<f32>, ConvertError> {
    let outputs = session.run(inputs).map_err(engine_err)?;
    output(&outputs, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_model_file_is_refused() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("doc-convert-model-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("det.onnx"), b"not the model")?;
        let result = checked_bytes(&dir, "det.onnx");
        std::fs::remove_dir_all(&dir)?;
        assert!(matches!(result, Err(ConvertError::Engine(m)) if m.contains("expected version")));
        Ok(())
    }

    #[test]
    fn a_missing_or_unknown_model_file_is_refused() {
        let dir = Path::new("no-such-directory");
        assert!(checked_bytes(dir, "det.onnx").is_err());
        assert!(checked_bytes(dir, "other.onnx").is_err());
    }
}

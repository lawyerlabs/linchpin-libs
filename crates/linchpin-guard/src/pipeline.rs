//! Ordered stage pipeline. Fail-closed by default.

use crate::decision::{BlockCode, Decision};
use crate::error::GuardError;
use crate::request::GuardRequest;

/// What happens when a stage errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FailMode {
    /// Refuse the request. Default: an unexamined request must not proceed.
    #[default]
    FailClosed,
    /// Let the request through with the stage skipped.
    FailOpen,
}

/// What a stage returns.
#[derive(Debug)]
pub enum StageOutcome {
    /// Pass the (possibly rewritten) request to the next stage.
    Continue(GuardRequest),
    /// Refuse the request.
    Block(BlockCode),
}

/// One inspection step in the pipeline.
///
/// Implementations must not perform I/O or network calls; they inspect
/// and rewrite the in-memory request only. A stage that cannot decide
/// must return `Err`, which the pipeline converts per [`FailMode`].
pub trait Stage {
    fn name(&self) -> &'static str;
    fn run(&self, request: GuardRequest) -> Result<StageOutcome, GuardError>;
}

/// An ordered, fail-closed-by-default pipeline.
#[derive(Default)]
pub struct Pipeline {
    stages: Vec<Box<dyn Stage>>,
    fail_mode: FailMode,
    max_len: Option<usize>,
}

impl Pipeline {
    pub fn builder() -> PipelineBuilder {
        PipelineBuilder::default()
    }

    pub fn fail_mode(&self) -> FailMode {
        self.fail_mode
    }

    /// Run all stages in order. Returns the decision and the request as
    /// last rewritten (the original on `Block`).
    pub fn run(&self, request: GuardRequest) -> (Decision, GuardRequest) {
        if let Some(limit) = self.max_len
            && request.total_len() > limit
        {
            return (Decision::Block(BlockCode::TOO_LARGE), request);
        }
        let mut current = request;
        for stage in &self.stages {
            match stage.run(current.clone()) {
                Ok(StageOutcome::Continue(next)) => current = next,
                Ok(StageOutcome::Block(code)) => {
                    return (Decision::Block(code), current);
                }
                Err(_) => match self.fail_mode {
                    FailMode::FailClosed => {
                        return (Decision::Block(BlockCode::STAGE_ERROR), current);
                    }
                    FailMode::FailOpen => {}
                },
            }
        }
        (Decision::Allow, current)
    }
}

#[derive(Default)]
pub struct PipelineBuilder {
    stages: Vec<Box<dyn Stage>>,
    fail_mode: FailMode,
    max_len: Option<usize>,
}

impl PipelineBuilder {
    pub fn stage(mut self, stage: impl Stage + 'static) -> Self {
        self.stages.push(Box::new(stage));
        self
    }

    pub fn fail_mode(mut self, mode: FailMode) -> Self {
        self.fail_mode = mode;
        self
    }

    pub fn max_len(mut self, limit: usize) -> Self {
        self.max_len = Some(limit);
        self
    }

    pub fn build(self) -> Pipeline {
        Pipeline {
            stages: self.stages,
            fail_mode: self.fail_mode,
            max_len: self.max_len,
        }
    }
}

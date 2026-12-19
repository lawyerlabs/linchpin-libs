use linchpin_guard::{
    BlockCode, Decision, FailMode, GuardError, GuardRequest, Message, Role, Stage, StageOutcome,
};

struct PassThrough;
impl Stage for PassThrough {
    fn name(&self) -> &'static str {
        "pass_through"
    }
    fn run(&self, request: GuardRequest) -> Result<StageOutcome, GuardError> {
        Ok(StageOutcome::Continue(request))
    }
}

struct Refuser;
impl Stage for Refuser {
    fn name(&self) -> &'static str {
        "refuser"
    }
    fn run(&self, _request: GuardRequest) -> Result<StageOutcome, GuardError> {
        Ok(StageOutcome::Block(BlockCode::STAGE_REFUSED))
    }
}

struct Broken;
impl Stage for Broken {
    fn name(&self) -> &'static str {
        "broken"
    }
    fn run(&self, _request: GuardRequest) -> Result<StageOutcome, GuardError> {
        Err(GuardError("boom".to_string()))
    }
}

fn request() -> GuardRequest {
    GuardRequest::new("req-1", vec![Message::new(Role::User, "hello")])
}

#[test]
fn empty_pipeline_allows() {
    let (decision, _) = linchpin_guard::Pipeline::builder().build().run(request());
    assert_eq!(decision, Decision::Allow);
}

#[test]
fn stage_refusal_blocks() {
    let pipeline = linchpin_guard::Pipeline::builder().stage(Refuser).build();
    let (decision, _) = pipeline.run(request());
    assert_eq!(decision, Decision::Block(BlockCode::STAGE_REFUSED));
}

#[test]
fn stage_error_fails_closed_by_default() {
    let pipeline = linchpin_guard::Pipeline::builder().stage(Broken).build();
    let (decision, _) = pipeline.run(request());
    assert_eq!(decision, Decision::Block(BlockCode::STAGE_ERROR));
}

#[test]
fn fail_open_lets_request_through() {
    let pipeline = linchpin_guard::Pipeline::builder()
        .stage(Broken)
        .fail_mode(FailMode::FailOpen)
        .build();
    let (decision, _) = pipeline.run(request());
    assert_eq!(decision, Decision::Allow);
}

#[test]
fn oversize_request_is_refused_before_stages() {
    let pipeline = linchpin_guard::Pipeline::builder().max_len(2).build();
    let (decision, _) = pipeline.run(request());
    assert_eq!(decision, Decision::Block(BlockCode::TOO_LARGE));
}

#[test]
fn pass_through_preserves_request() {
    let pipeline = linchpin_guard::Pipeline::builder()
        .stage(PassThrough)
        .build();
    let (decision, out) = pipeline.run(request());
    assert_eq!(decision, Decision::Allow);
    assert_eq!(out, request());
}

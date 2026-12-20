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
fn fail_mode_defaults_to_fail_closed_and_reports_builder_setting() {
    assert_eq!(
        linchpin_guard::Pipeline::builder().build().fail_mode(),
        FailMode::FailClosed
    );
    assert_eq!(
        linchpin_guard::Pipeline::builder()
            .fail_mode(FailMode::FailOpen)
            .build()
            .fail_mode(),
        FailMode::FailOpen
    );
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

struct RefuseToolResults;

impl Stage for RefuseToolResults {
    fn name(&self) -> &'static str {
        "refuse_tool_results"
    }

    fn run(&self, request: GuardRequest) -> Result<StageOutcome, GuardError> {
        if request
            .messages
            .iter()
            .any(|message| message.role == Role::Tool)
        {
            return Ok(StageOutcome::Block(BlockCode::STAGE_REFUSED));
        }
        Ok(StageOutcome::Continue(request))
    }
}

#[test]
fn stages_can_distinguish_tool_results_from_user_text() {
    let user_request = request();
    let mut tool_request = user_request.clone();
    tool_request.messages[0].role = Role::Tool;

    let pipeline = linchpin_guard::Pipeline::builder()
        .stage(PassThrough)
        .stage(RefuseToolResults)
        .build();
    let (decision, _) = pipeline.run(user_request);
    assert_eq!(decision, Decision::Allow);
    let (decision, _) = pipeline.run(tool_request.clone());
    assert_eq!(decision, Decision::Block(BlockCode::STAGE_REFUSED));

    let pass_through = linchpin_guard::Pipeline::builder()
        .stage(PassThrough)
        .build();
    let (decision, forwarded) = pass_through.run(tool_request.clone());
    assert_eq!(decision, Decision::Allow);
    assert_eq!(forwarded, tool_request);
}

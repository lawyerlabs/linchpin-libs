use linchpin_mcp_client::{Admission, tools::*};
use serde_json::{Value, json};
use std::future::Future;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::task::{Context, Poll, Waker};

fn run<F: Future>(future: F) -> F::Output {
    let waker = Waker::noop();
    let mut context = Context::from_waker(waker);
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut context) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("fixture future must be ready"),
    }
}

#[derive(Clone)]
struct Gate(Arc<AtomicBool>);
impl ToolGate for Gate {
    fn check(&self, server: &str, tool: Option<&str>) -> Admission {
        if self.0.load(Ordering::SeqCst) && server == "manual" && tool != Some("delete") {
            Admission::Allowed
        } else {
            Admission::Denied
        }
    }
}

struct Validator;
impl SchemaValidator for Validator {
    fn validate(&self, schema: &Value, args: &Value) -> bool {
        // This fixture recognizes this one schema. A real host needs a full validator.
        schema == &json!({"type":"object","required":["query"]})
            && args.get("query").and_then(Value::as_str).is_some()
    }
}

#[derive(Clone)]
struct Dispatcher {
    calls: Arc<AtomicUsize>,
    permitted: Arc<AtomicBool>,
    revoke_during_call: bool,
    disconnect: bool,
    cycle: bool,
    empty_cursor: bool,
    tool_error: bool,
    invalid_schema: bool,
    huge_response: bool,
}
impl ToolDispatch for Dispatcher {
    async fn list_page(&self, _: &str, cursor: Option<&str>) -> Result<ToolPage, ToolError> {
        if self.disconnect {
            return Err(ToolError::Unavailable);
        }
        let schema = if self.invalid_schema {
            json!({"type":"string"})
        } else {
            json!({"type":"object","required":["query"]})
        };
        let name = if cursor.is_some() { "lookup" } else { "delete" };
        Ok(ToolPage {
            tools: vec![AdvertisedTool {
                name: name.into(),
                description: None,
                input_schema: schema,
            }],
            next_cursor: if cursor.is_none() || self.cycle {
                Some(if self.empty_cursor { "" } else { "next" }.into())
            } else {
                None
            },
        })
    }
    async fn call(&self, _: &str, _: &str, _: Value) -> Result<ToolResponse, ToolError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.revoke_during_call {
            self.permitted.store(false, Ordering::SeqCst);
        }
        if self.disconnect {
            return Err(ToolError::Unavailable);
        }
        Ok(ToolResponse {
            content: if self.huge_response {
                json!({"result":"x".repeat(2048)})
            } else {
                json!({"result":"example"})
            },
            is_error: self.tool_error,
        })
    }
}

type TestClient = Client<Dispatcher, Gate, Validator>;
fn fixture() -> (TestClient, Dispatcher) {
    let permitted = Arc::new(AtomicBool::new(true));
    let dispatch = Dispatcher {
        calls: Arc::new(AtomicUsize::new(0)),
        permitted: permitted.clone(),
        revoke_during_call: false,
        disconnect: false,
        cycle: false,
        empty_cursor: false,
        tool_error: false,
        invalid_schema: false,
        huge_response: false,
    };
    (
        Client::new(
            dispatch.clone(),
            Gate(permitted),
            Validator,
            Limits {
                pages: 3,
                tools: 3,
                bytes: 1024,
            },
        )
        .unwrap(),
        dispatch,
    )
}

#[test]
fn paginated_schema_discovery_filters_tools_and_validates_before_dispatch() {
    let (client, dispatch) = fixture();
    let found = run(client.discover("manual")).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name(), "lookup");
    assert_eq!(found[0].server(), "manual");
    assert_eq!(found[0].input_schema()["required"][0], "query");
    assert_eq!(
        run(client.call(&found[0], json!({}))),
        Err(ToolError::InvalidArguments)
    );
    assert_eq!(dispatch.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        run(client.call(&found[0], json!({"query":"valve"}))).unwrap()["result"],
        "example"
    );
    assert_eq!(dispatch.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn connection_handles_do_not_cross_consumers_and_revocation_blocks_disclosure() {
    let (first, _) = fixture();
    let (second, second_dispatch) = fixture();
    let tool = run(first.discover("manual")).unwrap().remove(0);
    let second_tool = run(second.discover("manual")).unwrap().remove(0);
    assert_eq!(
        run(second.call(&tool, json!({"query":"x"}))),
        Err(ToolError::Denied)
    );
    assert_eq!(second_dispatch.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        run(second.call(&second_tool, json!({"query":"own context"}))).unwrap()["result"],
        "example"
    );
    assert_eq!(second_dispatch.calls.load(Ordering::SeqCst), 1);
    let (_, mut dispatch) = fixture();
    dispatch.revoke_during_call = true;
    let gate = Gate(dispatch.permitted.clone());
    let client = Client::new(
        dispatch.clone(),
        gate,
        Validator,
        Limits {
            pages: 3,
            tools: 3,
            bytes: 1024,
        },
    )
    .unwrap();
    let tool = run(client.discover("manual")).unwrap().remove(0);
    assert_eq!(
        run(client.call(&tool, json!({"query":"x"}))),
        Err(ToolError::Denied)
    );
    assert_eq!(dispatch.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        run(client.call(&tool, json!({"query":"x"}))),
        Err(ToolError::Denied)
    );
    assert_eq!(dispatch.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn disconnected_repeated_cursors_and_bounds_fail_closed() {
    let (_, mut dispatch) = fixture();
    dispatch.disconnect = true;
    let client = Client::new(
        dispatch.clone(),
        Gate(dispatch.permitted.clone()),
        Validator,
        Limits {
            pages: 3,
            tools: 3,
            bytes: 1024,
        },
    )
    .unwrap();
    assert!(matches!(
        run(client.discover("manual")),
        Err(ToolError::Unavailable)
    ));
    dispatch.disconnect = false;
    dispatch.cycle = true;
    let client = Client::new(
        dispatch.clone(),
        Gate(dispatch.permitted.clone()),
        Validator,
        Limits {
            pages: 3,
            tools: 3,
            bytes: 1024,
        },
    )
    .unwrap();
    assert!(matches!(
        run(client.discover("manual")),
        Err(ToolError::InvalidResponse)
    ));
    dispatch.cycle = false;
    let client = Client::new(
        dispatch.clone(),
        Gate(dispatch.permitted.clone()),
        Validator,
        Limits {
            pages: 1,
            tools: 3,
            bytes: 1024,
        },
    )
    .unwrap();
    assert!(matches!(
        run(client.discover("manual")),
        Err(ToolError::Limit)
    ));
    let client = Client::new(
        dispatch.clone(),
        Gate(dispatch.permitted.clone()),
        Validator,
        Limits {
            pages: 3,
            tools: 1,
            bytes: 1024,
        },
    )
    .unwrap();
    assert!(matches!(
        run(client.discover("manual")),
        Err(ToolError::Limit)
    ));
    let client = Client::new(
        dispatch.clone(),
        Gate(dispatch.permitted.clone()),
        Validator,
        Limits {
            pages: 3,
            tools: 3,
            bytes: 8,
        },
    )
    .unwrap();
    assert!(matches!(
        run(client.discover("manual")),
        Err(ToolError::Limit)
    ));
    assert!(matches!(
        run(client.discover("other")),
        Err(ToolError::Denied)
    ));
}

#[test]
fn empty_cursor_is_a_valid_page_token() {
    let (_, mut dispatch) = fixture();
    dispatch.empty_cursor = true;
    let client = Client::new(
        dispatch.clone(),
        Gate(dispatch.permitted.clone()),
        Validator,
        Limits {
            pages: 3,
            tools: 3,
            bytes: 1024,
        },
    )
    .unwrap();
    let tools = run(client.discover("manual")).unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name(), "lookup");
}

#[test]
fn invalid_schema_oversized_arguments_and_tool_failures_are_not_results() {
    let (_, mut dispatch) = fixture();
    dispatch.invalid_schema = true;
    let new_client = |d: &Dispatcher| {
        Client::new(
            d.clone(),
            Gate(d.permitted.clone()),
            Validator,
            Limits {
                pages: 3,
                tools: 3,
                bytes: 1024,
            },
        )
        .unwrap()
    };
    assert!(matches!(
        run(new_client(&dispatch).discover("manual")),
        Err(ToolError::InvalidResponse)
    ));
    dispatch.invalid_schema = false;
    dispatch.tool_error = true;
    let client = new_client(&dispatch);
    let tool = run(client.discover("manual")).unwrap().remove(0);
    assert_eq!(
        run(client.call(&tool, json!({"query":"x".repeat(2048)}))),
        Err(ToolError::Limit)
    );
    assert_eq!(dispatch.calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        run(client.call(&tool, json!({"query":"x"}))),
        Err(ToolError::ToolFailed)
    );
    dispatch.tool_error = false;
    dispatch.huge_response = true;
    let client = new_client(&dispatch);
    let tool = run(client.discover("manual")).unwrap().remove(0);
    assert_eq!(
        run(client.call(&tool, json!({"query":"x"}))),
        Err(ToolError::Limit)
    );
}

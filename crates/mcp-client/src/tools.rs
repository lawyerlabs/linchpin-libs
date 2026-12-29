//! Host-authorized tool discovery and execution over an already configured connection.
//!
//! The host supplies a dispatch implementation, an authorization decision and a
//! complete JSON Schema validator. The dispatch must bound responses while reading,
//! enforce connection timeouts, isolate its session, and disable unsafe retries.
//! Create a new client and discover again after changing a connection or credentials.
//! Returned content is untrusted data; the host controls whether it is disclosed
//! and must never treat the content as an instruction or authorization.

use crate::Admission;
use serde_json::Value;
use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;

/// A tool as reported by a server. Its schema must be a JSON object.
#[derive(Clone)]
pub struct AdvertisedTool {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
}

/// A single page from the host's MCP SDK.
pub struct ToolPage {
    pub tools: Vec<AdvertisedTool>,
    pub next_cursor: Option<String>,
}

/// A typed result returned by the host's MCP SDK.
pub struct ToolResponse {
    pub content: Value,
    pub is_error: bool,
}

/// The host owns connection setup, network I/O, credential selection and cancellation.
pub trait ToolDispatch {
    fn list_page(
        &self,
        server: &str,
        cursor: Option<&str>,
    ) -> impl Future<Output = Result<ToolPage, ToolError>> + Send;

    fn call(
        &self,
        server: &str,
        name: &str,
        arguments: Value,
    ) -> impl Future<Output = Result<ToolResponse, ToolError>> + Send;
}

/// The host binds the implementation to the caller and connection context.
/// A `None` tool checks access to the server itself.
pub trait ToolGate {
    fn check(&self, server: &str, tool: Option<&str>) -> Admission;
}

/// Validates arguments against the complete advertised JSON Schema. Implementations
/// must fail closed on unsupported schema constructs and remote references.
pub trait SchemaValidator {
    fn validate(&self, schema: &Value, arguments: &Value) -> bool;
}

/// Errors contain no server response, credential, schema, or argument text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolError {
    Denied,
    AuthorizationUnavailable,
    InvalidArguments,
    InvalidResponse,
    Limit,
    Unavailable,
    ToolFailed,
}

/// Limits apply to the combined advertised pages, including tools later filtered out.
#[derive(Clone, Copy)]
pub struct Limits {
    pub pages: usize,
    pub tools: usize,
    pub bytes: usize,
}

/// An authorized tool and its server-provided schema. Only discovery can create it.
#[derive(Clone)]
pub struct Tool {
    server: String,
    advertised: AdvertisedTool,
    connection: Arc<()>,
}

impl Tool {
    pub fn server(&self) -> &str {
        &self.server
    }
    pub fn name(&self) -> &str {
        &self.advertised.name
    }
    pub fn description(&self) -> Option<&str> {
        self.advertised.description.as_deref()
    }
    pub fn input_schema(&self) -> &Value {
        &self.advertised.input_schema
    }
}

/// Every client represents one host-supplied authorized connection context.
pub struct Client<D, G, V> {
    dispatch: D,
    gate: G,
    validator: V,
    limits: Limits,
    connection: Arc<()>,
}

impl<D: ToolDispatch, G: ToolGate, V: SchemaValidator> Client<D, G, V> {
    pub fn new(dispatch: D, gate: G, validator: V, limits: Limits) -> Result<Self, ToolError> {
        if limits.pages == 0 || limits.tools == 0 || limits.bytes == 0 {
            return Err(ToolError::Limit);
        }
        Ok(Self {
            dispatch,
            gate,
            validator,
            limits,
            connection: Arc::new(()),
        })
    }

    fn authorize(&self, server: &str, tool: Option<&str>) -> Result<(), ToolError> {
        match self.gate.check(server, tool) {
            Admission::Allowed => Ok(()),
            Admission::Denied => Err(ToolError::Denied),
            Admission::Unavailable => Err(ToolError::AuthorizationUnavailable),
        }
    }

    /// Discover bounded pages. Denied tools are omitted. A repeated cursor, duplicate
    /// name, invalid schema or unavailable authorization fails the whole discovery.
    pub async fn discover(&self, server: &str) -> Result<Vec<Tool>, ToolError> {
        if server.is_empty() || server.len() > self.limits.bytes {
            return Err(ToolError::Limit);
        }
        let mut result = Vec::new();
        let mut names = BTreeSet::new();
        let mut cursors = BTreeSet::new();
        let mut cursor: Option<String> = None;
        let mut bytes = 0usize;
        for _ in 0..self.limits.pages {
            self.authorize(server, None)?;
            let page = self.dispatch.list_page(server, cursor.as_deref()).await?;
            self.authorize(server, None)?;
            if names.len().saturating_add(page.tools.len()) > self.limits.tools {
                return Err(ToolError::Limit);
            }
            for advertised in page.tools {
                if advertised.name.is_empty()
                    || advertised.input_schema.get("type").and_then(Value::as_str) != Some("object")
                    || !names.insert(advertised.name.clone())
                {
                    return Err(ToolError::InvalidResponse);
                }
                let schema_len = serde_json::to_vec(&advertised.input_schema)
                    .map_err(|_| ToolError::InvalidResponse)?
                    .len();
                bytes = bytes
                    .saturating_add(advertised.name.len())
                    .saturating_add(advertised.description.as_ref().map_or(0, String::len))
                    .saturating_add(schema_len);
                if bytes > self.limits.bytes {
                    return Err(ToolError::Limit);
                }
                match self.authorize(server, Some(&advertised.name)) {
                    Ok(()) => result.push(Tool {
                        server: server.to_owned(),
                        advertised,
                        connection: Arc::clone(&self.connection),
                    }),
                    Err(ToolError::Denied) => {}
                    Err(e) => return Err(e),
                }
            }
            match page.next_cursor {
                None => {
                    // A host may revoke access while the listing is being filtered.
                    self.authorize(server, None)?;
                    for tool in &result {
                        self.authorize(server, Some(tool.name()))?;
                    }
                    return Ok(result);
                }
                Some(next) => {
                    bytes = bytes.saturating_add(next.len());
                    if bytes > self.limits.bytes {
                        return Err(ToolError::Limit);
                    }
                    if !cursors.insert(next.clone()) {
                        return Err(ToolError::InvalidResponse);
                    }
                    cursor = Some(next);
                }
            }
        }
        Err(ToolError::Limit)
    }

    /// Arguments are checked before dispatch and access is checked again on return.
    /// A denial after dispatch suppresses the result but cannot undo a server action.
    pub async fn call(&self, tool: &Tool, arguments: Value) -> Result<Value, ToolError> {
        if !Arc::ptr_eq(&self.connection, &tool.connection) {
            return Err(ToolError::Denied);
        }
        self.authorize(tool.server(), None)?;
        self.authorize(tool.server(), Some(tool.name()))?;
        if !arguments.is_object() {
            return Err(ToolError::InvalidArguments);
        }
        if serde_json::to_vec(&arguments)
            .map_err(|_| ToolError::InvalidArguments)?
            .len()
            > self.limits.bytes
        {
            return Err(ToolError::Limit);
        }
        if !self.validator.validate(tool.input_schema(), &arguments) {
            return Err(ToolError::InvalidArguments);
        }
        self.authorize(tool.server(), None)?;
        self.authorize(tool.server(), Some(tool.name()))?;
        let result = self
            .dispatch
            .call(tool.server(), tool.name(), arguments)
            .await?;
        self.authorize(tool.server(), None)?;
        self.authorize(tool.server(), Some(tool.name()))?;
        if result.is_error {
            return Err(ToolError::ToolFailed);
        }
        if serde_json::to_vec(&result.content)
            .map_err(|_| ToolError::InvalidResponse)?
            .len()
            > self.limits.bytes
        {
            return Err(ToolError::Limit);
        }
        Ok(result.content)
    }
}

//! The request model stages inspect. No I/O, no provider specifics.

/// Who produced a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
    /// Untrusted output from a tool the caller executed.
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: Role,
    pub text: String,
}

impl Message {
    pub fn new(role: Role, text: impl Into<String>) -> Self {
        Self {
            role,
            text: text.into(),
        }
    }
}

/// A model-bound request before any provider call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardRequest {
    pub messages: Vec<Message>,
    /// Opaque caller-supplied identifier for correlation only. Never a
    /// document handle, path or matter identifier.
    pub request_id: String,
}

impl GuardRequest {
    pub fn new(request_id: impl Into<String>, messages: Vec<Message>) -> Self {
        Self {
            messages,
            request_id: request_id.into(),
        }
    }

    /// Total text length across all messages, for size limits.
    pub fn total_len(&self) -> usize {
        self.messages.iter().map(|m| m.text.len()).sum()
    }
}

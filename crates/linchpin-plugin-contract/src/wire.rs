//! Version 2 form actions and typed results.

use std::{collections::BTreeMap, fmt, marker::PhantomData};

use chrono::DateTime;
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};

use crate::manifest::{Control, Effect, Manifest, ResultKind, RowField};

const MAX_BYTES: usize = 64 * 1024;
const MAX_TEXT_BYTES: usize = 4 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum WireError {
    TooLarge,
    InvalidFormat { line: usize, column: usize },
    UnsupportedVersion,
    OperationMismatch,
    InvalidInputs,
    StatusMismatch,
    ResultMismatch,
    InvalidSource,
}

fn parse<'a, T: Deserialize<'a>>(raw: &'a [u8]) -> Result<T, WireError> {
    if raw.len() > MAX_BYTES {
        return Err(WireError::TooLarge);
    }
    serde_json::from_slice(raw).map_err(|error| WireError::InvalidFormat {
        line: error.line(),
        column: error.column(),
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    version: u32,
    pub operation: String,
    #[serde(deserialize_with = "unique_map")]
    pub inputs: BTreeMap<String, Input>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Input {
    Text(String),
    Rows(Vec<Row>),
}

#[derive(Debug, Deserialize)]
pub struct Row(#[serde(deserialize_with = "unique_map")] pub BTreeMap<String, String>);

fn unique_map<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Unique<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Unique<T> {
        type Value = BTreeMap<String, T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object with unique input IDs")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if out.insert(key, value).is_some() {
                    return Err(de::Error::custom("duplicate input ID"));
                }
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique(PhantomData))
}

pub fn parse_request(
    bytes: &[u8],
    manifest: &Manifest,
    action_id: &str,
) -> Result<Request, WireError> {
    let action = manifest
        .action(action_id)
        .ok_or(WireError::OperationMismatch)?;
    let request: Request = parse(bytes)?;
    if request.version != 2 {
        return Err(WireError::UnsupportedVersion);
    }
    if request.operation != action.operation() {
        return Err(WireError::OperationMismatch);
    }
    if request.inputs.len() != action.inputs().len()
        || !action.inputs().iter().all(|id| {
            let Some(value) = request.inputs.get(id) else {
                return false;
            };
            manifest
                .pane()
                .iter()
                .any(|control| match (control, value) {
                    (Control::Text { id: field, .. }, Input::Text(text)) => {
                        field == id && text.len() <= MAX_TEXT_BYTES
                    }
                    (
                        Control::Choice {
                            id: field, options, ..
                        },
                        Input::Text(text),
                    ) => field == id && options.iter().any(|option| option.id == *text),
                    (
                        Control::Rows {
                            id: field,
                            max_rows,
                            fields,
                            ..
                        },
                        Input::Rows(rows),
                    ) => {
                        field == id
                            && rows.len() <= usize::from(*max_rows)
                            && rows.iter().all(|row| {
                                row.0.len() == fields.len()
                                    && fields.iter().all(|field| match field {
                                        RowField::Text { id, .. } => row
                                            .0
                                            .get(id)
                                            .is_some_and(|text| text.len() <= MAX_TEXT_BYTES),
                                        RowField::Choice { id, options, .. } => {
                                            row.0.get(id).is_some_and(|text| {
                                                options.iter().any(|option| option.id == *text)
                                            })
                                        }
                                    })
                            })
                    }
                    _ => false,
                })
        })
    {
        return Err(WireError::InvalidInputs);
    }
    Ok(request)
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Envelope {
    Success(Success),
    Failure(Failure),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Success {
    version: u32,
    result: WireResult,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Failure {
    version: u32,
    error: ErrorBody,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ErrorBody {
    code: ErrorCode,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidInput,
    NotAuthorized,
    OperationUnavailable,
    NotFound,
    Rejected,
    Unavailable,
    SetupRequired,
}

#[derive(Debug)]
pub enum Response {
    Success(WireResult),
    Failure(ErrorCode),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum WireResult {
    #[serde(rename = "status/v1")]
    Status { status: Status },
    #[serde(rename = "card/v1")]
    Card {
        title: String,
        fields: Vec<Field>,
        sections: Vec<Section>,
        source: Source,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Accepted,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub label: String,
    pub items: Vec<Item>,
    pub truncated: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub text: String,
    pub url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub name: String,
    pub operation: String,
    pub fetched_at: String,
}

pub fn parse_response(
    status: u16,
    bytes: &[u8],
    result_kind: ResultKind,
    operation: &str,
    approved_link_hosts: &[String],
) -> Result<Response, WireError> {
    match parse(bytes)? {
        Envelope::Success(Success {
            version: 2,
            mut result,
        }) if status == 200 => {
            match (&mut result, result_kind) {
                (WireResult::Status { .. }, ResultKind::StatusV1) => {}
                (
                    WireResult::Card {
                        source, sections, ..
                    },
                    ResultKind::CardV1,
                ) => {
                    if source.name.trim().is_empty()
                        || source.operation != operation
                        || DateTime::parse_from_rfc3339(&source.fetched_at).is_err()
                    {
                        return Err(WireError::InvalidSource);
                    }
                    for item in sections.iter_mut().flat_map(|section| &mut section.items) {
                        if item.url.as_ref().is_some_and(|raw| {
                            !url::Url::parse(raw).is_ok_and(|url| {
                                url.scheme() == "https"
                                    && url.username().is_empty()
                                    && url.password().is_none()
                                    && url.host_str().is_some_and(|host| {
                                        approved_link_hosts.iter().any(|approved| approved == host)
                                    })
                            })
                        }) {
                            item.url = None;
                        }
                    }
                }
                _ => return Err(WireError::ResultMismatch),
            }
            Ok(Response::Success(result))
        }
        Envelope::Failure(Failure { version: 2, error }) => {
            if !matches!(
                (status, &error.code),
                (400, ErrorCode::InvalidInput)
                    | (401 | 403, ErrorCode::NotAuthorized)
                    | (404, ErrorCode::OperationUnavailable | ErrorCode::NotFound)
                    | (409, ErrorCode::Rejected)
                    | (503, ErrorCode::Unavailable | ErrorCode::SetupRequired)
            ) {
                return Err(WireError::StatusMismatch);
            }
            Ok(Response::Failure(error.code))
        }
        Envelope::Success(Success { version: 2, .. }) => Err(WireError::StatusMismatch),
        _ => Err(WireError::UnsupportedVersion),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum IncompleteOutcome {
    NoResult,
    Unknown,
}

pub fn incomplete_outcome(effect: Effect) -> IncompleteOutcome {
    match effect {
        Effect::Read => IncompleteOutcome::NoResult,
        Effect::Write => IncompleteOutcome::Unknown,
    }
}

//! External Plugins manifest validation. Ported from linchpin-dev firm_apps.rs at f01177f.

use std::collections::BTreeSet;

use serde::Deserialize;

use crate::app::AppPlugin;

pub(crate) const MAX_MANIFEST_BYTES: usize = 32 * 1024;
pub(crate) const SCHEMA: u32 = 2;

/// A parsed package contribution. It must still pass separate deployment policy checks.
#[derive(Debug)]
pub struct Manifest(Package);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    schema: u32,
    id: String,
    version: String,
    label: String,
    service: String,
    apps: Vec<App>,
    backend: Backend,
    link_hosts: Vec<String>,
    pane: Vec<Control>,
    actions: Vec<Action>,
}

/// Only an app plugin has a `type`. Used to give its refusal a specific error.
#[derive(Deserialize)]
struct Kind {
    r#type: String,
}

/// Declarative pane controls. No control can read the editor or submit on change.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Control {
    Text {
        id: String,
        label: String,
    },
    Choice {
        id: String,
        label: String,
        options: Vec<ChoiceOption>,
    },
    Rows {
        id: String,
        label: String,
        max_rows: u8,
        fields: Vec<RowField>,
    },
    Button {
        label: String,
        action: String,
    },
    Status {
        label: String,
        action: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RowField {
    Text {
        id: String,
        label: String,
    },
    Choice {
        id: String,
        label: String,
        options: Vec<ChoiceOption>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceOption {
    pub id: String,
    pub label: String,
}

/// The only operation inputs are explicitly named form fields.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    id: String,
    operation: String,
    inputs: Vec<String>,
    result: ResultKind,
    effect: Effect,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
pub enum ResultKind {
    #[serde(rename = "status/v1")]
    StatusV1,
    #[serde(rename = "card/v1")]
    CardV1,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum App {
    Plugins,
    Sign,
    Share,
    Draft,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Read,
    Write,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Backend {
    Existing {
        secrets: Vec<Secret>,
    },
    Container {
        image: String,
        port: u16,
        egress: Vec<String>,
        secrets: Vec<Secret>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Secret {
    pub id: String,
    pub label: String,
    pub required: bool,
}

impl Backend {
    fn valid(&self) -> bool {
        let secrets = match self {
            Self::Existing { secrets } => secrets,
            Self::Container {
                image,
                port,
                egress,
                secrets,
            } => {
                if *port == 0
                    || !image.rsplit_once("@sha256:").is_some_and(|(name, digest)| {
                        !name.is_empty()
                            && !name.contains('@')
                            && name.bytes().all(|b| {
                                b.is_ascii_alphanumeric()
                                    || matches!(b, b'.' | b'-' | b'_' | b'/' | b':')
                            })
                            && !name
                                .rsplit('/')
                                .next()
                                .is_some_and(|part| part.contains(':'))
                            && digest.len() == 64
                            && digest
                                .bytes()
                                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                    })
                    || !hosts_valid(egress)
                {
                    return false;
                }
                secrets
            }
        };
        let mut seen = BTreeSet::new();
        secrets
            .iter()
            .all(|secret| insert_field(&mut seen, &secret.id, &secret.label))
    }
}

fn hosts_valid(hosts: &[String]) -> bool {
    let mut seen = BTreeSet::new();
    hosts.iter().all(|host| {
        host.len() <= 253
            && host.split('.').all(|part| {
                !part.is_empty()
                    && part.len() <= 63
                    && !part.starts_with('-')
                    && !part.ends_with('-')
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
            && seen.insert(host)
    })
}

/// Diagnostics intentionally exclude package content, including invalid string values.
#[derive(Debug, PartialEq, Eq)]
pub enum ManifestError {
    TooLarge,
    InvalidFormat {
        line: usize,
        column: usize,
    },
    UnsupportedSchema,
    /// An app plugin comes only with a signed Linchpin release, never through this reader.
    AppPluginNotAllowed,
    InvalidField(&'static str),
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        let manifest: Package = serde_json::from_slice(bytes).map_err(|error| {
            if serde_json::from_slice::<Kind>(bytes).is_ok_and(|kind| kind.r#type == "app") {
                return ManifestError::AppPluginNotAllowed;
            }
            ManifestError::InvalidFormat {
                line: error.line(),
                column: error.column(),
            }
        })?;
        if manifest.schema != SCHEMA {
            return Err(ManifestError::UnsupportedSchema);
        }
        manifest.validate()?;
        Ok(Self(manifest))
    }
}

impl Package {
    fn validate(&self) -> Result<(), ManifestError> {
        use ManifestError::InvalidField;
        if !identifier(&self.id) || AppPlugin::from_package_id(&self.id).is_some() {
            return Err(InvalidField("id"));
        }
        if !identifier(&self.service) {
            return Err(InvalidField("service"));
        }
        if !label(&self.label) {
            return Err(InvalidField("label"));
        }
        if !version(&self.version) {
            return Err(InvalidField("version"));
        }
        if self.apps.is_empty()
            || self.apps.iter().copied().collect::<BTreeSet<_>>().len() != self.apps.len()
        {
            return Err(InvalidField("apps"));
        }
        if !self.backend.valid() {
            return Err(InvalidField("backend"));
        }
        if !hosts_valid(&self.link_hosts) {
            return Err(InvalidField("link_hosts"));
        }
        let mut fields = BTreeSet::new();
        let mut buttons = BTreeSet::new();
        let mut statuses = BTreeSet::new();
        for control in &self.pane {
            match control {
                Control::Text { id, label: text } if insert_field(&mut fields, id, text) => {}
                Control::Choice {
                    id,
                    label: text,
                    options,
                } if choices_valid(options) && insert_field(&mut fields, id, text) => {}
                Control::Rows {
                    id,
                    label: text,
                    max_rows,
                    fields: columns,
                } if (1..=32).contains(max_rows)
                    && row_fields_valid(columns)
                    && insert_field(&mut fields, id, text) => {}
                Control::Status {
                    label: text,
                    action,
                } if label(text) && identifier(action) => {
                    statuses.insert(action.as_str());
                }
                Control::Button {
                    label: text,
                    action,
                } if label(text) && identifier(action) => {
                    buttons.insert(action.as_str());
                }
                _ => return Err(InvalidField("pane")),
            }
        }
        let mut actions = BTreeSet::new();
        for action in &self.actions {
            if !identifier(&action.id)
                || !actions.insert(action.id.as_str())
                || !identifier(&action.operation)
            {
                return Err(InvalidField("actions"));
            }
            let mut inputs = BTreeSet::new();
            if action
                .inputs
                .iter()
                .any(|input| !fields.contains(input.as_str()) || !inputs.insert(input.as_str()))
            {
                return Err(InvalidField("actions.inputs"));
            }
        }
        if buttons.is_empty() || buttons != actions || !statuses.is_subset(&actions) {
            return Err(InvalidField("pane.action"));
        }
        Ok(())
    }
}

impl Manifest {
    pub fn id(&self) -> &str {
        &self.0.id
    }

    pub fn label(&self) -> &str {
        &self.0.label
    }

    pub fn version(&self) -> &str {
        &self.0.version
    }

    pub fn service(&self) -> &str {
        &self.0.service
    }

    pub fn apps(&self) -> &[App] {
        &self.0.apps
    }

    pub fn backend(&self) -> &Backend {
        &self.0.backend
    }

    pub fn link_hosts(&self) -> &[String] {
        &self.0.link_hosts
    }

    pub fn actions(&self) -> &[Action] {
        &self.0.actions
    }

    pub fn pane(&self) -> &[Control] {
        &self.0.pane
    }

    pub fn action(&self, id: &str) -> Option<&Action> {
        self.0.actions.iter().find(|action| action.id == id)
    }
}

impl Action {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn effect(&self) -> Effect {
        self.effect
    }

    pub fn operation(&self) -> &str {
        &self.operation
    }

    pub fn inputs(&self) -> &[String] {
        &self.inputs
    }

    pub fn result(&self) -> ResultKind {
        self.result
    }
}

fn insert_field<'a>(fields: &mut BTreeSet<&'a str>, id: &'a str, text: &str) -> bool {
    label(text) && identifier(id) && fields.insert(id)
}

fn row_fields_valid(fields: &[RowField]) -> bool {
    let mut ids = BTreeSet::new();
    !fields.is_empty()
        && fields.iter().all(|field| match field {
            RowField::Text { id, label } => insert_field(&mut ids, id, label),
            RowField::Choice { id, label, options } => {
                choices_valid(options) && insert_field(&mut ids, id, label)
            }
        })
}

fn choices_valid(options: &[ChoiceOption]) -> bool {
    let mut ids = BTreeSet::new();
    !options.is_empty()
        && options
            .iter()
            .all(|option| insert_field(&mut ids, &option.id, &option.label))
}

fn identifier(value: &str) -> bool {
    value.len() <= 64
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

pub(crate) fn version(value: &str) -> bool {
    let parts: Vec<_> = value.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| part.parse::<u32>().is_ok() && part.bytes().all(|b| b.is_ascii_digit()))
}

pub(crate) fn label(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

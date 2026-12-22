//! Approval matching, ported from the firm-app approval checks at 1fc88d62a.
//! The caller owns policy provenance, approval lifetime, and staff access.

use serde::Deserialize;

use crate::{Backend, Effect, Manifest, ManifestError, sha256_hex};

#[derive(Debug, PartialEq, Eq)]
pub enum ApprovalError {
    InvalidManifest(ManifestError),
    InvalidApproval,
    PackageMismatch,
    BackendMismatch,
    ActionMismatch,
    HostsMismatch,
    KeysMismatch,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    schema: u32,
    package_id: String,
    manifest_sha256: String,
    grants: Vec<Grant>,
    backend: ApprovedBackend,
    egress: Vec<String>,
    link_hosts: Vec<String>,
    key_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    action: String,
    operation: String,
    inputs: Vec<String>,
    effect: Effect,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum ApprovedBackend {
    Existing { destination: String },
    Container { image_digest: String },
}

/// Match a trusted approval with the exact parsed manifest bytes and effective
/// destination from protected deployment configuration.
pub fn check_approval(
    manifest_bytes: &[u8],
    approval_bytes: &[u8],
    effective_destination: Option<&str>,
) -> Result<Manifest, ApprovalError> {
    if approval_bytes.len() > 64 * 1024 {
        return Err(ApprovalError::InvalidApproval);
    }
    let approval: Approval =
        serde_json::from_slice(approval_bytes).map_err(|_| ApprovalError::InvalidApproval)?;
    if approval.schema != 1 {
        return Err(ApprovalError::InvalidApproval);
    }

    let manifest = Manifest::parse(manifest_bytes).map_err(ApprovalError::InvalidManifest)?;
    if approval.package_id != manifest.id()
        || approval.manifest_sha256 != sha256_hex(manifest_bytes)
    {
        return Err(ApprovalError::PackageMismatch);
    }

    let (egress, secrets) = match (&approval.backend, manifest.backend()) {
        (ApprovedBackend::Existing { destination }, Backend::Existing { secrets })
            if effective_destination == Some(destination.as_str())
                && url::Url::parse(destination).is_ok_and(|url| {
                    url.scheme() == "https"
                        && url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.fragment().is_none()
                }) =>
        {
            (&[][..], secrets)
        }
        (
            ApprovedBackend::Container { image_digest },
            Backend::Container {
                image,
                egress,
                secrets,
                ..
            },
        ) if effective_destination.is_none()
            && image
                .rsplit_once('@')
                .is_some_and(|(_, digest)| digest == image_digest) =>
        {
            (egress.as_slice(), secrets)
        }
        _ => return Err(ApprovalError::BackendMismatch),
    };
    if approval.egress != egress || approval.link_hosts != manifest.link_hosts() {
        return Err(ApprovalError::HostsMismatch);
    }
    if !approval
        .key_ids
        .iter()
        .map(String::as_str)
        .eq(secrets.iter().map(|secret| secret.id.as_str()))
    {
        return Err(ApprovalError::KeysMismatch);
    }
    if approval.grants.len() != manifest.actions().len()
        || !approval
            .grants
            .iter()
            .zip(manifest.actions())
            .all(|(grant, action)| {
                grant.action == action.id()
                    && grant.operation == action.operation()
                    && grant.inputs == action.inputs()
                    && grant.effect == action.effect()
            })
    {
        return Err(ApprovalError::ActionMismatch);
    }
    Ok(manifest)
}

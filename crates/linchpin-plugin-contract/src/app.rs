//! App plugins: product modules that Linchpin makes and signs.
//!
//! An app plugin turns on code that Linchpin already signed in another way: in its release, or in
//! the separate package of the app. Its manifest therefore
//! names an app and nothing else: it cannot declare actions, hosts, keys or a backend.
//! The caller supplies the trusted key, and must still check approval, licence and staff access.

use serde::Deserialize;

use crate::{
    approval::ApprovalError,
    catalogue::verify_ed25519,
    manifest::{MAX_MANIFEST_BYTES, SCHEMA, label, version},
    sha256_hex,
};

/// Domain separator for version 1. A release or catalogue signature is not valid here.
pub const SIGNATURE_DOMAIN: &[u8] = b"linchpin-app-plugin-v1\0";

/// The closed list of app plugins.
///
/// The code of Finance, Time and Practice is not in this repository. Each one is a signed package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPlugin {
    Draft,
    Assistant,
    Finance,
    Time,
    Practice,
}

/// Placement of a first-party app in the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPlacement {
    Main,
    RightPanel,
}

impl AppPlugin {
    pub const ALL: [Self; 5] = [
        Self::Draft,
        Self::Assistant,
        Self::Finance,
        Self::Time,
        Self::Practice,
    ];

    /// Name in the `app` field.
    pub fn name(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Assistant => "assistant",
            Self::Finance => "finance",
            Self::Time => "time",
            Self::Practice => "practice",
        }
    }

    /// The only package ID this app can have. No other plugin can use it.
    pub fn package_id(self) -> &'static str {
        match self {
            Self::Draft => "linchpin.draft",
            Self::Assistant => "linchpin.assistant",
            Self::Finance => "linchpin.finance",
            Self::Time => "linchpin.time",
            Self::Practice => "linchpin.practice",
        }
    }

    /// The fixed placement implied by the app identity.
    pub fn placement(self) -> AppPlacement {
        match self {
            Self::Draft | Self::Finance | Self::Time | Self::Practice => AppPlacement::Main,
            Self::Assistant => AppPlacement::RightPanel,
        }
    }

    pub fn from_package_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|app| app.package_id() == id)
    }
}

/// An app plugin manifest whose signature was verified. There is no other way to make one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppManifest {
    app: AppPlugin,
    version: String,
    label: String,
    manifest_sha256: String,
}

/// Diagnostics intentionally exclude package content.
#[derive(Debug, PartialEq, Eq)]
pub enum AppManifestError {
    TooLarge,
    /// The bytes are not the ones that Linchpin signed with this key.
    BadSignature,
    InvalidFormat {
        line: usize,
        column: usize,
    },
    UnsupportedSchema,
    /// Correctly signed, but this build does not know the app.
    UnknownApp,
    InvalidField(&'static str),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    schema: u32,
    r#type: String,
    id: String,
    version: String,
    label: String,
    app: String,
}

impl AppManifest {
    /// Verify the exact bytes, then read them.
    pub fn verify(
        raw: &[u8],
        signature: &[u8; 64],
        public_key: &[u8; 32],
    ) -> Result<Self, AppManifestError> {
        if raw.len() > MAX_MANIFEST_BYTES {
            return Err(AppManifestError::TooLarge);
        }
        if !verify_ed25519(SIGNATURE_DOMAIN, raw, signature, public_key) {
            return Err(AppManifestError::BadSignature);
        }
        let package: Package =
            serde_json::from_slice(raw).map_err(|error| AppManifestError::InvalidFormat {
                line: error.line(),
                column: error.column(),
            })?;
        if package.schema != SCHEMA {
            return Err(AppManifestError::UnsupportedSchema);
        }
        if package.r#type != "app" {
            return Err(AppManifestError::InvalidField("type"));
        }
        let app = AppPlugin::ALL
            .into_iter()
            .find(|app| app.name() == package.app)
            .ok_or(AppManifestError::UnknownApp)?;
        if package.id != app.package_id() {
            return Err(AppManifestError::InvalidField("id"));
        }
        if !version(&package.version) {
            return Err(AppManifestError::InvalidField("version"));
        }
        if !label(&package.label) {
            return Err(AppManifestError::InvalidField("label"));
        }
        Ok(Self {
            app,
            version: package.version,
            label: package.label,
            manifest_sha256: sha256_hex(raw),
        })
    }

    pub fn app(&self) -> AppPlugin {
        self.app
    }

    /// The placement implied by the verified identity.
    pub fn placement(&self) -> AppPlacement {
        self.app.placement()
    }

    pub fn id(&self) -> &'static str {
        self.app.package_id()
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn label(&self) -> &str {
        &self.label
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    schema: u32,
    r#type: String,
    package_id: String,
    manifest_sha256: String,
}

/// Match a trusted firm approval with the exact bytes of a verified app manifest.
/// The Linchpin signature does not replace this approval.
pub fn check_app_approval(
    manifest: &AppManifest,
    manifest_bytes: &[u8],
    approval_bytes: &[u8],
) -> Result<(), ApprovalError> {
    if approval_bytes.len() > 64 * 1024 {
        return Err(ApprovalError::InvalidApproval);
    }
    let approval: Approval =
        serde_json::from_slice(approval_bytes).map_err(|_| ApprovalError::InvalidApproval)?;
    if approval.schema != 1 || approval.r#type != "app" {
        return Err(ApprovalError::InvalidApproval);
    }
    if approval.package_id != manifest.id()
        || approval.manifest_sha256 != manifest.manifest_sha256
        || manifest_bytes.len() > MAX_MANIFEST_BYTES
        || manifest.manifest_sha256 != sha256_hex(manifest_bytes)
    {
        return Err(ApprovalError::PackageMismatch);
    }
    Ok(())
}
